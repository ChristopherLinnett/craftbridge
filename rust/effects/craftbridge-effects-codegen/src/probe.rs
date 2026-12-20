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
//!   child process of its own ([`contained`]), whose temporary folder lies in the probe's scratch
//!   folder, one fixed folder beside the codegen in the build's target folder, cleared as each reading
//!   starts and removed as it ends, and whatever a command writes past the confinement goes with it,
//!   which command it is apart. The temporary folder is the one place outside its roots a run of the
//!   probe was measured to write to.

use effectcraft_automation::Backend;
use effectcraft_engine::project::{ItemId, Project};
use effectcraft_engine::{CommandSpec, EditorState, History, Session, command_specs};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};
use std::ffi::OsString;
use std::fs::{File, OpenOptions};
use std::path::{Path, PathBuf};
use std::process::Command;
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
/// command of the codegen's own command line: it runs only in the scratch folder its parent made
/// ([`work`]), where what it writes past the confinement is contained.
pub(crate) const WORKER: &str = "probe-worker";

/// The name of the probe's scratch folder, beside the running codegen ([`scratch_folder`]).
const SCRATCH: &str = "craftbridge-effects-codegen-probe";

/// The file in the scratch folder the worker writes its findings to.
const FINDINGS: &str = "findings.json";

/// The probe's scratch folder: one fixed folder beside the running program, which runs from the build's
/// target folder, so the folder lies there too. Every reading clears it as it starts and removes it as it
/// ends ([`contained`]), so what a stopped reading left there stays only until the next one.
pub(crate) fn scratch_folder() -> Result<PathBuf, String> {
    let program = std::env::current_exe().map_err(|error| format!("cannot find the running codegen, beside which the probe's scratch folder lies: {error}"))?;
    let folder = program.parent().ok_or_else(|| format!("the running codegen {} lies in no folder", program.display()))?;
    Ok(folder.join(SCRATCH))
}

/// What the probe reads of the pinned registry, read by the child `child` starts, given `scratch` as its
/// last argument and running with its temporary folder (`TMPDIR`) inside it. One reading at a time holds
/// the folder: the system's lock on a file beside it, which is let go however its holder ends. The folder
/// is cleared as the reading starts, which takes back what a stopped reading left, and removed as it ends,
/// the child's failure included, so nothing a command wrote there outlives the reading (module docs). The
/// child runs guarded, so it never outlives the codegen.
pub(crate) fn contained(child: &mut Command, scratch: &Path) -> Result<Probe, String> {
    let _turn = locked(scratch)?;
    cleared(scratch)?;
    std::fs::create_dir(scratch).map_err(|error| format!("cannot make the probe's scratch folder {}: {error}", scratch.display()))?;
    let read = read_in_child(child, scratch);
    match (read, cleared(scratch)) {
        (Ok(probe), Ok(())) => Ok(probe),
        (Err(error), Ok(())) | (Ok(_), Err(error)) => Err(error),
        (Err(error), Err(left)) => Err(format!("{error}; and {left}")),
    }
}

/// The lock on the file beside `scratch`, held for as long as the returned file is kept.
fn locked(scratch: &Path) -> Result<File, String> {
    let mut name = scratch.as_os_str().to_owned();
    name.push(".lock");
    let lock = PathBuf::from(name);
    OpenOptions::new()
        .create(true)
        .write(true)
        .truncate(false)
        .open(&lock)
        .and_then(|file| file.lock().map(|()| file))
        .map_err(|error| format!("cannot lock {}: {error}", lock.display()))
}

/// Remove `scratch` with all it holds; one that is not there is cleared already.
fn cleared(scratch: &Path) -> Result<(), String> {
    match std::fs::remove_dir_all(scratch) {
        Err(error) if error.kind() != std::io::ErrorKind::NotFound => Err(format!("cannot clear the probe's scratch folder {}: {error}", scratch.display())),
        _ => Ok(()),
    }
}

/// Run `child` with `scratch` as its last argument and its temporary folder inside it, and read the
/// findings it wrote there.
fn read_in_child(child: &mut Command, scratch: &Path) -> Result<Probe, String> {
    let (temp, findings) = (scratch.join("temp"), scratch.join(FINDINGS));
    std::fs::create_dir(&temp).map_err(|error| format!("cannot make {}: {error}", temp.display()))?;
    let output = craftbridge_process::guarded_output_of(child.arg(scratch).env("TMPDIR", &temp))?;
    if !output.status.success() {
        return Err(format!("the probe's child ended with {}: {}", output.status, String::from_utf8_lossy(&output.stderr).trim()));
    }
    let text = std::fs::read_to_string(&findings).map_err(|error| format!("cannot read the probe's findings {}: {error}", findings.display()))?;
    serde_json::from_str(&text).map_err(|error| format!("the probe's findings {} do not read: {error}", findings.display()))
}

/// The worker's side of [`contained`]: given `args`, the one argument its parent hands it, read the pinned
/// registry and write what it read to the scratch folder. It refuses, writing nothing, unless that
/// argument is the probe's scratch folder ([`scratch_folder`]), made, and its temporary folder lies
/// inside it: run any other way, a command's writes past the confinement would land outside the folder
/// a reading removes.
pub(crate) fn work(args: &[OsString]) -> Result<String, String> {
    let scratch = scratch_folder()?;
    let given = match args {
        [given] => Some(Path::new(given)),
        _ => None,
    };
    if given != Some(scratch.as_path()) || !scratch.is_dir() || !std::env::temp_dir().starts_with(&scratch) {
        return Err(format!(
            "`{WORKER}` is the probe's worker, which only `surface` starts: it runs given the scratch folder its parent made, {}, with its temporary folder inside it",
            scratch.display()
        ));
    }
    let probe = read(command_specs(), engine_door)?;
    let text = serde_json::to_string(&probe).map_err(|error| format!("the probe's findings do not serialize: {error}"))?;
    let file = scratch.join(FINDINGS);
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
/// running the one ignored test that is the probe's worker. The scratch folder [`contained`] adds as
/// the last argument names no test, so the test binary runs that test alone.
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
        let state = step(backend, "editor.state", json!({}))?;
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
        step(&mut backend, "prop.set", json!({"layer": "#1", "path": "transform/rotation", "value": 15, "merge": MERGE_KEY}))?;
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
        let mut session = Session::default();
        session.project = self.project.clone();
        session.saved_project = self.saved.clone();
        session.history = self.history.clone();
        session.state = self.state.clone();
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
    let made = step(backend, "comp.new", json!({"name": name, "width": width, "height": height, "frameRate": 10, "duration": 1}))?;
    let id = made.get("comp").and_then(Value::as_u64).map(ItemId).ok_or_else(|| format!("`comp.new` answered {made}, with no `comp`"))?;
    step(backend, "layer.newSolid", json!({"name": format!("{name} layer")}))?;
    for (time, value) in keys {
        step(backend, "prop.addKey", json!({"layer": "#1", "path": OPACITY, "time": time, "value": value}))?;
    }
    step(backend, "layer.select", json!({"layers": ["#1"]}))?;
    let selected: Vec<Value> = keys.iter().map(|(time, _)| json!({"layer": "#1", "path": OPACITY, "time": time})).collect();
    step(backend, "keys.select", json!({"keys": selected}))?;
    step(backend, "time.set", json!({"time": PLAYHEAD}))?;
    Ok(id)
}

/// The property every layer has whose keys the session holds.
const OPACITY: &str = "transform/opacity";

/// The project as it serializes.
fn serialized(project: &Project) -> Result<Value, String> {
    serde_json::to_value(project).map_err(|error| format!("the probe's project does not serialize: {error}"))
}

/// Undo once on `backend`, and the project it leaves.
fn undone(backend: &mut Backend) -> Result<Value, String> {
    step(backend, "edit.undo", json!({}))?;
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
                ("layer", _) => json!("#1"),
                ("layers", _) => json!(["#1"]),
                ("path", _) => json!(OPACITY),
                ("delta", _) => json!(0.1),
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

    /// The probe's worker as this crate's tests start it ([`child`]): it is given the scratch folder its
    /// parent made, which, being the same program, it finds where its parent did.
    #[test]
    #[ignore = "the worker the tests' probe starts, in the scratch folder its parent made"]
    fn the_worker_of_the_tests() {
        work(&[scratch_folder().unwrap().into_os_string()]).unwrap();
    }

    /// The scratch folder is cleared as a reading starts, so what a stopped reading left there is gone
    /// before the child runs, and removed as the reading ends, with what the child wrote in its temporary
    /// folder, whether the child succeeds or fails. The child is given the folder as an argument and
    /// compares it as data, so a folder named with `$` or `"` is read as it is named.
    #[test]
    fn the_scratch_folder_is_cleared_as_a_reading_starts_and_removed_as_it_ends() {
        let base = std::env::temp_dir().join(format!("craftbridge-probe-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        let scratch = base.join("scratch-$HOME-\"q");
        let script = |end: &str| format!("case \"$TMPDIR\" in \"$1\"/*) ;; *) exit 9 ;; esac; [ ! -e \"$1/stale\" ] || exit 7; mkdir \"$TMPDIR/Logs\"; {end}");
        let child = |end: &str| {
            let mut child = Command::new("sh");
            child.args(["-c", &script(end), "sh"]);
            child
        };
        let succeeding = child(&format!("printf '{{\"findings\":[]}}' > \"$1/{FINDINGS}\""));
        for (mut child, succeeds) in [(succeeding, true), (child("echo gone >&2; exit 3"), false)] {
            std::fs::create_dir_all(scratch.join("stale")).unwrap();
            let read = contained(&mut child, &scratch);
            match succeeds {
                true => assert_eq!(read, Ok(Probe { findings: vec![] })),
                false => assert!(read.as_ref().is_err_and(|error| error.starts_with("the probe's child ended with exit status: 3: gone")), "{read:?}"),
            }
            assert!(!scratch.exists(), "the scratch folder was left");
        }
        std::fs::remove_dir_all(&base).unwrap();
    }

    /// The worker refuses, writing nothing, when it is not given the scratch folder its parent made, with
    /// its temporary folder inside it, and says what it needs.
    #[test]
    fn the_worker_refuses_to_run_outside_its_parents_scratch_folder() {
        let scratch = scratch_folder().unwrap();
        let needs = format!(
            "`probe-worker` is the probe's worker, which only `surface` starts: it runs given the scratch folder its parent made, {}, with its temporary folder inside it",
            scratch.display()
        );
        for args in [vec![], vec![OsString::from("/")], vec![scratch.clone().into_os_string(), OsString::from("more")]] {
            assert_eq!(work(&args), Err(needs.clone()), "{args:?}");
        }
        // Its own scratch folder, given while its temporary folder is the system's, is refused alike.
        assert_eq!(work(&[scratch.into_os_string()]), Err(needs));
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
