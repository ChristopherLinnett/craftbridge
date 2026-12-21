//! The footage check an opening runs before its call answers (AD25).
//!
//! A project names each of its media by a whole path, and the folder an app keeps its files in moves:
//! iOS gives the container a new path when the app is updated, and Android documents the data path of
//! an app moved to adopted storage as one that may change. EffectCraft's own footage check finds a
//! medium again at the same place under the project's folder once the project has moved, and marks
//! every other medium it cannot find missing, with no undo step and a saved project kept clean
//! (`crates/engine/src/footage/footage_check.rs`:30-151 at the pin). The engine starts it after an
//! opening only when the session asks, and then in the background (`crates/engine/src/cmd/file.rs`:78-82),
//! where its findings are written only when something polls the session's jobs: on a phone the engine's
//! tick, after the call has answered (AD27). A read after the call must see them, so the session leaves
//! that switch off, and every door that can open a project runs
//! [`after_call`] once its call has run: `open` and `new`, `exec`, `run`, `replay` and each tool call
//! of `mcp`.
//!
//! The rule reads the call's own commands, in the order it ran them, and whether the call succeeded,
//! and nothing else: nothing is kept from one call to the next, and a failed call runs no check.

use effectcraft_automation::Backend;
use effectcraft_engine::footage_check;
use serde_json::Value;

use crate::methods::reached;

/// The command that opens the project at `path`, the one the MCP tool `open_project` runs for a path.
pub(crate) const OPEN: &str = "file.open";

/// The commands that open a file into the session: the project is read from the file, and the session
/// stands at it (`crates/engine/src/cmd/file.rs`:43-84; `file.openRecent` opens through the same
/// function, `crates/engine/src/cmd/settings.rs`:226-232).
const OPENINGS: [&str; 2] = [OPEN, "file.openRecent"];

/// Every other command a confined session runs that replaces the project, each through
/// `Session::replace_project`: a new project, the demo, a revert, closing the project, a project made
/// from a template, and a tutorial step whose Show me opens the demo (`crates/engine/src/cmd/file.rs`:15-41,
/// :122-125, `crates/engine/src/cmd/file_more.rs`:98-101, `crates/engine/src/home/templates.rs`:818-841,
/// `crates/engine/src/home/learn.rs`:148-156, :422-431). A revert reads the session's own file again, but
/// it is a command of its own, which the rule does not count as an opening. The registry marks no
/// command as one that replaces the project (`crates/engine/src/cmd.rs`:106-121), so they are named
/// here. The shutdown scripts replace it too (`crates/engine/src/cmd/scripts.rs`:429-433), but the
/// confinement refuses every command that runs a script, so no call that succeeds runs them.
const REPLACEMENTS: [&str; 6] = ["file.newProject", "file.openDemoProject", "file.revert", "file.closeProject", "templates.create", "learn.step"];

/// Whether a command saves the project to a file the session may not have stood at, and so stands the
/// session at that file: a save as, an increment and save, and a save given a `path`, which is read as
/// another file whatever it names, since the rule compares no paths (`crates/engine/src/cmd/file.rs`:95-120).
fn saves_elsewhere(command: &str, params: &Value) -> bool {
    matches!(command, "file.saveAs" | "file.incrementAndSave") || (command == "file.save" && params.get("path").and_then(Value::as_str).is_some())
}

/// Whether the last of `commands` that replaced the project is an opening, and none after it saved the
/// project to another file: so the project the call leaves open is the one its latest opening read,
/// and the session stands at the file it was read from. A batch is read by its steps, in the order the
/// engine runs them ([`reached`]).
fn opened<'a>(commands: impl IntoIterator<Item = (&'a str, &'a Value)>) -> bool {
    commands.into_iter().flat_map(|(command, params)| reached(command, params)).fold(false, |opened, (command, params)| {
        if OPENINGS.contains(&command) {
            true
        } else if REPLACEMENTS.contains(&command) || saves_elsewhere(command, params) {
            false
        } else {
            opened
        }
    })
}

/// The rule every door runs once its call has run, given the commands the call ran, in order: when the
/// call succeeded and [`opened`] reads them as leaving open the project its latest opening read,
/// EffectCraft's footage check runs over the whole project and is waited for, so its findings are
/// written before the call answers. The call answers its own answer whatever the check found: how the
/// check ended, done or failed, is written into the session's job log (`crates/engine/src/background/jobs.rs`:116-192),
/// where `jobs.list` reads it, and a project that names no media is checked without a record.
pub(crate) fn after_call(backend: &mut Backend, succeeded: bool, commands: &[(impl AsRef<str>, Value)]) {
    if succeeded
        && opened(commands.iter().map(|(command, params)| (command.as_ref(), params)))
        && let Some(session) = backend.session()
    {
        let _ended = footage_check::start(session, None, true);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn reads(commands: &[(&str, Value)]) -> bool {
        opened(commands.iter().map(|(command, params)| (*command, params)))
    }

    /// An opening counts when nothing after it replaced the project or saved it to another file: an edit
    /// and a save to the file the session stands at keep the project the opening read, and an opening
    /// after another replacement is the last replacement. A batch's steps count as the commands it runs.
    #[test]
    fn the_last_replacement_is_an_opening() {
        let path = json!({"path": "/c/p.ecproj"});
        for commands in [
            vec![("file.open", path.clone())],
            vec![("file.openRecent", json!({"index": 0}))],
            vec![("file.open", path.clone()), ("layer.newSolid", json!({}))],
            vec![("file.open", path.clone()), ("file.save", json!({}))],
            vec![("file.open", path.clone()), ("file.save", json!({"path": null}))],
            vec![("file.newProject", json!({})), ("file.open", path.clone())],
            vec![("engine.batch", json!({"steps": [{"command": "file.newProject"}, {"command": "file.open", "params": path}]}))],
            vec![("engine.batch", json!({"steps": [{"id": "file.open", "params": path}]}))],
        ] {
            assert!(reads(&commands), "{commands:?} leaves open the project its opening read");
        }
    }

    /// No opening, another replacement after the latest opening, or a save to another file after it,
    /// and the call is read as leaving open no project its own opening read.
    #[test]
    fn a_later_replacement_or_save_elsewhere_undoes_the_opening() {
        let open = ("file.open", json!({"path": "/c/p.ecproj"}));
        assert!(!reads(&[]), "a call that ran nothing opened nothing");
        assert!(!reads(&[("layer.newSolid", json!({}))]), "an edit opens nothing");
        for replacement in ["file.newProject", "file.openDemoProject", "file.revert", "file.closeProject", "templates.create", "learn.step"] {
            assert!(!reads(&[open.clone(), (replacement, json!({}))]), "{replacement} after the opening");
            assert!(!reads(&[("engine.batch", json!({"steps": [{"command": "file.open"}, {"command": replacement}]}))]), "{replacement} as a later step");
        }
        for (save, params) in
            [("file.saveAs", json!({"path": "/c/q.ecproj"})), ("file.incrementAndSave", json!({})), ("file.save", json!({"path": "/c/p.ecproj"}))]
        {
            assert!(!reads(&[open.clone(), (save, params.clone())]), "{save} {params} after the opening");
        }
        let nested = json!({"steps": [{"command": "engine.batch", "params": {"steps": [{"command": "file.open"}]}}]});
        assert!(!reads(&[("engine.batch", nested)]), "a batch inside a batch runs no steps");
    }
}
