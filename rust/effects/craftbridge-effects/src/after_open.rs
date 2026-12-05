//! The after-open step: EffectCraft's own footage check, run inline after a call replaced the
//! project and before that call answers (AD25).
//!
//! A project names each of its media by a full path, and an app's folder for its own files moves:
//! iOS builds a new path for the app's container at every update of the app, and Android documents
//! the path an app's files live at as one that can change once the app moves to adopted storage.
//! So a project opened after such a move names its media where they no longer lie, and every one of
//! them would show missing until something looked at the disk again. EffectCraft's answer is
//! `footage_check::start` (`crates/engine/src/footage/footage_check.rs`:32 at the pin): it looks at
//! the disk for every source the project names, finds again what has come to lie under the project's
//! own folder, by the tail of the path it saved, and marks as missing what it cannot find; writing
//! its findings is no undo step and leaves a clean project clean, because what changed is the disk
//! and not the document (`crates/engine/src/footage/footage_check.rs`:104-146). The desktop asks
//! the engine to start the check at every opening through `Session::check_footage_on_open`
//! (`crates/engine/src/cmd/file.rs`:80-82), which starts it as a background job that the desktop's
//! event loop then polls; a session with no event loop, which is what a phone holds, would leave
//! such a job standing with nobody to wait for it, so the plugin's session leaves the flag off, as
//! the engine's own default has it (`crates/engine/src/lib.rs`:263,:397). The check is no
//! background job here: the plugin waits for it, and `wait` runs it to its end and applies it
//! before it returns (`crates/engine/src/background/jobs.rs`:116-156), so that it is finished when
//! the call that opened the project is answered. The reading is the session's own, confinement
//! included: a file outside the roots the session reads is a file it cannot find, which is what the
//! phone's own layout makes of media that left with a folder the session was never given.
//!
//! A call replaced the project when the engine's own count of this session's replacements,
//! `script_ui.project_epoch`, moved while it ran: a door reads [`identity`] before the call reaches
//! the session, notes what the call was seen to run in a [`Seen`], and hands both to
//! [`check_replaced`] when the call has been answered; the step runs when the two identity readings
//! differ and the step may search the disk for this call, and runs nothing when they do not, which
//! is every edit, every save, every refused call and every opening that failed before it replaced
//! anything.
//!
//! The step searches one folder and no other: the folder of the file the session stands at is where
//! `footage_check::start` looks, so the step runs only for a call whose project still stands in the
//! folder its own opening opened it from, and never for a call whose session's file is another
//! project's or one the project only passed through. Two answers refuse the disk, and the doors tell
//! both from what they can see of the call. The first is a failed call that ran an atomic
//! `engine.batch`: its failing step restores the project, the history and the editor state, but
//! not the session's file and not the count of replacements, which stay where a step of the batch
//! opened a second project put them (`crates/engine/src/cmd/batch.rs`:72,:102-108 at the pin, which
//! restore `project`, `history` and `state` alone, while a replacement sets the file and the count
//! together with the project, `crates/engine/src/session/edit.rs`:198-249); such a call answers
//! with the restored project, and a check of it in the opened project's folder would relink the
//! restored project's missing media onto that other project's files. The second is a call whose
//! answer leaves the session's file none of the files its own openings opened: the project
//! moved on, by a save-as later in the call's own steps, and the folder the session stands at now
//! is no folder an opening of this call opened a project from. What the check is to the answer is nothing:
//! the call answers its command, and a check that ended without finishing left its findings
//! unwritten and a record of itself in the job log that says so.

use std::path::Path;

use effectcraft_automation::Backend;
use serde_json::Value;

/// The project's identity before a call: the engine's own count of this session's replacements,
/// `script_ui.project_epoch`, the one value every replacement moves and the same one every read of
/// the document's state answers under `projectEpoch` ([`crate::session::with_project_identity`]).
/// A backend that holds no session has no project to have replaced and answers nothing.
pub(crate) fn identity(backend: &mut Backend) -> Option<u64> {
    backend.session().map(|session| session.script_ui.project_epoch)
}

/// What a call was seen to run, and whether it answered a failure: what the doors [`crate::methods`],
/// [`crate::mcp`] and [`crate::replay`] can read of a call without looking into the engine while it
/// runs, and what [`check_replaced`] needs beside [`identity`] to tell a call whose project stands
/// in the folder it was opened from from one whose session's file names another project or a place
/// the project only passed through — see the module's account of the engine's own rollback.
pub(crate) struct Seen {
    /// The files named by the openings this call was seen to run, however they spelled them. An
    /// opening whose file the session no longer answers is an opening the call does not stand in.
    opens: Vec<String>,
    /// Whether the call runs an `engine.batch` whose failing step restores what the batch did: the
    /// one thing in the engine that leaves a project and a session's file parted.
    restoring: bool,
    /// Whether the call answered a failure: an error of a door's own, a tool call answered in band,
    /// and a replay script whose report names a failing line alike.
    failed: bool,
}

impl Seen {
    /// Nothing seen yet.
    pub(crate) fn new() -> Seen {
        Seen { opens: Vec::new(), restoring: false, failed: false }
    }

    /// Note one command this call runs, with the parameters it runs it with: every command the door
    /// can see, including each step of an `engine.batch` the call hands whole to the engine — which
    /// is where an opening hides that moves the project, the session's file and the count together,
    /// and where the rollback of the batch around it would leave the count and the file behind the
    /// project.
    pub(crate) fn saw(&mut self, command: &str, params: &Value) {
        match command {
            "file.open" => {
                if let Some(path) = params.get("path").and_then(Value::as_str) {
                    self.opens.push(path.to_string());
                }
            }
            "engine.batch" => {
                if params.get("atomic").and_then(Value::as_bool) != Some(false) {
                    self.restoring = true;
                }
                for step in params.get("steps").and_then(Value::as_array).into_iter().flatten() {
                    if let Some(step_command) = step.get("command").or_else(|| step.get("id")).and_then(Value::as_str) {
                        self.saw(step_command, step.get("params").unwrap_or(&Value::Null));
                    }
                }
            }
            _ => {}
        }
    }

    /// Note that the call answered a failure.
    pub(crate) fn failed(&mut self) {
        self.failed = true;
    }

    /// Whether the step may search the disk for this call, now the call has answered and the session
    /// stands at `path`: not when a failed call may have restored its own opening, and not when the
    /// session's file is none of the files this call's openings named — the project moved on within
    /// the call, by a save-as of its own, or no opening of it stands, and the folder the session
    /// stands at now is no folder this call opened a project from. An opening of a file that is not
    /// there names nothing the session can stand in, which is why a call may name more than one
    /// opening and only the file the answer stands at is asked about. A call that shows no opening
    /// the doors could read is the engine's own replacement to answer for: a new project, a revert,
    /// the recent opening, a template, and any later door of the engine's keep whatever folder the
    /// session stands at for the project's own.
    fn stands_in(&self, path: Option<&str>) -> bool {
        if self.failed && self.restoring {
            return false;
        }
        self.opens.is_empty() || self.opens.iter().any(|opened| same_file(path, opened))
    }
}

/// The step, after the call it follows: run EffectCraft's footage check over the whole project,
/// waiting for it, when `before` names a different identity than the session counts now — the call
/// replaced the project — and [`Seen::stands_in`] lets the search go; run nothing when the
/// identities are the same, when the search may not go, or when either identity reading found no
/// session. The check's own ending is not the call's: the call answers its command, and a check
/// that failed is a record of the job log that says so, its findings unwritten, the project as the
/// call that opened it left it.
pub(crate) fn check_replaced(backend: &mut Backend, before: Option<u64>, seen: &Seen) {
    let Some(session) = backend.session() else { return };
    if before == Some(session.script_ui.project_epoch) || !seen.stands_in(session.path.as_deref()) {
        return;
    }
    let _ = effectcraft_engine::footage_check::start(session, None, true);
}

/// Whether the session's file and the file an opening named are one and the same file: alike as
/// spelled, or alike to the disk through a symbolic link. No file where either cannot be read is
/// the same file as any other, and the session standing at no file at all is standing nowhere a
/// seen opening opened it from.
fn same_file(path: Option<&str>, opened: &str) -> bool {
    let Some(path) = path else { return false };
    path == opened || Path::new(path).canonicalize().is_ok_and(|path| Path::new(opened).canonicalize().is_ok_and(|opened| path == opened))
}
