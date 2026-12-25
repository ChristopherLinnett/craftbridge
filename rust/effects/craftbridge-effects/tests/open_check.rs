//! The check an opening runs before it answers (AD25): EffectCraft's own footage check, run inline by
//! the plugin after a call that leaves open a project it put in the session, whatever the call answers. A
//! project names each of its media by a whole path, and the folder an app's files sit in moves, so
//! these tests stand a project with media in every place an app keeps them (under the project's own folder,
//! in the staged folder and in the bundle) and in two that were never the app's, delete one of them, move
//! the container and the bundle under new names, and open the project from where it now lies.
//!
//! Each of the six doors a call opens a project through answers with every medium that came along named
//! by its new path and present there, the deleted one and those that were never the app's named as they
//! were and saying `missing`, the undo history still empty and the project still clean, and exactly one
//! finished footage check in the job log, and so does a call that failed, or a replay that reports a
//! failure or hides one, after its opening, or one that saved the project elsewhere or read it again. A call
//! that began a project checks it alike, and one that puts no project in the session runs no check.
//! The states a call's edits left to undo to name the media as the project it left open does.
//! A failed atomic batch that opened another project is the engine's fault the guides state: it leaves the
//! session at the other project's file, and the call runs no check there.

mod mcp_lines;
mod media_template;
mod scratch;

use craftbridge_core::CraftApp;
use craftbridge_core::former_roots::FORMER_ROOTS_FILE;
use craftbridge_effects::EffectCraftApp;
use mcp_lines::mcp_line;
use serde_json::{Value, json};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

/// A one-pixel PNG: real media, which the import probes from the file itself and the check then
/// only has to find where it lies.
const PIXEL: &[u8] = &[
    137, 80, 78, 71, 13, 10, 26, 10, 0, 0, 0, 13, 73, 72, 68, 82, 0, 0, 0, 1, 0, 0, 0, 1, 8, 6, 0, 0, 0, 31, 21, 196, 137, 0, 0, 0, 13, 73, 68, 65, 84, 120,
    218, 99, 100, 96, 248, 95, 15, 0, 2, 135, 1, 128, 235, 71, 186, 146, 0, 0, 0, 0, 73, 69, 78, 68, 174, 66, 96, 130,
];

/// The media's folder, under the project's own folder: where a moved project can look its media up
/// again, and where the first two of these lie until one is deleted.
const MEDIA: &str = "card/media";
/// The medium that comes along with the moved container, under the project's own folder.
const FOUND: &str = "clip.png";
/// The medium deleted before the move, which the check leaves as missing.
const GONE: &str = "gone.png";
/// The medium of the bundle's template, which the template's import wrote in the staged folder.
const STAGED: &str = "photo.png";
/// The medium the project reads straight from the bundle.
const BUNDLED: &str = "logo.png";
/// The media that were never the app's: one in a neighbour of the container, one on another volume.
/// The container holds a file at the same place as each.
const NEIGHBOURS: &str = "theirs.png";
const ELSEWHERE: &str = "volume.png";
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

/// The container and the bundle standing moved: the moved folders, the scratch holding the originals'
/// parent, which takes them all away afterwards, and where the project file names each medium.
struct Moved {
    scratch: scratch::Scratch,
    new: PathBuf,
    bundle: PathBuf,
    named: BTreeMap<&'static str, PathBuf>,
}

impl Moved {
    /// The project as the moved container holds it now.
    fn project(&self) -> PathBuf {
        self.new.join(PROJECT)
    }

    /// Where a medium that came along with the container or the bundle lies now.
    fn now(&self, medium: &str) -> Result<PathBuf, String> {
        let named = self.named.get(medium).ok_or_else(|| format!("the project names {medium}"))?;
        let bundle = self.scratch.folders.bundle.iter().map(|old| (old.as_path(), &self.bundle));
        let mut roots = std::iter::once((self.scratch.path(), &self.new)).chain(bundle);
        roots.find_map(|(old, new)| Some(new.join(named.strip_prefix(old).ok()?))).ok_or_else(|| format!("{medium} was in neither root: {}", named.display()))
    }

    /// An app on the moved container, as an app is on the container it was given.
    fn app(&self) -> Result<EffectCraftApp, String> {
        let folders = scratch::folders_in(&self.new, Some(self.bundle.clone()), Vec::new());
        folders.prepare().map_err(|error| format!("the moved container is prepared: {error}"))?;
        EffectCraftApp::new(&folders).map_err(|error| format!("an app on the moved container: {error}"))
    }
}

/// A project with a medium in each place, moved, the one deleted and the two that never were the app's lost.
fn a_moved_project() -> Result<Moved, String> {
    moved_having_lost(&[GONE, NEIGHBOURS, ELSEWHERE])
}

/// Stand a project with the media that come along and those of `lost`, delete [`GONE`] when it is one of them, and
/// move the container and the bundle to new paths, the bundle keeping its folder's name, as an iOS update moves
/// both. Nothing that stood the project opened one, so the saving app holds no finished check. The confinement lets
/// no app import what is not its own, so the project takes the media that never were from the container, and its
/// file then names them where they lie.
fn moved_having_lost(lost: &[&str]) -> Result<Moved, String> {
    let mut scratch = scratch::Scratch::new().map_err(|error| format!("a scratch container: {error}"))?;
    let (container, bundle) = (scratch.path().to_path_buf(), scratch.root().join("install-1/Card.app"));
    let (media, stock) = (container.join(MEDIA), container.join("stock"));
    for folder in [&media, &stock, &bundle] {
        std::fs::create_dir_all(folder).map_err(|error| format!("{}: {error}", folder.display()))?;
    }
    scratch.folders.bundle = Some(bundle.clone());
    let template = bundle.join(media_template::FILE);
    let maker = scratch::Scratch::new().map_err(|error| format!("the template's maker: {error}"))?;
    let mut making = maker.app().map_err(|error| format!("the template's app: {error}"))?;
    let (made, _) = media_template::make_over(&mut making, maker.path(), (32, 32), 1.0, "Arial", [200, 30, 30], "Photo")?;
    std::fs::copy(made, &template).map_err(|error| format!("the bundle's template: {error}"))?;
    let mut app = scratch.app().map_err(|error| format!("an app on the container: {error}"))?;
    call(&mut app, "exec", &json!({"command": "comp.new", "params": {"name": "Main", "width": 4, "height": 4, "duration": 2, "frameRate": 30}}))?;
    query(&mut app, "essential.importTemplate", &json!({"path": template}))?;
    let stood = [(&media, FOUND), (&media, GONE), (&bundle, BUNDLED), (&stock, NEIGHBOURS), (&stock, ELSEWHERE)];
    for (folder, medium) in stood.into_iter().filter(|(_, medium)| [FOUND, BUNDLED].contains(medium) || lost.contains(medium)) {
        std::fs::write(folder.join(medium), PIXEL).map_err(|error| format!("the {medium} medium: {error}"))?;
        let made = query(&mut app, "file.import", &json!({"paths": [folder.join(medium)]}))?;
        let item = made.pointer("/items/0").and_then(Value::as_u64).ok_or_else(|| format!("the {medium} import answers its item: {made}"))?;
        query(&mut app, "layer.addItem", &json!({"item": item}))?;
    }
    query(&mut app, "file.saveAs", &json!({"path": container.join(PROJECT)}))?;
    let summary = query(&mut app, "project.summary", &json!({}))?;
    let mut named = BTreeMap::new();
    let own = [FOUND, STAGED, BUNDLED].into_iter().chain(lost.contains(&GONE).then_some(GONE));
    for medium in own {
        let (_, meta) = medium_of(&mut app, &summary, medium)?;
        named.insert(medium, PathBuf::from(held(&meta, "path").as_str().unwrap_or_default()));
    }
    assert!(named.get(STAGED).is_some_and(|photo| photo.starts_with(&scratch.folders.staged)), "the template's medium is staged: {named:?}");
    let mut file = std::fs::read_to_string(container.join(PROJECT)).map_err(|error| format!("the saved project: {error}"))?;
    let never = [(NEIGHBOURS, scratch.root().join("another-app/stock")), (ELSEWHERE, PathBuf::from("/Volumes/Elsewhere/stock"))];
    for (medium, folder) in never.into_iter().filter(|(medium, _)| lost.contains(medium)) {
        let (own, theirs) = (stock.join(medium).display().to_string(), folder.join(medium));
        assert!(file.contains(&own), "the project file names {own}");
        file = file.replace(&own, &theirs.display().to_string());
        named.insert(medium, theirs);
    }
    std::fs::write(container.join(PROJECT), file).map_err(|error| format!("the saved project: {error}"))?;
    if lost.contains(&GONE) {
        std::fs::remove_file(media.join(GONE)).map_err(|error| format!("the {GONE} medium deleted: {error}"))?;
    }
    let checks = finished_checks(&mut app)?;
    assert!(checks.is_empty(), "nothing that stood the project opened one, so no footage check ran: {checks:?}");
    let moved = Moved { new: scratch.root().join("moved"), bundle: scratch.root().join("install-2/Card.app"), scratch, named };
    std::fs::create_dir(moved.scratch.root().join("install-2")).map_err(|error| format!("the update's folder: {error}"))?;
    for (old, new) in [(&container, &moved.new), (&bundle, &moved.bundle)] {
        std::fs::rename(old, new).map_err(|error| format!("{} moved to {}: {error}", old.display(), new.display()))?;
    }
    Ok(moved)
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

/// What an opening writes before it answers: exactly one finished check, its findings, and no undo step or
/// unsaved change.
fn opened_and_checked(app: &mut EffectCraftApp, moved: &Moved, door: &str) -> Result<(), String> {
    let checks = finished_checks(app)?;
    assert_eq!(checks, ["done"], "{door}: exactly one finished footage check");
    media_checked(app, moved, door)?;
    let summary = query(app, "project.summary", &json!({}))?;
    assert_eq!(held(&summary, "undo"), &json!([]), "{door}: the opening wrote no undo step");
    assert_eq!(held(&summary, "dirty"), &json!(false), "{door}: the opening left the project clean");
    Ok(())
}

/// What a check found, in a project with the moved one's media: each medium that came along named by its new
/// path and present there, the deleted one and those that were never the app's named as the project file names
/// them and saying `missing`.
fn media_checked(app: &mut EffectCraftApp, moved: &Moved, door: &str) -> Result<(), String> {
    let summary = all_found(app, moved, door)?;
    for medium in [GONE, NEIGHBOURS, ELSEWHERE] {
        gone(app, moved, &summary, medium, door)?;
    }
    Ok(())
}

/// Each medium that came along is named by its new path and is present there, in the project whose summary this
/// answers.
fn all_found(app: &mut EffectCraftApp, moved: &Moved, door: &str) -> Result<Value, String> {
    let summary = query(app, "project.summary", &json!({}))?;
    for medium in [FOUND, STAGED, BUNDLED] {
        found(app, moved, &summary, medium, door)?;
    }
    Ok(summary)
}

/// A medium that came along is named by its new path and is present there.
fn found(app: &mut EffectCraftApp, moved: &Moved, summary: &Value, medium: &str, door: &str) -> Result<(), String> {
    let (row, clip) = medium_of(app, summary, medium)?;
    let named = Path::new(held(&clip, "path").as_str().unwrap_or_default());
    assert_eq!(resolved(named).ok(), Some(resolved(&moved.now(medium)?)?), "{door}: {medium} came along and is named where it lies now: {clip}");
    assert!(held(&clip, "fileSize").is_number(), "{door}: {medium} came along and is present: {clip}");
    assert_eq!(held(&row, "missing"), &json!(false), "{door}: {medium} came along and is not missing: {row}");
    Ok(())
}

/// A medium that is not there is named as the project file names it, and says `missing`.
fn gone(app: &mut EffectCraftApp, moved: &Moved, summary: &Value, medium: &str, door: &str) -> Result<(), String> {
    let (_, meta) = medium_of(app, summary, medium)?;
    assert_eq!(held(&meta, "path"), &json!(moved.named.get(medium)), "{door}: {medium} is still named where the project file names it: {meta}");
    assert_eq!(held(&meta, "missing"), &json!(true), "{door}: {medium} says missing: {meta}");
    Ok(())
}

/// What a call that ran no check leaves: no finished check, and every medium still named where the
/// project file names it.
fn answered_unchecked(app: &mut EffectCraftApp, moved: &Moved, door: &str) -> Result<(), String> {
    let checks = finished_checks(app)?;
    assert!(checks.is_empty(), "{door}: no footage check ran: {checks:?}");
    let summary = query(app, "project.summary", &json!({}))?;
    for (medium, named) in &moved.named {
        let (_, meta) = medium_of(app, &summary, medium)?;
        assert_eq!(held(&meta, "path"), &json!(named), "{door}: the {medium} medium is still named where the project file names it: {meta}");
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

/// The import of the project at `path` into the open one, as a step.
fn importing(path: &Path) -> Value {
    json!({"command": "file.importProject", "params": {"path": path}})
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

/// A staged copy that is truly gone says so, named as the project file names it, while the rest of the
/// project's media are found.
#[test]
fn a_staged_copy_that_is_gone_says_so() -> Result<(), String> {
    let moved = a_moved_project()?;
    std::fs::remove_dir_all(scratch::folders_in(&moved.new, None, Vec::new()).staged).map_err(|error| format!("the staged copies deleted: {error}"))?;
    let mut app = moved.app()?;
    call(&mut app, "open", &json!({"path": moved.project()}))?;
    let summary = query(&mut app, "project.summary", &json!({}))?;
    gone(&mut app, &moved, &summary, STAGED, "`open`")?;
    found(&mut app, &moved, &summary, BUNDLED, "`open`")
}

/// A move no start recorded, as one before the first start of an SDK that keeps the record, leaves the
/// opening with the check alone, which finds what lies under the project's own folder; the rest says so.
#[test]
fn after_a_move_no_start_recorded_the_check_finds_what_lies_beside_the_project() -> Result<(), String> {
    let moved = a_moved_project()?;
    let record = scratch::folders_in(&moved.new, None, Vec::new()).config.join(FORMER_ROOTS_FILE);
    std::fs::remove_file(record).map_err(|error| format!("the record deleted: {error}"))?;
    let mut app = moved.app()?;
    call(&mut app, "open", &json!({"path": moved.project()}))?;
    let summary = query(&mut app, "project.summary", &json!({}))?;
    found(&mut app, &moved, &summary, FOUND, "`open`")?;
    gone(&mut app, &moved, &summary, STAGED, "`open`")?;
    gone(&mut app, &moved, &summary, BUNDLED, "`open`")
}

/// A path no root is followed for is left to the check, which looks beside the project by the last one to
/// four parts of the path: it finds another file of the same name there, and none that lies deeper.
#[test]
fn a_path_left_as_it_was_is_looked_for_beside_the_project() -> Result<(), String> {
    let moved = a_moved_project()?;
    let stock = moved.new.join("stock");
    let deeper = Path::new("/Volumes/Elsewhere/a/b/c/d").join(ELSEWHERE);
    let project = std::fs::read_to_string(moved.project()).map_err(|error| format!("the saved project: {error}"))?;
    let named = moved.named.get(ELSEWHERE).ok_or("the project names a medium of another volume")?.display().to_string();
    std::fs::write(moved.project(), project.replace(&named, &deeper.display().to_string())).map_err(|error| format!("the saved project: {error}"))?;
    let beside = moved.new.join("card/a/b/c/d");
    std::fs::create_dir_all(&beside).map_err(|error| format!("a deep folder beside the project: {error}"))?;
    for (medium, folder) in [(NEIGHBOURS, moved.new.join("card")), (ELSEWHERE, beside)] {
        std::fs::copy(stock.join(medium), folder.join(medium)).map_err(|error| format!("{medium} beside the project: {error}"))?;
    }
    let mut app = moved.app()?;
    call(&mut app, "open", &json!({"path": moved.project()}))?;
    let summary = query(&mut app, "project.summary", &json!({}))?;
    let (_, near) = medium_of(&mut app, &summary, NEIGHBOURS)?;
    assert_eq!((held(&near, "missing"), held(&near, "path")), (&json!(false), &json!(moved.new.join("card").join(NEIGHBOURS))), "{near}");
    let (_, deep) = medium_of(&mut app, &summary, ELSEWHERE)?;
    assert_eq!((held(&deep, "missing"), held(&deep, "path")), (&json!(true), &json!(deeper)), "{deep}");
    Ok(())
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

/// An opening that stands is checked however its call ended: a `run`, a batch that keeps its steps and the
/// line's tool batches stop at a failed step after it, and a replay reports a failed or a refused line, one
/// a script that allows errors goes on past, or one that expects its error, whose report hides it. The
/// project is the app's next call's to read, so it names its media where they lie now.
#[test]
fn an_opening_that_stands_is_checked_whatever_came_after_it() -> Result<(), String> {
    // Each with whether its answer says a command failed.
    let calls: [(&str, bool, Door); 8] = [
        ("a `run` whose later step failed", true, |app, path| call(app, "run", &json!({"steps": [opening(path), a_layer_for_no_composition()]}))),
        ("a batch that keeps its steps", true, |app, path| {
            query(app, "engine.batch", &json!({"atomic": false, "steps": [opening(path), a_layer_for_no_composition(), {"command": "file.newProject"}]}))
        }),
        ("a `replay` whose later line failed", true, |app, path| replayed(app, &[json!({"start": {"project": path}}), a_layer_for_no_composition()])),
        ("a `replay` whose later line was refused", true, |app, path| {
            replayed(app, &[json!({"start": {"project": path}}), opening(Path::new("/etc/hosts")), json!({"command": "file.newProject"})])
        }),
        ("a `replay` that allows errors", true, |app, path| {
            replayed(app, &[json!({"start": {"project": path}, "allow_errors": true}), a_layer_for_no_composition()])
        }),
        ("a `replay` that expects one", false, |app, path| {
            let mut expected = a_layer_for_no_composition();
            expected["expect_error"] = json!(true);
            replayed(app, &[json!({"start": {"project": path}}), expected])
        }),
        ("the line's `batch` that keeps its steps", true, |app, path| {
            mcp_line(app, "batch", &json!({"atomic": false, "steps": [opening(path), a_layer_for_no_composition()]}))
        }),
        ("the line's `command_batch`", true, |app, path| mcp_line(app, "command_batch", &json!({"steps": [opening(path), a_layer_for_no_composition()]}))),
    ];
    let mut unchecked = Vec::new();
    for (door, says_so, opens) in calls {
        let moved = a_moved_project()?;
        let mut app = moved.app()?;
        let failed = match opens(&mut app, &moved.project()) {
            Err(_) => true,
            Ok(report) => {
                held(&report, "ok") == &json!(false) || held(&report, "steps").as_array().into_iter().flatten().any(|step| step.get("error").is_some())
            }
        };
        assert_eq!(failed, says_so, "{door}: whether the answer says a command failed");
        if finished_checks(&mut app)?.is_empty() {
            unchecked.push(door);
            continue;
        }
        opened_and_checked(&mut app, &moved, door)?;
    }
    assert_eq!(unchecked, Vec::<&str>::new(), "each leaves its opening unchecked");
    Ok(())
}

/// A check writes what the disk holds, which is no edit, so to the engine the project is still the saved one and
/// the one the call's undone steps grew from: a batch that is rolled back after it and a step undone leave no
/// unsaved change, and two steps the call undid keep their branches once another is made. It is so for a check
/// that names the media anew, and for one that finds each as the project file says.
#[test]
fn a_checked_project_is_still_the_saved_one_and_keeps_the_calls_branches() -> Result<(), String> {
    let moved = a_moved_project()?;
    let step = |command: &str| json!({"command": command});
    for told in ["the media are named anew", "each medium is as the file says"] {
        let mut app = moved.app()?;
        let steps = [opening(&moved.project()), step("comp.new"), step("edit.undo"), step("comp.new"), step("edit.undo")];
        call(&mut app, "run", &json!({"steps": steps}))?;
        let mut dirty = vec![held(&query(&mut app, "project.summary", &json!({}))?, "dirty").clone()];
        query(&mut app, "engine.batch", &json!({"steps": [a_layer_for_no_composition()]})).expect_err("the batch is rolled back");
        dirty.push(held(&query(&mut app, "project.summary", &json!({}))?, "dirty").clone());
        query(&mut app, "comp.new", &json!({}))?;
        let branches = held(&query(&mut app, "edit.history.list", &json!({}))?, "branches").clone();
        query(&mut app, "edit.undo", &json!({}))?;
        dirty.push(held(&query(&mut app, "project.summary", &json!({}))?, "dirty").clone());
        assert_eq!((dirty, branches), (vec![json!(false); 3], json!(2)), "{told}: unsaved changes after the opening, the batch and the undo, and the branches");
        query(&mut app, "file.save", &json!({}))?;
    }
    Ok(())
}

/// A step that runs `command` with `params`.
fn step(command: &str, params: &Value) -> Value {
    json!({"command": command, "params": params})
}

/// A new composition called `name`, as a step.
fn a_composition(name: &str) -> Value {
    step("comp.new", &json!({"name": name}))
}

/// One way a call runs a list of steps.
type Way = fn(&mut EffectCraftApp, &[Value]) -> Result<Value, String>;

/// The ways one call runs steps, each with whether it leaves the edits after an opening among them as one step to
/// undo. A batch does on a session that had no step to undo: it folds its steps from the last project it saw with
/// the undo line as it was, which is then the one it opened. On a session that had one, the opening has emptied the
/// line, the project it folds from is gone, and each edit stays a step of its own
/// (`crates/engine/src/cmd/batch.rs`:72-101 and :141-148 at the pin).
const WAYS: [(&str, bool, Way); 5] = [
    ("a `run`", false, |app, steps| call(app, "run", &json!({"steps": steps}))),
    ("a `replay`", false, replayed),
    ("the line's `command_batch`", false, |app, steps| mcp_line(app, "command_batch", &json!({"steps": steps}))),
    ("a batch", true, |app, steps| query(app, "engine.batch", &json!({"steps": steps}))),
    ("a batch after an edit", false, |app, steps| {
        call(app, "exec", &a_composition("Before"))?;
        query(app, "engine.batch", &json!({"steps": steps}))
    }),
];

/// Open the moved project and make `edits` in one call, each way a call runs steps, and look at the project with
/// `look` after each step the call left is undone, and after each is made again. The call runs one check, and the
/// project is the saved one again once all is undone.
fn undone_and_redone(moved: &Moved, edits: &[Value], look: impl Fn(&mut EffectCraftApp, usize, &str) -> Result<(), String>) -> Result<(), String> {
    let steps: Vec<Value> = std::iter::once(opening(&moved.project())).chain(edits.iter().cloned()).collect();
    for (way, folds, runs) in WAYS {
        let mut app = moved.app()?;
        runs(&mut app, &steps).map_err(|error| format!("{way}: {error}"))?;
        assert_eq!(finished_checks(&mut app)?, ["done"], "{way}: exactly one finished footage check");
        let summary = query(&mut app, "project.summary", &json!({}))?;
        let left = held(&summary, "undo").as_array().map_or(0, Vec::len);
        assert_eq!(left, if folds { 1 } else { edits.len() }, "{way}: the steps the call left to undo: {summary}");
        // How many of the edits still stand after each command.
        let undone = (0..left).rev().map(|standing| ("edit.undo", standing));
        for (command, standing) in undone.chain((1..=left).map(|standing| ("edit.redo", standing))) {
            query(&mut app, command, &json!({}))?;
            let standing = if folds { standing * edits.len() } else { standing };
            let at = format!("{way}, {command}, edits standing: {standing}");
            let summary = query(&mut app, "project.summary", &json!({}))?;
            assert_eq!(held(&summary, "dirty"), &json!(standing > 0), "{at}: the project as it was opened is the saved one");
            look(&mut app, standing, &at)?;
        }
    }
    Ok(())
}

/// The ids of the items `footage.missing` lists, and of those `project.summary` says are missing.
fn told_missing(app: &mut EffectCraftApp) -> Result<[Vec<Value>; 2], String> {
    let (listed, summary) = (query(app, "footage.missing", &json!({}))?, query(app, "project.summary", &json!({}))?);
    let rows = |answer: &Value, key: &str| held(answer, key).as_array().cloned().unwrap_or_default();
    let listed = rows(&listed, "missing").iter().map(|row| held(row, "item").clone()).collect();
    let said = rows(&summary, "items").iter().filter(|row| held(row, "missing") == &json!(true)).map(|row| held(row, "id").clone()).collect();
    Ok([listed, said])
}

/// A call that opens a moved project and goes on to edit it leaves states to undo to that are the project as its
/// edits found it. Each names the media where the opening found them, as the project the call left open does.
#[test]
fn an_undo_after_an_opening_keeps_the_media_the_opening_found() -> Result<(), String> {
    let moved = moved_having_lost(&[])?;
    undone_and_redone(&moved, &[a_composition("First"), a_composition("Second")], |app, _, at| {
        all_found(app, &moved, at)?;
        assert_eq!(told_missing(app)?, [Vec::<Value>::new(), Vec::new()], "{at}: no medium is missing");
        Ok(())
    })
}

/// A medium that is gone is gone from each of those states, and `project.summary` says so in each, as
/// `footage.missing`, which asks the disk itself, does.
#[test]
fn a_medium_that_is_gone_is_told_in_every_state_an_opening_call_left() -> Result<(), String> {
    let moved = moved_having_lost(&[GONE])?;
    undone_and_redone(&moved, &[a_composition("First"), a_composition("Second")], |app, _, at| {
        let summary = all_found(app, &moved, at)?;
        gone(app, &moved, &summary, GONE, at)?;
        let [listed, said] = told_missing(app)?;
        assert_eq!((listed.len(), said), (1, listed), "{at}: the one item the summary and the list say is missing");
        Ok(())
    })
}

/// A medium the call's edits took out of the project they left, given another file or deleted, is in the states
/// before them alone. It is found there too, or told as missing, once an undo brings it back.
#[test]
fn a_medium_an_opening_call_took_out_is_looked_for_in_the_states_that_hold_it() -> Result<(), String> {
    let moved = a_moved_project()?;
    let mut reads = moved.app()?;
    query(&mut reads, "file.open", &json!({"path": moved.project()}))?;
    let summary = query(&mut reads, "project.summary", &json!({}))?;
    let mut item = |medium: &str| medium_of(&mut reads, &summary, medium).map(|(row, _)| held(&row, "id").clone());
    let (clip, taken_out) = (item(FOUND)?, [item(STAGED)?, item(GONE)?]);
    // Another's file stands where the container's media were, where the app may read nothing: it is neither taken
    // for a medium nor told of.
    for medium in [FOUND, STAGED, GONE] {
        let former = moved.named.get(medium).ok_or("the project names its media")?;
        std::fs::create_dir_all(former.parent().ok_or("a medium lies in a folder")?).map_err(|error| format!("the former folder: {error}"))?;
        std::fs::write(former, b"another's").map_err(|error| format!("another's file: {error}"))?;
    }
    let another = moved.new.join("stock").join(NEIGHBOURS);
    let edits = [step("file.replaceFootage", &json!({"item": clip, "path": another})), step("project.delete", &json!({"items": taken_out}))];
    undone_and_redone(&moved, &edits, |app, standing, at| {
        let summary = query(app, "project.summary", &json!({}))?;
        match standing {
            0 => media_checked(app, &moved, at),
            1 => {
                found(app, &moved, &summary, STAGED, at)?;
                gone(app, &moved, &summary, GONE, at)
            }
            _ => found(app, &moved, &summary, BUNDLED, at),
        }
    })
}

/// If a call relinks the medium its opening moved, onto a file no root moves, the relink stands on both sides
/// of an undo: the state before it names the medium where the opening found it, and redone the relinked medium
/// is the project's again.
#[test]
fn a_relink_a_call_makes_after_its_opening_stands_on_both_sides_of_an_undo() -> Result<(), String> {
    let moved = moved_having_lost(&[])?;
    let plate = moved.new.join("elsewhere").join("plate.png");
    std::fs::create_dir_all(plate.parent().expect("the plate's folder")).map_err(|error| format!("the plate's folder: {error}"))?;
    std::fs::write(&plate, b"a plate").map_err(|error| format!("the plate: {error}"))?;
    let mut reads = moved.app()?;
    query(&mut reads, "file.open", &json!({"path": moved.project()}))?;
    let summary = query(&mut reads, "project.summary", &json!({}))?;
    let clip = held(&medium_of(&mut reads, &summary, FOUND)?.0, "id").clone();
    drop(reads);
    undone_and_redone(&moved, &[step("footage.relink", &json!({"item": clip, "path": plate.display().to_string()}))], |app, standing, at| {
        let summary = query(app, "project.summary", &json!({}))?;
        match standing {
            0 => found(app, &moved, &summary, FOUND, at),
            _ => {
                let answer = query(app, "item.metadata", &json!({"item": clip}))?;
                let clip = held(&answer, "item");
                let named = Path::new(held(clip, "path").as_str().unwrap_or_default());
                assert_eq!(resolved(named)?, resolved(&plate)?, "{at}: the state that holds the relink names its plate");
                Ok(())
            }
        }
    })
}

/// The history a call left is the one it saw: each state keeps the id the call read for it, and its place, on the
/// line or on a branch that grew from a state before the last, so a jump to that id reaches it, with its media
/// found; and the state the call saved is the saved one.
#[test]
fn the_states_an_opening_call_left_keep_their_ids_their_branches_and_the_saved_one() -> Result<(), String> {
    let moved = moved_having_lost(&[])?;
    let mut app = moved.app()?;
    let none = json!({});
    let after = [a_composition("Saved"), step("file.save", &none), a_composition("Undone"), step("edit.undo", &none), a_composition("Last")];
    let steps: Vec<Value> = std::iter::once(opening(&moved.project())).chain(after).chain([step("edit.history.list", &none)]).collect();
    let answers = call(&mut app, "run", &json!({"steps": steps}))?;
    let read = answers.as_array().and_then(|answers| answers.last()).map(|last| held(last, "result")).ok_or("the run answers the history")?;
    assert_eq!(&query(&mut app, "edit.history.list", &none)?, read, "the history after the call, and as the call read it");
    let states: Vec<(&Value, bool)> =
        held(read, "states").as_array().into_iter().flatten().map(|state| (held(state, "id"), held(state, "line") == &json!(true))).collect();
    assert_eq!(
        states.iter().map(|(_, line)| *line).collect::<Vec<_>>(),
        [true, true, true, false],
        "the opened, the saved and the last state, and the undone one on a branch: {read}"
    );
    for (nth, (id, _)) in states.into_iter().enumerate() {
        query(&mut app, "edit.history.goto", &json!({"id": id}))?;
        let at = format!("the state {nth} of the history");
        let summary = all_found(&mut app, &moved, &at)?;
        assert_eq!(held(&summary, "dirty"), &json!(nth != 1), "{at}: the state the call saved is the saved one");
    }
    Ok(())
}

/// EffectCraft's journal of the commands it ran holds ten thousand and drops its oldest thousand past that
/// (`crates/engine/src/session/dispatch.rs`:60-63 at the pin), so a batch can open a project and run enough
/// after it that no entry of the opening is left. The project it leaves open is one it opened all the same.
#[test]
fn an_opening_its_batch_pushed_out_of_the_engines_journal_is_checked() -> Result<(), String> {
    let moved = a_moved_project()?;
    let mut app = moved.app()?;
    let after = json!({"command": "time.set", "params": {"time": 0}});
    let steps: Vec<Value> = std::iter::once(opening(&moved.project())).chain(std::iter::repeat_n(after, 10_001)).collect();
    query(&mut app, "engine.batch", &json!({"steps": steps}))?;
    let journal = query(&mut app, "journal.export", &json!({}))?;
    let ran = held(&journal, "script").as_str().unwrap_or_default();
    assert!(ran.contains("time.set") && !ran.contains("file.open"), "the journal holds what came after the opening alone");
    opened_and_checked(&mut app, &moved, "a batch longer than the journal")
}

/// A project its call saved to another file, or read again, after opening it is one the call opened all the same,
/// and is the app's next call's to read: it is checked beside the file the session stands at.
#[test]
fn an_opening_saved_elsewhere_or_read_again_in_its_call_is_checked() -> Result<(), String> {
    let calls: [(&str, Door); 5] = [
        ("a revert after the opening", |app, path| call(app, "run", &json!({"steps": [opening(path), {"command": "file.revert"}]}))),
        ("a save as after the opening", |app, path| {
            let elsewhere = path.with_file_name("copy.ecproj");
            call(app, "run", &json!({"steps": [opening(path), {"command": "file.saveAs", "params": {"path": elsewhere}}]}))
        }),
        ("a save to a path in the opening's batch", |app, path| {
            let elsewhere = path.with_file_name("other.ecproj");
            query(app, "engine.batch", &json!({"steps": [opening(path), {"command": "file.save", "params": {"path": elsewhere}}]}))
        }),
        ("an increment and save after the opening", |app, path| {
            mcp_line(app, "command_batch", &json!({"steps": [opening(path), {"command": "file.incrementAndSave"}]}))
        }),
        ("a save to its own path after a batch that began another project was rolled back", |app, path| {
            let rolled_back = json!({"steps": [{"command": "file.newProject"}, a_layer_for_no_composition()]});
            let rolled_back = json!({"command": "engine.batch", "params": rolled_back, "expect_error": "rolled back"});
            replayed(app, &[json!({"start": {"project": path}}), rolled_back, json!({"command": "file.saveAs", "params": {"path": path}})])
        }),
    ];
    for (door, opens) in calls {
        let moved = a_moved_project()?;
        let mut app = moved.app()?;
        opens(&mut app, &moved.project()).map_err(|error| format!("{door}: {error}"))?;
        opened_and_checked(&mut app, &moved, door)?;
    }
    let moved = a_moved_project()?;
    let mut app = moved.app()?;
    call(&mut app, "open", &json!({"path": moved.project()}))?;
    query(&mut app, "file.revert", &json!({}))?;
    assert_eq!(finished_checks(&mut app)?, ["done", "done"], "a revert in a call of its own checks what it read");
    let summary = query(&mut app, "project.summary", &json!({}))?;
    found(&mut app, &moved, &summary, STAGED, "a revert in a call of its own")
}

/// An import of the one medium a project names, by the path the project's file gave, leaves the item that file
/// marks missing marked so. The project is one the call opened all the same, whether the import is a command of
/// its own or a step of the opening's batch, so that item answers present once its medium is back.
#[test]
fn an_opening_whose_only_medium_its_call_imports_again_is_checked() -> Result<(), String> {
    let scratch = scratch::Scratch::new().map_err(|error| format!("a scratch container: {error}"))?;
    let (clip, project) = (scratch.path().join(FOUND), scratch.path().join("one.ecproj"));
    let put = || std::fs::write(&clip, PIXEL).map_err(|error| format!("the medium: {error}"));
    let mut saves = scratch.app().map_err(|error| format!("an app: {error}"))?;
    put()?;
    query(&mut saves, "file.import", &json!({"paths": [clip]}))?;
    query(&mut saves, "file.saveAs", &json!({"path": project}))?;
    std::fs::remove_file(&clip).map_err(|error| format!("the medium goes: {error}"))?;
    call(&mut saves, "open", &json!({"path": project}))?;
    query(&mut saves, "file.save", &json!({}))?;
    put()?;
    let steps = json!({"steps": [opening(&project), {"command": "file.import", "params": {"paths": [clip]}}]});
    for method in ["run", "engine.batch"] {
        let mut app = scratch.app().map_err(|error| format!("an app: {error}"))?;
        let opened = if method == "run" { call(&mut app, method, &steps) } else { query(&mut app, method, &steps) };
        opened?;
        assert_eq!(finished_checks(&mut app)?, ["done"], "{method}: exactly one finished footage check");
        let summary = query(&mut app, "project.summary", &json!({}))?;
        let missing: Vec<&Value> = held(&summary, "items").as_array().into_iter().flatten().map(|item| held(item, "missing")).collect();
        assert_eq!(missing, [&json!(false), &json!(false)], "{method}: the project's item and the import's are present: {summary}");
    }
    Ok(())
}

/// A project the call began is checked as one it opened, saved since or not: one begun from the project the
/// settings name as the template of new ones, and one a saved project was imported into, name the media of that
/// project where it was made. The moved project is each one's here, so each names those that came along where
/// they lie now, and says which are gone.
#[test]
fn a_project_the_call_began_is_checked_as_one_it_opened() -> Result<(), String> {
    // Each with whether the settings have new projects begin on the moved one.
    let begun: [(&str, bool, Door); 4] = [
        ("the table's `new`", true, |app, _| call(app, "new", &json!({}))),
        ("a new project, in place of the one opened", true, |app, path| call(app, "run", &json!({"steps": [opening(path), {"command": "file.newProject"}]}))),
        ("a new project the moved one is imported into", false, |app, path| {
            call(app, "run", &json!({"steps": [{"command": "file.newProject"}, importing(path)]}))
        }),
        ("one saved in the batch that began it", false, |app, path| {
            let save = json!({"command": "file.saveAs", "params": {"path": path.with_file_name("begun.ecproj")}});
            query(app, "engine.batch", &json!({"steps": [{"command": "file.newProject"}, importing(path), save]}))
        }),
    ];
    for (door, from_template, begins) in begun {
        let moved = a_moved_project()?;
        let mut app = moved.app()?;
        query(&mut app, "prefs.set", &json!({"values": {"project.useTemplate": from_template, "project.templatePath": moved.project()}}))?;
        begins(&mut app, &moved.project()).map_err(|error| format!("{door}: {error}"))?;
        assert_eq!(finished_checks(&mut app)?, ["done"], "{door}: exactly one finished footage check");
        media_checked(&mut app, &moved, door)?;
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
/// (`crates/engine/src/cmd/batch.rs`:102-109 at the pin). The project open does not stand at the file the
/// session is left at, so the call runs no check, and the restored project's media are not looked for in
/// the other project's folder.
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
/// rolled back is reported ok. The session tells what the report hides: it stands at the other project's
/// file, with the project the replay opened first, which is not checked there.
#[test]
fn a_replay_line_whose_report_hides_a_rolled_back_opening_runs_no_check() -> Result<(), String> {
    let moved = a_moved_project()?;
    let neighbour = a_neighbour(&moved)?;
    let mut app = moved.app()?;
    let batch = json!({"steps": [opening(&neighbour), a_layer_for_no_composition()]});
    let report =
        replayed(&mut app, &[json!({"start": {"project": moved.project()}}), json!({"command": "engine.batch", "params": batch, "expect_error": true})])?;
    assert_eq!(held(&report, "ok"), &json!(true), "the replay reports every line ok: {report}");
    answered_unchecked(&mut app, &moved, "the replay whose line expected its batch to fail")
}
