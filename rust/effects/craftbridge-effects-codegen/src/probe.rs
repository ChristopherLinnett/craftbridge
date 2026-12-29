//! Which composition each command of the pinned registry acts in, which commands fold their steps under
//! one `merge` key, and which keys a command reads as references, read by running each command on a
//! confined headless session. EffectCraft accepts `comp` and `merge` on every command whose params text is
//! a key list (`crates/engine/src/cmd/schema.rs`, `check_params`), and whether a command reads them, and how it
//! reads a key its params text says nothing of the type of, is decided inside the command's own code, so
//! the probe asks the command, as [`crate::refused`] asks the confinement.
//!
//! - **The session.** Two compositions made through the engine's own commands, each with two layers whose
//!   opacity is keyed: a solid at the top, and under it a text layer holding the first two effects the
//!   engine lists. The solid and its keys are selected, and the playhead stands inside both layers. The
//!   compositions differ in name, size and keys, so what a command reads or makes in one differs from what
//!   it reads or makes in the other. The *target* is made first and the *other* last, so the other is
//!   active, and the setup's last step sets the other's rotation under the key [`MERGE_KEY`].
//! - **The sends.** Each command is sent from that snapshot, each time on a session of its own: the
//!   *named* send, where `comp` names the target while the other is active; the *active* send, where
//!   the target is active and no `comp` is given; and the *control*, where the other is active and no
//!   `comp` is given. The first two alone cannot tell a command that acts in the target from one that
//!   acts in neither: an undo of the shared setup, a change outside both compositions and an answer
//!   that reads neither are equal in both, and the control is what tells them apart. All three are made
//!   [`ROUNDS`] times, and a command whose readings differ in any round from the first (a clock, the
//!   process's own memory, the machine's, a process-wide setting a send flips) is undecided, since its
//!   sends can differ for no reason of `comp`'s.
//! - **The readings.** A send is read only through public reads: the command's answer, the composition
//!   it left active when it changed which one is, `editor.state` once no composition is active, and the
//!   serialized project. With no composition active the engine keeps every composition's selection
//!   under that composition's own id, so the readings of sends that started with different compositions
//!   active are equal when the command did the same.
//! - **The rule** ([`classify`]): a command acts in the named composition when naming the target does
//!   what making it active does, and not what the control did; in the active one when naming the target
//!   does what the control did and making it active does something else; and in neither when all three
//!   sends read alike. Any other outcome is undecided, with the reason, and so is a command every send
//!   of which fails, which needs something the session lacks, and one that changed and answered
//!   nothing, once the arguments below are spent.
//! - **`merge`** ([`Fold`]): after the active send, one undo takes back that send's own step. Sent again
//!   with `merge` naming the key the setup's last step was made under, and with the arguments the
//!   command's verdict was read with, a command that folds its steps by the key folds its step into that
//!   one, and the same undo takes back the setup's step too.
//! - **The keys** ([`Taken`]): each key whose piece of the `params` text names no forms
//!   ([`crate::types::names_no_forms`]) is sent, with the first sends' arguments for the command's other
//!   keys, on the snapshot with the other composition active, as a name no item has and as every form of a
//!   reference the facade model lists ([`crate::facade::REFERENCE_FORMS`]), each written as that model
//!   says a layer reads it, naming the other's layer, then as a composition reads it, naming the target;
//!   first as a list of one reference, then as one. The command reads the key as a reference to a layer, or to a composition, when every
//!   form naming that item reads alike and the name no item has reads otherwise: a key the command reads
//!   some other way (an id alone, a name alone, a number) reads one form otherwise than another, and a key
//!   it does not read reads every form as it reads nothing. Every other key is read otherwise, with the
//!   reason, and so is every key of a command whose sends do not repeat. The key's sends are made
//!   [`ROUNDS`] times too, and a key whose readings differ in any round is undecided. The key's name
//!   decides nothing.
//! - **Background work.** A command can start work that goes on after it answers, an analysis (track,
//!   mask track, Warp Stabilizer, 3D camera, Roto Brush) or a content-aware fill, and answer what that work
//!   has done the moment it started it: `track.warpStabilizer` and `track.camera` answer their analysis's
//!   `running` and `progress` (`crates/engine/src/cmd/warp_cmds.rs`, `warp_apply`;
//!   `crates/engine/src/cmd/camera_cmds.rs`, `track_camera`). On a thread of the session's own
//!   (`crates/engine/src/analysis/job.rs`, `Job::start`'s thread) the work has or has not run its first
//!   lines by then as the machine schedules it, so the same send answers differently from run to run, and
//!   nothing the probe waits for or stops after the send changes what it has already answered. So every
//!   session the probe makes has a background worker of the probe's own ([`IdleWorker`]) as the engine's
//!   `Session::offload`: the engine hands it each such job a caller does not wait for, rather than starting
//!   a thread (`crates/engine/src/analysis/warp.rs`, `Session::start_warp`'s offload branch), and the
//!   worker never runs it, so what the send answers and leaves is settled when it returns. The one analysis
//!   the engine keeps on a thread whatever the worker, a mask tracked by face
//!   (`crates/engine/src/analysis/mask_track.rs`, `Session::start_mask_track`, which skips its offload
//!   branch for a face method), is never asked for: `track.mask` takes its method as an optional key,
//!   which [`arguments`] leaves out. A task started on a thread, whatever the worker (Scene Edit
//!   Detection's), answers only its name, and what a task left running works out reaches the session only
//!   when a later poll applies it (`crates/engine/src/background/jobs.rs`, `Session::spawn_task`'s answer
//!   for a task it does not wait for, and `Session::poll_jobs`) — and no send of the probe leaves one
//!   running: Scene Edit Detection fails at the snapshot's solid layer before spawning
//!   (`crates/engine/src/cmd/scene_detect.rs`, `run`'s refusal of a layer with no source item),
//!   `file.import` and `file.relinkFootage` fail before a task of either starts, given no path or one the
//!   confinement refuses, and `file.exportTimeline`'s task waits within its own send unless given a
//!   `background` key [`arguments`] leaves out. So the readings, and every verdict read from them, follow
//!   from the engine's answers alone.
//! - **The arguments** ([`arguments`], [`Given`]). A command's first sends give it the least its keys can
//!   name: the snapshot's first layer, the keyed property, a small `delta` and the first word of a required
//!   `enum`. A command those sends leave undecided for want of more, every send failing or none changing or
//!   answering anything, is sent again with an argument for every key its params text says it requires, of
//!   the type the text gives the key, and for each key that names what the session holds, the layer, the
//!   property, the effect, a value and a text, whether it requires it or not. A key the text leaves untyped
//!   is given a number, then, if the command still wants more, a text ([`Untyped`]), naming the first
//!   layer and then the second, until a reading wants nothing more. Its verdict and folding are read from
//!   the last sends made: one that wants more to the end is undecided with what it read given a text on
//!   the second layer, and the engine words a value of a kind it does not read, a text where it reads a
//!   number, as a key that is missing. A command whose first sends tell anything is never sent again, and
//!   every command's keys are read with the first sends' arguments, so what more arguments read never takes
//!   the place of what fewer read.
//! - **The bound.** Every send goes through the confined backend, as an app's call does, confined to no
//!   folder: a command the confinement refuses outright is never sent, and one given a path, or writing
//!   where the confinement looks it up, fails in every send. The confinement checks the writes
//!   EffectCraft lists (`crates/automation/src/confine.rs`, `WRITES`), so a command that writes where it
//!   names no path still writes there: Enable Logging opens its log in the system's temporary folder
//!   (`crates/engine/src/cmd/app_more.rs`, `enable_logging`), and a content-aware fill makes its output folder
//!   there when it runs (`crates/engine/src/cmd/content_fill.rs`, `default_dir`), which one handed to the
//!   probe's worker never does (Background work, above). So the codegen reads the registry in a
//!   child process of its own ([`contained`]), whose temporary folder lies in a run folder of its own,
//!   made in the system's temporary folder and removed as the reading ends, and whatever a command
//!   writes past the confinement goes with it, which command it is apart. A run touches nothing in the
//!   temporary folder but its own folder, and nothing is written beside the codegen. The temporary
//!   folder is the one place outside its roots a run of the probe was measured to write to.

use crate::facade::{ItemKind, REFERENCE_FORMS, Reads, ReferenceForm, Written};
use crate::model::Key;
use crate::types::KeyType;
use effectcraft_automation::Backend;
use effectcraft_engine::offload::{Inbox, Offload, WorkerRequest};
use effectcraft_engine::project::{ItemId, Project};
use effectcraft_engine::{CommandSpec, EditorState, History, Session, command_specs};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use std::ffi::OsString;
use std::os::unix::fs::DirBuilderExt;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::Arc;

/// The key that names the composition a command acts in, which EffectCraft accepts on every command
/// (`crates/engine/src/cmd/schema.rs`, `check_params`).
pub(crate) const COMP: &str = "comp";

/// The key a command folds its step under, which EffectCraft accepts on every command as it does [`COMP`].
pub(crate) const MERGE: &str = "merge";

/// The key the shared setup's last step is made under, which a send that reads its folding names.
const MERGE_KEY: &str = "probe";

/// How many times a command's three sends are made. The surface lists what the probe reads, and every
/// regeneration must write it the same, so a reading that follows the machine rather than the command
/// has to be told apart: `help.systemInfo` answers the memory the machine has free, which changes from one
/// send to the next, and in a run now and then two rounds read alike by chance, the change falling at the
/// active send in both. Each round more must fall the same way again.
const ROUNDS: usize = 4;

/// The reason given for a command whose sends read differently when sent again, of where it acts, of
/// whether it folds and of how it reads each key, and for a key whose own sends do.
const UNREPEATED: &str = "its sends read differently when sent again, so its readings show nothing of what `comp`, `merge` or any other key does";

/// The reason given for a command the confinement refuses outright.
pub(crate) const REFUSED: &str = "refused under confinement";

/// Where a command acts, as the probe reads it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) enum Verdict {
    /// In the composition `comp` names.
    Named,
    /// In the active composition, whatever `comp` names.
    Active,
    /// In neither: neither the name nor which composition is active changes what it does.
    Neither,
    /// The probe cannot tell, for this reason.
    Undecided(String),
}

/// Whether a command folds its steps under one `merge` key, as the probe reads it. A step that stood
/// apart shows only that it did for the probe's arguments — a command may fold for others — so the
/// probe never reads that a command does not fold.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) enum Fold {
    /// Its step folds into the step before it that was made under the same key.
    Folds,
    /// The probe cannot tell, for this reason.
    Undecided(String),
}

/// How a command reads one key whose piece of its `params` text names no forms, as the probe reads it
/// (module docs).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) enum Taken {
    /// As a reference to an item of this kind, or, `list`, as a list of them: every form of a reference
    /// that names one item reads alike, and a name no item has reads otherwise.
    Reference { item: ItemKind, list: bool },
    /// Otherwise, or the probe cannot tell, for this reason.
    Otherwise(String),
}

/// What the probe read of one key of a command.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct KeyFinding {
    pub(crate) name: String,
    pub(crate) taken: Taken,
}

/// What the probe read of one command.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct Finding {
    pub(crate) id: String,
    pub(crate) verdict: Verdict,
    pub(crate) fold: Fold,
    /// How it reads each key its `params` text names with no forms, in the text's order.
    pub(crate) keys: Vec<KeyFinding>,
}

impl Finding {
    /// How the command reads its key `name`, if the probe read that key.
    pub(crate) fn key(&self, name: &str) -> Option<&Taken> {
        self.keys.iter().find(|key| key.name == name).map(|key| &key.taken)
    }
}

/// Every key `spec`'s text names with no forms, each read otherwise for `why`: what the probe reads of the
/// keys of a command it does not send, or whose sends do not repeat.
fn unread_keys(spec: &CommandSpec, why: &str) -> Vec<KeyFinding> {
    crate::surface::unformed_keys(spec).into_iter().map(|name| KeyFinding { name, taken: Taken::Otherwise(why.to_string()) }).collect()
}

/// What the probe read of a registry, one finding for each command, by id.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct Probe {
    pub(crate) findings: Vec<Finding>,
}

impl Probe {
    /// What the probe read of the command `id`, if it read that command.
    pub(crate) fn finding(&self, id: &str) -> Option<&Finding> {
        self.findings.iter().find(|finding| finding.id == id)
    }

    /// What the probe read, as the codegen reports it with the surface's own line: the counts, the
    /// commands read as acting in the named composition and in the active one, every undecided command
    /// with its reason, and the commands whose steps one `merge` key folds, then every command whose
    /// folding is undecided, with its reason.
    pub(crate) fn report(&self) -> String {
        let ids = |keep: &dyn Fn(&Finding) -> bool| self.findings.iter().filter(|finding| keep(finding)).map(|finding| finding.id.as_str()).collect::<Vec<_>>();
        let named = ids(&|finding| finding.verdict == Verdict::Named);
        let active = ids(&|finding| finding.verdict == Verdict::Active);
        let neither = ids(&|finding| finding.verdict == Verdict::Neither);
        let folds = ids(&|finding| finding.fold == Fold::Folds);
        let undecided: Vec<String> = self
            .findings
            .iter()
            .filter_map(|finding| match &finding.verdict {
                Verdict::Undecided(why) => Some(format!("  {}: {why}", finding.id)),
                _ => None,
            })
            .collect();
        let unfolded: Vec<String> = self
            .findings
            .iter()
            .filter_map(|finding| match &finding.fold {
                Fold::Undecided(why) => Some(format!("  {}: {why}", finding.id)),
                Fold::Folds => None,
            })
            .collect();
        let mut lines = vec![
            format!(
                "the probe read {} commands: {} act in the composition `comp` names, {} in the active composition, {} in neither, {} undecided; {} fold their steps under one `merge` key, {} undecided",
                self.findings.len(),
                named.len(),
                active.len(),
                neither.len(),
                undecided.len(),
                folds.len(),
                unfolded.len()
            ),
            format!("acts in the composition `comp` names: {}", named.join(", ")),
            format!("acts in the active composition: {}", active.join(", ")),
            "undecided where it acts:".to_string(),
        ];
        lines.extend(undecided);
        lines.push(format!("folds its steps under one `merge` key: {}", folds.join(", ")));
        lines.push("undecided whether it folds:".to_string());
        lines.extend(unfolded);
        let keys = self.findings.iter().flat_map(|finding| finding.keys.iter().map(move |key| (finding.id.as_str(), key)));
        let (references, otherwise): (Vec<_>, Vec<_>) = keys.partition(|(_, key)| matches!(key.taken, Taken::Reference { .. }));
        lines.push(format!(
            "the probe read {} keys whose piece names no forms: {} read as references, {} stay JSON",
            references.len() + otherwise.len(),
            references.len(),
            otherwise.len()
        ));
        let read: Vec<String> = references
            .iter()
            .filter_map(|(id, key)| match &key.taken {
                Taken::Reference { item, list } => Some(format!("{id} `{}` ({})", key.name, referred(*item, *list))),
                Taken::Otherwise(_) => None,
            })
            .collect();
        lines.push(format!("read as a reference: {}", read.join(", ")));
        lines.push("stays JSON:".to_string());
        lines.extend(otherwise.iter().filter_map(|(id, key)| match &key.taken {
            Taken::Otherwise(why) => Some(format!("  {id} `{}`: {why}", key.name)),
            Taken::Reference { .. } => None,
        }));
        lines.join("\n")
    }
}

/// How the report says what a key read as a reference names: `a layer`, `a list of compositions`.
fn referred(item: ItemKind, list: bool) -> String {
    match list {
        true => format!("a list of {}s", word_of(item)),
        false => format!("a {}", word_of(item)),
    }
}

/// The word the facade model writes `item` with, which the probe's reasons name it by.
fn word_of(item: ItemKind) -> String {
    serde_json::to_value(item).ok().and_then(|word| word.as_str().map(str::to_string)).unwrap_or_default()
}

#[cfg(test)]
impl Probe {
    /// What a probe that decided nothing reads of the commands `ids`: each undecided where it acts and
    /// whether it folds, and none of its keys read, so a surface built from it lists the keys each
    /// `params` text names, typed as the text types them, and no mark.
    pub(crate) fn undecided<'a>(ids: impl IntoIterator<Item = &'a str>) -> Self {
        let why = || "the probe decided nothing".to_string();
        Probe {
            findings: ids
                .into_iter()
                .map(|id| Finding { id: id.to_string(), verdict: Verdict::Undecided(why()), fold: Fold::Undecided(why()), keys: Vec::new() })
                .collect(),
        }
    }

    /// This probe with `keep` of each finding kept and the rest as [`Self::undecided`] reads it: what a test
    /// weighs one dimension of the probe's readings by, the others held.
    pub(crate) fn keeping(&self, keep: fn(Finding, Finding) -> Finding) -> Self {
        let none = Self::undecided(self.findings.iter().map(|finding| finding.id.as_str()));
        Probe { findings: self.findings.iter().cloned().zip(none.findings).map(|(read, unread)| keep(read, unread)).collect() }
    }
}

/// How a command is sent. The engine's own door ([`engine_door`]) finds a command by its id in the
/// pinned registry; a test's registry is one the engine does not hold, so a test hands its own door.
pub(crate) type Door = fn(&mut Backend, &CommandSpec, Value) -> Result<Value, String>;

/// The confined backend's door, the one an app's call goes through.
pub(crate) fn engine_door(backend: &mut Backend, spec: &CommandSpec, params: Value) -> Result<Value, String> {
    backend.exec(spec.id, params).map_err(|error| error.to_string())
}

/// The codegen's internal command that is the probe's worker, the child [`contained`] starts. It is no
/// command of the codegen's own command line: it runs only in a run folder its parent made ([`work`]),
/// where what it writes past the confinement is contained.
pub(crate) const WORKER: &str = "probe-worker";

/// How the name of a run folder starts, so a folder a stopped run left in the system's temporary folder
/// says whose it was. No run looks for folders by it: each run knows its own.
const RUN: &str = "craftbridge-probe-run-";

/// The file in a run folder the worker writes its findings to.
const FINDINGS: &str = "findings.json";

/// How many names a run tries for its folder before it gives up: each is made of the process, a count and
/// the time, so a name another folder already holds is a rare meeting, and the next is new.
const NAMES: u32 = 8;

/// What the probe reads of the pinned registry, read by the child `child` starts in a run folder of its
/// own in `temp`, the system's temporary folder: the child is given the folder as its last argument and
/// runs with its temporary folder (`TMPDIR`) inside it.
///
/// The run makes its folder under a name no folder holds, open to its user alone, as `mkdtemp` makes one,
/// and as it ends, the child's failure included, removes it, so nothing a command wrote there outlives
/// the reading (module docs). It opens, reads and removes nothing else in the temporary folder: that
/// folder may be shared with other users, whose files need not be what their names say, and a FIFO there
/// would stall any open of it. A folder a run stopped before it could remove it stays for the system's own
/// cleanup of its temporary folder, as any `mkdtemp` user's does: it was that run's alone, so no later run
/// reads it or is harmed by it. The child runs guarded, so it never outlives the codegen.
pub(crate) fn contained(child: &mut Command, temp: &Path) -> Result<Probe, String> {
    let run = new_run(temp)?;
    let read = read_in_child(child, &run);
    let removed = taken_away(&run).map_err(|error| format!("cannot remove the probe's run folder {}: {error}", run.display()));
    match (read, removed) {
        (Ok(probe), Ok(())) => Ok(probe),
        (Err(error), Ok(())) | (Ok(_), Err(error)) => Err(error),
        (Err(error), Err(left)) => Err(format!("{error}; and {left}")),
    }
}

/// Remove the run's own folder `run` whole, treating what is already gone as removed: a folder that
/// vanished while the run read, as a cleaner of the temporary folder can take it, is as cleaned as a
/// removed one, and failing the reading then would lose what it read for a folder that is exactly where
/// the run wanted it.
fn taken_away(run: &Path) -> std::io::Result<()> {
    match std::fs::remove_dir_all(run) {
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
        removed => removed,
    }
}

/// A new run folder in `temp`, made where nothing stood and open to this user alone, as `mkdtemp` makes
/// one: a name another folder holds is never taken, so the run never works in a folder it found.
fn new_run(temp: &Path) -> Result<PathBuf, String> {
    static RUNS: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    for _ in 0..NAMES {
        let count = RUNS.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |since| since.as_nanos());
        let run = temp.join(format!("{RUN}{}-{count}-{now}", std::process::id()));
        match std::fs::DirBuilder::new().mode(0o700).create(&run) {
            Ok(()) => return Ok(run),
            Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {}
            Err(error) => return Err(format!("cannot make the probe's run folder {}: {error}", run.display())),
        }
    }
    Err(format!("found no name for the probe's run folder in {} that no folder holds, in {NAMES} tries", temp.display()))
}

/// Run `child` with `run` as its last argument and its temporary folder inside `run`, and read the
/// findings it wrote there.
fn read_in_child(child: &mut Command, run: &Path) -> Result<Probe, String> {
    let (temp, findings) = (run.join("temp"), run.join(FINDINGS));
    std::fs::create_dir(&temp).map_err(|error| format!("cannot make {}: {error}", temp.display()))?;
    let output = craftbridge_process::guarded_output_of(child.arg(run).env("TMPDIR", &temp))?;
    if !output.status.success() {
        return Err(format!("the probe's child ended with {}: {}", output.status, String::from_utf8_lossy(&output.stderr).trim()));
    }
    let text = std::fs::read_to_string(&findings).map_err(|error| format!("cannot read the probe's findings {}: {error}", findings.display()))?;
    serde_json::from_str(&text).map_err(|error| format!("the probe's findings {} do not read: {error}", findings.display()))
}

/// The worker's side of [`contained`]: given `args`, the one argument its parent hands it, read the pinned
/// registry and write what it read to the run folder. It refuses, writing nothing, unless that argument
/// is a folder named as a run folder is and its own temporary folder lies inside it: run any other way, a
/// command's writes past the confinement would land outside the folder a reading removes. It reads
/// nothing in the folder to tell: the folder's name and where its temporary folder lies are what keep its
/// writes inside it.
pub(crate) fn work(args: &[OsString]) -> Result<String, String> {
    let given = match args {
        [given] => Some(Path::new(given)),
        _ => None,
    };
    let named = |run: &Path| run.file_name().and_then(|name| name.to_str()).is_some_and(|name| name.starts_with(RUN));
    let Some(run) = given.filter(|run| named(run) && run.is_dir() && std::env::temp_dir().starts_with(run)) else {
        return Err(format!(
            "`{WORKER}` is the probe's worker, which only `surface` starts: it runs given the run folder its parent made, `{RUN}…`, with its temporary folder inside it"
        ));
    };
    let probe = read(command_specs(), engine_door)?;
    let text = serde_json::to_string(&probe).map_err(|error| format!("the probe's findings do not serialize: {error}"))?;
    let file = run.join(FINDINGS);
    std::fs::write(&file, text).map_err(|error| format!("cannot write {}: {error}", file.display()))?;
    Ok(format!("{} holds what the probe read of {} commands", file.display(), probe.findings.len()))
}

/// The child the codegen starts to probe: the running codegen itself, as its [`WORKER`].
#[cfg(not(test))]
pub(crate) fn child() -> Result<Command, String> {
    let program = std::env::current_exe().map_err(|error| format!("cannot find the running codegen to start the probe's child: {error}"))?;
    let mut child = Command::new(program);
    child.arg(WORKER);
    Ok(child)
}

/// In this crate's own tests the running program is the test binary, so the child is that binary
/// running the one ignored test that is the probe's worker. The run folder [`contained`] adds as the
/// last argument names no test, so the test binary runs that test alone, which reads the folder there.
#[cfg(test)]
pub(crate) fn child() -> Result<Command, String> {
    let mut child = Command::new(std::env::current_exe().map_err(|error| error.to_string())?);
    child.args(["--exact", "probe::tests::the_worker_of_the_tests", "--ignored", "--test-threads=1"]);
    Ok(child)
}

/// Read every command of `specs`, each sent through `door`.
pub(crate) fn read(specs: &[CommandSpec], door: Door) -> Result<Probe, String> {
    let snapshot = Snapshot::make()?;
    let idle = snapshot.idle()?;
    let confinement = crate::refused::confinement()?;
    let mut findings = Vec::new();
    for spec in specs {
        let finding = if crate::refused::command_refused(&confinement, spec.id) {
            let (verdict, fold) = (Verdict::Undecided(REFUSED.to_string()), Fold::Undecided(REFUSED.to_string()));
            Finding { id: spec.id.to_string(), verdict, fold, keys: unread_keys(spec, REFUSED) }
        } else {
            snapshot.finding(door, spec, &idle).map_err(|error| format!("the probe could not read `{}`: {error}", spec.id))?
        };
        findings.push(finding);
    }
    findings.sort_by(|left, right| left.id.cmp(&right.id));
    Ok(Probe { findings })
}

/// The rule (module docs) over the readings of the sends, and `idle`, the reading of a send of nothing.
fn classify(idle: &Reading, sends: &Sends) -> Verdict {
    let Sends { control, named, active, repeated, .. } = sends;
    if !repeated {
        return Verdict::Undecided(UNREPEATED.to_string());
    }
    if let Some(why) = wanting(idle, sends) {
        return Verdict::Undecided(why);
    }
    if let Some(verdict) = place(|left, right| left == right, control, named, active) {
        return verdict;
    }
    Verdict::Undecided(match (&control.answer, &named.answer, &active.answer) {
        (_, Err(error), _) => format!("it refused `comp` naming a composition that is not active: {error}"),
        (Err(error), Ok(_), Err(_)) => format!("it fails without `comp` and runs with it: {error}"),
        _ => format!(
            "its answer and project read {}, its editor state {}",
            word(place(Reading::same_document, control, named, active)),
            word(place(|left, right| left.state == right.state, control, named, active))
        ),
    })
}

/// Why readings that repeat show nothing for want of what the command was given, compared with `idle`, the
/// reading of a send of nothing: every send failed, or none changed or answered anything. `None` where
/// they show something, or do not repeat, which more arguments cannot mend.
fn wanting(idle: &Reading, sends: &Sends) -> Option<String> {
    let Sends { control, named, active, repeated, .. } = sends;
    if !repeated {
        return None;
    }
    if let (Err(error), Err(_), Err(_)) = (&control.answer, &named.answer, &active.answer) {
        return Some(format!("every send failed, so it needs what the probe session lacks: {error}"));
    }
    [control, named, active].iter().all(|reading| *reading == idle).then(|| "no send of it changed or answered anything".to_string())
}

/// Where the three readings put a command, compared by `same` (module docs): `None` where they fit no
/// verdict.
fn place(same: impl Fn(&Reading, &Reading) -> bool, control: &Reading, named: &Reading, active: &Reading) -> Option<Verdict> {
    match (same(named, control), same(named, active)) {
        (true, true) => Some(Verdict::Neither),
        (true, false) => Some(Verdict::Active),
        (false, true) => Some(Verdict::Named),
        (false, false) => None,
    }
}

/// How an undecided command's reason names where a part of its readings put it.
fn word(verdict: Option<Verdict>) -> &'static str {
    match verdict {
        Some(Verdict::Named) => "named",
        Some(Verdict::Active) => "active",
        Some(Verdict::Neither) => "neither",
        Some(Verdict::Undecided(_)) | None => "no verdict",
    }
}

/// What one send left, each part read through a public read.
#[derive(Clone, Debug, PartialEq)]
struct Reading {
    /// The command's answer, or its error's text.
    answer: Result<Value, String>,
    /// The composition left active, when the send changed which one is (`None` inside: none is).
    activated: Option<Option<u64>>,
    /// `editor.state` with no composition active.
    state: Value,
    /// The serialized project.
    project: Value,
}

impl Reading {
    /// What the send that started with `active` active left on `backend`, given its answer.
    fn of(backend: &mut Backend, active: ItemId, answer: Result<Value, String>) -> Result<Self, String> {
        let session = backend.session().ok_or(NO_SESSION)?;
        let now = session.active_comp_id();
        let activated = (now != Some(active)).then_some(now.map(|id| id.0));
        session.activate_comp_none();
        let state = step(backend, "editor.state", params([]))?;
        let project = serialized(&backend.session().ok_or(NO_SESSION)?.project)?;
        Ok(Reading { answer, activated, state, project })
    }

    /// Do two readings agree on the answer, the composition left active and the project?
    fn same_document(&self, other: &Reading) -> bool {
        self.answer == other.answer && self.activated == other.activated && self.project == other.project
    }
}

/// One item a key's sends name, as each form of a reference names it.
struct Named {
    id: u64,
    /// Its place, counted from 1; a composition has none.
    place: Option<u64>,
    name: String,
}

impl Named {
    /// What `form` writes to name this item where the engine reads that form as `kind` reads it, as the
    /// facade model says: `None` where the form cannot name it, since a form `kind` reads as a name names
    /// an item only when it is written as text, and an item with no place is named by no place.
    fn written(&self, form: &ReferenceForm, kind: ItemKind) -> Option<Value> {
        let number = match form.readings.iter().find(|reading| reading.item == kind)?.reads {
            Reads::Id => self.id,
            Reads::Place => self.place?,
            Reads::Name | Reads::NameOrMatchName => return matches!(form.written, Written::Text).then(|| Value::from(self.name.as_str())),
        };
        match form.written {
            Written::Number => Some(Value::from(number)),
            Written::Signed(sign) => Some(Value::from(format!("{sign}{number}"))),
            Written::Text => None,
        }
    }
}

/// The name of the target composition, which a key's sends name it by.
const TARGET: &str = "Target";
/// The name of the other composition, whose layer's name a key's sends name that layer by.
const OTHER: &str = "Other";

/// The shared setup every send starts from.
struct Snapshot {
    project: Arc<Project>,
    saved: Arc<Project>,
    history: History,
    state: EditorState,
    /// The composition `comp` names in the named send, and which is active in the active send.
    target: ItemId,
    /// The composition active in the named send and in the control.
    other: ItemId,
    /// The serialized project of the snapshot.
    before: Value,
    /// The layer a key's sends name as a layer: the other's one layer, in the composition active as they
    /// are made.
    layer: Named,
    /// The composition a key's sends name as a composition: the target, which is not active as they are
    /// made, so a command that reads the key some other way acts in the active one instead.
    comp: Named,
    /// The id of the last effect each composition's text layer holds, which the widened sends name it by.
    effect: String,
    /// How many layers each composition holds, which the widened sends name in turn by place.
    layers: u64,
}

impl Snapshot {
    fn make() -> Result<Self, String> {
        let mut backend = confined(Session::default())?;
        let effects = first_effects(&mut backend)?;
        let (target, _) = composition(&mut backend, TARGET, [32, 18], &[(0.0, 25), (1.0, 40)], &effects)?;
        let (other, layer) = composition(&mut backend, OTHER, [48, 27], &[(0.0, 75), (0.25, 60), (1.0, 90)], &effects)?;
        let rotated = [("layer", "#1".into()), ("path", "transform/rotation".into()), ("value", 15.into()), (MERGE, MERGE_KEY.into())];
        step(&mut backend, "prop.set", params(rotated))?;
        let session = backend.session().ok_or(NO_SESSION)?;
        let before = serialized(&session.project)?;
        let held = session.project.comp(target).map_or(0, |comp| comp.layers.len());
        // Applying the text layer's effects also records the last of them as the effect Apply Last Effect
        // applies again. The snapshot holds the effects alone, the last effect left unrecorded, so the first
        // sends of `effect.applyLast` read as they do on a session that holds no effect, and the type its
        // `layers` key is read with stays the one an app already calls it with.
        let state = EditorState { last_effect: None, ..session.state.clone() };
        Ok(Snapshot {
            project: session.project.clone(),
            saved: session.saved_project.clone(),
            history: session.history.clone(),
            state,
            target,
            other,
            before,
            layer: Named { id: layer, place: Some(ONE), name: layer_name(OTHER) },
            comp: Named { id: target.0, place: None, name: TARGET.to_string() },
            effect: effects.last().cloned().ok_or("the probe's session holds no effect")?,
            layers: u64::try_from(held).map_err(|error| format!("the probe's session holds {held} layers: {error}"))?,
        })
    }

    /// The reading of a send of nothing, which a command that does nothing reads as.
    fn idle(&self) -> Result<Reading, String> {
        Reading::of(&mut self.backend(self.other)?, self.other, Ok(Value::Null))
    }

    /// A confined session of the snapshot with `active` the active composition.
    fn backend(&self, active: ItemId) -> Result<Backend, String> {
        let mut session = Session {
            project: self.project.clone(),
            saved_project: self.saved.clone(),
            history: self.history.clone(),
            state: self.state.clone(),
            ..Session::default()
        };
        session.activate_comp(active);
        confined(session)
    }

    /// Send `spec` with `params` from the snapshot with `active` active, and read what it left.
    fn send(&self, door: Door, spec: &CommandSpec, active: ItemId, params: Value) -> Result<(Backend, Reading), String> {
        let mut backend = self.backend(active)?;
        let answer = door(&mut backend, spec, params);
        let reading = Reading::of(&mut backend, active, answer)?;
        Ok((backend, reading))
    }

    /// The three sends of `spec` with the arguments `given` names (module docs), [`ROUNDS`] times over: the
    /// first round's readings and its active send's backend, and whether every round after it read the
    /// same, which the first that does not ends.
    fn sends(&self, door: Door, spec: &CommandSpec, given: Given) -> Result<Sends, String> {
        let ([control, named, active], backend) = self.round(door, spec, given)?;
        let mut repeated = true;
        for _ in 1..ROUNDS {
            let (again, _) = self.round(door, spec, given)?;
            repeated = again.iter().eq([&control, &named, &active]);
            if !repeated {
                break;
            }
        }
        Ok(Sends { control, named, active, repeated, backend })
    }

    /// One round of the three sends of `spec` with the arguments `given` names, read in the order control,
    /// named, active, and the active send's backend.
    fn round(&self, door: Door, spec: &CommandSpec, given: Given) -> Result<([Reading; 3], Backend), String> {
        let args = arguments(spec, given);
        let mut named_args = args.clone();
        named_args.insert(COMP.to_string(), Value::from(self.target.0));
        let (_, control) = self.send(door, spec, self.other, Value::Object(args.clone()))?;
        let (_, named) = self.send(door, spec, self.other, Value::Object(named_args))?;
        let (backend, active) = self.send(door, spec, self.target, Value::Object(args))?;
        Ok(([control, named, active], backend))
    }

    /// The sends of `spec` the probe reads its verdict and folding by (module docs, The arguments), given its
    /// `first` sends, and the arguments they were made with: the first sends, or, where those leave it
    /// undecided for want of more, the widened sends naming each layer of the session in turn, each with
    /// each [`Untyped`] value, until a reading wants nothing more or the tries run out.
    fn widened(&self, door: Door, spec: &CommandSpec, idle: &Reading, first: Sends) -> Result<(Sends, Given<'_>), String> {
        let every = (1..=self.layers).flat_map(|place| Untyped::EACH.map(|untyped| Given::Every { place, effect: &self.effect, untyped }));
        let mut read = (first, Given::Least);
        for given in every {
            if wanting(idle, &read.0).is_none() {
                break;
            }
            read = (self.sends(door, spec, given)?, given);
        }
        Ok(read)
    }

    /// What the probe reads of `spec`, given the reading of a send of nothing.
    fn finding(&self, door: Door, spec: &CommandSpec, idle: &Reading) -> Result<Finding, String> {
        let first = self.sends(door, spec, Given::Least)?;
        // The keys are read with the first sends' arguments however many more the verdict takes, so how many
        // arguments a verdict took never changes the type a key is read with, which an app's call is typed by.
        let keys_repeat = first.repeated;
        let (sends, given) = self.widened(door, spec, idle, first)?;
        let verdict = classify(idle, &sends);
        // Readings that do not repeat show nothing of `merge` or of a key either: a fold or a reference read
        // from them could list a command that only seemed to fold, or a key that only seemed to be read.
        let Sends { active, backend, repeated, .. } = sends;
        let fold = match repeated {
            true => self.fold(door, spec, given, &active, backend)?,
            false => Fold::Undecided(UNREPEATED.to_string()),
        };
        let keys = match keys_repeat {
            true => self.keys(door, spec)?,
            false => unread_keys(spec, UNREPEATED),
        };
        Ok(Finding { id: spec.id.to_string(), verdict, fold, keys })
    }

    /// How `spec` reads each key its text names with no forms (module docs): each key's sends are made
    /// [`ROUNDS`] times, and a key whose readings differ in any round from the first is undecided.
    fn keys(&self, door: Door, spec: &CommandSpec) -> Result<Vec<KeyFinding>, String> {
        let mut keys = Vec::new();
        for name in crate::surface::unformed_keys(spec) {
            let (mut taken, first) = self.key_round(door, spec, &name)?;
            for _ in 1..ROUNDS {
                if self.key_round(door, spec, &name)?.1 != first {
                    taken = Taken::Otherwise(UNREPEATED.to_string());
                    break;
                }
            }
            keys.push(KeyFinding { name, taken });
        }
        Ok(keys)
    }

    /// One round of the sends of `spec`'s key `key` (module docs): as a list of one reference, then as one,
    /// a name no item has ([`NOWHERE`]), then each form naming the snapshot's layer, then each naming its
    /// composition, until one kind reads every form alike and otherwise than that name. What it read, and
    /// every reading, in the order made, so a round made again is compared whole.
    fn key_round(&self, door: Door, spec: &CommandSpec, key: &str) -> Result<(Taken, Vec<Reading>), String> {
        let mut sends = KeySends { snapshot: self, door, spec, key, readings: Vec::new() };
        let (mut one, mut failure) = (Vec::new(), None);
        for list in [true, false] {
            let shaped = move |value: Value| if list { Value::Array(vec![value]) } else { value };
            let nothing = sends.send(shaped(Value::from(NOWHERE)))?;
            for (item, named) in [(ItemKind::Layer, &self.layer), (ItemKind::Composition, &self.comp)] {
                match sends.forms(item, named, shaped, &nothing)? {
                    None => return Ok((Taken::Reference { item, list }, sends.readings)),
                    Some(unlike) if !list => one.push((item, unlike)),
                    Some(_) => {}
                }
            }
            failure = nothing.answer.err();
        }
        Ok((Taken::Otherwise(otherwise(&one, failure)), sends.readings))
    }

    /// Whether `spec`'s step folds under the setup's key (module docs), given the arguments its verdict was
    /// read with and its active send's reading and backend.
    fn fold(&self, door: Door, spec: &CommandSpec, given: Given, active: &Reading, mut backend: Backend) -> Result<Fold, String> {
        if let Err(error) = &active.answer {
            return Ok(Fold::Undecided(format!("its send failed: {error}")));
        }
        if active.project == self.before {
            return Ok(Fold::Undecided("its send changed nothing in the project, so it made no step to fold".to_string()));
        }
        let mut args = arguments(spec, given);
        args.insert(MERGE.to_string(), Value::from(MERGE_KEY));
        let (mut merged, reading) = self.send(door, spec, self.target, Value::Object(args))?;
        if !reading.same_document(active) {
            return Ok(Fold::Undecided("under `merge` it did otherwise than without it".to_string()));
        }
        Ok(match (undone(&mut backend), undone(&mut merged)) {
            (Ok(apart), Ok(folded)) if apart == folded => {
                Fold::Undecided("its step under `merge` stood apart from the setup's step made under the same key".to_string())
            }
            (Ok(_), Ok(_)) => Fold::Folds,
            (Err(error), _) | (_, Err(error)) => Fold::Undecided(format!("its step cannot be undone: {error}")),
        })
    }
}

/// The three readings of one command, and the backend of the active send, which the `merge` reading
/// goes on with.
struct Sends {
    control: Reading,
    named: Reading,
    active: Reading,
    /// Whether every round of the sends read the same: readings that do not repeat (a clock, the process's
    /// own memory, the machine's, a process-wide setting a send flips) cannot show what `comp` does.
    repeated: bool,
    backend: Backend,
}

/// A name no item of the snapshot has: a key read as a reference reads it otherwise than a form that names
/// an item. It spells none of the forms whose text the engine reads before a name, `#` or `@` and digits,
/// and is not all digits, which the engine reads as the number they spell.
const NOWHERE: &str = "no item has this name";

/// The sends of one key of one command, from the snapshot with the other composition active, and every
/// reading they made, in order.
struct KeySends<'a> {
    snapshot: &'a Snapshot,
    door: Door,
    spec: &'a CommandSpec,
    key: &'a str,
    readings: Vec<Reading>,
}

impl KeySends<'_> {
    /// Send the command with the probe's own arguments and its key given as `value`, and read what it left.
    /// A key that is one of the two the probe's own arguments name a layer under is sent without the other:
    /// a command that takes both reads one before the other (`layers` before `layer`), whose argument would
    /// stand in for the key sent.
    fn send(&mut self, value: Value) -> Result<Reading, String> {
        let mut args = arguments(self.spec, Given::Least);
        if [LAYER, LAYERS].contains(&self.key) {
            args.retain(|name, _| name == self.key || ![LAYER, LAYERS].contains(&name.as_str()));
        }
        args.insert(self.key.to_string(), value);
        let (_, reading) = self.snapshot.send(self.door, self.spec, self.snapshot.other, Value::Object(args))?;
        self.readings.push(reading.clone());
        Ok(reading)
    }

    /// How the forms of a reference naming `named`, written as `item` reads each and `shaped` into the
    /// shape sent, read against `nothing`, the reading of the name no item has: `None` when every one reads
    /// alike and otherwise than that name. The first that tells otherwise ends the sends.
    fn forms(&mut self, item: ItemKind, named: &Named, shaped: impl Fn(Value) -> Value, nothing: &Reading) -> Result<Option<Unlike>, String> {
        let mut forms = REFERENCE_FORMS.iter().filter_map(|form| named.written(form, item).map(|value| (form.word, shaped(value))));
        let Some((first, value)) = forms.next() else { return Ok(Some(Unlike::Unnamed)) };
        let read = self.send(value)?;
        if read == *nothing {
            return Ok(Some(Unlike::AsNothing(first)));
        }
        for (word, value) in forms {
            if self.send(value)? != read {
                return Ok(Some(Unlike::Apart(first, word)));
            }
        }
        Ok(None)
    }
}

/// How the forms of a reference naming one item fail to read as one reference does, each form by the word
/// the facade model names it with.
enum Unlike {
    /// The first form reads as the name no item has: the command reads nothing of the key that tells them
    /// apart.
    AsNothing(&'static str),
    /// The second form reads otherwise than the first, which names the same item.
    Apart(&'static str, &'static str),
    /// No form names the item.
    Unnamed,
}

/// Why a key is read otherwise, from how the forms of one reference to each kind read, and `failure`, the
/// error the name no item has met, if it met one: a command that fails alike whatever the key names says
/// nothing of the key, which its own error tells.
fn otherwise(outcomes: &[(ItemKind, Unlike)], failure: Option<String>) -> String {
    if let Some(error) = failure.filter(|_| outcomes.iter().all(|(_, unlike)| matches!(unlike, Unlike::AsNothing(_)))) {
        return format!("it fails alike whatever the key names: {error}");
    }
    let reasons: Vec<String> = outcomes
        .iter()
        .map(|(item, unlike)| {
            let kind = word_of(*item);
            match unlike {
                Unlike::AsNothing(word) => format!("naming a {kind} by its `{word}` form reads as naming nothing"),
                Unlike::Apart(first, word) => format!("naming a {kind} by its `{word}` form reads otherwise than by its `{first}` form"),
                Unlike::Unnamed => format!("no form names a {kind}"),
            }
        })
        .collect();
    reasons.join("; ")
}

/// What a backend says when it has no session of its own, which a headless one always has.
const NO_SESSION: &str = "the probe's headless backend has no session";

/// The background worker of every session the probe makes (module docs): it takes each job the engine
/// hands it and never runs it, so the job stands started and unfinished whenever the probe reads.
struct IdleWorker;

impl Offload for IdleWorker {
    fn start(&self, _: WorkerRequest, _: Arc<Inbox>) -> Result<(), String> {
        Ok(())
    }

    fn cancel(&self, _: u64) {}
}

/// A headless backend over `session`, confined to no folder as [`crate::refused`] confines its own, its
/// background work handed to the probe's [`IdleWorker`].
fn confined(mut session: Session) -> Result<Backend, String> {
    session.offload = Some(Arc::new(IdleWorker));
    let mut backend = Backend::headless(session);
    backend.confine(crate::refused::confinement()?);
    Ok(backend)
}

/// Run one of the probe's own steps, which must succeed.
fn step(backend: &mut Backend, id: &str, params: Value) -> Result<Value, String> {
    backend.exec(id, params).map_err(|error| format!("the probe's step `{id}` failed: {error}"))
}

/// Where both compositions' playheads stand: inside their layers, which a command that cuts or moves
/// a layer at the playhead needs, and the same in both, so a command that takes the active
/// composition's playhead for the one `comp` names acts alike in either.
const PLAYHEAD: f64 = 0.5;

/// How many effects each composition's text layer holds: two, so the last can be moved before the first.
const EFFECTS: usize = 2;

/// The ids of the first [`EFFECTS`] effects `effect.list` answers, in its order.
fn first_effects(backend: &mut Backend) -> Result<Vec<String>, String> {
    let listed = step(backend, "effect.list", params([]))?;
    let ids: Vec<String> = listed.as_array().into_iter().flatten().filter_map(|effect| effect.get("id")?.as_str().map(str::to_string)).take(EFFECTS).collect();
    match ids.len() == EFFECTS {
        true => Ok(ids),
        false => Err(format!("`effect.list` answered {} effects with an id, and the probe's session holds {EFFECTS}", ids.len())),
    }
}

/// Make a composition of `size` with two layers, each with a key of its opacity at each of `keys` (time,
/// value): a text layer holding `effects`, and above it a solid named as [`layer_name`] names it. Select the
/// solid and its keys, and stand the playhead at [`PLAYHEAD`]; the composition is active once made. Its id,
/// and the solid's.
fn composition(backend: &mut Backend, name: &str, size: [u32; 2], keys: &[(f64, u32)], effects: &[String]) -> Result<(ItemId, u64), String> {
    let [width, height] = size;
    let made = step(
        backend,
        "comp.new",
        params([("name", name.into()), ("width", width.into()), ("height", height.into()), ("frameRate", 10.into()), ("duration", 1.into())]),
    )?;
    let id = made.get("comp").and_then(Value::as_u64).map(ItemId).ok_or_else(|| format!("`comp.new` answered {made}, with no `comp`"))?;
    let key = |time: f64| [("layer", "#1".into()), ("path", OPACITY.into()), ("time", time.into())];
    let keyed = |backend: &mut Backend| {
        keys.iter().try_for_each(|(time, value)| {
            let [layer, path, time] = key(*time);
            step(backend, "prop.addKey", params([layer, path, time, ("value", (*value).into())])).map(drop)
        })
    };
    // The text layer is made first and is `#1` until the solid is made above it, the selected layer, so
    // `#1` names the solid in every send, as it names a composition's one layer, and `#2` the text layer.
    step(backend, "layer.newText", params([]))?;
    keyed(backend)?;
    for effect in effects {
        step(backend, "effect.apply", params([("layers", vec!["#1"].into()), ("effect", effect.as_str().into())]))?;
    }
    let solid = step(backend, "layer.newSolid", params([("name", layer_name(name).into())]))?;
    let layer = solid.get("layer").and_then(Value::as_u64).ok_or_else(|| format!("`layer.newSolid` answered {solid}, with no `layer`"))?;
    keyed(backend)?;
    step(backend, "layer.select", params([("layers", vec!["#1"].into())]))?;
    let selected: Vec<Value> = keys.iter().map(|(time, _)| params(key(*time))).collect();
    step(backend, "keys.select", params([("keys", selected.into())]))?;
    step(backend, "time.set", params([("time", PLAYHEAD.into())]))?;
    Ok((id, layer))
}

/// The name of the one layer of the composition named `comp`.
fn layer_name(comp: &str) -> String {
    format!("{comp} layer")
}

/// The property every layer has whose keys the session holds.
const OPACITY: &str = "transform/opacity";

/// The parameters of one of the probe's own steps, from each key and its value. Built here rather than by
/// `json!`, whose expansion unwraps each value it is given.
fn params<const N: usize>(pairs: [(&str, Value); N]) -> Value {
    Value::Object(pairs.into_iter().map(|(key, value)| (key.to_string(), value)).collect())
}

/// The project as it serializes.
fn serialized(project: &Project) -> Result<Value, String> {
    serde_json::to_value(project).map_err(|error| format!("the probe's project does not serialize: {error}"))
}

/// Undo once on `backend`, and the project it leaves.
fn undone(backend: &mut Backend) -> Result<Value, String> {
    step(backend, "edit.undo", params([]))?;
    serialized(&backend.session().ok_or(NO_SESSION)?.project)
}

/// The key the probe's own arguments name one layer under ([`arguments`]).
const LAYER: &str = "layer";
/// The key the probe's own arguments name a list of layers under ([`arguments`]).
const LAYERS: &str = "layers";
/// The key the probe's own arguments name the keyed property under ([`arguments`]).
const PATH: &str = "path";
/// The key a command shifts by, which the probe's own arguments give a small step ([`arguments`]).
const DELTA: &str = "delta";
/// The key the probe's widened arguments name the session's effect under ([`arguments`]).
const EFFECT: &str = "effect";
/// The key the probe's widened arguments give a property's value under ([`arguments`]).
const VALUE: &str = "value";
/// The key the probe's widened arguments give a text under ([`arguments`]).
const TEXT: &str = "text";

/// The number the widened arguments give a key whose piece types it a number or a reference, and first a
/// key it leaves untyped and a value ([`Untyped`]): one counts a first place and a first index, a time of a
/// key both compositions hold (the keys of [`Snapshot::make`] at one second), and an opacity no layer of
/// the session holds.
const ONE: u64 = 1;

/// What the probe gives a command's keys (module docs, The arguments).
#[derive(Clone, Copy, Debug)]
enum Given<'a> {
    /// The first sends': the least the keys can name.
    Least,
    /// The widened sends': every key the command requires, and each key that names what the session holds,
    /// the layer at `place` and the session's `effect` among them, a key its piece leaves untyped given as
    /// `untyped` says.
    Every { place: u64, effect: &'a str, untyped: Untyped },
}

/// What the widened sends give a key whose piece leaves it untyped, and `value`: a number, then a text, the
/// two kinds of value such a key most often takes, since the engine reads a value of another kind as no
/// value at all.
#[derive(Clone, Copy, Debug)]
enum Untyped {
    Number,
    Text,
}

impl Untyped {
    /// Each, in the order the widened sends give them.
    const EACH: [Untyped; 2] = [Untyped::Number, Untyped::Text];

    /// The value: [`ONE`], or [`NOWHERE`], a text no item of the session is named.
    fn value(self) -> Value {
        match self {
            Untyped::Number => Value::from(ONE),
            Untyped::Text => Value::from(NOWHERE),
        }
    }
}

/// The probe's own arguments for the keys `spec`'s `params` text names, as `given` says, never for the keys
/// the surface adds from what the probe reads, which are what the sends read: `comp` and `merge` are the
/// sends' own.
///
/// Every send names a layer by its place, which names a layer in either composition where an id names one
/// in one only; the keyed property as opacity, which every layer has and whose keys the session holds; and a
/// small `delta`, without which a command that shifts by it changes nothing. The first sends name the first
/// layer and give a required key only the first word of its `enum`. The widened sends give every required
/// key a value of the type its piece gives ([`of_type`]), or as [`Untyped`] says where it gives none, and
/// the keys that name what the session holds whether a command requires them or not, since one that edits a
/// key or a text by optional keys alone does nothing without them: the effect, a value and a text
/// ([`NOWHERE`], which no text of the session is).
fn arguments(spec: &CommandSpec, given: Given) -> Map<String, Value> {
    let (place, widened) = match given {
        Given::Least => (ONE, None),
        Given::Every { place, effect, untyped } => (place, Some((effect, untyped))),
    };
    let layer = || Value::from(format!("#{place}"));
    crate::surface::named_keys(spec)
        .into_iter()
        .filter_map(|key| {
            let value = match (key.name.as_str(), widened) {
                (COMP | MERGE, _) => return None,
                (LAYER, _) => layer(),
                (LAYERS, _) => Value::Array(vec![layer()]),
                (PATH, _) => OPACITY.into(),
                (DELTA, _) => 0.1.into(),
                (EFFECT, Some((effect, _))) => effect.into(),
                (VALUE, Some((_, untyped))) => untyped.value(),
                (TEXT, Some(_)) => NOWHERE.into(),
                // The first sends give a required key only where its piece lists the words to pick from.
                (_, None) if key.values.is_none() => return None,
                _ if !key.required => return None,
                _ => of_type(&key).or(widened.map(|(_, untyped)| untyped.value()))?,
            };
            Some((key.name, value))
        })
        .collect()
}

/// A value of the type `key`'s piece gives it ([`crate::types`]), `None` where the piece leaves it untyped:
/// an `enum`'s first word, a switch turned on, a string naming nothing ([`NOWHERE`]), and [`ONE`] for a
/// number and a reference, alone or as each item of a list, a point or a colour.
fn of_type(key: &Key) -> Option<Value> {
    let one = || Value::from(ONE);
    let ones = |count: usize| Value::Array(std::iter::repeat_with(one).take(count).collect());
    Some(match KeyType::named(&key.key_type, key.values.as_deref()).ok()? {
        KeyType::Enum(words) => Value::from(words.first()?.as_str()),
        KeyType::Bool => Value::Bool(true),
        KeyType::Str => Value::from(NOWHERE),
        KeyType::RefList => ones(1),
        KeyType::Vec2 => ones(2),
        KeyType::Vec3 | KeyType::Color => ones(3),
        KeyType::Number | KeyType::Ref => one(),
        KeyType::Json => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use effectcraft_engine::EngineError;
    use effectcraft_engine::project::{Layer, LayerSource};
    use serde_json::json;

    /// The test registry's door: its commands are not the engine's, so each runs as its spec says.
    fn test_door(backend: &mut Backend, spec: &CommandSpec, params: Value) -> Result<Value, String> {
        let session = backend.session().ok_or(NO_SESSION)?;
        (spec.run)(session, &params).map_err(|error| error.to_string())
    }

    /// A command of the test registry running `run`.
    fn command(id: &'static str, run: effectcraft_engine::commands::Run) -> CommandSpec {
        keyed(id, "{}", run)
    }

    /// A command of the test registry running `run`, whose `params` text is `params`.
    fn keyed(id: &'static str, params: &'static str, run: effectcraft_engine::commands::Run) -> CommandSpec {
        CommandSpec {
            id,
            label: "A probe test command",
            menu: &[],
            shortcut: None,
            alt_shortcuts: &[],
            params,
            enabled: effectcraft_engine::commands::always,
            run,
            journal: true,
        }
    }

    /// The value `params` gives `key`, `null` when it gives none, to hand on to a command of the engine.
    fn given(params: &Value, key: &str) -> Value {
        params.get(key).cloned().unwrap_or(Value::Null)
    }

    /// The property tree of the layer `layer` names, in the composition `comp` names, through the engine's
    /// own `layer.tree`, which reads `layer` through its layer resolver and `comp` through its composition
    /// resolver.
    fn layer_tree(session: &mut Session, comp: Value, layer: Value) -> effectcraft_engine::Result<Value> {
        session.execute("layer.tree", json!({"comp": comp, "layer": layer, "depth": 0}))
    }

    /// Set the first layer's rotation, handing on from `given` the keys `kept` names: with `comp`, in the
    /// composition it names, else in the active one; with `merge`, under that key.
    fn rotate(session: &mut Session, given: &Value, kept: &[&str]) -> effectcraft_engine::Result<Value> {
        let mut params = handed(given, kept);
        params.extend([("layer".to_string(), json!("#1")), ("path".to_string(), json!("transform/rotation")), ("value".to_string(), json!(30))]);
        session.execute("prop.set", Value::Object(params))
    }

    /// The keys `kept` names that `given` gives, to hand on to a command of the engine, which reads a key
    /// given as `null` otherwise than one left out.
    fn handed(given: &Value, kept: &[&str]) -> Map<String, Value> {
        kept.iter().filter_map(|key| Some((key.to_string(), given.get(key)?.clone()))).collect()
    }

    /// Set the rotation of the layer selected in the composition `comp` names, or the active one: the
    /// active one's selection is the live one, any other's the one the engine keeps for it.
    fn rotate_selected(session: &mut Session, params: &Value) -> effectcraft_engine::Result<Value> {
        let comp = session.resolve_comp(params.get("comp"))?;
        let selected = match session.active_comp_id() == Some(comp) {
            true => session.state.selected_layers.first(),
            false => session.state.comp_selections.get(&comp).and_then(|selection| selection.layers.first()),
        };
        let layer = selected.ok_or_else(|| EngineError::Other("no layer selected".to_string()))?;
        session.execute("prop.set", json!({"comp": comp.0, "layer": format!("@{}", layer.0), "path": "transform/rotation", "value": 30}))
    }

    /// Fail with `why` when `params` name a composition (`comp`) and `refuses_named` is set, or name
    /// none and it is not; else set the first layer's rotation where `comp` says.
    fn rotate_unless(session: &mut Session, params: &Value, refuses_named: bool, why: &str) -> effectcraft_engine::Result<Value> {
        match params.get("comp").is_some() == refuses_named {
            true => Err(EngineError::Other(why.to_string())),
            false => rotate(session, params, &["comp"]),
        }
    }

    /// How many times `probe.unrepeatable` was sent: its answer, which no two sends share.
    static SENT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

    thread_local! {
        /// How many times `probe.drifting` was sent in this test's thread, which no other test's sends move.
        static DRIFTED: std::cell::Cell<u64> = const { std::cell::Cell::new(0) };
    }

    thread_local! {
        /// How many times `probe.keyDrifting` read its key as the name of a layer in this test's thread.
        static KEY_DRIFTED: std::cell::Cell<u64> = const { std::cell::Cell::new(0) };
    }

    thread_local! {
        /// How many times `probe.background` reached its work in this test's thread, and on which of those
        /// sends its work ends before it answers.
        static BACKGROUND: std::cell::Cell<(u64, fn(u64) -> bool)> = const { std::cell::Cell::new((0, |_| false)) };
    }

    /// Read `layer` through the layer resolver, start work in the background and answer whether it has
    /// ended, as an engine analysis answers its progress the moment it started it. The work goes to the
    /// session's worker when it has one, as a Warp Stabilizer analysis's job, the way the engine's analyses
    /// go (`crates/engine/src/analysis/warp.rs`, `Session::start_warp`'s offload branch); else to a thread of
    /// its own, which ends before the answer on the sends [`BACKGROUND`] names and after it on the others,
    /// and is joined before the send returns, so none outlives it.
    fn background(session: &mut Session, params: &Value) -> effectcraft_engine::Result<Value> {
        let tree = layer_tree(session, Value::Null, given(params, "layer"))?;
        let ended = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let mut thread = match session.offload.clone() {
            Some(worker) => {
                let job = effectcraft_engine::offload::WorkerJob::Warp { comp: ItemId(0), layer: effectcraft_engine::project::LayerId(0), effect: 0 };
                worker.start(WorkerRequest { id: 0, project: String::new(), files: Vec::new(), job }, Arc::default()).map_err(EngineError::Other)?;
                None
            }
            None => {
                let (go, gate) = std::sync::mpsc::channel::<()>();
                let ends = Arc::clone(&ended);
                let work = move || {
                    let _ = gate.recv();
                    ends.store(true, std::sync::atomic::Ordering::SeqCst);
                };
                Some((go, std::thread::spawn(work)))
            }
        };
        let mut end = || {
            if let Some((go, work)) = thread.take() {
                go.send(()).unwrap();
                work.join().unwrap();
            }
        };
        let (send, ends_before) = BACKGROUND.get();
        BACKGROUND.set((send + 1, ends_before));
        if ends_before(send) {
            end();
        }
        let answer = json!({"tree": tree, "ended": ended.load(std::sync::atomic::Ordering::SeqCst)});
        end();
        Ok(answer)
    }

    /// One command of each kind the rule must tell apart; one of each kind it leaves undecided, for its
    /// reason; one with the id of a command the confinement refuses outright, which must never be sent;
    /// one for each way a command reads a key its text names with no forms; and one for each way the
    /// arguments are widened, or not.
    fn registry() -> [CommandSpec; 28] {
        [
            command("probe.named", |session, params| rotate(session, params, &["comp", "merge"])),
            command("probe.active", |session, params| rotate(session, params, &[])),
            command("probe.neither", |session, _| session.execute("project.newFolder", json!({"name": "Probe folder"}))),
            command("probe.selection", rotate_selected),
            command("probe.undo", |session, _| session.execute("edit.undo", json!({}))),
            command("probe.failing", |_, _| Err(EngineError::Other("needs a footage layer".to_string()))),
            keyed("probe.unrepeatable", "{layer?}", |_, _| Ok(Value::from(SENT.fetch_add(1, std::sync::atomic::Ordering::Relaxed)))),
            // Reads alike in its first two rounds of sends and differently in the third.
            command("probe.drifting", |_, _| Ok(Value::from(DRIFTED.replace(DRIFTED.get() + 1) / 6))),
            command("probe.restless", |session, params| {
                let answer = rotate(session, params, &["merge"])?;
                session.state.last_effect = Some(SENT.fetch_add(1, std::sync::atomic::Ordering::Relaxed).to_string());
                Ok(answer)
            }),
            command("probe.idle", |_, _| Ok(Value::Null)),
            command("probe.refusing", |session, params| rotate_unless(session, params, true, "`comp` must be the active composition")),
            command("probe.needing", |session, params| rotate_unless(session, params, false, "no composition named")),
            command("probe.split", |session, params| {
                rotate(session, params, &["comp"])?;
                session.execute("edit.deselectAll", json!({}))
            }),
            command("probe.mergeOther", |session, params| match params.get("merge") {
                Some(_) => session.execute("project.newFolder", json!({"name": "Probe folder"})),
                None => rotate(session, params, &[]),
            }),
            command("probe.forgets", |session, params| {
                let answer = rotate(session, params, &[])?;
                session.history = History::default();
                Ok(answer)
            }),
            keyed("script.run", "{layer?}", |_, _| panic!("a command the confinement refuses was sent")),
            keyed("probe.layer", "{layer?}", |session, params| layer_tree(session, Value::Null, given(params, "layer"))),
            keyed("probe.layers", "{layers?}", |session, params| session.execute("edit.splitLayer", json!({"layers": given(params, "layers")}))),
            // Reads `layers` before `layer`, as the engine's `layers_or` does.
            keyed("probe.layersFirst", "{layer?, layers?}", |session, params| {
                session.execute("edit.splitLayer", json!({"layer": given(params, "layer"), "layers": given(params, "layers")}))
            }),
            keyed("probe.comp", "{comp?}", |session, params| layer_tree(session, given(params, "comp"), Value::from("#1"))),
            keyed("probe.idOnly", "{layer?}", |session, params| {
                let id = params.get("layer").and_then(Value::as_u64).ok_or_else(|| EngineError::Other("`layer` must be an id".to_string()))?;
                layer_tree(session, Value::Null, Value::from(format!("@{id}")))
            }),
            keyed("probe.unread", "{layer?}", |session, params| rotate(session, params, &[])),
            keyed("probe.failingKey", "{layer?}", |_, _| Err(EngineError::Other("needs a camera layer".to_string()))),
            // Reads its key through the layer resolver, but answers a count that moves for one form.
            keyed("probe.keyDrifting", "{layer?}", |session, params| match params.get("layer").and_then(Value::as_str) {
                Some(name) if name == layer_name(OTHER) => Ok(Value::from(KEY_DRIFTED.replace(KEY_DRIFTED.get() + 1))),
                _ => layer_tree(session, Value::Null, given(params, "layer")),
            }),
            // Fails without the `value` it requires, which only the widened sends give.
            keyed("probe.valued", "{layer?, value}", |session, params| match params.get("value") {
                Some(_) => rotate(session, params, &["comp", "merge"]),
                None => Err(EngineError::Other("missing `value`".to_string())),
            }),
            // Edits the text of the layers it is given through the engine's own `layer.setText`, which changes
            // nothing on a layer that holds no text: of the session's layers, only the second does.
            keyed("probe.texted", "{layers?, text?}", |session, params| {
                session.execute("layer.setText", Value::Object(handed(params, &["comp", "layers", "text"])))
            }),
            // Acts in the composition `comp` names, but in the active one when given a `value`.
            keyed("probe.optional", "{layer?, value?}", |session, params| match params.get("value") {
                Some(_) => rotate(session, params, &[]),
                None => rotate(session, params, &["comp"]),
            }),
            // Requires a `name` its text leaves untyped, and reads it as a text alone.
            keyed("probe.titled", "{layer?, name}", |session, params| match params.get("name").and_then(Value::as_str) {
                Some(_) => rotate(session, params, &["comp"]),
                None => Err(EngineError::Other("missing `name`".to_string())),
            }),
        ]
    }

    /// What the probe reads, over the whole test registry, of its command `id`.
    fn finding_of(id: &str) -> Finding {
        let probe = read(&registry(), test_door).unwrap();
        probe.findings.into_iter().find(|finding| finding.id == id).unwrap()
    }

    fn verdict_of(id: &str) -> Verdict {
        finding_of(id).verdict
    }

    /// The three readings of the test registry's command `id`.
    fn sends_of(id: &str) -> Sends {
        let spec = registry().into_iter().find(|spec| spec.id == id).unwrap();
        Snapshot::make().unwrap().sends(test_door, &spec, Given::Least).unwrap()
    }

    #[test]
    fn a_command_that_acts_in_the_composition_comp_names_reads_named() {
        assert_eq!(verdict_of("probe.named"), Verdict::Named);
    }

    #[test]
    fn a_command_that_acts_in_the_active_composition_whatever_comp_names_reads_active() {
        assert_eq!(verdict_of("probe.active"), Verdict::Active);
    }

    #[test]
    fn a_command_that_changes_only_what_is_outside_both_compositions_reads_neither() {
        assert_eq!(verdict_of("probe.neither"), Verdict::Neither);
    }

    /// The session holds a selection in each composition, so a command that acts on the selection of
    /// the composition it names has something to act on in the named send too.
    #[test]
    fn a_command_that_acts_on_the_named_compositions_selection_reads_named() {
        assert_eq!(verdict_of("probe.selection"), Verdict::Named);
    }

    /// An undo of the shared setup reads alike in the named and the active send, so a rule that took
    /// equal readings there for the named composition would mark it so; it acts in neither, which only
    /// the control shows.
    #[test]
    fn an_undo_of_the_shared_setup_reads_neither_though_its_named_and_active_sends_are_equal() {
        let sends = sends_of("probe.undo");
        assert_eq!(sends.named, sends.active, "the undo reads alike in the named and the active send");
        assert_eq!(verdict_of("probe.undo"), Verdict::Neither);
    }

    #[test]
    fn a_command_every_send_of_which_fails_is_undecided_with_its_error() {
        let why = "every send failed, so it needs what the probe session lacks: needs a footage layer";
        assert_eq!(verdict_of("probe.failing"), Verdict::Undecided(why.to_string()));
        assert_eq!(finding_of("probe.failing").fold, Fold::Undecided("its send failed: needs a footage layer".to_string()));
    }

    /// A command whose readings differ when its sends are made again says nothing of `comp` by how its
    /// sends differ.
    #[test]
    fn a_command_whose_readings_do_not_repeat_is_undecided() {
        assert_eq!(verdict_of("probe.unrepeatable"), Verdict::Undecided(UNREPEATED.to_string()));
    }

    /// Two rounds that read alike are not enough: a reading of the machine's state can repeat once by
    /// chance, so a command whose readings part in a later round is undecided too.
    #[test]
    fn a_command_whose_readings_part_after_two_rounds_is_undecided() {
        assert_eq!(verdict_of("probe.drifting"), Verdict::Undecided(UNREPEATED.to_string()));
    }

    #[test]
    fn a_command_that_changes_and_answers_nothing_is_undecided() {
        assert_eq!(verdict_of("probe.idle"), Verdict::Undecided("no send of it changed or answered anything".to_string()));
    }

    #[test]
    fn a_command_that_refuses_a_composition_that_is_not_active_is_undecided_with_its_refusal() {
        let why = "it refused `comp` naming a composition that is not active: `comp` must be the active composition";
        assert_eq!(verdict_of("probe.refusing"), Verdict::Undecided(why.to_string()));
    }

    #[test]
    fn a_command_that_runs_only_with_comp_is_undecided_with_its_failure_without() {
        assert_eq!(verdict_of("probe.needing"), Verdict::Undecided("it fails without `comp` and runs with it: no composition named".to_string()));
    }

    /// A command whose project follows `comp` while its editor state follows the active composition is
    /// undecided, and its reason says where each part read.
    #[test]
    fn a_command_whose_project_and_state_read_apart_is_undecided_naming_each() {
        assert_eq!(verdict_of("probe.split"), Verdict::Undecided("its answer and project read named, its editor state active".to_string()));
    }

    /// A command whose editor state differs between rounds, though its answer and project repeat and its
    /// step folds under `merge`, is undecided for folding too, with the same reason, and the report lists
    /// it under no fold: readings that do not repeat show nothing, of `merge` as of `comp`.
    #[test]
    fn a_command_whose_readings_do_not_repeat_is_undecided_for_folding_too() {
        let restless = finding_of("probe.restless");
        assert_eq!((restless.verdict, restless.fold), (Verdict::Undecided(UNREPEATED.to_string()), Fold::Undecided(UNREPEATED.to_string())));
        let report = read(&registry(), test_door).unwrap().report();
        let folds = report.lines().find_map(|line| line.strip_prefix("folds its steps under one `merge` key: ")).unwrap();
        assert!(!folds.split(", ").any(|id| id == "probe.restless"), "{folds}");
    }

    /// The bound: a command the confinement refuses outright is never sent (its test command panics if
    /// it is), and reads as refused.
    #[test]
    fn a_command_the_confinement_refuses_is_never_sent_and_is_undecided() {
        let refused = finding_of("script.run");
        assert_eq!((refused.verdict, refused.fold), (Verdict::Undecided(REFUSED.to_string()), Fold::Undecided(REFUSED.to_string())));
    }

    /// A command that hands `merge` on folds its step into the setup's step made under the same key, so
    /// one undo takes both back; the same command that drops it stands apart, which shows only that it
    /// did not fold this time.
    #[test]
    fn a_command_that_folds_under_merge_reads_folds_and_one_that_stands_apart_is_undecided() {
        assert_eq!(finding_of("probe.named").fold, Fold::Folds);
        let apart = "its step under `merge` stood apart from the setup's step made under the same key";
        assert_eq!(finding_of("probe.active").fold, Fold::Undecided(apart.to_string()));
    }

    /// The `merge` reading of a command that changes nothing, does otherwise under `merge`, or leaves
    /// nothing to undo, is undecided, with that reason.
    #[test]
    fn a_command_whose_folding_cannot_show_is_undecided_with_its_reason() {
        let fold = |id: &str| finding_of(id).fold;
        let nothing = "its send changed nothing in the project, so it made no step to fold";
        assert_eq!(fold("probe.idle"), Fold::Undecided(nothing.to_string()));
        assert_eq!(fold("probe.mergeOther"), Fold::Undecided("under `merge` it did otherwise than without it".to_string()));
        assert!(matches!(fold("probe.forgets"), Fold::Undecided(why) if why.starts_with("its step cannot be undone: ")));
    }

    /// The named send of a command that acts in the active composition: the composition `comp` names is
    /// as the snapshot holds it, and the active one is not.
    #[test]
    fn the_named_send_of_a_command_that_acts_in_the_active_composition_leaves_the_named_one_unchanged() {
        let snapshot = Snapshot::make().unwrap();
        let spec = registry().into_iter().find(|spec| spec.id == "probe.active").unwrap();
        let sends = snapshot.sends(test_door, &spec, Given::Least).unwrap();
        let item = |project: &Value, id: ItemId| project.pointer(&format!("/items/{}", id.0)).cloned().unwrap();
        assert_eq!(item(&sends.named.project, snapshot.target), item(&snapshot.before, snapshot.target), "the named composition changed");
        assert_ne!(item(&sends.named.project, snapshot.other), item(&snapshot.before, snapshot.other), "the active composition did not change");
    }

    /// The probe's worker as this crate's tests start it ([`child`]): it is given its run folder as the
    /// test binary's last argument.
    #[test]
    #[ignore = "the worker the tests' probe starts, in the run folder its parent made"]
    fn the_worker_of_the_tests() {
        work(&std::env::args_os().last().into_iter().collect::<Vec<_>>()).unwrap();
    }

    /// A fresh folder of this test's, named `name`, to stand for the system's temporary folder: its name
    /// holds a `$` and a `"`, which a child reads as data, never as part of its program.
    fn temporary(name: &str) -> PathBuf {
        let temp = std::env::temp_dir().join(format!("craftbridge-probe-test-{name}-{}", std::process::id())).join("temp-$HOME-\"q");
        let _ = std::fs::remove_dir_all(temp.parent().unwrap());
        std::fs::create_dir_all(&temp).unwrap();
        temp
    }

    /// A child for [`contained`]: it fails with 9 unless its temporary folder lies in the run folder it is
    /// given (`$1`), and with 8 if that folder holds `held.txt`, as no folder the run made does; then it
    /// makes a folder in its temporary folder, as a command past the confinement would, and runs `end`.
    fn sh(end: &str) -> Command {
        let script = format!("case \"$TMPDIR\" in \"$1\"/*) ;; *) exit 9 ;; esac; [ ! -e \"$1/held.txt\" ] || exit 8; mkdir \"$TMPDIR/Logs\"; {end}");
        let mut child = Command::new("sh");
        child.args(["-c", &script, "sh"]);
        child
    }

    /// Whether `done` holds within 30 s, so a test that waits for something waits a bounded while.
    fn soon(done: impl FnMut() -> bool) -> bool {
        craftbridge_process::poll_until(std::time::Duration::from_secs(30), done)
    }

    /// A child that succeeds, writing no findings.
    fn succeeding() -> Command {
        sh(&format!("printf '{{\"findings\":[]}}' > \"$1/{FINDINGS}\""))
    }

    /// The names in `folder`, in order.
    fn names_in(folder: &Path) -> Vec<String> {
        let mut names: Vec<String> = std::fs::read_dir(folder).unwrap().map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned()).collect();
        names.sort();
        names
    }

    /// A FIFO at `path`.
    fn fifo(path: &Path) {
        assert!(Command::new("mkfifo").arg(path).status().unwrap().success(), "no FIFO at {path:?}");
    }

    /// Everything under `folder`, in order: each path, what kind of file it is, and a regular file's text.
    /// It opens no FIFO, so reading it waits on nothing.
    fn tree(folder: &Path) -> Vec<(PathBuf, String, String)> {
        let mut found = Vec::new();
        for entry in std::fs::read_dir(folder).unwrap() {
            let path = entry.unwrap().path();
            let kind = std::fs::symlink_metadata(&path).unwrap().file_type();
            if kind.is_dir() {
                found.push((path.clone(), "folder".to_string(), String::new()));
                found.extend(tree(&path));
            } else if kind.is_file() {
                found.push((path.clone(), "file".to_string(), std::fs::read_to_string(&path).unwrap()));
            } else {
                found.push((path, format!("{kind:?}"), String::new()));
            }
        }
        found.sort();
        found
    }

    /// Another user's things in `temp`, each named as a run folder is: a folder whose `lock` and `stamp`
    /// are FIFOs, a FIFO, a file, and a folder of files named `lock`, `stamp` and `held.txt`. Returns the
    /// FIFOs.
    fn others(temp: &Path) -> Vec<PathBuf> {
        let (fifos, files) = (temp.join(format!("{RUN}1-1-1")), temp.join(format!("{RUN}4-4-4")));
        std::fs::create_dir(&fifos).unwrap();
        std::fs::create_dir(&files).unwrap();
        for name in ["lock", "stamp", "held.txt"] {
            std::fs::write(files.join(name), format!("another's {name}\n")).unwrap();
        }
        std::fs::write(temp.join(format!("{RUN}3-3-3")), "another's file\n").unwrap();
        let made = vec![fifos.join("lock"), fifos.join("stamp"), temp.join(format!("{RUN}2-2-2"))];
        for each in &made {
            fifo(each);
        }
        made
    }

    /// A run's folder goes as the reading ends, with what the child wrote in its temporary folder, whether
    /// the child succeeds or fails.
    #[test]
    fn a_run_folder_goes_with_what_its_child_wrote_however_the_child_ends() {
        let temp = temporary("ends");
        assert_eq!(contained(&mut succeeding(), &temp), Ok(Probe { findings: vec![] }));
        assert_eq!(names_in(&temp), Vec::<String>::new(), "the run left its folder");
        let failing = contained(&mut sh("echo gone >&2; exit 3"), &temp);
        assert!(failing.as_ref().is_err_and(|error| error.starts_with("the probe's child ended with exit status: 3: gone")), "{failing:?}");
        assert_eq!(names_in(&temp), Vec::<String>::new(), "the failed run left its folder");
        std::fs::remove_dir_all(temp.parent().unwrap()).unwrap();
    }

    /// A run folder is open to its user alone, as `mkdtemp` makes one.
    #[test]
    fn a_run_folder_is_open_to_its_user_alone() {
        let temp = temporary("mode");
        let run = new_run(&temp).unwrap();
        assert_eq!(std::os::unix::fs::PermissionsExt::mode(&std::fs::metadata(&run).unwrap().permissions()) & 0o777, 0o700);
        std::fs::remove_dir_all(temp.parent().unwrap()).unwrap();
    }

    /// A run opens, reads and removes nothing in the temporary folder but its own folder: another's things
    /// there named as run folders are stay as they were, a folder whose `lock` and `stamp` are FIFOs among
    /// them, which an open or a read would wait on for ever, and the run works in a folder of its own. The
    /// run is given 10 s; one that waits on a FIFO fails, and is let go by the test opening each FIFO
    /// itself, for at most 30 s more, so it does not outlive the test.
    #[test]
    fn a_run_opens_reads_and_removes_nothing_but_its_own_folder() {
        let temp = temporary("others");
        let fifos = others(&temp);
        let before = tree(&temp);
        let (sent, received) = std::sync::mpsc::channel();
        let given = temp.clone();
        let reading = std::thread::spawn(move || sent.send(contained(&mut succeeding(), &given)));
        let mut read = received.recv_timeout(std::time::Duration::from_secs(10)).ok();
        let waited = read.is_none();
        for _ in 0..300 {
            if read.is_some() {
                break;
            }
            for each in &fifos {
                let _ = std::fs::OpenOptions::new().read(true).write(true).open(each);
            }
            read = received.recv_timeout(std::time::Duration::from_millis(100)).ok();
        }
        assert!(read.is_some(), "the run never ended");
        reading.join().unwrap().unwrap();
        assert!(!waited, "the run waited on a FIFO of another's");
        assert_eq!(read, Some(Ok(Probe { findings: vec![] })));
        assert_eq!(tree(&temp), before, "another's things were touched");
        std::fs::remove_dir_all(temp.parent().unwrap()).unwrap();
    }

    /// What `reads` returns while the FIFO whose second link is `link` hands its first reader `text`, and
    /// ends that reader's read only once `then` has run: so `then` runs at exactly the step where the code
    /// under test reads the FIFO. Every wait ends: the writer waits 30 s for `link` to stand, and a `reads`
    /// that never reads the FIFO leaves this to read it through `link` itself.
    fn read_behind<R>(link: &Path, text: Vec<u8>, then: impl FnOnce() + Send + 'static, reads: impl FnOnce() -> R) -> R {
        let opened = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let writer = {
            let (opened, link) = (Arc::clone(&opened), link.to_path_buf());
            std::thread::spawn(move || {
                if soon(|| link.exists()) {
                    let mut fifo = std::fs::OpenOptions::new().write(true).open(&link).unwrap();
                    opened.store(true, std::sync::atomic::Ordering::SeqCst);
                    std::io::Write::write_all(&mut fifo, &text).unwrap();
                    then();
                }
            })
        };
        let read = reads();
        if !opened.load(std::sync::atomic::Ordering::SeqCst) && link.exists() {
            let _ = std::fs::read_to_string(link);
        }
        writer.join().unwrap();
        read
    }

    /// A run's own folder that another takes away while the run reads its findings leaves the reading
    /// whole: the run's removal counts it removed. The child makes its findings a FIFO, with a second
    /// link in `$LINKS` and its run folder's path beside it, so the folder goes at exactly that step
    /// ([`read_behind`]).
    #[test]
    fn a_run_folder_that_goes_while_its_run_reads_leaves_the_reading_whole() {
        let temp = temporary("goes");
        let links = temp.parent().unwrap().to_path_buf();
        let mut child = sh(&format!("printf '%s' \"$1\" > \"$LINKS/run\"; mkfifo \"$1/{FINDINGS}\" && ln \"$1/{FINDINGS}\" \"$LINKS/{FINDINGS}\""));
        child.env("LINKS", &links);
        let named = links.join("run");
        let read = read_behind(
            &links.join(FINDINGS),
            b"{\"findings\":[]}".to_vec(),
            move || {
                if let Ok(run) = std::fs::read_to_string(named) {
                    let _ = std::fs::remove_dir_all(run);
                }
            },
            || contained(&mut child, &temp),
        );
        assert_eq!(read, Ok(Probe { findings: vec![] }));
        assert_eq!(names_in(&temp), Vec::<String>::new(), "the run left its folder");
        std::fs::remove_dir_all(&links).unwrap();
    }

    /// The worker refuses, writing nothing, when it is not given a folder named as a run folder is with its
    /// temporary folder inside it, and says what it needs. Its run folder is one of its own, as every run's
    /// is.
    #[test]
    fn the_worker_refuses_to_run_outside_a_run_folder_its_parent_made() {
        let needs = "`probe-worker` is the probe's worker, which only `surface` starts: it runs given the run folder its parent made, `craftbridge-probe-run-…`, with its temporary folder inside it";
        let temp = temporary("worker");
        let run = new_run(&temp).unwrap();
        for args in [vec![], vec![OsString::from("/")], vec![temp.clone().into_os_string()], vec![run.clone().into_os_string(), OsString::from("more")]] {
            assert_eq!(work(&args), Err(needs.to_string()), "{args:?}");
        }
        // A run folder that stands, given while this process's temporary folder lies outside it, is
        // refused on that clause alone.
        assert_eq!(work(&[run.into_os_string()]), Err(needs.to_string()));
        std::fs::remove_dir_all(temp.parent().unwrap()).unwrap();
    }

    /// The report says what the probe read in these words: the counts, the two lists of where commands
    /// act, every undecided command with its reason, what folds and what is undecided of that, and every key
    /// read with no forms in its piece, those read as references with what they name and the rest with
    /// why each stays JSON.
    #[test]
    fn the_report_lists_each_verdict_and_every_undecided_command_with_its_reason() {
        let key = |name: &str, taken: Taken| KeyFinding { name: name.to_string(), taken };
        let finding = |id: &str, verdict: Verdict, fold: Fold, keys: Vec<KeyFinding>| Finding { id: id.to_string(), verdict, fold, keys };
        let unknown = || Fold::Undecided("its send failed".to_string());
        let probe = Probe {
            findings: vec![
                finding("a.named", Verdict::Named, Fold::Folds, vec![key("layers", Taken::Reference { item: ItemKind::Layer, list: true })]),
                finding("b.active", Verdict::Active, unknown(), vec![]),
                finding("c.neither", Verdict::Neither, Fold::Folds, vec![key("time", Taken::Otherwise("it reads no reference".to_string()))]),
                finding("d.undecided", Verdict::Undecided("every send failed".to_string()), unknown(), vec![]),
                finding(
                    "e.named",
                    Verdict::Named,
                    unknown(),
                    vec![key("comp", Taken::Reference { item: ItemKind::Composition, list: false }), key("merge", Taken::Otherwise("not read".to_string()))],
                ),
            ],
        };
        let lines = [
            "the probe read 5 commands: 2 act in the composition `comp` names, 1 in the active composition, 1 in neither, 1 undecided; 2 fold their steps under one `merge` key, 3 undecided",
            "acts in the composition `comp` names: a.named, e.named",
            "acts in the active composition: b.active",
            "undecided where it acts:",
            "  d.undecided: every send failed",
            "folds its steps under one `merge` key: a.named, c.neither",
            "undecided whether it folds:",
            "  b.active: its send failed",
            "  d.undecided: its send failed",
            "  e.named: its send failed",
            "the probe read 4 keys whose piece names no forms: 2 read as references, 2 stay JSON",
            "read as a reference: a.named `layers` (a list of layers), e.named `comp` (a composition)",
            "stays JSON:",
            "  c.neither `time`: it reads no reference",
            "  e.named `merge`: not read",
        ];
        assert_eq!(probe.report(), lines.join("\n"));
    }

    /// A key the command reads through the engine's layer resolver, as one reference or as a list of them,
    /// or through its composition resolver, reads every form naming the snapshot's layer, or its target
    /// composition, alike and the name no item has otherwise, and is read as that kind of reference.
    #[test]
    fn a_key_the_engine_resolves_as_a_layer_or_a_composition_is_read_as_that_reference() {
        let taken = |id: &str, key: &str| finding_of(id).key(key).cloned();
        assert_eq!(taken("probe.layer", "layer"), Some(Taken::Reference { item: ItemKind::Layer, list: false }));
        assert_eq!(taken("probe.layers", "layers"), Some(Taken::Reference { item: ItemKind::Layer, list: true }));
        assert_eq!(taken("probe.comp", "comp"), Some(Taken::Reference { item: ItemKind::Composition, list: false }));
    }

    /// A command that takes a layer under `layer` and a list under `layers` reads the list first, so each
    /// key is sent without the probe's own argument for the other, which would stand in for it, and both
    /// are read as the references they are.
    #[test]
    fn each_of_the_two_layer_keys_is_sent_without_the_other() {
        let finding = finding_of("probe.layersFirst");
        assert_eq!(finding.key("layer"), Some(&Taken::Reference { item: ItemKind::Layer, list: false }));
        assert_eq!(finding.key("layers"), Some(&Taken::Reference { item: ItemKind::Layer, list: true }));
    }

    /// A key read as an id alone reads one form otherwise than another; a key the command does not read
    /// reads every form as it reads a name no item has; a command that fails alike whatever the key names
    /// says nothing of it. Each is read otherwise, with that reason.
    #[test]
    fn a_key_read_otherwise_is_read_otherwise_with_the_reason() {
        let why = |id: &str| finding_of(id).key("layer").cloned();
        let id_only = "naming a layer by its `place` form reads otherwise than by its `number` form; naming a composition by its `name` form reads otherwise than by its `number` form";
        assert_eq!(why("probe.idOnly"), Some(Taken::Otherwise(id_only.to_string())));
        let unread = "naming a layer by its `number` form reads as naming nothing; naming a composition by its `number` form reads as naming nothing";
        assert_eq!(why("probe.unread"), Some(Taken::Otherwise(unread.to_string())));
        assert_eq!(why("probe.failingKey"), Some(Taken::Otherwise("it fails alike whatever the key names: needs a camera layer".to_string())));
    }

    /// A key of a command whose background work has ended by the time it answers on every send, on none,
    /// or on the first alone, reads the same each way, as the layer it names: the work goes to the probe's
    /// worker, which never runs it, so when a thread would have ended it reaches nothing the probe reads.
    #[test]
    fn a_key_reads_alike_whenever_the_commands_background_work_ends() {
        let spec = keyed("probe.background", "{layer?}", background);
        let layer = |ends_before: fn(u64) -> bool| {
            BACKGROUND.set((0, ends_before));
            read(std::slice::from_ref(&spec), test_door).unwrap().finding("probe.background").and_then(|finding| finding.key("layer").cloned())
        };
        let reference = Some(Taken::Reference { item: ItemKind::Layer, list: false });
        assert_eq!(layer(|_| false), reference, "the work ends after every answer");
        assert_eq!(layer(|_| true), reference, "the work ends before every answer");
        assert_eq!(layer(|send| send == 0), reference, "the work ends before the first answer and after every other");
    }

    /// At the pin, `track.warpStabilizer` and `track.camera` start an analysis and answer its progress; each
    /// hands it to the probe's worker, so no send leaves it running on a thread of the session's own, and
    /// each reads its `layer` as the layer it names.
    #[test]
    fn the_engines_analyses_go_to_the_probes_worker_and_read_their_layer_as_a_layer() {
        let snapshot = Snapshot::make().unwrap();
        let idle = snapshot.idle().unwrap();
        for id in ["track.warpStabilizer", "track.camera"] {
            let spec = command_specs().iter().find(|spec| spec.id == id).unwrap();
            let (mut backend, reading) = snapshot.send(engine_door, spec, snapshot.other, Value::Object(arguments(spec, Given::Least))).unwrap();
            assert!(reading.answer.as_ref().is_ok_and(|answer| answer["running"] == true), "{id} started no analysis: {:?}", reading.answer);
            let session = backend.session().unwrap();
            assert!(session.warp_job.is_none() && session.camera_job.is_none(), "{id} runs its analysis on a thread of the session's own");
            assert_eq!(session.offloaded.len(), 1, "{id} handed the worker no analysis");
            let read = snapshot.finding(engine_door, spec, &idle).unwrap();
            assert_eq!(read.key("layer"), Some(&Taken::Reference { item: ItemKind::Layer, list: false }), "{id}");
        }
    }

    /// The keys of a command whose sends do not repeat, or which the confinement refuses and so is never
    /// sent, are read otherwise for that reason, and so is a key whose own sends read otherwise when made
    /// again. A command whose text names no key with no forms has no key read.
    #[test]
    fn a_key_whose_sends_do_not_repeat_or_are_never_made_is_read_otherwise_for_that_reason() {
        let taken = |id: &str| finding_of(id).keys;
        let only = |why: &str| vec![KeyFinding { name: "layer".to_string(), taken: Taken::Otherwise(why.to_string()) }];
        assert_eq!(taken("probe.unrepeatable"), only(UNREPEATED));
        assert_eq!(taken("probe.keyDrifting"), only(UNREPEATED));
        assert_eq!(taken("script.run"), only(REFUSED));
        assert_eq!(taken("probe.named"), Vec::new());
    }

    /// Each composition holds two layers, each with its opacity keyed as the composition's keys say: the
    /// solid the first sends name, at the top and holding no effect, and under it a text layer holding the
    /// first two effects the engine lists, the last of which the widened sends name. The snapshot keeps no
    /// record of the last of them as the effect last applied.
    #[test]
    fn each_composition_holds_a_keyed_solid_above_a_keyed_text_layer_holding_the_engines_first_two_effects() {
        let snapshot = Snapshot::make().unwrap();
        let listed = Session::default().execute("effect.list", json!({})).unwrap();
        let first: Vec<String> = listed.as_array().unwrap().iter().take(2).map(|effect| effect["id"].as_str().unwrap().to_string()).collect();
        assert_eq!((&snapshot.effect, snapshot.layers, &snapshot.state.last_effect), (&first[1], 2, &None));
        let effects = |layer: &Layer| layer.effects().map(|effects| effects.groups().map(|effect| effect.match_id.clone()).collect::<Vec<_>>()).unwrap();
        let keyed = |layer: &Layer| layer.props.prop(OPACITY).unwrap().keys.len();
        for (comp, name, keys) in [(snapshot.target, TARGET, 2), (snapshot.other, OTHER, 3)] {
            let layers: Vec<&Layer> = snapshot.project.comp(comp).unwrap().layers.iter().collect();
            let [solid, text] = layers[..] else { panic!("{name} holds {} layers", layers.len()) };
            assert_eq!((solid.name.clone(), effects(solid), keyed(solid)), (layer_name(name), Vec::new(), keys), "{name}'s first layer");
            assert!(matches!(text.source, LayerSource::Text), "{name}'s second layer holds no text");
            assert_eq!((effects(text), keyed(text)), (first.clone(), keys), "{name}'s second layer");
        }
    }

    /// A command that fails without a key it requires, which the first sends leave out, is sent again with
    /// every key it requires, and its verdict and folding are read from those sends: it acts in the
    /// composition `comp` names, and folds its steps under `merge`.
    #[test]
    fn a_command_that_needs_a_key_it_requires_is_read_from_the_widened_sends() {
        let valued = finding_of("probe.valued");
        assert_eq!((valued.verdict, valued.fold), (Verdict::Named, Fold::Folds));
    }

    /// A command that reads a key its text leaves untyped as a text alone, which the number the widened
    /// sends give it first is not, is sent again with a text.
    #[test]
    fn a_command_that_reads_an_untyped_key_as_a_text_is_read_given_a_text() {
        assert_eq!(verdict_of("probe.titled"), Verdict::Named);
    }

    /// The widened sends give each key a command requires a value of the type its piece gives, and one of
    /// each [`Untyped`] kind where it gives none; a key the command does not require is left out unless it
    /// names what the session holds.
    #[test]
    fn the_widened_arguments_give_each_required_key_a_value_of_its_type() {
        let spec = keyed(
            "probe.typed",
            "{a: bool, b: string, c: [x,y], d: [x,y,z], e: [r,g,b]|#hex, f: n, g: on|off, h: id|name, i: [id|name], j, k?, value?, text?, effect?}",
            |_, _| Ok(Value::Null),
        );
        let typed = json!({"a": true, "b": NOWHERE, "c": [1, 1], "d": [1, 1, 1], "e": [1, 1, 1], "f": 1, "g": "on", "h": 1, "i": [1], "effect": "an effect", "text": NOWHERE});
        for (untyped, value) in [(Untyped::Number, json!(1)), (Untyped::Text, json!(NOWHERE))] {
            let mut expected = typed.as_object().unwrap().clone();
            expected.extend([("j".to_string(), value.clone()), ("value".to_string(), value)]);
            assert_eq!(arguments(&spec, Given::Every { place: ONE, effect: "an effect", untyped }), expected, "{untyped:?}");
        }
        assert_eq!(Value::Object(arguments(&spec, Given::Least)), json!({"g": "on"}), "the first sends give a required key only an enum's word");
    }

    /// A command that changes nothing on the session's first layer, which holds no text, is sent again
    /// naming the second, which does.
    #[test]
    fn a_command_that_acts_only_on_the_second_layer_is_read_naming_it() {
        assert_eq!(verdict_of("probe.texted"), Verdict::Named);
    }

    /// A command its first sends decide is never sent again, so what wider arguments read never takes the
    /// place of what fewer read: given a `value`, the command would act in the active composition.
    #[test]
    fn a_command_its_first_sends_decide_is_not_sent_again() {
        assert_eq!(verdict_of("probe.optional"), Verdict::Named);
    }

    /// The keys of a command the widened sends decide are read with the first sends' arguments, as every
    /// command's are, so how many arguments a verdict took never changes a key's type.
    #[test]
    fn the_keys_of_a_command_the_widened_sends_decide_are_read_with_the_first_arguments() {
        let why = "it fails alike whatever the key names: missing `value`";
        assert_eq!(finding_of("probe.valued").key("layer"), Some(&Taken::Otherwise(why.to_string())));
    }

    /// The widened sends give every key a command's text requires, but `comp` and `merge`, which are the
    /// sends' own, whichever kind of value they give a key its piece leaves untyped.
    #[test]
    fn the_widened_arguments_give_every_key_a_command_requires() {
        for (spec, untyped) in command_specs().iter().flat_map(|spec| Untyped::EACH.map(|untyped| (spec, untyped))) {
            let given = arguments(spec, Given::Every { place: ONE, effect: "an effect", untyped });
            for key in crate::surface::named_keys(spec).into_iter().filter(|key| key.required && ![COMP, MERGE].contains(&key.name.as_str())) {
                assert!(given.contains_key(&key.name), "the widened sends given {untyped:?} leave out `{}`, which `{}` requires", key.name, spec.id);
            }
        }
    }
}
