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
//! included: a file outside the roots the session reads is a file it cannot find, and the session's
//! probe reads the files a 3D model names beside its own through the same services
//! ([`crate::session`]), so a check reads nothing outside the roots, whichever call runs it.
//!
//! The check searches the folder of the file the session stands at, so it may run only for a
//! project that was opened from that file within the call, and nowhere else: searching another
//! project's folder would relink this project's media onto that project's files. The engine itself
//! does not keep the two together: a failing atomic `engine.batch` restores the project it found but
//! leaves the session's file, and the count of replacements, where an opening among its steps put
//! them (`crates/engine/src/cmd/batch.rs`:102-108), and a rolled-back opening or save keeps that
//! state: where the step moved the session's file is where it stays, and what a rolled-back save
//! wrote stands on the disk, neither part of what the rollback restores — so a call that rolled
//! back one no longer knows which file its open project came from, and [`Openings::check`] runs on
//! nothing for it; a save gives the open project another file; and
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
//! by exactly the openings the account holds, so no other command replaced it. What an account
//! answers with no search for, it answers the same way for the calls after it: a check the app
//! waits for itself, at a later call, reads and relinks the open project before it answers, and it
//! has no folder of its own to search any more than the call that refused one had — so the verdict
//! of the last call that could speak for the file the session stands at passes to those calls
//! ([`STANDING`]), and the door refuses a waited check that stands where a refusal was handed,
//! answering unchecked and naming what runs it again: the recovery's save-as, which gives the
//! session the file the open document was written to ([`waited_check_refusal`]). A session whose
//! file or identity has moved since a refusal is no longer the state that refusal spoke of, and is
//! answered afresh; and a save that ran to its end gives the session the file it wrote, the very
//! file a refusal spoke of when the document's own file is the one saved over, and binds it there
//! ([`Openings::bound`]) — answered afresh, exactly as the check of every call is decided afresh
//! from the account that call kept.

use std::cell::RefCell;

use effectcraft_automation::Backend;
use effectcraft_engine::Session;
use serde_json::Value;

/// The command that runs other commands as its steps, whose answer says which of them stood.
const BATCH: &str = "engine.batch";
/// The command that gives the session the file it opens: `file::open` stores the path it was given
/// as the session's file, byte for byte, and it fails only before it replaces the project, the
/// check on opening being off in the plugin's session (`crates/engine/src/cmd/file.rs`:43-84).
const OPEN: &str = "file.open";
/// The commands that save the open project to a file: each writes that file and gives the session
/// that file (`crates/engine/src/cmd/file.rs`:95-102), whichever it saves to — `file.save` names
/// a path or takes the session's own, `file.saveAs` requires one, and `file.incrementAndSave`
/// makes a new one from the session's (:105-118).
const SAVED: [&str; 3] = ["file.save", "file.saveAs", "file.incrementAndSave"];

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
    /// Whether a step this call rolled back was an opening or a save: the call no longer knows
    /// which file its open project came from, and hands that refusal to the calls that come after
    /// it ([`STANDING`]), so no check waits for a folder none of them can name for the project.
    undid: bool,
    /// Whether the latest fact this call holds about the file the session stands at is a save that
    /// ran to its end: the call wrote the open document to that file, and the document stands at
    /// it — the same file it stood before included, which is what a save over its own project is.
    /// Like a standing opening this answers the one predicate's question, whether the open project
    /// stands at the file the session stands at, from the call's own course rather than from any
    /// further reading of the session; a rollback of an opening or a save takes it back
    /// ([`Openings::undone`]), for what a save wrote stops being the open document then.
    bound: bool,
}

impl Openings {
    /// Before the call reaches the session: the engine's own count of this session's replacements,
    /// `script_ui.project_epoch`, which every replacement moves by one
    /// (`crates/engine/src/session/edit.rs`:224) and every read of the document's state answers as
    /// `projectEpoch` ([`crate::session::with_project_identity`]). A backend that holds no session
    /// has no project to replace and counts nothing.
    pub(crate) fn new(backend: &mut Backend) -> Openings {
        Openings { before: backend.session().map(|session| session.script_ui.project_epoch), counted: 0, opened: Opened::Nothing, undid: false, bound: false }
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
            if matches!(outcome, Outcome::Answered) {
                self.saved(command);
            }
            self.alone();
        }
    }

    /// A save that ran to its end gave the open document the file it wrote ([`Openings::bound`]).
    fn saved(&mut self, command: &str) {
        if SAVED.contains(&command) {
            self.bound = true;
        }
    }

    /// One command of a call that runs several, in the order they ran, with how it ended. A
    /// `file.open` that ran to its end replaced the project with the file its parameters name; any
    /// other command that ran, or ran and failed, ran after the call's latest opening. An
    /// `engine.batch` is read by its own answer: every step ran and stood when it answered; when it
    /// failed, the steps before the one its failure names ran and the rest never did (:76-86), and
    /// those that ran stand unless the batch was atomic, which restores the project it found
    /// (:102-108), so the opening before it still produced the project open — unless a rolled-back
    /// step was itself an opening or a save, which leaves the account holding nothing sure of the
    /// project open ([`Openings::undone`]). An answer that names no failing step is read as
    /// rolling an atomic batch's listed steps back all the same, rollback being of the failure and
    /// not of the answer, and as leaving a non-atomic batch running nothing after its last opening.
    /// A batch never runs a
    /// batch among its steps (:14, :82), so its steps are read as commands of their own.
    pub(crate) fn ran(&mut self, command: &str, params: &Value, outcome: Outcome) {
        if command != BATCH {
            match outcome {
                Outcome::Answered if command == OPEN => self.replaced(params.get("path").and_then(Value::as_str)),
                outcome => {
                    if matches!(outcome, Outcome::Answered) {
                        self.saved(command);
                    }
                    self.followed();
                }
            }
            return;
        }
        // The engine reads `atomic` as true unless it is the boolean false (:69).
        let atomic = params.get("atomic").and_then(Value::as_bool) != Some(false);
        let (ran, stood) = match outcome {
            Outcome::Answered => (usize::MAX, true),
            Outcome::Failed { at: Some(failing) } => (failing.saturating_sub(1), !atomic),
            // An atomic batch's rollback follows from its failure, not from the report naming the
            // step it stopped at: whatever it ran, it put back. A failure whose words name no step
            // is read as rolling back the whole list, so no opening of such a batch stands: a
            // replay line that expected the failure met drops the naming error, its answer ok
            // (`crates/engine/src/cmd/replay.rs`:466-473), and an unnamed step is no proof the
            // steps stood. A non-atomic batch keeps what it ran, and one that names no failing
            // step ran nothing the account can count: the same safe miss any failed command leaves.
            Outcome::Failed { at: None } if atomic => (usize::MAX, false),
            Outcome::Failed { at: None } => (0, false),
        };
        for (command, params) in steps_of(params).take(ran) {
            match (stood, command == OPEN) {
                (true, true) => self.replaced(params.get("path").and_then(Value::as_str)),
                (true, false) => {
                    self.saved(command);
                    self.followed();
                }
                (false, true) => {
                    self.counted += 1;
                    self.undone(command);
                }
                (false, false) => self.undone(command),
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

    /// A step that ran and that a failing batch then rolled back. What the step did to the
    /// document the rollback put back, but what an opening or a save among them did to the file
    /// the session stands at, and what a save wrote on the disk, stay: the snapshot restored holds
    /// the project, its history and its state alone, not the session's file
    /// (`crates/engine/src/cmd/batch.rs`:70, :102-108). A call that rolled back such a step is
    /// left unable to say which file its open project came from: where it reopened the very file
    /// the call was tracking, and the count of replacements matches as well, the document the
    /// rollback restored is the one saved from before the batch, not one the reopened file
    /// produced, and the guard's two readings cannot tell that call from an honest reopening. A
    /// search under either candidate file could relink the project onto the wrong folder, so
    /// rather than model which file is the right one the account holds none, and no check runs.
    fn undone(&mut self, command: &str) {
        if command == OPEN || SAVED.contains(&command) {
            self.opened = Opened::Nothing;
            self.undid = true;
            // A save that had bound the open document to the file it wrote binds it to nothing
            // once the rollback has stood: what the rolled-back save wrote stands on the disk,
            // but the open document is an earlier one again, which is what the refusal speaks of.
            self.bound = false;
        }
    }

    /// The step, once the call has answered: when the account says its latest standing opening
    /// produced the project open at the file the session stands at ([`Openings::stands`]), run
    /// EffectCraft's footage check over the whole project, waiting for it; otherwise run nothing.
    /// A save that ran to its end answers a refusal's question about the file the same way
    /// ([`Openings::bound`]): it hands that verdict too, so the refusal the calls after it would
    /// have stood under is released — but it starts no check of its own, since a save rewrote a
    /// file the open document already lay in rather than producing a project to search for.
    /// Either verdict is the last word on that file until the session moves off it, and passes as
    /// such to the calls that come after ([`STANDING`], [`waited_check_refusal`]). The check's own
    /// ending is not the call's: the call answers its command, and a check that failed is a record
    /// of the job log that says so, its findings unwritten.
    pub(crate) fn check(self, backend: &mut Backend) {
        let (Some(session), Some(before)) = (backend.session(), self.before) else { return };
        let moved = session.script_ui.project_epoch.wrapping_sub(before);
        let stands = self.stands(session, moved);
        let verdict = stands || self.bound;
        if verdict || self.undid {
            let handed =
                Standing { session: session as *const Session as usize, epoch: session.script_ui.project_epoch, path: session.path.clone(), stands: verdict };
            STANDING.with(|last| *last.borrow_mut() = Some(handed));
        }
        if stands {
            let _ = effectcraft_engine::footage_check::start(session, None, true);
        }
    }

    /// The one predicate this account gives for the project open when the call ended: its latest
    /// opening that stands produced that project at the file the session stands at — the call alone
    /// replaced it, or the latest replacement it counted that stands opened the session's file,
    /// the two compared as the strings the engine stores, with no lookup on the disk, and either
    /// nothing ran after that opening or the engine's count moved by exactly the replacements the
    /// call counted. The call's own check runs on nothing else; and a check the app waits for at a
    /// later call is refused on the negation of this very verdict, handed on as it stands
    /// ([`STANDING`], [`waited_check_refusal`]) — no second copy of the condition is kept.
    fn stands(&self, session: &Session, moved: u64) -> bool {
        match &self.opened {
            Opened::Alone => moved != 0,
            Opened::File { file, last } => session.path.as_deref() == Some(file.as_str()) && (*last || moved == self.counted),
            Opened::Nothing => false,
        }
    }
}

/// What a call handed on about the file the session stands at: the session it speaks of, its
/// identity and its file as they stood at the handing, and whether the call's account stood the
/// open project at that file ([`Openings::stands`]). The last handing is what a check waited for
/// at a later call decides by — on a session that stands where a standing opening was refused,
/// it searches no folder — and a session that has moved its file or its identity since a
/// refusing handing is no longer the state that refusal spoke of: an opening, or a save that gave
/// the project its file, bound it to the file it stands at now, and the next check decides afresh
/// from that binding, as every call decides its own check afresh from the account it kept. A
/// session that died leaves no handing a live one can answer to alike: identity and file would
/// have to stand alike too, and the replacement that stood them handed a verdict of its own.
struct Standing {
    session: usize,
    epoch: u64,
    path: Option<String>,
    stands: bool,
}

// The handings, one per session, kept on the thread whose calls they speak of: the core moves
// each app onto its engine thread and reaches it only through its [`craftbridge_core::CraftApp`]
// calls, so one call at a time reads and writes what its own door hands — the same single file at
// a time the doors' own `&mut` borrow of a backend rests on. Threads that run no app's calls hold
// no verdict of anyone else's.
thread_local! {
    static STANDING: RefCell<Option<Standing>> = const { RefCell::new(None) };
}

/// Why the door must not run the check the app is asking to wait for: the last call that could
/// speak spoke "no" for this very session standing in this very state of it ([`STANDING`]). The
/// refusal releases when the session moves its file or its identity, or when a save that ran to
/// its end hands that the open document stands at this very file ([`Openings::bound`]) — which is
/// what the recovery does, its save-as over the project's own file included — and the door that
/// runs a refused check after that is answered by its own account, as it would have been anyway.
pub(crate) fn waited_check_refusal(backend: &mut Backend) -> Option<&'static str> {
    let session = backend.session()?;
    let (session, epoch, path) = (session as *const Session as usize, session.script_ui.project_epoch, session.path.clone());
    STANDING.with(|last| match last.borrow().as_ref() {
        Some(handed) if !handed.stands && handed.session == session && handed.epoch == epoch && handed.path == path => Some(REFUSAL),
        _ => None,
    })
}

/// What a refused waited check answers: that it searched nothing, why it searched nothing, and
/// what the app does first to make the check run.
const REFUSAL: &str = "`footage.check` searched nothing: the open project cannot be said to have come from the file the session stands at — a failing atomic call rolled back an opening or a save and left the session there — so this check has no folder of the open project's own to search, and searching the folder the session stands at would write another project's links into the open document, past any answer that rejects them; the check runs again once the session stands at the file the open document was written to — the recovery's save-as — and it searches from there";

/// The steps of an `engine.batch`, each as the batch reads it: its `command`, else its `id`, with its
/// `params` (`crates/engine/src/cmd/batch.rs`:76-86); a step that names no command fails the batch
/// there and is never run.
fn steps_of(params: &Value) -> impl Iterator<Item = (&str, &Value)> {
    params.get("steps").and_then(Value::as_array).into_iter().flatten().map_while(|step| {
        let command = step.get("command").or_else(|| step.get("id")).and_then(Value::as_str)?;
        Some((command, step.get("params").unwrap_or(&Value::Null)))
    })
}
