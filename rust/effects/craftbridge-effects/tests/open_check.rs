//! The check an opening runs before it answers (AD25): EffectCraft's own footage check, run inline by
//! the plugin after a call that succeeded and whose last command that replaced the project was an
//! opening. A project names each of its media by a whole path, and the folder an app's files sit in
//! moves, so these tests stand a project whose two media lie under the project's own folder, delete one
//! of them, move the whole container under a new name, and open the project from where it now lies.
//!
//! Each of the six doors a call opens a project through answers with the medium that came along named
//! by its new path and present there, the deleted one saying `missing`, the undo history still empty
//! and the project still clean, and exactly one finished footage check in the job log. A call that
//! opens no project runs no check; nor does a call that failed, one whose opening a later replacement
//! or a save to another file undid, or a replay holding a line whose report hides how its command
//! ended. A failed atomic batch that opened another project is the engine's fault the guides state:
//! it leaves the session at the other project's file, and the call runs no check there.

mod mcp_lines;
mod scratch;

use craftbridge_core::CraftApp;
use craftbridge_effects::EffectCraftApp;
use mcp_lines::mcp_line;
use serde_json::{Value, json};
use std::path::{Path, PathBuf};

/// A one-pixel PNG: real media, which the import probes from the file itself and the check then
/// only has to find where it lies.
const PIXEL: &[u8] = &[
    137, 80, 78, 71, 13, 10, 26, 10, 0, 0, 0, 13, 73, 72, 68, 82, 0, 0, 0, 1, 0, 0, 0, 1, 8, 6, 0, 0, 0, 31, 21, 196, 137, 0, 0, 0, 13, 73, 68, 65, 84, 120,
    218, 99, 100, 96, 248, 95, 15, 0, 2, 135, 1, 128, 235, 71, 186, 146, 0, 0, 0, 0, 73, 69, 78, 68, 174, 66, 96, 130,
];

/// The media's folder, under the project's own folder: where a moved project can look its media up
/// again, and where both of these lie until one is deleted.
const MEDIA: &str = "card/media";
/// The medium that comes along with the moved container, which the check finds at its new path.
const FOUND: &str = "clip.png";
/// The medium deleted before the move, which the check leaves as missing.
const GONE: &str = "gone.png";
/// The saved project, in its own folder inside the container.
const PROJECT: &str = "card/card.ecproj";

/// One way a call reaches the session, given the project to work on, answering what the call answered.
type Door = fn(&mut EffectCraftApp, &Path) -> Result<Value, String>;

fn call(app: &mut EffectCraftApp, method: &str, params: &Value) -> Result<Value, String> {
    app.request(method, params.clone()).map_err(|error| format!("`{method}` {params}: {error}"))
}

/// One command through `exec`.
fn query(app: &mut EffectCraftApp, name: &str, params: &Value) -> Result<Value, String> {
    call(app, "exec", &json!({"command": name, "params": params}))
}

/// How each finished footage check the job log holds ended, oldest first.
fn finished_checks(app: &mut EffectCraftApp) -> Result<Vec<String>, String> {
    let jobs = query(app, "jobs.list", &json!({}))?;
    let finished = jobs.get("finished").and_then(Value::as_array).ok_or_else(|| format!("`jobs.list` answers its finished jobs: {jobs}"))?;
    Ok(finished
        .iter()
        .filter(|job| job.get("kind").and_then(Value::as_str) == Some("footageCheck"))
        .map(|job| job.get("status").and_then(Value::as_str).unwrap_or("no status").to_string())
        .collect())
}

/// The container standing moved: the moved folder, and the scratch holding the original's parent,
/// which takes them both away afterwards.
struct Moved {
    scratch: scratch::Scratch,
    new: PathBuf,
}

impl Moved {
    /// The project as the moved container holds it now.
    fn project(&self) -> PathBuf {
        self.new.join(PROJECT)
    }

    /// The medium that came along with the container, where it lies now.
    fn clip(&self) -> PathBuf {
        self.new.join(MEDIA).join(FOUND)
    }

    /// An app on the moved container, as an app is on the container it was given.
    fn app(&self) -> Result<EffectCraftApp, String> {
        let folders = scratch::folders_in(&self.new, None, Vec::new());
        folders.prepare().map_err(|error| format!("the moved container is prepared: {error}"))?;
        EffectCraftApp::new(&folders).map_err(|error| format!("an app on the moved container: {error}"))
    }
}

/// Stand a project whose two media lie under the project's own folder, delete one of them, and move
/// the whole container under a new name, as an iOS update or a move to adopted storage moves everything
/// at once. Nothing that stood the project opened one, so the saving app holds no finished check.
fn a_moved_project() -> Result<Moved, String> {
    let scratch = scratch::Scratch::new().map_err(|error| format!("a scratch container: {error}"))?;
    let container = scratch.path().to_path_buf();
    let media = container.join(MEDIA);
    std::fs::create_dir_all(&media).map_err(|error| format!("the media's folder: {error}"))?;
    let mut app = scratch.app().map_err(|error| format!("an app on the container: {error}"))?;
    call(&mut app, "exec", &json!({"command": "comp.new", "params": {"name": "Main", "width": 4, "height": 4, "duration": 2, "frameRate": 30}}))?;
    for medium in [FOUND, GONE] {
        std::fs::write(media.join(medium), PIXEL).map_err(|error| format!("the {medium} medium: {error}"))?;
        let made = query(&mut app, "file.import", &json!({"paths": [media.join(medium)]}))?;
        let item = made.pointer("/items/0").and_then(Value::as_u64).ok_or_else(|| format!("the {medium} import answers its item: {made}"))?;
        query(&mut app, "layer.addItem", &json!({"item": item}))?;
    }
    query(&mut app, "file.saveAs", &json!({"path": container.join(PROJECT)}))?;
    std::fs::remove_file(media.join(GONE)).map_err(|error| format!("the {GONE} medium deleted: {error}"))?;
    let checks = finished_checks(&mut app)?;
    assert!(checks.is_empty(), "nothing that stood the project opened one, so no footage check ran: {checks:?}");
    let new = scratch.root().join("moved");
    std::fs::rename(&container, &new).map_err(|error| format!("the container moved to {}: {error}", new.display()))?;
    Ok(Moved { scratch, new })
}

/// A path the way the disk spells it, so a folder reached through a symbolic link and one reached by
/// its own name are told alike.
fn resolved(path: &Path) -> Result<PathBuf, String> {
    std::fs::canonicalize(path).map_err(|error| format!("`{}` is a path on the disk: {error}", path.display()))
}

/// The value a key holds in an answered object, or JSON null.
fn held<'a>(object: &'a Value, key: &str) -> &'a Value {
    object.get(key).unwrap_or(&Value::Null)
}

/// One of the project's media as `project.summary` lists it, beside its own `item.metadata`, found by
/// the name of the file it names.
fn medium_of(app: &mut EffectCraftApp, summary: &Value, file: &str) -> Result<(Value, Value), String> {
    for item in summary.get("items").and_then(Value::as_array).ok_or_else(|| format!("the project answers its items: {summary}"))? {
        let Some(id) = item.get("id").and_then(Value::as_u64) else { continue };
        let meta = held(&query(app, "item.metadata", &json!({"item": id}))?, "item").clone();
        if meta.get("path").and_then(Value::as_str).is_some_and(|path| Path::new(path).file_name().is_some_and(|name| name == file)) {
            return Ok((item.clone(), meta));
        }
    }
    Err(format!("no medium of the project names a file called {file}: {summary}"))
}

/// What the check writes before an opening answers: exactly one finished check, the medium that came
/// along named by its new path and present there, the deleted one saying `missing`, and no undo step
/// or unsaved change.
fn opened_and_checked(app: &mut EffectCraftApp, moved: &Moved, door: &str) -> Result<(), String> {
    let checks = finished_checks(app)?;
    assert_eq!(checks, ["done"], "{door}: exactly one finished footage check");
    let summary = query(app, "project.summary", &json!({}))?;
    let (row, clip) = medium_of(app, &summary, FOUND)?;
    let named = Path::new(held(&clip, "path").as_str().unwrap_or_default());
    assert_eq!(resolved(named)?, resolved(&moved.clip())?, "{door}: the medium that came along is named where it lies now: {clip}");
    assert!(held(&clip, "fileSize").is_number(), "{door}: the medium that came along is present: {clip}");
    assert_eq!(held(&row, "missing"), &json!(false), "{door}: the medium that came along is not missing: {row}");
    let (_, deleted) = medium_of(app, &summary, GONE)?;
    assert_eq!(held(&deleted, "missing"), &json!(true), "{door}: the deleted medium says missing: {deleted}");
    assert_eq!(held(&summary, "undo"), &json!([]), "{door}: the check wrote no undo step");
    assert_eq!(held(&summary, "dirty"), &json!(false), "{door}: the check left the project clean");
    Ok(())
}

/// What a call that ran no check leaves: no finished check, and both media still named where the
/// container lay before it moved, as the project file names them.
fn answered_unchecked(app: &mut EffectCraftApp, moved: &Moved, door: &str) -> Result<(), String> {
    let checks = finished_checks(app)?;
    assert!(checks.is_empty(), "{door}: no footage check ran: {checks:?}");
    let summary = query(app, "project.summary", &json!({}))?;
    for medium in [FOUND, GONE] {
        let (_, meta) = medium_of(app, &summary, medium)?;
        let before = moved.scratch.path().join(MEDIA).join(medium);
        assert_eq!(held(&meta, "path"), &json!(before), "{door}: the {medium} medium is still named where the project file names it: {meta}");
    }
    Ok(())
}

/// Open the moved project through `door`, hold the answer to what the check wrote before it, and then
/// edit: the edit runs no second check.
fn opens_checked(door: &str, open: Door) -> Result<(), String> {
    let moved = a_moved_project()?;
    let mut app = moved.app()?;
    open(&mut app, &moved.project()).map_err(|error| format!("{door} opens the moved project: {error}"))?;
    opened_and_checked(&mut app, &moved, door)?;
    query(&mut app, "layer.newSolid", &json!({"name": "Plate"}))?;
    assert_eq!(finished_checks(&mut app)?.len(), 1, "{door}: the edit after the opening ran no second check");
    Ok(())
}

/// An opening of `path`, as a step of a batch or a `run`, or a line of a replay.
fn opening(path: &Path) -> Value {
    json!({"command": "file.open", "params": {"path": path}})
}

/// A step or line that fails wherever it runs and replaces nothing: a text layer for a composition
/// that is not there.
fn a_layer_for_no_composition() -> Value {
    json!({"command": "layer.newText", "params": {"text": "No", "comp": 999_999}})
}

/// The report of a replay of a script whose lines are `lines`, in order.
fn replayed(app: &mut EffectCraftApp, lines: &[Value]) -> Result<Value, String> {
    call(app, "replay", &json!({"script": lines.iter().map(Value::to_string).collect::<Vec<_>>().join("\n")}))
}

#[test]
fn the_tables_open_answers_with_the_media_checked() -> Result<(), String> {
    opens_checked("the table's `open`", |app, path| call(app, "open", &json!({"path": path})))
}

#[test]
fn exec_answers_its_opening_with_the_media_checked() -> Result<(), String> {
    opens_checked("`exec`", |app, path| query(app, "file.open", &json!({"path": path})))
}

#[test]
fn a_run_step_answers_its_opening_with_the_media_checked() -> Result<(), String> {
    opens_checked("a `run` step", |app, path| call(app, "run", &json!({"steps": [opening(path)]})))
}

#[test]
fn a_replay_start_line_answers_its_opening_with_the_media_checked() -> Result<(), String> {
    opens_checked("a `replay` start line", |app, path| replayed(app, &[json!({"start": {"project": path}})]))
}

#[test]
fn the_mcp_open_project_tool_answers_with_the_media_checked() -> Result<(), String> {
    opens_checked("the line's `open_project`", |app, path| mcp_line(app, "open_project", &json!({"path": path})))
}

#[test]
fn the_mcp_execute_command_tool_answers_its_opening_with_the_media_checked() -> Result<(), String> {
    opens_checked("the line's `execute_command`", |app, path| mcp_line(app, "execute_command", &json!({"command": "file.open", "params": {"path": path}})))
}

/// Every other call whose last replacement is an opening checks too: a batch or a `run` whose opening
/// came after another replacement, the recent opening, a replay's command line, and the line's other
/// tools that run commands.
#[test]
fn every_call_whose_last_replacement_is_an_opening_checks() -> Result<(), String> {
    let doors: [(&str, Door); 7] = [
        ("a batch through `exec`", |app, path| query(app, "engine.batch", &json!({"steps": [{"command": "file.newProject"}, opening(path)]}))),
        ("a `run` that edits after its opening", |app, path| {
            call(app, "run", &json!({"steps": [{"command": "file.newProject"}, opening(path), {"command": "comp.new", "params": {"name": "After"}}]}))
        }),
        ("`file.openRecent`, once a save stands a recent project", |app, path| {
            query(app, "file.saveAs", &json!({"path": path.with_file_name("recent.ecproj")}))?;
            query(app, "file.openRecent", &json!({"path": path}))
        }),
        ("a `replay` command line", |app, path| replayed(app, &[opening(path)])),
        ("the line's `command_run`", |app, path| mcp_line(app, "command_run", &json!({"id": "file.open", "params": {"path": path}}))),
        ("the line's `batch`", |app, path| mcp_line(app, "batch", &json!({"steps": [opening(path)]}))),
        ("the line's `command_batch`", |app, path| mcp_line(app, "command_batch", &json!({"steps": [opening(path)]}))),
    ];
    for (door, open) in doors {
        let moved = a_moved_project()?;
        let mut app = moved.app()?;
        open(&mut app, &moved.project()).map_err(|error| format!("{door} opens the moved project: {error}"))?;
        let checks = finished_checks(&mut app)?;
        assert_eq!(checks, ["done"], "{door}: exactly one finished footage check");
    }
    Ok(())
}

/// A call that opens no project runs no check, while a project with media to look at is open: edits
/// through `exec`, `run` and the line's tools, the table's `save` and a read of the project add no
/// finished check to `jobs.list`, which holds exactly one per opening.
#[test]
fn a_call_that_opens_no_project_runs_no_check() -> Result<(), String> {
    let moved = a_moved_project()?;
    let mut app = moved.app()?;
    call(&mut app, "open", &json!({"path": moved.project()}))?;
    let edit = json!({"command": "layer.newSolid", "params": {"name": "Plate"}});
    call(&mut app, "exec", &edit)?;
    call(&mut app, "run", &json!({"steps": [edit, edit]}))?;
    call(&mut app, "save", &json!({}))?;
    mcp_line(&mut app, "execute_command", &edit)?;
    mcp_line(&mut app, "batch", &json!({"steps": [edit]}))?;
    mcp_line(&mut app, "get_project", &json!({}))?;
    assert_eq!(finished_checks(&mut app)?, ["done"], "only the opening checked, and no call after it");
    query(&mut app, "file.open", &json!({"path": moved.project()}))?;
    assert_eq!(finished_checks(&mut app)?, ["done", "done"], "the second opening checked once more");
    Ok(())
}

/// A call that failed runs no check, even when its opening stood: a `run`, a batch that keeps its
/// steps and the line's tool batches stop at a failed step after their opening, a replay reports a
/// failed line, and a replay that allows errors reports one too, with the error beside it.
#[test]
fn a_call_that_failed_runs_no_check() -> Result<(), String> {
    let calls: [(&str, Door); 6] = [
        ("a `run` whose later step failed", |app, path| call(app, "run", &json!({"steps": [opening(path), a_layer_for_no_composition()]}))),
        ("a batch that keeps its steps", |app, path| {
            query(app, "engine.batch", &json!({"atomic": false, "steps": [opening(path), a_layer_for_no_composition()]}))
        }),
        ("a `replay` whose later line failed", |app, path| replayed(app, &[json!({"start": {"project": path}}), a_layer_for_no_composition()])),
        ("a `replay` that allows errors", |app, path| {
            replayed(app, &[json!({"start": {"project": path}, "allow_errors": true}), a_layer_for_no_composition()])
        }),
        ("the line's `batch` that keeps its steps", |app, path| {
            mcp_line(app, "batch", &json!({"atomic": false, "steps": [opening(path), a_layer_for_no_composition()]}))
        }),
        ("the line's `command_batch`", |app, path| mcp_line(app, "command_batch", &json!({"steps": [opening(path), a_layer_for_no_composition()]}))),
    ];
    let moved = a_moved_project()?;
    let mut app = moved.app()?;
    for (door, failing) in calls {
        let failed = match failing(&mut app, &moved.project()) {
            Err(_) => true,
            Ok(report) => {
                held(&report, "ok") == &json!(false) || held(&report, "steps").as_array().into_iter().flatten().any(|step| step.get("error").is_some())
            }
        };
        assert!(failed, "{door} failed");
        answered_unchecked(&mut app, &moved, door)?;
    }
    Ok(())
}

/// An opening a later replacement or a save to another file undid runs no check: the project the call
/// leaves open is not the one its opening read from the file the session stands at.
#[test]
fn an_opening_undone_later_in_the_call_runs_no_check() -> Result<(), String> {
    let calls: [(&str, Door); 4] = [
        ("a revert after the opening", |app, path| call(app, "run", &json!({"steps": [opening(path), {"command": "file.revert"}]}))),
        ("a save as after the opening", |app, path| {
            let elsewhere = path.with_file_name("copy.ecproj");
            call(app, "run", &json!({"steps": [opening(path), {"command": "file.saveAs", "params": {"path": elsewhere}}]}))
        }),
        ("a save to a path after the opening", |app, path| {
            let elsewhere = path.with_file_name("other.ecproj");
            query(app, "engine.batch", &json!({"steps": [opening(path), {"command": "file.save", "params": {"path": elsewhere}}]}))
        }),
        ("an increment and save after the opening", |app, path| {
            mcp_line(app, "command_batch", &json!({"steps": [opening(path), {"command": "file.incrementAndSave"}]}))
        }),
    ];
    let moved = a_moved_project()?;
    let mut app = moved.app()?;
    for (door, undone) in calls {
        undone(&mut app, &moved.project()).map_err(|error| format!("{door}: {error}"))?;
        answered_unchecked(&mut app, &moved, door)?;
    }
    Ok(())
}

/// A second project beside the moved one, in its own folder, with a medium of its own named as the
/// moved project's deleted one is, which a check searching this folder for the moved project's media
/// would take for that one.
fn a_neighbour(moved: &Moved) -> Result<PathBuf, String> {
    let folder = moved.new.join("neighbour");
    std::fs::create_dir_all(&folder).map_err(|error| format!("the neighbour's folder: {error}"))?;
    std::fs::write(folder.join(GONE), PIXEL).map_err(|error| format!("the neighbour's medium: {error}"))?;
    let project = folder.join("neighbour.ecproj");
    let mut builder = moved.app()?;
    query(&mut builder, "file.import", &json!({"paths": [folder.join(GONE)]}))?;
    query(&mut builder, "file.saveAs", &json!({"path": project}))?;
    Ok(project)
}

/// The engine's fault, held as a statement: an atomic batch that opened another project and then
/// failed restores the project, but leaves the session at the other project's file
/// (`crates/engine/src/cmd/batch.rs`:102-109 at the pin). The call failed, so it runs no check, and the
/// restored project's media are not looked for in the other project's folder.
#[test]
fn a_failed_batch_that_opened_another_project_runs_no_check() -> Result<(), String> {
    let moved = a_moved_project()?;
    let neighbour = a_neighbour(&moved)?;
    let mut app = moved.app()?;
    call(&mut app, "open", &json!({"path": moved.project()}))?;
    let failure = match query(&mut app, "engine.batch", &json!({"steps": [opening(&neighbour), a_layer_for_no_composition()]})) {
        Ok(answer) => return Err(format!("the batch's second step names a composition that is not there: {answer}")),
        Err(error) => error,
    };
    assert!(failure.contains("step 2 (layer.newText)") && failure.contains("the batch was rolled back"), "the batch rolled back: {failure}");
    let summary = query(&mut app, "project.summary", &json!({}))?;
    let stands_at = Path::new(held(&summary, "path").as_str().unwrap_or_default());
    assert_eq!(resolved(stands_at)?, resolved(&neighbour)?, "the rollback leaves the session at the neighbour's file, the engine's fault");
    assert_eq!(finished_checks(&mut app)?, ["done"], "only the moved project's own opening checked");
    let (_, deleted) = medium_of(&mut app, &summary, GONE)?;
    assert_eq!(held(&deleted, "missing"), &json!(true), "the restored project's deleted medium is still missing: {deleted}");
    let before = moved.scratch.path().join(MEDIA).join(GONE);
    assert_eq!(held(&deleted, "path"), &json!(before), "the deleted medium is not taken for the neighbour's: {deleted}");
    Ok(())
}

/// A replay line that expects an error reports a met expectation as it reports a command that
/// succeeded (`crates/engine/src/replay.rs`:471 at the pin), so a batch that opened another project and
/// rolled back is reported ok. Such a replay runs no check.
#[test]
fn a_replay_line_whose_report_hides_how_its_command_ended_runs_no_check() -> Result<(), String> {
    let moved = a_moved_project()?;
    let neighbour = a_neighbour(&moved)?;
    let mut app = moved.app()?;
    let batch = json!({"steps": [opening(&neighbour), a_layer_for_no_composition()]});
    let report =
        replayed(&mut app, &[json!({"start": {"project": moved.project()}}), json!({"command": "engine.batch", "params": batch, "expect_error": true})])?;
    assert_eq!(held(&report, "ok"), &json!(true), "the replay reports every line ok: {report}");
    answered_unchecked(&mut app, &moved, "the replay whose line expected its batch to fail")
}
