//! A GPU given up at once ([`Engine::retire_gpu`]), as an app gives it up the moment it enters the background on an
//! iPhone, where the system refuses the GPU's work from then on: what a render under way does with the device it
//! holds. Each picture is held to the bytes one of EffectCraft's two compositors draws alone, on its own engine, so
//! one that came of refused work, or of half of it, is neither.

use super::{Seen, common::Scratch, engine_on, gpu_of_engine, gpu_once_started, held, submissions};
use craftbridge_core::{CancelToken, CraftError, Engine, GpuChoice};
use serde_json::{Value, json};
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, mpsc};
use std::time::{Duration, Instant};

/// How many pictures each render below draws: too few for EffectCraft to measure which of its compositors is the
/// faster (`PROBE_MIN_JOB` in its `crates/export/src/pipeline.rs`), so a render with a GPU begins on it for certain.
const PICTURES: u64 = 10;

/// What `info.gpu` answers once the app has let go of the device.
const GIVEN_UP: &str = "the GPU was detached; renders run on the CPU";

/// How long a test waits for what a render does on its way, which one that failed before it never does.
const WITHIN: Duration = Duration::from_secs(60);

/// The commands that build a composition whose every picture is new, with the layers EffectCraft draws each in a way of
/// its own: one that moves with motion blur, one that is a composition, an adjustment layer, and a blurred one that
/// stands still, which a render draws once and keeps for the pictures after it. The moving layer's mask has an
/// expression, which is where a test hears of each picture as it is drawn ([`Seen::evaluating`]).
fn scene() -> Value {
    let moving = |name: &str, colour: &str, to: [u32; 2]| {
        vec![
            json!({"command": "layer.newSolid", "params": {"name": name, "color": colour, "width": 40, "height": 24}}),
            json!({"command": "prop.addKey", "params": {"layer": name, "path": "transform/position", "time": 0, "value": [20, 20]}}),
            json!({"command": "prop.addKey", "params": {"layer": name, "path": "transform/position", "time": 1, "value": to}}),
            json!({"command": "layer.setSwitch", "params": {"layers": [name], "switch": "motionBlur", "value": true}}),
        ]
    };
    let mut steps = vec![
        json!({"command": "comp.new", "params": {"name": "Scene", "width": 128, "height": 96, "duration": 1, "frameRate": PICTURES}}),
        json!({"command": "comp.setSwitch", "params": {"switch": "motionBlur", "value": true}}),
    ];
    steps.extend(moving("Nested", "#ff8040", [100, 70]));
    steps.push(json!({"command": "layer.precompose", "params": {"layers": ["Nested"], "name": "Inner", "mode": "move"}}));
    steps.extend(moving("Moving", "#40a0ff", [110, 40]));
    steps.extend([
        // The hole a content-aware fill fills in.
        json!({"command": "layer.addMask", "params": {"layer": "Moving", "rect": [12, 7, 14, 9], "mode": "subtract"}}),
        json!({"command": "prop.setExpression", "params": {"layer": "Moving", "path": "masks/#1/opacity", "expression": "100"}}),
        json!({"command": "layer.newSolid", "params": {"name": "Still", "color": "#40ff80", "width": 50, "height": 40}}),
        json!({"command": "effect.apply", "params": {"layers": ["Still"], "effect": "Gaussian Blur"}}),
        json!({"command": "prop.set", "params": {"layer": "Still", "path": "effects/#1/blurriness", "value": 9}}),
        json!({"command": "layer.newAdjustment", "params": {"name": "Over"}}),
        json!({"command": "effect.apply", "params": {"layers": ["Over"], "effect": "Gaussian Blur"}}),
        json!({"command": "prop.set", "params": {"layer": "Over", "path": "effects/#1/blurriness", "value": 3}}),
    ]);
    json!({ "steps": steps })
}

/// An engine that renders as `choice` says, with [`scene`] its active composition, and what its app sees.
fn on_the_scene(choice: GpuChoice) -> Result<(Scratch, Engine, Arc<Seen>), String> {
    let (scratch, engine, seen) = engine_on(choice)?;
    engine.request("run", scene()).map_err(|e| format!("the scene is made: {e}"))?;
    Ok((scratch, engine, seen))
}

/// The request of an export of the active composition to PNG files in `folder`, which it makes.
fn pngs(folder: &Path) -> Result<Value, String> {
    std::fs::create_dir(folder).map_err(|e| format!("{}: {e}", folder.display()))?;
    Ok(json!({"output": folder.join("p_[#####].png"), "format": "png"}))
}

/// The pictures in `folder`, in order, each decoded.
fn pictures(folder: &Path) -> Result<Vec<Vec<u8>>, String> {
    let mut files =
        std::fs::read_dir(folder).and_then(|files| files.map(|file| file.map(|file| file.path())).collect::<Result<Vec<_>, _>>()).map_err(|e| e.to_string())?;
    files.sort();
    files.iter().map(|file| image::open(file).map(|picture| picture.to_rgba8().into_raw()).map_err(|e| format!("{}: {e}", file.display()))).collect()
}

/// What `method` with `params` answers on `engine`, and the pictures it leaves in `folder`.
fn rendered(engine: &Engine, method: &str, params: Value, folder: &Path) -> Result<(Value, Vec<Vec<u8>>), String> {
    let answer = engine.request_with_progress(method, params, |_, _, _| {}, &CancelToken::new()).map_err(|e| format!("{method} renders: {e}"))?;
    Ok((answer, pictures(folder)?))
}

/// The pictures of [`scene`] as each of EffectCraft's compositors draws them alone.
struct Alone {
    gpus: Vec<Vec<u8>>,
    cpus: Vec<Vec<u8>>,
}

impl Alone {
    /// Both, each from an export of an engine of its own. Some pictures are the same on both, and at least one is not,
    /// or they would not tell which compositor drew one.
    fn drawn() -> Result<Self, String> {
        let of = |choice| {
            let (scratch, engine, _seen) = on_the_scene(choice)?;
            let folder = scratch.folders.container.join("alone");
            rendered(&engine, "export", pngs(&folder)?, &folder).map(|(_, pictures)| pictures)
        };
        let alone = Self { gpus: of(GpuChoice::Preferred)?, cpus: of(GpuChoice::CpuOnly)? };
        if alone.gpus == alone.cpus { Err("both compositors draw the scene alike".to_string()) } else { Ok(alone) }
    }

    /// How many of `pictures` only the GPU draws so. A picture neither compositor draws fails, naming it.
    fn only_the_gpus(&self, pictures: &[Vec<u8>]) -> Result<usize, String> {
        if pictures.len() != self.gpus.len() {
            return Err(format!("{} pictures of {}", pictures.len(), self.gpus.len()));
        }
        let mut gpus = 0;
        for (number, ((picture, gpu), cpu)) in pictures.iter().zip(&self.gpus).zip(&self.cpus).enumerate() {
            match (picture == gpu, picture == cpu) {
                (_, true) => {}
                (true, false) => gpus += 1,
                (false, false) => return Err(format!("picture {number} is neither compositor's")),
            }
        }
        Ok(gpus)
    }
}

/// The kinds of render an app makes on the GPU: an export, a template's, and a content-aware fill, whose pictures the
/// CPU composites and the GPU fills in.
const RENDERS: [&str; 3] = ["export", "template.render", "contentFill.generate"];

/// The parameters of `method`, one of [`RENDERS`], that has it leave the pictures of [`scene`] in `folder`.
fn asking(method: &str, engine: &Engine, folder: &Path) -> Result<Value, String> {
    match method {
        "export" => pngs(folder),
        "template.render" => {
            let file = folder.with_extension("ectemplate");
            let steps = json!([
                {"command": "essential.addProperty", "params": {"layer": "Still", "path": "transform/opacity", "name": "Opacity"}},
                {"command": "essential.exportTemplate", "params": {"path": file}}
            ]);
            engine.request("run", json!({ "steps": steps })).map_err(|e| format!("the template is made: {e}"))?;
            Ok(json!({"template": file, "output": pngs(folder)?}))
        }
        _ => Ok(json!({"layer": "Moving", "outputDir": folder})),
    }
}

/// Give the GPU work that takes it far longer than a picture of [`scene`], and answer whether it is still at it.
fn long_work(device: &wgpu::Device, queue: &wgpu::Queue) -> Arc<AtomicBool> {
    const BYTES: u64 = 128 << 20;
    let buffer = |usage| device.create_buffer(&wgpu::BufferDescriptor { label: None, size: BYTES, usage, mapped_at_creation: false });
    let (from, to) = (buffer(wgpu::BufferUsages::COPY_SRC), buffer(wgpu::BufferUsages::COPY_DST));
    let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor::default());
    for _ in 0..512 {
        encoder.copy_buffer_to_buffer(&from, 0, &to, 0, BYTES);
    }
    queue.submit([encoder.finish()]);
    let at_work = Arc::new(AtomicBool::new(true));
    let ended = Arc::clone(&at_work);
    queue.on_submitted_work_done(move || ended.store(false, Ordering::SeqCst));
    at_work
}

/// Wait until the device behind `queue` is handed work that is not this function's own.
fn handed_more_than_probes(queue: &wgpu::Queue) -> Result<(), String> {
    let until = Instant::now() + WITHIN;
    let mut last = submissions(queue)?;
    while Instant::now() < until {
        std::thread::sleep(Duration::from_millis(1));
        let now = submissions(queue)?;
        if now > last + 1 {
            return Ok(());
        }
        last = now;
    }
    Err("the device was handed nothing".to_string())
}

/// Each kind of render is told to use its GPU no more while the GPU has yet to draw its first pictures: the word is
/// taken at once, no picture is waited for, and the CPU draws every one. The render ends as any other, an export counts
/// what the CPU drew in the GPU's place, and the engine lets go of the device at its next call.
#[test]
fn a_render_told_while_the_gpu_draws_has_every_picture_from_the_cpu() {
    let alone = Alone::drawn().expect("both compositors draw the scene");
    for method in RENDERS {
        let of = |choice| {
            let (scratch, engine, seen) = on_the_scene(choice)?;
            let folder = scratch.folders.container.join("pictures");
            Ok::<_, String>((asking(method, &engine, &folder)?, folder, scratch, engine, seen))
        };
        let (params, folder, _scratch, engine, seen) = of(GpuChoice::Preferred).expect("the engine starts");
        let device = held(&seen.devices).first().cloned().expect("the app was handed a device");
        let queue = held(&seen.queues).first().cloned().expect("the app was handed a device");
        let (begun, waits) = mpsc::channel();
        // The first picture to be drawn puts the long work ahead of its own.
        let (mut begun, on) = (Some(begun), queue.clone());
        *held(&seen.evaluating) = Some(Box::new(move || {
            if let Some(begun) = begun.take() {
                drop(begun.send(long_work(&device, &on)));
            }
        }));
        let (told, ended) = std::thread::scope(|scope| {
            let ended = scope.spawn(|| {
                let ended = rendered(&engine, method, params, &folder);
                // The render's end of the channel goes with this, so one that failed before it drew is not waited for.
                *held(&seen.evaluating) = None;
                ended
            });
            let told = waits.recv_timeout(WITHIN).map_err(|_| "the render drew nothing".to_string()).and_then(|at_work| {
                handed_more_than_probes(&queue)?;
                let asked = Instant::now();
                engine.retire_gpu();
                Ok((asked.elapsed(), at_work.load(Ordering::SeqCst)))
            });
            (told, ended.join().expect("the render's thread ends"))
        });
        // A render that failed may never have been told, and its own error says why.
        let (answer, pictures) = ended.expect("the render ends");
        let (took, pending) = told.expect("the render is told");
        assert!(pending, "{method}: the GPU was at the long work as the word returned, so no picture behind it had come");
        assert!(took < Duration::from_millis(100), "{method}: the word took {took:?} while the render ran");
        if method == "contentFill.generate" {
            let (params, folder, _scratch, engine, _seen) = of(GpuChoice::CpuOnly).expect("the engine starts");
            let (_, cpus) = rendered(&engine, method, params, &folder).expect("the CPU fills");
            assert!(pictures == cpus && pictures.len() == alone.cpus.len(), "a picture of the fill is not the CPU's");
        } else {
            assert_eq!(alone.only_the_gpus(&pictures), Ok(0), "{method}: each picture is the CPU's");
            let timing = answer.pointer("/rendered/0/timing").cloned().unwrap_or_default();
            assert_eq!(timing.get("gpu_fallback_frames"), Some(&json!(PICTURES)), "{method}: what the CPU drew instead is counted: {timing}");
        }
        assert_eq!(gpu_of_engine(&engine).expect("`info` answers"), GIVEN_UP, "{method}");
    }
}

/// What becomes of an export at the moment it is told to use its GPU no more.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Meets {
    /// Nothing: it draws on.
    Nothing,
    /// The app stops it.
    AStop,
    /// The folder of its pictures goes, so it fails as it writes them.
    AFailure,
}

/// An export told part way, from the thread that draws one of its pictures: the first to be drawn, one in the middle,
/// and the last. It ends as it would have, with pictures of both compositors and none that is neither's, or stopped, or
/// failed; the engine lets go of the device at its next call, and a resume brings another, which draws the next export.
#[test]
fn an_export_told_part_way_ends_as_it_would_have_and_a_resume_brings_another_gpu() {
    let alone = Alone::drawn().expect("both compositors draw the scene");
    let cases =
        [(1, Meets::Nothing), (PICTURES / 2, Meets::Nothing), (PICTURES, Meets::Nothing), (PICTURES / 2, Meets::AStop), (PICTURES / 2, Meets::AFailure)];
    for (told_at, meets) in cases {
        let (scratch, engine, seen) = on_the_scene(GpuChoice::Preferred).expect("the engine starts");
        let (engine, cancel, folder) = (Arc::new(engine), CancelToken::new(), scratch.folders.container.join("told"));
        let request = pngs(&folder).expect("a folder for the pictures");
        let (telling, stop, gone, mut drawn) = (Arc::downgrade(&engine), cancel.clone(), folder.clone(), 0);
        *held(&seen.evaluating) = Some(Box::new(move || {
            drawn += 1;
            if drawn != told_at {
                return;
            }
            telling.upgrade().iter().for_each(|engine| engine.retire_gpu());
            match meets {
                Meets::Nothing => {}
                Meets::AStop => stop.cancel(),
                Meets::AFailure => drop(std::fs::remove_dir_all(&gone).and_then(|()| std::fs::write(&gone, "no folder"))),
            }
        }));
        let ended = engine.request_with_progress("export", request, |_, _, _| {}, &cancel);
        *held(&seen.evaluating) = None;
        match meets {
            Meets::Nothing => {
                let gpus = ended.map_err(|e| e.to_string()).and_then(|_| alone.only_the_gpus(&pictures(&folder)?));
                assert!(gpus.is_ok(), "told at picture {told_at}: {gpus:?}");
            }
            Meets::AStop => assert_eq!(ended, Err(CraftError::Cancelled)),
            Meets::AFailure => assert!(ended.as_ref().is_err_and(|e| *e != CraftError::Cancelled), "{ended:?}"),
        }
        assert_eq!(gpu_of_engine(&engine).expect("`info` answers"), GIVEN_UP, "{meets:?}, told at picture {told_at}");
        assert_eq!(engine.resume_gpu(), Ok(None), "a resume that got a device answers no CPU note");
        gpu_once_started(&engine).expect("`info` answers");
        let next = scratch.folders.container.join("next");
        let (_, pictures) = pngs(&next).and_then(|request| rendered(&engine, "export", request, &next)).expect("the next export ends");
        assert!(pictures == alone.gpus, "{meets:?}, told at picture {told_at}: the next export is drawn on the new device");
    }
}

/// Two engines export at once, and one is told to use its GPU no more: the other's pictures all come from its own.
#[test]
fn an_engine_told_leaves_another_engines_export_on_its_gpu() {
    let alone = Alone::drawn().expect("both compositors draw the scene");
    let [(told, first), (other, second)] = [(); 2].map(|()| {
        let (scratch, engine, seen) = on_the_scene(GpuChoice::Preferred).expect("the engine starts");
        ((scratch, Arc::new(engine)), seen)
    });
    let telling = Arc::downgrade(&told.1);
    *held(&second.evaluating) = Some(Box::new(move || telling.upgrade().iter().for_each(|engine| engine.retire_gpu())));
    drop(first);
    let export = |(scratch, engine): &(Scratch, Arc<Engine>)| {
        let folder = scratch.folders.container.join("both");
        pngs(&folder).and_then(|request| rendered(engine, "export", request, &folder)).map(|(_, pictures)| pictures)
    };
    let (told_pictures, other_pictures) = std::thread::scope(|scope| {
        let exports = [&told, &other].map(|engine| scope.spawn(move || export(engine)));
        let [told, other] = exports.map(|export| export.join().expect("the export's thread ends").expect("the export ends"));
        (told, other)
    });
    assert!(alone.only_the_gpus(&told_pictures).is_ok(), "each picture of the engine told is one of the compositors'");
    assert!(other_pictures == alone.gpus, "the other engine's pictures are all its GPU's");
}
