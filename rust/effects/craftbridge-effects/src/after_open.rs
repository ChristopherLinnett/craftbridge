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
//! the session and hands the value to [`check_replaced`] when the call has been answered, and the
//! step runs when the two differ and nothing when they do not, which is every edit, every save,
//! every refused call and every opening that failed before it replaced anything. What the check is
//! to the answer is nothing: the call answers its command, and a check that ended without finishing
//! left its findings unwritten and a record of itself in the job log that says so.

use effectcraft_automation::Backend;

/// The project's identity before a call: the engine's own count of this session's replacements,
/// `script_ui.project_epoch`, the one value every replacement moves and the same one every read of
/// the document's state answers under `projectEpoch` ([`crate::session::with_project_identity`]).
/// A backend that holds no session has no project to have replaced and answers nothing.
pub(crate) fn identity(backend: &mut Backend) -> Option<u64> {
    backend.session().map(|session| session.script_ui.project_epoch)
}

/// The step, after the call it follows: run EffectCraft's footage check over the whole project,
/// waiting for it, when `before` names a different identity than the session counts now — the call
/// replaced the project — and run nothing when the identities are the same, or when either reading
/// found no session. The check's own ending is not the call's: the call answers its command, and a
/// check that failed is a record of the job log that says so, its findings unwritten, the project
/// as the call that opened it left it.
pub(crate) fn check_replaced(backend: &mut Backend, before: Option<u64>) {
    let Some(session) = backend.session() else { return };
    if before == Some(session.script_ui.project_epoch) {
        return;
    }
    let _ = effectcraft_engine::footage_check::start(session, None, true);
}
