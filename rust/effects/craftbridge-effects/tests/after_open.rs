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

/// The finished footage checks the job log holds, by how each ended: the check's own records, one
/// for every opening that had media to look at.
fn finished_checks(app: &mut EffectCraftApp) -> Result<Vec<String>, String> {
    let jobs = query(app, "jobs.list", &json!({}))?;
    Ok(jobs
        .get("finished")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter(|job| job.get("kind").and_then(Value::as_str) == Some("footageCheck"))
        .map(|job| job.get("status").and_then(Value::as_str).unwrap_or("no status").to_string())
        .collect())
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
        let summary = query(&mut app, "project.summary", &json!({})).map_err(|error| format!("{door}: the opened project answers: {error}"))?;
        let opened = summary.get("path").and_then(Value::as_str).ok_or_else(|| format!("{door}: the opened project names its file: {summary}"))?;
        assert_eq!(resolved(opened)?, resolved(&moved.project().to_string_lossy())?, "{door}: the call answers the project where the container now lies");
        let clip = medium_of(&mut app, &summary, FOUND)?.ok_or_else(|| format!("{door}: the found medium is in the opened project"))?;
        assert_eq!(
            resolved(clip["path"].as_str().unwrap_or_default())?,
            resolved(&moved.clip().to_string_lossy())?,
            "{door}: the found medium is named by a path the disk resolves to where it now lies"
        );
        assert!(clip["fileSize"].is_number(), "{door}: the found medium is a file where it is now named: {clip}");
        assert_eq!(row(&summary, &clip)?["missing"], json!(false), "{door}: the found medium says missing `false`");
        let deleted = medium_of(&mut app, &summary, GONE)?.ok_or_else(|| format!("{door}: the deleted medium is in the opened project"))?;
        assert_eq!(deleted["missing"], json!(true), "{door}: the deleted medium says missing: {deleted}");
        assert_eq!(summary["undo"], json!([]), "{door}: the check wrote no undo step: {}", summary["undo"]);
        assert_eq!(summary["dirty"], json!(false), "{door}: the check left the project clean: {}", summary["dirty"]);

        call(&mut app, "exec", &json!({"command": "layer.newSolid", "params": {"name": "Plate"}}))
            .map_err(|error| format!("{door}: an edit after the opening: {error}"))?;
        let after = finished_checks(&mut app)?;
        assert_eq!(after.len(), 1, "{door}: the edit after the opening ran no second footage check: {after:?}");
    }
    Ok(())
}

/// A path the way the disk spells it, so a folder reached through a symbolic link and one reached
/// by its own name are told alike.
fn resolved(path: &str) -> Result<String, String> {
    std::fs::canonicalize(path).map(|path| path.to_string_lossy().to_string()).map_err(|error| format!("`{path}` is a path on the disk: {error}"))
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
