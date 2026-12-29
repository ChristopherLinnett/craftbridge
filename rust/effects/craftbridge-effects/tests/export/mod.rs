//! The acceptance of plan §28 T9 to T16 and T22 as a property of the plugin: an `export` writes what
//! the command line's `render` writes on the same inputs, and a cancelled export leaves no output.
//!
//! D-12 asks that an encoded export match the command line's in frame count, size and, frame by
//! frame, within 40 dB. These tests hold every output to the stronger relation that implies: the
//! same files with the same bytes. The command line and the plugin run the same encoders on the
//! same machine, and no encoder writes a time, a host name or a random id; what a file's bytes do
//! depend on is the size of the thread pool the export runs on (the WebM muxer's clusters), which
//! `oracle_in` hands the command line as the plugin's own. A build whose encoder differed between
//! runs would fail here, and the corpus's D-12 comparison (the conformance runner) is where such a
//! difference is measured.

mod kill;
mod missing_effects;

use super::common::Scratch;
use super::{cli, cli_run, scrub, scrubbed, steps_document};
use craftbridge_core::{CancelToken, CraftError, Engine, GpuChoice};
use craftbridge_effects::RenderRequest;
use effectcraft_automation::confine::{Access, Confinement};
use effectcraft_engine::project::render_queue::OutputFormat;
use serde_json::{Value, json};
use std::collections::{BTreeMap, BTreeSet};
use std::io;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

/// The refusal of a render request that sets both `queue` and `hardware`, for an `export` and for a
/// template's `output` alike.
pub(super) const QUEUED_HARDWARE: &str = "`export`: `queue` cannot be set with `hardware`: a queued render encodes through the render queue and its own encoders, never the device's hardware encoder";

/// One flag of the command line's `render` and the request field that stands for it.
type Flag = (&'static str, &'static str, Value);

/// A short, small slice of the demo project: half a second at a quarter of its size.
fn small() -> Vec<Flag> {
    vec![("--end", "end", json!(0.5)), ("--resolution", "resolution", json!("quarter"))]
}

/// The command line's arguments for these flags: a flag with a text or number value, or a bare
/// flag for `true`.
fn cli_flags(flags: &[Flag]) -> Vec<String> {
    let mut args = Vec::new();
    for (flag, _, value) in flags {
        args.push((*flag).to_string());
        match value {
            Value::Bool(_) => {}
            Value::String(text) => args.push(text.clone()),
            other => args.push(other.to_string()),
        }
    }
    args
}

fn request_of(flags: &[Flag], output: &Path) -> Value {
    let mut request = serde_json::Map::new();
    for (_, key, value) in flags {
        request.insert((*key).to_string(), value.clone());
    }
    request.insert("output".to_string(), json!(output.display().to_string()));
    Value::Object(request)
}

/// Every file in `dir`, by name; the folders beside them (the engine's own working folders) are not output.
fn files_in(dir: &Path) -> Result<BTreeMap<String, Vec<u8>>, String> {
    let mut files = BTreeMap::new();
    for entry in std::fs::read_dir(dir).map_err(|e| format!("{}: {e}", dir.display()))? {
        let path = entry.map_err(|e| e.to_string())?.path();
        if !path.is_file() {
            continue;
        }
        let name = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
        files.insert(name, std::fs::read(&path).map_err(|e| format!("{}: {e}", path.display()))?);
    }
    Ok(files)
}

/// Whether two output folders hold the same files with the same bytes, naming what differs.
pub(super) fn same_files(plugin: &Path, command_line: &Path) -> Result<usize, String> {
    let (ours, theirs) = (files_in(plugin)?, files_in(command_line)?);
    if ours.keys().ne(theirs.keys()) {
        return Err(format!("the plugin wrote {:?}, the command line {:?}", ours.keys().collect::<Vec<_>>(), theirs.keys().collect::<Vec<_>>()));
    }
    if ours.is_empty() {
        return Err("neither wrote anything".to_string());
    }
    for (name, bytes) in &ours {
        if theirs.get(name) != Some(bytes) {
            return Err(format!("{name} differs from the command line's: {} bytes against {}", bytes.len(), theirs.get(name).map_or(0, Vec::len)));
        }
    }
    Ok(ours.len())
}

/// An export's answer with what no two runs share, how long the render took (`seconds`) and where that
/// time went (`timing` and its one line, `timingSummary`), each replaced by one marker where it holds a
/// value: the answers are then compared on everything else, and still on which of these each side gives.
pub(super) fn run_times_marked(answer: &mut Value) {
    let Some(item) = answer.pointer_mut("/rendered/0").and_then(Value::as_object_mut) else { return };
    for key in ["seconds", "timing", "timingSummary"] {
        if let Some(value) = item.get_mut(key).filter(|value| !value.is_null()) {
            *value = json!("<RUN>");
        }
    }
}

/// `request` with `hardware` set.
fn with_hardware(mut request: Value) -> Value {
    if let Value::Object(fields) = &mut request {
        fields.insert("hardware".to_string(), Value::Bool(true));
    }
    request
}

/// The engine an app crate's constructor makes: started in the app's folders, so it keeps the journal
/// that a cancelled export's files are deleted by.
fn start_engine(scratch: &Scratch) -> Result<Engine, String> {
    let engine = Engine::start_in(&scratch.folders, scratch.app().map_err(|e| e.to_string())?, GpuChoice::CpuOnly).map_err(|e| e.to_string())?;
    engine.request("exec", json!({"command": "file.openDemoProject"})).map_err(|e| format!("the demo project opens: {e}"))?;
    Ok(engine)
}

/// [`start_engine`]'s, with a composition of small frames, ten for each of `seconds`, and an item of the queue that
/// renders it to each of `outputs`, in the format named with it.
fn engine_with_queued(scratch: &Scratch, seconds: u32, outputs: &[(PathBuf, &str)]) -> Result<Engine, String> {
    let engine = start_engine(scratch)?;
    let long = json!({"name": "Many", "width": 16, "height": 16, "frameRate": 10, "duration": seconds});
    let items = outputs.iter().map(|(output, format)| ("renderQueue.add", json!({"comp": "Many", "output": output.display().to_string(), "format": format})));
    for (command, params) in std::iter::once(("comp.new", long)).chain(items) {
        engine.request("exec", json!({"command": command, "params": params})).map_err(|error| format!("{command}: {error}"))?;
    }
    Ok(engine)
}

/// What the plugin's `export` answered and heard as progress, and the files of the watched folder
/// when it was asked to stop.
struct Exported {
    answer: Result<Value, CraftError>,
    reports: Vec<(u64, u64)>,
    at_cancel: Vec<String>,
}

/// The names of the files in `dir`, or none when it cannot be read.
fn names_in(dir: &Path) -> Vec<String> {
    let entries = std::fs::read_dir(dir).into_iter().flatten().flatten();
    entries.filter(|entry| entry.path().is_file()).map(|entry| entry.file_name().to_string_lossy().into_owned()).collect()
}

/// The names of the files exports are rendering below `dir`: each lies in a folder of its export's own there
/// until it is whole.
fn rendering_in(dir: &Path) -> Vec<String> {
    let below = entries_under(dir, &[]).unwrap_or_default();
    let own = below.iter().filter(|path| path.to_string_lossy().starts_with(".craftbridge-export-") && dir.join(path).is_file());
    own.filter_map(|path| path.file_name().map(|name| name.to_string_lossy().into_owned())).collect()
}

/// Run `export`; with `stop_at`, cancel it once that percent of its frames are done, noting the files
/// it is rendering below the folder at that moment, which the stop must remove. It has [`ANSWER_WITHIN`] to answer: an
/// export waits for the memory of one that is under way, which a test may hold until this one has answered, and then
/// neither would ever end.
fn export(engine: &Engine, request: Value, cancel: &CancelToken, stop_at: Option<(&Path, u64)>) -> Exported {
    let begun = std::time::Instant::now();
    let asked = request.to_string();
    let waited_out = Arc::new(AtomicBool::new(false));
    let waits_out = waited_out.clone();
    let reports = Arc::new(Mutex::new(Vec::new()));
    let at_cancel = Arc::new(Mutex::new(Vec::new()));
    let (heard, seen) = (reports.clone(), at_cancel.clone());
    let token = cancel.clone();
    let watched = stop_at.map(|(dir, percent)| (dir.to_path_buf(), percent));
    let answer = engine.request_with_progress(
        "export",
        request,
        move |done, total, _| {
            if let Ok(mut heard) = heard.lock() {
                heard.push((done, total));
            }
            if begun.elapsed() > ANSWER_WITHIN {
                waits_out.store(true, Ordering::SeqCst);
                token.cancel();
            }
            if let Some((dir, percent)) = &watched
                && total > 0
                && done * 100 >= total * percent
                && !token.is_cancelled()
            {
                if let Ok(mut seen) = seen.lock() {
                    *seen = rendering_in(dir);
                }
                token.cancel();
            }
        },
        cancel,
    );
    assert!(!waited_out.load(Ordering::SeqCst), "the export of {asked} had no answer within {ANSWER_WITHIN:?}: does it wait for one this test holds?");
    let reports = reports.lock().map(|r| r.clone()).unwrap_or_default();
    let at_cancel = at_cancel.lock().map(|r| r.clone()).unwrap_or_default();
    Exported { answer, reports, at_cancel }
}

/// One export on both sides, from the demo project, with the same flags: the files and the answer's
/// comp and output must match.
fn parity(flags: &[Flag], file: &str) -> Result<usize, String> {
    let scratch = Scratch::new().map_err(|e| e.to_string())?;
    let (cli_out, plugin_out) = (scratch.root().join("cli-out"), scratch.path().join("plugin-out"));
    for dir in [&cli_out, &plugin_out] {
        std::fs::create_dir(dir).map_err(|e| e.to_string())?;
    }
    let out = cli_out.join(file).display().to_string();
    let mut args: Vec<String> = ["render", "--json", "--out", out.as_str()].map(String::from).to_vec();
    args.extend(cli_flags(flags));
    let run = cli(scratch.root(), &args.iter().map(String::as_str).collect::<Vec<_>>())?;
    let mut command_line = run.doc()?;

    let engine = start_engine(&scratch)?;
    let exported = export(&engine, request_of(flags, &plugin_out.join(file)), &CancelToken::new(), None);
    engine.close().map_err(|e| e.to_string())?;
    let mut plugin = exported.answer.map_err(|e| format!("the plugin's export failed: {e}"))?;

    run_times_marked(&mut command_line);
    run_times_marked(&mut plugin);
    scrub(&mut command_line, &[&cli_out]);
    scrub(&mut plugin, &[&plugin_out]);
    if plugin != command_line {
        return Err(format!("the answers differ: {plugin} against {command_line}"));
    }
    same_files(&plugin_out, &cli_out)
}

#[test]
fn every_format_exports_what_the_command_line_exports() {
    let with = |extra: Vec<Flag>| {
        let mut flags = small();
        flags.extend(extra);
        flags
    };
    let format = |name: &'static str| -> Flag { ("--format", "format", json!(name)) };
    let cases: Vec<(&str, Vec<Flag>)> = vec![
        ("h264.mp4", with(vec![format("h264")])),
        (
            "hevc.mp4",
            with(vec![
                format("hevc"),
                ("--profile", "profile", json!("main")),
                ("--keyint", "keyint", json!(12)),
                ("--rate-control", "rateControl", json!("quality")),
                ("--video-quality", "videoQuality", json!(60)),
            ]),
        ),
        ("av1.mp4", with(vec![format("av1")])),
        ("prores.mov", with(vec![format("prores"), ("--prores", "prores", json!("standard"))])),
        ("uncompressed.mov", with(vec![format("uncompressed")])),
        ("vp9.webm", with(vec![format("webm"), ("--bitrate", "bitrate", json!(900))])),
        (
            "webm-av1.webm",
            with(vec![
                format("webm"),
                ("--webm-codec", "webmCodec", json!("av1")),
                ("--audio-bitrate", "audioBitrate", json!(96)),
                ("--opus-app", "opusApp", json!("voice")),
            ]),
        ),
        ("png.png", with(vec![format("png"), ("--channels", "channels", json!("rgba"))])),
        ("jpeg.jpg", with(vec![format("jpeg"), ("--jpeg-quality", "jpegQuality", json!(70))])),
        ("tiff.tif", with(vec![format("tiff")])),
        ("exr.exr", with(vec![format("exr"), ("--exr-compression", "exrCompression", json!("zip")), ("--exr-depth", "exrDepth", json!("half"))])),
        ("tga.tga", with(vec![format("tga")])),
        ("gif.gif", with(vec![format("gif")])),
        ("audio.wav", with(vec![format("wav")])),
        ("audio.aif", with(vec![format("aiff")])),
        // No `--format`: the extension names it, and with no extension the default template's does.
        ("by-extension.gif", small()),
        ("no-extension", small()),
        // `--scale`, the command line's other name for `--resolution`.
        ("scale.mp4", vec![("--end", "end", json!(0.5)), ("--scale", "scale", json!("quarter"))]),
        // The range and rate flags.
        (
            "range.mp4",
            vec![
                ("--start", "start", json!(0.1)),
                ("--end", "end", json!(0.4)),
                ("--fps", "fps", json!(10)),
                ("--resolution", "resolution", json!(0.25)),
                ("--quality", "quality", json!("draft")),
            ],
        ),
        ("comp.mp4", with(vec![("--comp", "comp", json!("EffectCraft Intro")), ("--audio", "audio", json!("off"))])),
        ("work-area.mp4", vec![("--work-area", "workArea", json!(true)), ("--resolution", "resolution", json!("quarter"))]),
    ];
    // A format the pin's render offers and no case exercises is a format never compared: a pin
    // that adds one fails here until it has a case.
    let exercised: BTreeSet<&str> = cases
        .iter()
        .flat_map(|(_, flags)| flags)
        .filter(|(flag, ..)| *flag == "--format")
        .filter_map(|(.., value)| value.as_str())
        .filter_map(OutputFormat::from_name)
        .map(OutputFormat::label)
        .collect();
    let offered: BTreeSet<&str> = OutputFormat::ALL.into_iter().map(OutputFormat::label).collect();
    assert_eq!(exercised, offered, "every export format of the pin has a case");
    let mut failures = Vec::new();
    for (file, flags) in &cases {
        match parity(flags, file) {
            Ok(written) => assert!(written >= 1),
            Err(why) => failures.push(format!("{file}: {why}")),
        }
    }
    assert!(failures.is_empty(), "exports that differ from the command line's: {failures:#?}");
}

/// The queue T16 renders: a small comp and three items of different formats, outputs in `dir`; the
/// second is unqueued, so only the first and the third render.
fn queue_steps(dir: &Path) -> Vec<(String, Value)> {
    let item = |file: &str, format: &str| ("renderQueue.add".to_string(), json!({"comp": 1, "format": format, "output": dir.join(file).display().to_string()}));
    vec![
        ("comp.new".to_string(), json!({"name": "Q", "width": 96, "height": 64, "duration": 0.5, "frameRate": 10})),
        ("layer.newSolid".to_string(), json!({"comp": 1, "name": "Bg"})),
        item("first.mp4", "h264"),
        item("unqueued.png", "png"),
        ("renderQueue.setRender".to_string(), json!({"index": 2, "render": false})),
        item("third.gif", "gif"),
    ]
}

#[test]
fn the_projects_own_queue_exports_as_the_command_lines_queue() {
    let scratch = Scratch::new().expect("a scratch folder");
    let (cli_out, plugin_out) = (scratch.root().join("cli-out"), scratch.path().join("plugin-out"));
    std::fs::create_dir(&cli_out).expect("the command line's folder");
    std::fs::create_dir(&plugin_out).expect("the plugin's folder");
    let mut steps = queue_steps(&cli_out);
    steps.push(("file.saveAs".to_string(), json!({"path": scratch.root().join("q.ecproj").display().to_string()})));
    cli_run(scratch.root(), &steps).expect("the command line ran").doc().expect("the command line saved its queue");
    let command_line = cli(scratch.root(), &["render", "--json", "--project", &scratch.root().join("q.ecproj").display().to_string(), "--queue"])
        .expect("the command line ran")
        .doc()
        .expect("the command line rendered its queue");

    let engine = Engine::start(scratch.app().expect("the app starts"), GpuChoice::CpuOnly).expect("the engine starts");
    engine.request("run", json!({"steps": steps_document(&queue_steps(&plugin_out))})).expect("the plugin's queue is set up");
    let exported = export(&engine, json!({"queue": true}), &CancelToken::new(), None);
    engine.close().expect("the engine closes");
    let plugin = exported.answer.expect("the queue renders");

    let comps =
        |doc: &Value| -> Vec<String> { doc["rendered"].as_array().into_iter().flatten().filter_map(|item| item["comp"].as_str().map(String::from)).collect() };
    assert_eq!(comps(&plugin), comps(&command_line), "the same items rendered");
    assert_eq!(comps(&plugin).len(), 2);
    let outputs = |doc: &Value, dir: &Path| -> Vec<Value> {
        doc["rendered"].as_array().into_iter().flatten().map(|item| scrubbed(item["output"].as_str().unwrap_or(""), &[dir])).collect()
    };
    assert_eq!(outputs(&plugin, &plugin_out), outputs(&command_line, &cli_out));
    assert_eq!(outputs(&plugin, &plugin_out), [json!("<DIR>/first.mp4"), json!("<DIR>/third.gif")], "the queued items, in the queue's order");
    assert_eq!(same_files(&plugin_out, &cli_out).expect("the queue's files are the command line's"), 2);
}

/// A small composition with a hole cut in its one solid, and the Content-Aware Fill of it that writes
/// into `dir`: the steps both sides run, the fill last.
fn fill_steps(dir: &Path) -> Vec<(String, Value)> {
    vec![
        ("comp.new".to_string(), json!({"name": "F", "width": 48, "height": 32, "duration": 0.4, "frameRate": 10})),
        ("layer.newSolid".to_string(), json!({"comp": 1, "name": "Bg"})),
        ("layer.addMask".to_string(), json!({"rect": [20.0, 10.0, 8.0, 8.0], "mode": "subtract"})),
        ("contentFill.generate".to_string(), json!({"layer": 1, "outputDir": dir.display().to_string(), "method": "edgeBlend"})),
    ]
}

#[test]
fn a_fill_answers_and_writes_what_the_command_lines_fill_does() {
    let scratch = Scratch::new().expect("a scratch folder");
    let (cli_out, plugin_out) = (scratch.root().join("cli-fill"), scratch.path().join("plugin-fill"));
    // The command line waits for the fill, which its `run` otherwise leaves to the background.
    let mut steps = fill_steps(&cli_out);
    if let Some((_, params)) = steps.last_mut() {
        params["wait"] = json!(true);
    }
    let mut command_line = cli_run(scratch.root(), &steps).expect("the command line ran").doc().expect("the command line printed its document");
    let mut command_line = command_line.as_array_mut().and_then(|steps| steps.pop()).expect("the fill's result is the last step's");

    let engine = Engine::start(scratch.app().expect("the app starts"), GpuChoice::CpuOnly).expect("the engine starts");
    let mut plugin_steps = fill_steps(&plugin_out);
    let (_, fill) = plugin_steps.pop().expect("the fill is the last step");
    engine.request("run", json!({"steps": steps_document(&plugin_steps)})).expect("the plugin's project is built");
    let mut plugin = engine.request_with_progress("contentFill.generate", fill, |_, _, _| {}, &CancelToken::new()).expect("the plugin's fill runs");
    engine.close().expect("the engine closes");
    scrub(&mut plugin, &[&plugin_out]);
    scrub(&mut command_line["result"], &[&cli_out]);
    assert_eq!(plugin, command_line["result"], "the fill's answers differ");
    assert_eq!(plugin["frames"], json!(4));
    assert_eq!(same_files(&plugin_out, &cli_out).expect("the fills' files are the command line's"), 4);
}

/// A fill writes only inside the container, whether or not the engine keeps a journal: a folder
/// outside it, one in the bundle the app may only read, one named relative to the process, the one
/// the command picks for a project with no file (in the system's temporary folder), and a frame that
/// is a link out of the container are each refused in the confinement's own words, before anything
/// is listed, started or written.
#[test]
fn a_fill_is_refused_any_folder_or_frame_outside_the_container_before_anything_is_written() {
    let scratch = Scratch::with_bundle().expect("a scratch folder with a bundle");
    let (bundle, outside) = (scratch.bundle().expect("the bundle").to_path_buf(), scratch.outside().to_path_buf());
    let victim = outside.join("victim.png");
    std::fs::write(&victim, b"not the app's").expect("a file outside the container");
    let linked = scratch.path().join("linked");
    std::fs::create_dir(&linked).expect("a folder of an earlier fill");
    std::os::unix::fs::symlink(&victim, linked.join("fill_00000.png")).expect("its first frame made a link out of the container");
    let shown = |path: &Path| path.display().to_string();
    let unsaved = std::env::temp_dir().join("effectcraft-fill").join("Bg_Fill_1");
    let cases = [
        (Some(shown(&outside.join("fill"))), shown(&outside.join("fill"))),
        (Some(shown(&bundle.join("fill"))), shown(&bundle.join("fill"))),
        (Some("fill".to_string()), "fill".to_string()),
        (None, shown(&unsaved)),
        (Some(shown(&linked)), shown(&linked.join("fill_00000.png"))),
    ];
    let write_roots = [scratch.path().to_path_buf()];
    let confinement = Confinement::new(&[], &write_roots).expect("the confinement builds");
    for journal in [true, false] {
        for (folder, refused_at) in &cases {
            let app = scratch.app().expect("the app starts");
            let engine = if journal { Engine::start_in(&scratch.folders, app, GpuChoice::CpuOnly) } else { Engine::start(app, GpuChoice::CpuOnly) }
                .expect("the engine starts");
            let mut steps = fill_steps(scratch.path());
            steps.pop();
            engine.request("run", json!({"steps": steps_document(&steps)})).expect("the project is built");
            let mut fill = json!({"layer": 1});
            if let Some(folder) = folder {
                fill["outputDir"] = json!(folder);
            }
            let refused = engine.request_with_progress("contentFill.generate", fill, |_, _, _| {}, &CancelToken::new());
            let jobs = engine.request("exec", json!({"command": "jobs.list"})).expect("the jobs list");
            engine.close().expect("the engine closes");
            let words = confinement.check(refused_at, Access::Write).expect_err("the confinement refuses it").to_string();
            assert_eq!(refused, Err(CraftError::io(words)), "journal {journal}, folder {folder:?}");
            assert_eq!((&jobs["running"], &jobs["finished"]), (&json!([]), &json!([])), "a fill started: {jobs}");
            assert!(!outside.join("fill").exists() && !bundle.join("fill").exists(), "a folder was made outside the container");
            assert_eq!(std::fs::read(&victim).expect("the file outside reads"), b"not the app's", "a frame was written through the link");
            assert_eq!(std::fs::read_dir(&linked).expect("the folder reads").count(), 1, "a frame was written beside the link");
        }
    }
    assert!(!Path::new("fill").exists(), "a frame was written into the process's own folder");
}

/// Every file in the container, by its path inside it, bar the app's own working folders, which the
/// engine keeps its settings and caches in: what an export could have left behind.
pub(super) fn outputs_in(scratch: &Scratch) -> Result<Vec<PathBuf>, String> {
    contents_in(scratch).map(|(files, _)| files)
}

/// Every file and every folder in the container, each by its path inside it, bar the app's own
/// working folders and what they hold: the files, then the folders.
pub(super) fn contents_in(scratch: &Scratch) -> Result<(Vec<PathBuf>, Vec<PathBuf>), String> {
    let working = scratch.folders.working().map(|(_, folder)| folder.to_path_buf());
    let found = walk(scratch.path(), &mut |path| !working.iter().any(|folder| folder == path))?;
    let (folders, files): (Vec<_>, Vec<_>) = found.into_iter().partition(|(_, is_folder)| *is_folder);
    let paths = |entries: Vec<(PathBuf, bool)>| entries.into_iter().map(|(path, _)| path).collect();
    Ok((paths(files), paths(folders)))
}

/// Every file and folder under `root` but those in `skip` and below them, by its path inside `root`,
/// sorted.
pub(super) fn entries_under(root: &Path, skip: &[&PathBuf]) -> Result<Vec<PathBuf>, String> {
    Ok(walk(root, &mut |path| !skip.iter().any(|skipped| skipped.as_path() == path))?.into_iter().map(|(path, _)| path).collect())
}

/// Every file and folder under `root` that `keep` keeps, asked with its whole path as it is listed, and below
/// none it does not, each by its path inside `root` and whether it is a folder, sorted.
///
/// An export another process runs makes and removes its folders and files while this reads them. So an entry is
/// read as it is listed, and one that is gone by then is not there: it is left out, with its name. A `root`
/// that is not there is an error.
fn walk(root: &Path, keep: &mut dyn FnMut(&Path) -> bool) -> Result<Vec<(PathBuf, bool)>, String> {
    let told = |path: &Path, error: io::Error| format!("{}: {error}", path.display());
    let mut found = Vec::new();
    // The folder read now, last, and those it lies in.
    let mut folders = vec![(root.to_path_buf(), std::fs::read_dir(root).map_err(|error| told(root, error))?)];
    while let Some((folder, entries)) = folders.last_mut() {
        let Some(entry) = entries.next() else {
            folders.pop();
            continue;
        };
        let path = entry.map_err(|error| told(folder, error))?.path();
        if !keep(&path) {
            continue;
        }
        let entries = match std::fs::read_dir(&path) {
            Ok(entries) => Some(entries),
            Err(error) if error.kind() == io::ErrorKind::NotADirectory => None,
            // A link to nothing is there, though what it names is not.
            Err(error) if error.kind() == io::ErrorKind::NotFound && path.symlink_metadata().is_ok() => None,
            Err(error) if error.kind() == io::ErrorKind::NotFound => continue,
            Err(error) => return Err(told(&path, error)),
        };
        found.push((path.strip_prefix(root).map_err(|e| e.to_string())?.to_path_buf(), entries.is_some()));
        folders.extend(entries.map(|entries| (path, entries)));
    }
    found.sort();
    Ok(found)
}

/// What is removed as the walk lists it is left out, a folder with all it holds and a file alike, while what is
/// still there is answered, a link to nothing among it; and a root that is not there is an error.
#[test]
fn a_walk_leaves_out_what_is_gone_as_it_is_listed() {
    let folder = tempfile::tempdir().expect("a scratch folder");
    let root = folder.path().join("root");
    for made in ["goes/deep", "stays"] {
        std::fs::create_dir_all(root.join(made)).expect("a folder");
    }
    for file in ["goes/deep/1.png", "stays/2.png", "goes.png", "stays.png"] {
        std::fs::write(root.join(file), b"a frame").expect("a file");
    }
    std::os::unix::fs::symlink(root.join("nothing"), root.join("link")).expect("a link to nothing");
    let listed = |remove: bool| {
        walk(&root, &mut |path| {
            if remove && path == root.join("goes") {
                std::fs::remove_dir_all(path).expect("the folder goes");
            } else if remove && path == root.join("goes.png") {
                std::fs::remove_file(path).expect("the file goes");
            }
            true
        })
        .map(|found| found.into_iter().map(|(path, is_folder)| (path.display().to_string(), is_folder)).collect::<Vec<_>>())
    };
    let named = |paths: &[(&str, bool)]| Ok(paths.iter().map(|(path, is_folder)| ((*path).to_string(), *is_folder)).collect::<Vec<_>>());
    let stays = [("link", false), ("stays", true), ("stays/2.png", false), ("stays.png", false)];
    let goes = [("goes", true), ("goes.png", false), ("goes/deep", true), ("goes/deep/1.png", false)];
    let mut all = [goes, stays].concat();
    all.sort_by_key(|(path, _)| PathBuf::from(path));
    assert_eq!(listed(false), named(&all), "all of it, while nothing goes");
    assert_eq!(listed(true), named(&stays), "what goes as it is listed is left out");
    std::fs::remove_dir_all(&root).expect("the root goes");
    assert!(listed(false).is_err_and(|error| error.starts_with(&root.display().to_string())), "a root that is not there is an error");
}

#[test]
fn a_cancelled_export_answers_cancelled_and_leaves_no_output() {
    let scratch = Scratch::new().expect("a scratch folder");
    let engine = start_engine(&scratch).expect("the engine starts");
    // The whole demo at half its size, so the cancel lands while the exporter is still writing: a cancel
    // stops a render only on a progress beat, a tenth of a second apart, and EffectCraft, optimised in the
    // tests as in its own workspace, writes a short export's second half between two beats.
    let slow = |file: &str, format: &str| json!({"output": scratch.path().join(file).display().to_string(), "format": format, "end": 10, "resolution": "half"});

    // The same export, left alone, writes: what the cancel leaves out would have been there.
    let finished = export(&engine, slow("control.mp4", "h264"), &CancelToken::new(), None);
    assert!(finished.answer.is_ok(), "{:?}", finished.answer);
    assert!(scratch.path().join("control.mp4").is_file());
    // Progress is reported on the beat, so only an export that outlasts a beat reports any frames: the
    // short exports of the parity cases may end before their first.
    assert!(finished.reports.iter().any(|(_, total)| *total > 0), "an export longer than a beat reports its frames: {:?}", finished.reports);

    // The cancelled exports go to a folder that is not there, so they render in a folder of their own in the
    // container, which the engine takes away with what it holds.
    let before = contents_in(&scratch).expect("the container reads");
    for (file, format) in [("cancelled.mp4", "h264"), ("cancelled_seq.png", "png")] {
        let cancelled = export(&engine, slow(&format!("made/{file}"), format), &CancelToken::new(), Some((scratch.path(), 50)));
        assert_eq!(cancelled.answer, Err(CraftError::Cancelled), "{file}");
        let stem = file.split('.').next().unwrap_or(file);
        assert!(cancelled.at_cancel.iter().any(|name| name.starts_with(stem)), "{file} had been written when the cancel came: {:?}", cancelled.at_cancel);
        assert!(cancelled.reports.iter().any(|(done, total)| *done > 0 && *total > 0), "{file} reported progress before the cancel: {:?}", cancelled.reports);
        assert_eq!(contents_in(&scratch).expect("the container reads"), before, "a cancelled export leaves no file and no folder it made ({file})");
    }
    // The session is free again: nothing is left rendering behind the cancel.
    let again = export(&engine, request_of(&small(), &scratch.path().join("after.mp4")), &CancelToken::new(), None);
    assert!(again.answer.is_ok(), "{:?}", again.answer);
    engine.close().expect("the engine closes");
}

/// An app with two documents open has two engines, whose exports may run at the same time, into one folder too, as
/// these small ones do: each renders in a folder of its own, and there is memory for both, without which the second
/// would wait for the first to end, and fail this test. Only an export to the very file the other writes is refused, as
/// the journal words it, naming the file (`docs/background-exports.md`), and one into the other's own folder, which
/// would go with it. The first export is hours of frames, so it is
/// still rendering when the second engine's exports have answered, and only its cancel ends it.
#[test]
fn two_engines_export_into_one_folder_at_once() {
    let scratch = Scratch::new().expect("a scratch folder");
    let engine = start_engine(&scratch).expect("the engine starts");
    let other = start_engine(&scratch).expect("a second engine starts in the same folders");
    let hours = json!({"command": "comp.new", "params": {"name": "Hours", "width": 64, "height": 64, "frameRate": 60, "duration": 7200}});
    engine.request("exec", hours).expect("the long comp builds");
    let shared = scratch.path().join("shared");
    std::fs::create_dir(&shared).expect("the shared folder");
    let (begun, hears) = std::sync::mpsc::channel();
    let (cancel, watched) = (CancelToken::new(), shared.clone());
    let long = json!({"comp": "Hours", "output": shared.join("first.mp4").display().to_string(), "format": "h264"});
    let started = engine.send_request_with_progress(
        "export",
        long,
        move |_, _, _| {
            if rendering_in(&watched) == ["first.mp4"] {
                let _ = begun.send(());
            }
        },
        &cancel,
    );
    let first = started.expect("the engine takes the first export");
    hears.recv().expect("the first export ended before its movie was begun");

    let onto = |movie: &Path| export(&other, request_of(&small(), movie), &CancelToken::new(), None).answer;
    let same = onto(&shared.join("first.mp4"));
    assert!(
        matches!(&same, Err(CraftError::Io { message }) if message.contains("shared/first.mp4 is listed by an export that has not ended")),
        "an export to the file the other writes is refused, naming the file: {same:?}"
    );
    let own = std::fs::read_dir(&shared).expect("the folder reads").flatten().map(|entry| entry.path()).next().expect("the first export's own folder");
    let inside = onto(&own.join("third.mp4"));
    assert!(
        matches!(&inside, Err(CraftError::Io { message }) if message.contains("another export's own folder, which goes with all it holds")),
        "an export into the first one's own folder is refused, in the core's words: {inside:?}"
    );
    let second = onto(&shared.join("second.mp4"));
    assert!(second.is_ok() && names_in(&shared) == ["second.mp4"], "an export to another file there runs beside the first: {second:?}");
    assert_eq!(rendering_in(&shared), ["first.mp4"], "the second engine's exports took the first's file");

    cancel.cancel();
    assert_eq!(first.wait(), Err(CraftError::Cancelled), "the first export went on until its own cancel");
    let left: Vec<_> = std::fs::read_dir(&shared).expect("the folder reads").flatten().map(|entry| entry.file_name()).collect();
    assert_eq!(left, ["second.mp4"], "the cancelled export left something, or took the finished one's");
    engine.close().expect("the engine closes");
    other.close().expect("the second engine closes");
}

/// EffectCraft's exporter locks the folder it writes in, which is the export's own, so a lock of the app's on the
/// output's folder keeps no export out, through whichever encoder and whatever the export allows.
#[test]
fn an_export_into_a_folder_the_app_has_locked_is_written_there() {
    let scratch = Scratch::new().expect("a scratch folder");
    let engine = start_engine(&scratch).expect("the engine starts");
    let folder = scratch.path().join("out");
    std::fs::create_dir(&folder).expect("the output folder");
    let lock = std::fs::File::open(&folder).expect("the folder opens");
    lock.try_lock().expect("the lock is taken");
    for (name, allowed, hardware) in [("strict.mp4", false, false), ("allowed.mp4", true, false), ("hardware.mp4", false, true)] {
        let flags = small().into_iter().chain([("--allow-missing", "allowMissing", json!(allowed))]).collect::<Vec<_>>();
        let request = request_of(&flags, &folder.join(name));
        let answer = export(&engine, if hardware { with_hardware(request) } else { request }, &CancelToken::new(), None).answer;
        assert!(answer.is_ok() && folder.join(name).is_file(), "{name}: {answer:?}");
    }
    engine.close().expect("the engine closes");
}

/// What the core refuses is the export's answer, in the core's words, and nothing is rendered then, of the queue's other
/// item neither and least of all at the outputs: a sequence whose names the journal could not hold as its files move,
/// though it could list the files, and an output, or the render log beside one, that is a folder, a link to nothing or
/// a link out of the container.
#[test]
fn what_the_core_refuses_is_the_exports_answer() {
    // With names this long the journal can list some 26,900 frames, and name some 22,700 of them later.
    let long = ["d", "e", "f", "g"].map(|letter| letter.repeat(145)).join("/");
    let (outside, no_file) = ("is outside the container", "is a folder or a link, not a file an export writes");
    // EffectCraft refuses a folder that holds a link out as an output is chosen, so what stands in the way comes after that.
    for (output, format, blocked, words) in [
        (format!("{long}.png"), "png", None, "the journal would grow past the 16777216 bytes it holds"),
        ("linked.mp4".to_string(), "h264", Some(("linked.mp4", Some("../beyond"))), outside),
        ("logged.mp4".to_string(), "h264", Some(("logged_RenderLog.txt", Some("../beyond"))), outside),
        ("folder.mp4".to_string(), "h264", Some(("folder.mp4", None)), no_file),
        ("logged.mp4".to_string(), "h264", Some(("logged_RenderLog.txt", None)), no_file),
        ("linked.mp4".to_string(), "h264", Some(("linked.mp4", Some("nowhere"))), no_file),
        ("logged.mp4".to_string(), "h264", Some(("logged_RenderLog.txt", Some("nowhere"))), no_file),
    ] {
        let scratch = Scratch::new().expect("a scratch folder");
        let output = scratch.path().join(output);
        std::fs::create_dir_all(output.parent().expect("a folder")).expect("the output's folder");
        let engine = engine_with_queued(&scratch, 2450, &[(scratch.path().join("other.mp4"), "h264"), (output, format)]).expect("the engine starts");
        let beyond = scratch.root().join("beyond");
        std::fs::write(&beyond, b"not the app's").expect("a file outside the container");
        if let Some((name, leads_to)) = blocked {
            let there = scratch.path().join(name);
            leads_to.map_or_else(|| std::fs::create_dir(&there), |to| std::os::unix::fs::symlink(to, &there)).expect("a folder or a link in the way");
        }
        let before = contents_in(&scratch).expect("the container reads");
        let answer = export(&engine, json!({"queue": true}), &CancelToken::new(), None).answer;
        assert!(matches!(&answer, Err(CraftError::Io { message }) if message.contains(words)), "{format} {blocked:?}: {answer:?}");
        assert_eq!(contents_in(&scratch).expect("the container reads"), before, "{format} {blocked:?}: the refused export left something");
        assert_eq!(std::fs::read(&beyond).expect("the file outside"), b"not the app's", "{format} {blocked:?}: a refused export wrote outside the container");
        engine.close().expect("the engine closes");
    }
}

/// An output the app may not even look at ends the whole export, and the answer names the file: nobody can say what
/// would be replaced there. The app may not look either way: the folder the output lies in may not be searched, so
/// the file cannot be reached at all, or it may not be read, so nothing can say that no link stands at its name,
/// which is asked even where the app may still put a file there. No item renders, whatever the request allows, and
/// every file is as it was, with no folder of the export's left beside them.
#[test]
fn an_output_the_app_may_not_look_at_ends_the_export_before_it_renders() {
    use std::os::unix::fs::PermissionsExt;
    for (mode, why) in [(0o600, "Permission denied"), (0o300, "can't be checked for links")] {
        for allow_missing in [false, true] {
            let scratch = Scratch::new().expect("a scratch folder");
            let at = |name: &str| scratch.path().join(name);
            std::fs::create_dir(at("shut")).expect("a folder");
            let earlier = ["open.mp4", "shut/movie.mp4"].map(at);
            for movie in &earlier {
                std::fs::write(movie, b"an earlier movie").expect("an earlier movie");
            }
            let engine =
                engine_with_queued(&scratch, 1, &["open.mp4", "shut/movie.mp4", "new.mp4"].map(|output| (at(output), "h264"))).expect("the engine starts");
            let before = contents_in(&scratch).expect("the container reads");
            let set = |mode| std::fs::set_permissions(at("shut"), std::fs::Permissions::from_mode(mode)).expect("the folder's permissions");
            set(mode);
            // No folder is shut to a user every permission yields to, however it is shut.
            let shut = std::fs::metadata(at("shut/movie.mp4")).is_err() || std::fs::read_dir(at("shut")).is_err();
            let answer = export(&engine, json!({"queue": true, "allowMissing": allow_missing}), &CancelToken::new(), None).answer;
            set(0o755);
            if shut {
                assert!(
                    matches!(&answer, Err(CraftError::Io { message }) if message.contains("shut/movie.mp4") && message.contains(why)),
                    "the folder at {:o} answered {answer:?}",
                    mode
                );
                assert_eq!(contents_in(&scratch).expect("the container reads"), before);
                assert_eq!(earlier.map(|movie| std::fs::read(movie).expect("the earlier movie")), [b"an earlier movie"; 2]);
            }
            engine.close().expect("the engine closes");
        }
    }
}

/// An export asks for its own folders before it lists a file, so the journal says of each from the first that the
/// export has left nothing there: what another writer puts at it is never taken for the export's, though a kill comes
/// before the render. So it does of one in a folder the app may put nothing new in, which the export refuses as its item
/// begins, and of the file a link leads to, in such a folder or another. Looked at in the journal itself between two
/// chunks of a listing, where a cancel then leaves nothing, the folders asked for among it.
#[test]
fn the_journal_never_lists_a_file_as_one_written_in_place() {
    use std::os::unix::fs::PermissionsExt;
    let scratch = Scratch::new().expect("a scratch folder");
    let at = |name: &str| scratch.path().join(name);
    std::fs::create_dir(at("closed")).expect("a folder");
    std::fs::write(at("closed/movie.mp4"), b"an earlier movie").expect("an earlier movie");
    std::fs::write(at("open.mp4"), b"an earlier movie").expect("an earlier movie");
    for (link, movie) in [("linked.mp4", "closed/movie.mp4"), ("through.mp4", "open.mp4")] {
        std::os::unix::fs::symlink(at(movie), at(link)).expect("a link to the earlier movie");
    }
    let outputs = [("closed/movie.mp4", "h264"), ("linked.mp4", "h264"), ("through.mp4", "h264"), ("frame.png", "png")];
    let engine = engine_with_queued(&scratch, 1000, &outputs.map(|(output, format)| (at(output), format))).expect("the engine starts");
    let set = |mode| std::fs::set_permissions(at("closed"), std::fs::Permissions::from_mode(mode)).expect("the folder's permissions");
    set(0o555);
    let before = contents_in(&scratch).expect("the container reads");
    let (journal, cancel) = (scratch.folders.config.join(craftbridge_core::JOURNAL_FILE), CancelToken::new());
    let (stop, (keep, kept)) = (cancel.clone(), std::sync::mpsc::channel());
    let answer = engine.request_with_progress(
        "export",
        json!({"queue": true}),
        move |_, _, _| {
            let journal = std::fs::read_to_string(&journal).ok().and_then(|text| serde_json::from_str::<Value>(&text).ok());
            if let Some(files) = journal.as_ref().and_then(|journal| journal["outputs"].as_array()).filter(|files| !files.is_empty()) {
                let _ = keep.send(files.clone());
                stop.cancel();
            }
        },
        &cancel,
    );
    assert_eq!((answer, contents_in(&scratch).expect("the container reads")), (Err(CraftError::Cancelled), before));
    set(0o755);
    let files = kept.recv().expect("no report came with files listed");
    let unsaid: Vec<&Value> = files.iter().filter(|file| file["left"] != "nothing").collect();
    assert!(
        files.len() < 10_000 && unsaid.is_empty(),
        "{} of {} files are listed as written in place, such as {:?}",
        unsaid.len(),
        files.len(),
        unsaid.first()
    );
    for movie in ["closed/movie.mp4", "open.mp4"] {
        assert!(files.iter().any(|file| file["path"] == movie), "{movie} is not listed");
    }
    engine.close().expect("the engine closes");
}

/// The files of the acceptance's export: a sequence long enough that an app could not wait out its
/// start, which is what makes the cancel during it worth testing.
const MANY_FILES: u32 = 18_000;

/// How long after its start an export of [`MANY_FILES`] files is cancelled: the wait an app that has
/// just asked for an export gives it before taking it back. It is the acceptance's own behaviour, not
/// a bound the code is held to: [`REPORT_PAUSE`] holds the start's beats open past it however quick
/// the host is, so the cancel falls in the export's start on any machine.
const CANCEL_AFTER: std::time::Duration = std::time::Duration::from_secs(1);

/// The pause every report of this export stands still for, through the seam this test owns: the export
/// is mid-report until its listener has returned — the engine reads the cancel, and the start moves
/// on to the next chunk, only after that — so the pause slows the export's own steps the way a loaded
/// runner slows them, this export alone and without loading the machine. It is the app's own wait,
/// [`CANCEL_AFTER`], so the start's second beat comes at least that long after its first, however
/// quick the host: the cancel is asked on the first beat or the second, never a later one. The export
/// goes through its files for its folders before it lists them, and the acceptance's make three chunks,
/// a beat before each, so a chunk is still to come when the cancel lands, on any machine, and a start
/// that went on past the cancel would report again. What the test reads is what the export did, which no such slowness moves.
const REPORT_PAUSE: std::time::Duration = CANCEL_AFTER;

/// How long the wait for an export's answer may take, from its start, before
/// the wait itself is failed by name. The exports of these tests take seconds on any runner. One of [`MANY_FILES`]
/// stopped in its start does, and so does every fault its test exists for — one that reports on despite a cancel, or
/// finishes despite it; none of them takes the ten minutes this allows, even slowed many times over
/// through [`REPORT_PAUSE`]. What passes this is an export that would sit the whole suite out in
/// silence, and this turns that into a failing test that names the wait. A ceiling on hangs, never a
/// bound on speed, and set far above any loaded runner's time.
const ANSWER_WITHIN: std::time::Duration = std::time::Duration::from_secs(600);

/// What the acceptance's export heard: every report it made, and the one that asked the cancel.
#[derive(Default)]
struct StartOfMany {
    /// Every report in the order it came: `(done, total)`, as the export counted itself.
    reports: Vec<(u64, u64)>,
    /// The report that asked the cancel, or none until a report a second into the export asks it.
    /// The engine reads the token as each report returns, so a cancel asked inside a report is read by
    /// that very report: none may follow [`Asked::read_by`].
    asked: Option<Asked>,
}

/// The report that asked the cancel: how many frames it counted the export as having to draw — the
/// start's reports count none, and the render's count its item's frames once its first is drawn —
/// and how many reports the export could have made by the one that reads the cancel.
struct Asked {
    total: u64,
    read_by: usize,
}

/// The acceptance of the issue: an export of thousands of files, cancelled a second after its start,
/// has already reported — so the cancel had a beat to land on — and stops there, leaving no file and no
/// folder behind, here as on an iPhone (`ExportStartTests`). Nothing is bound to how fast the machine
/// was: a loaded runner spends wall-clock seconds however it likes, and a test bound on them fails on
/// the runner, not on the code. What is held is what the export did — that it spoke before its render
/// counted a frame, that the cancel was asked in a report that counted no frames to draw, as the
/// start's do, that no report followed the one that read the cancel, and that the container is
/// exactly what it was — and what timing the test keeps belongs to [`REPORT_PAUSE`], the seam this test
/// owns, while [`ANSWER_WITHIN`] bounds only the wait that must end. A render's first reports, before
/// its first frame is drawn, count none either, so the reports alone cannot tell a start that kept
/// its beat from one that was silent and slow: the beat before every chunk, the cancel taken there, and
/// a listing that costs the folders rather than the files are each held by a test of their own, in the
/// runner and in the journal, which fail on any machine when their rule is broken.
#[test]
fn an_export_of_many_files_cancelled_a_second_in_reports_at_once_and_leaves_nothing() {
    let scratch = Scratch::new().expect("a scratch folder");
    let engine = start_engine(&scratch).expect("the engine starts");
    // 16 by 16 at ten frames a second: the frames are the least an export can be asked to draw, so
    // what the export spends its time on is the files themselves — the listing and the journal.
    let long = json!({"command": "comp.new", "params": {"name": "Many", "width": 16, "height": 16, "frameRate": 10, "duration": MANY_FILES as f64 / 10.0}});
    engine.request("exec", long).expect("the long comp builds");
    let before = contents_in(&scratch).expect("the container reads");
    let out = scratch.path().join("many").join("frame.png");
    let request = json!({"comp": "Many", "output": out.display().to_string(), "format": "png", "resolution": 1.0, "audio": "off"});

    let token = CancelToken::new();
    let cancel = token.clone();
    let nudge = token.clone();
    let started = std::time::Instant::now();
    let heard = Arc::new(Mutex::new(StartOfMany::default()));
    let into_export = heard.clone();
    let (answers, answer_wait) = std::sync::mpsc::channel();
    // The export's answer is waited on with a bound, because a wait that must end must end by name and
    // not by the suite being stopped from outside. The test may hold nothing whose end waits for the
    // export's: a thread is joined only once it has returned, and an engine is closed — dropped too, as
    // a failing test drops it — only once its export has ended. So the engine goes, with the call, to a
    // thread the test never joins, and comes back with the answer: an export that never answers keeps
    // that thread and that engine, and the test still ends, naming the wait.
    std::thread::spawn(move || {
        let answer = engine.request_with_progress(
            "export",
            request,
            move |done, total, _| {
                let asked_now = {
                    let mut into_export = into_export.lock().expect("the hearing is open");
                    into_export.reports.push((done, total));
                    if into_export.asked.is_none() && started.elapsed() >= CANCEL_AFTER {
                        into_export.asked = Some(Asked { total, read_by: into_export.reports.len() });
                        true
                    } else {
                        false
                    }
                };
                // The cancel comes from a report, as an app's does from its progress bar: the engine
                // reads the token as this report returns, so this report is the one that reads the
                // cancel, and no report may follow it.
                if asked_now {
                    cancel.cancel();
                }
                // The seam: the export stands here, mid-report, as a loaded runner stands still
                // everywhere at once.
                std::thread::sleep(REPORT_PAUSE);
            },
            &token,
        );
        let _ = answers.send((answer, engine));
    });
    let (answer, engine) = match answer_wait.recv_timeout(ANSWER_WITHIN) {
        Ok(answered) => answered,
        Err(std::sync::mpsc::RecvTimeoutError::Timeout) => {
            // Ask the stop on the way out: an export that still reads its token takes it, and its
            // thread then closes the engine rather than leave it running into a removed container.
            nudge.cancel();
            panic!(
                "the export of {MANY_FILES} files did not answer within {ANSWER_WITHIN:?} of its start: a wait that must end did not, so the export never stopped"
            )
        }
        Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => {
            panic!("the export of {MANY_FILES} files was never answered: the thread that asked for it ended without its answer")
        }
    };

    let heard = heard.lock().expect("the hearing is open");
    let mut missed = Vec::new();
    // The export spoke before its render counted a frame. A render's own first reports, before its
    // first frame is drawn, count nothing too, so this alone is no proof of speaking from the start:
    // the report that asked the cancel, below, catches a start that let the render count frames
    // before any cancel could land.
    match heard.reports.first() {
        None => missed.push(
            "the export reported nothing at all before it answered: an export that reports nothing cannot be cancelled until its first frame".to_string(),
        ),
        Some(&(done, total)) if done != 0 || total != 0 => {
            missed.push(format!("the export's first report came from the render, {done} of {total} frames counted: it did not report at once"))
        }
        Some(_) => {}
    }
    if answer != Err(CraftError::Cancelled) {
        missed.push(format!("a cancel a second into an export of {MANY_FILES} files ends it: the export answered {answer:?}"));
    }
    match &heard.asked {
        None => missed.push(format!("no report came {CANCEL_AFTER:?} after the export's start, so nothing asked the cancel while the export ran")),
        Some(asked) => {
            if asked.total != 0 {
                missed.push(format!(
                    "the cancel was asked in a report of the render, counting {} frames to draw: the export's start could not be reached by a cancel then",
                    asked.total
                ));
            }
            if heard.reports.len() > asked.read_by {
                missed.push(format!(
                    "the export made {} reports after the one that read its cancel: the cancel did not stop its work",
                    heard.reports.len() - asked.read_by
                ));
            }
        }
    }
    drop(heard);
    match contents_in(&scratch) {
        Ok(after) if after != before => missed.push(format!(
            "an export cancelled in its start leaves no file and no folder behind: the container now holds {} files and {} folders where it held {} and {}",
            after.0.len(),
            after.1.len(),
            before.0.len(),
            before.1.len()
        )),
        Err(why) => missed.push(format!("the container could not be read back: {why}")),
        _ => {}
    }
    assert!(missed.is_empty(), "the export of {MANY_FILES} files cancelled {CANCEL_AFTER:?} in: {missed:#?}");
    engine.close().expect("the engine closes");
}

/// A fill stopped at its first report answers `Cancelled`, and the engine takes away every frame and
/// the folders the call made, from what the runner listed: the runner itself takes nothing away for a
/// stop. A fill left alone keeps its frames.
#[test]
fn a_cancelled_fill_leaves_no_frame_and_no_folder_it_made() {
    let scratch = Scratch::new().expect("a scratch folder");
    // Started in the app's folders, as an app crate's constructor does, so the engine keeps the journal.
    let engine = Engine::start_in(&scratch.folders, scratch.app().expect("the app starts"), GpuChoice::CpuOnly).expect("the engine starts");
    // A fill long enough that the first report comes while its task still runs.
    let setup = [
        ("comp.new", json!({"name": "A", "width": 96, "height": 64, "duration": 6, "frameRate": 10})),
        ("layer.newSolid", json!({"comp": 1, "name": "Bg"})),
        ("layer.addMask", json!({"rect": [30.0, 20.0, 20.0, 18.0], "mode": "subtract"})),
    ];
    for (command, params) in setup {
        engine.request("exec", json!({"command": command, "params": params})).expect("the project builds");
    }
    let before = contents_in(&scratch).expect("the container reads");
    let fill = |dir: &str, cancel: &CancelToken, stop: bool| {
        let token = cancel.clone();
        let request = json!({"layer": 1, "outputDir": scratch.path().join(dir).display().to_string()});
        engine.request_with_progress(
            "contentFill.generate",
            request,
            move |_, _, _| {
                if stop {
                    token.cancel()
                }
            },
            cancel,
        )
    };
    let cancelled = fill("deep/er/fill", &CancelToken::new(), true);
    assert_eq!(cancelled, Err(CraftError::Cancelled));
    assert_eq!(contents_in(&scratch).expect("the container reads"), before, "a cancelled fill leaves no frame and no folder");
    let finished = fill("deep/er/fill", &CancelToken::new(), false);
    assert!(finished.is_ok(), "{finished:?}");
    assert_eq!(outputs_in(&scratch).expect("the container reads").len(), 60, "a finished fill keeps its frames");
    engine.close().expect("the engine closes");
}

/// A queued render encodes through the render queue's own encoders, so `hardware` beside `queue` is
/// refused before anything renders: the project and the container are as they were. Each field alone is
/// no such refusal.
#[test]
fn a_queued_export_that_asks_for_hardware_is_refused_before_anything_renders() {
    let scratch = Scratch::new().expect("a scratch folder");
    let engine = start_engine(&scratch).expect("the engine starts");
    // The demo project's own queue is empty, so a render of it would leave nothing to see: a ticked item
    // in it makes a render that ran before the refusal show in the queue and in the container.
    let queued = scratch.path().join("queued.mp4");
    let item = RenderRequest::from_params(&request_of(&small(), &queued))
        .and_then(|request| request.to_queue_params())
        .expect("the item reads")
        .expect("it adds an item");
    engine.request("run", json!({"steps": steps_document(&[("renderQueue.add".to_string(), item)])})).expect("the item is queued");
    let state = || {
        (
            engine.request("exec", json!({"command": "renderQueue.list"})).expect("the queue lists"),
            entries_under(scratch.path(), &[]).expect("the container lists"),
        )
    };
    let before = state();
    let output = scratch.path().join("x.mp4").display().to_string();
    for request in [json!({"queue": true, "hardware": true}), json!({"output": output, "format": "h264", "queue": true, "hardware": true})] {
        let refused = export(&engine, request.clone(), &CancelToken::new(), None);
        assert_eq!(refused.answer.expect_err("refused").to_string(), QUEUED_HARDWARE, "{request}");
        assert!(refused.reports.is_empty(), "nothing rendered for {request}");
        assert_eq!(state(), before, "{request}: the project and the container are as they were");
    }
    for request in [json!({"queue": true}), json!({"queue": true, "hardware": false})] {
        let answer = export(&engine, request.clone(), &CancelToken::new(), None).answer;
        assert_ne!(answer.err().map(|error| error.to_string()).as_deref(), Some(QUEUED_HARDWARE), "{request}: a queue alone is no such refusal");
    }
    assert!(queued.is_file(), "a queue alone renders the project's own queue");
    let small = request_of(&small(), &scratch.path().join("y.mp4"));
    let answer = export(&engine, with_hardware(small), &CancelToken::new(), None).answer;
    assert_ne!(answer.err().map(|error| error.to_string()).as_deref(), Some(QUEUED_HARDWARE), "hardware alone is no such refusal");
    engine.close().expect("the engine closes");
}

#[test]
fn a_request_the_command_line_refuses_fails_in_the_command_lines_words() {
    let scratch = Scratch::new().expect("a scratch folder");
    let out = scratch.root().join("x.mp4").display().to_string();
    let command_line =
        cli(scratch.root(), &["render", "--json", "--out", &out, "--format", "mpeg"]).expect("the command line ran").failure().expect("it refuses");
    let engine = start_engine(&scratch).expect("the engine starts");
    let request = json!({"output": scratch.path().join("x.mp4").display().to_string(), "format": "mpeg"});
    let error = export(&engine, request, &CancelToken::new(), None).answer.expect_err("the format is refused");
    engine.close().expect("the engine closes");
    // The command line words an invalid format as an invalid parameter of its own `render` subcommand;
    // the plan's §14 shape is the plain `{command}: {message}` (AD10), as `run` words it.
    let plain = command_line.replace("render: invalid parameters: ", "");
    assert_eq!(error.to_string(), format!("renderQueue.add: {plain}"), "the refusal is not in the command line's words");
    // The row is a command's refusal of a value its own schema passes, as for the same call under `exec`.
    assert!(matches!(&error, CraftError::CommandFailed { command, step: None, .. } if command == "renderQueue.add"), "{error:?}");
    assert!(!scratch.path().join("x.mp4").exists());
}

/// The render queue reports a finished item at `file`: what a caller of a failed or cancelled queue learns of the
/// file that stayed.
fn assert_queue_reports_done_at(engine: &Engine, file: &Path) {
    let listed = engine.request("exec", json!({"command": "renderQueue.list", "params": {}}));
    let items = listed.as_ref().ok().and_then(|listed| listed.get("items")).and_then(Value::as_array);
    let done = items.and_then(|items| items.iter().find(|item| item.get("status") == Some(&json!("Done"))));
    assert_eq!(
        done.and_then(|item| item.get("last_output")),
        Some(&json!(file.display().to_string())),
        "the queue reports no finished item at its file: {listed:?}"
    );
}

/// An export of the demo project that fails once it has rendered, over EffectCraft's real exporter: another writer
/// changes an earlier frame while the export renders, and a job's files go to their outputs together or, where one
/// cannot, none does. So the new frames go with the export's own folder, the frame the other writer changed stays as
/// it left it, and an earlier frame before that one is as it was. An item of its queue that finished before the failing one keeps its movie, which the queue reports as done at that
/// path and a post-render import has made footage of. The caller hears the render's own failure.
#[test]
fn an_export_that_fails_part_way_leaves_no_output_but_what_was_already_there() {
    for queued in [false, true] {
        let scratch = Scratch::new().expect("a scratch folder");
        let engine = start_engine(&scratch).expect("the engine starts");
        let folder = scratch.path().join("out");
        std::fs::create_dir(&folder).expect("the output folder");
        let (kept, changed) = (folder.join("seq_00010.png"), folder.join("seq_00060.png"));
        std::fs::write(&kept, b"an earlier frame").expect("an earlier frame");
        std::fs::write(&changed, b"another earlier frame").expect("another earlier frame");
        let first = folder.join("first.mp4");
        let exec = |command: &str, params: Value| engine.request("exec", json!({"command": command, "params": params})).expect("the command runs");
        let request = if queued {
            exec("renderQueue.add", json!({"format": "h264", "output": first.display().to_string(), "end": 1, "resolution": "quarter"}));
            let index = exec("renderQueue.list", json!({}))["items"].as_array().map_or(0, Vec::len);
            exec("renderQueue.setOutputModule", json!({"index": index, "postRenderAction": "import"}));
            exec("renderQueue.add", json!({"format": "png", "output": folder.join("seq.png").display().to_string(), "end": 10, "resolution": "half"}));
            json!({"queue": true})
        } else {
            json!({"output": folder.join("seq.png").display().to_string(), "format": "png", "end": 10, "resolution": "half"})
        };
        let before = contents_in(&scratch).expect("the container reads");
        let (watched, meanwhile) = (folder.clone(), changed.clone());
        let answer = engine.request_with_progress(
            "export",
            request,
            move |_, _, _| {
                if rendering_in(&watched).iter().any(|name| name.starts_with("seq_")) {
                    std::fs::write(&meanwhile, b"the other writer's").expect("another writer changes the frame");
                }
            },
            &CancelToken::new(),
        );
        let error = answer.expect_err("the move fails at the changed frame");
        let words = format!("cannot replace {}: it has changed since the export began, so it is left as it is", changed.display());
        assert!(matches!(&error, CraftError::CommandFailed { message, .. } if message.ends_with(&words)), "queued {queued}: {error:?}");
        assert_eq!(std::fs::read(&changed).expect("the changed frame"), b"the other writer's", "queued {queued}: the file that was there changed");
        assert_eq!(
            std::fs::read(&kept).expect("the earlier frame"),
            b"an earlier frame",
            "queued {queued}: a frame was moved before every place was looked at"
        );
        let finished: &[&str] = if queued { &["first.mp4"] } else { &[] };
        let (mut files, folders) = contents_in(&scratch).expect("the container reads");
        files.retain(|file| !finished.iter().any(|name| file.ends_with(name)));
        assert_eq!((files, folders), before, "queued {queued}: a failed export left a file or a folder");
        if queued {
            assert_queue_reports_done_at(&engine, &first);
            let summary = exec("project.summary", json!({}));
            let footage = summary["items"].as_array().and_then(|items| items.iter().find(|item| item["name"] == "first.mp4")).expect("the post-render import");
            assert_eq!(footage["missing"], false, "the footage the import made of the finished item lost its file");
        }
        // The session serves the next export, and a finished one keeps its file.
        let again = export(&engine, request_of(&small(), &scratch.path().join("after.mp4")), &CancelToken::new(), None);
        assert!(again.answer.is_ok() && scratch.path().join("after.mp4").is_file(), "queued {queued}: {:?}", again.answer);
        engine.close().expect("the engine closes");
    }
}

/// A queue cancelled while its second item renders keeps the movie of the first, which the queue reports as
/// done at that path, and leaves nothing of the second, whose frames and folder go. The caller hears
/// `Cancelled`. A single export cancelled leaves nothing (`a_cancelled_export_answers_cancelled_...`).
#[test]
fn a_cancelled_queue_keeps_the_items_that_finished_and_nothing_else() {
    let scratch = Scratch::new().expect("a scratch folder");
    let engine = start_engine(&scratch).expect("the engine starts");
    let folder = scratch.path().join("out");
    let first = folder.join("first.mp4");
    let exec = |command: &str, params: Value| engine.request("exec", json!({"command": command, "params": params})).expect("the command runs");
    exec("renderQueue.add", json!({"format": "h264", "output": first.display().to_string(), "end": 1, "resolution": "quarter"}));
    exec("renderQueue.add", json!({"format": "png", "output": folder.join("seq.png").display().to_string(), "end": 10, "resolution": "half"}));
    let before = contents_in(&scratch).expect("the container reads");
    let (token, watched) = (CancelToken::new(), scratch.path().to_path_buf());
    let asking = token.clone();
    let answer = engine.request_with_progress(
        "export",
        json!({"queue": true}),
        move |_, _, _| {
            if rendering_in(&watched).iter().any(|name| name.starts_with("seq_")) {
                asking.cancel();
            }
        },
        &token,
    );
    assert_eq!(answer, Err(CraftError::Cancelled));
    assert_eq!(names_in(&folder), ["first.mp4"], "a cancelled queue left a file of the item it stopped, or lost a finished item's");
    let (mut files, folders) = contents_in(&scratch).expect("the container reads");
    files.retain(|file| !file.ends_with("first.mp4"));
    assert_eq!(
        (files, folders.into_iter().filter(|folder| !folder.ends_with("out")).collect::<Vec<_>>()),
        before,
        "a cancelled queue left more than the finished movie"
    );
    assert_queue_reports_done_at(&engine, &first);
    engine.close().expect("the engine closes");
}

/// Two items of one queue that name one file are refused before anything is written, which is what lets a
/// failed or cancelled queue keep a finished item's file: no later item of the job rewrites it.
#[test]
fn two_items_of_a_queue_on_one_output_are_refused_before_a_file_is_written() {
    let scratch = Scratch::new().expect("a scratch folder");
    let engine = start_engine(&scratch).expect("the engine starts");
    let same = scratch.path().join("out").join("same.mp4").display().to_string();
    for _ in 0..2 {
        engine
            .request("exec", json!({"command": "renderQueue.add", "params": {"format": "h264", "output": same, "end": 1, "resolution": "quarter"}}))
            .expect("the item is queued");
    }
    let before = contents_in(&scratch).expect("the container reads");
    let error = engine.request_with_progress("export", json!({"queue": true}), |_, _, _| {}, &CancelToken::new()).expect_err("the queue is refused");
    assert!(error.to_string().contains("Nothing was rendered"), "{error}");
    assert_eq!(contents_in(&scratch).expect("the container reads"), before, "a refused queue wrote a file");
    engine.close().expect("the engine closes");
}

/// The render log a finished item of a queue asked for stays with its movie when a later item fails, though the two
/// be of one stem and so name one log: a failed item's log goes no further than the export's own folder. A read-only
/// frame stands in the failing sequence's way, which refuses it.
#[cfg(unix)]
#[test]
fn a_finished_items_log_stays_with_its_movie_though_a_failed_item_shares_its_name() {
    use std::os::unix::fs::PermissionsExt;
    for sequence in ["second", "first"] {
        let scratch = Scratch::new().expect("a scratch folder");
        let engine = start_engine(&scratch).expect("the engine starts");
        let folder = scratch.path().join("out");
        let blocked = folder.join(format!("{sequence}_00060.png"));
        std::fs::create_dir(&folder).expect("the output folder");
        std::fs::write(&blocked, b"an earlier frame").expect("an earlier frame");
        std::fs::set_permissions(&blocked, std::fs::Permissions::from_mode(0o444)).expect("the frame is read-only");
        // Root can write the frame, and then no render fails.
        if std::fs::OpenOptions::new().write(true).open(&blocked).is_ok() {
            return;
        }
        let movie = folder.join("first.mp4");
        for item in [
            json!({"format": "h264", "output": movie.display().to_string(), "log": "plusSettings", "end": 1, "resolution": "quarter"}),
            json!({"format": "png", "output": folder.join(format!("{sequence}.png")).display().to_string(), "end": 10, "resolution": "half"}),
        ] {
            engine.request("exec", json!({"command": "renderQueue.add", "params": item})).expect("the item is queued");
        }
        let heard = engine.request_with_progress("export", json!({"queue": true}), |_, _, _| {}, &CancelToken::new());
        assert!(matches!(heard, Err(CraftError::CommandFailed { .. })), "the sequence did not fail as a command: {heard:?}");
        assert_queue_reports_done_at(&engine, &movie);
        engine.close().expect("the engine closes");
        let due = BTreeSet::from(["first.mp4".to_string(), "first_RenderLog.txt".to_string(), format!("{sequence}_00060.png")]);
        assert_eq!(names_in(&folder).into_iter().collect::<BTreeSet<_>>(), due, "the finished movie's log went, or the failed item left one");
        let log = std::fs::read_to_string(folder.join("first_RenderLog.txt")).expect("the log reads");
        assert!(log.contains("first.mp4"), "the log is not the movie's: {log}");
    }
}

/// A link at the render log is a log that cannot be written: the movie renders without one, and the link and the file it
/// leads to are as they were.
#[cfg(unix)]
#[test]
fn a_link_at_the_render_log_stays_and_no_log_is_written() {
    let scratch = Scratch::new().expect("a scratch folder");
    let engine = start_engine(&scratch).expect("the engine starts");
    let at = |name: &str| scratch.path().join(name);
    let (theirs, link) = (at("kept.txt"), at("first_RenderLog.txt"));
    std::fs::write(&theirs, b"what the link leads to").expect("the file the link leads to");
    std::os::unix::fs::symlink(&theirs, &link).expect("a link at the render log");
    let item = json!({"format": "h264", "output": at("first.mp4").display().to_string(), "log": "plusSettings", "end": 1, "resolution": "quarter"});
    engine.request("exec", json!({"command": "renderQueue.add", "params": item})).expect("the item is queued");
    let answer = export(&engine, json!({"queue": true}), &CancelToken::new(), None).answer;
    assert!(answer.is_ok(), "the export did not render: {answer:?}");
    let due = ["first.mp4", "first_RenderLog.txt", "kept.txt"].map(str::to_string);
    assert_eq!(names_in(scratch.path()).into_iter().collect::<BTreeSet<_>>(), BTreeSet::from(due));
    assert_eq!((link.is_symlink(), std::fs::read(&theirs).expect("the file the link leads to")), (true, b"what the link leads to".to_vec()));
    engine.close().expect("the engine closes");
}

/// The variable that makes this binary, started by the test below under a limit on the size of a file,
/// run the movie that limit stops.
const MOVIE_CHILD: &str = "CRAFTBRIDGE_MOVIE_THE_DISK_STOPS";

/// The largest file the child may write, in the shell's blocks: a small part of the movie, and far
/// larger than the journal it has to keep.
const MOVIE_LIMIT_BLOCKS: u32 = 256;

/// A file an earlier export finished at the output of the movie the limit stops.
const EARLIER_MOVIE: &[u8] = b"a movie an earlier export finished";

/// A composition of colour noise, new in every pixel of every frame, which no encoder can foresee and so none can make
/// small: what a movie of it shows is what takes it past the limit, whatever encodes it.
fn noise() -> [(&'static str, Value); 4] {
    [
        ("comp.new", json!({"name": "Noise", "width": 320, "height": 240, "frameRate": 10, "duration": 4})),
        ("layer.newSolid", json!({"name": "Noise", "color": "#808080"})),
        ("effect.apply", json!({"layers": ["Noise"], "effect": "Noise"})),
        ("prop.set", json!({"layer": "Noise", "path": "effects/#1/amount", "value": 100})),
    ]
}

/// The child of the test below: a real H.264 export the file-size limit stops part way, with and
/// without a file at its output, which it leaves as it found it. Passes at once unless the parent
/// started it.
#[test]
fn the_movie_the_disk_stops() {
    if std::env::var_os(MOVIE_CHILD).is_none() {
        return;
    }
    for earlier in [false, true] {
        let scratch = Scratch::new().expect("a scratch folder");
        let engine = start_engine(&scratch).expect("the engine starts");
        for (command, params) in noise() {
            engine.request("exec", json!({"command": command, "params": params})).expect("the noise is made");
        }
        let output = scratch.path().join("movie.mp4");
        if earlier {
            std::fs::write(&output, EARLIER_MOVIE).expect("the earlier movie");
        }
        let before = contents_in(&scratch).expect("the container reads");
        let request = json!({"comp": "Noise", "output": output.display().to_string(), "format": "h264"});
        let answer = engine.request_with_progress("export", request, |_, _, _| {}, &CancelToken::new());
        // The system says these words of a file that stands at the limit, so the movie had grown to it.
        let too_large = io::Error::from(rustix::io::Errno::FBIG).to_string();
        match &answer {
            Ok(_) => {
                let whole = std::fs::metadata(&output).expect("the whole movie").len();
                panic!("earlier {earlier}: the whole movie, {whole} bytes, fitted under the limit, so no disk stopped it");
            }
            Err(CraftError::CommandFailed { message, .. }) if message.contains(&too_large) => {}
            Err(error) => panic!("earlier {earlier}: the movie failed, and not at the write that crossed the limit: {error:?}"),
        }
        let left = std::fs::read(&output).ok();
        assert_eq!(left.as_deref(), earlier.then_some(EARLIER_MOVIE), "earlier {earlier}: the output is not as the movie found it");
        let (files, folders) = contents_in(&scratch).expect("the container reads");
        let without_output = |listed: &[PathBuf]| listed.iter().filter(|file| !file.ends_with("movie.mp4")).cloned().collect::<Vec<_>>();
        assert_eq!((without_output(&files), folders), (without_output(&before.0), before.1), "earlier {earlier}: the failed movie left something else");
        engine.close().expect("the engine closes");
    }
}

/// A single movie the disk stops part way leaves no truncated file, and a file that stood at its output
/// stays as it was: the movie grows in the export's own folder, so the disk stops it there.
/// The limit is the shell's, on the child alone, with the signal it raises ignored so the write fails
/// as a full disk fails it.
#[cfg(unix)]
#[test]
fn a_movie_the_disk_stops_part_way_leaves_no_truncated_file() {
    let binary = std::env::current_exe().expect("the test binary's own path");
    let script = format!("trap '' XFSZ; ulimit -f {MOVIE_LIMIT_BLOCKS}; exec \"$0\" --exact export::the_movie_the_disk_stops --test-threads=1");
    let child = std::process::Command::new("/bin/sh").arg("-c").arg(script).arg(binary).env(MOVIE_CHILD, "1").output().expect("the child runs");
    assert!(child.status.success(), "the child's export did not end as it should: {}\n{}", child.status, String::from_utf8_lossy(&child.stdout));
}

/// An output below a folder the app may not read fails its own item alone, in the system's word, and nothing of the
/// export stays behind: the folder the output lies in takes the export's own folder, so the export runs and only that
/// item is refused, while the item beside it renders and keeps its output whole.
#[cfg(unix)]
#[test]
fn an_output_below_a_folder_the_app_may_not_read_fails_its_own_item_alone() {
    use std::os::unix::fs::PermissionsExt;
    let scratch = Scratch::new().expect("a scratch folder");
    let at = |name: &str| scratch.path().join(name);
    std::fs::create_dir_all(at("shut/below")).expect("the folders");
    let (blocked, open) = (at("shut/below/movie.mp4"), at("open.mp4"));
    for movie in [&blocked, &open] {
        std::fs::write(movie, b"an earlier movie").expect("an earlier movie");
    }
    let before = contents_in(&scratch).expect("the container reads");
    let engine = engine_with_queued(&scratch, 1, &[(blocked.clone(), "h264"), (open.clone(), "h264")]).expect("the engine starts");
    std::fs::set_permissions(at("shut"), std::fs::Permissions::from_mode(0o111)).expect("the folder above is shut to reading");
    // No folder is shut to a user every permission yields to.
    let shut = std::fs::read_dir(at("shut")).is_err();
    let answer = export(&engine, json!({"queue": true}), &CancelToken::new(), None).answer;
    std::fs::set_permissions(at("shut"), std::fs::Permissions::from_mode(0o755)).expect("the folder opens again");
    if shut {
        let refused = format!("i/o: {}: Permission denied (os error 13)", blocked.display());
        assert!(
            matches!(&answer, Err(CraftError::CommandFailed { command, message, .. }) if command == "renderQueue.render" && message.contains(&refused)),
            "{answer:?}"
        );
        assert_eq!(contents_in(&scratch).expect("the container reads"), before, "the export left something behind");
        assert_eq!(std::fs::read(&blocked).expect("the earlier movie"), b"an earlier movie", "the refused item touched its output");
        assert_ne!(std::fs::read(&open).expect("the other movie"), b"an earlier movie", "the item beside it never rendered");
    }
    engine.close().expect("the engine closes");
}

/// A sequence whose every frame is kept, in a folder that takes no new file, has the exporter look for its frames in a
/// folder of the export's in the models folder. That folder is asked for by no name an app might have given to something of
/// its own there.
#[cfg(unix)]
#[test]
fn what_the_app_keeps_in_its_models_folder_does_not_stop_an_export_that_keeps_every_frame() {
    use std::os::unix::fs::{PermissionsExt, symlink};
    for link in [false, true] {
        let scratch = Scratch::new().expect("a scratch folder");
        let (done, theirs) = (scratch.path().join("done"), scratch.folders.models.join("kept"));
        std::fs::create_dir(&done).expect("a folder");
        let engine = engine_with_queued(&scratch, 1, &[]).expect("the engine starts");
        let sequence = json!({"comp": "Many", "output": done.join("x.png"), "format": "png", "skipExisting": true});
        engine.request("exec", json!({"command": "renderQueue.add", "params": sequence})).expect("the sequence is queued");
        (0..10).for_each(|frame| std::fs::write(done.join(format!("x_{frame:05}.png")), b"an earlier frame").expect("a frame"));
        if link { symlink("nowhere", &theirs) } else { std::fs::create_dir(&theirs) }.expect("something of the app's");
        let set = |mode| std::fs::set_permissions(&done, std::fs::Permissions::from_mode(mode)).expect("the folder's permissions");
        set(0o555);
        let answer = export(&engine, json!({"queue": true}), &CancelToken::new(), None).answer;
        set(0o755);
        answer.unwrap_or_else(|error| panic!("a link: {link}: {error}"));
        assert!(if link { theirs.is_symlink() } else { theirs.is_dir() }, "a link: {link}");
        engine.close().expect("the engine closes");
    }
}
