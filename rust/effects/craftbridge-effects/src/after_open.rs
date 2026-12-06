//! The after-open step: EffectCraft's own footage check, run inline after a call replaced the
//! project and before that call answers (AD25).
//!
//! A project names each of its media by a full path, and an app's folder for its own files moves:
//! iOS builds a new path for the app's container at every update of the app, and Android documents
//! the path an app's files live at as one that can change once the app moves to adopted storage.
//! So a project opened after such a move names its media where they no longer lie, and every one of
//! them would show missing until something looked at the disk again. EffectCraft's answer is
//! `footage_check::start` (`crates/engine/src/footage/footage_check.rs`:32 at the pin): it looks at
//! the disk for every source the project names, finds again what has come to lie under the folder
//! of the file the session stands at (:41), by the tail of the path it saved, and marks as missing
//! what it cannot find; writing its findings is no undo step and leaves a clean project clean,
//! because what changed is the disk and not the document (:104-146). The desktop asks the engine to
//! start the check at every opening through `Session::check_footage_on_open`
//! (`crates/engine/src/cmd/file.rs`:80-82), which starts it as a background job that the desktop's
//! event loop then polls; a session with no event loop, which is what a phone holds, would leave
//! such a job standing with nobody to wait for it, so the plugin's session leaves the flag off, as
//! the engine's own default has it (`crates/engine/src/lib.rs`:263,:397). The check is no
//! background job here: the plugin waits for it, and `wait` runs it to its end and applies it
//! before it returns (`crates/engine/src/background/jobs.rs`:116-156), so that it is finished when
//! the call that opened the project is answered. The reading is the session's own, confinement
//! included: a file outside the roots the session reads is a file it cannot find — and an opening
//! probes each medium from that medium's own file alone, through the same services
//! ([`OwnFileProbes`]), because the engine's own probe of some kinds reads further than the medium;
//! a medium whose probe would read beyond its own file is left unprobed at an opening, for the
//! app's own waited `footage.check`, run by EffectCraft itself, to probe whole.
//!
//! The check searches the folder of the file the session stands at, so it may run only for a
//! project that was opened from that file within the call, and nowhere else: searching another
//! project's folder would relink this project's media onto that project's files. The engine itself
//! does not keep the two together: a failing atomic `engine.batch` restores the project it found but
//! leaves the session's file, and the count of replacements, where an opening among its steps put
//! them (`crates/engine/src/cmd/batch.rs`:102-108); a save gives the open project another file; and
//! commands other than an opening replace the project too, while the engine marks none of them as
//! such. What does hold is that a replacement either reads the project from a file and gives the
//! session that very file in the same step, as `file::open` does (`crates/engine/src/cmd/file.rs`:55),
//! or gives the session no file (AD25 lists them): a call of one command left the session at the
//! file its project was read from, if any. A call of several is read by [`Openings`], the call's own
//! account of the openings it ran, which each door keeps from what the call ran and how each of its
//! commands ended as its route answers it, and [`Openings::check`] runs the check only when that
//! account shows the project open now came from the latest of those openings that stands, at the
//! file the session stands at: either that opening was the last command the call ran, so nothing
//! after it can have replaced the project or moved it, or the engine's count of replacements moved
//! by exactly the openings the account holds, so no other command replaced it.

use effectcraft_automation::Backend;
use effectcraft_engine::project::Footage;
use effectcraft_engine::{Importer, Services};
use serde_json::Value;
use std::sync::Arc;

/// The command that runs other commands as its steps, whose answer says which of them stood.
const BATCH: &str = "engine.batch";
/// The command that gives the session the file it opens: `file::open` stores the path it was given
/// as the session's file, byte for byte, and it fails only before it replaces the project, the
/// check on opening being off in the plugin's session (`crates/engine/src/cmd/file.rs`:43-84).
const OPEN: &str = "file.open";

/// What a call shows of the opening that produced the project it leaves open.
enum Opened {
    /// No opening of this call is known to have produced it.
    Nothing,
    /// The call was one command, or one tool call, that the engine ran on its own and nothing else
    /// ran after: whatever replaced the project was that call, and it left the session's file
    /// where the session stands.
    Alone,
    /// The latest replacement of the call known to stand was an opening of `file`, and `last` while
    /// no command of the call has run after it.
    File { file: String, last: bool },
}

/// How one command of a call ended, as the route that ran it answers it.
pub(crate) enum Outcome {
    /// It ran to its end.
    Answered,
    /// It failed, or the route's answer does not show that it ran to its end: either way nothing of
    /// it is counted, so a replacement it did make leaves the engine's count past the call's account,
    /// and the call unchecked unless a later opening was the last command it ran. For an
    /// `engine.batch`, `at` is the step its failure names, the first that failed, when the failure's
    /// words name one.
    Failed { at: Option<usize> },
}

impl Outcome {
    /// A command that failed, in the engine's words where the route keeps them. A failing
    /// `engine.batch` names the step that failed first, `step N (command): …`, which is the one
    /// account the engine gives of which of its steps ran (`crates/engine/src/cmd/batch.rs`:64-65,
    /// :114): those before it.
    pub(crate) fn failed(words: Option<&str>) -> Outcome {
        let at = words.and_then(|words| words.strip_prefix("step ")).and_then(|rest| rest.split_once(' ')).and_then(|(number, _)| number.parse().ok());
        Outcome::Failed { at }
    }

    /// How a command a door handed the engine ended, from the engine's own answer to it.
    pub(crate) fn of<T, E: std::fmt::Display>(answered: &std::result::Result<T, E>) -> Outcome {
        match answered {
            Ok(_) => Outcome::Answered,
            Err(error) => Outcome::failed(Some(&error.to_string())),
        }
    }
}

/// One call's account of the openings it ran, kept by the door the call passes, with the engine's
/// count of replacements as it stood before the call.
pub(crate) struct Openings {
    before: Option<u64>,
    /// The replacements of the project the call is known to have made: each opening that ran to its
    /// end, a step an atomic batch then rolled back included, since the count it moved stays moved.
    counted: u64,
    opened: Opened,
}

impl Openings {
    /// Before the call reaches the session: the engine's own count of this session's replacements,
    /// `script_ui.project_epoch`, which every replacement moves by one
    /// (`crates/engine/src/session/edit.rs`:224) and every read of the document's state answers as
    /// `projectEpoch` ([`crate::session::with_project_identity`]). A backend that holds no session
    /// has no project to replace and counts nothing.
    pub(crate) fn new(backend: &mut Backend) -> Openings {
        Openings { before: backend.session().map(|session| session.script_ui.project_epoch), counted: 0, opened: Opened::Nothing }
    }

    /// The call was one tool call that runs no list of commands. The one such tool that replaces
    /// the project, `open_project`, runs one opening and then only reads
    /// (`crates/automation/src/tools.rs`:515-526), and no other tool both replaces the project and
    /// gives it another file, so whatever moved the count left the session where it stands.
    pub(crate) fn alone(&mut self) {
        self.opened = Opened::Alone;
    }

    /// The call was the one command `command`, which the engine ran on its own and which ended as
    /// `outcome`. An `engine.batch` runs commands of its own and is read step by step
    /// ([`Openings::ran`]); any other command is the call's one command, and nothing undoes a
    /// command that is no batch, so it is [`Openings::alone`].
    pub(crate) fn one(&mut self, command: &str, params: &Value, outcome: Outcome) {
        if command == BATCH {
            self.ran(command, params, outcome);
        } else {
            self.alone();
        }
    }

    /// One command of a call that runs several, in the order they ran, with how it ended. A
    /// `file.open` that ran to its end replaced the project with the file its parameters name; any
    /// other command that ran, or ran and failed, ran after the call's latest opening. An
    /// `engine.batch` is read by its own answer: every step ran and stood when it answered; when it
    /// failed, the steps before the one its failure names ran and the rest never did (:76-86), and
    /// those that ran stand unless the batch was atomic, which restores the project it found
    /// (:102-108), so the opening before it still produced the project open. A batch never runs a
    /// batch among its steps (:14, :82), so its steps are read as commands of their own.
    pub(crate) fn ran(&mut self, command: &str, params: &Value, outcome: Outcome) {
        if command != BATCH {
            match outcome {
                Outcome::Answered if command == OPEN => self.replaced(params.get("path").and_then(Value::as_str)),
                _ => self.followed(),
            }
            return;
        }
        // The engine reads `atomic` as true unless it is the boolean false (:69).
        let atomic = params.get("atomic").and_then(Value::as_bool) != Some(false);
        let (ran, stood) = match outcome {
            Outcome::Answered => (usize::MAX, true),
            Outcome::Failed { at: Some(failing) } => (failing.saturating_sub(1), !atomic),
            Outcome::Failed { at: None } => (0, false),
        };
        for (command, params) in steps_of(params).take(ran) {
            match (stood, command == OPEN) {
                (true, true) => self.replaced(params.get("path").and_then(Value::as_str)),
                (true, false) => self.followed(),
                (false, true) => self.counted += 1,
                (false, false) => {}
            }
        }
        // A failed batch ran at least its failing step after those, and an atomic one then put
        // back the project it found.
        if !matches!(outcome, Outcome::Answered) {
            self.followed();
        }
    }

    /// A replacement of the project the call made and that stands: an opening of `file`, or, with
    /// no file, one that leaves the project no opening of the call's own, such as a replay's start
    /// of a new project.
    pub(crate) fn replaced(&mut self, file: Option<&str>) {
        self.counted += 1;
        self.opened = file.map_or(Opened::Nothing, |file| Opened::File { file: file.to_string(), last: true });
    }

    /// A command of the call ran after its latest opening, which is then no longer the last.
    fn followed(&mut self) {
        if let Opened::File { last, .. } = &mut self.opened {
            *last = false;
        }
    }

    /// The step, once the call has answered: run EffectCraft's footage check over the whole
    /// project, waiting for it, when the project open now came from the call's own opening of the
    /// file the session stands at — the call alone replaced it, or the latest replacement it
    /// counted that stands opened the session's file, the two compared as the strings the engine
    /// stores, with no lookup on the disk, and either nothing ran after that opening or the
    /// engine's count moved by exactly the replacements the call counted. Nothing runs otherwise.
    /// The check's own ending is not the call's: the call answers its command, and a check that
    /// failed is a record of the job log that says so, its findings unwritten.
    pub(crate) fn check(self, backend: &mut Backend) {
        let (Some(session), Some(before)) = (backend.session(), self.before) else { return };
        let moved = session.script_ui.project_epoch.wrapping_sub(before);
        let stands = match &self.opened {
            Opened::Alone => moved != 0,
            Opened::File { file, last } => session.path.as_deref() == Some(file.as_str()) && (*last || moved == self.counted),
            Opened::Nothing => false,
        };
        if stands {
            // The check probes every present medium saved without a size — which is every 3D
            // model, always saved without one — and the engine's own probe of a model reads the
            // files the model names beside its own straight off the disk, past the confinement the
            // session's services carry (`crates/media/src/probe.rs`:40,:47 at the pin). So the
            // check runs with the session's probe lent out to [`OwnFileProbes`], which reads each
            // medium only from its own file and asks nothing a medium names beside it, and the
            // session's own probe is back before this returns: the waited check runs to its end on
            // this thread (`crates/engine/src/background/jobs.rs`:116-156), so the swap stands for
            // nothing else. A medium whose side file the opening could not ask for is then left as
            // the project saved it, exactly as the check leaves every medium its probe cannot
            // read; the app's own waited `footage.check`, EffectCraft's own command, is what
            // probes such media whole, and the guides say so.
            let own = session.importer.clone();
            let lent = own.clone().map(|inner| Arc::new(OwnFileProbes { inner, services: session.services.clone() }) as Arc<dyn Importer>);
            session.importer = lent;
            let answer = effectcraft_engine::footage_check::start(session, None, true);
            session.importer = own;
            let _ = answer;
        }
    }
}

/// The session's probe, held to one file: the medium's own. Everything the engine's probe of a
/// medium reads besides that medium's own file is read by its probe of a 3D model, which takes a
/// reader for the files the model names — buffers, materials, textures — and at the pin that
/// reader opens them straight off the disk, past the session's services and their confinement
/// (`crates/media/src/probe.rs`:39-41,:47-54): the confinement gates the engine's `Services`, and
/// a media crate that never calls one never meets it. So this asks the session's own services for
/// the one file the medium is — refused exactly where the confinement refuses, as every other
/// read of the session's is — and probes it from the bytes it gets back, which is how EffectCraft
/// probes a model it holds in memory: with no side files at all
/// (`crates/media/src/probe.rs`:112-114 at the pin, whose model probe is handed `&|_| None`). A
/// model that names a file beside its own then finds none, fails to probe, and the check leaves it
/// as saved, as it leaves every medium it cannot read: an opening keeps its reading inside the
/// roots the session is given, and the app's own waited check, run by EffectCraft itself, is what
/// reaches a model's side files, whether they lie inside those roots or outside them. The kinds
/// turned aside are the ones EffectCraft's own probe routes to its model probe, read at the pin:
/// the media crate's public `MODEL_EXTENSIONS` (`crates/media/src/lib.rs`:74), matched as its own
/// probe matches an extension — the last dotted part of the name, lower-cased
/// (`crates/media/src/lib.rs`:125-128) — with no list of this crate's keeping.
struct OwnFileProbes {
    /// The probe the session came with, asked for every medium that is one file and reads as one.
    inner: Arc<dyn Importer>,
    /// The session's own services: the one way this opening may read a file at all.
    services: Arc<dyn Services>,
}

impl OwnFileProbes {
    /// Whether EffectCraft's probe of this file reads files beside it: the media crate routes
    /// exactly these extensions to the model probe that takes a side-file reader.
    fn names_side_files(path: &str) -> bool {
        let named = std::path::Path::new(path).extension().and_then(std::ffi::OsStr::to_str).unwrap_or("").to_ascii_lowercase();
        effectcraft_media::MODEL_EXTENSIONS.contains(&named.as_str())
    }
}

impl Importer for OwnFileProbes {
    fn probe(&self, path: &str) -> std::result::Result<Footage, String> {
        if !Self::names_side_files(path) {
            return self.inner.probe(path);
        }
        let bytes = self.services.read_file(path).map_err(|error| format!("{path}: {error}"))?;
        effectcraft_media::probe_bytes(path, bytes.into()).map_err(|error| error.to_string())
    }
}

/// The steps of an `engine.batch`, each as the batch reads it: its `command`, else its `id`, with its
/// `params` (`crates/engine/src/cmd/batch.rs`:76-86); a step that names no command fails the batch
/// there and is never run.
fn steps_of(params: &Value) -> impl Iterator<Item = (&str, &Value)> {
    params.get("steps").and_then(Value::as_array).into_iter().flatten().map_while(|step| {
        let command = step.get("command").or_else(|| step.get("id")).and_then(Value::as_str)?;
        Some((command, step.get("params").unwrap_or(&Value::Null)))
    })
}
