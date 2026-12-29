//! `cargo xtask upstream update <rev>`: the whole upstream update of plan §24, which
//! `tools/update-upstream.sh` runs. Steps 1 and 2 are [`crate::upstream::pin`]; this module adds the rest
//! and decides how the run ends.
//!
//! 1. and 2. move the pin and write what comes from it,
//! 3. name the live adaptations whose upstream items the revision change touches, with the lines each touched
//!    span may lie at now ([`crate::proposals`]), and list the list's retired entries apart
//!    ([`crate::adaptations`]),
//! 4. regenerate the API surface and diff it against the one the tree held ([`crate::effects_api`]),
//! 5. run the gate's stages [`GATE_STAGES`], the conformance suite among them, in one run of `tools/ci.sh`,
//!    which writes each stage's verdict as the stage ends ([`Gate`]),
//! 6. append the record to `docs/upstream-updates.md`,
//! 7. look up and name every version with a newer release ([`crate::versions`]), whatever step 5 said.
//!
//! A run on the revision the tree already holds stops after step 2: it fetches only what the cache lacks
//! for steps 1 and 2, and looks up no release. It changes nothing in a tree the script wrote, and its last
//! line names whatever steps 1 and 2 did write, read from their own record ([`crate::upstream::Written`]),
//! so a generated table edited by hand and put back is never passed over. Git holds what a run that stops in
//! steps 1 to 4 puts back: the run starts only where everything those steps write stands as `HEAD` holds it,
//! read as the put-back reads it ([`differs`]), and marks in the checkout's git folder ([`MARKER`]) the
//! window from step 1 to the end of the regeneration, so a step that fails, and a run stopped on the way, are
//! put back from that commit by one script that needs no Cargo ([`PUT_BACK`]); from step 5 on the run keeps
//! the new pin. The update owns the checkout until it ends, under the checkout's one lock
//! `tools/update-upstream.sh` takes before anything else, which every process of the update inherits and holds
//! until the last has ended ([`refuse_unlocked`]) while every other writer waits for it, and the run holds its
//! turn to publish under that lock to its end, writing each file whole ([`update`] says why).
//! Every step sits behind [`Steps`], so the order, the states and the exit codes are tested with steps that
//! only record what was asked of them.

use crate::adaptations::{Adaptation, Comparison, Repository, Revisions};
use crate::effects_api::SurfaceDiff;
use crate::swap::Turn;
use crate::upstream::Written;
use crate::versions::Newer;
use std::cell::RefCell;
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::process::{Command, ExitCode};

/// Where the record of updates is kept.
pub(crate) const RECORD: &str = "docs/upstream-updates.md";

/// The marker of an update from before its step 1 until its regeneration has ended well, in the checkout's git
/// folder: the commit it started from, then each path steps 1 to 4 may write, a line each, all [`PUT_BACK`] reads.
const MARKER: &str = "craftbridge-update-window";

/// The file in the checkout's git folder whose lock `tools/update-upstream.sh` takes before anything else, as
/// `craftbridge_hold_update_lock` in `tools/env.sh` names and takes it.
const UPDATE_LOCK: &str = "craftbridge-update-lock";

/// Where that lock's file is named to every process the update starts, each of which inherits the descriptor
/// that holds the lock with it.
pub(crate) const HELD: &str = "CRAFTBRIDGE_UPDATE_LOCK";

/// The one put-back of what steps 1 to 4 wrote, from [`MARKER`]: for a step that fails, and, run by
/// `tools/update-upstream.sh` before it builds anything, for a run stopped on the way.
const PUT_BACK: &str = "tools/update-put-back.sh";

/// The two revisions a pin names: EffectCraft's, in full, and the FilmCraft revision EffectCraft names.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Revs {
    pub(crate) effectcraft: String,
    pub(crate) filmcraft: String,
}

impl Revs {
    fn same_effectcraft(&self, other: &Self) -> bool {
        same_revision(&self.effectcraft, &other.effectcraft)
    }

    fn same_filmcraft(&self, other: &Self) -> bool {
        same_revision(&self.filmcraft, &other.filmcraft)
    }

    /// The same revisions of both?
    fn same_as(&self, other: &Self) -> bool {
        self.same_effectcraft(other) && self.same_filmcraft(other)
    }
}

/// The same commit? A revision may be spelt in full or abbreviated, so one that starts the other is the
/// same; an empty spelling names no commit, so it is the same as none.
fn same_revision(one: &str, two: &str) -> bool {
    !one.is_empty() && !two.is_empty() && (one.starts_with(two) || two.starts_with(one))
}

/// How a run ended: the states of plan §24.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum State {
    /// The tree already held the revision, so the run stopped after step 2; its report names what steps 1
    /// and 2 wrote, and says that nothing changed only when they wrote no byte.
    UpToDate,
    /// Updated, with nothing to recheck.
    Clean,
    /// Updated, and the run lists adaptations to recheck before the update merges.
    Recheck,
    /// The new surface breaks an app written against the old: the next release is a major version.
    Breaking,
    /// The gate failed on the new revision.
    GateFailed,
}

/// What a run did, for the person who ran it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Outcome {
    pub(crate) state: State,
    /// The report to print.
    pub(crate) report: String,
    /// Why step 7 could not say which versions have newer releases, when it could not.
    pub(crate) unchecked: Option<String>,
}

impl Outcome {
    /// 0 when the update stands, 2 for a breaking API change, 1 when the gate failed or a step could not
    /// finish.
    pub(crate) fn code(&self) -> u8 {
        match self.state {
            State::GateFailed => 1,
            _ if self.unchecked.is_some() => 1,
            State::Breaking => 2,
            State::UpToDate | State::Clean | State::Recheck => 0,
        }
    }
}

/// What each step of the update does, so the order and the endings can be tested without a gate.
pub(crate) trait Steps {
    /// The checkout the steps write in, whose git holds what steps 1 to 4 put back.
    fn root(&self) -> &Path;
    /// The file of the update's lock this run holds, as [`HELD`] names it, if it names one.
    fn lock(&self) -> Option<std::ffi::OsString>;
    /// Say a line of the run as it happens, such as the turn's: that it waits for another run's, or what a
    /// stopped run left that it put back. A line it cannot say is an error, which in steps 1 to 4 puts the
    /// tree back.
    fn say(&self, line: &str) -> Result<(), String>;
    /// Before anything moves: the revisions the tree holds, with the adaptations list checked against
    /// them, and the revisions the Craft libraries its places name are built at kept for step 3.
    fn before(&self) -> Result<Revs, String>;
    /// Steps 1 and 2: move the pin to `rev`; the revisions it now holds, and the record of what it wrote.
    fn pin(&self, turn: &Turn, rev: &str) -> Result<(Revs, Written), String>;
    /// Step 3.
    fn adaptations(&self, old: &Revs, new: &Revs) -> Result<Comparison, String>;
    /// Step 4: regenerate under `turn`, the update's own, and diff the surface against `baseline`, a file
    /// holding the surface of the commit the update started from.
    fn surface(&self, turn: &Turn, baseline: &Path) -> Result<SurfaceDiff, String>;
    /// Step 5: one run of the gate over `stages`: what it recorded of each, and how it ended.
    fn gate(&self, stages: &[&'static str]) -> Gate;
    /// Step 6.
    fn record(&self, turn: &Turn, section: &str) -> Result<(), String>;
    /// Step 7.
    fn versions(&self) -> Result<Vec<Newer>, String>;
}

fn short(revision: &str) -> &str {
    revision.get(..12).unwrap_or(revision)
}

/// The report of a run on the revision the tree holds: what steps 1 and 2 wrote, in their record's own
/// words, and that nothing changed only when they wrote no byte. It sends the reader nowhere else: when the
/// hand edit it undid was never committed, the tree is back to what the last commit holds and `git diff`
/// shows nothing of it, and git reads a change of line endings alone as no change at all.
fn up_to_date(revision: &str, written: &Written) -> String {
    match written.rewrote() {
        None => format!("upstream: up to date at EffectCraft {}: nothing changed\n", short(revision)),
        Some(what) => format!("upstream: up to date at EffectCraft {}, but this run rewrote {what}\n", short(revision)),
    }
}

/// The command that runs the stages of the update's gate, which the record names so a person can run it
/// again.
fn gate_command() -> String {
    format!("tools/ci.sh {}", GATE_STAGES.join(" "))
}

/// What the gate's one run of `tools/ci.sh` said: the verdict of each stage it recorded, and how the run
/// itself ended. It passes only when both say so ([`Gate::passed`]).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct Gate {
    /// Each stage whose verdict the run recorded, by name, with whether it passed, in the order written.
    ended: Vec<(String, bool)>,
    /// How the run ended, where it did not exit 0: `tools/ci.sh exited 1`, or why it could not start.
    exit: Option<String>,
    /// Why the recorded verdicts are not all there were, where they are not: a line cut short or that is no
    /// verdict, or a record that could not be read. The verdicts read whole stand beside it.
    unrecorded: Option<String>,
}

impl Gate {
    /// Whether `tools/ci.sh` exited 0, recorded its verdicts whole, and passed every stage of [`GATE_STAGES`].
    fn passed(&self) -> bool {
        self.exit.is_none() && self.unrecorded.is_none() && Judged::of(self).passed.len() == GATE_STAGES.len()
    }

    /// What the gate said, `failed: a; no verdict: b; tools/ci.sh exited 1`: each kind of verdict some stage has,
    /// the passed ones too when `with_passed`, or that no verdict was recorded; then why the verdicts are not whole and
    /// how the run ended, where either went wrong.
    fn said(&self, with_passed: bool) -> String {
        let stages = if self.ended.is_empty() { "no verdict recorded".to_string() } else { Judged::of(self).named(with_passed) };
        let unrecorded = self.unrecorded.as_ref().map(|why| format!("its verdicts are not all recorded: {why}"));
        [Some(stages).filter(|stages| !stages.is_empty()), unrecorded, self.exit.clone()].into_iter().flatten().collect::<Vec<_>>().join("; ")
    }
}

/// The stages of [`GATE_STAGES`] by what the gate's run said of each.
#[derive(Default)]
struct Judged {
    failed: Vec<&'static str>,
    no_verdict: Vec<&'static str>,
    passed: Vec<&'static str>,
}

impl Judged {
    /// Each stage as `gate` recorded it, and with no verdict where it recorded none: a line that is missing
    /// cannot tell a stage that never ran from one whose verdict could not be written.
    fn of(gate: &Gate) -> Self {
        let mut judged = Self::default();
        for stage in GATE_STAGES {
            match gate.ended.iter().find(|(name, _)| name == stage) {
                Some((_, true)) => judged.passed.push(stage),
                Some((_, false)) => judged.failed.push(stage),
                None => judged.no_verdict.push(stage),
            }
        }
        judged
    }

    /// Each kind of verdict some stage has, `failed: a, b; no verdict: c`, the passed ones too when `with_passed`.
    fn named(&self, with_passed: bool) -> String {
        let kinds = [("failed", &self.failed, true), ("no verdict", &self.no_verdict, true), ("passed", &self.passed, with_passed)];
        let named: Vec<String> =
            kinds.iter().filter(|(_, stages, shown)| *shown && !stages.is_empty()).map(|(kind, stages, _)| format!("{kind}: {}", stages.join(", "))).collect();
        named.join("; ")
    }
}

/// What the report says of a gate that did not pass, none for one that did.
fn gate_failure(gate: &Gate) -> Option<String> {
    match (gate.passed(), gate.ended.is_empty()) {
        (true, _) => None,
        (false, true) => Some(format!("GATE GAVE NO VERDICT ({}), as its output above says; the tree holds the new pin", gate.said(false))),
        (false, false) => Some(format!("GATE FAILED ({}), as its output above says; the tree holds the new pin", gate.said(false))),
    }
}

/// The section of `docs/upstream-updates.md` for one update. How each adaptation was resolved is the
/// recheck's to write, and the section says where. Its gate line says the gate passed whole, or names each
/// stage as failed, with no verdict or passed, or says that no verdict was recorded, with how `tools/ci.sh` ended;
/// and it gives the command of the stages the gate ran, so it says what "passed" covers.
fn section(old: &Revs, new: &Revs, comparison: &Comparison, surface: &SurfaceDiff, gate: &Gate) -> String {
    let mut text = format!("## {} to {}\n\n", short(&old.effectcraft), short(&new.effectcraft));
    text.push_str(&format!(
        "- From: EffectCraft `{}`, FilmCraft `{}`\n- To: EffectCraft `{}`, FilmCraft `{}`\n",
        old.effectcraft, old.filmcraft, new.effectcraft, new.filmcraft
    ));
    let command = gate_command();
    text.push_str(&match (gate.passed(), gate.ended.is_empty()) {
        (true, _) => format!("- Gate: passed (`{command}`)\n"),
        (false, true) => format!("- Gate: no verdict (`{command}`): {}\n", gate.said(true)),
        (false, false) => format!("- Gate: failed (`{command}`): {}\n", gate.said(true)),
    });
    text.push_str(&format!("- API: {}\n\n", if surface.breaking { "breaking change: the next release is a major version" } else { "compatible" }));
    text.push_str("### Adaptations\n\n");
    if comparison.recheck.is_empty() {
        text.push_str("None named.\n\n");
    }
    for recheck in &comparison.recheck {
        text.push_str(&format!("- {} ({}): resolved by: (the recheck writes this)\n", recheck.id, recheck.crate_name));
        for touched in &recheck.touched {
            text.push_str(&format!("  - {} ({}, {})\n", touched.item, touched.file, touched.place));
        }
    }
    if !comparison.recheck.is_empty() {
        text.push('\n');
    }
    if !comparison.moved.is_empty() {
        text.push_str("Lines to refresh in `tools/adaptations.toml`, which the revision change moved without touching their items:\n\n");
        for moved in &comparison.moved {
            text.push_str(&format!("- {}: {} ({}): listed at {}, now at {}\n", moved.id, moved.item, moved.file, moved.from, moved.to));
        }
        text.push('\n');
    }
    text.push_str("### Commands added, changed and removed\n\n");
    if surface.report.is_empty() {
        text.push_str("None.\n");
    } else {
        // A fence that names its language: the record sits under `docs`, where the guides' check refuses a block
        // that says nothing of what it holds (rust/xtask/src/guide_samples.rs).
        text.push_str(&format!("```text\n{}\n```\n", surface.report));
    }
    text.push('\n');
    text
}

/// What to print: the list's retired entries apart, then the live adaptations to recheck with their
/// diffs, the API change, the versions, and last, since it is how the run ended, what the gate said where it did
/// not pass.
fn report(old: &Revs, new: &Revs, comparison: &Comparison, surface: &SurfaceDiff, gate_failed: Option<&str>, newer: Option<&[Newer]>) -> String {
    let mut text = format!("upstream: EffectCraft {} to {}\n", short(&old.effectcraft), short(&new.effectcraft));
    for retired in &comparison.retired {
        text.push_str(&format!("upstream: retired: {} replaced upstream by {}\n", retired.id, retired.replaced_by));
    }
    if comparison.recheck.is_empty() {
        text.push_str("upstream: no adaptation relies on anything the revision change touched\n");
    }
    for recheck in &comparison.recheck {
        text.push_str(&format!("upstream: RECHECK {} ({}) against upstream's new code\n", recheck.id, recheck.crate_name));
        for touched in &recheck.touched {
            text.push_str(&format!("  {} ({}, {})\n", touched.item, touched.file, touched.place));
            for said in touched.proposed.iter().map(ToString::to_string).chain(touched.elsewhere.iter().cloned()) {
                text.push_str(&format!("    {said}\n"));
            }
            text.push_str(&format!("{}\n", touched.diff.trim_end()));
        }
    }
    for moved in &comparison.moved {
        text.push_str(&format!(
            "upstream: {}: {} ({}) moved from lines {} to {}: write the new lines in tools/adaptations.toml\n",
            moved.id, moved.item, moved.file, moved.from, moved.to
        ));
    }
    text.push_str(&format!("upstream: API {}\n", if surface.breaking { "BREAKING: the next release is a major version" } else { "compatible" }));
    if !surface.report.is_empty() {
        text.push_str(&format!("{}\n", surface.report));
    }
    for newer in newer.unwrap_or_default() {
        text.push_str(&format!("upstream: newer release: {}\n", newer.line()));
    }
    if newer.is_some_and(<[Newer]>::is_empty) {
        text.push_str("upstream: every version of the Android build is at its newest release\n");
    }
    if let Some(failed) = gate_failed {
        text.push_str(&format!("upstream: {failed}\n"));
    }
    text
}

/// Said beside the failure of a step from the gate on. The tree then holds the new pin and the surface
/// regenerated for it, which the run keeps, as it keeps them for a gate that failed; a run on a tree that
/// holds the pin stops as up to date, so the steps after the failure would never run.
const UNFINISHED: &str = "the tree holds the new pin and the surface regenerated for it, and a run on the revision the tree holds stops as up to date: put back what this run changed (git status names it) before running it again";

/// Everything steps 1 to 4 may write, as paths from the root: the files steps 1 and 2 write, and the folder of
/// every generator step 4 runs, which `generate` puts in place one after another, one in a crate's source before
/// it is compiled and the others once every generator has succeeded, so a step 4 stopped after the first of those
/// moves can leave some of them written for the new pin, and one that ends at a line it cannot say leaves all of
/// them so.
fn written_before_the_gate() -> Vec<&'static str> {
    let registry = crate::generate::generators();
    crate::upstream::PIN_FILES.into_iter().chain(registry.iter().map(|generator| generator.output_dir)).collect()
}

/// `items` as a sentence lists them: `a`, `a and b`, `a, b and c`.
pub(crate) fn spoken<T: AsRef<str>>(items: &[T]) -> String {
    match items.split_last() {
        Some((last, [])) => last.as_ref().to_string(),
        Some((last, rest)) => format!("{} and {}", rest.iter().map(AsRef::as_ref).collect::<Vec<&str>>().join(", "), last.as_ref()),
        None => String::new(),
    }
}

/// The checkout's git folder, where the update keeps its [`MARKER`] and its [`UPDATE_LOCK`].
fn git_dir(root: &Path) -> Result<PathBuf, String> {
    let said = crate::git::output(root, &["rev-parse", "--absolute-git-dir"])?;
    String::from_utf8(said)
        .map(|folder| PathBuf::from(folder.trim_end_matches('\n')))
        .map_err(|_| format!("the git folder of {} is no UTF-8 path", root.display()))
}

/// The checkout's one lock, the update's ([`UPDATE_LOCK`]), which every run that writes the checkout at `root`
/// holds: an update from before its first write until its last stage has answered, with every process it
/// starts, `cargo xtask generate` or the XCFramework's build run alone while they publish, and a device run of the
/// Swift package's tests while it builds them (`tools/ios-device-test.sh`). None for a tree that is no checkout,
/// where no update runs.
pub(crate) fn lock_of(root: &Path) -> Result<Option<PathBuf>, String> {
    if !crate::git::is_checkout(root) {
        return Ok(None);
    }
    git_dir(root).map(|folder| Some(folder.join(UPDATE_LOCK)))
}

/// Whether `named`, the file a run was handed in [`HELD`], is the lock at `lock` itself: the run is then one the
/// update holding it started, which inherited the lock with its descriptor, and taking it again would wait on
/// its own update.
pub(crate) fn inherits(named: Option<&std::ffi::OsStr>, lock: &Path) -> bool {
    use std::os::unix::fs::MetadataExt;
    let file = |path: &Path| std::fs::metadata(path).ok().map(|found| (found.dev(), found.ino()));
    named.is_some_and(|named| file(Path::new(named)).is_some_and(|held| file(lock) == Some(held)))
}

/// Refuse while an update stopped in its steps 1 to 4 left its [`MARKER`] in `root`: what it wrote stands half
/// done, and what builds or publishes on it would take it for the tree's own. A running update holds the
/// checkout's lock for as long as its marker stands, and takes its own turn before it marks the window, so
/// `crate::swap::Turn::take` asks this once it holds the turn: a marker found then is a stopped update's. A
/// tree that is no checkout holds no marker.
pub(crate) fn refuse_unfinished(root: &Path) -> Result<(), String> {
    if !crate::git::is_checkout(root) {
        return Ok(());
    }
    let marker = git_dir(root)?.join(MARKER);
    if !marker.try_exists().map_err(|error| format!("could not read {}: {error}", marker.display()))? {
        return Ok(());
    }
    Err(format!(
        "an update stopped before its regeneration had ended, leaving {}: run tools/update-upstream.sh, which puts back what it wrote before it builds anything, or {PUT_BACK} to put it back alone",
        marker.display()
    ))
}

/// Each file of `paths` that does not stand as `commit` holds it, sorted, as [`PUT_BACK`] reads the tree
/// (`--differs`): a change in the work tree or in the index, a file git does not track, an ignored one and
/// Finder's `.DS_Store` included, and a file whose bytes differ from those a checkout of the commit writes,
/// which names a change git reads as none, one its filters undo or one to a file its index marks. The start
/// asks the put-back's own question, so the put-back reads, and puts back, every file the start let pass.
fn differs(root: &Path, commit: &str, paths: &[&str]) -> Result<Vec<String>, String> {
    let output = Command::new(root.join(PUT_BACK))
        .arg("--differs")
        .arg(commit)
        .args(paths)
        .current_dir(root)
        .output()
        .map_err(|error| format!("could not start {PUT_BACK}: {error}"))?;
    if !output.status.success() {
        return Err(format!("{PUT_BACK} --differs could not read the tree ({}): {}", output.status, String::from_utf8_lossy(&output.stderr).trim()));
    }
    Ok(crate::git::names(&output.stdout))
}

/// The commit `HEAD` names, where every one of `paths` stands as it holds it ([`differs`]): no file git does
/// not track is there, since the put-back's `git clean` removes every such file as the update's own, and each
/// file the commit holds there stands byte for byte as a checkout of it writes the file. That commit then
/// holds every byte a put-back brings back. Anything else is refused by name before anything is written.
fn as_head_holds(root: &Path, paths: &[&str]) -> Result<String, String> {
    let head = crate::git::output(root, &["rev-parse", "--verify", "HEAD^{commit}"])?;
    let head = String::from_utf8_lossy(&head).trim_end().to_string();
    let changed = differs(root, &head, paths)?;
    if !changed.is_empty() {
        return Err(format!(
            "the update writes the pin's files and every generator's folder, and puts them back as HEAD holds them should it stop before its gate, so it starts only where they stand so: commit or put back {} first",
            spoken(&changed)
        ));
    }
    Ok(head)
}

/// Write the [`MARKER`] at `marker` for an update from `base` that may write `paths`, whole or not at all
/// (`crate::swap::replaced`), written beside it in the git folder: a marker cut short would name no commit to
/// put back from.
fn mark_window(marker: &Path, base: &str, paths: &[&str]) -> Result<(), String> {
    crate::swap::replaced(&marker.with_extension("new"), marker, format!("{base}\n{}\n", paths.join("\n")).as_bytes())
}

/// Put back what steps 1 to 4 wrote, through [`PUT_BACK`], the one put-back a stopped run's is too, told in
/// [`HELD`] that the update which starts it holds the lock at `held`, so it does not wait for its own update.
/// What it said; or why it could not, with what stays.
fn put_back(root: &Path, held: &std::ffi::OsStr) -> String {
    match Command::new(root.join(PUT_BACK)).env(HELD, held).current_dir(root).output() {
        Ok(output) if output.status.success() => String::from_utf8_lossy(&output.stdout).trim_end().to_string(),
        Ok(output) => format!(
            "upstream: {PUT_BACK} could not put back what steps 1 to 4 wrote ({}): {}\nupstream: its marker stays, and tools/update-upstream.sh puts back from it before it builds anything",
            output.status,
            String::from_utf8_lossy(&output.stderr).trim()
        ),
        Err(error) => {
            format!("upstream: could not start {PUT_BACK}: {error}; the marker stays, and tools/update-upstream.sh puts back from it before it builds anything")
        }
    }
}

/// Refuse a run that does not hold the update's lock at `lock`: `tools/update-upstream.sh` takes it before
/// anything else and names it in [`HELD`] for every process it starts, each of which inherits the descriptor
/// that holds it (`tools/env.sh`). `named` is the file the run was handed there, which it answers when it is
/// that lock: a run started another way, `cargo xtask upstream update` by hand among them, names none, or
/// another file, and would move the pin with nothing to hold a second update, or a put-back, off the tree.
fn refuse_unlocked(lock: &Path, named: Option<std::ffi::OsString>) -> Result<std::ffi::OsString, String> {
    match named {
        Some(named) if inherits(Some(&named), lock) => Ok(named),
        _ => Err(format!(
            "this run holds no update lock of this checkout, which tools/update-upstream.sh takes before anything else and names in {HELD}: run the update through tools/update-upstream.sh"
        )),
    }
}

/// Take `rev`, step by step, and say how it ended.
///
/// The update owns the checkout from before its first write until its last stage has answered, under the one
/// lock `tools/update-upstream.sh` takes before anything else ([`lock_of`], [`refuse_unlocked`]): this run, the
/// Cargo and the gate it starts and whatever those start hold it with the script until the last of them has
/// ended, and each takes it no more ([`inherits`]), which would wait on its own update. Every other run that
/// writes the checkout waits for it, saying so: a second update, a put-back run alone, `cargo xtask generate` or
/// the XCFramework's build run alone, which take the same lock with the checkout's turn to publish
/// (`crate::swap::Turn::take`), and a device run of the Swift package's tests while it builds them. So no gate
/// reads a tree another run moved under it, and no put-back runs while a process of this one can still write. The
/// run holds its turn, under that lock, to its end, its gate included, whose Swift stages take theirs under it in
/// processes of their own; taking it first puts back what a stopped publish left, so the tree it checks is the one
/// the next run finds. Every file the run writes is replaced whole through that turn (`crate::swap::Turn::write`).
///
/// It starts only where what steps 1 to 4 write stands as `HEAD` holds it, and marks the window in the git
/// folder ([`MARKER`]) from before step 1 until the regeneration has ended well: a step that fails puts back
/// from that commit, and a run stopped on the way, by a signal or a panic, leaves the marker, so
/// `tools/update-upstream.sh` puts it back before it builds anything, and every run that takes the turn refuses
/// until then ([`refuse_unfinished`]).
pub(crate) fn update(steps: &dyn Steps, rev: &str) -> Result<Outcome, String> {
    let root = steps.root();
    let git_dir = git_dir(root)?;
    let held = refuse_unlocked(&git_dir.join(UPDATE_LOCK), steps.lock())?;
    let say = |line: &str| steps.say(line);
    let turn = Turn::within(root, Some(&held), &say)?;
    let paths = written_before_the_gate();
    let base = as_head_holds(root, &paths)?;
    let old = steps.before()?;
    let marker = git_dir.join(MARKER);
    mark_window(&marker, &base, &paths).map_err(|error| format!("{error}, so the pin does not move"))?;
    let regenerated = through_the_regeneration(steps, &turn, &base, rev, &old)
        .and_then(|regenerated| std::fs::remove_file(&marker).map(|()| regenerated).map_err(|error| format!("could not remove {}: {error}", marker.display())))
        .map_err(|error| format!("{error}\n{}", put_back(root, &held)))?;
    match regenerated {
        Regenerated::UpToDate(outcome) => Ok(outcome),
        Regenerated::Moved { new, comparison, surface } => {
            from_the_gate(steps, &turn, &old, &new, &comparison, &surface).map_err(|error| format!("{error}\nupstream: {UNFINISHED}"))
        }
    }
}

/// Where steps 1 to 4 leave a run.
enum Regenerated {
    /// The tree already held the revision, so the run ends here, as this says.
    UpToDate(Outcome),
    /// The pin moved to `new`: step 3's comparison and step 4's diff.
    Moved { new: Revs, comparison: Comparison, surface: SurfaceDiff },
}

/// Steps 1 to 4: the pin, the adaptations and the regeneration under `turn`, diffed against the surface of
/// `base`, the commit the update started from. A file the regeneration wrote that git does not track yet is
/// then marked for git (`crate::generate::mark`), since the gate's `generated` stage fails on a generated file
/// git does not track, which a new revision's generators may well add; it is named first, so a line that
/// cannot be said marks nothing.
fn through_the_regeneration(steps: &dyn Steps, turn: &Turn, base: &str, rev: &str, old: &Revs) -> Result<Regenerated, String> {
    let (new, written) = steps.pin(turn, rev)?;
    if old.same_as(&new) {
        return Ok(Regenerated::UpToDate(Outcome { state: State::UpToDate, report: up_to_date(&new.effectcraft, &written), unchecked: None }));
    }
    let comparison = steps.adaptations(old, &new)?;
    let surface = surface_against(steps, turn, base)?;
    let unmarked = crate::generate::unmarked(steps.root())?;
    if !unmarked.is_empty() {
        steps.say(&format!("marking for git (git add --intent-to-add), as files the regeneration wrote to commit with the update: {}", spoken(&unmarked)))?;
        crate::generate::mark(steps.root(), &unmarked)?;
    }
    Ok(Regenerated::Moved { new, comparison, surface })
}

/// Step 4 against the surface `base` holds, which git gives and the diff reads from a scratch file.
fn surface_against(steps: &dyn Steps, turn: &Turn, base: &str) -> Result<SurfaceDiff, String> {
    let held = crate::git::output(steps.root(), &["show", &format!("{base}:{}", crate::effects_api::SURFACE_FILE)])?;
    let folder = crate::scratch::create("update-surface")?;
    let baseline = folder.join(crate::effects_api::SURFACE_FILE_NAME);
    let diffed = std::fs::write(&baseline, held)
        .map_err(|error| format!("could not write {}: {error}", baseline.display()))
        .and_then(|()| steps.surface(turn, &baseline));
    // A leftover scratch folder costs nothing but space.
    let _ = std::fs::remove_dir_all(folder);
    diffed
}

/// Steps 5 to 7, on the tree the regeneration left. The versions are looked up whatever the gate said: what
/// they have to say has nothing to do with it, and no later run says it, since a run on the revision the tree
/// now holds stops after step 2.
fn from_the_gate(steps: &dyn Steps, turn: &Turn, old: &Revs, new: &Revs, comparison: &Comparison, surface: &SurfaceDiff) -> Result<Outcome, String> {
    let gate = steps.gate(&GATE_STAGES);
    steps.record(turn, &section(old, new, comparison, surface, &gate))?;
    let failed = gate_failure(&gate);
    let (newer, unchecked) = match steps.versions() {
        Ok(newer) => (Some(newer), None),
        Err(error) => (None, Some(format!("the newer releases of the Android build could not be looked up: {error}"))),
    };
    let state = if failed.is_some() {
        State::GateFailed
    } else if surface.breaking {
        State::Breaking
    } else if comparison.recheck.is_empty() {
        State::Clean
    } else {
        State::Recheck
    };
    Ok(Outcome { state, report: report(old, new, comparison, surface, failed.as_deref(), newer.as_deref()), unchecked })
}

/// The caches of the official repositories read for two revisions: what [`Revisions`] asks of git.
pub(crate) struct CacheRevisions {
    /// Each repository whose revision the update compares, with its cache and its old and new commits,
    /// and the Craft library package the pair belongs to once a repository is the libraries: an app
    /// builds those package by package, so each moves on its own. A repository, or a package of one,
    /// not here kept the revision it had, so nothing in it is compared or looked up.
    changed: Vec<(Repository, Option<String>, crate::upstream::Cache, String, String)>,
    /// The folder each Craft library package sits in, as [`library_folders`] reads them: a place in the
    /// libraries is compared between the revisions of the package that holds the file it names.
    folders: BTreeMap<String, String>,
}

impl CacheRevisions {
    /// The pair to read a place in `repository` between, if its repository, or the package of the
    /// libraries whose folder holds its file, moved.
    fn of(&self, repository: Repository, file: &str) -> Option<(&crate::upstream::Cache, &str, &str)> {
        let package = if repository.is_libraries() { self.package_of(file) } else { None };
        self.changed
            .iter()
            .find(|(known, held, ..)| *known == repository && *held == package)
            .map(|(_, _, cache, old, new)| (cache, old.as_str(), new.as_str()))
    }

    /// The package holding a file of the libraries.
    fn package_of(&self, file: &str) -> Option<String> {
        package_holding(&self.folders, file).map(str::to_string)
    }
}

impl Revisions for CacheRevisions {
    fn holds(&self, repository: Repository, file: &str) -> Result<bool, String> {
        Ok(self.of(repository, file).is_none_or(|(cache, old, _)| cache.git(&["cat-file", "-e", &format!("{old}:{file}")]).is_ok()))
    }

    fn diff(&self, repository: Repository, file: &str) -> Result<String, String> {
        let Some((cache, old, new)) = self.of(repository, file) else { return Ok(String::new()) };
        // `--text`: a file git would call binary is still compared line by line, never passed over as
        // unchanged.
        cache.git(&["diff", "--no-color", "--no-ext-diff", "--text", "-U0", old, new, "--", file])
    }

    fn texts(&self, repository: Repository, file: &str) -> Result<(Option<String>, Option<String>), String> {
        let Some((cache, old, new)) = self.of(repository, file) else { return Ok((None, None)) };
        // Git lists nothing for a path a commit does not hold, and fails for a commit it cannot read.
        let at = |commit: &str| match cache.git(&["ls-tree", "--name-only", commit, "--", file])?.is_empty() {
            true => Ok(None),
            false => cache.text(commit, file).map(Some),
        };
        Ok((at(old)?, at(new)?))
    }

    fn added(&self, names: &[&str]) -> Result<Vec<(Repository, String, String)>, String> {
        // The libraries' packages, and the two apps' libraries, mostly move between the same two commits.
        let mut ranges: Vec<(&Repository, &crate::upstream::Cache, &String, &String)> = Vec::new();
        for (repository, _, cache, old, new) in &self.changed {
            if !ranges.iter().any(|(known, _, from, to)| known.spelt() == repository.spelt() && *from == old && *to == new) {
                ranges.push((repository, cache, old, new));
            }
        }
        let any_word = format!("-G(^|[^[:alnum:]_])({})([^[:alnum:]_]|$)", names.join("|"));
        let mut found = Vec::new();
        for (repository, cache, old, new) in ranges {
            // `--no-renames`: a file moved with its content is one the change added.
            let files = cache.git(&["diff", "--no-ext-diff", "--name-only", "-z", "--no-renames", "--diff-filter=A", &any_word, old, new])?;
            for file in files.split('\0').filter(|file| !file.is_empty()) {
                found.push((*repository, file.to_string(), cache.text(new, file)?));
            }
        }
        Ok(found)
    }
}

/// Two revisions of each repository in `changes`, each revision holding exactly the files it lists, for real git to
/// compare: a test's caches, in one scratch folder a repository, and what they answer.
#[cfg(test)]
pub(crate) fn between(changes: &[(Repository, &[(&str, &str)], &[(&str, &str)])]) -> (Vec<crate::scratch::Scratch>, CacheRevisions) {
    let (mut folders, mut changed) = (Vec::new(), Vec::new());
    for (repository, first, second) in changes {
        let scratch = crate::upstream::official_scratch("update-cache");
        let old = crate::git::commit_files(&scratch.0, None, "old", first);
        let new = crate::git::commit_files(&scratch.0, Some(&old), "new", second);
        changed.push((*repository, None, crate::upstream::Cache::at(scratch.0.clone()).unwrap(), old, new));
        folders.push(scratch);
    }
    (folders, CacheRevisions { changed, folders: BTreeMap::new() })
}

/// The Craft-library sides a list reads places in: the libraries as each app that relies on them builds
/// them, once each.
fn library_sides(list: &[Adaptation]) -> Vec<Repository> {
    let mut sides: Vec<Repository> = Vec::new();
    for location in list.iter().flat_map(|adaptation| &adaptation.relies).flat_map(|relies| &relies.at) {
        if location.repository.is_libraries() && !sides.contains(&location.repository) {
            sides.push(location.repository);
        }
    }
    sides
}

/// The files of the places a list reads in `side`'s build of the Craft libraries.
fn side_files(list: &[Adaptation], side: Repository) -> Vec<String> {
    list.iter()
        .flat_map(|adaptation| adaptation.relies.iter())
        .flat_map(|relies| relies.at.iter())
        .filter(|location| location.repository == side)
        .map(|location| location.file.clone())
        .collect()
}

/// The commits each Craft library package resolves to among the dependencies of `side`'s app: each
/// library package one of the app's own crates depends on, at every commit Cargo resolved it to. A
/// package the app resolves at two commits is kept whole, so the refusal can name it: only a package
/// resolved at one commit says which revision a place in it is read at.
fn library_commits(crates: &[crate::meta::Crate], side: Repository) -> Result<BTreeMap<String, BTreeSet<String>>, String> {
    let app = side.app().spelt().ok_or("the layer table names no repository for the app")?;
    let prefix = crate::upstream::library_source_prefix();
    let mut commits: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
    for krate in crates.iter().filter(|krate| krate.source.as_deref().is_some_and(|source| crate::layers::from_repository(source, app))) {
        for id in &krate.depends_on {
            if let Some(library) = crates.iter().find(|library| &library.id == id)
                && let Some(commit) =
                    library.source.as_deref().filter(|source| source.starts_with(&prefix)).and_then(|source| source.split_once('#').map(|(_, commit)| commit))
            {
                commits.entry(library.name.clone()).or_default().insert(commit.to_string());
            }
        }
    }
    Ok(commits)
}

/// The folder each Craft library package sits in, relative to the library repository: Cargo builds a
/// git checkout under a folder named for the repository and holds each revision under a folder named
/// for its commit, so everything a package's manifest path holds below those two is its folder in the
/// repository. A place in the libraries names a file under exactly one package's folder.
fn library_folders(crates: &[crate::meta::Crate]) -> BTreeMap<String, String> {
    let marker = crate::upstream::library_url().rsplit('/').next().unwrap_or_default().to_string();
    let mut folders = BTreeMap::new();
    for krate in crates {
        if !krate.source.as_deref().is_some_and(|source| source.starts_with(&crate::upstream::library_source_prefix())) {
            continue;
        }
        let path = Path::new(&krate.manifest_path);
        let checkout = path.ancestors().find(|dir| {
            dir.parent().is_some_and(|held| held.file_name().is_some_and(|name| name.to_str().is_some_and(|name| name.starts_with(&format!("{marker}-")))))
        });
        let Some(relative) = checkout
            .and_then(|checkout| path.strip_prefix(checkout).ok())
            .and_then(|relative| relative.parent())
            .map(|folder| folder.display().to_string().replace('\\', "/"))
        else {
            continue;
        };
        if !relative.is_empty() {
            folders.insert(krate.name.clone(), relative);
        }
    }
    folders
}

/// The commit each listed place of each Craft-library side is read at, in the workspace at `root`.
fn library_revisions(root: &Path, list: &[Adaptation]) -> Result<Vec<(Repository, BTreeMap<String, String>)>, String> {
    if library_sides(list).is_empty() {
        return Ok(Vec::new());
    }
    let crates = crate::meta::read(&root.join("rust"), crate::meta::Graph::Resolved)?;
    listed_revisions(&crates, list)
}

/// The package of `folders` holding `file`: the longest package folder the file lies under, as a path,
/// so a folder whose name only begins the file's folder holds nothing of it.
fn package_holding<'a>(folders: &'a BTreeMap<String, String>, file: &str) -> Option<&'a str> {
    folders
        .iter()
        .filter(|(_, folder)| file == *folder || file.starts_with(&format!("{folder}/")))
        .max_by_key(|(_, folder)| folder.len())
        .map(|(package, _)| package.as_str())
}

/// The same, from the resolved graph: a package built at two revisions is refused by name, and a place
/// no library package holds is refused too — either leaves the place unable to say which revision it
/// is read at.
fn listed_revisions(crates: &[crate::meta::Crate], list: &[Adaptation]) -> Result<Vec<(Repository, BTreeMap<String, String>)>, String> {
    let sides = library_sides(list);
    if sides.is_empty() {
        return Ok(Vec::new());
    }
    let folders = library_folders(crates);
    let mut revisions = Vec::new();
    for side in sides {
        let commits = library_commits(crates, side)?;
        let mut read_at: BTreeMap<String, String> = BTreeMap::new();
        for file in side_files(list, side) {
            let Some(package) = package_holding(&folders, &file) else {
                return Err(format!(
                    "{} lists a place at {file}, which no Craft library package holds: it cannot say which revision it is read at",
                    side.app().spelt().unwrap_or("an app")
                ));
            };
            let named: Vec<String> = commits.get(package).map(|commits| commits.iter().cloned().collect()).unwrap_or_default();
            match named.as_slice() {
                [commit] => {
                    read_at.insert(package.to_string(), commit.clone());
                }
                [] => {
                    return Err(format!(
                        "{} builds no {package}, so a place of its libraries at {file} has no revision it is read at",
                        side.app().spelt().unwrap_or("an app")
                    ));
                }
                many => {
                    return Err(format!(
                        "{}'s crates build {package} at {} revisions ({}), so a place in the libraries cannot say which it is read at",
                        side.app().spelt().unwrap_or("an app"),
                        many.len(),
                        many.join(", ")
                    ));
                }
            }
        }
        revisions.push((side, read_at));
    }
    Ok(revisions)
}

/// The gate's stages an update runs (plan §24, step 5), in `tools/ci.sh`'s own order, so the doctor and
/// `rules` come before any stage compiles what the new lock holds: every stage but those that need a device
/// or a Linux runner, which the machine taking an update has neither of. A pin move is rare, and what it
/// breaks — the workspace at the new revision, the conformance corpus, the generated surface, the facades
/// and the samples built over them on both platforms — costs less to catch before its pull request than on
/// it. Never the whole gate: hosted CI runs that on the update's pull request, and every stage left to it
/// has its reason in `LEFT_OUT`, below, whose test places each stage the gate gains in one or the other.
const GATE_STAGES: [&str; 18] = [
    "doctor",
    "rules",
    "rust_fmt",
    "rust_clippy",
    "rust_test",
    "conformance",
    "rust_mobile",
    "rust_deny",
    "generated",
    "plan_views",
    "guide_samples",
    "swift_format",
    "swift_build",
    "swift_lint",
    "android",
    "android_samples",
    "shell",
    "duplicates",
];

/// Why the update's gate leaves each other stage of `tools/ci.sh` to hosted CI: the stages, and their one
/// reason, a device or a Linux runner. The update runs on macOS, which `rust_mobile`, `generated` and the
/// Swift stages need, so the Linux job's stages, parts of the whole-workspace stages the update runs, would
/// read nothing more there.
#[cfg(test)]
const LEFT_OUT: [(&[&str], &str); 4] = [
    (
        &["rust_host_clippy", "rust_core_clippy"],
        "the hosted Linux job's parts of rust_clippy, which the update runs whole: they need a Linux runner, where the code only Linux compiles meets the lints",
    ),
    (&["rust_host_test"], "the host tools' tests, which rust_test runs whole: they need a Linux runner, where the code only Linux compiles is tested"),
    (
        &["rust_core_memory"],
        "the core's memory tests, which rust_test runs whole: they need a Linux runner, where the live one reads the figure a Linux kernel answers",
    ),
    (&["swift_test"], "it runs the Swift suite on an iOS Simulator, a device, which the hosted macOS job boots for itself"),
];

/// The steps as a real run does them, in the repository at `root`.
struct Live {
    root: PathBuf,
    /// The revision each listed package of each Craft-library side was read at before the pin moved,
    /// kept for step 3.
    libraries: RefCell<Vec<(Repository, BTreeMap<String, String>)>>,
}

impl Live {
    fn new(root: &Path) -> Self {
        Self { root: root.to_path_buf(), libraries: RefCell::new(Vec::new()) }
    }

    fn revs(&self) -> Result<Revs, String> {
        let pin = crate::upstream::manifest_pin(&self.root)?;
        let effectcraft = crate::upstream::Cache::create()?.official_commit_fetching(&pin.effectcraft_rev)?;
        Ok(Revs { effectcraft, filmcraft: pin.filmcraft_rev })
    }

    /// One run of `tools/ci.sh` over `stages`, which appends each stage's verdict to `results` as the stage
    /// ends, its output the update's own.
    fn gated(&self, stages: &[&str], results: &Path) -> Gate {
        let ran = Command::new(self.root.join("tools/ci.sh")).arg("--results").arg(results).args(stages).current_dir(&self.root).status();
        let exit = match ran {
            Ok(status) if status.success() => None,
            Ok(status) => Some(status.code().map_or_else(|| format!("tools/ci.sh ended ({status})"), |code| format!("tools/ci.sh exited {code}"))),
            Err(error) => Some(format!("tools/ci.sh could not start: {error}")),
        };
        let (ended, unrecorded) = verdicts(results);
        Gate { ended, exit, unrecorded }
    }
}

/// The verdicts `tools/ci.sh` wrote into `results`, a line `<stage> passed` or `<stage> failed` as each stage
/// ended, read a line at a time: each whole line that is a verdict, and, where a line is cut short or is no
/// verdict, or the file cannot be read, why the record is not whole. No file holds no verdict, and says no more.
fn verdicts(results: &Path) -> (Vec<(String, bool)>, Option<String>) {
    let text = match std::fs::read(results) {
        Ok(text) => text,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return (Vec::new(), None),
        Err(error) => return (Vec::new(), Some(format!("could not read {}: {error}", results.display()))),
    };
    let (mut ended, mut unread) = (Vec::new(), Vec::new());
    for line in text.split_inclusive(|byte| *byte == b'\n') {
        let verdict = line.strip_suffix(b"\n").and_then(|line| std::str::from_utf8(line).ok()).and_then(|line| match line.split_once(' ') {
            Some((stage, "passed")) => Some((stage.to_string(), true)),
            Some((stage, "failed")) => Some((stage.to_string(), false)),
            _ => None,
        });
        match verdict {
            Some(verdict) => ended.push(verdict),
            None => unread.push(format!("{:?}", String::from_utf8_lossy(line.strip_suffix(b"\n").unwrap_or(line)))),
        }
    }
    let unrecorded = (!unread.is_empty()).then(|| format!("{} is no whole verdict", unread.join(", ")));
    (ended, unrecorded)
}

impl Steps for Live {
    fn root(&self) -> &Path {
        &self.root
    }

    fn lock(&self) -> Option<std::ffi::OsString> {
        std::env::var_os(HELD)
    }

    fn say(&self, line: &str) -> Result<(), String> {
        crate::say("upstream", line)
    }

    fn before(&self) -> Result<Revs, String> {
        let old = self.revs()?;
        let cache = crate::upstream::Cache::create()?;
        let list = crate::adaptations::read(&self.root)?;
        *self.libraries.borrow_mut() = library_revisions(&self.root, &list)?;
        let revisions = CacheRevisions {
            changed: vec![(Repository::Effectcraft, None, cache, old.effectcraft.clone(), old.effectcraft.clone())],
            folders: BTreeMap::new(),
        };
        let absent = crate::adaptations::missing(&list, &revisions)?;
        if let Some((id, file)) = absent.first() {
            return Err(format!(
                "{}: {id} lists {file}, which EffectCraft {} does not hold: correct the list before the pin moves",
                crate::adaptations::LIST,
                short(&old.effectcraft)
            ));
        }
        Ok(old)
    }

    fn pin(&self, turn: &Turn, rev: &str) -> Result<(Revs, Written), String> {
        let (line, written) = crate::upstream::pin(turn, rev)?;
        self.say(&line)?;
        Ok((self.revs()?, written))
    }

    fn adaptations(&self, old: &Revs, new: &Revs) -> Result<Comparison, String> {
        let mut changed = vec![(Repository::Effectcraft, None, crate::upstream::Cache::create()?, old.effectcraft.clone(), new.effectcraft.clone())];
        if !old.same_filmcraft(new) {
            let film = crate::upstream::Cache::create_film()?;
            let (old_film, new_film) = (film.official_commit_fetching(&old.filmcraft)?, film.official_commit_fetching(&new.filmcraft)?);
            changed.push((Repository::Filmcraft, None, film, old_film, new_film));
        }
        let list = crate::adaptations::read(&self.root)?;
        let now = library_revisions(&self.root, &list)?;
        let folders =
            if now.is_empty() { BTreeMap::new() } else { library_folders(&crate::meta::read(&self.root.join("rust"), crate::meta::Graph::Resolved)?) };
        for (side, before) in self.libraries.borrow().iter() {
            let Some((_, after)) = now.iter().find(|(known, _)| known == side) else { continue };
            for (package, old_revision) in before {
                let Some(new_revision) = after.get(package) else { continue };
                if same_revision(old_revision, new_revision) {
                    continue;
                }
                let libraries = crate::upstream::Cache::create_libraries()?;
                let (old_libraries, new_libraries) = (libraries.official_commit_fetching(old_revision)?, libraries.official_commit_fetching(new_revision)?);
                changed.push((*side, Some(package.clone()), libraries, old_libraries, new_libraries));
            }
        }
        let revisions = CacheRevisions { changed, folders };
        if let Some((id, file)) = crate::adaptations::missing(&list, &revisions)?.first() {
            return Err(format!("{}: {id} lists {file}, which the revision the tree held does not have", crate::adaptations::LIST));
        }
        crate::adaptations::compare(&list, &revisions)
    }

    fn surface(&self, turn: &Turn, baseline: &Path) -> Result<SurfaceDiff, String> {
        // The surface is judged against the revision before, so every output must be the new revision's own: an
        // output kept as the tree holds it, as a plain regeneration may keep one this machine cannot make, would
        // be judged as the new revision's and say nothing of it.
        if crate::generate::write_under(turn, crate::generate::Keeping::Refused) != ExitCode::SUCCESS {
            return Err("cargo xtask generate failed on the new revision: the API surface and the facades are not regenerated".to_string());
        }
        crate::effects_api::diff(&self.root, baseline, &self.root.join(crate::effects_api::SURFACE_FILE))
    }

    fn gate(&self, stages: &[&'static str]) -> Gate {
        let folder = match crate::scratch::create("update-gate") {
            Ok(folder) => folder,
            Err(why) => return Gate { exit: Some(format!("tools/ci.sh could not start: {why}")), ..Gate::default() },
        };
        let gate = self.gated(stages, &folder.join("results"));
        // A leftover scratch folder costs nothing but space.
        let _ = std::fs::remove_dir_all(folder);
        gate
    }

    fn record(&self, turn: &Turn, section: &str) -> Result<(), String> {
        append_record(turn, section)
    }

    fn versions(&self) -> Result<Vec<Newer>, String> {
        crate::versions::newer_releases_in(&self.root, &crate::versions::curl)
    }
}

/// The heading a record starts with, written once when the file is made.
const RECORD_HEADING: &str = "# Upstream updates\n\nEach EffectCraft revision `tools/update-upstream.sh` has taken, newest last: the revisions it moved between, the gate's result, the commands added, changed and removed, and each adaptation it named with how the recheck resolved it (plan \u{a7}24).\n\n";

/// Append `section` to the record, which is made with its heading when it does not exist yet.
fn append_record(turn: &Turn, section: &str) -> Result<(), String> {
    let mut text = match std::fs::read_to_string(turn.root().join(RECORD)) {
        Ok(text) => text,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => RECORD_HEADING.to_string(),
        Err(error) => return Err(format!("cannot read {RECORD}: {error}")),
    };
    text.push_str(section);
    turn.write(Path::new(RECORD), text.as_bytes())
}

/// The exit code of a run that ended with `result`: its outcome's, or 1 for a step that could not finish.
fn code_of(result: &Result<Outcome, String>) -> u8 {
    result.as_ref().map_or(1, Outcome::code)
}

/// `cargo xtask upstream update <rev>` as a command.
pub(crate) fn run(root: &Path, rev: &str) -> ExitCode {
    let result = update(&Live::new(root), rev);
    match &result {
        Ok(outcome) => {
            print!("{}", outcome.report);
            if let Some(why) = &outcome.unchecked {
                eprintln!("upstream: {why}");
            }
        }
        Err(error) => eprintln!("upstream: {error}"),
    }
    ExitCode::from(code_of(&result))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::adaptations::{Moved, Recheck, Retired, Touched};
    use crate::proposals::Proposal;
    use crate::upstream::{LOCK, MANIFEST};
    use std::sync::{Arc, mpsc};
    use std::time::Duration;

    fn revs(effectcraft: &str) -> Revs {
        Revs { effectcraft: format!("{effectcraft:0<40}"), filmcraft: "d5ead4ba".to_string() }
    }

    /// The stages `tools/ci.sh --list` names for `stages`, in the order it would run them: the gate's own
    /// answer to which stages a selection runs, which refuses a stage it does not know.
    fn listed(stages: &[&str]) -> Vec<String> {
        let output =
            std::process::Command::new("bash").arg(crate::repo_root().join("tools/ci.sh")).arg("--list").args(stages).env_remove("RUNNER_OS").output().unwrap();
        assert!(output.status.success(), "{}", String::from_utf8_lossy(&output.stderr));
        String::from_utf8_lossy(&output.stdout).split_whitespace().map(str::to_string).collect()
    }

    /// The update's gate is the gate's own stages its step names, each one the gate knows, in the order
    /// the whole gate runs them, so `rules` comes before any stage that compiles the workspace, and fewer
    /// than the whole gate, which no local run makes.
    #[test]
    fn the_updates_gate_runs_the_stages_its_step_names_and_never_the_whole_gate() {
        let every = listed(&[]);
        assert_eq!(listed(&GATE_STAGES), GATE_STAGES, "every stage the update names is one the gate runs, never a group");
        assert_eq!(every.iter().filter(|stage| GATE_STAGES.contains(&stage.as_str())).collect::<Vec<_>>(), GATE_STAGES, "in the whole gate's order");
        assert!(GATE_STAGES.len() < every.len(), "the update runs part of the gate, never the whole of it");
        for stage in [
            "rules",
            "rust_test",
            "conformance",
            "rust_mobile",
            "rust_deny",
            "generated",
            "swift_build",
            "swift_lint",
            "guide_samples",
            "android",
            "android_samples",
        ] {
            assert!(GATE_STAGES.contains(&stage), "plan §24's step names {stage}");
        }
    }

    /// Every stage `tools/ci.sh` runs is in the update's gate or has one reason in [`LEFT_OUT`], never
    /// both and never two, and every name there is a stage, so a stage the gate gains, or one moved between
    /// its hosted jobs, cannot leave the update's gate and hosted CI apart unnoticed.
    #[test]
    fn every_stage_of_the_gate_is_in_the_updates_gate_or_left_out_for_one_reason() {
        let every = listed(&[]);
        let mut problems = Vec::new();
        for stage in &every {
            let reasons = LEFT_OUT.iter().filter(|(stages, _)| stages.contains(&stage.as_str())).count();
            match (GATE_STAGES.contains(&stage.as_str()), reasons) {
                (true, 0) | (false, 1) => {}
                (false, 0) => problems.push(format!("{stage} is a stage of tools/ci.sh in neither GATE_STAGES nor LEFT_OUT")),
                (true, _) => problems.push(format!("{stage} is in GATE_STAGES and LEFT_OUT gives it a reason too")),
                (false, many) => problems.push(format!("LEFT_OUT gives {stage} {many} reasons")),
            }
        }
        for (stages, reason) in LEFT_OUT {
            if stages.is_empty() || reason.trim().is_empty() {
                problems.push(format!("LEFT_OUT holds an entry with no stage or no reason: {stages:?}: {reason:?}"));
            }
            for stage in stages.iter().filter(|stage| !every.iter().any(|known| known == *stage)) {
                problems.push(format!("LEFT_OUT gives a reason for {stage}, which is no stage of tools/ci.sh"));
            }
        }
        assert!(problems.is_empty(), "{problems:#?}");
    }

    /// The script's header, plan §24 and the maintainer's guide name the stages the gate runs as the record
    /// does, by the command that runs them.
    #[test]
    fn the_script_the_plan_and_the_guide_name_the_stages_the_gate_runs() {
        for document in ["tools/update-upstream.sh", "plan/EFFECTCRAFT-PLUGIN-PORT-SCOPING.md", "docs/updating.md"] {
            let text = std::fs::read_to_string(crate::repo_root().join(document)).unwrap();
            assert!(text.contains(&gate_command()), "{document} does not name the update's gate as `{}`", gate_command());
        }
    }

    /// The text the fake's tree holds in `file` before its pin step writes.
    fn old_pin_text(file: &str) -> String {
        format!("the old pin's {file}\n")
    }

    /// The line the fake's pin step says, as a real pin says what it pinned.
    const PINNED: &str = "pinned the new revision";

    /// The text the fake's pin step writes into `file`.
    fn new_pin_text(file: &str) -> String {
        format!("the new pin's {file}\n")
    }

    /// The surface the fake's tree holds, and its commit, before the run.
    const OLD_SURFACE: &str = "the old pin's surface\n";

    /// What [`PUT_BACK`] says once it has put back, from `base`, each file of `changed`, a line each, in the
    /// order of their bytes, as its own reading of the tree lists them.
    fn put_back_said<T: AsRef<str>>(base: &str, changed: &[T]) -> String {
        let mut changed: Vec<&str> = changed.iter().map(AsRef::as_ref).collect();
        changed.sort_unstable();
        format!("upstream: put back what steps 1 to 4 of an update wrote, as commit {} holds it:\n{}", short(base), changed.join("\n"))
    }

    /// The pin's files, both of which the fake's pin step writes.
    fn both_pin_files() -> Vec<String> {
        crate::upstream::PIN_FILES.iter().map(|file| file.to_string()).collect()
    }

    /// Write the new pin's text of `file` into the fake's tree.
    fn new_pin(tree: &Path, file: &str) {
        std::fs::write(tree.join(file), new_pin_text(file)).unwrap();
    }

    /// The text the fake's tree holds in each generator's folder before the run.
    fn old_generated_text(folder: &str) -> String {
        format!("the old pin's {folder}\n")
    }

    /// The two generators' folders [`writes_two_folders`] writes, named: the surface's, which holds the surface
    /// file the update compares, and the Swift facade's.
    const TWO_FOLDERS: [&str; 2] = [crate::effects_api::OUTPUT_DIR, crate::effects_api::SWIFT_OUTPUT_DIR];

    /// A fake regeneration that writes two generators' folders ([`TWO_FOLDERS`]), as a `generate` whose
    /// publishing stops part-way does: each folder's files replaced by a new one in a new folder.
    fn writes_two_folders(tree: &Path, _: &Turn) {
        for output_dir in TWO_FOLDERS {
            let folder = tree.join(output_dir);
            if folder.exists() {
                std::fs::remove_dir_all(&folder).unwrap();
            }
            std::fs::create_dir_all(folder.join("nested")).unwrap();
            std::fs::write(folder.join("nested/new.txt"), "regenerated for the new pin\n").unwrap();
        }
    }

    /// The first generator's folder that lies outside `rust/`.
    fn outside_rust() -> &'static str {
        crate::generate::generators().iter().map(|generator| generator.output_dir).find(|folder| !folder.starts_with("rust/")).unwrap()
    }

    /// A fake pin step that writes both of the pin's files, as one that moves the pin and starts the lock
    /// again does.
    fn writes_both(tree: &Path) {
        for file in crate::upstream::PIN_FILES {
            new_pin(tree, file);
        }
    }

    /// Steps that record what they were asked and answer from fixtures, in a scratch checkout whose one commit
    /// holds the old pin's files, a folder of each generator's, and [`PUT_BACK`] with the environment it sources.
    struct Fake {
        /// Shared, so a second update can run in the same tree.
        tree: Arc<crate::scratch::Scratch>,
        /// The lock file the run names as the one it holds: by default the tree's own update lock, whose file
        /// stands, as `tools/update-upstream.sh` leaves it once it holds the lock. Nothing holds it, so a
        /// put-back the run starts takes it as one run alone does.
        lock: Option<std::ffi::OsString>,
        held: Revs,
        taken: Revs,
        written: Written,
        /// What the pin step does to the tree before it answers, or fails.
        pin_writes: fn(&Path),
        /// What the regeneration does to the tree, under the update's turn, before it answers, or fails.
        surface_writes: fn(&Path, &Turn),
        recheck: Vec<Recheck>,
        moved: Vec<Moved>,
        retired: Vec<Retired>,
        breaking: bool,
        /// The gate's stages that fail.
        failing: Vec<&'static str>,
        /// How the gate's run ends where every stage passed, when not with 0.
        gate_exit: Option<&'static str>,
        versions: Result<Vec<Newer>, String>,
        /// The step that fails when one does: a gate's stage there is where its run stops, and `gate` is a run
        /// that records no verdict.
        fails: Option<&'static str>,
        /// The start of a line the run cannot say, when there is one.
        unsaid: Option<&'static str>,
        calls: RefCell<Vec<&'static str>>,
        recorded: RefCell<Vec<String>>,
        /// The surface the regeneration was handed to diff against, as it read.
        compared_with: RefCell<Option<String>>,
        /// Where each line the run says goes, when the test listens.
        told: Option<mpsc::Sender<String>>,
        /// What happens in the tree as the named step starts, as another run's work during the update would.
        meanwhile: Option<(&'static str, Box<dyn Fn(&Path) + Send>)>,
    }

    impl Fake {
        fn new() -> Self {
            let tree = crate::scratch::Scratch::new("update-fake");
            for file in crate::upstream::PIN_FILES {
                tree.write(file, old_pin_text(file));
            }
            for generator in crate::generate::generators() {
                tree.write(&format!("{}/old.txt", generator.output_dir), old_generated_text(generator.output_dir));
            }
            tree.write(crate::effects_api::SURFACE_FILE, OLD_SURFACE);
            for script in ["tools/env.sh", PUT_BACK] {
                crate::scratch::script_in(&tree, script, &[]);
            }
            crate::git::committed(&tree.0);
            std::fs::write(git_dir(&tree.0).unwrap().join(UPDATE_LOCK), "").unwrap();
            Self::in_tree(Arc::new(tree))
        }
        /// Steps in `tree`, as it stands.
        fn in_tree(tree: Arc<crate::scratch::Scratch>) -> Self {
            Self {
                lock: Some(git_dir(&tree.0).unwrap().join(UPDATE_LOCK).into_os_string()),
                tree,
                held: revs("1"),
                taken: revs("2"),
                written: Written::default(),
                pin_writes: writes_both,
                surface_writes: |_, _| {},
                recheck: Vec::new(),
                moved: Vec::new(),
                retired: Vec::new(),
                breaking: false,
                failing: Vec::new(),
                gate_exit: None,
                versions: Ok(Vec::new()),
                fails: None,
                unsaid: None,
                calls: RefCell::default(),
                recorded: RefCell::default(),
                compared_with: RefCell::default(),
                told: None,
                meanwhile: None,
            }
        }
        fn called(&self, step: &'static str) -> Result<(), String> {
            self.calls.borrow_mut().push(step);
            if let Some((at, happens)) = &self.meanwhile
                && *at == step
            {
                happens(&self.tree.0);
            }
            if self.fails == Some(step) { Err(format!("the {step} step failed")) } else { Ok(()) }
        }
        /// The commit the tree's `HEAD` names.
        fn head(&self) -> String {
            String::from_utf8(crate::git::output(&self.tree.0, &["rev-parse", "HEAD"]).unwrap()).unwrap().trim_end().to_string()
        }
        /// What the tree, or its index, holds that `HEAD` does not, each a line of `git status --porcelain`:
        /// nothing where both stand byte for byte as the commit holds them.
        fn changed(&self) -> Vec<String> {
            crate::git::listed(&self.tree.0, &["status", "--porcelain", "-z", "--untracked-files=all", "--ignored"]).unwrap()
        }
        /// Whether an update's marker stands in the tree's git folder.
        fn marked(&self) -> bool {
            git_dir(&self.tree.0).unwrap().join(MARKER).exists()
        }
        /// What the tree holds at `file`.
        fn holds(&self, file: &str) -> String {
            std::fs::read_to_string(self.tree.0.join(file)).unwrap()
        }
        /// Whether the tree holds every file of the pin's as the fake's pin step writes it.
        fn holds_the_new_pin(&self) -> bool {
            crate::upstream::PIN_FILES.into_iter().all(|file| self.holds(file) == new_pin_text(file))
        }
        /// [`PUT_BACK`] run alone, as a person runs it, which takes the update's lock: its exit and what it
        /// said.
        fn put_back(&self) -> (Option<i32>, String) {
            let output = std::process::Command::new(self.tree.0.join(PUT_BACK)).output().unwrap();
            (output.status.code(), String::from_utf8_lossy(&output.stdout).trim_end().to_string())
        }
    }

    impl Steps for Fake {
        fn root(&self) -> &Path {
            &self.tree.0
        }
        fn lock(&self) -> Option<std::ffi::OsString> {
            self.lock.clone()
        }
        fn say(&self, line: &str) -> Result<(), String> {
            if self.unsaid.is_some_and(|unsaid| line.starts_with(unsaid)) {
                return Err(format!("could not say {line:?}"));
            }
            if let Some(told) = &self.told {
                told.send(line.to_string()).unwrap();
            }
            Ok(())
        }
        fn before(&self) -> Result<Revs, String> {
            self.called("before")?;
            Ok(self.held.clone())
        }
        /// Says its line once it has written, as a real pin does.
        fn pin(&self, _: &Turn, _: &str) -> Result<(Revs, Written), String> {
            (self.pin_writes)(&self.tree.0);
            self.called("pin")?;
            self.say(PINNED)?;
            Ok((self.taken.clone(), self.written.clone()))
        }
        fn adaptations(&self, _: &Revs, _: &Revs) -> Result<Comparison, String> {
            self.called("adaptations")?;
            Ok(Comparison { recheck: self.recheck.clone(), moved: self.moved.clone(), retired: self.retired.clone() })
        }
        fn surface(&self, turn: &Turn, baseline: &Path) -> Result<SurfaceDiff, String> {
            (self.surface_writes)(&self.tree.0, turn);
            self.called("surface")?;
            *self.compared_with.borrow_mut() = std::fs::read_to_string(baseline).ok();
            Ok(SurfaceDiff { breaking: self.breaking, report: if self.breaking { "removed command anim.addKeyframe".to_string() } else { String::new() } })
        }
        /// Each stage in turn, until the one the run stops in, ending as `tools/ci.sh` does: 1 unless every
        /// stage passed. The `generated` stage asks, too, the stage's own question of the checkout: whether git
        /// tracks every file of each generator's folder.
        fn gate(&self, stages: &[&'static str]) -> Gate {
            let failed = Some("tools/ci.sh exited 1".to_string());
            if self.fails == Some("gate") {
                return Gate { exit: failed, ..Gate::default() };
            }
            let tracked =
                || crate::generate::generators().iter().all(|generator| crate::generate::uncommitted(self.root(), generator.output_dir).unwrap().is_empty());
            let mut ended = Vec::new();
            for stage in stages.iter().copied().take_while(|stage| self.called(stage).is_ok()) {
                ended.push((stage.to_string(), !self.failing.contains(&stage) && (stage != "generated" || tracked())));
            }
            let all_passed = ended.len() == stages.len() && ended.iter().all(|(_, passed)| *passed);
            Gate { ended, exit: if all_passed { self.gate_exit.map(str::to_string) } else { failed }, unrecorded: None }
        }
        fn record(&self, _: &Turn, section: &str) -> Result<(), String> {
            self.called("record")?;
            self.recorded.borrow_mut().push(section.to_string());
            Ok(())
        }
        fn versions(&self) -> Result<Vec<Newer>, String> {
            self.called("versions")?;
            self.versions.clone()
        }
    }

    fn touched_adaptation() -> Recheck {
        Recheck {
            id: "AD1".to_string(),
            crate_name: "craftbridge-effects".to_string(),
            touched: vec![Touched {
                item: "Session".to_string(),
                file: "crates/engine/src/lib.rs".to_string(),
                place: "lines 104-269, 301".to_string(),
                diff: "@@ -110 +110 @@\n-a\n+b\n".to_string(),
                proposed: vec![
                    Proposal { from: "104-269".to_string(), to: Ok("110-280".to_string()), added: vec!["`fn stop`".to_string()] },
                    Proposal { from: "301".to_string(), to: Err("the change rewrote line 301".to_string()), added: Vec::new() },
                ],
                elsewhere: vec!["`fn start` is no longer in the file, and the item may now live in another: no file the change added names it".to_string()],
            }],
        }
    }

    #[test]
    fn a_run_on_the_revision_the_tree_holds_changes_and_reads_nothing() {
        let mut fake = Fake::new();
        fake.taken = fake.held.clone();
        let outcome = update(&fake, "1").unwrap();
        assert_eq!((outcome.state, outcome.code()), (State::UpToDate, 0));
        assert_eq!(outcome.report, "upstream: up to date at EffectCraft 100000000000: nothing changed\n", "a pin that wrote no byte says so");
        assert_eq!(*fake.calls.borrow(), ["before", "pin"], "no adaptation compared, nothing regenerated, no gate, no record, no network");
        assert!(fake.recorded.borrow().is_empty());
        let mut abbreviated = Fake::new();
        abbreviated.taken = Revs { effectcraft: abbreviated.held.effectcraft.get(..8).unwrap_or_default().to_string(), ..abbreviated.held.clone() };
        assert_eq!(update(&abbreviated, "1").unwrap().state, State::UpToDate, "an abbreviated spelling of the revision held is the same revision");
    }

    /// A run on the revision the tree holds whose steps 1 and 2 put back a table edited by hand still stops
    /// as up to date, and its last line names what they wrote, from their own record, never "nothing
    /// changed": each part written alone, the layout alone among them, and several at once. What they wrote
    /// stays, since it is the tables as the script writes them.
    #[test]
    fn a_run_on_the_revision_the_tree_holds_names_each_table_it_rewrote() {
        use crate::upstream::Part;
        let ends = |written: Written| {
            let mut fake = Fake::new();
            fake.taken = fake.held.clone();
            fake.written = written;
            let outcome = update(&fake, "1").unwrap();
            assert_eq!((outcome.state, outcome.code()), (State::UpToDate, 0));
            assert_eq!(*fake.calls.borrow(), ["before", "pin"], "the run still stops after step 2");
            assert!(fake.holds_the_new_pin(), "what steps 1 and 2 rewrote is kept");
            outcome.report
        };
        for (part, name) in crate::upstream::NAMED_PARTS {
            assert_eq!(
                ends(Written { parts: vec![part], seeded: false }),
                format!("upstream: up to date at EffectCraft 100000000000, but this run rewrote rust/Cargo.toml ({name})\n")
            );
        }
        assert_eq!(
            ends(Written { parts: vec![Part::Patch], seeded: true }),
            "upstream: up to date at EffectCraft 100000000000, but this run rewrote rust/Cargo.toml ([patch]) and rust/Cargo.lock, started from upstream's and resolved\n"
        );
        assert_eq!(
            ends(Written { parts: vec![Part::Layout, Part::Pins, Part::Profile("dev"), Part::Profile("release")], seeded: false }),
            "upstream: up to date at EffectCraft 100000000000, but this run rewrote rust/Cargo.toml (the layout, the pins, [profile.dev], [profile.release])\n"
        );
    }

    /// The child of the test below: the update, on the steps a real run takes, of the revision the fixture
    /// tree already holds.
    #[test]
    #[ignore = "run by a_live_run_on_the_revision_held_names_the_patch_table_it_put_back, with CRAFTBRIDGE_UPSTREAM_CACHE naming its scratch cache"]
    fn child_takes_the_revision_the_tree_holds_live() {
        let (Some(tree), Some(full)) = (std::env::var_os("XTASK_UPDATE_TREE"), std::env::var_os("XTASK_UPDATE_FULL")) else { return };
        let full = full.into_string().unwrap();
        let outcome = update(&Live::new(Path::new(&tree)), full.get(..8).unwrap()).unwrap();
        assert_eq!((outcome.state, outcome.code()), (State::UpToDate, 0));
        assert_eq!(
            outcome.report,
            format!(
                "upstream: up to date at EffectCraft {}, but this run rewrote rust/Cargo.toml ([patch]) and rust/Cargo.lock, started from upstream's and resolved\n",
                short(&full)
            )
        );
    }

    /// The acceptance's own case through the steps a real run takes: a run on the revision the tree holds,
    /// whose `[patch]` table was edited by hand, writes it back and ends naming it, from the record steps 1
    /// and 2 kept. The child meets the machine's cache variable aimed at a scratch cache, and the variable
    /// naming the tree's update lock as `tools/update-upstream.sh` names it, which a test cannot set on its
    /// own process while other tests run beside it.
    #[test]
    fn a_live_run_on_the_revision_held_names_the_patch_table_it_put_back() {
        let fixture = crate::upstream::hand_edited_patch("update-live-hand-edit");
        fixture.tree.write(crate::adaptations::LIST, "[[adaptation]]\nid = \"AD1\"\nretired = \"0d1e2f3a4b5c\"\n");
        fixture.tree.write(crate::effects_api::SURFACE_FILE, "{}\n");
        for script in ["tools/env.sh", PUT_BACK] {
            crate::scratch::script_in(&fixture.tree, script, &[]);
        }
        crate::git::committed(&fixture.tree.0);
        let lock = git_dir(&fixture.tree.0).unwrap().join(UPDATE_LOCK);
        std::fs::write(&lock, "").unwrap();
        craftbridge_process::rerun(
            "update::tests::child_takes_the_revision_the_tree_holds_live",
            &[
                ("CRAFTBRIDGE_UPSTREAM_CACHE", fixture.cache.0.as_os_str()),
                (HELD, lock.as_os_str()),
                ("XTASK_UPDATE_TREE", fixture.tree.0.as_os_str()),
                ("XTASK_UPDATE_FULL", std::ffi::OsStr::new(&fixture.full)),
            ],
            "a live run on the revision the tree holds did not name the [patch] table it put back",
        )
        .unwrap();
        assert_eq!(std::fs::read_to_string(fixture.tree.0.join("rust/Cargo.toml")).unwrap(), fixture.script, "the table is back as the script writes it");
    }

    #[test]
    fn a_pin_that_moved_only_filmcraft_is_still_an_update() {
        let mut fake = Fake::new();
        fake.taken = Revs { filmcraft: "0123456789ab".to_string(), ..fake.held.clone() };
        assert_eq!(update(&fake, "1").unwrap().state, State::Clean, "the pin wrote a new FilmCraft revision, so the tree changed");
        assert_eq!(fake.calls.borrow().first(), Some(&"before"));
        assert!(fake.calls.borrow().contains(&"adaptations"), "{:?}", fake.calls.borrow());
    }

    /// The steps in order: those before the gate, then each of `GATE_STAGES` in turn, then `after`.
    fn in_order(after: &[&'static str]) -> Vec<&'static str> {
        ["before", "pin", "adaptations", "surface"].into_iter().chain(GATE_STAGES).chain(after.iter().copied()).collect()
    }

    /// A clean update runs every step, every stage of its gate among them, and its record's gate line
    /// says that the gate passed and names the stages it ran, by the command that runs them again.
    #[test]
    fn a_clean_update_runs_every_step_in_order_and_records_it() {
        let fake = Fake::new();
        let outcome = update(&fake, "2").unwrap();
        assert_eq!((outcome.state, outcome.code()), (State::Clean, 0));
        assert_eq!(*fake.calls.borrow(), in_order(&["record", "versions"]));
        let recorded = fake.recorded.borrow().join("");
        assert!(recorded.contains("- API: compatible") && recorded.contains("None named."), "{recorded}");
        assert!(recorded.contains(&format!("\n- Gate: passed (`{}`)\n", gate_command())), "{recorded}");
        assert!(outcome.report.contains("every version of the Android build is at its newest release"), "{}", outcome.report);
    }

    #[test]
    fn an_adaptation_the_revision_touched_is_named_and_the_run_still_completes() {
        let mut fake = Fake::new();
        fake.recheck = vec![touched_adaptation()];
        fake.moved = vec![Moved {
            id: "AD6".to_string(),
            item: "LayerCache".to_string(),
            file: "crates/render/src/cache.rs".to_string(),
            from: "39".to_string(),
            to: "41".to_string(),
        }];
        fake.versions = Ok(vec![newer_agp()]);
        let outcome = update(&fake, "2").unwrap();
        assert_eq!((outcome.state, outcome.code()), (State::Recheck, 0), "the update merges once each is rechecked: the run itself succeeds");
        // The lines are put in apart: written beside the path, they would be a citation the `citations` check refuses.
        let place = format!("Session (crates/engine/src/lib.rs, {})", "lines 104-269, 301");
        let named = format!(
            "upstream: RECHECK AD1 (craftbridge-effects) against upstream's new code\n  {place}\n    lines 104-269: now 110-280, to confirm, with `fn stop` new among them\n    lines 301: none to propose: the change rewrote line 301\n    `fn start` is no longer in the file, and the item may now live in another: no file the change added names it\n@@ -110 +110 @@\n-a\n+b\n"
        );
        assert!(outcome.report.contains(&named), "the adaptation, what is proposed for each of its lines and the diff: {}", outcome.report);
        assert!(outcome.report.contains("agp 9.5.1") && outcome.report.contains("9.5.2"), "the version and its newer release: {}", outcome.report);
        assert!(outcome.report.contains("AD6: LayerCache (crates/render/src/cache.rs) moved from lines 39 to 41"), "{}", outcome.report);
        let recorded = fake.recorded.borrow().join("");
        assert!(recorded.contains("- AD1 (craftbridge-effects): resolved by:"), "the record names it for the recheck to resolve: {recorded}");
        assert!(recorded.contains(&format!("  - {place}\n")), "with each touched place, and no line proposed for it: {recorded}");
        assert!(recorded.contains("- AD6: LayerCache (crates/render/src/cache.rs): listed at 39, now at 41"), "and the lines to refresh: {recorded}");
    }

    #[test]
    fn the_report_lists_retired_entries_apart_from_the_live_ones() {
        let mut fake = Fake::new();
        fake.recheck = vec![touched_adaptation()];
        fake.retired = vec![Retired { id: "AD5".to_string(), replaced_by: "0d1e2f3a4b5c".to_string() }];
        let outcome = update(&fake, "2").unwrap();
        let lines: Vec<&str> = outcome.report.lines().collect();
        assert!(lines.contains(&"upstream: retired: AD5 replaced upstream by 0d1e2f3a4b5c"), "the retired entry on its own line: {}", outcome.report);
        assert!(lines.iter().any(|line| line.starts_with("upstream: RECHECK AD1")), "the live adaptation is still named apart: {}", outcome.report);
    }

    #[test]
    fn a_breaking_surface_ends_the_run_with_exit_2() {
        let mut fake = Fake::new();
        fake.breaking = true;
        let outcome = update(&fake, "2").unwrap();
        assert_eq!((outcome.state, outcome.code()), (State::Breaking, 2));
        assert!(outcome.report.contains("BREAKING") && outcome.report.contains("removed command anim.addKeyframe"), "{}", outcome.report);
        let recorded = fake.recorded.borrow().join("");
        assert!(recorded.contains("breaking change") && recorded.contains("```text\nremoved command anim.addKeyframe\n```\n"), "{recorded}");
    }

    /// A release step 7 finds.
    fn newer_agp() -> Newer {
        Newer { name: "agp".to_string(), current: "9.5.1".to_string(), newest: "9.5.2".to_string(), from: "com.android.tools.build:gradle".to_string() }
    }

    /// The stages of [`GATE_STAGES`] but `left_out`, as a line lists them.
    fn stages_but(left_out: &[&str]) -> String {
        GATE_STAGES.iter().filter(|stage| !left_out.contains(stage)).copied().collect::<Vec<_>>().join(", ")
    }

    /// A stage of the gate that fails, `rust_test` here, fails the gate after every other stage has run:
    /// the run ends with exit 1, its report lists the newer releases and ends by naming the stage, its record
    /// names each stage as failed or passed, and the tree keeps the new pin. Two stages that fail are both named.
    #[test]
    fn a_failing_stage_fails_the_gate_names_it_and_keeps_the_new_pin() {
        let mut fake = Fake::new();
        fake.failing = vec!["rust_test"];
        fake.breaking = true;
        fake.versions = Ok(vec![newer_agp()]);
        let outcome = update(&fake, "2").unwrap();
        assert_eq!((outcome.state, outcome.code()), (State::GateFailed, 1), "a failing gate outranks a breaking change");
        assert_eq!(*fake.calls.borrow(), in_order(&["record", "versions"]), "every stage runs, the ones after the failing one too, and then steps 6 and 7");
        assert!(outcome.report.contains(&format!("upstream: newer release: {}\n", newer_agp().line())), "{}", outcome.report);
        assert!(
            outcome.report.ends_with("upstream: GATE FAILED (failed: rust_test; tools/ci.sh exited 1), as its output above says; the tree holds the new pin\n"),
            "{}",
            outcome.report
        );
        let recorded = fake.recorded.borrow().join("");
        let line = format!("\n- Gate: failed (`{}`): failed: rust_test; passed: {}; tools/ci.sh exited 1\n", gate_command(), stages_but(&["rust_test"]));
        assert!(recorded.contains(&line), "{recorded}");
        assert!(fake.holds_the_new_pin(), "a gate that failed after the regeneration keeps the new pin");
        let mut two = Fake::new();
        two.failing = vec!["generated", "rust_test"];
        let outcome = update(&two, "2").unwrap();
        assert!(
            outcome.report.contains("upstream: GATE FAILED (failed: rust_test, generated; tools/ci.sh exited 1), as"),
            "in the gate's order: {}",
            outcome.report
        );
        assert!(two.recorded.borrow().join("").contains("`): failed: rust_test, generated; passed: doctor, "), "{:?}", two.recorded.borrow());
    }

    /// A gate whose every stage passed while `tools/ci.sh` exited 1, as when its own cleanup fails at the end,
    /// fails: the report names no stage, only how the run ended, the record names every stage as passed and
    /// the exit beside them, and the run ends with exit 1 holding the new pin. The tree's own gate, with its
    /// stages planted to pass and its end to exit 1, is read so.
    #[test]
    fn a_gate_that_exits_1_with_every_stage_passed_fails_and_names_no_stage() {
        let mut fake = Fake::new();
        fake.gate_exit = Some("tools/ci.sh exited 1");
        let outcome = update(&fake, "2").unwrap();
        assert_eq!((outcome.state, outcome.code()), (State::GateFailed, 1));
        assert!(
            outcome.report.ends_with("upstream: GATE FAILED (tools/ci.sh exited 1), as its output above says; the tree holds the new pin\n"),
            "{}",
            outcome.report
        );
        let line = format!("\n- Gate: failed (`{}`): passed: {}; tools/ci.sh exited 1\n", gate_command(), stages_but(&[]));
        assert!(fake.recorded.borrow().join("").contains(&line), "{:?}", fake.recorded.borrow());
        assert_eq!(*fake.calls.borrow(), in_order(&["record", "versions"]), "the versions are looked up all the same");
        assert!(fake.holds_the_new_pin());
        let end = "  echo \"ci: ok (${selected[*]})\"\n";
        let ended = format!("{end}  exit 1\n");
        let gate = planted_gate("true", "", &[(end, ended.as_str())]);
        let all_passed = GATE_STAGES.iter().map(|stage| (stage.to_string(), true)).collect();
        assert_eq!(Live::new(&gate.0).gate(&GATE_STAGES), Gate { ended: all_passed, exit: Some("tools/ci.sh exited 1".to_string()), unrecorded: None });
    }

    /// A gate whose run stops in a stage, `conformance` here, after another failed, keeps the verdict of each
    /// stage that ended: the record names the failed one, each with no verdict, and each that passed, the
    /// report the first two, and the run ends with exit 1 holding the new pin.
    #[test]
    fn a_gate_that_stops_keeps_the_verdict_of_each_stage_that_ended() {
        let mut fake = Fake::new();
        fake.failing = vec!["rust_test"];
        fake.fails = Some("conformance");
        let outcome = update(&fake, "2").unwrap();
        assert_eq!((outcome.state, outcome.code()), (State::GateFailed, 1));
        let unheard = stages_but(&["doctor", "rules", "rust_fmt", "rust_clippy", "rust_test"]);
        let recorded = fake.recorded.borrow().join("");
        let line = format!(
            "\n- Gate: failed (`{}`): failed: rust_test; no verdict: {unheard}; passed: doctor, rules, rust_fmt, rust_clippy; tools/ci.sh exited 1\n",
            gate_command()
        );
        assert!(recorded.contains(&line), "{recorded}");
        assert!(
            outcome.report.ends_with(&format!(
                "upstream: GATE FAILED (failed: rust_test; no verdict: {unheard}; tools/ci.sh exited 1), as its output above says; the tree holds the new pin\n"
            )),
            "{}",
            outcome.report
        );
        assert_eq!(fake.calls.borrow().iter().rev().take(2).collect::<Vec<_>>(), [&"versions", &"record"], "the record is written and the versions looked up");
        assert!(fake.holds_the_new_pin());
    }

    /// A gate whose file holds no verdict is recorded as such, with how the run ended, and names no stage as
    /// failed or as anything else, since a missing line says nothing of what ran: the run ends with exit 1,
    /// holding the new pin, once it has looked up the versions. So for a run that ends before any stage, and for the tree's
    /// own gate whose every stage passes while every verdict write fails.
    #[test]
    fn a_gate_that_records_no_verdict_is_recorded_as_such_and_names_no_stage() {
        let mut fake = Fake::new();
        fake.fails = Some("gate");
        let outcome = update(&fake, "2").unwrap();
        assert_eq!((outcome.state, outcome.code()), (State::GateFailed, 1));
        let recorded = fake.recorded.borrow().join("");
        let line = format!("\n- Gate: no verdict (`{}`): no verdict recorded; tools/ci.sh exited 1\n", gate_command());
        assert!(recorded.contains(&line), "{recorded}");
        assert!(!recorded.contains("failed:") && !recorded.contains("passed:"), "no stage is named: {recorded}");
        assert!(
            outcome.report.ends_with(
                "upstream: GATE GAVE NO VERDICT (no verdict recorded; tools/ci.sh exited 1), as its output above says; the tree holds the new pin\n"
            ),
            "{}",
            outcome.report
        );
        assert_eq!(fake.calls.borrow().iter().rev().take(2).collect::<Vec<_>>(), [&"versions", &"record"]);
        assert!(fake.holds_the_new_pin());
        let unwritable = planted_gate(": >\"$results\"; chmod 444 \"$results\"", "", &[]);
        let read = Live::new(&unwritable.0).gate(&GATE_STAGES);
        assert_eq!(read, Gate { exit: Some("tools/ci.sh exited 1".to_string()), ..Gate::default() });
        let surface = SurfaceDiff { breaking: false, report: String::new() };
        assert!(section(&revs("1"), &revs("2"), &Comparison::default(), &surface, &read).contains(&line), "every stage passed, and no verdict was written");
    }

    /// The tree's own gate, with what runs before its first stage planted, every stage of [`GATE_STAGES`] planted
    /// to pass but those `stages` plants after them, and `ends` planted: it starts each run by writing to
    /// `starts`, and `start` decides whether it goes on. Its stages' lines go nowhere, so no planted verdict reads
    /// as a real stage's in a test run's output.
    fn planted_gate(start: &str, stages: &str, ends: &[(&str, &str)]) -> crate::scratch::Scratch {
        let passing: String = GATE_STAGES.iter().map(|stage| format!("stage_{stage}() {{ :; }}\n")).collect();
        let planted = format!(
            "exec >/dev/null 2>&1\npinned_toolchain() {{ :; }}\ncraftbridge_refuse_switches() {{ echo started >>\"$CRAFTBRIDGE_ROOT/starts\"; {start}; }}\nxtask() {{ :; }}\ncraftbridge_load_pins() {{ :; }}\n{passing}{stages}"
        );
        let anchor = "pinned_toolchain \"$CRAFTBRIDGE_ROOT/rust\"\n";
        let first = format!("{planted}{anchor}");
        crate::scratch::planted_gate("update-gate", &[[(anchor, first.as_str())].as_slice(), ends].concat())
    }

    /// The update runs the tree's own `tools/ci.sh` once over every stage and reads each verdict it writes, with
    /// how the run ended: with `rules` failing and the run stopping in `rust_fmt`, it hears the doctor's pass
    /// and `rules`' failure and no more, from one start, and the exit; with the start refused before any stage,
    /// no verdict and the exit; and with no gate to start, no verdict and the system's error.
    #[test]
    fn the_update_runs_the_gate_once_and_reads_each_verdict_it_writes() {
        let gate = planted_gate("true", "stage_rules() { false; }\nstage_rust_fmt() { exit 7; }\n", &[]);
        let ended = vec![("doctor".to_string(), true), ("rules".to_string(), false)];
        assert_eq!(Live::new(&gate.0).gate(&GATE_STAGES), Gate { ended, exit: Some("tools/ci.sh exited 7".to_string()), unrecorded: None });
        assert_eq!(std::fs::read_to_string(gate.0.join("starts")).unwrap(), "started\n", "one start for every stage");
        let refused = planted_gate("false", "", &[]);
        assert_eq!(Live::new(&refused.0).gate(&GATE_STAGES), Gate { exit: Some("tools/ci.sh exited 1".to_string()), ..Gate::default() });
        let none = crate::scratch::Scratch::new("update-no-gate");
        let unstarted = Live::new(&none.0).gate(&GATE_STAGES);
        assert!(unstarted.ended.is_empty() && unstarted.exit.as_ref().is_some_and(|why| why.starts_with("tools/ci.sh could not start: ")), "{unstarted:?}");
    }

    /// A verdict `tools/ci.sh` cannot write, as on a full disk, ends nothing: every later stage still runs and
    /// writes its verdict, and the run exits 1, so the update reads that stage as one with no verdict, every
    /// other as passed, and the gate fails. So for `rules`, and for the last stage, `duplicates`, whose
    /// write leaves no byte, which no later line shows to have run.
    #[test]
    fn the_gate_goes_on_past_a_verdict_it_cannot_write() {
        for (unwritten, after) in [("rules", "stage_rust_fmt() { chmod 644 \"$results\"; }\n"), ("duplicates", "")] {
            let gate = planted_gate("true", &format!("stage_{unwritten}() {{ chmod 444 \"$results\"; }}\n{after}"), &[]);
            let read = Live::new(&gate.0).gate(&GATE_STAGES);
            let ended: Vec<(String, bool)> = GATE_STAGES.iter().filter(|stage| **stage != unwritten).map(|stage| (stage.to_string(), true)).collect();
            assert_eq!(read, Gate { ended, exit: Some("tools/ci.sh exited 1".to_string()), unrecorded: None });
            assert_eq!(read.said(false), format!("no verdict: {unwritten}; tools/ci.sh exited 1"));
        }
    }

    /// The verdicts are read a line at a time: a last line cut short, as a file that took part of it leaves,
    /// keeps every whole verdict before it, and the record says that its verdicts are not all recorded, every
    /// stage with none as having no verdict, since any may have ended; a line that is no verdict, among others,
    /// is named the same way, and the stages around it keep theirs. No file at all holds no verdict.
    #[test]
    fn a_line_cut_short_keeps_the_verdicts_before_it() {
        let folder = crate::scratch::Scratch::new("update-verdicts");
        let results = folder.0.join("results");
        std::fs::write(&results, "doctor passed\nrules f").unwrap();
        let (ended, unrecorded) = verdicts(&results);
        assert_eq!((ended.clone(), unrecorded.clone()), (vec![("doctor".to_string(), true)], Some("\"rules f\" is no whole verdict".to_string())));
        let gate = Gate { ended, exit: Some("tools/ci.sh exited 1".to_string()), unrecorded };
        assert_eq!(
            gate.said(true),
            format!(
                "no verdict: {}; passed: doctor; its verdicts are not all recorded: \"rules f\" is no whole verdict; tools/ci.sh exited 1",
                stages_but(&["doctor"])
            )
        );
        std::fs::write(&results, "doctor passed\nrules maybe\nrust_fmt failed\n").unwrap();
        assert_eq!(
            verdicts(&results),
            (vec![("doctor".to_string(), true), ("rust_fmt".to_string(), false)], Some("\"rules maybe\" is no whole verdict".to_string()))
        );
        assert_eq!(verdicts(&folder.0.join("none")), (Vec::new(), None));
    }

    #[test]
    fn versions_that_could_not_be_looked_up_fail_the_run_after_the_update_is_recorded() {
        let mut fake = Fake::new();
        fake.versions = Err("offline".to_string());
        let outcome = update(&fake, "2").unwrap();
        assert_eq!((outcome.state, outcome.code()), (State::Clean, 1));
        assert!(outcome.unchecked.is_some_and(|why| why.contains("offline")));
        assert_eq!(fake.recorded.borrow().len(), 1);
        // So after a gate that failed, whose own failure the run still ends with.
        let mut failed = Fake::new();
        failed.failing = vec!["rust_test"];
        failed.versions = Err("offline".to_string());
        let outcome = update(&failed, "2").unwrap();
        assert_eq!((outcome.state, outcome.code()), (State::GateFailed, 1));
        assert!(outcome.unchecked.is_some_and(|why| why.contains("offline")));
        assert!(outcome.report.contains("upstream: GATE FAILED (failed: rust_test") && !outcome.report.contains("newest release"), "{}", outcome.report);
        assert!(failed.recorded.borrow().join("").contains("\n- Gate: failed ("));
    }

    /// The record is made with its heading and each update appended, each time replaced whole: a reader that
    /// opened it before an append still reads the record as it was.
    #[test]
    fn the_record_is_made_with_its_heading_and_each_update_is_appended() {
        use std::io::Read;
        let scratch = crate::scratch::Scratch::new("update-record");
        let turn = Turn::take(&scratch.0, &|_| Ok(())).unwrap();
        append_record(&turn, "## one\n\n").unwrap();
        let (before, mut reader) = (std::fs::read_to_string(scratch.0.join(RECORD)).unwrap(), std::fs::File::open(scratch.0.join(RECORD)).unwrap());
        append_record(&turn, "## two\n\n").unwrap();
        let text = std::fs::read_to_string(scratch.0.join(RECORD)).unwrap();
        assert!(text.starts_with("# Upstream updates") && text.ends_with("## one\n\n## two\n\n"), "{text}");
        let mut read = String::new();
        reader.read_to_string(&mut read).unwrap();
        assert_eq!(read, before, "a reader that opened the record before the append reads it whole as it was");
    }

    /// The marker is replaced whole: a reader that opened it before it is marked again reads it as it was.
    #[test]
    fn the_marker_is_replaced_whole() {
        use std::io::Read;
        let scratch = crate::scratch::Scratch::new("update-marker");
        let marker = scratch.0.join(MARKER);
        mark_window(&marker, "first", &[MANIFEST]).unwrap();
        let mut reader = std::fs::File::open(&marker).unwrap();
        mark_window(&marker, "second", &[MANIFEST, LOCK]).unwrap();
        let mut read = String::new();
        reader.read_to_string(&mut read).unwrap();
        assert_eq!((read, std::fs::read_to_string(&marker).unwrap()), (format!("first\n{MANIFEST}\n"), format!("second\n{MANIFEST}\n{LOCK}\n")));
    }

    /// A file is answered for once where two packages, or the two apps' libraries, moved between the same commits.
    #[test]
    fn the_files_a_change_added_are_the_new_ones_that_hold_a_word_once_each() {
        let (caches, mut revisions) = between(&[
            (
                Repository::Effectcraft,
                &[("held.rs", "")],
                &[("held.rs", "Avc"), ("a.rs", "x(Avc)"), ("b.rs", "AvcConfig"), ("c.md", "run_script\n"), ("d.rs", "my_run_script")],
            ),
            (Repository::EffectcraftLibraries, &[("held.rs", "")], &[("held.rs", ""), ("e.rs", "Avc")]),
        ]);
        let (old, new) = revisions.changed.last().map(|(.., old, new)| (old.clone(), new.clone())).unwrap();
        let again = crate::upstream::Cache::at(caches[1].0.clone()).unwrap();
        revisions.changed.push((Repository::FilmcraftLibraries, Some("craft-media".to_string()), again, old, new));
        let found: Vec<(Repository, String)> =
            revisions.added(&["Avc", "run_script"]).unwrap().into_iter().map(|(repository, file, _)| (repository, file)).collect();
        let named = |repository: Repository, file: &str| (repository, file.to_string());
        assert_eq!(
            found,
            [named(Repository::Effectcraft, "a.rs"), named(Repository::Effectcraft, "c.md"), named(Repository::EffectcraftLibraries, "e.rs")],
            "neither a file that was there nor one that holds a longer name"
        );
    }

    fn numbered(lines: usize, changed: Option<usize>) -> String {
        (1..=lines).map(|line| if Some(line) == changed { format!("changed {line}\n") } else { format!("line {line}\n") }).collect()
    }

    /// Whether a place is EffectCraft's command line, whose code the entries that mirror it list.
    fn command_line(place: &crate::adaptations::Location) -> bool {
        place.repository == Repository::Effectcraft && place.file.starts_with("apps/effectcraft-cli/")
    }

    /// The ids a printed report names for a recheck, each read off its own `RECHECK` line, so one id
    /// that begins another (`AD1`, `AD13`) is never taken for it.
    fn rechecked(printed: &str) -> BTreeSet<&str> {
        printed.lines().filter_map(|line| line.strip_prefix("upstream: RECHECK ")).filter_map(|rest| rest.split(' ').next()).collect()
    }

    const FIXTURE_LIST: &str = r#"
[[adaptation]]
id = "AD1"
crate = "craftbridge-effects"
depends = [{ item = "Session", at = [{ file = "crates/engine/src/lib.rs", lines = ["10-20"] }] }]

[[adaptation]]
id = "AD2"
crate = "craftbridge-effects"
depends = [{ item = "Backend", at = [{ file = "crates/automation/src/backend.rs", lines = ["5-8"] }] }]

[[adaptation]]
id = "AD3"
crate = "craftbridge-effects"
depends = [{ item = "queue", at = [{ file = "crates/engine/src/render_queue.rs" }] }]
"#;

    /// The given list compared, with real git, between a revision holding the numbered fixture files
    /// and one holding `second` instead.
    fn compared_against(list_text: &str, second: &[(&str, &str)]) -> Comparison {
        let session = numbered(40, None);
        let backend = numbered(30, None);
        let first = [
            ("crates/engine/src/lib.rs", session.as_str()),
            ("crates/automation/src/backend.rs", backend.as_str()),
            ("crates/engine/src/render_queue.rs", backend.as_str()),
        ];
        let (_caches, revisions) = between(&[(Repository::Effectcraft, &first, second)]);
        let list = crate::adaptations::parse(list_text).unwrap();
        assert!(crate::adaptations::missing(&list, &revisions).unwrap().is_empty());
        crate::adaptations::compare(&list, &revisions).unwrap()
    }

    /// The fixture list compared, with real git, between a revision holding its three files and one
    /// holding `second` instead.
    fn compared_with(second: &[(&str, &str)]) -> Comparison {
        compared_against(FIXTURE_LIST, second)
    }

    /// The same, with only the first adaptation's file changed to `session`.
    fn compared(session: &str) -> Comparison {
        let backend = numbered(30, None);
        compared_with(&[("crates/engine/src/lib.rs", session), ("crates/automation/src/backend.rs", &backend), ("crates/engine/src/render_queue.rs", &backend)])
    }

    /// A resolved graph to put fixture crates into: one app crate of EffectCraft depending on two copies
    /// of one library package, which the app builds at two revisions at once, and one app crate of
    /// FilmCraft building craft-video at a revision other than EffectCraft's.
    fn split_graph() -> Vec<crate::meta::Crate> {
        let krate = |name: &str, id: &str, source: Option<&str>, manifest_path: &str, depends_on: &[&str]| crate::meta::Crate {
            name: name.to_string(),
            id: id.to_string(),
            source: source.map(str::to_string),
            edition: "2024".to_string(),
            target_editions: Vec::new(),
            manifest_path: manifest_path.to_string(),
            dependencies: Vec::new(),
            library_targets: Vec::new(),
            build_script: None,
            depends_on: depends_on.iter().map(|id| id.to_string()).collect(),
            member: false,
            default_member: false,
            binary_targets: Vec::new(),
        };
        vec![
            krate(
                "effectcraft-media",
                "ec#1",
                Some("git+https://github.com/storytold/effectcraft?rev=ee#ee"),
                "/c/checkouts/effectcraft-hash/ee/crates/media/Cargo.toml",
                &["audio-one", "audio-two", "video-one"],
            ),
            krate(
                "craft-audio",
                "audio-one",
                Some("git+https://github.com/storytold/craft-libs?rev=aaaa#aaaa"),
                "/c/checkouts/craft-libs-hash/aaaa/crates/audio/Cargo.toml",
                &[],
            ),
            krate(
                "craft-audio",
                "audio-two",
                Some("git+https://github.com/storytold/craft-libs?rev=bbbb#bbbb"),
                "/c/checkouts/craft-libs-hash/bbbb/crates/audio/Cargo.toml",
                &[],
            ),
            krate(
                "craft-video",
                "video-one",
                Some("git+https://github.com/storytold/craft-libs?rev=cccc#cccc"),
                "/c/checkouts/craft-libs-hash/cccc/crates/video/Cargo.toml",
                &[],
            ),
            krate(
                "filmcraft-codecs",
                "fc#1",
                Some("git+https://github.com/storytold/filmcraft?rev=ff#ff"),
                "/c/checkouts/filmcraft-hash/ff/crates/codecs/Cargo.toml",
                &["video-two"],
            ),
            krate(
                "craft-video",
                "video-two",
                Some("git+https://github.com/storytold/craft-libs?rev=dddd#dddd"),
                "/c/checkouts/craft-libs-hash/dddd/crates/video/Cargo.toml",
                &[],
            ),
        ]
    }

    /// A list reading one place of `app`'s build of the libraries at the named file.
    fn app_place(app: &str, file: &str) -> Vec<Adaptation> {
        crate::adaptations::parse(&format!(
            "[[adaptation]]\nid = \"AD1\"\ncrate = \"c\"\nrepository = \"{app}\"\ndepends = [\n  {{ item = \"a\", at = [{{ repository = \"storytold/craft-libs\", file = \"{file}\" }}] }},\n]\n"
        ))
        .unwrap()
    }

    /// A place in the Craft libraries is read at the revision the entry's app builds the package holding
    /// it at, which the resolved graph says: in the workspace, each app's list reads a place in
    /// craft-media at a revision the lock holds.
    #[test]
    fn the_libraries_are_read_at_the_revision_each_app_builds_the_package_holding_the_place_at() {
        let crates = crate::meta::read(&crate::repo_root().join("rust"), crate::meta::Graph::Resolved).unwrap();
        let list = crate::adaptations::read(&crate::repo_root()).unwrap();
        let lock = std::fs::read_to_string(crate::repo_root().join("rust/Cargo.lock")).unwrap();
        let revisions = listed_revisions(&crates, &list).unwrap();
        for (side, read_at) in &revisions {
            assert!(!read_at.is_empty(), "{side:?} reads at least one library package");
            for (package, commit) in read_at {
                assert!(lock.contains(&format!("craft-libs?rev={commit}#{commit}")), "{side:?} reads {package} at a revision the lock does not hold: {commit}");
            }
        }
        let at = |side: Repository, package: &str| revisions.iter().find(|(known, _)| *known == side).and_then(|(_, read_at)| read_at.get(package).cloned());
        let (film, effects) = (Repository::FilmcraftLibraries, Repository::EffectcraftLibraries);
        assert!(at(film, "craft-media").is_some() && at(effects, "craft-media").is_some(), "both apps' lists read a place in craft-media");
    }

    /// Each app's place in a package is read at the revision that app builds the package at, told from
    /// the other app's by the graph alone, whether or not the pin has the two apps agree.
    #[test]
    fn each_apps_place_is_read_at_its_own_revision_of_the_package() {
        assert_eq!(read_at("storytold/effectcraft", "crates/video/src/lib.rs"), ["cccc".to_string()]);
        assert_eq!(read_at("storytold/filmcraft", "crates/video/src/lib.rs"), ["dddd".to_string()]);
    }

    /// The revisions `app`'s place at `file` in the libraries is read at, over the fixture graph.
    fn read_at(app: &str, file: &str) -> Vec<String> {
        listed_revisions(&split_graph(), &app_place(app, file)).unwrap().into_iter().flat_map(|(_, read_at)| read_at.into_values()).collect()
    }

    /// A package the app builds at two revisions leaves a place in it unable to say which it is read at,
    /// and is refused by name and revision: a split of one package says nothing about the packages its
    /// other places sit in, which are read at their own one revision each.
    #[test]
    fn a_package_built_at_two_revisions_refuses_a_place_in_it_and_says_nothing_about_the_others() {
        let crates = split_graph();
        let refused = listed_revisions(&crates, &app_place("storytold/effectcraft", "crates/audio/src/lib.rs")).unwrap_err();
        assert!(refused.contains("craft-audio") && refused.contains("aaaa") && refused.contains("bbbb") && refused.contains("effectcraft"), "{refused}");
        assert_eq!(
            read_at("storytold/effectcraft", "crates/video/src/lib.rs"),
            ["cccc".to_string()],
            "a split in one package leaves a place in another readable at its one revision"
        );
    }

    /// A place no library package holds has no revision it could be read at, and is refused too.
    #[test]
    fn a_place_no_library_package_holds_is_refused() {
        let refused = listed_revisions(&split_graph(), &app_place("storytold/effectcraft", "crates/nonesuch/src/lib.rs")).unwrap_err();
        assert!(refused.contains("crates/nonesuch/src/lib.rs") && refused.contains("no Craft library package holds"), "{refused}");
    }

    /// A place of the libraries is compared between the revisions of the package whose folder holds it,
    /// which the longest matching folder says.
    #[test]
    fn a_place_of_the_libraries_routes_to_the_package_whose_folder_holds_it() {
        let revisions = CacheRevisions {
            changed: Vec::new(),
            folders: [("craft-audio".to_string(), "crates/audio".to_string()), ("craft-media".to_string(), "crates/media".to_string())].into_iter().collect(),
        };
        assert_eq!(revisions.package_of("crates/media/src/isobmff/codec.rs").as_deref(), Some("craft-media"));
        assert_eq!(revisions.package_of("crates/audio/src/lib.rs").as_deref(), Some("craft-audio"));
        assert_eq!(revisions.package_of("crates/mediafoo/x.rs"), None, "a folder prefix that is not a path prefix names no package");
    }

    #[test]
    fn a_list_names_each_library_side_it_reads_once_and_a_repository_left_alone_is_not_compared() {
        let list = crate::adaptations::parse(
            "[[adaptation]]\nid = \"AD1\"\ncrate = \"c\"\nrepository = \"storytold/filmcraft\"\ndepends = [\n  { item = \"a\", at = [{ repository = \"storytold/craft-libs\", file = \"crates/media/src/a.rs\" }] },\n  { item = \"b\", at = [{ repository = \"storytold/craft-libs\", file = \"crates/media/src/b.rs\" }, { file = \"crates/codecs/src/lib.rs\" }] },\n]\n",
        )
        .unwrap();
        assert_eq!(library_sides(&list), [Repository::FilmcraftLibraries]);
        let nothing = CacheRevisions { changed: Vec::new(), folders: BTreeMap::new() };
        assert_eq!(nothing.holds(Repository::FilmcraftLibraries, "crates/media/src/a.rs"), Ok(true));
        assert_eq!(nothing.diff(Repository::FilmcraftLibraries, "crates/media/src/a.rs"), Ok(String::new()));
    }

    #[test]
    fn a_fixture_revision_that_touches_an_item_of_an_adaptation_names_it() {
        let found = compared(&numbered(40, Some(15)));
        assert_eq!(found.recheck.iter().map(|recheck| recheck.id.as_str()).collect::<Vec<_>>(), ["AD1"], "only the adaptation whose lines changed");
        assert!(found.recheck.first().and_then(|recheck| recheck.touched.first()).is_some_and(|touched| touched.diff.contains("+changed 15")));
    }

    #[test]
    fn a_fixture_revision_that_changes_a_listed_file_below_its_lines_names_nothing() {
        assert_eq!(compared(&numbered(40, Some(30))), Comparison::default());
    }

    #[test]
    fn a_fixture_revision_that_adds_lines_above_an_item_names_where_they_moved() {
        let found = compared(&format!("new 1\nnew 2\nnew 3\n{}", numbered(40, None)));
        assert!(found.recheck.is_empty(), "{found:?}");
        assert_eq!(
            found.moved.iter().map(|moved| (moved.id.as_str(), moved.from.as_str(), moved.to.as_str())).collect::<Vec<_>>(),
            [("AD1", "10-20", "13-23")]
        );
    }

    #[test]
    fn a_fixture_revision_that_changes_no_listed_file_names_nothing() {
        assert_eq!(compared(&numbered(40, None)), Comparison::default());
    }

    /// A fixture list with a retired entry, compared against a revision that changes a live entry's
    /// lines: the live one is named for the recheck and the retired one is shown apart, in the
    /// comparison and in the report printed from it, and the retired entry is looked for in no file,
    /// since it lists none.
    #[test]
    fn a_fixture_revision_shows_a_retired_entry_apart_from_the_live_ones() {
        let backend = numbered(30, None);
        let session = numbered(40, Some(15));
        let found = compared_against(
            &format!("{FIXTURE_LIST}\n[[adaptation]]\nid = \"AD4\"\nretired = \"0d1e2f3a4b5c\"\n"),
            &[("crates/engine/src/lib.rs", &session), ("crates/automation/src/backend.rs", &backend), ("crates/engine/src/render_queue.rs", &backend)],
        );
        assert_eq!(found.recheck.iter().map(|recheck| recheck.id.as_str()).collect::<Vec<_>>(), ["AD1"], "the live adaptation whose lines changed");
        assert_eq!(found.retired, [Retired { id: "AD4".to_string(), replaced_by: "0d1e2f3a4b5c".to_string() }], "the retired entry, named apart");
        let printed = report(&revs("1"), &revs("2"), &found, &SurfaceDiff { breaking: false, report: String::new() }, None, None);
        assert_eq!(
            printed.lines().filter(|line| line.contains("AD4")).collect::<Vec<_>>(),
            ["upstream: retired: AD4 replaced upstream by 0d1e2f3a4b5c"],
            "the retired entry on a line of its own, and on no recheck or moved line: {printed}"
        );
        assert!(printed.lines().any(|line| line.starts_with("upstream: RECHECK AD1 ")), "the live entry rechecked: {printed}");
    }

    #[test]
    fn a_fixture_revision_that_deletes_or_renames_a_listed_file_names_its_adaptation() {
        let session = numbered(40, None);
        let found = compared_with(&[("crates/engine/src/lib.rs", &session), ("crates/engine/src/queue/mod.rs", &numbered(30, None))]);
        assert_eq!(
            found.recheck.iter().map(|recheck| recheck.id.as_str()).collect::<Vec<_>>(),
            ["AD2", "AD3"],
            "a file gone from its path, deleted or under another name, is a change to all of it: {found:?}"
        );
    }

    #[test]
    fn a_fixture_revision_that_changes_a_file_git_calls_binary_still_names_it() {
        let with_nul: String =
            (1..=40).map(|line| if line == 15 { "\0 a NUL byte on a listed line\n".to_string() } else { format!("line {line}\n") }).collect();
        let found = compared(&with_nul);
        assert_eq!(found.recheck.iter().map(|recheck| recheck.id.as_str()).collect::<Vec<_>>(), ["AD1"], "{found:?}");
    }

    /// The real list, compared between fixture revisions the way step 3 compares it between the pin's,
    /// with one line of EffectCraft's command line changed at a time: the first and the last line of
    /// every place the list names there, and the line on either side of each. Every plant names, in
    /// the update loop's report, exactly the adaptations with a place that holds the changed line, so a
    /// change inside the code an adaptation mirrors names it and a change beside that code names it
    /// only where another of its places holds the line. The places, the files and the fixture's length
    /// are read off the list, so the test states no second copy of any of them. Only the command
    /// line's places are compared: every other place lies in a file no fixture revision holds, so its
    /// diff is empty and it can name nothing.
    #[test]
    fn a_fixture_revision_in_the_command_line_code_the_real_list_names_names_those_adaptations() {
        let list: Vec<Adaptation> = crate::adaptations::read(&crate::repo_root())
            .unwrap()
            .into_iter()
            .map(|entry| Adaptation {
                relies: entry
                    .relies
                    .iter()
                    .map(|item| crate::adaptations::Relies {
                        item: item.item.clone(),
                        at: item.at.iter().filter(|place| command_line(place)).cloned().collect(),
                    })
                    .filter(|item| !item.at.is_empty())
                    .collect(),
                ..entry
            })
            .collect();
        let places: Vec<&crate::adaptations::Location> = list.iter().flat_map(|entry| &entry.relies).flat_map(|item| &item.at).collect();
        assert!(!places.is_empty(), "the list names no command-line code to plant in");
        // Long enough to hold every listed line and the line after the last of them.
        let length = places.iter().flat_map(|place| &place.lines).map(|span| span.ends().1).max().unwrap_or(1) + 2;
        let files: BTreeSet<&str> = places.iter().map(|place| place.file.as_str()).collect();
        let mut plants: BTreeSet<(&str, u64)> = BTreeSet::new();
        for place in &places {
            let edges: Vec<(u64, u64)> =
                if place.lines.is_empty() { vec![(1, length)] } else { place.lines.iter().map(crate::adaptations::Span::ends).collect() };
            for (first, last) in edges {
                let lines = [first - 1, first, last, last + 1].into_iter().filter(|line| (1..=length).contains(line));
                plants.extend(lines.map(|line| (place.file.as_str(), line)));
            }
        }
        let unchanged = numbered(length as usize, None);
        let before: Vec<(&str, &str)> = files.iter().map(|file| (*file, unchanged.as_str())).collect();
        let cache = crate::upstream::official_scratch("update-command-line-plants");
        let old = crate::git::commit_files(&cache.0, None, "old", &before);
        for (file, line) in plants {
            let changed = numbered(length as usize, Some(line as usize));
            let after: Vec<(&str, &str)> = files.iter().map(|name| (*name, if *name == file { changed.as_str() } else { unchanged.as_str() })).collect();
            let new = crate::git::commit_files(&cache.0, Some(&old), "new", &after);
            let revisions = CacheRevisions {
                changed: vec![(Repository::Effectcraft, None, crate::upstream::Cache::at(cache.0.clone()).unwrap(), old.clone(), new)],
                folders: BTreeMap::new(),
            };
            let found = crate::adaptations::compare(&list, &revisions).unwrap();
            let holds = |place: &crate::adaptations::Location| {
                place.file == file
                    && (place.lines.is_empty()
                        || place.lines.iter().any(|span| {
                            let (first, last) = span.ends();
                            first <= line && line <= last
                        }))
            };
            let expected: BTreeSet<&str> =
                list.iter().filter(|entry| entry.relies.iter().flat_map(|item| &item.at).any(holds)).map(|entry| entry.id.as_str()).collect();
            assert_eq!(found.recheck.iter().map(|recheck| recheck.id.as_str()).collect::<BTreeSet<_>>(), expected, "{file} line {line}: {found:?}");
            assert!(found.moved.is_empty(), "{file} line {line}: a line changed in place moves nothing: {found:?}");
            let printed = report(&revs("old"), &revs("new"), &found, &SurfaceDiff { breaking: false, report: String::new() }, None, None);
            assert_eq!(rechecked(&printed), expected, "the report for a change to {file} line {line}: {printed}");
        }
    }

    /// The entries that follow the command line are the ones the loop must be able to name when it
    /// changes: an entry with no place in the command line's code would be named by no change to it,
    /// and the plants above, read off the list, would not miss it.
    #[test]
    fn every_entry_that_mirrors_the_command_line_lists_command_line_code() {
        let list = crate::adaptations::read(&crate::repo_root()).unwrap();
        for id in ["AD1", "AD3", "AD4", "AD5", "AD6", "AD10", "AD13"] {
            let entry = list.iter().find(|entry| entry.id == id).unwrap();
            assert!(entry.relies.iter().flat_map(|item| &item.at).any(command_line), "{id} lists no command-line code, though it mirrors the command line");
        }
    }

    /// The pinned EffectCraft as Cargo checked it out to build the workspace: the checkout holding a crate
    /// the resolved graph takes from EffectCraft's repository.
    fn pinned_effectcraft() -> PathBuf {
        let app = crate::layers::app_by_noun("effects").unwrap();
        let crates = crate::meta::read(&crate::repo_root().join("rust"), crate::meta::Graph::Resolved).unwrap();
        let built = crates.iter().find(|krate| krate.source.as_deref().is_some_and(|source| crate::layers::from_repository(source, app.repository))).unwrap();
        Path::new(&built.manifest_path).ancestors().find(|folder| crate::git::is_checkout(folder)).unwrap().to_path_buf()
    }

    /// What the language's own lexer finds in a source file: the first and last line of every bracketed
    /// group, at every depth (the blocks, the argument lists and the attributes), and the lines that
    /// hold a token, a doc comment included.
    #[derive(Default)]
    struct Code {
        groups: Vec<(usize, usize)>,
        token_lines: BTreeSet<usize>,
    }

    impl Code {
        fn read(&mut self, tokens: proc_macro2::TokenStream) {
            for tree in tokens {
                let span = tree.span();
                self.token_lines.extend(span.start().line..=span.end().line);
                if let proc_macro2::TokenTree::Group(group) = tree {
                    self.groups.push((group.span_open().start().line, group.span_close().end().line));
                    self.read(group.stream());
                }
            }
        }
    }

    /// The revision the adaptation list in the tree at `root` was written for, when the run is the update's own,
    /// as `held`, the lock the run was handed in [`HELD`], says: the pin `HEAD`'s manifest names, since the update
    /// starts only where the manifest stands as `HEAD` holds it, and its gate runs before the person writes the
    /// new places its step 3 names. None outside an update, where the list is held to the workspace's own pin.
    fn list_written_for(root: &Path, held: Option<&std::ffi::OsStr>) -> Option<String> {
        let lock = lock_of(root).unwrap()?;
        if !inherits(held, &lock) {
            return None;
        }
        let manifest = String::from_utf8(crate::git::output(root, &["show", &format!("HEAD:{MANIFEST}")]).unwrap()).unwrap();
        Some(crate::upstream::pins_from_manifest(&manifest).unwrap().effectcraft_rev)
    }

    /// Every command-line place of `list` that is not whole code in the text `text_of` gives for its file, as the
    /// place check names it: a group of its tokens that opens inside the place and closes outside it, or the
    /// other way round, or an edge on a line that holds no code.
    fn cut_places(list: &[Adaptation], text_of: &dyn Fn(&str) -> String) -> Vec<String> {
        let mut cut = Vec::new();
        for entry in list {
            for place in entry.relies.iter().flat_map(|item| &item.at).filter(|place| command_line(place)) {
                let mut code = Code::default();
                code.read(text_of(&place.file).parse().unwrap());
                for span in &place.lines {
                    let (first, last) = span.ends();
                    let inside = |line: usize| (first..=last).contains(&(line as u64));
                    for (open, close) in code.groups.iter().filter(|(open, close)| inside(*open) != inside(*close)) {
                        cut.push(format!("{} lists {} lines {}, which cut the group of lines {open}-{close}", entry.id, place.file, span.text));
                    }
                    for edge in [first, last].into_iter().filter(|edge| !code.token_lines.contains(&(*edge as usize))) {
                        cut.push(format!("{} lists {} lines {}, whose line {edge} holds no code", entry.id, place.file, span.text));
                    }
                }
            }
        }
        cut
    }

    /// Every place the list names in the command line is whole code at the pin: no group of its tokens
    /// opens inside the place and closes outside it, or the other way round, and the place starts and
    /// ends on a line of code, so it neither runs past the end of the file nor ends on a blank line.
    /// A place that stops short of the line closing its block lets a line added inside the block past,
    /// since an added line touches a span only between two of its lines, so the change names no
    /// adaptation; one that runs past the end of its code takes in code its entry does not mirror. The
    /// plants above read their places off the list, so only the pin's own code can say a place is cut.
    /// Inside an update's gate the list is still the one written for the pin the update moves from, whose
    /// places its step 3 has just read and named, so there it is read at that revision, from the update's
    /// cache ([`list_written_for`]); the moved list is held to the new pin once the person has written it.
    #[test]
    fn every_command_line_place_the_list_names_is_whole_code_at_the_pin() {
        let root = crate::repo_root();
        let list = crate::adaptations::read(&root).unwrap();
        let cut = match list_written_for(&root, std::env::var_os(HELD).as_deref()) {
            Some(revision) => {
                let cache = crate::upstream::Cache::create().unwrap();
                cut_places(&list, &|file| cache.text(&revision, file).unwrap())
            }
            None => {
                let checkout = pinned_effectcraft();
                cut_places(&list, &|file| std::fs::read_to_string(checkout.join(file)).unwrap())
            }
        };
        assert!(cut.is_empty(), "command-line places that are not whole code at the pin: {cut:#?}");
    }

    /// A run the update started, which inherited the update's lock on its checkout, reads the list against the
    /// pin `HEAD`'s manifest names, the one the update moves from, though the tree's manifest already names the
    /// new one; every other run, one handed no lock or another checkout's, reads it against the workspace's pin.
    #[test]
    fn only_a_run_the_update_started_reads_the_list_against_the_pin_head_names() {
        let tree = crate::scratch::Scratch::new("list-written-for");
        let manifest = std::fs::read_to_string(crate::repo_root().join(MANIFEST)).unwrap();
        let old = crate::upstream::pins_from_manifest(&manifest).unwrap().effectcraft_rev;
        tree.write(MANIFEST, &manifest);
        crate::git::committed(&tree.0);
        tree.write(MANIFEST, manifest.replace(&old, &"f".repeat(40)));
        let lock = git_dir(&tree.0).unwrap().join(UPDATE_LOCK);
        std::fs::write(&lock, "").unwrap();
        let another = crate::scratch::Scratch::new("list-written-for-other");
        another.write(UPDATE_LOCK, "");
        assert_eq!(list_written_for(&tree.0, Some(lock.as_os_str())), Some(old), "a run the update started");
        assert_eq!(list_written_for(&tree.0, None), None, "a run handed no lock");
        assert_eq!(list_written_for(&tree.0, Some(another.0.join(UPDATE_LOCK).as_os_str())), None, "a run handed another checkout's lock");
    }

    /// A place written for the revision an update moves from is whole code there and is read so, every byte of
    /// the file kept, its blank first line too; at a revision that moved the code it is named, in the check's
    /// own words, as cutting it.
    #[test]
    fn a_place_is_whole_code_at_the_revision_it_was_written_for_and_named_where_the_code_moved() {
        let file = "apps/effectcraft-cli/src/main.rs";
        let list = crate::adaptations::parse(&format!(
            "[[adaptation]]\nid = \"AD1\"\ncrate = \"c\"\ndepends = [\n  {{ item = \"a\", at = [{{ file = \"{file}\", lines = [\"3-5\"] }}] }},\n]\n"
        ))
        .unwrap();
        let cache = crate::upstream::official_scratch("list-places");
        let written_for = crate::git::commit_files(&cache.0, None, "old", &[(file, "\nfn first() {}\nfn render() {\n    run();\n}\n")]);
        let moved = crate::git::commit_files(&cache.0, Some(&written_for), "new", &[(file, "\nfn first() {}\nfn added() {}\nfn render() {\n    run();\n}\n")]);
        let cache = crate::upstream::Cache::at(cache.0.clone()).unwrap();
        let cut_at = |revision: &str| cut_places(&list, &|name| cache.text(revision, name).unwrap());
        assert_eq!(cut_at(&written_for), Vec::<String>::new(), "the place is whole code at the revision it was written for");
        assert_eq!(cut_at(&moved), [format!("AD1 lists {file} lines 3-5, which cut the group of lines 4-6")]);
    }

    /// A step from 1 to 4 that fails puts back what steps 1 to 4 wrote as the commit the run started from holds
    /// it, and names each path in git's words: the tree and its index stand as `HEAD` holds them, no marker
    /// stays and nothing is recorded, so a run again takes the revision afresh. So for a regeneration that
    /// fails, one that wrote some generators' folders first, one the commit held none of among them, and one
    /// after a pin that wrote a lock the commit did not hold; a comparison of the adaptations that fails; and a
    /// pin that fails itself, having written the manifest alone, or nothing.
    #[test]
    fn a_step_from_1_to_4_that_fails_puts_back_what_it_wrote_as_the_commit_holds_it() {
        let [surface, second] = TWO_FOLDERS;
        let none: fn(&Path, &Turn) = |_, _| {};
        let mut folders = both_pin_files();
        folders.extend([
            crate::effects_api::SURFACE_FILE.to_string(),
            format!("{surface}/old.txt"),
            format!("{surface}/nested/new.txt"),
            format!("{second}/nested/new.txt"),
        ]);
        let cases: [(&str, fn(&Path), fn(&Path, &Turn), Option<&str>, Vec<String>); 6] = [
            ("surface", writes_both, none, None, both_pin_files()),
            ("surface", writes_both, writes_two_folders, Some(second), folders),
            ("surface", writes_both, none, Some(LOCK), both_pin_files()),
            ("adaptations", writes_both, none, None, both_pin_files()),
            ("pin", |tree| new_pin(tree, MANIFEST), none, None, vec![MANIFEST.to_string()]),
            ("pin", |_| {}, none, None, Vec::new()),
        ];
        for (failing, pin_writes, surface_writes, lacks, changed) in cases {
            let mut fake = Fake::new();
            (fake.fails, fake.pin_writes, fake.surface_writes) = (Some(failing), pin_writes, surface_writes);
            if let Some(lacks) = lacks.map(|lacks| fake.tree.0.join(lacks)) {
                if lacks.is_dir() { std::fs::remove_dir_all(lacks) } else { std::fs::remove_file(lacks) }.unwrap();
                crate::git::commit_all(&fake.tree.0, "the tree lacks it");
            }
            let nothing = format!("upstream: nothing to put back: what steps 1 to 4 of an update write stands as commit {} holds it", short(&fake.head()));
            let said = if changed.is_empty() { nothing } else { put_back_said(&fake.head(), &changed) };
            let failed = update(&fake, "2");
            assert_eq!(code_of(&failed), 1);
            assert_eq!(failed.unwrap_err(), format!("the {failing} step failed\n{said}"), "{changed:?}");
            assert_eq!(fake.changed(), Vec::<String>::new(), "{failing} {lacks:?}: the tree and its index stand as HEAD holds them");
            assert!(!fake.marked() && fake.recorded.borrow().is_empty() && fake.calls.borrow().last() == Some(&failing));
        }
        assert_eq!(code_of(&update(&Fake::new(), "2")), 0);
    }

    /// The update starts only where everything steps 1 to 4 write stands as `HEAD` holds it, which is what it
    /// puts back from: a change in the work tree, one staged in the index alone, a file git does not track in a
    /// generator's folder, one git ignores there and Finder's `.DS_Store`, which the put-back's `git clean` would
    /// remove too, are each refused by name, before any step or write, and no marker is left.
    #[test]
    fn what_steps_1_to_4_write_must_stand_as_head_holds_it() {
        let registry = crate::generate::generators();
        let (first, second) = (registry[0].output_dir, registry[1].output_dir);
        let fake = Fake::new();
        fake.tree.write(LOCK, "staged\n");
        crate::git::output(&fake.tree.0, &["add", LOCK]).unwrap();
        fake.tree.write(LOCK, old_pin_text(LOCK));
        fake.tree.write(MANIFEST, "edited by hand\n");
        fake.tree.write(&format!("{first}/stray.txt"), "no commit holds it\n");
        fake.tree.write(".gitignore", "ignored.txt\n");
        fake.tree.write(&format!("{second}/ignored.txt"), "git ignores it\n");
        fake.tree.write(&format!("{second}/.DS_Store"), [0_u8, 1]);
        let before = fake.changed();
        let mut named =
            vec![format!("{first}/stray.txt"), format!("{second}/ignored.txt"), format!("{second}/.DS_Store"), LOCK.to_string(), MANIFEST.to_string()];
        named.sort();
        assert_eq!(
            update(&fake, "2").unwrap_err(),
            format!(
                "the update writes the pin's files and every generator's folder, and puts them back as HEAD holds them should it stop before its gate, so it starts only where they stand so: commit or put back {} first",
                spoken(&named)
            )
        );
        assert!(fake.calls.borrow().is_empty(), "no step ran");
        assert_eq!((fake.changed(), fake.holds(MANIFEST)), (before, "edited by hand\n".to_string()), "nothing was written");
        assert!(!fake.marked());
    }

    /// A change git's own filters undo, here line endings alone under `text=auto`, which git reads as no change,
    /// is refused by name all the same, before any step: a put-back's checkout would not give its bytes back.
    #[test]
    fn a_change_of_line_endings_alone_is_refused_by_name() {
        let fake = Fake::new();
        fake.tree.write(".gitattributes", "* text=auto eol=lf\n");
        crate::git::commit_all(&fake.tree.0, "the line endings");
        fake.tree.write(MANIFEST, old_pin_text(MANIFEST).replace('\n', "\r\n"));
        let diffed = crate::git::listed(&fake.tree.0, &["diff", "--name-only", "-z", "HEAD"]).unwrap();
        assert_eq!(diffed, Vec::<String>::new(), "git's diff reads it as no change");
        let refused = update(&fake, "2").unwrap_err();
        assert!(refused.ends_with(&format!("commit or put back {MANIFEST} first")), "{refused}");
        assert!(fake.calls.borrow().is_empty() && !fake.marked());
    }

    /// A put-back that cannot finish, here because the `rust` folder takes no new name, says so and leaves the
    /// marker; every run that takes the checkout's turn to publish, an update, a `generate` or the XCFramework's
    /// build, then refuses, naming what puts it back, and the put-back `tools/update-upstream.sh` runs puts the
    /// tree back once it can, which ends the refusal.
    #[test]
    fn a_put_back_that_cannot_finish_leaves_the_marker_and_every_turn_refuses_until_it_is_put_back() {
        let mut fake = Fake::new();
        fake.fails = Some("surface");
        fake.surface_writes = |tree, _| std::fs::write(tree.join(outside_rust()).join("old.txt"), "regenerated for the new pin\n").unwrap();
        drop(Turn::take(&fake.tree.0, &|_| Ok(())).unwrap());
        let closed = crate::scratch::Withheld::new(fake.tree.0.join("rust"), 0o500);
        let error = update(&fake, "2").unwrap_err();
        drop(closed);
        assert!(
            error.starts_with(&format!("the surface step failed\nupstream: {PUT_BACK} could not put back what steps 1 to 4 wrote (exit status: ")),
            "{error}"
        );
        assert!(error.ends_with("\nupstream: its marker stays, and tools/update-upstream.sh puts back from it before it builds anything"), "{error}");
        let marker = git_dir(&fake.tree.0).unwrap().join(MARKER);
        assert_eq!(
            Turn::take(&fake.tree.0, &|_| Ok(())).err(),
            Some(format!(
                "an update stopped before its regeneration had ended, leaving {}: run tools/update-upstream.sh, which puts back what it wrote before it builds anything, or {PUT_BACK} to put it back alone",
                marker.display()
            ))
        );
        let (code, said) = fake.put_back();
        assert_eq!(code, Some(0), "{said}");
        assert!(said.starts_with(&format!("upstream: put back what steps 1 to 4 of an update wrote, as commit {} holds it:\n", short(&fake.head()))), "{said}");
        assert_eq!(fake.changed(), Vec::<String>::new());
        assert!(!fake.marked());
        assert!(Turn::take(&fake.tree.0, &|_| Ok(())).is_ok());
    }

    /// A fake regeneration that publishes the surface's folder through the swap and stops between the publish's
    /// two moves, as a run killed there does: the old folder whole in an entry of the swap's, its path empty, and
    /// the new one staged.
    fn stops_mid_publish(tree: &Path, turn: &Turn) {
        let surface = Path::new(crate::effects_api::OUTPUT_DIR);
        let staged = turn.stage(surface).unwrap();
        std::fs::create_dir_all(staged.tree()).unwrap();
        std::fs::write(staged.tree().join("new.txt"), "regenerated for the new pin\n").unwrap();
        crate::swap::left_aside(turn, surface);
        assert!(!tree.join(surface).exists());
        std::mem::forget(staged);
        panic!("the run stops between the publish's two moves")
    }

    /// A run stopped in steps 1 to 4, here between the two moves of a publish, leaves its marker; the put-back
    /// `tools/update-upstream.sh` runs makes the tree as the commit holds it, and the turn after it reads the
    /// stopped publish's own entries without undoing that: the folder stands as the commit holds it, byte for
    /// byte, and no entry is left. A run again then compares its new surface with the commit's.
    #[test]
    fn a_run_stopped_between_the_moves_of_a_publish_is_put_back_as_the_commit_holds_it() {
        let surface = crate::effects_api::OUTPUT_DIR;
        let mut stopped = Fake::new();
        stopped.surface_writes = stops_mid_publish;
        assert!(std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| update(&stopped, "2"))).is_err());
        assert!(stopped.marked(), "the run left its marker");
        let mut changed = both_pin_files();
        changed.extend([crate::effects_api::SURFACE_FILE.to_string(), format!("{surface}/old.txt")]);
        assert_eq!(stopped.put_back(), (Some(0), put_back_said(&stopped.head(), &changed)));
        assert_eq!(stopped.holds(&format!("{surface}/old.txt")), old_generated_text(surface), "the folder stands as the commit holds it");
        assert_eq!(next_turn_says(&stopped.tree.0), Vec::<String>::new(), "the folder stands, so the entry it was moved aside into goes unread");
        assert_eq!(stopped.changed(), Vec::<String>::new(), "byte for byte as HEAD holds it, with no entry of the swap's left");
        let mut again = Fake::in_tree(Arc::clone(&stopped.tree));
        again.surface_writes = writes_two_folders;
        assert_eq!(update(&again, "2").map(|outcome| outcome.state), Ok(State::Clean));
        assert_eq!(again.compared_with.borrow().as_deref(), Some(OLD_SURFACE), "the run again compares with the commit's surface");
    }

    /// A run stopped in step 1, having left a manifest Cargo cannot read, is put back by
    /// `tools/update-upstream.sh` before it builds anything: its build, planted to keep the manifest it finds
    /// and stop, finds the one the commit holds, and the script says what it put back.
    #[test]
    fn a_stopped_run_s_manifest_cargo_cannot_read_is_put_back_before_the_wrapper_builds() {
        let mut fake = Fake::new();
        fake.pin_writes = |tree| {
            std::fs::write(tree.join(MANIFEST), "[workspace]\nmembers = [\n  \"core/craftbridge-").unwrap();
            panic!("the run stops in step 1")
        };
        assert!(std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| update(&fake, "2"))).is_err());
        assert!(fake.marked());
        let build = "cp rust/Cargo.toml built-from\nexit 3\n";
        let run = Said::start(&mut update_script(&fake, &[(BUILDS_XTASK, build)]), &git_dir(&fake.tree.0).unwrap().join(UPDATE_LOCK));
        let (code, said) = run.ended();
        assert_eq!(code, Some(3), "the planted build stops the script where it stops");
        assert_eq!(said.trim_end(), put_back_said(&fake.head(), &[MANIFEST]));
        assert_eq!(fake.holds("built-from"), old_pin_text(MANIFEST), "the build finds the manifest the commit holds");
        assert!(!fake.marked());
    }

    /// A run stopped once its regeneration's new file is marked for git, here by the marking the update
    /// makes, has the mark taken back with the file: git's index lists it no more, and the tree and the index
    /// stand as `HEAD` holds them.
    #[test]
    fn the_marks_for_git_of_a_stopped_run_are_taken_back() {
        let added = format!("{}/added.txt", crate::generate::generators()[0].output_dir);
        let mut fake = Fake::new();
        fake.surface_writes = |tree, turn| {
            adds_a_file(tree, turn);
            crate::generate::mark(tree, &crate::generate::unmarked(tree).unwrap()).unwrap();
            panic!("the run stops once the new file is marked")
        };
        assert!(std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| update(&fake, "2"))).is_err());
        let listed = || crate::git::listed(&fake.tree.0, &["ls-files", "-z", "--", &added]).unwrap();
        assert_eq!(listed(), std::slice::from_ref(&added), "the stopped run marked its new file");
        assert_eq!(fake.put_back().0, Some(0));
        assert_eq!(listed(), Vec::<String>::new(), "the mark is taken back");
        assert_eq!(fake.changed(), Vec::<String>::new());
    }

    /// A line the run cannot say, as when its output is gone, is an error that puts the tree back, its index
    /// included, never a panic that leaves the new pin: the pin's line, and the update's own line naming the
    /// files it marks for git, which it says before it marks any.
    #[test]
    fn a_line_the_run_cannot_say_puts_the_tree_back() {
        let first = crate::generate::generators()[0].output_dir;
        let mut marking = both_pin_files();
        marking.push(format!("{first}/added.txt"));
        for (unsaid, changed) in [(PINNED, both_pin_files()), ("marking for git", marking)] {
            let mut fake = Fake::new();
            fake.unsaid = Some(unsaid);
            fake.surface_writes = adds_a_file;
            let error = update(&fake, "2").unwrap_err();
            assert!(
                error.starts_with(&format!("could not say \"{unsaid}")) && error.ends_with(&format!("\n{}", put_back_said(&fake.head(), &changed))),
                "{error}"
            );
            assert_eq!(fake.changed(), Vec::<String>::new(), "{unsaid}: the tree and its index stand as HEAD holds them");
        }
    }

    /// Every line a run said, but that it waits for another run's turn: a child another test starts in the
    /// instant a lock is let go holds a copy of it until the child's own program replaces this one, so a run
    /// may truly find it held for that instant.
    fn said(hears: &mpsc::Receiver<String>) -> Vec<String> {
        hears.try_iter().filter(|line| line != crate::swap::WAITING).collect()
    }

    /// What the next turn in `tree` says as it puts back what a stopped run left ([`said`]).
    fn next_turn_says(tree: &Path) -> Vec<String> {
        let (told, hears) = mpsc::channel();
        let hear = |line: &str| {
            told.send(line.to_string()).unwrap();
            Ok(())
        };
        drop(Turn::take(tree, &hear).unwrap());
        said(&hears)
    }

    /// A fake regeneration that adds a file to the first generator's folder, as a new revision's may.
    fn adds_a_file(tree: &Path, _: &Turn) {
        std::fs::write(tree.join(crate::generate::generators()[0].output_dir).join("added.txt"), "a new revision's\n").unwrap();
    }

    /// The update takes the checkout's turn before it reads the tree, so the turn first puts back a generator's
    /// folder a stopped publish had moved aside, which would otherwise read as deleted; a regeneration that then
    /// fails leaves it in place, as `HEAD` holds it, with nothing of the swap's left.
    #[test]
    fn a_folder_a_stopped_publish_moved_aside_is_back_before_the_tree_is_read_and_stays() {
        let facade = crate::effects_api::SWIFT_OUTPUT_DIR;
        let (told, hears) = mpsc::channel();
        let mut fake = Fake::new();
        fake.fails = Some("surface");
        fake.told = Some(told);
        crate::swap::left_aside(&Turn::take(&fake.tree.0, &|_| Ok(())).unwrap(), Path::new(facade));
        assert_eq!(update(&fake, "2").unwrap_err(), format!("the surface step failed\n{}", put_back_said(&fake.head(), &both_pin_files())));
        assert_eq!(said(&hears), [format!("put back {facade}, which a stopped run had moved aside"), PINNED.to_string()]);
        assert_eq!(fake.changed(), Vec::<String>::new(), "the facade stands as HEAD holds it, and no entry of the swap is left");
        assert_eq!(
            *fake.calls.borrow(),
            ["before", "pin", "adaptations", "surface"],
            "a surface step that stops ends the run there: no gate, no record, no versions"
        );
        assert!(fake.recorded.borrow().is_empty(), "nothing stands in the record of a turn whose surface was never made");
    }

    /// The line `tools/update-upstream.sh` builds xtask with, where a test plants a stand-in.
    const BUILDS_XTASK: &str = "craftbridge_xtask_build \"$xtask_run\" || exit 1\n";

    /// The line `tools/update-upstream.sh` starts the update with, where a test plants a stand-in for xtask.
    const RUNS_XTASK: &str = "\"$xtask_run/debug/xtask\" upstream update \"$1\"\n";

    /// A stand-in's wait for the test to create `let-go` in the tree, which ends by itself within a minute.
    const UNTIL_LET_GO: &str = "waited=0\nwhile [ ! -e let-go ] && [ \"$waited\" -lt 600 ]; do\n  sleep 0.1\n  waited=$((waited + 1))\ndone\n";

    /// What the update's lock says before it waits for whatever holds it (`tools/env.sh`): the line a turn says
    /// before it waits for the same lock (`crate::swap::WAITING`), as a script of the update prints it.
    fn waits() -> String {
        format!("upstream: {}\n", crate::swap::WAITING)
    }

    /// How long a lock-wait may take before the run is called stuck.
    ///
    /// A run waiting for an update lock is legitimate — a second update and a put-back run alone do exactly
    /// that — but a run waiting for the lock its own script holds is not, and nothing releases it: the check
    /// that keeps a run from waiting on its own lock is what a regression removes. So every read of a started
    /// run here waits at most this long and fails naming the lock it could only be waiting for; a wait for a
    /// lock the test itself frees ends as soon as the test writes `let-go`, far inside this.
    const LOCK_BOUNDED: Duration = Duration::from_secs(90);

    /// A started run with its output piped and every read of it bounded ([`LOCK_BOUNDED`]): while the lock
    /// check holds, a run says what it says within seconds of starting; a run waiting on its own lock says
    /// nothing or waits forever, and the test fails naming the lock instead of hanging the suite.
    struct Said {
        child: std::process::Child,
        heard: mpsc::Receiver<String>,
        lock: std::path::PathBuf,
    }

    impl Said {
        fn start(command: &mut Command, lock: &Path) -> Self {
            let mut child = command.stdout(std::process::Stdio::piped()).spawn().unwrap();
            let (told, heard) = mpsc::channel();
            let mut pipe = std::io::BufReader::new(child.stdout.take().unwrap());
            std::thread::spawn(move || {
                let mut line = String::new();
                while std::io::BufRead::read_line(&mut pipe, &mut line).unwrap_or_default() > 0 {
                    if told.send(std::mem::take(&mut line)).is_err() {
                        return;
                    }
                }
            });
            Self { child, heard, lock: lock.to_path_buf() }
        }

        fn stuck(&mut self) -> ! {
            let _ = self.child.kill();
            panic!("the run said nothing within {}s: it is waiting for the update lock {}", LOCK_BOUNDED.as_secs(), self.lock.display());
        }

        /// The next line the run says, failing with the lock's name where none comes in time.
        fn line(&mut self) -> String {
            match self.heard.recv_timeout(LOCK_BOUNDED) {
                Ok(line) => line,
                Err(mpsc::RecvTimeoutError::Disconnected) => String::new(),
                Err(mpsc::RecvTimeoutError::Timeout) => self.stuck(),
            }
        }

        /// What the run says from here to its end, and how it ended, bounded the same way.
        fn ended(mut self) -> (Option<i32>, String) {
            let mut rest = String::new();
            loop {
                match self.heard.recv_timeout(LOCK_BOUNDED) {
                    Ok(line) => rest.push_str(&line),
                    Err(mpsc::RecvTimeoutError::Disconnected) => break,
                    Err(mpsc::RecvTimeoutError::Timeout) => self.stuck(),
                }
            }
            (self.child.wait().unwrap().code(), rest)
        }
    }

    /// A run still going when its [`Said`] goes, as when an assertion fails on what it said, is killed
    /// through its own handle and reaped, so it never outlives the test: a run stuck on its own lock holds the
    /// lock its own put-back waits for, and the put-back ends once the run has gone.
    impl Drop for Said {
        fn drop(&mut self) {
            if matches!(self.child.try_wait(), Ok(None)) {
                let _ = self.child.kill();
                let _ = self.child.wait();
            }
        }
    }

    /// A run whose [`Said`] goes before it has ended is ended with it: here a run holding the tree's update
    /// lock as `tools/update-upstream.sh` does, then waiting, lets go of the lock once the test lets go of it.
    #[test]
    fn a_run_its_test_lets_go_of_ends_and_lets_go_of_the_lock() {
        let fake = Fake::new();
        let lock = git_dir(&fake.tree.0).unwrap().join(UPDATE_LOCK);
        let holds = format!("source tools/env.sh\ncraftbridge_hold_update_lock\necho held\n{UNTIL_LET_GO}");
        let mut run = Said::start(Command::new("bash").arg("-c").arg(holds).current_dir(&fake.tree.0), &lock);
        assert_eq!(run.line(), "held\n");
        assert!(crate::filelock::held(&lock).unwrap(), "the run holds the lock");
        drop(run);
        // The run's wait may have a `sleep` of a tenth of a second under way, which holds the lock it
        // inherited until it ends; without the kill the run holds it for a minute.
        let free = craftbridge_process::poll_until(Duration::from_secs(3), || !crate::filelock::held(&lock).unwrap());
        assert!(free, "the run the test let go of still holds the lock three seconds later");
    }

    /// `tools/update-upstream.sh` in `fake`'s tree, with `plants` made in it, run on revision 2.
    fn update_script(fake: &Fake, plants: &[(&str, &str)]) -> Command {
        crate::scratch::script_in(&fake.tree, "tools/update-upstream.sh", plants);
        let mut command = Command::new(fake.tree.0.join("tools/update-upstream.sh"));
        command.arg("2").current_dir(&fake.tree.0);
        command
    }

    /// One update runs at a time in a checkout, from the start of `tools/update-upstream.sh` to the end of
    /// every process it started, its gate's among them: a second, started while the first builds its xtask,
    /// says it waits before it puts back or builds anything, and goes on only once the first has ended.
    #[test]
    fn a_second_update_waits_from_its_start_until_the_first_has_ended() {
        let fake = Fake::new();
        let lock = git_dir(&fake.tree.0).unwrap().join(UPDATE_LOCK);
        let builds = format!("echo \"$RUN: building\"\necho \"$RUN: building\" >>order\n{UNTIL_LET_GO}echo \"$RUN: built\" >>order\n");
        let mut update = update_script(&fake, &[(BUILDS_XTASK, &builds), (RUNS_XTASK, "")]);
        let mut first = Said::start(update.env("RUN", "first"), &lock);
        assert_eq!(first.line(), "first: building\n");
        let mut second = Said::start(update.env("RUN", "second"), &lock);
        assert_eq!(second.line(), waits(), "the second says it waits before it puts back or builds anything");
        std::fs::write(fake.tree.0.join("let-go"), "").unwrap();
        assert_eq!(first.ended(), (Some(0), String::new()));
        assert_eq!(second.ended(), (Some(0), "second: building\n".to_string()));
        assert_eq!(fake.holds("order"), "first: building\nfirst: built\nsecond: building\nsecond: built\n", "the second builds only once the first has ended");
    }

    /// A stopped update holds the update's lock for as long as a process it started still runs, each having
    /// inherited it. Here the stand-in for xtask marks the window as the update does, moves the manifest,
    /// starts a writer of the lock that waits for the test, as a Cargo still resolving a new pin may run on
    /// past its xtask, and stops. The put-back run alone says it waits, and ends only after the writer has
    /// ended, putting back what the writer wrote too, so nothing the stopped update started writes after it.
    #[test]
    fn a_put_back_waits_for_every_process_a_stopped_update_started() {
        let fake = Fake::new();
        let marker = git_dir(&fake.tree.0).unwrap().join(MARKER);
        let stops = format!(
            "printf '%s\\n%s\\n%s\\n' \"$(git rev-parse HEAD)\" {MANIFEST} {LOCK} >'{}'\nprintf 'the new pin\\n' >{MANIFEST}\n(\n{UNTIL_LET_GO}printf 'written late\\n' >{LOCK}\n: >written\n) </dev/null >/dev/null 2>&1 &\nexit 9\n",
            marker.display()
        );
        let stopped = Said::start(&mut update_script(&fake, &[(BUILDS_XTASK, ""), (RUNS_XTASK, &stops)]), &git_dir(&fake.tree.0).unwrap().join(UPDATE_LOCK));
        assert_eq!(stopped.ended().0, Some(9), "the run ends where the planted stand-in stops it, after its writer is left running");
        assert!(fake.marked(), "the stopped update left its marker");
        let mut put_back = Said::start(&mut Command::new(fake.tree.0.join(PUT_BACK)), &git_dir(&fake.tree.0).unwrap().join(UPDATE_LOCK));
        assert_eq!(put_back.line(), waits(), "the put-back says it waits before it reads or writes anything");
        std::fs::write(fake.tree.0.join("let-go"), "").unwrap();
        let (code, rest) = put_back.ended();
        assert!(fake.tree.0.join("written").exists(), "the put-back ended before the stopped update's writer had written");
        assert_eq!((code, rest.trim_end()), (Some(0), put_back_said(&fake.head(), &both_pin_files()).as_str()));
        assert_eq!((fake.holds(MANIFEST), fake.holds(LOCK)), (old_pin_text(MANIFEST), old_pin_text(LOCK)));
        let own = ["?? let-go", "?? tools/update-upstream.sh", "?? written"];
        assert_eq!(fake.changed(), own, "the tree stands as HEAD holds it, but for the test's own files");
        assert!(!fake.marked());
    }

    /// A stand-in for git, first on the `PATH` this returns: it runs `before`, shell that may read its
    /// arguments, then the real git with every background switch set ([`crate::git::NO_BACKGROUND`]), so that
    /// whatever a test plants, no real git it starts runs a daemon or maintenance of its own. Its folder, for
    /// the test's files, and that `PATH`.
    fn git_stand_in(before: &str) -> (crate::scratch::Scratch, String) {
        use std::os::unix::fs::PermissionsExt;
        let shims = crate::scratch::Scratch::new("update-git-stand-in");
        let path = std::env::var("PATH").unwrap();
        let real = std::env::split_paths(&path)
            .map(|folder| folder.join("git"))
            .find(|git| git.metadata().is_ok_and(|found| found.permissions().mode() & 0o111 != 0))
            .expect("a real git to stand behind the stand-in");
        shims.program("git", format!("#!/bin/sh\n{before}exec '{}' {} \"$@\"\n", real.display(), crate::git::NO_BACKGROUND.join(" ")));
        let path = format!("{}:{path}", shims.0.display());
        (shims, path)
    }

    /// No git the update runs starts anything of its own that would outlive it, whatever the repository's
    /// configuration says: each carries, on its own command line, every switch that keeps git's daemon and its
    /// background maintenance from starting, so the update's lock, which every git inherits, goes when the
    /// update's last process ends. Here the repository turns each of them on, and the git on `PATH` stands in
    /// for one that would act on it: a call that lacks a switch leaves a child holding everything it inherited
    /// until the test lets it go, as the daemon would. Under the lock run the put-back's gits, putting back a
    /// stopped run, one of the build step's, and those of the gate's own check of what Xcode left
    /// (`craftbridge_refuse_leftover_xcode_and_swiftpm_settings`). `git rev-parse --local-env-vars`, which
    /// each script asks before it has sourced `tools/env.sh`, reads no repository, so it is noted apart.
    #[test]
    fn a_git_the_update_runs_starts_nothing_whatever_the_repository_sets() {
        let mut fake = Fake::new();
        fake.pin_writes = |tree| {
            new_pin(tree, MANIFEST);
            panic!("the run stops in step 1")
        };
        assert!(std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| update(&fake, "2"))).is_err());
        for (key, on) in [("core.fsmonitor", "true"), ("gc.auto", "1"), ("maintenance.auto", "true")] {
            crate::git::output(&fake.tree.0, &["config", key, on]).unwrap();
        }
        let lock = git_dir(&fake.tree.0).unwrap().join(UPDATE_LOCK);
        let checks: String = crate::git::NO_BACKGROUND
            .chunks(2)
            .map(|pair| format!("case \" $* \" in *\" {} {} \"*) ;; *) missing=\"$missing {}\" ;; esac\n", pair[0], pair[1], pair[1]))
            .collect();
        let (_shims, path) = git_stand_in(&format!(
            "missing=\n{checks}case \" $* \" in\n  *\" rev-parse --local-env-vars \"*) echo 'reads no repository' >>'{tree}/seen' ;;\n  *)\n    echo \"${{missing:-none}}\" >>'{tree}/seen'\n    if [ -n \"$missing\" ]; then\n      ( cd '{tree}' || exit\n{UNTIL_LET_GO}echo >>left ) </dev/null >/dev/null 2>&1 &\n    fi\n    ;;\nesac\n",
            tree = fake.tree.0.display()
        ));
        let gate = "SWIFTPM_MIRROR_CONFIG= CFFIXED_USER_HOME=\"$PWD/machine\" craftbridge_refuse_leftover_xcode_and_swiftpm_settings\n";
        let mut update = update_script(&fake, &[(BUILDS_XTASK, &format!("craftbridge_git rev-parse --git-dir >/dev/null\n{gate}")), (RUNS_XTASK, "")]);
        let run = Said::start(update.env("PATH", &path), &lock);
        let (code, said) = run.ended();
        assert_eq!(code, Some(0), "{said}");
        assert!(!fake.marked(), "the put-back ran, under the lock");
        let free = craftbridge_process::poll_until(Duration::from_secs(3), || crate::filelock::try_hold(&lock).unwrap().is_some());
        let seen = std::fs::read_to_string(fake.tree.0.join("seen")).unwrap();
        assert!(seen.lines().any(|line| line != "reads no repository"), "no git that reads a repository reached the stand-in: {seen}");
        assert!(free, "the lock still had a holder three seconds after the update ended: a git it ran left one, lacking {seen}");
        assert!(seen.lines().all(|line| line == "none" || line == "reads no repository"), "a git the update ran lacked switches: {seen}");
        // A child that would have been left says when it is let go, so its tree is removed only once all have.
        std::fs::write(fake.tree.0.join("let-go"), "").unwrap();
        let would = seen.lines().filter(|line| *line != "none" && *line != "reads no repository").count();
        let all = || std::fs::read_to_string(fake.tree.0.join("left")).map_or(0, |said| said.lines().count()) == would;
        assert!(craftbridge_process::poll_until(Duration::from_secs(60), all), "the stand-in's children were not all let go");
    }

    /// A git of the update's reads each of those switches as off in a repository that turns every one of them
    /// on, as git resolves its configuration, the command line over every file: xtask's git, and the scripts'
    /// (`craftbridge_git` in `tools/env.sh`), held to xtask's list. What the repository keeps for its own
    /// working tree it reads back as the repository set it: an update carries nothing of its own into a
    /// maintainer's checkout, and `core.untrackedCache=false` would drop its untracked cache from the index on
    /// the next write (git-config(1)). Only configuration is read, so nothing starts.
    #[test]
    fn every_git_the_update_runs_reads_each_background_switch_off() {
        let repo = crate::scratch::Scratch::new("update-git-switches");
        crate::git::output(&repo.0, &["init", "-q"]).unwrap();
        // Each switch that keeps a process of git's outliving the command, turned on by the repository so the
        // command line has to beat it, and the setting the repository keeps for itself.
        let turned_on = [("core.fsmonitor", "true"), ("gc.auto", "1"), ("maintenance.auto", "true")];
        let left_alone = [("core.untrackedCache", "true")];
        for (key, value) in turned_on.into_iter().chain(left_alone) {
            crate::git::output(&repo.0, &["config", key, value]).unwrap();
        }
        let scripts = |key: &str| {
            let said = Command::new("bash")
                .arg("-c")
                .arg("source \"$1/tools/env.sh\" && craftbridge_git -C \"$2\" config --get \"$3\"")
                .arg("bash")
                .arg(crate::repo_root())
                .arg(&repo.0)
                .arg(key)
                .output()
                .unwrap();
            String::from_utf8(said.stdout).unwrap().trim().to_string()
        };
        let told: Vec<(&str, &str)> = crate::git::NO_BACKGROUND.chunks(2).map(|pair| pair[1].split_once('=').unwrap()).collect();
        assert_eq!(told.iter().map(|(key, _)| *key).collect::<Vec<_>>(), turned_on.map(|(key, _)| key), "the repository turns on each switch");
        for (key, value) in turned_on.into_iter().chain(left_alone) {
            let file = crate::git::output(&repo.0, &["config", "--file", ".git/config", "--get", key]).unwrap();
            assert_eq!(String::from_utf8(file).unwrap().trim(), value, "the repository's own file turns {key} on");
            let reads = told.iter().find(|(told_key, _)| *told_key == key).map_or(value, |&(_, off)| off);
            let xtask = String::from_utf8(crate::git::output(&repo.0, &["config", "--get", key]).unwrap()).unwrap();
            assert_eq!((xtask.trim(), scripts(key).as_str()), (reads, reads), "{key}: xtask's git, then the scripts'");
        }
    }

    /// A put-back stopped while its own git writer still changes the checkout leaves that git holding the
    /// update's lock, which it inherited as every git the update runs does: the next update says it waits, and
    /// reads the tree only once that git has ended. Here the git on `PATH` holds the put-back's first
    /// `git restore` until the test lets it go, the test ends the put-back's shell under it, and starts the next
    /// update; the stopped put-back's temporary folder is the test's, since its own exit trap never runs.
    #[test]
    fn a_retry_waits_for_a_put_back_s_git_writer_that_outlives_it() {
        let mut stopped = Fake::new();
        stopped.pin_writes = |tree| {
            new_pin(tree, MANIFEST);
            panic!("the run stops in step 1")
        };
        assert!(std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| update(&stopped, "2"))).is_err());
        assert!(stopped.marked());
        let lock = git_dir(&stopped.tree.0).unwrap().join(UPDATE_LOCK);
        let (shims, path) = git_stand_in(&format!(
            "case \" $* \" in\n  *\" restore \"*)\n    if [ ! -e '{held}' ]; then\n      : >'{held}'\n      cd '{tree}' || exit\n{UNTIL_LET_GO}    fi\n    ;;\nesac\n",
            held = stopped.tree.0.join("restoring").display(),
            tree = stopped.tree.0.display()
        ));
        let restoring = stopped.tree.0.join("restoring");
        let first = Said::start(Command::new(stopped.tree.0.join(PUT_BACK)).env("PATH", &path).env("TMPDIR", &shims.0), &lock);
        assert!(craftbridge_process::poll_until(Duration::from_secs(60), || restoring.exists()), "the put-back never reached its git restore");
        drop(first);
        let mut retry = update_script(&stopped, &[(BUILDS_XTASK, "echo built\n"), (RUNS_XTASK, "")]);
        let mut retry = Said::start(retry.env("PATH", &path), &lock);
        assert_eq!(retry.line(), waits(), "the retry waits for the stopped put-back's git writer");
        std::fs::write(stopped.tree.0.join("let-go"), "").unwrap();
        let nothing = format!("upstream: nothing to put back: what steps 1 to 4 of an update write stands as commit {} holds it\n", short(&stopped.head()));
        assert_eq!(retry.ended(), (Some(0), format!("{nothing}built\n")), "the retry reads the tree its writer had put back");
        assert!(!stopped.marked());
        assert_eq!(stopped.holds(MANIFEST), old_pin_text(MANIFEST));
        let own = ["?? let-go", "?? restoring", "?? tools/update-upstream.sh"];
        assert_eq!(stopped.changed(), own, "the tree stands as HEAD holds it, but for the test's own files");
    }

    /// What a `cargo xtask generate` run alone says once it has put its output in place.
    const PUBLISHED: &str = "published the first generator's output";

    /// A `cargo xtask generate` run alone in `tree`, saying each line through `told`: it takes the checkout's
    /// turn as such a run does, then puts the first generator's output in place anew, holding a file git does
    /// not track, which the `generated` stage would refuse.
    fn generate_alone(tree: &Path, told: &mpsc::Sender<String>) {
        let tell = |line: &str| {
            told.send(line.to_string()).unwrap();
            Ok(())
        };
        let turn = Turn::take(tree, &tell).unwrap();
        let staged = turn.stage(Path::new(crate::generate::generators()[0].output_dir)).unwrap();
        std::fs::create_dir_all(staged.tree()).unwrap();
        std::fs::write(staged.tree().join("alone.txt"), "a run alone's\n").unwrap();
        turn.publish(staged, crate::swap::Times::Now).unwrap();
        told.send(PUBLISHED.to_string()).unwrap();
    }

    /// The update owns the checkout until its last stage has answered: a `cargo xtask generate` started in the
    /// same checkout during the gate, here as its `generated` stage starts, waits for the update, saying so,
    /// and writes only once the update has ended, so the stage reads the outputs the update left and passes.
    #[test]
    fn a_generate_started_during_the_gate_waits_for_the_update_and_the_generated_stage_passes() {
        let mut fake = Fake::new();
        let holding = crate::filelock::hold(Path::new(fake.lock.as_ref().unwrap())).unwrap();
        let (told, heard) = mpsc::channel();
        let (heard, first) = (std::sync::Mutex::new(heard), Arc::new(std::sync::Mutex::new(None)));
        let (alone, started) = mpsc::channel();
        let seen = Arc::clone(&first);
        fake.meanwhile = Some((
            "generated",
            Box::new(move |tree: &Path| {
                let (told, tree) = (told.clone(), tree.to_path_buf());
                alone.send(std::thread::spawn(move || generate_alone(&tree, &told))).unwrap();
                // The stage reads the tree once the run alone has said it waits, or has written.
                *seen.lock().unwrap() = heard.lock().unwrap().recv_timeout(LOCK_BOUNDED).ok();
            }),
        ));
        let outcome = update(&fake, "2");
        drop(holding);
        started.recv_timeout(LOCK_BOUNDED).unwrap().join().unwrap();
        assert_eq!(first.lock().unwrap().as_deref(), Some(crate::swap::WAITING), "the run alone waits for the update");
        assert_eq!(outcome.map(|outcome| outcome.state), Ok(State::Clean), "the generated stage passed on the outputs the update left");
        assert!(fake.tree.0.join(crate::generate::generators()[0].output_dir).join("alone.txt").exists(), "the run alone wrote once the update had ended");
    }

    /// What the child of the test below says once it holds the checkout's turn.
    const TAKEN: &str = "took the checkout's turn";

    /// The child of the test below: a run the update started, taking the checkout's turn in the tree
    /// `XTASK_TURN_TREE` names as the gate's Swift stages do to build the XCFramework.
    #[test]
    #[ignore = "run by a_run_the_update_starts_takes_its_turn_under_the_lock_it_inherited, under the lock that test holds"]
    fn child_takes_the_turn() {
        let Some(tree) = std::env::var_os("XTASK_TURN_TREE") else { return };
        let say = |line: &str| {
            println!("{line}");
            Ok(())
        };
        drop(Turn::take(Path::new(&tree), &say).unwrap());
        println!("{TAKEN}");
    }

    /// A run the update starts, its gate's Swift stages building the XCFramework among them, takes the
    /// checkout's turn under the update's lock it inherited, never waiting on its own update: here the test
    /// holds the tree's lock as `tools/update-upstream.sh` does, and a child told so in [`HELD`] takes the turn
    /// at once, while one not told so waits for the lock, saying so.
    #[test]
    fn a_run_the_update_starts_takes_its_turn_under_the_lock_it_inherited() {
        let fake = Fake::new();
        let lock = PathBuf::from(fake.lock.clone().unwrap());
        let holding = crate::filelock::hold(&lock).unwrap();
        let child = |held: Option<&Path>| {
            let mut command = craftbridge_process::rerun_command("update::tests::child_takes_the_turn").unwrap();
            command.env("XTASK_TURN_TREE", &fake.tree.0);
            match held {
                Some(held) => command.env(HELD, held),
                None => command.env_remove(HELD),
            };
            Said::start(&mut command, &lock)
        };
        let (code, said) = child(Some(&lock)).ended();
        assert!(code == Some(0) && said.contains(TAKEN) && !said.contains(crate::swap::WAITING), "the child inside the update: {said}");
        let mut alone = child(None);
        let first_word = loop {
            let line = alone.line();
            if line.is_empty() || line.contains(TAKEN) || line.contains(crate::swap::WAITING) {
                break line;
            }
        };
        // The test harness names the child's test at the start of the line its first word ends.
        assert!(first_word.ends_with(&format!("{}\n", crate::swap::WAITING)), "a run outside the update waits for its lock: {first_word:?}");
        drop(alone);
        drop(holding);
    }

    /// The put-back an update starts for a step that fails runs inside the update that holds the lock, and goes
    /// on: it never waits for its own update. Here the test holds the tree's update lock as
    /// `tools/update-upstream.sh` would, and the put-back ends, the tree put back, while the lock is still held.
    #[test]
    fn the_put_back_an_update_starts_does_not_wait_for_its_own_lock() {
        let mut fake = Fake::new();
        fake.fails = Some("surface");
        let holding = crate::filelock::hold(Path::new(fake.lock.as_ref().unwrap())).unwrap();
        let said = put_back_said(&fake.head(), &both_pin_files());
        let (ended, end) = mpsc::channel();
        let run = std::thread::spawn(move || {
            let failed = update(&fake, "2");
            ended.send(()).unwrap();
            (failed, fake.changed())
        });
        let in_time = end.recv_timeout(Duration::from_secs(60)).is_ok();
        drop(holding);
        let (failed, changed) = run.join().unwrap();
        assert!(in_time, "the put-back waited for its own update's lock: {failed:?}");
        assert_eq!((failed.unwrap_err(), changed), (format!("the surface step failed\n{said}"), Vec::new()));
    }

    /// A file of the pin's that git's index marks skip-worktree, or assume-unchanged, stands as `HEAD` holds it,
    /// so the update starts; a step that then fails puts its bytes back all the same, though git's status and
    /// diff read such a file as its index holds it, names it among what it put back, and leaves each mark as it
    /// found it.
    #[test]
    fn a_file_git_s_index_marks_is_put_back_and_keeps_its_mark() {
        let mut fake = Fake::new();
        fake.fails = Some("surface");
        crate::git::output(&fake.tree.0, &["update-index", "--skip-worktree", MANIFEST]).unwrap();
        crate::git::output(&fake.tree.0, &["update-index", "--assume-unchanged", LOCK]).unwrap();
        let marks = || String::from_utf8(crate::git::output(&fake.tree.0, &["ls-files", "-v", "--", LOCK, MANIFEST]).unwrap()).unwrap();
        assert_eq!(marks(), format!("h {LOCK}\nS {MANIFEST}\n"));
        assert_eq!(update(&fake, "2").unwrap_err(), format!("the surface step failed\n{}", put_back_said(&fake.head(), &both_pin_files())));
        assert_eq!((fake.holds(MANIFEST), fake.holds(LOCK)), (old_pin_text(MANIFEST), old_pin_text(LOCK)), "each file's bytes are the commit's");
        assert_eq!(marks(), format!("h {LOCK}\nS {MANIFEST}\n"), "each mark stays as it was found");
        assert!(!fake.marked());
    }

    /// An update runs only under its checkout's update lock, which `tools/update-upstream.sh` takes and names to
    /// every process it starts: a run that names no lock, one naming another file, one naming another
    /// checkout's lock and one naming a lock file that is not there are refused before anything is read or
    /// written; one naming its checkout's goes on.
    #[test]
    fn an_update_runs_only_under_its_checkout_s_update_lock() {
        let refused = format!(
            "this run holds no update lock of this checkout, which tools/update-upstream.sh takes before anything else and names in {HELD}: run the update through tools/update-upstream.sh"
        );
        let another = Fake::new();
        let gone = Fake::new();
        let lock = gone.lock.clone().unwrap();
        std::fs::remove_file(&lock).unwrap();
        let named = [None, Some(gone.tree.0.join(MANIFEST).into_os_string()), another.lock.clone(), Some(lock)];
        for named in named {
            let mut fake = Fake::in_tree(Arc::clone(&gone.tree));
            fake.lock = named.clone();
            assert_eq!(update(&fake, "2").unwrap_err(), refused, "{named:?}");
            assert!(fake.calls.borrow().is_empty() && fake.changed().is_empty() && !fake.marked(), "{named:?}");
        }
        assert_eq!(update(&another, "2").map(|outcome| outcome.state), Ok(State::Clean));
    }

    /// A move whose regeneration adds a file to a generator's folder marks it for git before the gate, so the
    /// `generated` stage, which fails on a generated file git does not track, passes and the run ends
    /// cleanly, saying what it marked. A file there git ignores is not marked, and the stage still fails on
    /// it; nor is a file in a generated folder no generator owns.
    #[test]
    fn a_move_that_adds_a_generated_file_passes_the_gate() {
        let first = crate::generate::generators()[0].output_dir;
        let added = format!("{first}/added.txt");
        for (ignores, state) in [("", State::Clean), ("added.txt\n", State::GateFailed)] {
            let (told, hears) = mpsc::channel();
            let mut fake = Fake::new();
            fake.told = Some(told);
            fake.surface_writes = adds_a_file;
            fake.tree.write(".gitignore", ignores);
            crate::git::commit_all(&fake.tree.0, "the ignore rules");
            fake.tree.write("rust/stray/generated/stray.txt", "no generator's\n");
            assert_eq!(update(&fake, "2").unwrap().state, state, "{ignores:?}");
            let marked = format!("marking for git (git add --intent-to-add), as files the regeneration wrote to commit with the update: {added}");
            assert_eq!(said(&hears), if ignores.is_empty() { vec![PINNED.to_string(), marked] } else { vec![PINNED.to_string()] });
            assert_eq!(crate::generate::uncommitted(&fake.tree.0, first).unwrap(), if ignores.is_empty() { vec![] } else { vec![added.clone()] });
            assert_eq!(crate::generate::uncommitted(&fake.tree.0, "rust/stray/generated").unwrap(), ["rust/stray/generated/stray.txt"]);
        }
    }

    /// A step from the gate on that cannot finish, the record that cannot be written, leaves the tree holding
    /// the new pin, as a failed gate does, and says what to do before running the update again; before the
    /// pin, nothing has moved and nothing more is said.
    #[test]
    fn a_step_from_the_gate_on_that_cannot_finish_keeps_the_new_pin_and_says_so() {
        let mut fake = Fake::new();
        fake.fails = Some("record");
        let failed = update(&fake, "2");
        assert_eq!(code_of(&failed), 1);
        assert_eq!(failed.unwrap_err(), format!("the record step failed\nupstream: {UNFINISHED}"));
        assert_eq!(fake.calls.borrow().last(), Some(&"record"), "the run stops at the step that cannot finish");
        assert!(fake.holds_the_new_pin(), "the tree keeps the new pin");
        let mut early = Fake::new();
        early.fails = Some("before");
        assert_eq!(update(&early, "2").unwrap_err(), "the before step failed", "before the pin nothing has moved");
    }

    #[test]
    fn spellings_of_one_commit_are_the_same_and_no_spelling_is_none() {
        assert!(same_revision("d5ead4ba", "d5ead4ba1ee2f1cd13cb86a4239aee2730a3d9f5") && same_revision("d5ead4ba1ee2", "d5ead4ba"));
        assert!(!same_revision("d5ead4ba", "d5ead4bb") && !same_revision("", "d5ead4ba") && !same_revision("", ""));
    }

    /// The script's own misuse ends with 64, so 2 says only that the API broke; it stops before it builds
    /// anything. So does the put-back's, before it waits for the update's lock or reads anything: an argument
    /// it does not know, and `--differs` given no commit or no path.
    #[test]
    fn the_script_misused_exits_64() {
        crate::assert_script_refuses("update-upstream.sh", &[&[], &["10376058", "again"]], "usage: tools/update-upstream.sh");
        crate::assert_script_refuses("update-put-back.sh", &[&["--held"], &["--differs"], &["--differs", "HEAD"]], "usage: tools/update-put-back.sh");
    }
}
