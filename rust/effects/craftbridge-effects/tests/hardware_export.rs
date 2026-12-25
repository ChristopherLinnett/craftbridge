//! The acceptance of plan §28 T9 and T10 with the hardware option, and of "every other format unchanged":
//! an `export` that chose hardware encoding writes a movie of the same frame count and size whose every
//! decoded frame is within D-12's 40 dB of the software export's, and any job the option does not apply to
//! writes exactly what it writes without it. A device without the encoder declines the option, which the
//! same tests hold to the same bytes as the software export.
//!
//! Runs where VideoToolbox does: on a Mac, in the iOS Simulator and on an iPhone. Every export writes to the
//! run's output the most memory it held, as the platform reports it, so a run on an iPhone shows what an
//! export holds beside the app's limit; so do the two tests that make the most exports in one app, whose own
//! peak shows whether what one export holds outlives it. The helpers answer `Result` and leave the
//! unwrapping to the `#[test]` functions, as everywhere else in this repository.

#![cfg(target_vendor = "apple")]

mod scratch;

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::thread::JoinHandle;
use std::time::Duration;

use craftbridge_core::{CraftApp, CraftError, available_memory};
use craftbridge_effects::EffectCraftApp;
use craftbridge_media::{ColourCodes, HardwareEncoder, RateControl, VideoCodec, VideoSpec};
use effectcraft_engine::project::ItemId;
use effectcraft_engine::project::render_queue::RenderTiming;
use effectcraft_media::MediaPool;
use effectcraft_render::FootageSource;
use effectcraft_time::Tick;
use scratch::Scratch;
use serde_json::{Value, json};

/// D-12's threshold.
const D12_DB: f64 = 40.0;

/// A short, small slice of the demo project: half a second at a quarter of its size.
fn small(format: &str, output: &Path) -> Value {
    json!({"format": format, "output": output.display().to_string(), "end": 0.5, "resolution": "quarter"})
}

/// `request` with `key` set to `value`.
fn with(mut request: Value, key: &str, value: Value) -> Value {
    if let Value::Object(fields) = &mut request {
        fields.insert(key.to_string(), value);
    }
    request
}

fn started(scratch: &Scratch) -> Result<EffectCraftApp, String> {
    let mut app = scratch.app().map_err(|e| e.to_string())?;
    app.request("exec", json!({"command": "file.openDemoProject"})).map_err(|e| format!("the demo project opens: {e}"))?;
    Ok(app)
}

/// One engine command through the app's `exec`, its refusal worded with the command's name.
fn exec(app: &mut EffectCraftApp, command: &str, params: Value) -> Result<Value, String> {
    app.request("exec", json!({"command": command, "params": params})).map_err(|e| format!("{command}: {e}"))
}

fn export(app: &mut EffectCraftApp, request: Value) -> Result<Value, CraftError> {
    // The output's file and the folder it is in, which tell one test's exports apart.
    let output: Vec<_> = Path::new(request.get("output").and_then(Value::as_str).unwrap_or_default()).iter().collect();
    let named: PathBuf = output.iter().skip(output.len().saturating_sub(2)).collect();
    measured(&format!("the export to {}", named.display()), || app.request_with_progress("export", request, &mut |_, _, _| true, &mut |_| Ok(())))
}

/// How often the watch below reads the platform's figure: a frame's render and encode hold their buffers
/// for longer than this, so what they hold shows, and one read of the figure costs a call into the system.
const SAMPLE_EVERY: Duration = Duration::from_millis(2);

/// The platform's figure for what the app may still allocate (`available_memory()`, which on an iPhone is
/// `os_proc_available_memory()`), read every [`SAMPLE_EVERY`] on a thread of its own from the watch's
/// start until it finishes or is dropped. The figure falls by what the app holds, so its lowest point against its
/// value at the start is the most the app held at once on top of what it held then. On a Mac and in the iOS
/// Simulator the figure is the host's, which moves in whole percents of its memory, so the peak there is coarse.
struct Watch {
    start: Option<u64>,
    lowest: Arc<AtomicU64>,
    stop: Arc<AtomicBool>,
    thread: Option<JoinHandle<()>>,
}

impl Watch {
    fn start() -> Self {
        let start = available_memory().ok();
        let (lowest, stop) = (Arc::new(AtomicU64::new(start.unwrap_or(u64::MAX))), Arc::new(AtomicBool::new(false)));
        let (reads, stops) = (Arc::clone(&lowest), Arc::clone(&stop));
        let thread = std::thread::spawn(move || {
            while !stops.load(Ordering::SeqCst) {
                if let Ok(now) = available_memory() {
                    reads.fetch_min(now, Ordering::SeqCst);
                }
                std::thread::sleep(SAMPLE_EVERY);
            }
        });
        Self { start, lowest, stop, thread: Some(thread) }
    }

    /// The figure at the start and its lowest point since, once the watch has stopped; `None` where the
    /// platform's figure could not be read at the start.
    fn finish(mut self) -> Option<(u64, u64)> {
        self.stop_reading();
        if let Ok(now) = available_memory() {
            self.lowest.fetch_min(now, Ordering::SeqCst);
        }
        Some((self.start?, self.lowest.load(Ordering::SeqCst)))
    }

    fn stop_reading(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

impl Drop for Watch {
    /// A test that fails mid-way leaves no thread reading behind it.
    fn drop(&mut self) {
        self.stop_reading();
    }
}

/// `body`, with the most memory it held at once written to the run's output under `what`, so a device run
/// shows each export's peak and the app's room beside it. The figure is 0 for an app at the system's limit
/// for it, so a lowest point above 0 is an app that stayed under its limit throughout.
fn measured<R>(what: &str, body: impl FnOnce() -> R) -> R {
    let watch = Watch::start();
    let answer = body();
    match watch.finish() {
        None => eprintln!("{what}: the platform's memory figure could not be read"),
        Some((start, lowest)) => {
            let mib = |bytes: u64| bytes >> 20;
            eprintln!(
                "{what}: peak {} MiB, the app's room at least {} MiB of the {} MiB at the start",
                mib(start.saturating_sub(lowest)),
                mib(lowest),
                mib(start)
            );
            assert!(lowest > 0, "{what} reached the app's memory limit");
        }
    }
    answer
}

/// Whether this device encodes `codec` in hardware, which the tests meet with the bytes they hold the option
/// to.
fn has_hardware(codec: VideoCodec) -> bool {
    let spec = VideoSpec {
        codec,
        width: 64,
        height: 64,
        rate_num: 30,
        rate_den: 1,
        rate_control: RateControl::Bitrate { kbps: 1000 },
        keyframe_interval: 30,
        colour: ColourCodes { primaries: 1, transfer: 1, matrix: 1 },
    };
    HardwareEncoder::start(spec).is_ok()
}

/// The movie at `path` decoded by EffectCraft's own media pool: its size, and each frame as 8-bit RGBA.
fn decoded(path: &Path) -> Result<(u32, u32, Vec<Vec<u8>>), String> {
    let footage = effectcraft_media::probe(path.display().to_string()).map_err(|e| e.to_string())?;
    let pool = MediaPool::new();
    let rate = footage.frame_rate;
    let count = (footage.duration.seconds() * rate.as_f64()).round() as u64;
    let mut frames = Vec::new();
    for index in 0..count {
        let at = Tick::from_seconds_f64(index as f64 * rate.den as f64 / rate.num as f64);
        let image = pool.frame(ItemId(1), &footage, at).ok_or_else(|| format!("frame {index} of {} does not decode", path.display()))?;
        frames.push(image.to_rgba8_over([0.0; 3]));
    }
    Ok((footage.width, footage.height, frames))
}

fn psnr(a: &[u8], b: &[u8]) -> f64 {
    let error = a.iter().zip(b).map(|(&a, &b)| (f64::from(a) - f64::from(b)).powi(2)).sum::<f64>() / a.len().max(1) as f64;
    if error == 0.0 { f64::INFINITY } else { 10.0 * (255.0f64 * 255.0 / error).log10() }
}

/// The lowest PSNR between the frames of two movies, after holding them to the same frame count and size.
fn lowest_psnr(expected: &Path, actual: &Path) -> Result<(usize, f64), String> {
    let ((sw, sh, expected), (hw, hh, actual)) = (decoded(expected)?, decoded(actual)?);
    assert_eq!((hw, hh, actual.len()), (sw, sh, expected.len()), "frame count and size");
    assert!(!expected.is_empty());
    let lowest = actual.iter().zip(&expected).map(|(a, b)| psnr(a, b)).fold(f64::INFINITY, f64::min);
    Ok((expected.len(), lowest))
}

/// Where the time of the one movie `answer` names went, once its line says the same and the measures agree with
/// each other and with the `frames` of the movie.
fn timed(answer: &Value, frames: u64) -> Result<RenderTiming, String> {
    let of = |field: &str| answer.pointer(&format!("/rendered/0/{field}")).cloned().unwrap_or_default();
    let timing: RenderTiming = serde_json::from_value(of("timing")).map_err(|e| format!("{e}: {answer}"))?;
    eprintln!("{}", of("timingSummary"));
    assert_eq!(of("timingSummary"), json!(timing.summary()));
    assert_eq!((timing.frames, timing.frames_per_second), (frames, frames as f64 / timing.wall_seconds), "{timing:?}");
    let stages = [Some(timing.render_seconds), timing.encode_seconds, timing.write_seconds, timing.audio_seconds];
    assert!(stages.into_iter().flatten().all(|stage| stage > 0.0 && stage <= timing.wall_seconds), "{timing:?}");
    assert!(of("seconds").as_f64().is_some_and(|item| timing.wall_seconds <= item), "{answer}");
    Ok(timing)
}

/// Holds the `hardware` export's report to the `software` export's of the same `frames`: the same fields, the
/// same compositor, and the encoder that made the movie, named for what it is.
fn timed_as_the_software_export(software: &Value, hardware: &Value, frames: usize, codec: VideoCodec) -> Result<(), String> {
    let fields = |answer: &Value| answer.pointer("/rendered/0").and_then(Value::as_object).map(|item| item.keys().cloned().collect::<Vec<_>>());
    assert_eq!(fields(hardware), fields(software));
    let [software, hardware] = [software, hardware].map(|answer| timed(answer, frames as u64));
    let (software, hardware) = (software?, hardware?);
    assert_eq!((hardware.renderer, hardware.gpu_fallback_frames), (software.renderer, software.gpu_fallback_frames));
    assert_eq!(hardware.audio_seconds.is_some(), software.audio_seconds.is_some(), "whether the movie has sound to make");
    let settings = software.encoder.strip_suffix(", built-in software encoder (not a hardware encoder)").ok_or("EffectCraft names its encoder otherwise")?;
    let expected = if has_hardware(codec) { format!("{settings}, the device's hardware encoder") } else { software.encoder.clone() };
    assert_eq!(hardware.encoder, expected);
    Ok(())
}

/// `codec`'s movie from the demo, once as the command line writes it and once with hardware: the same frame
/// count and size, every frame within D-12, (where the device has the encoder) bytes that differ, and a report of
/// each one's time that says which encoder made it.
fn hardware_matches_software(format: &str, codec: VideoCodec) -> Result<(), String> {
    let scratch = Scratch::new().map_err(|e| e.to_string())?;
    let mut app = started(&scratch)?;
    let software = scratch.path().join("software.mp4");
    let hardware = scratch.path().join("hardware.mp4");
    let plain = export(&mut app, small(format, &software)).map_err(|e| e.to_string())?;
    let answer = export(&mut app, with(small(format, &hardware), "hardware", json!(true))).map_err(|e| e.to_string())?;
    assert_eq!(answer.pointer("/rendered/0/output").and_then(Value::as_str), Some(hardware.display().to_string().as_str()), "{answer}");
    let same = std::fs::read(&software).map_err(|e| e.to_string())? == std::fs::read(&hardware).map_err(|e| e.to_string())?;
    assert_eq!(!same, has_hardware(codec), "the movie came from the hardware encoder exactly when the device has one");
    let (frames, lowest) = lowest_psnr(&software, &hardware)?;
    eprintln!("{format}: {frames} frames, the lowest PSNR against the software export is {lowest:.1} dB");
    assert!(lowest >= D12_DB, "{format}: {lowest:.1} dB is under D-12's {D12_DB}");
    timed_as_the_software_export(&plain, &answer, frames, codec)
}

#[test]
fn an_h264_export_with_hardware_is_within_d12_of_the_software_export() {
    hardware_matches_software("h264", VideoCodec::H264).unwrap();
}

#[test]
fn an_hevc_export_with_hardware_is_within_d12_of_the_software_export() {
    hardware_matches_software("hevc", VideoCodec::Hevc).unwrap();
}

/// How many of the streams decoded so far the decoder the SDK registers was asked for: each counts as a session where
/// the device decodes it and as a decline where it does not, as on a Mac, so on neither does one go unseen.
fn streams_asked_for() -> u64 {
    let stats = craftbridge_media::decoding_stats();
    stats.sessions + stats.declined
}

/// EffectCraft opens an H.264 or HEVC movie through a reader of its own, whose decoders are software alone, and asks
/// the decoder the SDK registers for neither, so a phone decodes them in software. A movie that reader cannot open
/// whole it leaves to FilmCraft's, which asks the registered decoder first: here the same movie with its sound marked
/// as a format neither reader can decode. Once an EffectCraft asks for the first too, or no more for the second, this
/// fails: the SDK's word on which movies decode in hardware, and the known issue the phone's own decoder tests hold,
/// are then out of date.
#[test]
fn the_registered_decoder_is_asked_only_for_a_movie_effectcrafts_own_reader_leaves() {
    craftbridge_media::register(true);
    let scratch = Scratch::new().unwrap();
    let mut app = with_sound(&scratch).unwrap();
    for format in ["h264", "hevc"] {
        let movie = scratch.path().join(format!("{format}.mp4"));
        export(&mut app, small(format, &movie)).unwrap();
        let before = streams_asked_for();
        let pictures = decoded(&movie).unwrap();
        assert!(!pictures.2.is_empty(), "{format}: the movie gives its pictures");
        assert_eq!(streams_asked_for(), before, "{format}: the registered decoder was asked for the movie");

        let mut bytes = std::fs::read(&movie).unwrap();
        let sound: Vec<usize> = bytes.windows(4).enumerate().filter(|(_, code)| code == b"mp4a").map(|(at, _)| at).collect();
        assert_eq!(sound.len(), 1, "{format}: the movie has one sound track, whose code stands once");
        bytes[sound[0]..sound[0] + 4].copy_from_slice(b"xxxx");
        let left = scratch.path().join(format!("{format}-left.mp4"));
        std::fs::write(&left, bytes).unwrap();
        assert!(decoded(&left).unwrap() == pictures, "{format}: the movie gives the same pictures");
        assert!(streams_asked_for() > before, "{format}: the registered decoder was never asked for the movie left to FilmCraft's reader");
        eprintln!("{format}, left to FilmCraft's reader: {:?}", craftbridge_media::decoding_stats());
    }
}

/// The files `dir` holds, by name, with their bytes.
fn files(dir: &Path) -> Result<Vec<(String, Vec<u8>)>, String> {
    let mut files = Vec::new();
    for entry in std::fs::read_dir(dir).map_err(|e| e.to_string())?.flatten().filter(|entry| entry.path().is_file()) {
        files.push((entry.file_name().to_string_lossy().into_owned(), std::fs::read(entry.path()).map_err(|e| e.to_string())?));
    }
    files.sort();
    Ok(files)
}

/// What `request` writes into a folder of its own without the option, and with it.
fn both_ways(request: impl Fn(&Path) -> Value) -> Result<(Vec<(String, Vec<u8>)>, Vec<(String, Vec<u8>)>), String> {
    let scratch = Scratch::new().map_err(|e| e.to_string())?;
    let mut app = started(&scratch)?;
    let mut written = Vec::new();
    for (name, hardware) in [("plain", false), ("option", true)] {
        let folder = scratch.path().join(name);
        std::fs::create_dir_all(&folder).map_err(|e| e.to_string())?;
        export(&mut app, with(request(&folder), "hardware", json!(hardware))).map_err(|e| e.to_string())?;
        written.push(files(&folder)?);
    }
    match (written.pop(), written.pop()) {
        (Some(option), Some(plain)) => Ok((plain, option)),
        _ => Err("two folders were written".into()),
    }
}

#[test]
fn every_other_format_is_written_as_it_is_without_the_option() {
    measured("every_other_format_is_written_as_it_is_without_the_option", || {
        // Every format of the render queue's but the two the option encodes, the other MP4 movie among them.
        for (format, file) in [
            ("av1", "out.mp4"),
            ("prores", "out.mov"),
            ("uncompressed", "out.mov"),
            ("webm", "out.webm"),
            ("png", "out.png"),
            ("jpeg", "out.jpg"),
            ("tiff", "out.tif"),
            ("exr", "out.exr"),
            ("tga", "out.tga"),
            ("gif", "out.gif"),
            ("wav", "out.wav"),
            ("aiff", "out.aif"),
        ] {
            let (plain, option) = both_ways(|folder| small(format, &folder.join(file))).unwrap();
            assert!(!plain.is_empty(), "{format} wrote something");
            assert_eq!(plain, option, "{format}");
        }
    });
}

#[test]
fn a_movie_the_hardware_does_not_reproduce_stays_with_effectcrafts_encoders() {
    measured("a_movie_the_hardware_does_not_reproduce_stays_with_effectcrafts_encoders", || {
        // HEVC at Main 10 and at a chosen level are what the hardware encoder does not take, so the job is
        // the software one.
        for (key, value) in [("profile", "main10"), ("level", "4.1")] {
            let (plain, option) = both_ways(|folder| with(small("hevc", &folder.join("out.mp4")), key, json!(value))).unwrap();
            assert!(!plain.is_empty());
            assert_eq!(plain, option, "{key} {value}");
        }
    });
}

#[test]
fn the_option_lasts_for_the_one_export_that_chose_it() {
    let scratch = Scratch::new().unwrap();
    let mut app = started(&scratch).unwrap();
    let paths = ["a.mp4", "b.mp4", "c.mp4"].map(|name| scratch.path().join(name));
    let [first, second, third] = &paths;
    export(&mut app, small("h264", first)).unwrap();
    export(&mut app, with(small("h264", second), "hardware", json!(true))).unwrap();
    export(&mut app, small("h264", third)).unwrap();
    let read = |path: &Path| std::fs::read(path).unwrap();
    assert_eq!(read(first), read(third), "an export that did not choose hardware after one that did is the software export");
    assert_eq!(read(first) != read(second), has_hardware(VideoCodec::H264));
    assert!(scratch.path().starts_with(scratch.root()));
}

/// A stopped hardware export leaves no movie. It writes its movie at the output from the start, so it
/// takes a file an earlier export finished there with it, where an export through EffectCraft's encoders,
/// stopped before it writes its output, leaves that file as it was (AD7, AD19). With `allowMissing` those
/// encoders write at the output from the start too.
#[test]
fn a_stopped_hardware_export_leaves_no_movie() {
    let scratch = Scratch::new().unwrap();
    let mut app = started(&scratch).unwrap();
    let earlier: &[u8] = b"a movie an earlier export finished";
    for (name, before, hardware, allowed) in [
        ("stopped.mp4", None, true, false),
        ("over.mp4", Some(earlier), true, false),
        ("software.mp4", Some(earlier), false, false),
        ("allowed.mp4", Some(earlier), false, true),
    ] {
        let output = scratch.path().join(name);
        if let Some(bytes) = before {
            std::fs::write(&output, bytes).unwrap();
        }
        // The whole demo at full size: the stop lands only on a progress beat, and EffectCraft, optimised in
        // the tests as in its own workspace, renders a short quarter-size export's frames between two beats.
        // The export stops at its first frames, so its length costs nothing.
        let request =
            json!({"format": "h264", "output": output.display().to_string(), "hardware": hardware, "allowMissing": allowed, "end": 10, "resolution": "full"});
        let answer = app.request_with_progress("export", request, &mut |done, _, _| done < 2, &mut |_| Ok(()));
        assert!(matches!(answer, Err(CraftError::Cancelled)), "{name}: {answer:?}");
        // A device with no hardware encoder for H.264 declines the option, and the export is EffectCraft's.
        let expected = if allowed || (hardware && has_hardware(VideoCodec::H264)) { None } else { before };
        assert_eq!(
            std::fs::read(&output).ok().as_deref(),
            expected,
            "{name}: no half-written movie is left, and an earlier file only where the export never wrote over it"
        );
    }
}

/// Puts footage in the container and answers it, with the second of the composition its layer starts at.
type Made = fn(&Scratch, &mut EffectCraftApp) -> Result<(PathBuf, f64), String>;

/// Two seconds of a composition whose footage gives a picture for the first second and none after it, which
/// `made` puts in it, in an app of its own: a file the engine once failed to read is refused in that session
/// before its next export starts.
fn with_footage_that_fails_half_way(scratch: &Scratch, made: Made) -> Result<(EffectCraftApp, PathBuf), String> {
    let mut app = scratch.app().map_err(|e| e.to_string())?;
    let (file, start) = made(scratch, &mut app)?;
    let imported = exec(&mut app, "file.import", json!({"paths": [file.display().to_string()]}))?;
    let item = imported.pointer("/items/0").and_then(Value::as_u64).ok_or("the footage is imported")?;
    exec(&mut app, "comp.new", json!({"name": "Shown", "width": 320, "height": 180, "duration": 2, "frameRate": 30}))?;
    exec(&mut app, "layer.addItem", json!({"comp": "Shown", "item": item, "time": start}))?;
    Ok((app, file))
}

/// EffectCraft's own ProRes movie of a solid, the identifiers its second second's frames start with written
/// over, so that its decoder refuses them.
fn a_damaged_movie(scratch: &Scratch, app: &mut EffectCraftApp) -> Result<(PathBuf, f64), String> {
    let movie = scratch.path().join("clip.mov");
    exec(app, "comp.new", json!({"name": "Source", "width": 320, "height": 180, "duration": 2, "frameRate": 30}))?;
    exec(app, "layer.newSolid", json!({"name": "Fill", "color": "#3366aa"}))?;
    export(app, json!({"comp": "Source", "format": "prores", "output": movie.display().to_string()})).map_err(|e| e.to_string())?;
    let mut bytes = std::fs::read(&movie).map_err(|e| e.to_string())?;
    let frames: Vec<usize> = bytes.windows(4).enumerate().filter(|(_, word)| word == b"icpf").map(|(at, _)| at).collect();
    assert_eq!(frames.len(), 60, "the source movie's frames");
    for at in frames.into_iter().skip(30) {
        bytes.get_mut(at..at + 4).ok_or("a frame's identifier")?.fill(b'x');
    }
    std::fs::write(&movie, bytes).map_err(|e| e.to_string())?;
    Ok((movie, 0.0))
}

/// A vector larger than EffectCraft draws one, which its layer shows from the second second on.
fn a_vector_too_large_to_draw(scratch: &Scratch, _: &mut EffectCraftApp) -> Result<(PathBuf, f64), String> {
    let art = scratch.path().join("art.svg");
    let drawing = r#"<svg xmlns="http://www.w3.org/2000/svg" width="30000" height="30000"><rect width="30000" height="30000" fill="red"/></svg>"#;
    std::fs::write(&art, drawing).map_err(|e| e.to_string())?;
    Ok((art, 1.0))
}

/// Choosing hardware encoding changes nothing of what an export promises of its pictures: where footage gives
/// none part way, the movie stops, in the words the software export stops with, and leaves no file at its
/// output. An export that ends before then is a movie either way.
#[test]
fn a_hardware_export_stops_where_footage_gives_no_picture_as_the_software_export_does() {
    for made in [a_damaged_movie as Made, a_vector_too_large_to_draw] {
        let [software, hardware] = [false, true].map(|hardware| {
            let scratch = Scratch::new().unwrap();
            let [whole, stopped] = ["whole.mp4", "stopped.mp4"].map(|name| scratch.path().join(name));
            let request =
                |output: &Path, end: f64| json!({"comp": "Shown", "format": "h264", "output": output.display().to_string(), "end": end, "hardware": hardware});
            let (mut app, _) = with_footage_that_fails_half_way(&scratch, made).unwrap();
            export(&mut app, request(&whole, 0.5)).expect("the footage gives its first pictures");
            let (mut app, file) = with_footage_that_fails_half_way(&scratch, made).unwrap();
            let error = export(&mut app, request(&stopped, 2.0)).expect_err("a movie was made of footage that gives no picture");
            assert!(!stopped.exists(), "hardware {hardware}: the stopped movie stands at its output");
            assert!(matches!(error, CraftError::CommandFailed { .. }), "{error:?}");
            let words = error.to_string();
            assert!(words.contains(&format!("Shown: Could not decode {}", file.display())), "{words}");
            // The two exports' footage differs by its folder alone.
            (words.replace(&scratch.root().display().to_string(), ""), std::fs::read(&whole).unwrap())
        });
        assert_eq!(hardware.0, software.0, "the hardware export's refusal is not the software export's");
        assert_eq!(hardware.1 != software.1, has_hardware(VideoCodec::H264), "the hardware encoder made its movies exactly when the device has one");
    }
}

/// An export the request allows to go on without missing footage makes the whole movie where that footage
/// gives no picture part way, on the hardware encoder as on EffectCraft's: the pictures there are, and frames
/// without one after them.
#[test]
fn a_hardware_export_allowed_to_go_on_renders_past_the_footage_that_gives_no_picture() {
    for (made, shows) in [(a_damaged_movie as Made, true), (a_vector_too_large_to_draw, false)] {
        let scratch = Scratch::new().unwrap();
        let [software, hardware] = [false, true].map(|hardware| {
            let output = scratch.path().join(format!("hardware-{hardware}.mp4"));
            let (mut app, _) = with_footage_that_fails_half_way(&scratch, made).unwrap();
            let request = json!({"comp": "Shown", "format": "h264", "output": output.display().to_string(), "hardware": hardware, "allowMissing": true});
            export(&mut app, request).expect("the export goes on without the pictures");
            output
        });
        assert_eq!(std::fs::read(&hardware).unwrap() != std::fs::read(&software).unwrap(), has_hardware(VideoCodec::H264), "the encoders");
        let (frames, lowest) = lowest_psnr(&software, &hardware).unwrap();
        assert!(frames == 60 && lowest >= D12_DB, "{frames} frames, the lowest PSNR {lowest:.1} dB");
        let (.., pictures) = decoded(&hardware).unwrap();
        assert_eq!(psnr(&pictures[0], &pictures[59]) < D12_DB, shows, "the pictures the footage gave are in the movie, and none stands past them");
    }
}

/// A picture that only an expression samples is one EffectCraft's strict export takes as transparent where it
/// cannot be read, and renders on; the device's encoder makes no such movie (AD7). A device without one
/// declines the option, and the movie is EffectCraft's.
#[test]
fn a_hardware_export_stops_at_a_picture_only_an_expression_samples_where_the_software_export_renders_on() {
    for hardware in [false, true] {
        let scratch = Scratch::new().unwrap();
        let (mut app, file) = with_footage_that_fails_half_way(&scratch, a_damaged_movie).unwrap();
        exec(&mut app, "layer.setSwitch", json!({"comp": "Shown", "layers": ["clip.mov"], "switch": "video", "value": false})).unwrap();
        exec(&mut app, "layer.newSolid", json!({"comp": "Shown", "name": "Reads"})).unwrap();
        let expression = r#"thisComp.layer("clip.mov").sampleImage([160, 90], [10, 10], true, time)[3] * 100"#;
        app.request("set", json!({"comp": "Shown", "layer": "Reads", "path": "transform/opacity", "value": 100, "expression": expression})).unwrap();
        let movie = scratch.path().join("movie.mp4");
        let answer = export(&mut app, json!({"comp": "Shown", "format": "h264", "output": movie.display().to_string(), "hardware": hardware}));
        let stops = hardware && has_hardware(VideoCodec::H264);
        assert_eq!((answer.is_err(), movie.exists()), (stops, !stops), "hardware {hardware}: {answer:?}");
        if let Err(error) = answer {
            assert!(error.to_string().contains(&format!("Could not decode {}", file.display())), "{error}");
        }
    }
}

/// EffectCraft's exporter keeps an output's folder to one export by an exclusive lock on the folder, and a movie the
/// device encodes is not that exporter's: it goes into a folder another export keeps, and leaves its own folder free
/// for another (`docs/background-exports.md`). A device with no hardware encoder for H.264 declines the option, so the
/// same export is refused the first folder and keeps the second.
#[test]
fn a_movie_the_device_encodes_neither_meets_nor_takes_the_exporters_lock_on_its_folder() {
    let scratch = Scratch::new().unwrap();
    let mut app = started(&scratch).unwrap();
    let encodes = has_hardware(VideoCodec::H264);
    let [kept, own] = ["kept", "own"].map(|name| scratch.path().join(name));
    std::fs::create_dir(&kept).unwrap();
    let keeper = std::fs::File::open(&kept).unwrap();
    keeper.try_lock().unwrap();
    let movie = kept.join("movie.mp4");
    let answer = export(&mut app, with(small("h264", &movie), "hardware", json!(true)));
    assert_eq!((answer.is_ok(), movie.is_file()), (encodes, encodes), "into a folder another export keeps: {answer:?}");

    // The whole demo at full size, stopped at the first report that finds the movie begun, as a report may come only
    // a tenth of a second after the last and a short export's end before it.
    let movie = own.join("movie.mp4");
    let request = json!({"format": "h264", "output": movie.display().to_string(), "hardware": true, "end": 10, "resolution": "full"});
    let mut free = None;
    let mut look = |_, _, _| {
        if movie.is_file() {
            free = Some(std::fs::File::open(&own).unwrap().try_lock().is_ok());
        }
        free.is_none()
    };
    let answer = app.request_with_progress("export", request, &mut look, &mut |_| Ok(()));
    assert_eq!(free, Some(encodes), "whether another export could take the folder the movie was going into: {answer:?}");
}

#[test]
fn the_option_is_a_boolean() {
    let scratch = Scratch::new().unwrap();
    let mut app = started(&scratch).unwrap();
    let request = with(small("h264", &scratch.path().join("x.mp4")), "hardware", json!("yes"));
    assert_eq!(export(&mut app, request).unwrap_err().to_string(), "`export`: `hardware` must be a bool");
}

/// An export that chose hardware encoding is still run by the render runner, so it lists every file
/// the export may write — the movie and the render log beside it — through the progress call's
/// lister before it writes any of them (AD19).
#[test]
fn a_hardware_export_lists_the_files_it_may_write_before_writing_them() {
    let scratch = Scratch::new().unwrap();
    let mut app = started(&scratch).unwrap();
    let movie = scratch.path().join("listed.mp4");
    let mut listed = Vec::new();
    let mut written_while_listing = false;
    app.request_with_progress("export", with(small("h264", &movie), "hardware", json!(true)), &mut |_, _, _| true, &mut |paths: &[PathBuf]| {
        written_while_listing |= movie.exists();
        listed.extend_from_slice(paths);
        Ok(())
    })
    .unwrap();
    assert!(listed.contains(&movie), "the movie was not listed: {listed:?}");
    let log = movie.with_file_name("listed_RenderLog.txt");
    assert!(listed.contains(&log), "the render log was not listed: {listed:?}");
    assert!(!written_while_listing, "the movie stood written before the listing was over");
    assert!(movie.exists(), "and the export did write the movie");
}

/// Writes `seconds` of a 440 Hz tone as a 48 kHz 16-bit stereo WAV.
fn write_tone(path: &Path, seconds: usize) -> Result<(), String> {
    let samples = 48_000 * seconds;
    let mut data = Vec::with_capacity(samples * 4);
    for n in 0..samples {
        let sample = ((n as f64 * 440.0 * std::f64::consts::TAU / 48_000.0).sin() * 12_000.0) as i16;
        data.extend_from_slice(&sample.to_le_bytes());
        data.extend_from_slice(&sample.to_le_bytes());
    }
    let mut wav = Vec::new();
    wav.extend_from_slice(b"RIFF");
    wav.extend_from_slice(&(36 + data.len() as u32).to_le_bytes());
    wav.extend_from_slice(b"WAVEfmt ");
    wav.extend_from_slice(&16u32.to_le_bytes());
    wav.extend_from_slice(&1u16.to_le_bytes());
    wav.extend_from_slice(&2u16.to_le_bytes());
    wav.extend_from_slice(&48_000u32.to_le_bytes());
    wav.extend_from_slice(&192_000u32.to_le_bytes());
    wav.extend_from_slice(&4u16.to_le_bytes());
    wav.extend_from_slice(&16u16.to_le_bytes());
    wav.extend_from_slice(b"data");
    wav.extend_from_slice(&(data.len() as u32).to_le_bytes());
    wav.extend_from_slice(&data);
    std::fs::write(path, wav).map_err(|e| e.to_string())
}

/// The demo project with a second of the tone laid in its active composition, from its start.
fn with_sound(scratch: &Scratch) -> Result<EffectCraftApp, String> {
    let mut app = started(scratch)?;
    let tone = scratch.path().join("tone.wav");
    write_tone(&tone, 1)?;
    let imported = app.request("exec", json!({"command": "file.import", "params": {"paths": [tone.display().to_string()]}})).map_err(|e| e.to_string())?;
    let item = imported.pointer("/items/0").and_then(Value::as_u64).ok_or("the tone is imported")?;
    let info = app.request("info", json!({})).map_err(|e| e.to_string())?;
    let comp = info.pointer("/activeComp/id").and_then(Value::as_u64).ok_or("an active composition")?;
    app.request("exec", json!({"command": "layer.addItem", "params": {"comp": comp, "item": item, "time": 0.0}})).map_err(|e| e.to_string())?;
    Ok(app)
}

/// The loudness of the first `seconds` of the movie's sound, in dB below full scale, or `None` without sound.
fn loudness(path: &Path, seconds: f64) -> Option<f64> {
    let footage = effectcraft_media::probe(path.display().to_string()).ok()?;
    if !footage.has_audio {
        return None;
    }
    let samples = MediaPool::new().audio(ItemId(1), &footage, Tick::from_seconds_f64(0.0), (48_000.0 * seconds) as usize, 48_000)?;
    let energy = samples.iter().map(|&s| f64::from(s).powi(2)).sum::<f64>() / samples.len().max(1) as f64;
    Some(10.0 * energy.log10())
}

#[test]
fn a_movie_with_sound_has_the_sound_and_the_pictures_of_the_software_export() {
    let scratch = Scratch::new().unwrap();
    let mut app = with_sound(&scratch).unwrap();
    let (software, hardware) = (scratch.path().join("software.mp4"), scratch.path().join("hardware.mp4"));
    let request = with(small("h264", &software), "end", json!(1.0));
    let plain = export(&mut app, request.clone()).unwrap();
    let chosen = with(with(request, "output", json!(hardware.display().to_string())), "hardware", json!(true));
    let answer = export(&mut app, chosen).unwrap();
    // The sound is the hardware path's too: a movie whose sound it could not make would fall back whole, and
    // the levels below would hold for that software export as well.
    let same = std::fs::read(&software).unwrap() == std::fs::read(&hardware).unwrap();
    assert_eq!(!same, has_hardware(VideoCodec::H264), "the movie with sound came from the hardware encoder exactly when the device has one");
    let (expected, actual) =
        (loudness(&software, 0.8).expect("the software export has sound"), loudness(&hardware, 0.8).expect("the hardware export has sound"));
    eprintln!("the sound's level: {expected:.1} dB in the software export, {actual:.1} dB in the hardware export");
    assert!((expected - actual).abs() < 1.5, "{expected} against {actual}");
    let (frames, lowest) = lowest_psnr(&software, &hardware).unwrap();
    assert!(lowest >= D12_DB);
    timed_as_the_software_export(&plain, &answer, frames, VideoCodec::H264).unwrap();
    let (a, b) = (effectcraft_media::probe(software.display().to_string()).unwrap(), effectcraft_media::probe(hardware.display().to_string()).unwrap());
    assert!((a.duration.seconds() - b.duration.seconds()).abs() < 0.05, "{} against {}", a.duration.seconds(), b.duration.seconds());
}

/// A template of a solid's colour, made inside the container with the app's own commands: a 256 x 144
/// composition of one second, big enough for the hardware encoder to take.
fn a_template(scratch: &Scratch) -> Result<PathBuf, String> {
    let template = scratch.path().join("solid.ectemplate");
    let mut app = scratch.app().map_err(|e| e.to_string())?;
    let mut exec = |command: &str, params: Value| exec(&mut app, command, params);
    exec("comp.new", json!({"name": "Solid", "width": 256, "height": 144, "duration": 1.0, "frameRate": 30}))?;
    exec("layer.newSolid", json!({"comp": 1, "name": "Bg", "color": "#223344"}))?;
    exec("effect.apply", json!({"layers": ["Bg"], "effect": "fill"}))?;
    exec("essential.addProperty", json!({"comp": 1, "layer": "Bg", "path": "effects/#1/color", "name": "Colour"}))?;
    exec("essential.exportTemplate", json!({"comp": 1, "path": template.display().to_string()}))?;
    Ok(template)
}

/// `template.render` of the template, writing `output` as `request` says.
fn render_template(app: &mut EffectCraftApp, template: &Path, request: Value) -> Result<Value, CraftError> {
    let params = json!({"template": template.display().to_string(), "values": {"Colour": "#aa3300"}, "output": request});
    app.request_with_progress("template.render", params, &mut |_, _, _| true, &mut |_| Ok(()))
}

/// A template render's `output` is an export's request, so its choice of hardware is read the same way:
/// the movie is the hardware encoder's exactly when `output` sets `hardware` and the device has the
/// encoder, and the render after it, which does not set it, is the software one.
#[test]
fn a_template_render_whose_output_sets_hardware_is_encoded_in_hardware() {
    let scratch = Scratch::new().unwrap();
    let template = a_template(&scratch).unwrap();
    let mut app = scratch.app().unwrap();
    let paths = ["a.mp4", "b.mp4", "c.mp4"].map(|name| scratch.path().join(name));
    let [software, hardware, after] = &paths;
    let request = |output: &Path| json!({"format": "h264", "output": output.display().to_string(), "end": 0.5});
    render_template(&mut app, &template, request(software)).unwrap();
    render_template(&mut app, &template, with(request(hardware), "hardware", json!(true))).unwrap();
    render_template(&mut app, &template, request(after)).unwrap();
    let read = |path: &Path| std::fs::read(path).unwrap();
    assert_eq!(read(software), read(after), "a render that did not set hardware after one that did is the software render");
    assert_eq!(read(software) != read(hardware), has_hardware(VideoCodec::H264), "the movie came from the hardware encoder exactly when the device has one");
    assert!(lowest_psnr(software, hardware).unwrap().1 >= D12_DB);
}

/// The choice is the `output`'s, not the call's: a `hardware` beside `output` is no field of the call.
#[test]
fn a_template_render_reads_its_hardware_choice_from_output_alone() {
    let scratch = Scratch::new().unwrap();
    let template = a_template(&scratch).unwrap();
    let mut app = scratch.app().unwrap();
    let params =
        json!({"template": template.display().to_string(), "hardware": true, "output": {"output": scratch.path().join("x.mp4").display().to_string()}});
    let refused = app.request_with_progress("template.render", params, &mut |_, _, _| true, &mut |_| Ok(())).unwrap_err();
    assert!(refused.to_string().starts_with("`template.render`: unknown parameter(s) `hardware`; it takes "), "{refused}");
}

#[test]
fn a_template_render_whose_hardware_is_not_a_boolean_is_refused() {
    let scratch = Scratch::new().unwrap();
    let template = a_template(&scratch).unwrap();
    let mut app = scratch.app().unwrap();
    let request = json!({"output": scratch.path().join("x.mp4").display().to_string(), "hardware": "yes"});
    assert_eq!(render_template(&mut app, &template, request).unwrap_err().to_string(), "`export`: `hardware` must be a bool");
}
