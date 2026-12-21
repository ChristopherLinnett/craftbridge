//! Which composition each command of the pinned registry acts in, and which commands fold their steps
//! under one `merge` key, read by running each command on a confined headless session. EffectCraft
//! accepts `comp` and `merge` on every command whose params text is a key list
//! (`crates/engine/src/cmd/schema.rs`:101-121), and whether a command reads them is decided inside the
//! command's own code, so the probe asks the command, as [`crate::refused`] asks the confinement.
//!
//! - **The session.** Two compositions made through the engine's own commands, each with a solid layer
//!   whose opacity is keyed, that layer and its keys selected, and the playhead inside the layer. They
//!   differ in name, size and keys, so what a command reads or makes in one differs from what it reads
//!   or makes in the other. The *target* is made first and the *other* last, so the other is active,
//!   and the setup's last step sets the other's rotation under the key [`MERGE_KEY`].
//! - **The sends.** Each command is sent from that snapshot, each time on a session of its own: the
//!   *named* send, where `comp` names the target while the other is active; the *active* send, where
//!   the target is active and no `comp` is given; and the *control*, where the other is active and no
//!   `comp` is given. The first two alone cannot tell a command that acts in the target from one that
//!   acts in neither: an undo of the shared setup, a change outside both compositions and an answer
//!   that reads neither are equal in both, and the control is what tells them apart. All three are made
//!   twice, and a command whose readings differ the second time (a clock, the process's own memory, a
//!   process-wide setting a send flips) is undecided, since its sends can differ for no reason of
//!   `comp`'s.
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
//!   nothing.
//! - **`merge`** ([`Fold`]): after the active send, one undo takes back that send's own step. Sent again
//!   with `merge` naming the key the setup's last step was made under, a command that folds its steps
//!   by the key folds its step into that one, and the same undo takes back the setup's step too.
//! - **The arguments.** A command is given only what [`arguments`] names for the keys it lists, so one
//!   that needs more fails in every send and is undecided, with the engine's own words for what it
//!   lacks.
//! - **The bound.** Every send goes through the confined backend, as an app's call does, confined to no
//!   folder: a command the confinement refuses outright is never sent, and one given a path, or writing
//!   where the confinement looks it up, fails in every send. The confinement checks the writes
//!   EffectCraft lists (`crates/automation/src/confine.rs`:133-162), so a command that writes where it
//!   names no path still writes there: Enable Logging opens its log in the system's temporary folder
//!   (`crates/engine/src/cmd/app_more.rs`:384-395), and a content-aware fill makes its output folder
//!   there (`crates/engine/src/cmd/content_fill.rs`:139-153). So the codegen reads the registry in a
//!   child process of its own ([`contained`]), whose temporary folder lies in a run folder of its own,
//!   made in the system's temporary folder and removed as the reading ends, and whatever a command
//!   writes past the confinement goes with it, which command it is apart. A stamp inside makes a folder
//!   the probe's, and a lock the child holds with its run keeps a later run off it while the child
//!   lives; a later run takes back only stamped run folders no one holds. Nothing is written beside the
//!   codegen. The temporary folder is the one place outside its roots a run of the probe was measured to
//!   write to.

use effectcraft_automation::Backend;
use effectcraft_engine::project::{ItemId, Project};
use effectcraft_engine::{CommandSpec, EditorState, History, Session, command_specs};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use std::ffi::OsString;
use std::fs::{File, OpenOptions};
use std::os::unix::fs::DirBuilderExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::Arc;

/// The key the shared setup's last step is made under, which a send that reads its folding names.
const MERGE_KEY: &str = "probe";

/// The reason given for a command whose sends read differently when sent again, of where it acts and of
/// whether it folds.
const UNREPEATED: &str = "its sends read differently when sent again, so its readings show nothing of what `comp` or `merge` does";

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

/// What the probe read of one command.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct Finding {
    pub(crate) id: String,
    pub(crate) verdict: Verdict,
    pub(crate) fold: Fold,
}

/// What the probe read of a registry, one finding for each command, by id.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct Probe {
    pub(crate) findings: Vec<Finding>,
}

impl Probe {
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
        lines.join("\n")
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

/// How the name of a run folder starts. The name only narrows the folders a run looks at in the system's
/// temporary folder: what makes a folder the probe's is its stamp ([`STAMP`]).
const RUN: &str = "craftbridge-probe-run-";

/// The file in a run folder whose first line, [`STAMP_LINE`], makes the folder the probe's. A run writes it
/// only once it holds the folder's lock.
const STAMP: &str = "stamp";

/// The first line of a run folder's stamp.
const STAMP_LINE: &str = "a run folder of the effects codegen's probe";

/// The file in a run folder whose lock the run holds and hands its worker.
const LOCK: &str = "lock";

/// The file in a run folder the worker writes its findings to.
const FINDINGS: &str = "findings.json";

/// How many names a run tries for its folder before it gives up: each is made of the process, a count and
/// the time, so a name another folder already holds is a rare meeting, and the next is new.
const NAMES: u32 = 8;

/// What the probe reads of the pinned registry, read by the child `child` starts in a run folder of its
/// own in `temp`, the system's temporary folder: the child is given the folder as its last argument and
/// the folder's lock file as its standard input, and runs with its temporary folder (`TMPDIR`) inside the
/// run folder.
///
/// The run makes its folder under a name no folder holds, then takes the system's lock on the lock file
/// inside and only then writes the stamp: a folder is the probe's once it holds the stamp, and by then its
/// lock is held. The child holds the same open lock file, so the lock is held until the child ends,
/// whatever ends the run. A run first takes back what an ended run left: the stamped run folders whose
/// lock it can take. It takes the lock before it reads the stamp, so it never removes a folder whose run
/// or worker still holds it, and never a folder without the stamp, whatever its name. As it ends, the
/// child's failure included, it removes its own folder, so nothing a command wrote there outlives the
/// reading (module docs). The child runs guarded, so it never outlives the codegen.
pub(crate) fn contained(child: &mut Command, temp: &Path) -> Result<Probe, String> {
    take_back(temp)?;
    let (run, lock) = new_run(temp)?;
    let read = read_in_child(child, &run, &lock);
    let removed = taken_away(&run).map_err(|error| format!("cannot remove the probe's run folder {}: {error}", run.display()));
    match (read, removed) {
        (Ok(probe), Ok(())) => Ok(probe),
        (Err(error), Ok(())) | (Ok(_), Err(error)) => Err(error),
        (Err(error), Err(left)) => Err(format!("{error}; and {left}")),
    }
}

/// Remove every run folder in `temp` that holds the probe's stamp and whose lock no one holds. A folder
/// without the stamp, one whose lock is held, and one that cannot be read, are left as they are: none of
/// them is an ended run's to take.
fn take_back(temp: &Path) -> Result<(), String> {
    let listed = std::fs::read_dir(temp).map_err(|error| format!("cannot read the temporary folder {}: {error}", temp.display()))?;
    for entry in listed {
        let entry = entry.map_err(|error| format!("cannot read the temporary folder {}: {error}", temp.display()))?;
        // A link is no run folder a run made, whatever it points at, so it is never followed.
        if !entry.file_name().to_str().is_some_and(|name| name.starts_with(RUN)) || !entry.file_type().is_ok_and(|kind| kind.is_dir()) {
            continue;
        }
        let run = entry.path();
        let Ok(lock) = File::open(run.join(LOCK)) else { continue };
        if lock.try_lock().is_ok() && stamped(&run) {
            taken_away(&run).map_err(|error| format!("cannot take back the probe's run folder {}: {error}", run.display()))?;
        }
    }
    Ok(())
}

/// Whether `run` holds the probe's stamp.
fn stamped(run: &Path) -> bool {
    std::fs::read_to_string(run.join(STAMP)).is_ok_and(|stamp| stamp.lines().next() == Some(STAMP_LINE))
}

/// Remove `run` whole, treating what is already gone as removed. A third party cleaning the system's
/// temporary folder can take an abandoned run folder away between a run listing it and taking it back,
/// and one of the run's own that vanished while it read is as cleaned as a removed one; failing the
/// reading then would lose what it read for a folder that is exactly where the run wanted it.
fn taken_away(run: &Path) -> std::io::Result<()> {
    match std::fs::remove_dir_all(run) {
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
        removed => removed,
    }
}

/// A new run folder in `temp`, made where nothing stood and open to this user alone, as `mkdtemp` makes
/// one, with its lock file locked, held for as long as the returned file is kept, and its stamp. Should a
/// step after the folder fail, the folder goes again.
fn new_run(temp: &Path) -> Result<(PathBuf, File), String> {
    static RUNS: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    for _ in 0..NAMES {
        let count = RUNS.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |since| since.as_nanos());
        let run = temp.join(format!("{RUN}{}-{count}-{now}", std::process::id()));
        match std::fs::DirBuilder::new().mode(0o700).create(&run) {
            Ok(()) => {
                return held_and_stamped(&run).map(|lock| (run.clone(), lock)).map_err(|error| match taken_away(&run) {
                    Ok(()) => error,
                    Err(left) => format!("{error}; and cannot remove {}: {left}", run.display()),
                });
            }
            Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {}
            Err(error) => return Err(format!("cannot make the probe's run folder {}: {error}", run.display())),
        }
    }
    Err(format!("found no name for the probe's run folder in {} that no folder holds, in {NAMES} tries", temp.display()))
}

/// Make the lock file in the new run folder `run`, take its lock, then write the stamp.
fn held_and_stamped(run: &Path) -> Result<File, String> {
    let (lock_file, stamp) = (run.join(LOCK), run.join(STAMP));
    let lock = OpenOptions::new().write(true).create_new(true).open(&lock_file).map_err(|error| format!("cannot make {}: {error}", lock_file.display()))?;
    lock.lock().map_err(|error| format!("cannot lock {}: {error}", lock_file.display()))?;
    std::fs::write(&stamp, format!("{STAMP_LINE}\n")).map_err(|error| format!("cannot write {}: {error}", stamp.display()))?;
    Ok(lock)
}

/// The run's lock file as a standard input for its child: the same open file, so the lock the system
/// keeps on it is the child's to hold too.
fn handed(lock: &File) -> Result<Stdio, String> {
    lock.try_clone().map(Stdio::from).map_err(|error| format!("cannot hand the probe's lock to its child: {error}"))
}

/// Run `child` with `run` as its last argument, `lock` as its standard input and its temporary folder
/// inside `run`, and read the findings it wrote there.
fn read_in_child(child: &mut Command, run: &Path, lock: &File) -> Result<Probe, String> {
    let (temp, findings) = (run.join("temp"), run.join(FINDINGS));
    std::fs::create_dir(&temp).map_err(|error| format!("cannot make {}: {error}", temp.display()))?;
    let output = craftbridge_process::guarded_output_reading(child.arg(run).env("TMPDIR", &temp), handed(lock)?)?;
    if !output.status.success() {
        return Err(format!("the probe's child ended with {}: {}", output.status, String::from_utf8_lossy(&output.stderr).trim()));
    }
    let text = std::fs::read_to_string(&findings).map_err(|error| format!("cannot read the probe's findings {}: {error}", findings.display()))?;
    serde_json::from_str(&text).map_err(|error| format!("the probe's findings {} do not read: {error}", findings.display()))
}

/// The worker's side of [`contained`]: given `args`, the one argument its parent hands it, read the pinned
/// registry and write what it read to the run folder. It refuses, writing nothing, unless that argument
/// is a run folder that holds the probe's stamp and its own temporary folder lies inside it: run any other
/// way, a command's writes past the confinement would land outside the folder a reading removes.
pub(crate) fn work(args: &[OsString]) -> Result<String, String> {
    let given = match args {
        [given] => Some(Path::new(given)),
        _ => None,
    };
    let Some(run) = given.filter(|run| stamped(run) && std::env::temp_dir().starts_with(run)) else {
        return Err(format!(
            "`{WORKER}` is the probe's worker, which only `surface` starts: it runs given the run folder its parent made, stamped as the probe's, with its temporary folder inside it"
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
            Finding { id: spec.id.to_string(), verdict: Verdict::Undecided(REFUSED.to_string()), fold: Fold::Undecided(REFUSED.to_string()) }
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
    if let (Err(error), Err(_), Err(_)) = (&control.answer, &named.answer, &active.answer) {
        return Verdict::Undecided(format!("every send failed, so it needs what the probe session lacks: {error}"));
    }
    if [control, named, active].iter().all(|reading| *reading == idle) {
        return Verdict::Undecided("no send of it changed or answered anything".to_string());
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
}

impl Snapshot {
    fn make() -> Result<Self, String> {
        let mut backend = confined(Session::default())?;
        let target = composition(&mut backend, "Target", [32, 18], &[(0.0, 25), (1.0, 40)])?;
        let other = composition(&mut backend, "Other", [48, 27], &[(0.0, 75), (0.25, 60), (1.0, 90)])?;
        let rotated = [("layer", "#1".into()), ("path", "transform/rotation".into()), ("value", 15.into()), ("merge", MERGE_KEY.into())];
        step(&mut backend, "prop.set", params(rotated))?;
        let session = backend.session().ok_or(NO_SESSION)?;
        let before = serialized(&session.project)?;
        Ok(Snapshot {
            project: session.project.clone(),
            saved: session.saved_project.clone(),
            history: session.history.clone(),
            state: session.state.clone(),
            target,
            other,
            before,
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

    /// The three sends of `spec` (module docs), twice over: the first round's readings and its active
    /// send's backend, and whether the second round read the same.
    fn sends(&self, door: Door, spec: &CommandSpec) -> Result<Sends, String> {
        let ([control, named, active], backend) = self.round(door, spec)?;
        let (again, _) = self.round(door, spec)?;
        let repeated = again.iter().eq([&control, &named, &active]);
        Ok(Sends { control, named, active, repeated, backend })
    }

    /// One round of the three sends of `spec`, read in the order control, named, active, and the active
    /// send's backend.
    fn round(&self, door: Door, spec: &CommandSpec) -> Result<([Reading; 3], Backend), String> {
        let args = arguments(spec);
        let mut named_args = args.clone();
        named_args.insert("comp".to_string(), Value::from(self.target.0));
        let (_, control) = self.send(door, spec, self.other, Value::Object(args.clone()))?;
        let (_, named) = self.send(door, spec, self.other, Value::Object(named_args))?;
        let (backend, active) = self.send(door, spec, self.target, Value::Object(args))?;
        Ok(([control, named, active], backend))
    }

    /// What the probe reads of `spec`, given the reading of a send of nothing.
    fn finding(&self, door: Door, spec: &CommandSpec, idle: &Reading) -> Result<Finding, String> {
        let sends = self.sends(door, spec)?;
        let verdict = classify(idle, &sends);
        // Readings that do not repeat show nothing of `merge` either: a fold read from them could list a
        // command that only seemed to fold.
        let Sends { active, backend, repeated, .. } = sends;
        let fold = match repeated {
            true => self.fold(door, spec, &active, backend)?,
            false => Fold::Undecided(UNREPEATED.to_string()),
        };
        Ok(Finding { id: spec.id.to_string(), verdict, fold })
    }

    /// Whether `spec`'s step folds under the setup's key (module docs), given its active send's reading
    /// and backend.
    fn fold(&self, door: Door, spec: &CommandSpec, active: &Reading, mut backend: Backend) -> Result<Fold, String> {
        if let Err(error) = &active.answer {
            return Ok(Fold::Undecided(format!("its send failed: {error}")));
        }
        if active.project == self.before {
            return Ok(Fold::Undecided("its send changed nothing in the project, so it made no step to fold".to_string()));
        }
        let mut args = arguments(spec);
        args.insert("merge".to_string(), Value::from(MERGE_KEY));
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
    /// Whether a second round of the sends read the same: readings that do not repeat (a clock, the
    /// process's own memory, a process-wide setting a send flips) cannot show what `comp` does.
    repeated: bool,
    backend: Backend,
}

/// What a backend says when it has no session of its own, which a headless one always has.
const NO_SESSION: &str = "the probe's headless backend has no session";

/// A headless backend over `session`, confined to no folder as [`crate::refused`] confines its own.
fn confined(session: Session) -> Result<Backend, String> {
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

/// Make a composition of `size` with a solid layer whose opacity has a key at each of `keys` (time,
/// value), select that layer and those keys, and stand its playhead at [`PLAYHEAD`]; it is active once
/// made.
fn composition(backend: &mut Backend, name: &str, size: [u32; 2], keys: &[(f64, u32)]) -> Result<ItemId, String> {
    let [width, height] = size;
    let made = step(
        backend,
        "comp.new",
        params([("name", name.into()), ("width", width.into()), ("height", height.into()), ("frameRate", 10.into()), ("duration", 1.into())]),
    )?;
    let id = made.get("comp").and_then(Value::as_u64).map(ItemId).ok_or_else(|| format!("`comp.new` answered {made}, with no `comp`"))?;
    step(backend, "layer.newSolid", params([("name", format!("{name} layer").into())]))?;
    let key = |time: f64| [("layer", "#1".into()), ("path", OPACITY.into()), ("time", time.into())];
    for (time, value) in keys {
        let [layer, path, time] = key(*time);
        step(backend, "prop.addKey", params([layer, path, time, ("value", (*value).into())]))?;
    }
    step(backend, "layer.select", params([("layers", vec!["#1"].into())]))?;
    let selected: Vec<Value> = keys.iter().map(|(time, _)| params(key(*time))).collect();
    step(backend, "keys.select", params([("keys", selected.into())]))?;
    step(backend, "time.set", params([("time", PLAYHEAD.into())]))?;
    Ok(id)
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

/// The probe's own arguments for the keys `spec` lists (its keys as the surface types them): the
/// first layer, by its place, which names a layer in either composition where an id names one in one
/// only; the opacity, which every layer has and whose keys the session holds; a small `delta`, without
/// which a command that shifts by it changes nothing; and the first word of a required `enum`. `comp`
/// and `merge` are the sends' own.
fn arguments(spec: &CommandSpec) -> Map<String, Value> {
    crate::surface::keys_of(spec)
        .into_iter()
        .filter_map(|key| {
            let value = match (key.name.as_str(), &key.values) {
                ("layer", _) => "#1".into(),
                ("layers", _) => vec!["#1"].into(),
                ("path", _) => OPACITY.into(),
                ("delta", _) => 0.1.into(),
                (_, Some(words)) if key.required => Value::from(words.first()?.as_str()),
                _ => return None,
            };
            Some((key.name, value))
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use effectcraft_engine::EngineError;
    use serde_json::json;

    /// The test registry's door: its commands are not the engine's, so each runs as its spec says.
    fn test_door(backend: &mut Backend, spec: &CommandSpec, params: Value) -> Result<Value, String> {
        let session = backend.session().ok_or(NO_SESSION)?;
        (spec.run)(session, &params).map_err(|error| error.to_string())
    }

    /// A command of the test registry running `run`.
    fn command(id: &'static str, run: effectcraft_engine::commands::Run) -> CommandSpec {
        CommandSpec {
            id,
            label: "A probe test command",
            menu: &[],
            shortcut: None,
            alt_shortcuts: &[],
            params: "{}",
            enabled: effectcraft_engine::commands::always,
            run,
            journal: true,
        }
    }

    /// Set the first layer's rotation, handing on from `given` the keys `kept` names: with `comp`, in the
    /// composition it names, else in the active one; with `merge`, under that key.
    fn rotate(session: &mut Session, given: &Value, kept: &[&str]) -> effectcraft_engine::Result<Value> {
        let mut params = json!({"layer": "#1", "path": "transform/rotation", "value": 30});
        for key in kept {
            if let (Some(value), Some(params)) = (given.get(key), params.as_object_mut()) {
                params.insert(key.to_string(), value.clone());
            }
        }
        session.execute("prop.set", params)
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

    /// One command of each kind the rule must tell apart; one of each kind it leaves undecided, for its
    /// reason; and one with the id of a command the confinement refuses outright, which must never be
    /// sent.
    fn registry() -> [CommandSpec; 15] {
        [
            command("probe.named", |session, params| rotate(session, params, &["comp", "merge"])),
            command("probe.active", |session, params| rotate(session, params, &[])),
            command("probe.neither", |session, _| session.execute("project.newFolder", json!({"name": "Probe folder"}))),
            command("probe.selection", rotate_selected),
            command("probe.undo", |session, _| session.execute("edit.undo", json!({}))),
            command("probe.failing", |_, _| Err(EngineError::Other("needs a footage layer".to_string()))),
            command("probe.unrepeatable", |_, _| Ok(Value::from(SENT.fetch_add(1, std::sync::atomic::Ordering::Relaxed)))),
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
            command("script.run", |_, _| panic!("a command the confinement refuses was sent")),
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
        Snapshot::make().unwrap().sends(test_door, &spec).unwrap()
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
        let sends = snapshot.sends(test_door, &spec).unwrap();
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
    /// given (`$1`), with 8 if that folder holds `held.txt`, and with 7 unless its standard input is a file,
    /// as the run's lock file is (macOS's `/dev/fd` names its own device, so `-ef` cannot match the two);
    /// then it makes a folder in its temporary folder, as a command past the confinement would, and runs
    /// `end`.
    fn sh(end: &str) -> Command {
        let script = format!(
            "case \"$TMPDIR\" in \"$1\"/*) ;; *) exit 9 ;; esac; [ ! -e \"$1/held.txt\" ] || exit 8; [ -f /dev/stdin ] || exit 7; mkdir \"$TMPDIR/Logs\"; {end}"
        );
        let mut child = Command::new("sh");
        child.args(["-c", &script, "sh"]);
        child
    }

    /// Whether `done` holds within 30 s. A lock let go is free only once no process holds a copy of the
    /// open file it was taken on, and a process another test's thread starts holds a copy of every open
    /// file of the test binary until it has started its program, so a lock let go can read as held for
    /// that moment, and a test that waits for one waits a bounded while.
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

    /// A run folder as an ended run would leave one, named `name` in `temp`: its lock file, its stamp when
    /// `stamped`, and a file of the run's.
    fn left(temp: &Path, name: &str, stamped: bool) -> PathBuf {
        let run = temp.join(name);
        std::fs::create_dir(&run).unwrap();
        std::fs::write(run.join(LOCK), "").unwrap();
        std::fs::write(run.join("held.txt"), "left by a run\n").unwrap();
        if stamped {
            std::fs::write(run.join(STAMP), format!("{STAMP_LINE}\n")).unwrap();
        }
        run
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

    /// A run takes back the stamped run folders an ended run left, whose lock no one holds, and nothing
    /// else: a folder with a run's name and a lock file but no stamp is another's and stays, as do a file
    /// of another's and a link with a run's name to a stamped folder, and a stamped folder whose lock is
    /// held, as a worker that outlived its run holds it, stays whole. The run works in a folder of its own.
    #[test]
    fn a_run_takes_back_only_the_stamped_run_folders_whose_lock_no_one_holds() {
        let temp = temporary("take-back");
        std::fs::write(temp.join("notes.txt"), "a file of another's\n").unwrap();
        let foreign = left(&temp, &format!("{RUN}1-2-3"), false);
        let abandoned = left(&temp, &format!("{RUN}4-5-6"), true);
        let live = left(&temp, &format!("{RUN}7-8-9"), true);
        let held = File::open(live.join(LOCK)).unwrap();
        held.try_lock().unwrap();
        let elsewhere = left(temp.parent().unwrap(), "elsewhere", true);
        std::os::unix::fs::symlink(&elsewhere, temp.join(format!("{RUN}0-0-0"))).unwrap();
        assert_eq!(contained(&mut succeeding(), &temp), Ok(Probe { findings: vec![] }));
        assert!(!abandoned.exists(), "the ended run's folder was not taken back");
        assert_eq!(names_in(&temp), [format!("{RUN}0-0-0"), format!("{RUN}1-2-3"), format!("{RUN}7-8-9"), "notes.txt".to_string()]);
        assert_eq!(names_in(&elsewhere), ["held.txt", "lock", "stamp"], "a link was followed");
        assert_eq!(names_in(&foreign), ["held.txt", "lock"], "another's folder was touched");
        assert_eq!(names_in(&live), ["held.txt", "lock", "stamp"], "a live run's folder was touched");
        drop(held);
        std::fs::remove_dir_all(temp.parent().unwrap()).unwrap();
    }

    /// A new run folder is open to its user alone, stamped, and its lock held while its run lives, so a
    /// run that meets it leaves it; once its run has let the lock go, a run takes it back.
    #[test]
    fn a_live_run_folder_is_left_and_an_ended_one_taken_back() {
        let temp = temporary("made");
        let (run, lock) = new_run(&temp).unwrap();
        assert!(stamped(&run));
        assert_eq!(std::os::unix::fs::PermissionsExt::mode(&std::fs::metadata(&run).unwrap().permissions()) & 0o777, 0o700, "the run folder is open to others");
        let other = File::open(run.join(LOCK)).unwrap();
        assert!(other.try_lock().is_err(), "a stamped folder's lock is free while its run lives");
        take_back(&temp).unwrap();
        assert!(run.exists(), "a live run's folder was taken back");
        drop(lock);
        drop(other);
        assert!(
            soon(|| {
                take_back(&temp).unwrap();
                !run.exists()
            }),
            "an ended run's folder was left"
        );
        std::fs::remove_dir_all(temp.parent().unwrap()).unwrap();
    }

    /// A run folder being made is never taken back, whenever another run meets it: once the folder stands,
    /// once its lock file stands unlocked (another's folder with a run's name reads the same), and once
    /// it is locked and stamped.
    #[test]
    fn a_run_folder_being_made_is_never_taken_back() {
        let temp = temporary("making");
        let run = temp.join(format!("{RUN}1-1-1"));
        std::fs::create_dir(&run).unwrap();
        take_back(&temp).unwrap();
        assert_eq!(names_in(&run), Vec::<String>::new(), "a folder just made was taken back");
        std::fs::write(run.join(LOCK), "").unwrap();
        take_back(&temp).unwrap();
        assert_eq!(names_in(&run), ["lock"], "a folder whose lock file is not yet locked was taken back");
        std::fs::remove_file(run.join(LOCK)).unwrap();
        let lock = held_and_stamped(&run).unwrap();
        take_back(&temp).unwrap();
        assert_eq!(names_in(&run), ["lock", "stamp"], "a folder its run holds was taken back");
        drop(lock);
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
                    let mut fifo = OpenOptions::new().write(true).open(&link).unwrap();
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

    /// What is already gone is taken back, not mourned: a third party cleaning the system's temporary
    /// folder can take an abandoned run folder away between a take-back reading its stamp and removing
    /// it, and the take-back still succeeds. The stamp is a FIFO here, with a second link outside the
    /// folder, so the folder goes at exactly that step ([`read_behind`]).
    #[test]
    fn a_run_folder_that_is_already_gone_is_taken_back() {
        let temp = temporary("gone");
        let run = left(&temp, &format!("{RUN}6-6-6"), false);
        let link = temp.parent().unwrap().join(STAMP);
        assert!(Command::new("mkfifo").arg(run.join(STAMP)).status().unwrap().success());
        std::fs::hard_link(run.join(STAMP), &link).unwrap();
        let gone = run.clone();
        let taken = read_behind(
            &link,
            format!("{STAMP_LINE}\n").into_bytes(),
            move || {
                let _ = std::fs::remove_dir_all(gone);
            },
            || take_back(&temp),
        );
        assert_eq!(taken, Ok(()));
        assert!(!run.exists(), "the run folder stands");
        std::fs::remove_dir_all(temp.parent().unwrap()).unwrap();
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

    /// The lock a run hands its child, as the child's standard input, is the child's to hold: it stays held
    /// once the run has let go of it, until the child ends. The child waits for a file the test makes, for
    /// at most 30 s, and the test waits for the child as long.
    #[test]
    fn the_lock_a_run_hands_its_child_is_held_until_the_child_ends() {
        let temp = temporary("handed");
        let (lock_file, go) = (temp.join(LOCK), temp.join("go"));
        let lock = OpenOptions::new().write(true).create_new(true).open(&lock_file).unwrap();
        lock.try_lock().unwrap();
        let waits = "n=0; while [ ! -e \"$1\" ] && [ $n -lt 3000 ]; do sleep 0.01; n=$((n+1)); done; [ -e \"$1\" ]";
        let mut child = Command::new("sh").args(["-c", waits, "sh"]).arg(&go).stdin(handed(&lock).unwrap()).spawn().unwrap();
        drop(lock);
        let other = File::open(&lock_file).unwrap();
        // Held throughout half a second, not at one instant, which a process another test's thread starts
        // could hold for that moment ([`soon`]).
        let held = (0..50).all(|_| {
            std::thread::sleep(std::time::Duration::from_millis(10));
            other.try_lock().is_err()
        });
        assert!(held, "the lock went with the run");
        std::fs::write(&go, "").unwrap();
        assert!(soon(|| child.try_wait().unwrap().is_some()), "the child never ended");
        assert!(child.wait().unwrap().success());
        assert!(soon(|| other.try_lock().is_ok()), "the lock outlived the child");
        std::fs::remove_dir_all(temp.parent().unwrap()).unwrap();
    }

    /// The worker refuses, writing nothing, when it is not given a run folder stamped as the probe's with
    /// its temporary folder inside it, and says what it needs. Its run folder is one of its own, as every
    /// run's is.
    #[test]
    fn the_worker_refuses_to_run_outside_a_run_folder_its_parent_made() {
        let needs = "`probe-worker` is the probe's worker, which only `surface` starts: it runs given the run folder its parent made, stamped as the probe's, with its temporary folder inside it";
        let temp = temporary("worker");
        let unstamped = left(&temp, &format!("{RUN}1-2-3"), false);
        let (run, _lock) = new_run(&temp).unwrap();
        for args in [vec![], vec![OsString::from("/")], vec![unstamped.into_os_string()], vec![run.clone().into_os_string(), OsString::from("more")]] {
            assert_eq!(work(&args), Err(needs.to_string()), "{args:?}");
        }
        // A stamped run folder that stands, given while this process's temporary folder lies outside it,
        // is refused on that clause alone.
        assert_eq!(work(&[run.into_os_string()]), Err(needs.to_string()));
        std::fs::remove_dir_all(temp.parent().unwrap()).unwrap();
    }

    /// The report says what the probe read in these words: the counts, the two lists of where commands
    /// act, every undecided command with its reason, and what folds and what is undecided of that.
    #[test]
    fn the_report_lists_each_verdict_and_every_undecided_command_with_its_reason() {
        let finding = |id: &str, verdict: Verdict, fold: Fold| Finding { id: id.to_string(), verdict, fold };
        let unknown = || Fold::Undecided("its send failed".to_string());
        let probe = Probe {
            findings: vec![
                finding("a.named", Verdict::Named, Fold::Folds),
                finding("b.active", Verdict::Active, unknown()),
                finding("c.neither", Verdict::Neither, Fold::Folds),
                finding("d.undecided", Verdict::Undecided("every send failed".to_string()), unknown()),
                finding("e.named", Verdict::Named, unknown()),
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
        ];
        assert_eq!(probe.report(), lines.join("\n"));
    }
}
