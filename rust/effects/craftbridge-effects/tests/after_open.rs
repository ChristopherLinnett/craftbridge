//! The check every opening runs before it answers: EffectCraft's own footage check, run inline by
//! the plugin after any call that replaced the project, so an opened project answers with its media
//! already looked at (AD25). A project names each of its media by a full path, and the folder an
//! app's files sit in moves: iOS builds a new path for the container at every update of the app,
//! and Android documents a moved app's path as one that can change. So this test stands a project
//! whose two media lie under the project's own folder, deletes one of them, moves the whole
//! container under a new name, and opens the project from where it now lies — through one of the
//! six ways a call can reach the session: the table's `open`, `exec` and a single `run` step, a
//! `replay` script's `start` line, and an MCP line's `open_project` tool and `execute_command`
//! tool. Each one answers with the medium that came along named by its new path and present there,
//! the deleted one saying `missing`, the undo history still empty and the project still clean, and
//! exactly one finished footage check in the job log; the edit that follows that opening adds no
//! second check. A call that replaces no project runs no check at all: the imports and their probes,
//! the saving and the deleting that stand a project answer no footage check of their own, and a
//! door's own reads of the state, which replace nothing, run none either.

mod scratch;

use craftbridge_core::CraftApp;
use craftbridge_effects::EffectCraftApp;
use scratch::mcp_line;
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

/// One way a call reaches the session, told to open a project: the table's `open`, `exec` and a
/// single `run` step, `replay`'s `start` line, and the MCP line's `open_project`, whose opening the
/// server builds itself, and `execute_command`, whose command the server runs itself.
const DOORS: [(&str, fn(&mut EffectCraftApp, &Path) -> Result<(), String>); 6] = [
    ("the table's `open`", |app, path| call(app, "open", &json!({"path": path}))),
    ("`exec`", |app, path| call(app, "exec", &json!({"command": "file.open", "params": {"path": path}}))),
    ("a `run` step", |app, path| call(app, "run", &json!({"steps": [{"command": "file.open", "params": {"path": path}}]}))),
    ("a `replay` start", |app, path| call(app, "replay", &json!({"script": json!({"start": {"project": path}}).to_string()}))),
    ("the line's `open_project`", |app, path| mcp_line(app, "open_project", &json!({"path": path})).map(|_| ())),
    ("the line's `execute_command`", |app, path| mcp_line(app, "execute_command", &json!({"command": "file.open", "params": {"path": path}})).map(|_| ())),
];

fn call(app: &mut EffectCraftApp, method: &str, params: &Value) -> Result<(), String> {
    app.request(method, params.clone()).map(|_| ()).map_err(|error| format!("`{method}` {params}: {error}"))
}

/// One query through the plain door of `exec`: a read of the state, which replaces nothing and so
/// runs no check of its own.
fn query(app: &mut EffectCraftApp, name: &str, params: &Value) -> Result<Value, String> {
    app.request("exec", json!({"command": name, "params": params})).map_err(|error| format!("`{name}` answers: {error}"))
}

/// The footage checks the job log holds, oldest first: each row's number and how it ended. The
/// number is the one in the row's `id`, `task:<n>` — the session gives every job the number one
/// past the last as it starts it and repeats none, openings included — and a row carries nothing
/// else a caller could tell an opening by: no hour but its own seconds, and no project at all.
fn check_rows(app: &mut EffectCraftApp) -> Result<Vec<(u64, String)>, String> {
    let jobs = query(app, "jobs.list", &json!({}))?;
    Ok(jobs
        .get("finished")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter(|job| job.get("kind").and_then(Value::as_str) == Some("footageCheck"))
        .map(|job| {
            let number =
                job.get("id").and_then(Value::as_str).and_then(|id| id.strip_prefix("task:")).and_then(|number| number.parse().ok()).unwrap_or_default();
            (number, job.get("status").and_then(Value::as_str).unwrap_or("no status").to_string())
        })
        .collect())
}

/// The finished footage checks the job log holds, by how each ended: the check's own records, one
/// for every opening that had media to look at.
fn finished_checks(app: &mut EffectCraftApp) -> Result<Vec<String>, String> {
    Ok(check_rows(app)?.into_iter().map(|(_, ended)| ended).collect())
}

/// The container standing moved, with everything an app needs to open the project from where it
/// now lies: the moved folder, and the scratch holding the original's parent, which takes them
/// both away afterwards.
struct Moved {
    scratch: scratch::Scratch,
    new: PathBuf,
}

impl Moved {
    /// The project as the moved container holds it now.
    fn project(&self) -> PathBuf {
        self.new.join(PROJECT)
    }

    /// The medium that came along with the container, as the project names it now.
    fn clip(&self) -> PathBuf {
        self.new.join(MEDIA).join(FOUND)
    }

    /// An app on the moved container, as an app is on the container it was given. The scratch is
    /// held alive to, so the moved folder still sits under a temporary root that outlives the app.
    fn app(&self) -> Result<EffectCraftApp, String> {
        assert!(self.new.starts_with(self.scratch.root()), "the moved container still lies in the scratch's root");
        let folders = scratch::folders_in(&self.new, None, Vec::new());
        folders.prepare().map_err(|error| format!("the moved container is prepared: {error}"))?;
        EffectCraftApp::new(&folders).map_err(|error| format!("an app on the moved container: {error}"))
    }
}

/// Stand a project whose two media lie under the project's own folder, delete one of them, and
/// move the whole container under a new name, as an iOS update or a move to adopted storage moves
/// everything at once. No call along the way replaced a project — the imports went through the door
/// that copies what an import writes beside its source, and that door's probes run on sessions of
/// their own, not doors — so the saving app answers no finished footage check before the move.
fn a_moved_project() -> Result<Moved, String> {
    let scratch = scratch::Scratch::new().map_err(|error| format!("a scratch container: {error}"))?;
    let container = scratch.path().to_path_buf();
    for medium in [FOUND, GONE] {
        let file = scratch.path().join(MEDIA).join(medium);
        std::fs::create_dir_all(file.parent().ok_or_else(|| "the medium's folder".to_string())?).map_err(|error| format!("the medium's folder: {error}"))?;
        std::fs::write(&file, PIXEL).map_err(|error| format!("{}: {error}", file.display()))?;
    }
    let mut app = scratch.app().map_err(|error| format!("an app on the container: {error}"))?;
    let media = container.join(MEDIA);
    let mut items = Vec::new();
    for medium in [FOUND, GONE] {
        let made = app
            .request("exec", json!({"command": "file.import", "params": {"paths": [media.join(medium).to_string_lossy()]}}))
            .map_err(|error| format!("importing the {medium} medium: {error}"))?;
        items.push(
            made.get("items")
                .and_then(Value::as_array)
                .and_then(|items| items.first())
                .and_then(Value::as_u64)
                .ok_or_else(|| format!("the {medium} import answers its item: {made}"))?,
        );
    }
    // The composition is the project's one layer's holder: the media are in it, so the opened
    // project shows what it shows and not an inventory of unused items.
    call(&mut app, "exec", &json!({"command": "comp.new", "params": {"name": "Main", "width": 4, "height": 4, "duration": 2, "frameRate": 30}}))?;
    for item in items {
        call(&mut app, "exec", &json!({"command": "layer.addItem", "params": {"item": item}}))?;
    }
    call(&mut app, "exec", &json!({"command": "file.saveAs", "params": {"path": container.join(PROJECT).to_string_lossy()}}))?;
    std::fs::remove_file(media.join(GONE)).map_err(|error| format!("{} deleted: {error}", media.join(GONE).display()))?;
    let checks = finished_checks(&mut app)?;
    assert!(checks.is_empty(), "nothing that stood the project replaced a project, so no footage check ran: {checks:?}");
    let new = scratch.root().join("moved");
    std::fs::rename(&container, &new).map_err(|error| format!("the container moved to {}: {error}", new.display()))?;
    Ok(Moved { scratch, new })
}

/// Open the moved project through every door in turn, and hold each answer to what the check must
/// have written before it: the found medium named by its new path, and a file there, the deleted
/// one saying `missing`, the undo history empty, the project clean, and exactly one finished
/// footage check. Then an edit, and no second check.
#[test]
fn every_open_answers_with_the_projects_media_already_checked() -> Result<(), String> {
    for (door, open) in DOORS {
        let moved = a_moved_project()?;
        let mut app = moved.app()?;
        open(&mut app, &moved.project()).map_err(|error| format!("{door} opens the moved project: {error}"))?;

        let checks = finished_checks(&mut app)?;
        assert_eq!(checks, vec!["done".to_string()], "{door}: exactly one finished footage check, finished: {checks:?}");
        let summary = standing_at_the_moved_project(&mut app, &moved, door)?;
        let clip = medium_of(&mut app, &summary, FOUND)?.ok_or_else(|| format!("{door}: the found medium is in the opened project"))?;
        assert_eq!(
            resolved(held(&clip, "path").as_str().unwrap_or_default())?,
            resolved(&moved.clip().to_string_lossy())?,
            "{door}: the found medium is named by a path the disk resolves to where it now lies"
        );
        assert!(held(&clip, "fileSize").is_number(), "{door}: the found medium is a file where it is now named: {clip}");
        assert_eq!(held(row(&summary, &clip)?, "missing"), &json!(false), "{door}: the found medium says missing `false`");
        let deleted = medium_of(&mut app, &summary, GONE)?.ok_or_else(|| format!("{door}: the deleted medium is in the opened project"))?;
        assert_eq!(held(&deleted, "missing"), &json!(true), "{door}: the deleted medium says missing: {deleted}");
        assert_eq!(held(&summary, "undo"), &json!([]), "{door}: the check wrote no undo step: {}", held(&summary, "undo"));
        assert_eq!(held(&summary, "dirty"), &json!(false), "{door}: the check left the project clean: {}", held(&summary, "dirty"));

        call(&mut app, "exec", &json!({"command": "layer.newSolid", "params": {"name": "Plate"}}))
            .map_err(|error| format!("{door}: an edit after the opening: {error}"))?;
        let after = finished_checks(&mut app)?;
        assert_eq!(after.len(), 1, "{door}: the edit after the opening ran no second footage check: {after:?}");
    }
    Ok(())
}

/// The project summary the session answers once the call stands at the moved project's file, which
/// it holds: the call opened the moved project, whether or not it then searched for its media.
fn standing_at_the_moved_project(app: &mut EffectCraftApp, moved: &Moved, door: &str) -> Result<Value, String> {
    let summary = query(app, "project.summary", &json!({})).map_err(|error| format!("{door}: the opened project answers: {error}"))?;
    let opened = summary.get("path").and_then(Value::as_str).ok_or_else(|| format!("{door}: the opened project names its file: {summary}"))?;
    assert_eq!(resolved(opened)?, resolved(&moved.project().to_string_lossy())?, "{door}: the call answers the project where the container now lies");
    Ok(summary)
}

/// A path the way the disk spells it, so a folder reached through a symbolic link and one reached
/// by its own name are told alike.
fn resolved(path: &str) -> Result<String, String> {
    std::fs::canonicalize(path).map(|path| path.to_string_lossy().to_string()).map_err(|error| format!("`{path}` is a path on the disk: {error}"))
}

/// Whether the session stands at `file`, by the path `project.summary` answers it with, both read
/// as the disk spells them.
fn stands_at(summary: &Value, file: &Path) -> Result<bool, String> {
    Ok(resolved(held(summary, "path").as_str().unwrap_or_default())? == resolved(&file.to_string_lossy())?)
}

/// One of the project's media, as its own `item.metadata` answers it, found by the file it names
/// however the project spells it: `None` when no footage item names a file called `file`.
fn medium_of(app: &mut EffectCraftApp, summary: &Value, file: &str) -> Result<Option<Value>, String> {
    for item in summary.get("items").and_then(Value::as_array).ok_or_else(|| "the project answers its items".to_string())? {
        let Some(id) = item.get("id").and_then(Value::as_u64) else { continue };
        let meta = query(app, "item.metadata", &json!({"item": id})).map_err(|error| format!("the item {id} answers its metadata: {error}"))?;
        let meta = meta.get("item").cloned().unwrap_or(Value::Null);
        if meta.get("path").and_then(Value::as_str).is_some_and(|path| Path::new(path).file_name().is_some_and(|name| name == file)) {
            return Ok(Some(meta));
        }
    }
    Ok(None)
}

/// The value a key holds in an answered object, or nothing: an answer read is JSON, and JSON
/// read by key may hold nothing, so no read of one indexes.
fn held<'a>(object: &'a Value, key: &str) -> &'a Value {
    object.get(key).unwrap_or(&Value::Null)
}

/// The `project.summary` row of the footage item that metadata `meta` describes.
fn row<'a>(summary: &'a Value, meta: &Value) -> Result<&'a Value, String> {
    let id = meta.get("id").and_then(Value::as_u64).ok_or_else(|| "the metadata names its item".to_string())?;
    summary
        .get("items")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .find(|item| item.get("id").and_then(Value::as_u64) == Some(id))
        .ok_or_else(|| format!("the project answers the row of item {id}"))
}

// A route that runs several commands in one call searches once, after the call, and only the
// folder of the file the session stands at; so it searches only when the project open came from
// the call's own opening of that very file. Each command is read by how it ended, never by how the
// whole call did: a failed call that keeps its opening is checked as one that answered well, and
// an opening an atomic batch rolled back, or one that failed, vouches for no folder. The latest
// opening that stands produced the project open when nothing ran after it, or when the engine
// counted no replacement the call did not; otherwise a replacement the call did not count, a save
// that gave the project another file, or a rollback that left the session at a file the restored
// project was never opened from, each leave the call answered with no search at all. A line whose
// ending the replay's report does not show is read as one that never ended: a miss, and a safe one.

/// A second project standing beside the moved one, with a medium of its own at its folder's top.
struct Neighbour {
    /// The second project's file.
    project: PathBuf,
}

/// Stand the moved container's neighbour: a project in its own folder whose one medium lies at
/// that folder's top, named `gone.png` — the very name the first project's deleted medium answers.
/// A check that searched this folder for the first project would take that medium for its own, and
/// a check of the neighbour's own project anywhere finds a medium to look at, and so leaves a
/// finished check in the job log.
fn a_neighbour(moved: &Moved) -> Result<Neighbour, String> {
    let dir = moved.new.join("neighbour");
    std::fs::create_dir_all(&dir).map_err(|error| format!("the neighbour's folder: {error}"))?;
    let medium = dir.join(GONE);
    std::fs::write(&medium, PIXEL).map_err(|error| format!("{}: {error}", medium.display()))?;
    let project = dir.join("neighbour.ecproj");
    let mut builder = moved.app().map_err(|error| format!("an app to stand the neighbour: {error}"))?;
    call(&mut builder, "exec", &json!({"command": "file.import", "params": {"paths": [medium.to_string_lossy()]}}))?;
    call(&mut builder, "exec", &json!({"command": "file.saveAs", "params": {"path": project.to_string_lossy()}}))?;
    Ok(Neighbour { project })
}

/// The report of a `replay` of a script whose lines are `lines`, in order.
fn replayed(app: &mut EffectCraftApp, lines: &[Value]) -> Result<Value, String> {
    let script = lines.iter().map(Value::to_string).collect::<Vec<_>>().join("\n");
    app.request("replay", json!({"script": script})).map_err(|error| format!("the replay answers: {error}"))
}

/// An opening of `path` as a step of an engine batch.
fn opening(path: &Path) -> Value {
    json!({"command": "file.open", "params": {"path": path.to_string_lossy()}})
}

/// The step of a tool batch that fails whatever else the batch holds: an opening of a file that
/// is not there, so the row answers its failure and the tool keeps the rows before it. Tool
/// batches name their rows' commands with `id`.
fn an_opening_of_a_file_that_is_not_there() -> Value {
    json!({"id": "file.open", "params": {"path": "/no/such/project.ecproj"}})
}

/// The step of an engine batch, or the line of a replay, that fails whatever else the call holds: a
/// text layer for a composition that is not there, which fails where the session stands and
/// replaces nothing.
fn a_layer_for_no_composition() -> Value {
    json!({"command": "layer.newText", "params": {"text": "No", "comp": 999999}})
}

/// The step of an `engine.batch` that fails whatever else the batch holds: the batch's own command,
/// which a batch refuses inside itself.
fn a_batch_inside_a_batch() -> Value {
    json!({"command": "engine.batch", "params": {"steps": []}})
}

/// The check that a project's opening ran: exactly one finished footage check, the found medium
/// named where the moved container puts it, and the deleted medium still saying missing.
fn opened_and_checked(app: &mut EffectCraftApp, moved: &Moved, door: &str) -> Result<(), String> {
    let checks = finished_checks(app)?;
    assert_eq!(checks, vec!["done".to_string()], "{door}: exactly one finished footage check, finished: {checks:?}");
    let summary = query(app, "project.summary", &json!({}))?;
    let clip = medium_of(app, &summary, FOUND)?.ok_or_else(|| format!("{door}: the found medium is in the opened project"))?;
    assert_eq!(
        resolved(held(&clip, "path").as_str().unwrap_or_default())?,
        resolved(&moved.clip().to_string_lossy())?,
        "{door}: the found medium is named by a path the disk resolves to where it now lies"
    );
    assert_eq!(held(row(&summary, &clip)?, "missing"), &json!(false), "{door}: the found medium says missing `false`");
    let deleted = medium_of(app, &summary, GONE)?.ok_or_else(|| format!("{door}: the deleted medium is in the opened project"))?;
    assert_eq!(held(&deleted, "missing"), &json!(true), "{door}: the deleted medium says missing: {deleted}");
    Ok(())
}

/// The check that a call answered the moved project with no search at all: no finished footage
/// check, and both media still named where the old container left them.
fn answered_unchecked(app: &mut EffectCraftApp, moved: &Moved, door: &str) -> Result<(), String> {
    let checks = finished_checks(app)?;
    assert!(checks.is_empty(), "{door}: no search ran at all: {checks:?}");
    media_answer_where_they_lie(app, moved, door)
}

/// The media of an opening that searched no folder: each still names its place in the old container
/// — the found one where nothing lies any more, the deleted one not a file of any other folder —
/// where the findings of a check that ran stand where the disk now has them.
fn media_answer_where_they_lie(app: &mut EffectCraftApp, moved: &Moved, door: &str) -> Result<(), String> {
    let summary = query(app, "project.summary", &json!({}))?;
    for medium in [FOUND, GONE] {
        let meta = medium_of(app, &summary, medium)?.ok_or_else(|| format!("{door}: the project still shows its {medium} medium"))?;
        assert_eq!(
            held(&meta, "path"),
            &json!(moved.scratch.path().join(MEDIA).join(medium).to_string_lossy()),
            "{door}: the {medium} medium is still named where the old container left it: {meta}"
        );
    }
    Ok(())
}

/// An atomic batch that opens a second project and then fails restores the first project, but the
/// engine's own rollback leaves the session's file and the count of replacements where the opened
/// project put them. So the call answers with the first project while the session names the
/// second's folder, and a check of the answer there would relink the first's missing medium onto a
/// file of the second's folder. The restored project must answer exactly as its own opening left
/// it, and the failed batch may run no search of its own.
#[test]
fn a_batch_that_opened_a_project_and_fails_leaves_the_restored_project_as_its_own_opening_left_it() -> Result<(), String> {
    let moved = a_moved_project()?;
    let neighbour = a_neighbour(&moved)?;
    let mut app = moved.app()?;
    call(&mut app, "open", &json!({"path": moved.project()}))?;
    let before = epoch(&mut app)?;
    let batch = json!({"command": "engine.batch", "params": {"steps": [
        {"command": "file.open", "params": {"path": neighbour.project.to_string_lossy()}},
        a_batch_inside_a_batch(),
    ]}});
    let failure = match app.request("exec", batch) {
        Ok(answer) => return Err(format!("the batch's second step is one a batch cannot run inside itself: {answer}")),
        Err(error) => error.to_string(),
    };
    // The batch reached its rollback: its failure names its second step and the rollback, and the
    // first step had opened the neighbour, since only that opening leaves the session at the
    // neighbour's file with the identity moved by one, both of which the rollback keeps
    // (`crates/engine/src/cmd/batch.rs`:102-109 at the pin).
    assert!(
        failure.contains("step 2 (engine.batch)") && failure.contains("the batch was rolled back"),
        "the batch failed at its second step and rolled back: {failure}"
    );
    let summary = query(&mut app, "project.summary", &json!({}))?;
    assert_eq!(
        resolved(held(&summary, "path").as_str().unwrap_or_default())?,
        resolved(&neighbour.project.to_string_lossy())?,
        "the first step opened the neighbour, whose file the rollback leaves the session at: {summary}"
    );
    assert_eq!(epoch(&mut app)?, before + 1, "the first step replaced the project once, which the rollback does not count back");
    let checks = finished_checks(&mut app)?;
    assert_eq!(checks, vec!["done".to_string()], "only the opening of the first project checked; the rolled-back batch ran no search: {checks:?}");
    let summary = query(&mut app, "project.summary", &json!({}))?;
    let deleted = medium_of(&mut app, &summary, GONE)?.ok_or("the restored project still shows its deleted medium")?;
    assert_eq!(held(&deleted, "missing"), &json!(true), "the restored project still says its deleted medium is missing: {deleted}");
    assert_eq!(
        held(&deleted, "path"),
        &json!(moved.scratch.path().join(MEDIA).join(GONE).to_string_lossy()),
        "the deleted medium is still named where the project left it, not by a file of the neighbour's folder: {deleted}"
    );
    let clip = medium_of(&mut app, &summary, FOUND)?.ok_or("the restored project still shows its found medium")?;
    assert_eq!(
        resolved(held(&clip, "path").as_str().unwrap_or_default())?,
        resolved(&moved.clip().to_string_lossy())?,
        "the found medium kept the path its own opening found"
    );
    Ok(())
}

/// The text layer a call stands in the open project before a failing batch: the one thing the
/// restored document holds that its saved file does not, so a recovery reads as keeping or losing
/// it. The layer names itself by its text, which `props` reads it by.
const EDIT: &str = "Restored by the rollback";

/// Stand the rollback itself: fail an atomic batch whose first step opened the neighbour and
/// whose second rolled the whole call back, and read what the rollback always leaves — the
/// session at the opened file, and the identity moved by one. A call that stood an edit names it,
/// and the read confirms the open document still holds it; a call that came with unsaved work of
/// another kind — an import's — names nothing and takes that reading on trust. The identity before
/// the call goes in; the one the rollback leaves comes back.
fn a_batch_rolled_back_at_the_neighbour(app: &mut EffectCraftApp, neighbour: &Neighbour, before: u64, edit: Option<&str>) -> Result<u64, String> {
    let failure = match app.request("exec", json!({"command": "engine.batch", "params": {"steps": [opening(&neighbour.project), a_batch_inside_a_batch()]}})) {
        Ok(answer) => return Err(format!("the batch's second step is one a batch cannot run inside itself: {answer}")),
        Err(error) => error.to_string(),
    };
    assert!(
        failure.contains("step 2 (engine.batch)") && failure.contains("the batch was rolled back"),
        "the batch failed at its second step and rolled back: {failure}"
    );
    let summary = query(app, "project.summary", &json!({}))?;
    assert!(stands_at(&summary, &neighbour.project)?, "the rollback left the session at the file of the opening it rolled back: {summary}");
    let after = epoch(app)?;
    assert_eq!(after, before + 1, "the rolled-back opening moved the identity once, which the rollback does not count back");
    if let Some(edit) = edit {
        assert!(app.request("props", json!({"layer": edit})).is_ok(), "the open document holds the edit the rollback restored");
    }
    Ok(after)
}

/// Stand the rollback the guides speak of: open the moved project, edit it with nothing saved,
/// then fail an atomic batch whose first step opened the neighbour and whose second rolled the
/// whole call back. The restored document stands open with its unsaved edit, the session stands at
/// the neighbour's file, the identity moved by one and the batch searched nothing — the state both
/// recoveries are told to start from. The identity after the rollback comes back for the tests.
fn a_rollback_that_restored_edits(app: &mut EffectCraftApp, moved: &Moved, neighbour: &Neighbour) -> Result<u64, String> {
    call(app, "open", &json!({"path": moved.project()}))?;
    let before = epoch(app)?;
    call(app, "exec", &json!({"command": "layer.newText", "params": {"text": EDIT}}))?;
    let after = a_batch_rolled_back_at_the_neighbour(app, neighbour, before, Some(EDIT))?;
    let summary = query(app, "project.summary", &json!({}))?;
    assert_eq!(held(&summary, "dirty"), &json!(true), "the restored project holds its edit unsaved: {summary}");
    assert_eq!(finished_checks(app)?, vec!["done".to_string()], "only the first project's own opening searched; the rolled-back batch ran none");
    Ok(after)
}

/// The recovery the guides told until this round: open the previous project again. It finds the
/// project — and loses the rollback's restored edits, because it reloads the saved copy. This is
/// why the guides now say to keep those edits with one save-as instead; the test keeps the
/// wrong road demonstrated, since the corrected claim rests on it.
#[test]
fn opening_the_previous_project_after_a_rollback_loads_the_saved_copy_and_loses_the_restored_edits() -> Result<(), String> {
    let moved = a_moved_project()?;
    let neighbour = a_neighbour(&moved)?;
    let mut app = moved.app()?;
    a_rollback_that_restored_edits(&mut app, &moved, &neighbour)?;
    call(&mut app, "exec", &json!({"command": "file.open", "params": {"path": moved.project().to_string_lossy()}}))?;
    let summary = query(&mut app, "project.summary", &json!({}))?;
    assert!(stands_at(&summary, &moved.project())?, "the reopened project stands at its own file again: {summary}");
    assert_eq!(held(&summary, "dirty"), &json!(false), "the reopened document is the saved copy, nothing of it unsaved: {summary}");
    assert!(app.request("props", json!({"layer": EDIT})).is_err(), "the reopened document never held the edit the rollback had restored: the saved copy won");
    Ok(())
}

/// The recovery the guides give for either case, clean or dirty, in its own-file shape — the one
/// an app takes only under file coordination that has kept every other writer off the file from
/// before its comparison through the save: a save-as over the project's own file. The open
/// document — the rollback's restored one, edit and all — is written where it
/// came from, the session stands at that file again so a waited check searches its folder and
/// names it, the identity the rollback left is kept, and a project with nothing unsaved loses
/// nothing to the same one step, which only rewrites what its file already held.
#[test]
fn saving_the_restored_project_over_its_own_file_after_a_rollback_keeps_the_edits_and_stands_the_session_there() -> Result<(), String> {
    let moved = a_moved_project()?;
    let neighbour = a_neighbour(&moved)?;
    let mut app = moved.app()?;
    let restored = a_rollback_that_restored_edits(&mut app, &moved, &neighbour)?;
    call(&mut app, "exec", &json!({"command": "file.saveAs", "params": {"path": moved.project().to_string_lossy()}}))?;
    let summary = query(&mut app, "project.summary", &json!({}))?;
    assert!(stands_at(&summary, &moved.project())?, "the save-as stood the session at the file its project came from: {summary}");
    assert_eq!(held(&summary, "dirty"), &json!(false), "the open document is now the saved copy, edit included: {summary}");
    assert!(
        app.request("props", json!({"layer": EDIT})).is_ok(),
        "the save-as wrote the restored edit into the project rather than losing it: the recovery kept what the rollback restored"
    );
    assert_eq!(epoch(&mut app)?, restored, "the save-as over its own file kept the project's identity");
    let checked = query(&mut app, "footage.check", &json!({"wait": true}))?;
    let searched = checked.get("projectPath").and_then(Value::as_str).ok_or_else(|| format!("the waited check names the file it stands at: {checked}"))?;
    assert_eq!(
        resolved(searched)?,
        resolved(&moved.project().to_string_lossy())?,
        "the waited check now searches the project's own folder, the one the guard would not search from the neighbour's file"
    );
    assert_eq!(checked.get("projectEpoch").and_then(Value::as_u64), Some(restored), "and it is answered as the same project the rollback restored: {checked}");
    Ok(())
}

/// An explicit check — the app's own `footage.check`, waited for — meets the same refusal as the
/// opening's check while the session stands at a rolled-back opening's file: it searches no folder,
/// answers unchecked, and says what the app does first. Let it run there and it searches the
/// neighbour's folder and writes what it finds into the open document before it answers; its
/// `projectPath` then names the rolled-back opening's file, which tells the caller the counts are
/// not its project's, but no rejection of the answer can undo the links the check already applied,
/// and a later save keeps them as the project's media. The check runs once the recovery gives the
/// session the file the open document was written to: the save-as.
#[test]
fn an_explicit_check_refuses_after_a_rolled_back_opening_and_runs_after_the_recovery_saves_the_project() -> Result<(), String> {
    let moved = a_moved_project()?;
    let neighbour = a_neighbour(&moved)?;
    let mut app = moved.app()?;
    a_rollback_that_restored_edits(&mut app, &moved, &neighbour)?;
    match app.request("exec", json!({"command": "footage.check", "params": {"wait": true}})) {
        Ok(answer) => {
            let summary = query(&mut app, "project.summary", &json!({}))?;
            let deleted = medium_of(&mut app, &summary, GONE)?;
            return Err(format!(
                "the explicit check ran where the opening's check refuses: it answered {answer}, and the deleted medium after it is {deleted:?}"
            ));
        }
        Err(error) => {
            let words = error.to_string();
            assert!(
                words.contains("searched nothing") && words.contains("save-as"),
                "the refused check says it searched nothing and what the app does first: {words}"
            );
        }
    }
    // The refused check searched nothing and changed nothing: no finished check stands in the job
    // log, the deleted medium is still missing and named where the project left it rather than by
    // the neighbour's file of its name, and the open document is as the rollback restored it.
    assert_eq!(finished_checks(&mut app)?, vec!["done".to_string()], "only the first project's own opening searched; the refused explicit check started none");
    let summary = query(&mut app, "project.summary", &json!({}))?;
    assert!(stands_at(&summary, &neighbour.project)?, "the refused check left the session where the rollback stood it: {summary}");
    let deleted = medium_of(&mut app, &summary, GONE)?.ok_or("the restored project still shows its deleted medium")?;
    assert_eq!(held(&deleted, "missing"), &json!(true), "the refused check left the deleted medium missing: {deleted}");
    assert_eq!(
        held(&deleted, "path"),
        &json!(moved.scratch.path().join(MEDIA).join(GONE).to_string_lossy()),
        "the refused check left the deleted medium named where the project put it, not by a file of the neighbour's folder: {deleted}"
    );
    assert!(app.request("props", json!({"layer": EDIT})).is_ok(), "the refused check left the open document as the rollback restored it");

    // The recovery gives the session the file the open document was written to, and from there the
    // check runs: it searches that file's folder — the container that holds the project's media —
    // and its counts name the project the save-as stood the session at.
    let kept = moved.new.join("kept.ecproj");
    call(&mut app, "exec", &json!({"command": "file.saveAs", "params": {"path": kept.to_string_lossy()}}))?;
    let check = query(&mut app, "footage.check", &json!({"wait": true}))?;
    assert_eq!(
        resolved(held(&check, "projectPath").as_str().ok_or("the waited check names the file it searched from")?)?,
        resolved(&kept.to_string_lossy())?,
        "the check runs from the file the recovery stood the session at: {check}"
    );
    assert_eq!(finished_checks(&mut app)?, vec!["done".to_string(), "done".to_string()], "the recovery let exactly one check run: {check}");
    let summary = query(&mut app, "project.summary", &json!({}))?;
    let deleted = medium_of(&mut app, &summary, GONE)?.ok_or("the project still shows its deleted medium")?;
    assert_eq!(
        held(&deleted, "missing"),
        &json!(true),
        "the check from the new file still finds the deleted medium nowhere, and links it to nothing: {deleted}"
    );
    Ok(())
}

/// The explicit `footage.check` the app waits for, refused at the door: it searched nothing, and
/// says what runs it again — the save-as that gives the session the file the open document was
/// written to. A refused check starts no search and changes nothing of the open document.
fn refused_at_the_door(app: &mut EffectCraftApp, door: &str) -> Result<(), String> {
    match app.request("exec", json!({"command": "footage.check", "params": {"wait": true}})) {
        Ok(answer) => Err(format!("{door}: the waited check ran while a refusal stood: {answer}")),
        Err(error) => {
            let words = error.to_string();
            if words.contains("searched nothing") && words.contains("save-as") {
                Ok(())
            } else {
                Err(format!("{door}: the refused check should say it searched nothing and what the app does first: {words}"))
            }
        }
    }
}

/// The rolled-back reopening of a project's own file: an atomic batch that opens the file again
/// and fails there. The rollback restores the document the batch found and leaves the session at
/// the file the reopened opening named (`crates/engine/src/cmd/batch.rs`:102-108 and
/// `crates/engine/src/cmd/file.rs`:55 at the pin), the identity moved once by the reopening and
/// not counted back; no standing opening of the call can say where the open document came from,
/// so the door hands the refusal for that state and answers the identity it stands at.
fn a_rolled_back_reopening_of_its_own_file(app: &mut EffectCraftApp, moved: &Moved) -> Result<u64, String> {
    let failure = match app.request("exec", json!({"command": "engine.batch", "params": {"steps": [opening(&moved.project()), a_batch_inside_a_batch()]}})) {
        Ok(answer) => return Err(format!("the batch's second step is one a batch cannot run inside itself: {answer}")),
        Err(error) => error.to_string(),
    };
    assert!(failure.contains("step 2 (engine.batch)") && failure.contains("the batch was rolled back"), "the batch reached its rollback: {failure}");
    let summary = query(app, "project.summary", &json!({}))?;
    assert!(stands_at(&summary, &moved.project())?, "the rollback left the session at the very file it reopened: {summary}");
    epoch(app)
}

/// The refusal a rolled-back reopening of A hands stands at A's own path and its new identity —
/// and the recovery the refusal itself names can be a save-as over that very file, which moves
/// neither the path nor the identity the refusal speaks of. The release is the save itself, then:
/// a save that ran to its end gave the session the file it wrote, the same path included, and the
/// account hands that as the call's own word about the file the session stands at — like a
/// standing opening, naming where the open document lies rather than where it came from. A save
/// that failed wrote nothing and hands nothing, and the refusal keeps what it stood on.
#[test]
fn a_recovery_save_to_the_very_file_the_refusal_stands_at_runs_the_check() -> Result<(), String> {
    let moved = a_moved_project()?;
    let mut app = moved.app()?;
    call(&mut app, "open", &json!({"path": moved.project()}))?;
    let before = epoch(&mut app)?;
    let stood = a_rolled_back_reopening_of_its_own_file(&mut app, &moved)?;
    assert_eq!(stood, before + 1, "the reopened opening moved the identity once, which the rollback does not count back");
    refused_at_the_door(&mut app, "the check between the rolled-back reopening and its recovery")?;
    assert_eq!(finished_checks(&mut app)?, vec!["done".to_string()], "only the first opening searched; the refused check started nothing");
    call(&mut app, "exec", &json!({"command": "file.saveAs", "params": {"path": moved.project().to_string_lossy()}}))?;
    assert_eq!(epoch(&mut app)?, stood, "the save-as kept the identity the refusal spoke of");
    let check = query(&mut app, "footage.check", &json!({"wait": true}))?;
    assert_eq!(
        resolved(held(&check, "projectPath").as_str().ok_or("the waited check names the file it searched from")?)?,
        resolved(&moved.project().to_string_lossy())?,
        "the check runs from the file the recovery wrote the open document to: {check}"
    );
    assert_eq!(held(&check, "projectEpoch"), &json!(stood), "and answers the identity that refusal had spoken of: {check}");
    assert_eq!(finished_checks(&mut app)?, vec!["done".to_string(), "done".to_string()], "the recovery let exactly one check run");
    Ok(())
}

/// A save that failed is no recovery: it wrote nothing, and the session moved neither its file
/// nor its identity. The refusal keeps its hold on the state it stood for, and the waited check
/// stays at the door until a save that stands names the open document a folder of its own.
#[test]
fn a_failed_recovery_save_keeps_the_refusal_the_rolled_back_reopening_stood_under() -> Result<(), String> {
    use std::os::unix::fs::PermissionsExt;
    let moved = a_moved_project()?;
    let mut app = moved.app()?;
    call(&mut app, "open", &json!({"path": moved.project()}))?;
    a_rolled_back_reopening_of_its_own_file(&mut app, &moved)?;
    refused_at_the_door(&mut app, "the check after the rolled-back reopening")?;
    // Seal the file and its folder: no save-as over it can write, whichever way the engine writes.
    let folder = moved.project().parent().ok_or("the project's own folder")?.to_path_buf();
    std::fs::set_permissions(&folder, std::fs::Permissions::from_mode(0o555)).map_err(|error| format!("sealing the project's folder: {error}"))?;
    std::fs::set_permissions(moved.project(), std::fs::Permissions::from_mode(0o444)).map_err(|error| format!("sealing the project's file: {error}"))?;
    let sealed = app.request("exec", json!({"command": "file.saveAs", "params": {"path": moved.project().to_string_lossy()}})).is_ok();
    std::fs::set_permissions(&folder, std::fs::Permissions::from_mode(0o755)).map_err(|error| format!("unsealing the project's folder: {error}"))?;
    std::fs::set_permissions(moved.project(), std::fs::Permissions::from_mode(0o644)).map_err(|error| format!("unsealing the project's file: {error}"))?;
    assert!(!sealed, "the save-as over a sealed file answered well");
    refused_at_the_door(&mut app, "the check after the failed save")?;
    assert_eq!(finished_checks(&mut app)?, vec!["done".to_string()], "the failed save and the refused check started no second search");
    let summary = query(&mut app, "project.summary", &json!({}))?;
    assert!(stands_at(&summary, &moved.project())?, "the session still stands where the rolled-back reopening left it: {summary}");
    Ok(())
}

// The other two openings a recovery must serve, pinned as the engine really stands at the pin.
// A project with no own file to save back over — one never saved, and one whose file sits in a
// folder that cannot be written — meets the same rollback: the session stands at the rolled-back
// opening's file, the document holds its unsaved work, the identity moved once. The one recovery
// the guides now give covers these by its default: the app saves to a new file in a folder it
// can write, which stands the session there and moves the folder the next check searches; what
// the project's media name is not moved along with it, so a waited check from the new file still
// finds them where they lie.

/// A never-saved project meets the rollback: after it the session does not stand at nothing but at
/// the opened neighbour's file, exactly as a saved project would — so even the project that has no
/// own file at all has one folder the next check would search from, and one save-as both gives it
/// its first file and lands the recovery.
#[test]
fn a_never_saved_project_rolled_back_at_an_opening_is_recovered_by_its_first_save_to_a_new_file() -> Result<(), String> {
    let moved = a_moved_project()?;
    let neighbour = a_neighbour(&moved)?;
    let mut app = moved.app()?;
    // Stand a project that has never been saved: a new one, given a medium so a check has
    // something to count, and nothing opened since the app's own start.
    call(&mut app, "exec", &json!({"command": "file.newProject", "params": {}}))?;
    call(&mut app, "exec", &json!({"command": "file.import", "params": {"paths": [moved.clip().to_string_lossy()]}}))?;
    let before = epoch(&mut app)?;
    a_batch_rolled_back_at_the_neighbour(&mut app, &neighbour, before, None)?;
    // The fact the guides' recovery now stands on: the rollback leaves a never-saved project at
    // the rolled-back opening's file too — the session names a folder, so a check waited now
    // would search the neighbour's, not none at all.
    let summary = query(&mut app, "project.summary", &json!({}))?;
    assert_eq!(held(&summary, "dirty"), &json!(true), "the restored project holds its imported medium unsaved: {summary}");
    medium_of(&mut app, &summary, FOUND)?.ok_or("the restored project still shows the medium its import brought in")?;
    assert!(finished_checks(&mut app)?.is_empty(), "the rolled-back batch ran no search, and nothing before it replaced a project to check: no search ran");
    // The recovery: one save-as to a new file in a folder the app can write — which is this
    // project's first file, and the session stands at it from then on.
    let recovered = moved.new.join("recovered");
    std::fs::create_dir_all(&recovered).map_err(|error| format!("the folder the app can write: {error}"))?;
    let first_file = recovered.join("kept.ecproj");
    call(&mut app, "exec", &json!({"command": "file.saveAs", "params": {"path": first_file.to_string_lossy()}}))?;
    let summary = query(&mut app, "project.summary", &json!({}))?;
    assert!(stands_at(&summary, &first_file)?, "the save-as stood the never-saved project at its first file: {summary}");
    assert_eq!(held(&summary, "dirty"), &json!(false), "the open document is now the saved copy: {summary}");
    let check = query(&mut app, "footage.check", &json!({"wait": true}))?;
    assert_eq!(
        resolved(held(&check, "projectPath").as_str().ok_or("the waited check names the new file it searched")?)?,
        resolved(&first_file.to_string_lossy())?,
        "the next check searches the new file's folder: {check}"
    );
    assert_eq!(held(&check, "projectEpoch"), &json!(before + 1), "and the identity the rollback left stands beside it: {check}");
    // The medium the import brought in stays named where it lies: a save to a new folder asks
    // nothing of the media, and the check from the new folder finds it there — present, nothing
    // to relink, nothing lost to the move of the project's own file.
    assert_eq!(
        counts_only(check)?.1,
        json!({"checked": 1, "missing": 0, "probed": 0}),
        "the medium is still found at the place the project names it, from the new file's folder"
    );
    Ok(())
}

/// Stand a whole folder read-only, as an installed bundle is — every folder inside it and every
/// file, so no write, and no replacing a file by rename, reaches anything below — or, when a test
/// ends, put it back where the scratch's own cleanup can reach it.
fn chmod_tree(folder: &Path, mode: u32) -> Result<(), String> {
    use std::os::unix::fs::PermissionsExt;
    let standing = std::fs::Permissions::from_mode(mode);
    std::fs::set_permissions(folder, standing.clone()).map_err(|error| format!("{}: {error}", folder.display()))?;
    for entry in std::fs::read_dir(folder).map_err(|error| format!("{}: {error}", folder.display()))? {
        let named = entry.map_err(|error| format!("{}: {error}", folder.display()))?.path();
        if named.is_dir() {
            chmod_tree(&named, mode)?;
        } else {
            std::fs::set_permissions(&named, standing.clone()).map_err(|error| format!("{}: {error}", named.display()))?;
        }
    }
    Ok(())
}

/// A project whose own file cannot be written — one that came from a bundle the app may read but
/// not write — meets the same rollback. Saving back over its own file is not an option the session
/// can take; the save-as to a new writable file is, and what the project's media had found beside
/// the unwritable file keeps lying there and keeps being found, while the folder the next check
/// searches is the one of the new file.
#[test]
fn a_restored_project_whose_file_cannot_be_written_is_recovered_by_a_save_to_a_new_file() -> Result<(), String> {
    let moved = a_moved_project()?;
    let neighbour = a_neighbour(&moved)?;
    // The bundle: the saved project with a copy of each medium beside it, in a folder nothing
    // may write — the shape an installed app's read-only bundle leaves its shipped projects in.
    let bundle = moved.new.join("bundle");
    let owned = bundle.join(PROJECT);
    std::fs::create_dir_all(bundle.join(MEDIA)).map_err(|error| format!("the bundle's media folder: {error}"))?;
    std::fs::copy(moved.project(), &owned).map_err(|error| format!("the bundle holds the project: {error}"))?;
    // Both media lie beside the bundle's file — the deleted one among them, as a bundle that
    // shipped the project also shipped what it named.
    for medium in [FOUND, GONE] {
        std::fs::write(bundle.join(MEDIA).join(medium), PIXEL).map_err(|error| format!("the bundle holds the {medium} medium: {error}"))?;
    }
    chmod_tree(&bundle, 0o555).map_err(|error| format!("the bundle stands read-only: {error}"))?;
    let mut app = moved.app()?;
    call(&mut app, "open", &json!({"path": owned.clone()}))?;
    // The opening's own search found both media beside the read-only file and named them there.
    let opened = epoch(&mut app)?;
    let summary = query(&mut app, "project.summary", &json!({}))?;
    assert!(stands_at(&summary, &owned)?, "the session stands at the bundle's file: {summary}");
    let clip = medium_of(&mut app, &summary, FOUND)?.ok_or("the opened bundle project shows its found medium")?;
    assert_eq!(
        resolved(held(&clip, "path").as_str().unwrap_or_default())?,
        resolved(&bundle.join(MEDIA).join(FOUND).to_string_lossy())?,
        "the check found the medium beside the bundle's file"
    );
    call(&mut app, "exec", &json!({"command": "layer.newText", "params": {"text": EDIT}}))?;
    a_batch_rolled_back_at_the_neighbour(&mut app, &neighbour, opened, Some(EDIT))?;
    // The guides' own-file shape cannot be taken here: the project's own file is not a file the
    // app can write.
    if let Ok(answer) = app.request("exec", json!({"command": "file.saveAs", "params": {"path": owned.to_string_lossy()}})) {
        chmod_tree(&bundle, 0o755).ok();
        return Err(format!("a project from a read-only bundle cannot be saved back over its own file, yet the save answered: {answer}"));
    }
    // So the guides' default: save to a new file in a folder the app can write, and from then on
    // the project stands at that file.
    let recovered = moved.new.join("recovered");
    std::fs::create_dir_all(&recovered).map_err(|error| format!("the folder the app can write: {error}"))?;
    let writable = recovered.join("kept.ecproj");
    call(&mut app, "exec", &json!({"command": "file.saveAs", "params": {"path": writable.to_string_lossy()}}))?;
    let summary = query(&mut app, "project.summary", &json!({}))?;
    assert!(stands_at(&summary, &writable)?, "the save to the new file stood the session there: {summary}");
    assert_eq!(held(&summary, "dirty"), &json!(false), "the restored edit is saved: {summary}");
    assert!(app.request("props", json!({"layer": EDIT})).is_ok(), "the save kept what the rollback restored");
    let check = query(&mut app, "footage.check", &json!({"wait": true}))?;
    assert_eq!(
        resolved(held(&check, "projectPath").as_str().ok_or("the waited check names the file whose folder it searched")?)?,
        resolved(&writable.to_string_lossy())?,
        "the next check searches the new file's folder: {check}"
    );
    assert_eq!(held(&check, "projectEpoch"), &json!(opened + 1), "beside the identity the rollback left: {check}");
    // The media still name the bundle, which the move of the project's file does not ask to move;
    // they are found where they lie, and the only folder no longer holding them holds nothing that
    // could stand for them: nothing to relink, nothing missing.
    assert_eq!(
        counts_only(check)?.1,
        json!({"checked": 2, "missing": 0, "probed": 0}),
        "the media are still found beside the read-only bundle, from the new file's folder"
    );
    // Put the bundle folder back where the scratch's own cleanup can reach it.
    chmod_tree(&bundle, 0o755).ok();
    Ok(())
}

/// A batch that fails without restoring keeps the opening its earlier step did: that opening
/// stands, and the failed call checks it just as a whole call that answered well is checked. Not
/// every failed call skips the search.
#[test]
fn a_batch_that_kept_its_opening_after_a_failed_step_still_checks_the_opened_project() -> Result<(), String> {
    let moved = a_moved_project()?;
    let mut app = moved.app()?;
    let batch = json!({"command": "engine.batch", "params": {"atomic": false, "steps": [
        {"command": "file.open", "params": {"path": moved.project().to_string_lossy()}},
        a_layer_for_no_composition(),
    ]}});
    if let Ok(answer) = app.request("exec", batch) {
        return Err(format!("the batch's second step names a composition that is not there: {answer}"));
    }
    opened_and_checked(&mut app, &moved, "the kept batch")
}

/// A call that saves the project somewhere else before it answers has moved the project out of
/// the folder its opening opened it from; a search that may only look in the folder an opening
/// opened looks nowhere, and the call answers unchecked, the opening's answers as they stood.
#[test]
fn a_call_that_moved_the_project_out_of_the_folder_it_opened_it_from_answers_unchecked() -> Result<(), String> {
    let moved = a_moved_project()?;
    let elsewhere = moved.new.join("elsewhere");
    std::fs::create_dir_all(&elsewhere).map_err(|error| format!("the elsewhere folder: {error}"))?;
    let mut app = moved.app()?;
    let report = replayed(
        &mut app,
        &[
            json!({"start": {"project": moved.project().to_string_lossy()}}),
            json!({"command": "file.saveAs", "params": {"path": elsewhere.join("copy.ecproj").to_string_lossy()}}),
        ],
    )?;
    assert_eq!(held(&report, "ok"), &json!(true), "every line of the replay stood: {report}");
    answered_unchecked(&mut app, &moved, "the project saved out of the folder it was opened from")
}

/// The step, of an `engine.batch` or of a `run`, that saves the project open to `name` in `folder`.
fn a_save_to(folder: &Path, name: &str) -> Value {
    json!({"command": "file.saveAs", "params": {"path": folder.join(name).to_string_lossy()}})
}

/// A call that runs its commands one after another checks once, after them all, whoever runs them:
/// a `run` is such a call, as `engine.batch` is one. An opening followed by a save elsewhere
/// therefore leaves a `run` as unchecked as the same two commands answer as one batch — the
/// project the call leaves open no longer stands where its opening opened it. A call that checked
/// after each step searched after the opening ran, before the save did; the batch never did, and
/// now the run does not either.
#[test]
fn a_run_that_saved_elsewhere_after_its_opening_answers_unchecked_as_the_same_batch_does() -> Result<(), String> {
    let moved = a_moved_project()?;
    let elsewhere = moved.new.join("elsewhere");
    std::fs::create_dir_all(&elsewhere).map_err(|error| format!("the elsewhere folder: {error}"))?;
    let mut app = moved.app()?;
    // The batch first: it answers unchecked, as the rule says, on this head and after the fix.
    a_batch_of(&mut app, vec![opening(&moved.project()), a_save_to(&elsewhere, "copy.ecproj")])?;
    answered_unchecked(&mut app, &moved, "the batch that saved elsewhere after its opening")?;
    // The very same two commands as steps of a `run`: one call too, its steps one account, checked
    // once after the last of them — at the project the call leaves open, which is none that came
    // from an opening standing at the file the session stands at.
    call(&mut app, "run", &json!({"steps": [opening(&moved.project()), a_save_to(&elsewhere, "again.ecproj")]}))?;
    answered_unchecked(&mut app, &moved, "the `run` that saved elsewhere after its opening")
}

const SAVED_TO_COPY: &str = "Saved only to the copy";

/// A call that opened its project at A, saved it as B, and then ran a failing atomic batch that
/// opened A again before rolling back. The engine's rollback restores the document saved at B —
/// the batch's snapshot holds the project, its history and its state alone, not the session's
/// file (`crates/engine/src/cmd/batch.rs`:70, :102-108) — and leaves the session at the file the
/// rolled-back opening named (`crates/engine/src/cmd/file.rs`:55), with the count of replacements
/// moved by both openings: neither the save nor the rollback moves it back
/// (`crates/engine/src/cmd/file.rs`:98, `crates/engine/src/session/edit.rs`:224). So the file the
/// call tracked matches the file the session stands at, and the engine's count matches the call's
/// account: neither of the two readings the guard takes can tell this call from one whose reopened
/// file really did produce the project open, while the project open is B's document, which no
/// standing opening of the call produced. A search under A would relink that document onto A's
/// folder, where B's media do not lie; a search under B was never this call's to run. The call
/// therefore answers unchecked, and the guard stands unsure of any call whose rolled-back batch
/// opened or saved a project.
#[test]
fn a_run_whose_rolled_back_batch_reopened_the_projects_file_answers_the_restored_document_unchecked() -> Result<(), String> {
    let moved = a_moved_project()?;
    let twin = moved.new.join("twin");
    std::fs::create_dir_all(&twin).map_err(|error| format!("the twin folder: {error}"))?;
    let mut app = moved.app()?;
    let before = epoch(&mut app)?;
    let failure = match app.request(
        "run",
        json!({"steps": [
            opening(&moved.project()),
            {"command": "layer.newText", "params": {"text": SAVED_TO_COPY}},
            a_save_to(&twin, "copy.ecproj"),
            json!({"command": "engine.batch", "params": {"steps": [opening(&moved.project()), a_layer_for_no_composition()]}}),
        ]}),
    ) {
        Ok(answer) => return Err(format!("the batch's last step names a composition that is not there: {answer}")),
        Err(error) => error.to_string(),
    };
    assert!(
        failure.contains("step 2 (layer.newText)") && failure.contains("the batch was rolled back"),
        "the engine answers its atomic batch rolled back: {failure}"
    );
    // What the engine leaves after that call, which is what the guard has to answer for: the
    // session at the file the rolled-back opening named, not the file the document was saved to;
    // the count of replacements moved by both openings, neither save nor rollback counting back;
    // and the document the batch found, saved at the copy — it holds the edit that only the copy
    // was saved with, and the reopened file on disk does not.
    let summary = query(&mut app, "project.summary", &json!({}))?;
    assert!(
        stands_at(&summary, &moved.project())?,
        "the rollback left the session at the file its rolled-back opening named, not the one the document was saved to: {summary}"
    );
    assert_eq!(epoch(&mut app)?, before + 2, "both openings moved the count of replacements, and neither the save nor the rollback moved it back: {summary}");
    assert!(
        app.request("props", json!({"layer": SAVED_TO_COPY})).is_ok(),
        "the document open is the one saved to the copy: it holds what only that copy was saved with: {summary}"
    );
    let reopened = std::fs::read_to_string(moved.project()).map_err(|error| format!("reading the reopened file: {error}"))?;
    assert!(!reopened.contains(SAVED_TO_COPY), "the file the session stands at holds no edit that only the copy was saved with: it is not the document open");
    // Which is why the call vouches for no folder: it searched none, and the reopened project's
    // media still name the old container — nothing relinked onto the reopened file's folder, and
    // the deleted one no search went looking for.
    assert!(finished_checks(&mut app)?.is_empty(), "the rollback restored a document that no standing opening of the call produced, so no folder was searched");
    media_answer_where_they_lie(&mut app, &moved, "the run whose rolled-back batch reopened the project's own file")
}

/// The batch tool answers its opening checked after its steps: the route that runs a whole batch
/// in one call searches once, after the call, when the answer still stands in the folder its
/// opening opened from.
#[test]
fn a_batch_tool_answers_its_opening_checked_after_its_steps() -> Result<(), String> {
    let moved = a_moved_project()?;
    let mut app = moved.app()?;
    mcp_line(&mut app, "batch", &json!({"steps": [{"command": "file.open", "params": {"path": moved.project().to_string_lossy()}}]})).map(|_| ())?;
    opened_and_checked(&mut app, &moved, "the batch tool")
}

/// The batch tool that keeps its steps answers a failed step as a failed tool call, in the engine's
/// words, which name the step that failed: the opening before it stands, and is checked.
#[test]
fn a_kept_batch_tool_that_failed_a_step_still_checks_its_opening() -> Result<(), String> {
    let moved = a_moved_project()?;
    let mut app = moved.app()?;
    let answer = mcp_line(&mut app, "batch", &json!({"atomic": false, "steps": [opening(&moved.project()), a_layer_for_no_composition()]}));
    assert!(answer.is_err(), "the second step names a composition that is not there, so the tool answers its failure");
    opened_and_checked(&mut app, &moved, "the kept batch tool")
}

/// The tool's own command batch stops at the failing row and keeps what the first row did: that
/// opening stands, and the failed call checks it all the same.
#[test]
fn a_tool_batch_that_stopped_at_a_failed_row_checks_the_opening_it_kept() -> Result<(), String> {
    let moved = a_moved_project()?;
    let mut app = moved.app()?;
    let answer = mcp_line(
        &mut app,
        "command_batch",
        &json!({"steps": [
            {"id": "file.open", "params": {"path": moved.project().to_string_lossy()}},
            an_opening_of_a_file_that_is_not_there(),
        ]}),
    );
    assert!(answer.is_err(), "the second row opens a file that is not there, so the tool answers its failure");
    opened_and_checked(&mut app, &moved, "the stopped tool batch")
}

/// A batch that keeps its steps refuses a batch among them before running it, and keeps the
/// opening before it. The refused step never ran, so it says nothing of whether the outer batch
/// restores what it did: the opening stands and is checked.
#[test]
fn a_kept_batch_that_refused_a_batch_among_its_steps_still_checks_its_opening() -> Result<(), String> {
    let moved = a_moved_project()?;
    let mut app = moved.app()?;
    let batch = json!({"command": "engine.batch", "params": {"atomic": false, "steps": [opening(&moved.project()), a_batch_inside_a_batch()]}});
    if let Ok(answer) = app.request("exec", batch) {
        return Err(format!("the batch's second step is one a batch cannot run inside itself: {answer}"));
    }
    opened_and_checked(&mut app, &moved, "the kept batch with a refused batch")
}

/// A batch that makes a new project and then opens the moved one, as its last step, leaves open the
/// project that opening read, at the file it read it from: the engine counted a replacement the
/// call's openings do not account for, but it came before the opening, which nothing followed.
#[test]
fn a_batch_whose_last_step_opened_a_project_after_another_replacement_checks_the_opened_project() -> Result<(), String> {
    let moved = a_moved_project()?;
    let mut app = moved.app()?;
    a_batch_of(&mut app, vec![json!({"command": "file.newProject"}), opening(&moved.project())])?;
    opened_and_checked(&mut app, &moved, "the batch that made a new project, then opened the moved one")
}

/// A replay line that failed after an earlier line's batch opened the project leaves that opening
/// standing: the report fails, the opening is checked all the same.
#[test]
fn a_replay_whose_later_line_failed_still_checks_the_opening_an_earlier_batch_made() -> Result<(), String> {
    let moved = a_moved_project()?;
    let mut app = moved.app()?;
    let report = replayed(&mut app, &[json!({"command": "engine.batch", "params": {"steps": [opening(&moved.project())]}}), a_layer_for_no_composition()])?;
    assert_eq!(held(&report, "ok"), &json!(false), "the second line fails: {report}");
    opened_and_checked(&mut app, &moved, "the replay whose later line failed")
}

/// The replay of a script whose lines may fail, `allow_errors`, and of a line that expects its
/// command to fail, `expect_error`, both report an atomic batch that opened the neighbour and then
/// failed as a line that is ok. The batch restored the first project and left the session at the
/// neighbour's file, so the report's ok says nothing of where the project was opened from.
fn a_replay_of_a_rolled_back_opening(moved: &Moved, allow_errors: bool, expect_error: bool) -> Result<EffectCraftApp, String> {
    let neighbour = a_neighbour(moved)?;
    let mut app = moved.app()?;
    let report = replayed(
        &mut app,
        &[
            json!({"start": {"project": moved.project().to_string_lossy()}, "allow_errors": allow_errors}),
            json!({"command": "engine.batch", "params": {"steps": [opening(&neighbour.project), a_layer_for_no_composition()]}, "expect_error": expect_error}),
        ],
    )?;
    assert_eq!(held(&report, "ok"), &json!(true), "the replay reports every line ok: {report}");
    Ok(app)
}

/// `allow_errors`: the failed batch line is reported ok, and the restored project is not searched for.
#[test]
fn a_replay_that_allows_errors_answers_a_rolled_back_opening_unchecked() -> Result<(), String> {
    let moved = a_moved_project()?;
    let mut app = a_replay_of_a_rolled_back_opening(&moved, true, false)?;
    answered_unchecked(&mut app, &moved, "the replay that allows errors")
}

/// `expect_error`: the batch line that failed as it expected is reported ok, and the restored project
/// is not searched for. The met expectation drops the error that names the failing step, but the
/// batch failed all the same: its rollback is recorded, the state it left stands under the same
/// refusal as one whose failure named its step, and the direct waited check that stands in it is
/// refused at the door — let it run and it searches the neighbour's folder and writes what it finds
/// into the restored document, which no later answer can take back.
#[test]
fn a_replay_line_that_expects_its_batch_to_fail_answers_the_rolled_back_opening_unchecked() -> Result<(), String> {
    let moved = a_moved_project()?;
    let mut app = a_replay_of_a_rolled_back_opening(&moved, false, true)?;
    answered_unchecked(&mut app, &moved, "the replay line that expects an error")?;
    refused_at_the_door(&mut app, "the direct check after the expect-error replay")?;
    answered_unchecked(&mut app, &moved, "the refused direct check after the expect-error replay")
}

/// The report of a replay of one line that opens the moved project and expects `expect_error`.
fn a_replay_expecting_the_opening_to_fail(app: &mut EffectCraftApp, moved: &Moved, expect_error: Value) -> Result<Value, String> {
    let report = replayed(app, &[json!({"command": "file.open", "params": {"path": moved.project().to_string_lossy()}, "expect_error": expect_error})])?;
    assert_eq!(held(&report, "ok"), &json!(false), "the opening succeeded, so the line's expectation failed: {report}");
    Ok(report)
}

/// `expect_error: true` holds exactly when the line's command fails, so a line the report says
/// failed it, and did not panic, ran its command to its end: the opening stands, and is checked.
#[test]
fn a_replay_line_that_expected_its_opening_to_fail_checks_the_project_it_opened() -> Result<(), String> {
    let moved = a_moved_project()?;
    let mut app = moved.app()?;
    a_replay_expecting_the_opening_to_fail(&mut app, &moved, json!(true))?;
    opened_and_checked(&mut app, &moved, "the replay line that expected its opening to fail")
}

/// An expectation of an error holding a text fails alike when the command succeeds and when it
/// fails in other words, and only the report's words, which are the expectation's, tell the two
/// apart. The opening stood, but nothing the report says shows it, so the call searches no folder:
/// a miss, and a safe one, which the app closes with the engine's own `footage.check`.
#[test]
fn a_replay_line_that_expected_its_opening_to_fail_with_a_text_is_a_safe_miss_answered_unchecked() -> Result<(), String> {
    let moved = a_moved_project()?;
    let mut app = moved.app()?;
    a_replay_expecting_the_opening_to_fail(&mut app, &moved, json!("cannot read"))?;
    standing_at_the_moved_project(&mut app, &moved, "the replay line that expected a text")?;
    answered_unchecked(&mut app, &moved, "the replay line that expected its opening to fail with a text")
}

/// A line that expects a batch which keeps its steps to fail, whose batch opened the moved project
/// before a later step failed, is reported ok with no error: a met expectation drops the error, the
/// engine's only account of which step failed, so nothing the report says shows whether the opening
/// ran. The batch kept it, and the call still searches no folder: a miss, and a safe one, which the
/// app closes with the engine's own `footage.check`. The kept opening is no rolled-back one: nothing
/// hands a refusal for this state, and that check runs from the file the kept opening opened from,
/// as it did before the line ever reported ok.
#[test]
fn a_replay_line_that_expects_a_kept_batch_to_fail_is_a_safe_miss_answered_unchecked() -> Result<(), String> {
    let moved = a_moved_project()?;
    let mut app = moved.app()?;
    let batch = json!({"atomic": false, "steps": [opening(&moved.project()), a_layer_for_no_composition()]});
    let report = replayed(&mut app, &[json!({"command": "engine.batch", "params": batch, "expect_error": true})])?;
    assert_eq!(held(&report, "ok"), &json!(true), "the batch failed at its second step, as the line expects: {report}");
    standing_at_the_moved_project(&mut app, &moved, "the replay line that expects a kept batch to fail")?;
    answered_unchecked(&mut app, &moved, "the replay line that expects a kept batch to fail")?;
    let check = query(&mut app, "footage.check", &json!({"wait": true}))?;
    assert_eq!(
        resolved(held(&check, "projectPath").as_str().ok_or("the waited check names the file it searched from")?)?,
        resolved(&moved.project().to_string_lossy())?,
        "the check runs from the kept opening's own file, refusal untouched: {check}"
    );
    assert_eq!(
        finished_checks(&mut app)?,
        vec!["done".to_string()],
        "the waited check ran exactly once, where the line that expects its kept batch to fail ran none: {check}"
    );
    Ok(())
}

/// A batch of `steps` run whole through `exec`, which answers well.
fn a_batch_of(app: &mut EffectCraftApp, steps: Vec<Value>) -> Result<(), String> {
    call(app, "exec", &json!({"command": "engine.batch", "params": {"steps": steps}}))
}

/// The neighbour's project saved over the moved project's file, by a call that opened the moved
/// project first: the session stands at a file one of its openings opened, but the project open
/// came from the neighbour's file, so the search of the moved project's folder is not its own.
#[test]
fn a_call_that_saved_a_later_opening_over_an_earlier_ones_file_answers_unchecked() -> Result<(), String> {
    let moved = a_moved_project()?;
    let neighbour = a_neighbour(&moved)?;
    let mut app = moved.app()?;
    a_batch_of(
        &mut app,
        vec![opening(&moved.project()), opening(&neighbour.project), json!({"command": "file.saveAs", "params": {"path": moved.project().to_string_lossy()}})],
    )?;
    let checks = finished_checks(&mut app)?;
    assert!(checks.is_empty(), "the neighbour's project, saved over the moved project's file, was searched for nowhere: {checks:?}");
    Ok(())
}

/// The moved project saved over the neighbour's file, by a call that opened the neighbour first: a
/// search of the neighbour's folder would take the neighbour's medium for the moved project's
/// deleted one.
#[test]
fn a_call_that_saved_its_opening_over_an_earlier_openings_file_answers_unchecked() -> Result<(), String> {
    let moved = a_moved_project()?;
    let neighbour = a_neighbour(&moved)?;
    let mut app = moved.app()?;
    a_batch_of(
        &mut app,
        vec![
            opening(&neighbour.project),
            opening(&moved.project()),
            json!({"command": "file.saveAs", "params": {"path": neighbour.project.to_string_lossy()}}),
        ],
    )?;
    answered_unchecked(&mut app, &moved, "the moved project saved over the neighbour's file")
}

/// A project that a command other than `file.open` put in place after the call's latest
/// `file.open`, then saved over that opening's file: the session stands at the opening's file, but
/// the engine counted a replacement the call did not, so the project open did not come from it.
#[test]
fn a_call_whose_latest_opening_was_replaced_by_another_command_answers_unchecked() -> Result<(), String> {
    let moved = a_moved_project()?;
    let neighbour = a_neighbour(&moved)?;
    let mut app = moved.app()?;
    a_batch_of(
        &mut app,
        vec![
            opening(&neighbour.project),
            json!({"command": "file.openRecent", "params": {"path": moved.project().to_string_lossy()}}),
            json!({"command": "file.saveAs", "params": {"path": neighbour.project.to_string_lossy()}}),
        ],
    )?;
    answered_unchecked(&mut app, &moved, "the project another command put in place")
}

/// A call whose only opening is a command other than `file.open`, and which then saves the project
/// elsewhere: no opening of the call's own is known to have produced the project, so nothing is
/// searched, least of all the folder it was saved to. The recent opening needs a recent project,
/// which an earlier call's opening, checked on its own, provides.
#[test]
fn a_call_that_opened_only_by_another_command_and_saved_it_elsewhere_answers_unchecked() -> Result<(), String> {
    let moved = a_moved_project()?;
    let neighbour = a_neighbour(&moved)?;
    let mut app = moved.app()?;
    call(&mut app, "open", &json!({"path": moved.project()}))?;
    a_batch_of(
        &mut app,
        vec![
            json!({"command": "file.openRecent", "params": {"path": neighbour.project.to_string_lossy()}}),
            json!({"command": "file.saveAs", "params": {"path": moved.new.join("elsewhere.ecproj").to_string_lossy()}}),
        ],
    )?;
    let checks = finished_checks(&mut app)?;
    assert_eq!(
        checks,
        vec!["done".to_string()],
        "only the earlier opening checked; the neighbour's project saved elsewhere was searched for nowhere: {checks:?}"
    );
    Ok(())
}

/// A replay runs a `start` line only as its first line, and reports one anywhere else as invalid
/// without running it: a project such a line names was never opened, and vouches for no folder,
/// though the session was saved to that very file before it.
#[test]
fn a_replay_start_line_that_never_ran_answers_unchecked() -> Result<(), String> {
    let moved = a_moved_project()?;
    let neighbour = a_neighbour(&moved)?;
    let copy = neighbour.project.with_file_name("copy.ecproj");
    let mut app = moved.app()?;
    let report = replayed(
        &mut app,
        &[
            json!({"start": {"project": moved.project().to_string_lossy()}}),
            json!({"command": "file.saveAs", "params": {"path": copy.to_string_lossy()}}),
            json!({"start": {"project": copy.to_string_lossy()}}),
        ],
    )?;
    assert_eq!(held(&report, "ok"), &json!(false), "the third line is a start that is not the first, which the replay reports invalid: {report}");
    answered_unchecked(&mut app, &moved, "the replay whose later start line never ran")
}

/// An opening that failed replaced nothing, and its path vouches for no folder however the disk
/// would resolve it: a tool batch row that opens the saved copy by a path through `..`, which the
/// confinement refuses, leaves the session at the copy, in the neighbour's folder, with the moved
/// project that was never opened from there.
#[test]
fn a_failed_opening_of_the_sessions_file_answers_unchecked() -> Result<(), String> {
    let moved = a_moved_project()?;
    let neighbour = a_neighbour(&moved)?;
    let folder = neighbour.project.parent().ok_or("the neighbour's folder")?;
    let copy = folder.join("copy.ecproj");
    let name = folder.file_name().ok_or("the neighbour's folder's name")?;
    let mut app = moved.app()?;
    let answer = mcp_line(
        &mut app,
        "command_batch",
        &json!({"steps": [
            {"id": "file.open", "params": {"path": moved.project().to_string_lossy()}},
            {"id": "file.saveAs", "params": {"path": copy.to_string_lossy()}},
            {"id": "file.open", "params": {"path": folder.join("..").join(name).join("copy.ecproj").to_string_lossy()}},
        ]}),
    );
    let refused = answer.err().ok_or("the third row opens a path through `..`, which the confinement refuses")?;
    assert!(refused.contains(".."), "the third row is refused for its `..`: {refused}");
    answered_unchecked(&mut app, &moved, "the failed opening of the session's file")
}

/// The engine's own `footage.check`, waited for, runs the check again on the project open: what an
/// app runs for a project a call answered unchecked.
#[test]
fn the_engines_own_command_runs_the_check_again() -> Result<(), String> {
    let moved = a_moved_project()?;
    let mut app = moved.app()?;
    call(&mut app, "open", &json!({"path": moved.project()}))?;
    query(&mut app, "footage.check", &json!({"wait": true}))?;
    let checks = finished_checks(&mut app)?;
    assert_eq!(checks, vec!["done".to_string(), "done".to_string()], "the opening's check and the command's: {checks:?}");
    Ok(())
}

/// Two openings, only the first of them checked: the log does not name the opening a finished row
/// belongs to — its rows outlive the opening that wrote them, and their numbers give order only —
/// so a call that answers unchecked leaves the first opening's done row standing, and an app that
/// takes that row for its own takes an unchecked project for a checked one. Nor does a call that
/// checked nothing write a row at all above the numbers the log held before it: a row belongs to
/// the call that ran a check, and this call ran none. The second
/// opening hides its ending the safe way round: a replay line whose expected error text a success
/// never matches leaves the report silent about its `file.open`, and the file opens as it lies on
/// disk — the first opening's check rewrote the open project, never the file.
#[test]
fn an_earlier_openings_done_row_says_nothing_about_a_later_opening_answered_unchecked() -> Result<(), String> {
    let moved = a_moved_project()?;
    let mut app = moved.app()?;
    assert!(check_rows(&mut app)?.is_empty(), "a session that has opened nothing answers no check row");
    call(&mut app, "open", &json!({"path": moved.project()}))?;
    let rows = check_rows(&mut app)?;
    assert_eq!(rows.len(), 1, "the checked opening ran its own check, and no other: {rows:?}");
    assert_eq!(finished_checks(&mut app)?, vec!["done".to_string()], "the opening's own check ended before it answered");
    let mark = rows.first().ok_or("the checked opening left its row to mark the log by")?.0;
    standing_at_the_moved_project(&mut app, &moved, "the opening that checked")?;
    a_replay_expecting_the_opening_to_fail(&mut app, &moved, json!("cannot read"))?;
    standing_at_the_moved_project(&mut app, &moved, "the opening that hid its ending")?;
    media_answer_where_they_lie(&mut app, &moved, "the opening after a checked one")?;
    assert_eq!(
        check_rows(&mut app)?,
        rows,
        "the unchecked opening added no row: what stands is the first opening's own, none above the mark {mark} the log held before the call"
    );
    Ok(())
}

/// A row's number orders the log and names no project, so no row, the newest above all, confirms the
/// project open. A call that checks one project itself and then leaves a later opening unchecked
/// still adds a finished `footageCheck` row above every row the log held before the call: that row
/// is the check the call ran over the earlier project, while the project the call left open answers
/// as the disk holds it, looked at nowhere — an app reading the new row as the call's own takes an
/// unchecked project for a checked one. Here the check stands inside the call, an explicit `wait`
/// line over a neighbour's project the script opens first; the moved project follows it on a replay
/// line whose expected error text the success never satisfies, the safe miss that leaves the call
/// answered unchecked. What confirms the open project is an app's own waited `footage.check`, whose
/// answer is a check of whatever stands open.
#[test]
fn a_check_of_an_earlier_project_in_the_same_call_says_nothing_about_the_project_left_open() -> Result<(), String> {
    let moved = a_moved_project()?;
    let neighbour = a_neighbour(&moved)?;
    let mut app = moved.app()?;
    // One opening of its own over the neighbour first, so the log holds a done row to mark by and
    // the check the replay call runs over the neighbour has an earlier number to stand above.
    call(&mut app, "open", &json!({"path": neighbour.project}))?;
    let before = check_rows(&mut app)?;
    assert_eq!(before.len(), 1, "the opening of the neighbour checked its own project once: {before:?}");
    let mark = before.last().ok_or("the neighbour's opening left its own row to mark the log by")?.0;
    let report = replayed(
        &mut app,
        &[
            json!({"start": {"project": neighbour.project.to_string_lossy()}}),
            json!({"command": "footage.check", "params": {"wait": true}}),
            json!({"command": "file.open", "params": {"path": moved.project().to_string_lossy()}, "expect_error": "cannot read"}),
        ],
    )?;
    assert_eq!(
        held(&report, "ok"),
        &json!(false),
        "the moved project opens, so the last line's expected error text is never met and its ending stands hidden: {report}"
    );
    standing_at_the_moved_project(&mut app, &moved, "the call that left the project open")?;
    media_answer_where_they_lie(&mut app, &moved, "the project the call left open, looked at nowhere")?;
    let after = check_rows(&mut app)?;
    assert_eq!(after.len(), 2, "the check inside the call wrote a row of its own: {after:?}");
    let (number, ended) = after.last().ok_or("the check inside the call left its row behind")?;
    assert_eq!(ended, "done", "the waited check ended before the call answered: {after:?}");
    assert!(
        after.iter().all(|(earlier, _)| earlier <= number) && *number > mark,
        "the row of the check on the neighbour stands above the mark {mark} the log held before the call, though the project left open answers unchecked: {after:?}"
    );
    Ok(())
}

/// What a waited `footage.check` answers is the check's own counts, nothing of the job's record:
/// how many media it looked at, how many it marks missing, and how many it probed metadata for —
/// and, only where media came to lie under the project's folder again, how many it found there.
/// The one that found nothing to find again says so by naming no `relinked`, and no status,
/// message or number of the finished record comes with the counts. An opening that ran its own
/// check answers its own command and keeps that answer for itself: the check's ending is not the
/// call's. A check that fails answers an error where these counts stand, which no test can ask of
/// a waited check from outside the call that waits: it runs on that very call. What the door adds
/// beside these counts names the project they describe, held by
/// [`a_waited_footage_check_answers_which_project_it_checked`] and
/// [`a_waited_footage_check_names_the_file_whose_folder_it_searched`].
#[test]
fn a_waited_footage_check_answers_the_counts_it_found() -> Result<(), String> {
    let moved = a_moved_project()?;
    let mut app = moved.app()?;
    // Stand at the moved project through a call the route leaves unchecked, so the app's own
    // waited check is the first look at this project's media: the found medium is there to be
    // found again, and its count must stand in the answer.
    a_replay_expecting_the_opening_to_fail(&mut app, &moved, json!("cannot read"))?;
    let file = moved.project().to_string_lossy().to_string();
    let (stamp, counts) = counts_only(query(&mut app, "footage.check", &json!({"wait": true}))?)?;
    assert!(stamp.0.is_number() && stamp.1 == json!(file), "the door answers a waited check with the project it describes: {stamp:?}");
    assert_eq!(counts, json!({"checked": 2, "missing": 1, "probed": 0, "relinked": 1}), "the waited check answers the counts it found, and nothing else");
    // The second look finds the media where the first left them named: nothing is found again,
    // and the answer says so by naming no `relinked`.
    let (stamp, again) = counts_only(query(&mut app, "footage.check", &json!({"wait": true}))?)?;
    assert!(stamp.0.is_number() && stamp.1 == json!(file), "the door answers a waited check with the project it describes: {stamp:?}");
    assert_eq!(
        again,
        json!({"checked": 2, "missing": 1, "probed": 0}),
        "a check that found nothing again names no `relinked`, and nothing of the job record rides with the counts"
    );
    Ok(())
}

/// The counts a waited `footage.check` answered, with what the door names the project they
/// describe by taken out beside them, its identity and its file: the counts are the check's own,
/// the two names the door's, and the two tests on what a waited check names hold what each holds.
fn counts_only(answer: Value) -> Result<((Value, Value), Value), String> {
    let mut fields = answer.as_object().ok_or_else(|| format!("the waited check answers an object: {answer}"))?.clone();
    let identity = fields.remove("projectEpoch").ok_or_else(|| format!("the waited check answers which project it describes: {answer}"))?;
    let file = fields.remove("projectPath").ok_or_else(|| format!("the waited check answers the file whose folder it searched: {answer}"))?;
    Ok(((identity, file), Value::Object(fields)))
}

/// A waited `footage.check` counts the media of whatever project the session stands at when it
/// ends, and EffectCraft's own answer names no project: `footage_check::command` and `start` hand
/// back the counts and nothing else (`crates/engine/src/footage/footage_check.rs`:153-157 at the
/// pin), and the job record left in the log names none either (CR5). An app may wait for its check
/// at any later call, while a shared session may have been stood at another project since the
/// opening it was asked for — so the door answers every waited check with `projectEpoch`, the one
/// identity the plugin already answers its reads with (AD24): the counts belong to the project
/// standing under that value, and an app compares it against its own last read of the state to
/// tell which project a check waited for late counted.
#[test]
fn a_waited_footage_check_answers_which_project_it_checked() -> Result<(), String> {
    let moved = a_moved_project()?;
    let neighbour = a_neighbour(&moved)?;
    let mut app = moved.app()?;
    call(&mut app, "open", &json!({"path": neighbour.project}))?;
    let first = epoch(&mut app)?;
    let check = query(&mut app, "footage.check", &json!({"wait": true}))?;
    assert_eq!(held(&check, "projectEpoch"), &json!(first), "the waited check names the project standing when it ends, beside the counts it found: {check}");
    // A check waited for after the session stands at another project counts that one, and says so
    // under another value: a caller comparing epochs can tell the two answers apart.
    call(&mut app, "open", &json!({"path": moved.project()}))?;
    let second = epoch(&mut app)?;
    assert_ne!(first, second, "the second opening replaced the project and moved the identity between the two waited checks");
    let check = query(&mut app, "footage.check", &json!({"wait": true}))?;
    assert_eq!(
        held(&check, "projectEpoch"),
        &json!(second),
        "the check waited for after the second opening counts the project open then, and names it: {check}"
    );
    Ok(())
}

/// A save-as keeps the project's identity and gives it another file, and the check searches the
/// folder of the file the session stands at for media that moved
/// (`crates/engine/src/footage/footage_check.rs`:41,:62-70 at the pin). So a check waited for after
/// a save-as into another folder finds media there, under the same identity as before: the
/// identity alone cannot tell an app which folder the counts were found from, and the door answers
/// the session's file beside it, the very file whose folder was searched.
#[test]
fn a_waited_footage_check_names_the_file_whose_folder_it_searched() -> Result<(), String> {
    let moved = a_moved_project()?;
    let mut app = moved.app()?;
    call(&mut app, "open", &json!({"path": moved.project()}))?;
    let opened = epoch(&mut app)?;
    // Another folder holding a file where the tail of the deleted medium's saved path leads.
    let elsewhere = moved.new.join("elsewhere");
    let lookalike = elsewhere.join("media").join(GONE);
    std::fs::create_dir_all(lookalike.parent().ok_or("the other folder's media")?).map_err(|error| format!("the other folder's media: {error}"))?;
    std::fs::write(&lookalike, PIXEL).map_err(|error| format!("{}: {error}", lookalike.display()))?;
    let copy = elsewhere.join("copy.ecproj");
    call(&mut app, "exec", &json!({"command": "file.saveAs", "params": {"path": copy.to_string_lossy()}}))?;
    let check = query(&mut app, "footage.check", &json!({"wait": true}))?;
    assert_eq!(held(&check, "projectEpoch"), &json!(opened), "a save-as keeps the project's identity: {check}");
    assert_eq!(held(&check, "relinked"), &json!(1), "the check found the deleted medium again under the save-as's folder: {check}");
    let searched = held(&check, "projectPath").as_str().ok_or_else(|| format!("the waited check names the file whose folder it searched: {check}"))?;
    assert_eq!(resolved(searched)?, resolved(&copy.to_string_lossy())?, "the folder searched is the save-as's: {check}");
    Ok(())
}

/// A project never saved stands at no file, so the check has no folder to search: the door names
/// none, answering `projectPath` null rather than leaving the key out or naming a file the project
/// does not stand at.
#[test]
fn a_waited_footage_check_of_a_project_never_saved_names_no_file() -> Result<(), String> {
    let moved = a_moved_project()?;
    let mut app = moved.app()?;
    call(&mut app, "exec", &json!({"command": "file.newProject", "params": {}}))?;
    // The engine checks no empty project, so the new one is given a medium to check.
    call(&mut app, "exec", &json!({"command": "file.import", "params": {"paths": [moved.clip().to_string_lossy()]}}))?;
    let check = query(&mut app, "footage.check", &json!({"wait": true}))?;
    assert_eq!(check.get("projectPath"), Some(&Value::Null), "a project never saved stands at no file: {check}");
    assert_eq!(held(&check, "checked"), &json!(1), "the check looked at the new project's one medium: {check}");
    assert!(check.get("projectEpoch").is_some_and(Value::is_number), "the identity stands beside it: {check}");
    Ok(())
}

/// The identity the door answers a read of the session's state with, taken from `info`.
fn epoch(app: &mut EffectCraftApp) -> Result<u64, String> {
    let reply = app.request("info", json!({})).map_err(|error| format!("`info` answers: {error}"))?;
    reply.get("projectEpoch").and_then(Value::as_u64).ok_or_else(|| format!("`info` answers no `projectEpoch`: {reply}"))
}

/// A check waited for inside a call that answers once for its steps is answered inside that
/// call's own answer: the door reads the outer `engine.batch`, which is no check of its own, so the
/// batch's row for the step carries the check's counts and neither of the identity names, while the
/// same check as a whole `exec` call carries both. The guides and the changelog claim exactly this
/// split, and this pins it.
#[test]
fn a_waited_check_that_is_a_step_of_a_batch_is_answered_inside_the_batch_and_names_no_project() -> Result<(), String> {
    let moved = a_moved_project()?;
    let mut app = moved.app()?;
    call(&mut app, "open", &json!({"path": moved.project()}))?;
    let whole = query(&mut app, "footage.check", &json!({"wait": true}))?;
    assert!(
        whole.get("projectEpoch").is_some_and(Value::is_number) && whole.get("projectPath").is_some(),
        "the check that is the whole call answers the identity beside its counts: {whole}"
    );
    let batch = query(&mut app, "engine.batch", &json!({"steps": [{"command": "footage.check", "params": {"wait": true}}]}))?;
    let row =
        batch.get("results").and_then(Value::as_array).and_then(|rows| rows.first()).ok_or_else(|| format!("the batch answers its step's own row: {batch}"))?;
    assert_eq!(held(row, "checked"), &json!(2), "the check ran as a step, over the project the session stands at: {row}");
    assert!(row.get("projectEpoch").is_none(), "the check that is a step of a batch is answered inside the batch's own answer, which names no identity: {row}");
    assert!(row.get("projectPath").is_none(), "and its row carries no file either: {row}");
    Ok(())
}

/// The model's file name, as the project and its media folder both spell it.
const MODEL: &str = "scene.gltf";

/// A glTF as a project's media can hold it: naming one buffer kept in a file beside itself, by the
/// path `side` from the model's own folder. The mesh it describes is the one a check writes into the
/// project when it reads that file.
fn model_naming(side: &str) -> String {
    format!(
        "{{\"asset\":{{\"version\":\"2.0\"}},\"buffers\":[{{\"uri\":\"{side}\",\"byteLength\":36}}],\
         \"bufferViews\":[{{\"buffer\":0,\"byteOffset\":0,\"byteLength\":36}}],\
         \"accessors\":[{{\"bufferView\":0,\"componentType\":5126,\"count\":3,\"type\":\"VEC3\",\"min\":[0.0,0.0,0.0],\"max\":[1.0,1.0,0.0]}}],\
         \"meshes\":[{{\"primitives\":[{{\"attributes\":{{\"POSITION\":0}}}}]}}],\
         \"nodes\":[{{\"mesh\":0}}],\"scenes\":[{{\"nodes\":[0]}}],\"scene\":0}}"
    )
}

/// The side file's bytes: three positions, which the model above describes as its one mesh.
fn the_named_bytes() -> Vec<u8> {
    [0.0f32, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 1.0, 0.0].iter().flat_map(|value| value.to_le_bytes()).collect()
}

/// What a project's model answers while no probe has read the file it names: the empty mesh count a
/// probe of the plain model file reads, which is what the import wrote.
const UNREAD: &str = "glTF (0 meshes, 0 triangles)";
/// What a project's model answers once a probe has read the mesh out of the file it names.
const READ: &str = "glTF (1 meshes, 1 triangles)";

/// A project holding one 3D model whose own file lies under the project's folder, inside every root
/// an app on this container reads, and the app to open it with. The saved project holds the model as
/// it was while it named nothing: metadata with no size, as every 3D model is saved, and [`UNREAD`].
struct Model {
    scratch: scratch::Scratch,
    project: PathBuf,
}

impl Model {
    /// Stand the project, then rewrite the model on disk so it names its buffer at `side` from its
    /// own folder, and write the buffer at `named`, given the scratch: the file a check reads to find
    /// the mesh. Only a probe that reads that file can write the mesh into the project.
    fn naming(side: &str, named: impl FnOnce(&scratch::Scratch) -> PathBuf) -> Result<Model, String> {
        let scratch = scratch::Scratch::new().map_err(|error| format!("a scratch container: {error}"))?;
        let container = scratch.path().to_path_buf();
        let model = container.join(MEDIA).join(MODEL);
        std::fs::create_dir_all(model.parent().ok_or("the model's folder")?).map_err(|error| format!("the model's folder: {error}"))?;
        std::fs::write(&model, r#"{"asset":{"version":"2.0"}}"#).map_err(|error| format!("{}: {error}", model.display()))?;
        let mut app = scratch.app().map_err(|error| format!("an app on the container: {error}"))?;
        call(&mut app, "exec", &json!({"command": "file.import", "params": {"paths": [model.to_string_lossy()]}}))?;
        call(&mut app, "exec", &json!({"command": "file.saveAs", "params": {"path": container.join(PROJECT).to_string_lossy()}}))?;
        std::fs::write(&model, model_naming(side)).map_err(|error| format!("{} rewritten: {error}", model.display()))?;
        let named = named(&scratch);
        std::fs::create_dir_all(named.parent().ok_or("the named file's folder")?).map_err(|error| format!("the named file's folder: {error}"))?;
        std::fs::write(&named, the_named_bytes()).map_err(|error| format!("{}: {error}", named.display()))?;
        Ok(Model { project: container.join(PROJECT), scratch })
    }

    /// An app that has opened the project, and the model's metadata as that opening left it.
    fn opened(&self) -> Result<(EffectCraftApp, Value), String> {
        let mut app = self.scratch.app().map_err(|error| format!("an app on the container: {error}"))?;
        call(&mut app, "open", &json!({"path": self.project}))?;
        let checks = finished_checks(&mut app)?;
        assert_eq!(checks, vec!["done".to_string()], "the opening checked its media once, finished: {checks:?}");
        let model = model_of(&mut app)?;
        Ok((app, model))
    }
}

/// The project's model, as its own `item.metadata` answers it.
fn model_of(app: &mut EffectCraftApp) -> Result<Value, String> {
    let summary = query(app, "project.summary", &json!({}))?;
    medium_of(app, &summary, MODEL)?.ok_or_else(|| "the opened project names its model".to_string())
}

/// Every present model is probed at a check: a model saves no size, and a check probes what was
/// saved without one. At the pin EffectCraft's own probe of a model reads the files the model names
/// straight off the disk, past the session's services and their confinement
/// (`crates/media/src/probe.rs`:39-41,:46-53), so a check that probed with it read a file outside
/// every root the session reads. The session's probe reads them through those services for the
/// session's whole life, so no check — neither the opening's nor the app's own waited one — reads
/// such a file: the model probes without its buffer, fails, and is left as the project saved it.
#[test]
fn no_check_reads_a_file_a_model_names_outside_the_roots() -> Result<(), String> {
    // Three levels up from `card/media` is the scratch beside the container, which no root reaches.
    let stood = Model::naming("../../../outside/secret.bin", |scratch| scratch.root().join("outside/secret.bin"))?;
    let (mut app, model) = stood.opened()?;
    assert_eq!(held(&model, "codec"), &json!(UNREAD), "the opening read nothing the model names outside the roots: {model}");
    assert_eq!(held(&model, "missing"), &json!(false), "the model stands where the project names it: {model}");
    let answer = query(&mut app, "footage.check", &json!({"wait": true}))?;
    assert_eq!(held(&answer, "probed"), &json!(0), "the app's own waited check probed nothing it could not read inside the roots: {answer}");
    let model = model_of(&mut app)?;
    assert_eq!(held(&model, "codec"), &json!(UNREAD), "the app's own waited check read nothing the model names outside the roots: {model}");
    Ok(())
}

/// The same probe reads what a model names inside the roots, so a check writes the model's whole
/// metadata from the very opening: the confinement refuses only what lies outside the roots.
#[test]
fn a_check_reads_a_file_a_model_names_inside_the_roots_whole() -> Result<(), String> {
    let stood = Model::naming("scene.bin", |scratch| scratch.path().join(MEDIA).join("scene.bin"))?;
    let (mut app, model) = stood.opened()?;
    assert_eq!(held(&model, "codec"), &json!(READ), "the opening read the mesh out of the file the model names beside itself: {model}");
    let answer = query(&mut app, "footage.check", &json!({"wait": true}))?;
    assert_eq!(held(&answer, "probed"), &json!(1), "the app's own waited check probes the model whole too: {answer}");
    Ok(())
}
