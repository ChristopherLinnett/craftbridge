//! `cargo xtask upstream update <rev>`: the whole upstream update of plan §24, which
//! `tools/update-upstream.sh` runs. Steps 1 and 2 are [`crate::upstream::pin`]; this module adds the rest
//! and decides how the run ends.
//!
//! 1. and 2. move the pin and write what comes from it,
//! 3. name the live adaptations whose upstream items the revision change touches, and list the list's
//!    retired entries apart ([`crate::adaptations`]),
//! 4. regenerate the API surface and diff it against the one the tree held ([`crate::effects_api`]),
//! 5. run the gate's stages [`GATE_STAGES`] one by one, the conformance suite among them,
//! 6. append the record to `docs/upstream-updates.md`,
//! 7. name every version with a newer release ([`crate::versions`]).
//!
//! A run on the revision the tree already holds stops after step 2: it fetches only what the cache lacks
//! for steps 1 and 2, and looks up no release. It changes nothing in a tree the script wrote, and its last
//! line names whatever steps 1 and 2 did write, read from their own record ([`crate::upstream::Written`]),
//! so a generated table edited by hand and put back is never passed over. A run that stops in steps 1 to 4
//! puts back everything they write, kept before step 1 ([`Kept`]); from step 5 on it keeps the new pin.
//! Steps 1 to 4, and any putting back, run under the checkout's turn to publish ([`update`] says why).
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
use std::process::ExitCode;

/// Where the record of updates is kept.
const RECORD: &str = "docs/upstream-updates.md";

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
    /// The repository the steps write in, where what steps 1 to 4 may write is kept before step 1 and put
    /// back.
    fn root(&self) -> &Path;
    /// Say a line of the run as it happens, such as the turn's: that it waits for another run's, or what a
    /// stopped run left that it put back.
    fn say(&self, line: &str);
    /// Before anything moves: the revisions the tree holds, with the adaptations list checked against
    /// them, the revisions the Craft libraries its places name are built at kept for step 3, and the
    /// surface kept for step 4.
    fn before(&self) -> Result<Revs, String>;
    /// Steps 1 and 2: move the pin to `rev`; the revisions it now holds, and the record of what it wrote.
    fn pin(&self, rev: &str) -> Result<(Revs, Written), String>;
    /// Step 3.
    fn adaptations(&self, old: &Revs, new: &Revs) -> Result<Comparison, String>;
    /// Step 4: regenerate under `turn`, the update's own, and diff against the surface kept in
    /// [`Steps::before`].
    fn surface(&self, turn: &Turn) -> Result<SurfaceDiff, String>;
    /// Step 5, one stage of [`GATE_STAGES`] at a time: did `stage` pass?
    fn stage(&self, stage: &'static str) -> Result<bool, String>;
    /// Step 6.
    fn record(&self, section: &str) -> Result<(), String>;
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

/// The section of `docs/upstream-updates.md` for one update. How each adaptation was resolved is the
/// recheck's to write, and the section says where. Its gate line names the stages that failed, none when it
/// passed, and the command of the stages the gate ran, so it says what "passed" covers.
fn section(old: &Revs, new: &Revs, comparison: &Comparison, surface: &SurfaceDiff, failed: &[&str]) -> String {
    let mut text = format!("## {} to {}\n\n", short(&old.effectcraft), short(&new.effectcraft));
    text.push_str(&format!(
        "- From: EffectCraft `{}`, FilmCraft `{}`\n- To: EffectCraft `{}`, FilmCraft `{}`\n",
        old.effectcraft, old.filmcraft, new.effectcraft, new.filmcraft
    ));
    match failed {
        [] => text.push_str(&format!("- Gate: passed (`{}`)\n", gate_command())),
        _ => text.push_str(&format!("- Gate: failed in {} (`{}`)\n", failed.join(", "), gate_command())),
    }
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
/// diffs, the API change, the gate's stages that failed, and the versions.
fn report(old: &Revs, new: &Revs, comparison: &Comparison, surface: &SurfaceDiff, failed: &[&str], newer: Option<&[Newer]>) -> String {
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
            text.push_str(&format!("  {} ({}, {})\n{}\n", touched.item, touched.file, touched.place, touched.diff.trim_end()));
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
    if !failed.is_empty() {
        text.push_str(&format!("upstream: GATE FAILED in {}, whose output above names what failed; the tree holds the new pin\n", failed.join(", ")));
    }
    for newer in newer.unwrap_or_default() {
        text.push_str(&format!("upstream: newer release: {}\n", newer.line()));
    }
    if newer.is_some_and(<[Newer]>::is_empty) {
        text.push_str("upstream: every version of the Android build is at its newest release\n");
    }
    text
}

/// Said beside the failure of a step from the gate on. The tree then holds the new pin and the surface
/// regenerated for it, which the run keeps, as it keeps them for a gate that failed; a run on a tree that
/// holds the pin stops as up to date, so the steps after the failure would never run.
const UNFINISHED: &str = "the tree holds the new pin and the surface regenerated for it, and a run on the revision the tree holds stops as up to date: put back what this run changed (git status names it) before running it again";

/// Everything steps 1 to 4 may write, as paths from the root: the files steps 1 and 2 write, and the folder of
/// every generator step 4 runs, each of which `generate` publishes as that generator succeeds, so a step 4
/// that fails can leave some of them written for the new pin.
fn written_before_the_gate() -> Vec<&'static str> {
    let registry = crate::generate::generators();
    crate::upstream::PIN_FILES.into_iter().chain(registry.iter().map(|generator| generator.output_dir)).collect()
}

/// What a path of the tree holds.
#[derive(Debug, PartialEq, Eq)]
enum Held {
    Nothing,
    File(Vec<u8>),
    /// A folder: every folder under it, and every file under it with its bytes, by their paths from it.
    Folder {
        folders: BTreeSet<PathBuf>,
        files: BTreeMap<PathBuf, Vec<u8>>,
    },
}

impl Held {
    /// What `path` holds now. A symbolic link is read as what it names, as the tree's checks refuse one.
    fn at(path: &Path) -> std::io::Result<Self> {
        let metadata = match std::fs::symlink_metadata(path) {
            Ok(metadata) => metadata,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(Self::Nothing),
            Err(error) => return Err(error),
        };
        if !metadata.is_dir() {
            return std::fs::read(path).map(Self::File);
        }
        let (mut folders, mut files) = (BTreeSet::new(), BTreeMap::new());
        let mut pending = vec![path.to_path_buf()];
        while let Some(folder) = pending.pop() {
            for entry in std::fs::read_dir(&folder)? {
                let entry = entry?;
                let inside = entry.path();
                let from_path = inside.strip_prefix(path).map(Path::to_path_buf).unwrap_or_else(|_| inside.clone());
                if entry.file_type()?.is_dir() {
                    folders.insert(from_path);
                    pending.push(inside);
                } else {
                    files.insert(from_path, std::fs::read(&inside)?);
                }
            }
        }
        Ok(Self::Folder { folders, files })
    }

    /// Make `output`, a path from `turn`'s root, hold this again, byte for byte, through the swap that
    /// publishes every output: this is written whole in an entry of its own and published, or what stands
    /// there is taken out. So a stop or a failure at any moment leaves what stood there or this, never a
    /// folder half written, which the next turn would take for a publish that finished, and leaves the
    /// swap's own entries for that turn to put back.
    fn put(&self, turn: &Turn, output: &Path) -> Result<(), String> {
        if matches!(self, Self::Nothing) {
            return turn.remove(output);
        }
        let staged = turn.stage(output)?;
        self.write(&staged.tree()).map_err(|error| format!("could not write {}: {error}", staged.tree().display()))?;
        turn.publish(staged)
    }

    /// Write this at `at`, where nothing stands.
    fn write(&self, at: &Path) -> std::io::Result<()> {
        match self {
            Self::Nothing => Ok(()),
            Self::File(bytes) => std::fs::write(at, bytes),
            Self::Folder { folders, files } => {
                std::fs::create_dir(at)?;
                for folder in folders {
                    std::fs::create_dir_all(at.join(folder))?;
                }
                files.iter().try_for_each(|(file, bytes)| std::fs::write(at.join(file), bytes))
            }
        }
    }
}

/// Everything steps 1 to 4 may write ([`written_before_the_gate`]), as the tree held it when it was kept.
/// Steps 1 and 2 move the pin before step 4 regenerates the surface from it, and a run on the revision the
/// tree holds stops as up to date, so a run that stopped between the two would leave the new pin beside the
/// old surface, or beside a surface step 4 had only partly regenerated, which no later run would compare:
/// the update keeps these before step 1 and puts them back when it stops before its gate, both under its
/// turn ([`update`]).
pub(crate) struct Kept(Vec<(&'static str, Held)>);

impl Kept {
    /// Each path of [`written_before_the_gate`] as the tree at `root` holds it now; one that cannot be read
    /// stops the run before the pin moves, since it could not be put back.
    pub(crate) fn take(root: &Path) -> Result<Self, String> {
        written_before_the_gate()
            .into_iter()
            .map(|path| Held::at(&root.join(path)).map(|held| (path, held)).map_err(|error| format!("cannot keep {path} before the pin moves: {error}")))
            .collect::<Result<_, _>>()
            .map(Self)
    }

    /// Put back, byte for byte, each path the tree `turn` is held in does not hold as it was kept: the
    /// paths put back, then each that could not be, with why, both in the order they were kept. A path that
    /// cannot be read now is put back too, since nothing says it is as it was.
    pub(crate) fn put_back(&self, turn: &Turn) -> (Vec<&'static str>, Vec<String>) {
        let (mut put, mut failed) = (Vec::new(), Vec::new());
        for (path, kept) in &self.0 {
            if Held::at(&turn.root().join(path)).is_ok_and(|now| now == *kept) {
                continue;
            }
            match kept.put(turn, Path::new(path)) {
                Ok(()) => put.push(*path),
                Err(error) => failed.push(format!("{path} ({error})")),
            }
        }
        (put, failed)
    }
}

/// `items` as a sentence lists them: `a`, `a and b`, `a, b and c`.
fn spoken<T: AsRef<str>>(items: &[T]) -> String {
    match items.split_last() {
        Some((last, [])) => last.as_ref().to_string(),
        Some((last, rest)) => format!("{} and {}", rest.iter().map(AsRef::as_ref).collect::<Vec<&str>>().join(", "), last.as_ref()),
        None => String::new(),
    }
}

/// What a run that stopped in steps 1 to 4 says once what was kept before step 1 is put back: the paths
/// written back, or that none needed it; and each that could not be written back, which is then a person's
/// to put back, since a run on the revision the tree holds would stop as up to date.
fn put_back(kept: &Kept, turn: &Turn) -> String {
    let afresh = "the tree holds the old pin, so a run again takes the revision afresh";
    match kept.put_back(turn) {
        (put, failed) if failed.is_empty() && put.is_empty() => {
            format!("nothing to put back, since what steps 1 to 4 write is as it was before step 1: {afresh}")
        }
        (put, failed) if failed.is_empty() => format!("put back {} from what was kept before step 1: {afresh}", spoken(&put)),
        (put, failed) => format!(
            "{}could not put back {}: write each back from git (git status names it) before running the update again, which stops as up to date on the revision the tree holds",
            if put.is_empty() { String::new() } else { format!("put back {}; ", spoken(&put)) },
            spoken(&failed)
        ),
    }
}

/// Take `rev`, step by step, and say how it ended. A step that fails in steps 1 to 4 puts back what was
/// kept of everything they write ([`Kept`] says why).
///
/// The update holds the checkout's turn to publish (`crate::swap`), the one every writer of the generated
/// outputs takes, from before it reads the tree until its regeneration has ended or what it kept is back,
/// and its regeneration and its putting back publish under it. Taking it first puts back what a stopped
/// run left, so what is kept is the tree as the next run finds it; and no other run publishes between the
/// keeping and the putting back, so no update puts back what another wrote, and a second update waits. It
/// is let go before the gate, whose Swift stages take it to build the XCFramework.
pub(crate) fn update(steps: &dyn Steps, rev: &str) -> Result<Outcome, String> {
    let turn = Turn::take(steps.root(), &|line| steps.say(line))?;
    let old = steps.before()?;
    let kept = Kept::take(steps.root())?;
    let regenerated = through_the_regeneration(steps, &turn, rev, &old).map_err(|error| format!("{error}\nupstream: {}", put_back(&kept, &turn)))?;
    drop(turn);
    match regenerated {
        Regenerated::UpToDate(outcome) => Ok(outcome),
        Regenerated::Moved { new, comparison, surface } => {
            from_the_gate(steps, &old, &new, &comparison, &surface).map_err(|error| format!("{error}\nupstream: {UNFINISHED}"))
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

/// Steps 1 to 4: the pin, the adaptations and the regeneration under `turn`. A file the regeneration wrote
/// that git does not track yet is then marked for git (`crate::generate::mark_new_files`), since the gate's
/// `generated` stage fails on a generated file git does not track, which a new revision's generators may
/// well add.
fn through_the_regeneration(steps: &dyn Steps, turn: &Turn, rev: &str, old: &Revs) -> Result<Regenerated, String> {
    let (new, written) = steps.pin(rev)?;
    if old.same_as(&new) {
        return Ok(Regenerated::UpToDate(Outcome { state: State::UpToDate, report: up_to_date(&new.effectcraft, &written), unchecked: None }));
    }
    let comparison = steps.adaptations(old, &new)?;
    let surface = steps.surface(turn)?;
    let marked = crate::generate::mark_new_files(steps.root())?;
    if !marked.is_empty() {
        steps.say(&format!("marked for git (git add --intent-to-add), as files the regeneration wrote to commit with the update: {}", spoken(&marked)));
    }
    Ok(Regenerated::Moved { new, comparison, surface })
}

/// Steps 5 to 7, on the tree the regeneration left.
fn from_the_gate(steps: &dyn Steps, old: &Revs, new: &Revs, comparison: &Comparison, surface: &SurfaceDiff) -> Result<Outcome, String> {
    let failed = gate(steps)?;
    steps.record(&section(old, new, comparison, surface, &failed))?;
    if !failed.is_empty() {
        return Ok(Outcome { state: State::GateFailed, report: report(old, new, comparison, surface, &failed, None), unchecked: None });
    }
    let (newer, unchecked) = match steps.versions() {
        Ok(newer) => (Some(newer), None),
        Err(error) => (None, Some(format!("the newer releases of the Android build could not be looked up: {error}"))),
    };
    let state = if surface.breaking {
        State::Breaking
    } else if comparison.recheck.is_empty() {
        State::Clean
    } else {
        State::Recheck
    };
    Ok(Outcome { state, report: report(old, new, comparison, surface, &[], newer.as_deref()), unchecked })
}

/// Step 5: each stage of [`GATE_STAGES`] in turn, every one even after one fails, so one run names every
/// stage that fails; the stages that failed, none when the gate passed.
fn gate(steps: &dyn Steps) -> Result<Vec<&'static str>, String> {
    let mut failed = Vec::new();
    for stage in GATE_STAGES {
        if !steps.stage(stage)? {
            failed.push(stage);
        }
    }
    Ok(failed)
}

/// The caches of the official repositories read for two revisions: what [`Revisions`] asks of git.
struct CacheRevisions {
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
    /// The surface the tree held before the pin moved, kept for step 4.
    kept: RefCell<Option<PathBuf>>,
    /// The revision each listed package of each Craft-library side was read at before the pin moved,
    /// kept for step 3.
    libraries: RefCell<Vec<(Repository, BTreeMap<String, String>)>>,
}

impl Live {
    fn new(root: &Path) -> Self {
        Self { root: root.to_path_buf(), kept: RefCell::new(None), libraries: RefCell::new(Vec::new()) }
    }

    fn revs(&self) -> Result<Revs, String> {
        let pin = crate::upstream::manifest_pin(&self.root)?;
        let effectcraft = crate::upstream::Cache::create()?.official_commit_fetching(&pin.effectcraft_rev)?;
        Ok(Revs { effectcraft, filmcraft: pin.filmcraft_rev })
    }
}

impl Drop for Live {
    fn drop(&mut self) {
        if let Some(kept) = self.kept.get_mut().take() {
            // A leftover scratch folder costs nothing but space.
            let _ = std::fs::remove_dir_all(kept);
        }
    }
}

impl Steps for Live {
    fn root(&self) -> &Path {
        &self.root
    }

    fn say(&self, line: &str) {
        println!("upstream: {line}");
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
        let kept = crate::scratch::create("update-surface")?;
        std::fs::copy(self.root.join(crate::effects_api::SURFACE_FILE), kept.join("api-surface.json"))
            .map_err(|error| format!("cannot keep the API surface the tree holds: {error}"))?;
        *self.kept.borrow_mut() = Some(kept);
        Ok(old)
    }

    fn pin(&self, rev: &str) -> Result<(Revs, Written), String> {
        let (line, written) = crate::upstream::pin(&self.root, rev)?;
        self.say(&line);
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

    fn surface(&self, turn: &Turn) -> Result<SurfaceDiff, String> {
        if crate::generate::write_under(turn) != ExitCode::SUCCESS {
            return Err("cargo xtask generate failed on the new revision: the API surface and the facades are not regenerated".to_string());
        }
        let kept = self.kept.borrow().clone().ok_or("the API surface of the old revision was not kept")?;
        crate::effects_api::diff(&self.root, &kept.join("api-surface.json"), &self.root.join(crate::effects_api::SURFACE_FILE))
    }

    fn stage(&self, stage: &'static str) -> Result<bool, String> {
        std::process::Command::new(self.root.join("tools/ci.sh"))
            .arg(stage)
            .current_dir(&self.root)
            .status()
            .map(|status| status.success())
            .map_err(|error| format!("cannot run tools/ci.sh {stage}: {error}"))
    }

    fn record(&self, section: &str) -> Result<(), String> {
        append_record(&self.root, section)
    }

    fn versions(&self) -> Result<Vec<Newer>, String> {
        crate::versions::newer_releases_in(&self.root, &crate::versions::curl)
    }
}

/// The heading a record starts with, written once when the file is made.
const RECORD_HEADING: &str = "# Upstream updates\n\nEach EffectCraft revision `tools/update-upstream.sh` has taken, newest last: the revisions it moved between, the gate's result, the commands added, changed and removed, and each adaptation it named with how the recheck resolved it (plan \u{a7}24).\n\n";

/// Append `section` to the record, which is made with its heading when it does not exist yet.
fn append_record(root: &Path, section: &str) -> Result<(), String> {
    let path = root.join(RECORD);
    let mut text = match std::fs::read_to_string(&path) {
        Ok(text) => text,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => RECORD_HEADING.to_string(),
        Err(error) => return Err(format!("cannot read {RECORD}: {error}")),
    };
    text.push_str(section);
    if let Some(folder) = path.parent() {
        std::fs::create_dir_all(folder).map_err(|error| format!("cannot create {}: {error}", folder.display()))?;
    }
    std::fs::write(&path, text).map_err(|error| format!("cannot write {RECORD}: {error}"))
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

    /// The text the fake's pin step writes into `file`.
    fn new_pin_text(file: &str) -> String {
        format!("the new pin's {file}\n")
    }

    /// What a run that stopped in steps 1 to 4 says of the tree once it is put back.
    const AFRESH: &str = "the tree holds the old pin, so a run again takes the revision afresh";

    /// Write the new pin's text of `file` into the fake's tree.
    fn new_pin(tree: &Path, file: &str) {
        std::fs::write(tree.join(file), new_pin_text(file)).unwrap();
    }

    /// The text the fake's tree holds in each generator's folder before the run.
    fn old_generated_text(folder: &str) -> String {
        format!("the old pin's {folder}\n")
    }

    /// A fake regeneration that writes the folders of the first two generators, as `generate` publishes
    /// each generator as it succeeds: each folder's files replaced by a new one in a new folder.
    fn writes_two_folders(tree: &Path) {
        for generator in crate::generate::generators().iter().take(2) {
            let folder = tree.join(generator.output_dir);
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

    /// Steps that record what they were asked and answer from fixtures, in a scratch tree that holds the
    /// old pin's files.
    struct Fake {
        /// Shared, so a second update can run in the same tree.
        tree: Arc<crate::scratch::Scratch>,
        held: Revs,
        taken: Revs,
        written: Written,
        /// What the pin step does to the tree before it answers, or fails.
        pin_writes: fn(&Path),
        /// What the regeneration does to the tree before it answers, or fails.
        surface_writes: fn(&Path),
        recheck: Vec<Recheck>,
        moved: Vec<Moved>,
        retired: Vec<Retired>,
        breaking: bool,
        /// The gate's stages that fail.
        failing: Vec<&'static str>,
        versions: Result<Vec<Newer>, String>,
        /// The step that fails, or the gate's stage that cannot run, when one does.
        fails: Option<&'static str>,
        calls: RefCell<Vec<&'static str>>,
        recorded: RefCell<Vec<String>>,
        /// Where each line the run says goes, when the test listens.
        told: Option<mpsc::Sender<String>>,
        /// The step at which the fake says it is there and waits for the test to let it go, when one is.
        held_at: Option<(&'static str, mpsc::Sender<()>, mpsc::Receiver<()>)>,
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
            Self::in_tree(Arc::new(tree))
        }
        /// Steps in `tree`, as it stands.
        fn in_tree(tree: Arc<crate::scratch::Scratch>) -> Self {
            Self {
                tree,
                held: revs("1"),
                taken: revs("2"),
                written: Written::default(),
                pin_writes: writes_both,
                surface_writes: |_| {},
                recheck: Vec::new(),
                moved: Vec::new(),
                retired: Vec::new(),
                breaking: false,
                failing: Vec::new(),
                versions: Ok(Vec::new()),
                fails: None,
                calls: RefCell::default(),
                recorded: RefCell::default(),
                told: None,
                held_at: None,
            }
        }
        fn called(&self, step: &'static str) -> Result<(), String> {
            self.calls.borrow_mut().push(step);
            if let Some((at, there, go)) = &self.held_at
                && *at == step
            {
                there.send(()).unwrap();
                go.recv().unwrap();
            }
            if self.fails == Some(step) { Err(format!("the {step} step failed")) } else { Ok(()) }
        }
        /// The tree as it stands, copied, to compare with after a run.
        fn snapshot(&self) -> crate::scratch::Scratch {
            let copy = crate::scratch::Scratch::new("update-fake-before");
            crate::scratch::copy_tree(&self.tree.0, &copy.0);
            copy
        }
        /// What differs between the tree and `snapshot`, none when the two are byte for byte the same.
        fn differences_from(&self, snapshot: &crate::scratch::Scratch) -> Vec<String> {
            crate::generate::tree_differences(&snapshot.0, &self.tree.0, "the tree before the run", "the tree after it").unwrap()
        }
        /// What the tree holds at `file`.
        fn holds(&self, file: &str) -> String {
            std::fs::read_to_string(self.tree.0.join(file)).unwrap()
        }
        /// Whether the tree holds every file of the pin's as the fake's pin step writes it.
        fn holds_the_new_pin(&self) -> bool {
            crate::upstream::PIN_FILES.into_iter().all(|file| self.holds(file) == new_pin_text(file))
        }
    }

    impl Steps for Fake {
        fn root(&self) -> &Path {
            &self.tree.0
        }
        fn say(&self, line: &str) {
            if let Some(told) = &self.told {
                told.send(line.to_string()).unwrap();
            }
        }
        fn before(&self) -> Result<Revs, String> {
            self.called("before")?;
            Ok(self.held.clone())
        }
        fn pin(&self, _: &str) -> Result<(Revs, Written), String> {
            (self.pin_writes)(&self.tree.0);
            self.called("pin")?;
            Ok((self.taken.clone(), self.written.clone()))
        }
        fn adaptations(&self, _: &Revs, _: &Revs) -> Result<Comparison, String> {
            self.called("adaptations")?;
            Ok(Comparison { recheck: self.recheck.clone(), moved: self.moved.clone(), retired: self.retired.clone() })
        }
        fn surface(&self, _: &Turn) -> Result<SurfaceDiff, String> {
            (self.surface_writes)(&self.tree.0);
            self.called("surface")?;
            Ok(SurfaceDiff { breaking: self.breaking, report: if self.breaking { "removed command anim.addKeyframe".to_string() } else { String::new() } })
        }
        /// The `generated` stage asks, too, the stage's own question of a tree that is a checkout: whether git
        /// tracks every file of each generator's folder. And by `swift_build` the update's turn is free: that
        /// stage builds the XCFramework in a process of its own, which takes the turn and would wait for it.
        fn stage(&self, stage: &'static str) -> Result<bool, String> {
            self.called(stage)?;
            if stage == "swift_build" {
                // Polled, since a child of another test may hold a copy of the lock for an instant ([`said`]).
                let free = || !crate::filelock::held(&self.root().join(crate::swap::FOLDER)).unwrap();
                assert!(craftbridge_process::poll_until(Duration::from_secs(60), free), "the update holds its turn into the gate");
            }
            let tracked =
                || crate::generate::generators().iter().all(|generator| crate::generate::uncommitted(self.root(), generator.output_dir).unwrap().is_empty());
            Ok(!self.failing.contains(&stage) && (stage != "generated" || tracked()))
        }
        fn record(&self, section: &str) -> Result<(), String> {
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
                place: "lines 104-269".to_string(),
                diff: "@@ -110 +110 @@\n-a\n+b\n".to_string(),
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
    /// and 2 kept. The child meets the machine's cache variable aimed at a scratch cache, which a test
    /// cannot set on its own process while other tests run beside it.
    #[test]
    fn a_live_run_on_the_revision_held_names_the_patch_table_it_put_back() {
        let fixture = crate::upstream::hand_edited_patch("update-live-hand-edit");
        fixture.tree.write(crate::adaptations::LIST, "[[adaptation]]\nid = \"AD1\"\nretired = \"0d1e2f3a4b5c\"\n");
        fixture.tree.write(crate::effects_api::SURFACE_FILE, "{}\n");
        craftbridge_process::rerun(
            "update::tests::child_takes_the_revision_the_tree_holds_live",
            &[
                ("CRAFTBRIDGE_UPSTREAM_CACHE", fixture.cache.0.as_os_str()),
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
        fake.versions = Ok(vec![Newer {
            name: "agp".to_string(),
            current: "9.5.1".to_string(),
            newest: "9.5.2".to_string(),
            from: "com.android.tools.build:gradle".to_string(),
        }]);
        let outcome = update(&fake, "2").unwrap();
        assert_eq!((outcome.state, outcome.code()), (State::Recheck, 0), "the update merges once each is rechecked: the run itself succeeds");
        assert!(outcome.report.contains("RECHECK AD1") && outcome.report.contains("+b"), "the adaptation and its diff: {}", outcome.report);
        assert!(outcome.report.contains("agp 9.5.1") && outcome.report.contains("9.5.2"), "the version and its newer release: {}", outcome.report);
        assert!(outcome.report.contains("AD6: LayerCache (crates/render/src/cache.rs) moved from lines 39 to 41"), "{}", outcome.report);
        let recorded = fake.recorded.borrow().join("");
        assert!(recorded.contains("- AD1 (craftbridge-effects): resolved by:"), "the record names it for the recheck to resolve: {recorded}");
        assert!(recorded.contains("  - Session (crates/engine/src/lib.rs, lines 104-269)\n"), "with each touched place: {recorded}");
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

    /// A stage of the gate that fails, `rust_test` here, fails the gate after every other stage has run:
    /// the run ends with exit 1, its report and its record name the stage, the record says "Gate: failed",
    /// no version is looked up, and the tree keeps the new pin. Two stages that fail are both named.
    #[test]
    fn a_failing_stage_fails_the_gate_names_it_and_keeps_the_new_pin() {
        let mut fake = Fake::new();
        fake.failing = vec!["rust_test"];
        fake.breaking = true;
        let outcome = update(&fake, "2").unwrap();
        assert_eq!((outcome.state, outcome.code()), (State::GateFailed, 1), "a failing gate outranks a breaking change");
        assert_eq!(*fake.calls.borrow(), in_order(&["record"]), "every stage runs, the ones after the failing one too, and no version is looked up");
        assert!(
            outcome.report.ends_with("upstream: GATE FAILED in rust_test, whose output above names what failed; the tree holds the new pin\n"),
            "{}",
            outcome.report
        );
        let recorded = fake.recorded.borrow().join("");
        assert!(recorded.contains(&format!("\n- Gate: failed in rust_test (`{}`)\n", gate_command())), "{recorded}");
        assert!(fake.holds_the_new_pin(), "a gate that failed after the regeneration keeps the new pin");
        let mut two = Fake::new();
        two.failing = vec!["generated", "rust_test"];
        let outcome = update(&two, "2").unwrap();
        assert!(outcome.report.contains("upstream: GATE FAILED in rust_test, generated, whose output"), "in the gate's order: {}", outcome.report);
        assert!(two.recorded.borrow().join("").contains("\n- Gate: failed in rust_test, generated (`"), "{:?}", two.recorded.borrow());
    }

    #[test]
    fn versions_that_could_not_be_looked_up_fail_the_run_after_the_update_is_recorded() {
        let mut fake = Fake::new();
        fake.versions = Err("offline".to_string());
        let outcome = update(&fake, "2").unwrap();
        assert_eq!(outcome.code(), 1);
        assert!(outcome.unchecked.is_some_and(|why| why.contains("offline")));
        assert_eq!(fake.recorded.borrow().len(), 1);
    }

    #[test]
    fn the_record_is_made_with_its_heading_and_each_update_is_appended() {
        let scratch = crate::scratch::Scratch::new("update-record");
        append_record(&scratch.0, "## one\n\n").unwrap();
        append_record(&scratch.0, "## two\n\n").unwrap();
        let text = std::fs::read_to_string(scratch.0.join(RECORD)).unwrap();
        assert!(text.starts_with("# Upstream updates") && text.ends_with("## one\n\n## two\n\n"), "{text}");
    }

    /// A bare scratch cache of the official repository whose main holds `first` and then, in a second
    /// commit, exactly `second`: the two revisions an update moves between.
    fn cache_with_two_revisions(first: &[(&str, &str)], second: &[(&str, &str)]) -> (crate::scratch::Scratch, String, String) {
        let cache = crate::upstream::official_scratch("update-cache");
        let old = crate::git::commit_files(&cache.0, None, "old", first);
        let new = crate::git::commit_files(&cache.0, Some(&old), "new", second);
        crate::git::output(&cache.0, &["--git-dir=.", "update-ref", "refs/heads/main", &new]).unwrap();
        (cache, old, new)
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
        let (cache, old, new) = cache_with_two_revisions(&first, second);
        let cache = crate::upstream::Cache::at(cache.0.clone()).unwrap();
        let revisions = CacheRevisions { changed: vec![(Repository::Effectcraft, None, cache, old, new)], folders: BTreeMap::new() };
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
        let printed = report(&revs("1"), &revs("2"), &found, &SurfaceDiff { breaking: false, report: String::new() }, &[], None);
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
            let printed = report(&revs("old"), &revs("new"), &found, &SurfaceDiff { breaking: false, report: String::new() }, &[], None);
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

    /// Every place the list names in the command line is whole code at the pin: no group of its tokens
    /// opens inside the place and closes outside it, or the other way round, and the place starts and
    /// ends on a line of code, so it neither runs past the end of the file nor ends on a blank line.
    /// A place that stops short of the line closing its block lets a line added inside the block past,
    /// since an added line touches a span only between two of its lines, so the change names no
    /// adaptation; one that runs past the end of its code takes in code its entry does not mirror. The
    /// plants above read their places off the list, so only the pin's own code can say a place is cut.
    #[test]
    fn every_command_line_place_the_list_names_is_whole_code_at_the_pin() {
        let checkout = pinned_effectcraft();
        let list = crate::adaptations::read(&crate::repo_root()).unwrap();
        let mut cut = Vec::new();
        for entry in &list {
            for place in entry.relies.iter().flat_map(|item| &item.at).filter(|place| command_line(place)) {
                let text = std::fs::read_to_string(checkout.join(&place.file)).unwrap();
                let mut code = Code::default();
                code.read(text.parse().unwrap());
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
        assert!(cut.is_empty(), "command-line places that are not whole code at the pin: {cut:#?}");
    }

    /// A regeneration that fails after the pin moved, which a run on the same revision would otherwise
    /// never compare again, puts back every file steps 1 and 2 wrote: the tree is byte for byte as it was
    /// before the run, and the error names what was put back.
    #[test]
    fn a_regeneration_that_fails_puts_back_every_file_the_pin_wrote() {
        let mut fake = Fake::new();
        fake.fails = Some("surface");
        let before = fake.snapshot();
        let failed = update(&fake, "2");
        assert_eq!(code_of(&failed), 1);
        assert_eq!(
            failed.unwrap_err(),
            format!("the surface step failed\nupstream: put back rust/Cargo.toml and rust/Cargo.lock from what was kept before step 1: {AFRESH}"),
            "the error names what was put back and leaves nothing to put back by hand"
        );
        assert_eq!(fake.differences_from(&before), Vec::<String>::new(), "the tree is byte for byte as it was before the run");
        assert_eq!(*fake.calls.borrow(), ["before", "pin", "adaptations", "surface"]);
        assert!(fake.recorded.borrow().is_empty(), "nothing is recorded for a run that did not finish");
        assert_eq!(code_of(&update(&Fake::new(), "2")), 0);
    }

    /// The same for a comparison of the adaptations that fails after the pin moved, and for a pin step that
    /// fails itself, after writing the manifest alone or before writing anything: each file it wrote is put
    /// back and named, and the tree is byte for byte as it was.
    #[test]
    fn a_comparison_or_a_pin_that_fails_puts_back_what_the_pin_wrote() {
        let cases: [(&'static str, fn(&Path), String); 3] = [
            ("adaptations", writes_both, format!("put back rust/Cargo.toml and rust/Cargo.lock from what was kept before step 1: {AFRESH}")),
            ("pin", |tree| new_pin(tree, crate::upstream::MANIFEST), format!("put back rust/Cargo.toml from what was kept before step 1: {AFRESH}")),
            ("pin", |_| {}, format!("nothing to put back, since what steps 1 to 4 write is as it was before step 1: {AFRESH}")),
        ];
        for (failing, pin_writes, said) in cases {
            let mut fake = Fake::new();
            fake.fails = Some(failing);
            fake.pin_writes = pin_writes;
            let before = fake.snapshot();
            assert_eq!(update(&fake, "2").unwrap_err(), format!("the {failing} step failed\nupstream: {said}"));
            assert_eq!(fake.differences_from(&before), Vec::<String>::new(), "{failing}: the tree is byte for byte as it was");
            assert!(fake.recorded.borrow().is_empty());
        }
    }

    /// A file of the pin's the tree did not hold before the run is removed again, so the tree is as it was.
    #[test]
    fn a_file_the_tree_lacked_before_the_pin_is_removed_again() {
        let mut fake = Fake::new();
        fake.fails = Some("surface");
        std::fs::remove_file(fake.tree.0.join(crate::upstream::LOCK)).unwrap();
        let before = fake.snapshot();
        assert_eq!(
            update(&fake, "2").unwrap_err(),
            format!("the surface step failed\nupstream: put back rust/Cargo.toml and rust/Cargo.lock from what was kept before step 1: {AFRESH}")
        );
        assert_eq!(fake.differences_from(&before), Vec::<String>::new());
    }

    /// A regeneration that wrote some generators' folders before it failed, as `generate` publishes each
    /// generator as it succeeds, has each put back with the pin's files: one rewritten, and one the tree
    /// held none of, which goes again; a folder the run left alone needs nothing.
    #[test]
    fn a_regeneration_that_wrote_some_folders_before_it_failed_has_them_put_back_too() {
        let registry = crate::generate::generators();
        let (first, second) = (registry[0].output_dir, registry[1].output_dir);
        let mut fake = Fake::new();
        fake.fails = Some("surface");
        fake.surface_writes = writes_two_folders;
        std::fs::remove_dir_all(fake.tree.0.join(second)).unwrap();
        let before = fake.snapshot();
        assert_eq!(
            update(&fake, "2").unwrap_err(),
            format!(
                "the surface step failed\nupstream: put back rust/Cargo.toml, rust/Cargo.lock, {first} and {second} from what was kept before step 1: {AFRESH}"
            )
        );
        assert_eq!(fake.differences_from(&before), Vec::<String>::new(), "the tree is byte for byte as it was before the run");
        assert!(!fake.tree.0.join(first).join("nested").exists() && !fake.tree.0.join(second).exists(), "no folder the run made stays");
    }

    /// A path that cannot be written back, here a file of the pin's in a `rust` folder that takes no new
    /// name, is named with the system's reason, beside the paths that were, and is the one thing left for a
    /// person to put back; a path that cannot be read before the pin moves stops the run there, since it
    /// could not be put back.
    #[test]
    fn a_path_that_cannot_be_put_back_is_named_and_left_to_a_person() {
        use crate::scratch::Withheld;
        let mut fake = Fake::new();
        fake.fails = Some("surface");
        fake.surface_writes = |tree| std::fs::write(tree.join(outside_rust()).join("old.txt"), "regenerated for the new pin\n").unwrap();
        drop(Turn::take(&fake.tree.0, &|_| {}).unwrap());
        let closed = Withheld::new(fake.tree.0.join("rust"), 0o500);
        let error = update(&fake, "2").unwrap_err();
        drop(closed);
        let outside = outside_rust();
        assert!(error.starts_with(&format!("the surface step failed\nupstream: put back {outside}; could not put back rust/Cargo.toml (")), "{error}");
        assert!(error.contains(") and rust/Cargo.lock ("), "{error}");
        assert!(
            error.ends_with(
                "): write each back from git (git status names it) before running the update again, which stops as up to date on the revision the tree holds"
            ),
            "{error}"
        );
        assert_eq!(fake.holds(&format!("{outside}/old.txt")), old_generated_text(outside));
        let unreadable = Fake::new();
        let hidden = Withheld::new(unreadable.tree.0.join(crate::upstream::MANIFEST), 0o000);
        let ended = update(&unreadable, "2");
        drop(hidden);
        assert_eq!(*unreadable.calls.borrow(), ["before"], "the pin never moves");
        assert!(ended.as_ref().is_err_and(|error| error.starts_with("cannot keep rust/Cargo.toml before the pin moves: ")), "{ended:?}");
    }

    /// Every line a run said, but that it waits for another run's turn: a child another test starts in the
    /// instant a turn is let go holds a copy of its lock until the child's own program replaces this one, so
    /// a turn may truly find it held for that instant.
    fn said(hears: &mpsc::Receiver<String>) -> Vec<String> {
        hears.try_iter().filter(|line| line != crate::swap::WAITING).collect()
    }

    /// The update takes the checkout's turn before it keeps the tree, so the turn first puts back a
    /// generator's folder a stopped publish had moved aside, the update keeps it as the tree's own, and a
    /// regeneration that then fails leaves it in place, byte for byte, with nothing of the swap's left.
    #[test]
    fn a_folder_a_stopped_publish_moved_aside_is_back_before_the_tree_is_kept_and_stays() {
        let facade = crate::generate::generators()[1].output_dir;
        let (told, hears) = mpsc::channel();
        let mut fake = Fake::new();
        fake.fails = Some("surface");
        fake.told = Some(told);
        let before = fake.snapshot();
        crate::swap::left_aside(&Turn::take(&fake.tree.0, &|_| {}).unwrap(), Path::new(facade));
        assert_eq!(
            update(&fake, "2").unwrap_err(),
            format!("the surface step failed\nupstream: put back rust/Cargo.toml and rust/Cargo.lock from what was kept before step 1: {AFRESH}")
        );
        assert_eq!(said(&hears), [format!("put back {facade}, which a stopped run had moved aside")]);
        assert_eq!(fake.differences_from(&before), Vec::<String>::new(), "the facade stands as it was, and no entry of the swap is left");
    }

    /// A second update in the checkout says it waits for the first's turn, which the first holds from before
    /// it keeps the tree until it has put it back, so neither puts back what the other wrote: the first, which
    /// stops after its pin, puts the old pin back, and only then does the second keep the tree, so the second
    /// puts that old pin back when it fails too, and keeps its own update when it ends.
    #[test]
    fn a_second_update_waits_for_the_first_s_turn() {
        let put = format!("put back rust/Cargo.toml and rust/Cargo.lock from what was kept before step 1: {AFRESH}");
        for second_fails in [Some("surface"), None] {
            let ((there, reached), (let_go, go), (told, hears)) = (mpsc::channel(), mpsc::channel(), mpsc::channel());
            let mut first = Fake::new();
            first.fails = Some("adaptations");
            first.held_at = Some(("adaptations", there, go));
            let before = first.snapshot();
            let mut second = Fake::in_tree(Arc::clone(&first.tree));
            second.fails = second_fails;
            second.told = Some(told);
            let first = std::thread::spawn(move || update(&first, "2"));
            reached.recv_timeout(Duration::from_secs(60)).unwrap();
            let second = std::thread::spawn(move || {
                let ended = update(&second, "2");
                (second, ended)
            });
            assert_eq!(hears.recv_timeout(Duration::from_secs(60)).as_deref(), Ok(crate::swap::WAITING), "{second_fails:?}: the second says it waits");
            let_go.send(()).unwrap();
            assert_eq!(first.join().unwrap().unwrap_err(), format!("the adaptations step failed\nupstream: {put}"));
            let (second, ended) = second.join().unwrap();
            match second_fails {
                Some(failing) => {
                    assert_eq!(ended.unwrap_err(), format!("the {failing} step failed\nupstream: {put}"));
                    assert_eq!(second.differences_from(&before), Vec::<String>::new(), "the second kept the tree the first put back");
                }
                None => {
                    assert_eq!(ended.map(|outcome| outcome.state), Ok(State::Clean));
                    assert!(second.holds_the_new_pin(), "the first put back nothing of the second's update");
                }
            }
        }
    }

    /// Putting a path back goes through the swap: one whose writing fails midway, here a folder kept with a
    /// file where its other file's folder would be, leaves the output whole as it stood, never half written;
    /// and where a publish of the run had moved the old output aside and could not move it back, it leaves
    /// that entry to the next turn, which puts the old output back.
    #[test]
    fn a_put_back_that_fails_midway_leaves_the_output_whole() {
        let folder = crate::generate::generators()[0].output_dir;
        for moved_aside in [false, true] {
            let fake = Fake::new();
            let before = fake.snapshot();
            let turn = Turn::take(&fake.tree.0, &|_| {}).unwrap();
            if moved_aside {
                crate::swap::left_aside(&turn, Path::new(folder));
            }
            let files = [("a.txt", "a\n"), ("a.txt/b.txt", "b\n")].map(|(file, text)| (PathBuf::from(file), text.as_bytes().to_vec()));
            let (put, failed) = Kept(vec![(folder, Held::Folder { folders: BTreeSet::new(), files: BTreeMap::from(files) })]).put_back(&turn);
            assert!(put.is_empty() && failed.len() == 1 && failed[0].starts_with(&format!("{folder} (could not write ")), "{failed:?}");
            assert_eq!(fake.tree.0.join(folder).exists(), !moved_aside, "nothing half written stands at the output");
            drop(turn);
            drop(Turn::take(&fake.tree.0, &|_| {}).unwrap());
            assert_eq!(fake.differences_from(&before), Vec::<String>::new(), "moved aside: {moved_aside}");
        }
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
            fake.surface_writes =
                |tree| std::fs::write(tree.join(crate::generate::generators()[0].output_dir).join("added.txt"), "a new revision's\n").unwrap();
            fake.tree.write(".gitignore", ignores);
            let git = |args: &[&str]| crate::git::output(&fake.tree.0, args).unwrap();
            git(&["init", "-q"]);
            git(&["add", "-A"]);
            fake.tree.write("rust/stray/generated/stray.txt", "no generator's\n");
            assert_eq!(update(&fake, "2").unwrap().state, state, "{ignores:?}");
            let marked = format!("marked for git (git add --intent-to-add), as files the regeneration wrote to commit with the update: {added}");
            assert_eq!(said(&hears), if ignores.is_empty() { vec![marked] } else { vec![] });
            assert_eq!(crate::generate::uncommitted(&fake.tree.0, first).unwrap(), if ignores.is_empty() { vec![] } else { vec![added.clone()] });
            assert_eq!(crate::generate::uncommitted(&fake.tree.0, "rust/stray/generated").unwrap(), ["rust/stray/generated/stray.txt"]);
        }
    }

    /// A step from the gate on that cannot finish, a stage of the gate that cannot run or the record that
    /// cannot be written, leaves the tree holding the new pin, as a failed gate does, and says what to do
    /// before running the update again; before the pin, nothing has moved and nothing more is said.
    #[test]
    fn a_step_from_the_gate_on_that_cannot_finish_keeps_the_new_pin_and_says_so() {
        for failing in ["rust_test", "record"] {
            let mut fake = Fake::new();
            fake.fails = Some(failing);
            let failed = update(&fake, "2");
            assert_eq!(code_of(&failed), 1);
            assert_eq!(failed.unwrap_err(), format!("the {failing} step failed\nupstream: {UNFINISHED}"));
            assert_eq!(fake.calls.borrow().last(), Some(&failing), "the run stops at the step that cannot finish");
            assert!(fake.holds_the_new_pin(), "{failing}: the tree keeps the new pin");
        }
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
    /// anything.
    #[test]
    fn the_script_misused_exits_64() {
        crate::assert_script_refuses("update-upstream.sh", &[&[], &["10376058", "again"]], "usage: tools/update-upstream.sh");
    }
}
