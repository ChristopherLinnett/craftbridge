//! A render or a Content-Aware Fill the system kills mid-way leaves no partial file once the app starts
//! again, and one that finishes keeps its files (plan §16, §19, D-17). A render's files grow in a folder of the
//! export's own, with whatever EffectCraft's exporter keeps for itself under a name it draws, and the start
//! takes that folder away; the files that stood at the outputs are each as they were or the whole new one
//! (docs/background-exports.md).
//!
//! The export runs in a second process, which is the test binary itself started on one test of its
//! own, and the parent kills it by its exact process id once the first output file exists. That is
//! the kill the journal exists for: the process never returns from the export, so nothing clears the
//! list or removes a file, and only the next start's recovery can. Stopping the export from inside
//! would take the clean cancel's path, which removes its own files, and prove nothing about the list.

use super::super::common::Scratch;
use super::super::scratch::folders_in;
use super::super::template;
use super::{contents_in, entries_under, outputs_in};
use craftbridge_core::{CancelToken, Engine, GpuChoice, Recovery};
use craftbridge_effects::EffectCraftApp;
use serde_json::{Value, json};
use std::collections::BTreeSet;
use std::os::unix::process::ExitStatusExt;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

/// The method of the exports that need no template.
const EXPORT: &str = "export";

/// The variable that makes this binary run one export or fill, as the child, instead of the tests: the
/// case it names is the JSON of [`Case`].
const CHILD: &str = "CRAFTBRIDGE_EXPORT_TO_KILL";

/// How long the parent waits for the child's first output file before it gives up.
const PATIENCE: Duration = Duration::from_secs(120);

/// The names of the [`cases`] the tests of every kind run, in the order they run; `frames` has a test
/// of its own, which puts the frames it replaces first.
const CASES: [&str; 6] = ["single", "sequence", "segmented", "queue", "template", "fill"];

const FILL: &str = "contentFill.generate";

/// The beginnings of the two names of the folder EffectCraft's exporter makes for itself beside a file it
/// makes new: the one it is made under, and the one it is given, empty, as the export of that file ends, for
/// the moment before it is removed.
const EXPORTERS_FOLDER: [&str; 2] = [".effectcraft-cleanup-", ".effectcraft-retire-"];

/// The frames of the `frames` case, enough that their moves take far longer than a kill.
const FRAMES: usize = 4000;

/// The frames of the fill case: a comp of this many tenths of a second at ten frames a second.
const FILL_FRAMES: u64 = 60;

/// One export, template render or fill: the method that answers it, whether the demo project is opened
/// first, the commands that set the project up, the request, the starts of the file names that show it
/// has begun writing, any one of them, and the number of files it writes when it is left to finish.
struct Case {
    name: &'static str,
    /// The call with progress the case makes: `export`, `template.render` or `contentFill.generate`.
    method: &'static str,
    /// Whether the project is the demo project; a fill builds its own small one with `setup`.
    demo: bool,
    setup: Vec<(&'static str, Value)>,
    request: Value,
    begun: &'static [&'static str],
    finished: usize,
}

/// The six kinds of render the journal covers, over the demo project cut to a short, small render
/// that still takes the child far longer than the parent needs to see its first file: a single file,
/// an image sequence, a segmented sequence, the whole queue and a template's instance, which sets
/// its own project up; and a Content-Aware Fill of a small composition, whose frames the engine
/// writes one after another as it synthesises them. Beside them, `frames`: [`FRAMES`] frames, each drawn at
/// once. `dir` is the container.
fn cases(dir: &Path) -> Vec<Case> {
    let at = |name: &str| dir.join(name).display().to_string();
    let with = |extra: Value| -> Value {
        let mut request = json!({"end": 4, "resolution": "quarter"});
        request.as_object_mut().into_iter().for_each(|fields| fields.extend(extra.as_object().cloned().unwrap_or_default()));
        request
    };
    vec![
        single(dir, "single.mp4", false),
        Case {
            name: "frames",
            method: EXPORT,
            demo: false,
            setup: vec![("comp.new", json!({"name": "Many", "width": 16, "height": 16, "duration": FRAMES / 10, "frameRate": 10}))],
            request: json!({"output": at("frame.png"), "format": "png"}),
            begun: &["frame_"],
            finished: FRAMES,
        },
        Case {
            name: "sequence",
            method: EXPORT,
            demo: true,
            setup: vec![],
            request: with(json!({"output": at("seq.png"), "format": "png"})),
            begun: &["seq_"],
            finished: 120,
        },
        Case {
            name: "segmented",
            method: EXPORT,
            demo: true,
            setup: vec![
                ("prefs.set", json!({"key": "export.segmentSequences", "value": true})),
                ("prefs.set", json!({"key": "export.segmentSequenceFiles", "value": 10})),
            ],
            request: with(json!({"output": at("part.png"), "format": "png"})),
            begun: &["part_"],
            finished: 120,
        },
        Case {
            name: "queue",
            method: EXPORT,
            demo: true,
            setup: vec![
                ("renderQueue.add", json!({"format": "h264", "output": at("first.mp4"), "end": 1, "resolution": "quarter"})),
                ("renderQueue.add", json!({"format": "png", "output": at("second.png"), "end": 4, "resolution": "quarter"})),
            ],
            request: json!({"queue": true}),
            begun: &["second_"],
            finished: 121,
        },
        Case {
            name: "template",
            method: template::RENDER,
            demo: false,
            setup: vec![],
            request: json!({"template": at(template::FILE), "values": {"Name": "Sam", "Photo": at(template::REPLACEMENT)}, "output": {"output": at("card.png"), "format": "png"}}),
            begun: &["card_"],
            finished: template::FRAMES,
        },
        Case {
            name: "fill",
            method: FILL,
            demo: false,
            setup: vec![
                ("comp.new", json!({"name": "A", "width": 96, "height": 64, "duration": FILL_FRAMES / 10, "frameRate": 10})),
                ("layer.newSolid", json!({"comp": 1, "name": "Bg"})),
                ("layer.addMask", json!({"rect": [30.0, 20.0, 20.0, 18.0], "mode": "subtract"})),
            ],
            request: json!({"layer": 1, "outputDir": at("made/fill")}),
            // The first frame, or the engine's temporary for one should a frame ever be written through
            // the session's own atomic write. Never the first file of any name: the fill's scratch file
            // is made with a name and unlinked at once on macOS, so a kill there lands before any frame.
            begun: &["fill_", ".effectcraft-"],
            finished: FILL_FRAMES as usize,
        },
    ]
}

/// A movie at `output` in the container `dir`, of the demo project.
fn single(dir: &Path, output: &str, allow_missing: bool) -> Case {
    Case {
        name: "single",
        method: EXPORT,
        demo: true,
        setup: vec![],
        request: json!({"output": dir.join(output), "format": "h264", "end": 4, "resolution": "quarter", "allowMissing": allow_missing}),
        begun: &["single"],
        finished: 1,
    }
}

fn case_json(dir: &Path, case: &Case) -> Value {
    json!({
        "container": dir,
        "method": case.method,
        "demo": case.demo,
        "setup": case.setup.iter().map(|(command, params)| json!([command, params])).collect::<Vec<_>>(),
        "request": case.request,
    })
}

/// Start the app in `container` as an app crate's constructor does, with the journal on.
fn start(container: &Path) -> Result<Engine, String> {
    let folders = folders_in(container, None, Vec::new());
    Engine::start_in_with(&folders, EffectCraftApp::new, GpuChoice::CpuOnly).map_err(|error| error.to_string())
}

/// Start the app in `scratch`'s container again, as after a kill, and close it: what its start recovered.
fn restarted(scratch: &Scratch) -> Result<Recovery, String> {
    let engine = start(scratch.path())?;
    let recovery = engine.recovery().clone();
    engine.close().map_err(|error| error.to_string())?;
    Ok(recovery)
}

/// Set the demo project up as the case says and run its export to the end, answering what it answered.
fn export_of(engine: &Engine, case: &Value) -> Result<Value, String> {
    if case["demo"].as_bool().unwrap_or(true) {
        engine.request("exec", json!({"command": "file.openDemoProject"})).map_err(|error| error.to_string())?;
    }
    for step in case["setup"].as_array().into_iter().flatten() {
        let (command, params) = (step[0].as_str().unwrap_or_default(), step[1].clone());
        engine.request("exec", json!({"command": command, "params": params})).map_err(|error| format!("{command}: {error}"))?;
    }
    engine
        .request_with_progress(case["method"].as_str().unwrap_or(EXPORT), case["request"].clone(), |_, _, _| {}, &CancelToken::new())
        .map_err(|error| error.to_string())
}

/// The child: runs only when the parent names a case, and otherwise passes at once, so a plain run of
/// the tests runs it as a test that does nothing.
#[test]
fn the_export_the_parent_kills() {
    let Ok(case) = std::env::var(CHILD) else { return };
    let case: Value = serde_json::from_str(&case).expect("the parent's case is JSON");
    let container = PathBuf::from(case["container"].as_str().expect("the case names its container"));
    let engine = start(&container).expect("the child's engine starts");
    export_of(&engine, &case).expect("the child's export ran to its end");
    engine.close().expect("the child's engine closes");
}

/// The child, killed by its exact process id and reaped when the test lets go of it still running:
/// a test that fails before its own kill would otherwise leave the export running, and writing a
/// sequence's frames into a container it makes again once the scratch folder has gone.
struct Running(Child);

impl Drop for Running {
    fn drop(&mut self) {
        if matches!(self.0.try_wait(), Ok(None)) {
            let _ = self.0.kill();
            let _ = self.0.wait();
        }
    }
}

fn spawn_child(case: &Value) -> Result<Running, String> {
    let binary = std::env::current_exe().map_err(|error| format!("the test binary's own path: {error}"))?;
    Command::new(binary)
        .args(["--exact", "export::kill::the_export_the_parent_kills", "--test-threads=1"])
        .env(CHILD, case.to_string())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .map(Running)
        .map_err(|error| format!("the child starts: {error}"))
}

/// The files and folders below the container that `before` does not hold, by their paths inside it: what an
/// export has written and made.
fn added(scratch: &Scratch, before: &(Vec<PathBuf>, Vec<PathBuf>)) -> Result<(Vec<PathBuf>, Vec<PathBuf>), String> {
    let (mut files, mut folders) = contents_in(scratch)?;
    files.retain(|file| !before.0.contains(file));
    folders.retain(|folder| !before.1.contains(folder));
    Ok((files, folders))
}

/// Run `case` in a child, in `scratch`'s container, kill it by its exact process id once `begun` answers yes, and
/// answer whether the kill came while the export was still going. A machine that stands still just then lets the
/// child finish first, and well: how a caller takes that is its own to say.
fn killed_once(scratch: &Scratch, case: &Case, mut begun: impl FnMut() -> Result<bool, String>) -> Result<bool, String> {
    // Dropped as this returns, before the caller's `scratch`, so a failing test kills the child before
    // the scratch folder goes.
    let mut child = spawn_child(&case_json(scratch.path(), case))?;
    let started = Instant::now();
    loop {
        // Asked before the look, which then sees all that a child that has ended ever did.
        let ended = child.0.try_wait().map_err(|error| format!("the child cannot be asked: {error}"))?;
        if begun()? {
            break;
        }
        assert!(ended.is_none(), "{}: the child ended before it had begun: {ended:?}", case.name);
        assert!(started.elapsed() < PATIENCE, "{}: the child never began", case.name);
        std::thread::sleep(Duration::from_millis(2));
    }
    // The kill goes to the process this test started, by its id, and to none once that has ended.
    child.0.kill().map_err(|error| format!("the child is not killed by its id: {error}"))?;
    let status = child.0.wait().map_err(|error| format!("the child is not reaped: {error}"))?;
    assert!(status.signal() == Some(9) || status.success(), "{}: the child ended by neither the kill nor its export's end: {status}", case.name);
    Ok(!status.success())
}

/// Kill `case` as [`killed_once`] does, once it has begun writing, and answer what a start may remove of what it
/// left: every file and folder `before` does not hold, but of an own folder of the export's that folder alone.
fn killed_part_way(scratch: &Scratch, case: &Case, before: &(Vec<PathBuf>, Vec<PathBuf>)) -> Result<BTreeSet<PathBuf>, String> {
    let named = |file: &Path, starts: &[&str]| file.file_name().is_some_and(|name| starts.iter().any(|start| name.to_string_lossy().starts_with(start)));
    let killed = killed_once(scratch, case, || Ok(added(scratch, before)?.0.iter().any(|file| named(file, case.begun))))?;
    assert!(killed, "{}: the export ended before the kill", case.name);
    let (files, folders) = added(scratch, before)?;
    // A movie is one file from the start, so a kill part-way shows only in the child having been alive.
    let room = if case.finished == 1 { 1 } else { case.finished - 1 };
    assert!(!files.is_empty() && files.len() <= room, "{}: killed part-way, {} of {} files: {files:?}", case.name, files.len(), case.finished);
    let in_an_own_folder = |path: &Path| path.ancestors().skip(1).any(is_own_folder);
    Ok(files.into_iter().chain(folders).filter(|path| !in_an_own_folder(path)).collect())
}

/// What lies beside `scratch`'s container, in the folder above it, where an export has no place to write.
fn outside(scratch: &Scratch) -> Result<Vec<PathBuf>, String> {
    entries_under(scratch.root(), &[&scratch.path().to_path_buf()])
}

/// Whether `path` is named as the folders exports render in are.
fn is_own_folder(path: &Path) -> bool {
    path.file_name().is_some_and(|name| name.to_string_lossy().starts_with(".craftbridge-export-"))
}

/// What `recovery` says it removed, by the paths inside `scratch`'s container.
fn removed_in(scratch: &Scratch, recovery: &Recovery) -> Result<BTreeSet<PathBuf>, String> {
    let container = scratch.path().canonicalize().map_err(|error| format!("the container resolves: {error}"))?;
    Ok(recovery.removed.iter().map(|path| path.strip_prefix(&container).unwrap_or(path).to_path_buf()).collect())
}

#[test]
fn a_killed_render_leaves_no_partial_file_after_a_restart() {
    for name in CASES {
        let scratch = Scratch::new().expect("a scratch folder");
        let case = case_in(&scratch, name).expect("a case of that name");
        std::fs::write(scratch.path().join("kept.txt"), b"not an output").expect("a file the export has no part in");
        // Nothing tells a folder of either of the exporter's names that no export made from one an export of a
        // build without folders of its own left, so no start takes one.
        for start in EXPORTERS_FOLDER {
            std::fs::create_dir(scratch.path().join(format!("{start}unmade"))).expect("an empty folder no export made");
        }
        let before = contents_in(&scratch).expect("the container reads");
        let left = killed_part_way(&scratch, &case, &before).expect("the render is killed part-way");
        assert!(name == "fill" || left.iter().any(|path| is_own_folder(path)), "{name}: the render wrote outside a folder of its own: {left:?}");

        let recovery = restarted(&scratch).expect("the app starts again");
        assert_eq!(contents_in(&scratch).expect("the container reads"), before, "{name}: a restart leaves what was there, and that alone: {recovery:?}");
        assert_eq!(
            removed_in(&scratch, &recovery).expect("the container resolves"),
            left,
            "{name}: the restart names what the killed export wrote or made, and that alone"
        );
        assert!(recovery.refused.is_empty() && recovery.failed.is_empty(), "{name}: nothing was refused or stuck: {recovery:?}");
    }
}

/// A render killed over a file an earlier export finished leaves that file as it was, whether or not the export
/// allows missing footage, and nothing else, at the top of the storage too, where a file EffectCraft's exporter
/// makes in the folder above the output's would lie outside it.
#[test]
fn a_render_killed_while_it_replaces_a_file_leaves_that_file_alone() {
    for (output, allow_missing) in [("out/single.mp4", false), ("single.mp4", false), ("single.mp4", true)] {
        let earlier: &[u8] = b"a movie an earlier export finished";
        let scratch = Scratch::new().expect("a scratch folder");
        let movie = scratch.path().join(output);
        std::fs::create_dir_all(scratch.path().join("out")).expect("the output's folder");
        std::fs::write(&movie, earlier).expect("the file an earlier export finished");
        let (before, around) = (contents_in(&scratch).expect("the container reads"), outside(&scratch).expect("the folder above reads"));
        let left = killed_part_way(&scratch, &single(scratch.path(), output, allow_missing), &before).expect("the render is killed part-way");
        assert_eq!(outside(&scratch).expect("the folder above reads"), around, "{output}: the render wrote outside the storage");

        let recovery = restarted(&scratch).expect("the app starts again");
        assert_eq!(std::fs::read(&movie).ok().as_deref(), Some(earlier), "{output}: the restart did not leave the earlier file: {recovery:?}");
        assert_eq!(contents_in(&scratch).expect("the container reads"), before, "{output}: the kill and the restart left something else: {recovery:?}");
        assert_eq!(
            removed_in(&scratch, &recovery).expect("the container resolves"),
            left,
            "{output}: the restart names what the killed export wrote or made, and that alone"
        );
        assert!(recovery.untouched.iter().any(|path| path.ends_with(output)), "{output}: the restart did not name the earlier file untouched: {recovery:?}");
        assert!(recovery.refused.is_empty() && recovery.failed.is_empty(), "{output}: {recovery:?}");
    }
}

/// A file another writer puts at the output while the export renders outlives the kill, where nothing stood before and
/// over an earlier file alike: the restart takes the export's own folder and nothing else.
#[test]
fn a_file_put_at_the_output_while_an_export_renders_outlives_its_kill() {
    for earlier in [None, Some(b"a movie an earlier export finished")] {
        let theirs: &[u8] = b"what something else put there";
        let scratch = Scratch::new().expect("a scratch folder");
        let movie = scratch.path().join("single.mp4");
        if let Some(earlier) = earlier {
            std::fs::write(&movie, earlier).expect("the file an earlier export finished");
        }
        let case = single(scratch.path(), "single.mp4", false);
        let killed = killed_once(&scratch, &case, || {
            let begun = outputs_in(&scratch)?.iter().any(|file| file.components().count() > 1 && file.ends_with("single.mp4"));
            if begun {
                std::fs::write(&movie, theirs).map_err(|error| error.to_string())?;
            }
            Ok(begun)
        })
        .expect("the render is killed part-way");
        assert!(killed, "the export ended before the kill");

        let recovery = restarted(&scratch).expect("the app starts again");
        let there = contents_in(&scratch).expect("the container reads");
        assert_eq!((there, std::fs::read(&movie).ok().as_deref()), ((vec![PathBuf::from("single.mp4")], vec![]), Some(theirs)), "{recovery:?}");
    }
}

/// A kill while thousands of frames move over the frames of an earlier export leaves each of them the earlier one or
/// the new one, whole, and nothing else, inside or outside the storage: the restart takes none of them. The kill
/// comes as a frame is seen to have moved: the first, and one half-way.
#[test]
fn a_kill_while_frames_move_leaves_every_frame_whole() {
    let mut moved = Vec::new();
    for seen in [0, FRAMES / 2] {
        let scratch = Scratch::new().expect("a scratch folder");
        let frame = |number: usize| scratch.path().join(format!("frame_{number:05}.png"));
        let earlier = |number: usize| format!("frame {number} of an earlier export").into_bytes();
        for number in 0..FRAMES {
            std::fs::write(frame(number), earlier(number)).expect("a frame of an earlier export");
        }
        let (before, around) = (contents_in(&scratch).expect("the container reads"), outside(&scratch).expect("the folder above reads"));
        let case = case_in(&scratch, "frames").expect("a case of that name");
        let killed = killed_once(&scratch, &case, || Ok(std::fs::read(frame(seen)).map_err(|error| error.to_string())? != earlier(seen)));

        let recovery = restarted(&scratch).expect("the app starts again");
        assert_eq!(contents_in(&scratch).expect("the container reads"), before, "the kill and the restart left something else, or took a frame");
        assert_eq!(outside(&scratch).expect("the folder above reads"), around, "the export wrote outside the storage");
        assert!(
            removed_in(&scratch, &recovery).expect("the container resolves").iter().all(|path| is_own_folder(path)),
            "the restart removed more than the export's own folder"
        );
        let new = (0..FRAMES).filter(|number| std::fs::read(frame(*number)).expect("the frame reads") != earlier(*number)).collect::<Vec<_>>();
        assert!(new.iter().all(|number| image::open(frame(*number)).is_ok()), "a frame is neither the earlier one nor the new one, whole");
        assert!(killed.expect("the export runs") || new.len() == FRAMES, "an export that ended by itself left an earlier frame");
        moved.push(new.len());
    }
    // One export may have finished before its kill ([`killed_once`]).
    assert!(moved.iter().any(|moved| (1..FRAMES).contains(moved)), "no kill came while the frames moved: {moved:?} of {FRAMES}");
}

/// A kill while a sequence keeps every frame, in a folder the app may put nothing new in, leaves each as it was, and
/// the restart takes the folder the exporter looked for them in, which lies in one of the app's working folders.
#[test]
fn a_kill_while_every_frame_is_kept_leaves_each_as_it_was() {
    use std::os::unix::fs::PermissionsExt;
    let scratch = Scratch::new().expect("a scratch folder");
    let (done, models) = (scratch.path().join("done"), &scratch.folders.models);
    std::fs::create_dir(&done).expect("the frames' folder");
    let frames = (0..FRAMES).map(|number| done.join(format!("frame_{number:05}.png"))).collect::<Vec<_>>();
    frames.iter().for_each(|frame| std::fs::write(frame, b"an earlier frame").expect("an earlier frame"));
    let set = |mode| std::fs::set_permissions(&done, std::fs::Permissions::from_mode(mode)).expect("the folder's permissions");
    set(0o555);
    let mut case = case_in(&scratch, "frames").expect("a case of that name");
    case.setup.push(("renderQueue.add", json!({"output": done.join("frame.png"), "format": "png", "skipExisting": true})));
    case.request = json!({"queue": true});
    let before = contents_in(&scratch).expect("the container reads");
    // Each attempt that finishes before its kill leaves the next what it found.
    let killed = (0..5).any(|_| {
        let begun = || Ok(models.is_dir() && entries_under(models, &[])?.iter().any(|path| path.ends_with("frame_00000.png")));
        killed_once(&scratch, &case, begun).expect("the export runs")
    });
    let closed = std::fs::write(done.join("probe"), b"").is_err();
    let recovery = restarted(&scratch).expect("the app starts again");
    set(0o755);
    // No folder is closed to a user every permission yields to.
    if !closed {
        return;
    }
    assert!(killed, "no kill came while the export ran");
    assert_eq!(contents_in(&scratch).expect("the container reads"), before, "{recovery:?}");
    assert!(frames.iter().all(|frame| std::fs::read(frame).expect("the frame") == b"an earlier frame"));
    let removed = removed_in(&scratch, &recovery).expect("the container resolves");
    let in_models = |path: &PathBuf| is_own_folder(path) && scratch.path().join(path).parent() == Some(models);
    assert!(removed.len() == 1 && removed.iter().all(in_models), "{removed:?}");
    assert_eq!(entries_under(models, &[]).expect("the models folder reads"), Vec::<PathBuf>::new());
    assert!(recovery.refused.is_empty() && recovery.failed.is_empty(), "{recovery:?}");
}

#[test]
fn a_finished_render_keeps_its_files_across_a_restart() {
    for name in CASES {
        let scratch = Scratch::new().expect("a scratch folder");
        let case = case_in(&scratch, name).expect("a case of that name");
        let before = outputs_in(&scratch).expect("the container reads");
        let engine = start(scratch.path()).expect("the app starts");
        export_of(&engine, &case_json(scratch.path(), &case)).unwrap_or_else(|error| panic!("{}: {error}", case.name));
        engine.close().expect("the engine closes");
        let finished = outputs_in(&scratch).expect("the container reads");
        assert_eq!(finished.len() - before.len(), case.finished, "{}: the render wrote every file: {finished:?}", case.name);

        let recovery = restarted(&scratch).expect("the app starts again");
        assert_eq!(outputs_in(&scratch).expect("the container reads"), finished, "{}: a restart keeps a finished render's files", case.name);
        assert!(recovery.removed.is_empty(), "{}: nothing was deleted: {recovery:?}", case.name);
    }
}

/// The case `name` with its files in `scratch`'s container. The template's is made first, and opened
/// once so the media the engine extracts beside it is there before the files an export writes are
/// counted: the extraction is not the export's.
fn case_in(scratch: &Scratch, name: &str) -> Result<Case, String> {
    if name == "template" {
        template::make(scratch, template::SIZE, template::SECONDS, "Arial")?;
        let engine = start(scratch.path())?;
        engine.request("template.open", json!({"template": scratch.path().join(template::FILE).display().to_string()})).map_err(|error| error.to_string())?;
        engine.close().map_err(|error| error.to_string())?;
    }
    cases(scratch.path()).into_iter().find(|case| case.name == name).ok_or_else(|| format!("no case named {name}"))
}
