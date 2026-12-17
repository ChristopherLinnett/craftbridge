//! Rule 6 — `cargo xtask generate`: the only thing allowed to write a generated file.
//!
//! A generated file is committed and never edited by hand, so the generator that writes it has to be the
//! only writer, and the gate has to prove nobody hand-edited one. Both come from one registry: each
//! generator names the output directory it owns and writes its files there. `generate` builds each
//! generator's new contents whole beside the real directory and swaps them in by renames only, keeping
//! the old directory until the new one stands, so each tracked directory holds its old contents whole or
//! its new contents whole. Std has no atomic swap of two folders: a run stopped between the two renames
//! leaves the directory absent, its old contents whole beside it, and the next `generate` write run puts
//! them back before it writes anything, while `generate --check` reports the directory missing and
//! repairs nothing. One write run at a time holds a checkout's turn, and each run builds its new
//! contents in a folder of its own, made fresh: a process an ended run started is ended by its group's
//! watchers only after that run has gone (`craftbridge_process::guarded_output_of`), so it can write
//! only into its own run's folder, which no later run uses. `generate --check` runs the generators into a
//! scratch copy and compares it byte for byte with the working tree, so a hand edit or a generator that
//! depends on the date fails the gate with the file named, and asks git whether every file there is
//! tracked, because a comparison with the working tree alone would pass files that were never added or
//! that a `.gitignore` hides.
//!
//! Every generator registers itself in [`generators`], in the change that adds it, so the gate regenerates
//! and compares its files from that change on.

use std::collections::BTreeSet;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::ExitCode;

/// A generator's work: write its files into `out_dir`, which is either the real output directory or a
/// scratch copy of it.
pub(crate) type GenerateFn = fn(&Path) -> Result<(), String>;

/// One entry of the registry.
pub(crate) struct Generator {
    /// Named how a message would say it, e.g. `effects-api`.
    pub(crate) name: &'static str,
    /// The directory this generator owns, relative to the repository root.
    pub(crate) output_dir: &'static str,
    pub(crate) generate: GenerateFn,
}

/// The registry. Add a generator here when its files start being generated.
pub(crate) fn generators() -> Vec<Generator> {
    vec![
        Generator { name: "effects-api-surface", output_dir: crate::effects_api::OUTPUT_DIR, generate: crate::effects_api::generate },
        Generator { name: "effects-swift-facade", output_dir: crate::effects_api::SWIFT_OUTPUT_DIR, generate: crate::effects_api::generate_swift },
        Generator { name: "effects-kotlin-facade", output_dir: crate::effects_api::KOTLIN_OUTPUT_DIR, generate: crate::effects_api::generate_kotlin },
        Generator { name: "effects-version", output_dir: crate::effects_api::VERSION_OUTPUT_DIR, generate: crate::effects_api::generate_version },
        Generator { name: "docs-commands", output_dir: crate::effects_api::DOCS_OUTPUT_DIR, generate: crate::effects_api::generate_docs },
        Generator { name: "swift-bindings", output_dir: crate::swift_bindings::OUTPUT_DIR, generate: crate::swift_bindings::generate },
        Generator { name: "kotlin-bindings-core", output_dir: crate::kotlin_bindings::CORE_OUTPUT_DIR, generate: crate::kotlin_bindings::generate_core },
        Generator {
            name: "kotlin-bindings-effects",
            output_dir: crate::kotlin_bindings::EFFECTS_OUTPUT_DIR,
            generate: crate::kotlin_bindings::generate_effects,
        },
        Generator { name: "boundary-surface", output_dir: crate::boundary_surface::OUTPUT_DIR, generate: crate::boundary_surface::generate },
    ]
}

/// Run `cargo xtask generate`, with or without `--check`.
pub(crate) fn run(root: &Path, check: bool) -> ExitCode {
    let registry = generators();
    let problems = registry_problems(&registry);
    if !problems.is_empty() {
        for problem in problems {
            println!("generate: {problem}");
        }
        return ExitCode::from(1);
    }
    if check { check_against_registry(root, &registry) } else { write_registry(root, &registry) }
}

/// What makes a registry unsafe to run. A generator's output directory is replaced by every run, so it
/// must be a `generated`/`Generated` directory, or a folder inside one (one package's folder of a source
/// folder several generators write), inside one of the trees `rules: generated` reads — never the root,
/// a hand-written source folder, `plan/` or a path that climbs out. Below a generated directory nothing
/// is hand-written, since `rules: generated` refuses a file there that no generator's output holds, so a
/// run replaces generated files alone. Two generators may neither share a name, which every message
/// goes by, nor share or nest an output, or each run would delete the other's files.
fn registry_problems(registry: &[Generator]) -> Vec<String> {
    let mut problems = Vec::new();
    for (index, generator) in registry.iter().enumerate() {
        let output = Path::new(generator.output_dir);
        let stays_inside = output.components().all(|part| matches!(part, std::path::Component::Normal(_)));
        let generated = output.components().any(|part| part.as_os_str().to_str().is_some_and(crate::generated::is_generated_dir));
        if !stays_inside || !generated {
            problems
                .push(format!("{}: output `{}` must lie in a generated or Generated directory inside the repository", generator.name, generator.output_dir));
        }
        if !crate::files::CODE_TREES.iter().any(|tree| output.starts_with(tree)) {
            problems.push(format!(
                "{}: output `{}` lies outside the trees `rules: generated` reads ({})",
                generator.name,
                generator.output_dir,
                crate::files::CODE_TREES.join(", ")
            ));
        }
        if registry.iter().take(index).any(|earlier| earlier.name == generator.name) {
            problems.push(format!("{}: a second generator of that name", generator.name));
        }
        for (other_index, other) in registry.iter().enumerate().filter(|(other_index, _)| *other_index != index) {
            if output.starts_with(other.output_dir) && (output != Path::new(other.output_dir) || other_index < index) {
                problems.push(format!("{}: output `{}` lies in {}'s `{}`", generator.name, generator.output_dir, other.name, other.output_dir));
            }
        }
    }
    problems
}

/// One gap of a replacement where a stopped run can be caught: the gap right after the named move,
/// which is what a run ended by a signal always is — a move of this swap is a rename, which no stop
/// can catch mid-way. `generate` itself never stands at a gap; the seam is what lets a test stop a
/// replacement at each gap of it and read the tracked folder there, instead of betting on when a
/// real process happens to die.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Swap {
    /// The new contents stand whole beside the folder; nothing has moved yet.
    Staged,
    /// The old folder stands whole beside the place it held, which is absent; the new one has not moved
    /// in yet.
    OldAside,
    /// The new folder stands in its place; the old one has not been discarded yet.
    NewInPlace,
}

/// Write every generator into the directory it owns, one run at a time in a checkout (the turn
/// [`take_turn`] holds from the first line of repair to the last swap, which is what lets the fixed
/// names beside each folder belong to one writer): a stopped swap of an earlier run is put right first,
/// before anything is written anywhere, and then each generator's new contents are built whole in a
/// folder of this run's own beside the folder it owns, which no earlier run can hold, and swapped into
/// its place by renames: the old folder is moved aside, the new one moves in, and the old one goes
/// last. Each tracked folder therefore holds its old contents whole or its new contents whole, never a
/// mix and never half a copy. Std has no atomic swap of two folders, so a stop between the two renames
/// leaves the folder absent, with its old contents whole beside it; the next `generate` write run puts
/// them back before it writes anything, and `generate --check` reports the folder missing and repairs
/// nothing.
fn write_registry(root: &Path, registry: &[Generator]) -> ExitCode {
    write_registry_stopping_at(root, registry, None)
}

/// [`write_registry`] with the stop a test stands in for the run's own end: every generator is cut
/// off at `stop_at`, as a signal would cut a real run off between two moves. `None`, what a real
/// run passes, swaps every folder whole.
fn write_registry_stopping_at(root: &Path, registry: &[Generator], stop_at: Option<Swap>) -> ExitCode {
    write_registry_in_turn(root, registry, stop_at, &|| println!("generate: another run is writing in this checkout: this one waits for it"))
}

/// The run itself: `waiting` is said once when another run holds the turn, before this one waits for
/// it, so the queue shows in the log, and a test can tell a run that waits from one that does not.
fn write_registry_in_turn(root: &Path, registry: &[Generator], stop_at: Option<Swap>, waiting: &dyn Fn()) -> ExitCode {
    let _turn = match take_turn(root, waiting) {
        Ok(turn) => turn,
        Err(error) => {
            println!("generate: {error}");
            return ExitCode::from(1);
        }
    };
    for generator in registry {
        if let Err(error) = put_half_swap_right(&root.join(generator.output_dir)) {
            println!("generate: {}: {error}", generator.name);
            return ExitCode::from(1);
        }
    }
    let mut failed = false;
    for generator in registry {
        let to = root.join(generator.output_dir);
        let staging = sibling_of(&to, SIBLING_NEW);
        // The generator writes into a folder of this run's own, made fresh: a process an ended run
        // started, which its group's watchers end only after that run has gone, still holds its own
        // run's folder, never this one.
        let written =
            crate::scratch::create_in(&staging, STAGED).and_then(|staged| (generator.generate)(&staged).and_then(|()| swap_in(&staged, &to, stop_at)));
        match written {
            Ok(()) => {
                // The swap emptied it; a folder an ended run's process still writes into keeps it
                // standing, unread, for the next run's repair.
                let _ = fs::remove_dir(&staging);
                println!("generate: {} wrote {}", generator.name, generator.output_dir);
            }
            Err(error) => {
                failed = true;
                // Half-written new contents are nobody's folder, and nor is anything an ended run left
                // beside them; a swap that stopped between its own moves is put right by the next run.
                let _ = fs::remove_dir_all(&staging);
                // The staging folder's creation was the only reason a generator that failed had any
                // folder of its own beneath the root: take the parent back too while it holds nothing.
                if let Some(parent) = staging.parent()
                    && parent.read_dir().is_ok_and(|mut entries| entries.next().is_none())
                {
                    let _ = fs::remove_dir(parent);
                }
                println!("generate: {}: {error}", generator.name);
            }
        }
    }
    if failed { ExitCode::from(1) } else { ExitCode::SUCCESS }
}

/// The turn to write in the checkout at `root`: the system's lock on the checkout's own folder, which
/// is let go however its holder ends, so a run that is stopped never keeps the next one out. A run
/// that finds it held says so through `waiting` and then waits for it.
fn take_turn(root: &Path, waiting: &dyn Fn()) -> Result<fs::File, String> {
    if crate::filelock::held(root)? {
        waiting();
    }
    crate::filelock::hold(root)
}

/// The marker naming each folder a swap keeps beside the folder it replaces: the staging folder, which
/// holds a folder of each run's own for its new contents, and the one the old contents wait in. Only
/// `xtask` itself, holding the turn, moves anything into the second, so one fixed name serves it.
const SIBLING_NEW: &str = "replacing-new";
const SIBLING_OLD: &str = "replacing-old";

/// The tag of a run's own folder in the staging folder ([`crate::scratch::create_in`]).
const STAGED: &str = "staged";

/// The folder named `marker` beside `to`, on the filesystem `to` stands on: a swap's two side
/// folders are derived from the folder they serve alone, so a half-swap is found again without
/// remembering it, and their renames are renames and not copies across filesystems.
fn sibling_of(to: &Path, marker: &str) -> PathBuf {
    let name = to.file_name().map(|name| name.to_string_lossy().into_owned()).unwrap_or_else(|| "generated".to_string());
    to.parent().unwrap_or(Path::new(".")).join(format!(".{marker}-{name}"))
}

/// Put the swap a stopped run left half done right, before anything else touches the folder: the old
/// contents stand beside an empty place and go back where they belong; the old contents stand beside
/// a folder that stands, so the swap finished and they are the remainder of it; the staging folder,
/// whatever earlier runs left in it, holds builds nobody swapped in, and goes whole with nothing in it
/// used. A state this cannot answer is named rather than written over.
fn put_half_swap_right(to: &Path) -> Result<(), String> {
    let kept = sibling_of(to, SIBLING_OLD);
    if kept.exists() {
        if to.exists() {
            fs::remove_dir_all(&kept).map_err(|error| format!("could not discard the old contents beside {}: {error}", to.display()))?;
        } else {
            fs::rename(&kept, to).map_err(|error| format!("could not put the old {} back: {error}", to.display()))?;
        }
    }
    let staged = sibling_of(to, SIBLING_NEW);
    if staged.exists() {
        fs::remove_dir_all(&staged).map_err(|error| format!("could not discard the half-written contents beside {}: {error}", to.display()))?;
    }
    Ok(())
}

/// Swap the whole new contents, built beside it, into `to`'s place: `to` moves aside and stands
/// there until the new folder stands in its place, and only then is it discarded. A folder that was
/// never there has no old to keep, so the new one moves in directly. `stop` cuts the swap after the
/// named move, as a signal would; `None` swaps whole.
fn swap_in(staged: &Path, to: &Path, stop: Option<Swap>) -> Result<(), String> {
    if stop == Some(Swap::Staged) {
        return Ok(());
    }
    let kept = sibling_of(to, SIBLING_OLD);
    if to.exists() {
        fs::rename(to, &kept).map_err(|error| format!("could not move {} aside: {error}", to.display()))?;
        if stop == Some(Swap::OldAside) {
            return Ok(());
        }
    }
    fs::rename(staged, to).map_err(|error| format!("could not swap the new contents into {}: {error}", to.display()))?;
    if stop == Some(Swap::NewInPlace) {
        return Ok(());
    }
    if kept.exists() {
        fs::remove_dir_all(&kept).map_err(|error| format!("could not discard {}: {error}", kept.display()))?;
    }
    Ok(())
}

/// Regenerate everything into a scratch directory and compare it with what is committed.
fn check_against_registry(root: &Path, registry: &[Generator]) -> ExitCode {
    match crate::scratch::create("generate") {
        Ok(scratch) => check_in(root, registry, &scratch),
        Err(error) => {
            println!("generate: {error}");
            ExitCode::from(1)
        }
    }
}

/// The comparison, regenerating into `scratch`, which it removes whatever happens, so a run that fails
/// leaves nothing behind. Given the directory rather than making it, so a test can watch that one
/// directory go instead of counting a temporary folder that other runs write to as well.
fn check_in(root: &Path, registry: &[Generator], scratch: &Path) -> ExitCode {
    let mut failed = false;
    for generator in registry {
        let out_dir = scratch.join(generator.output_dir);
        let committed = root.join(generator.output_dir);
        match generate_into(generator, &out_dir) {
            Err(error) => {
                failed = true;
                println!("generate: {}: {error}", generator.name);
            }
            Ok(()) => match tree_differences(&out_dir, &committed, "the generator", "the working tree") {
                Ok(differences) if differences.is_empty() => {}
                Ok(differences) => {
                    failed = true;
                    println!("generate: {} ({}) is not what the committed files say it should be", generator.name, generator.output_dir);
                    for difference in differences {
                        println!("generate: {}/{difference}", generator.output_dir.trim_end_matches('/'));
                    }
                }
                Err(error) => {
                    failed = true;
                    println!("generate: {}: {error}", generator.name);
                }
            },
        }
        match uncommitted(root, generator.output_dir) {
            Ok(files) => {
                for file in files {
                    failed = true;
                    println!("generate: {file}: git does not track it, so no commit holds the file the gate compared");
                }
            }
            Err(error) => {
                failed = true;
                println!("generate: {}: cannot ask git which files it tracks: {error}", generator.output_dir);
            }
        }
    }
    if let Err(error) = fs::remove_dir_all(scratch) {
        println!("generate: could not remove {}: {error}", scratch.display());
        failed = true;
    }
    if failed { ExitCode::from(1) } else { ExitCode::SUCCESS }
}

/// The files under `output_dir` git does not track, ignored ones included (`git ls-files --others` applies
/// no ignore rules unless asked to), as paths from the root, bar the names no rule counts: Finder's
/// `.DS_Store`, which the comparison skips too. Outside a git checkout there is no commit to compare with,
/// so there is nothing to report; inside one, a git that cannot answer is an error, never an empty answer,
/// or the check would pass files nobody looked at.
fn uncommitted(root: &Path, output_dir: &str) -> Result<Vec<String>, String> {
    if !crate::git::is_checkout(root) {
        return Ok(Vec::new());
    }
    let files = crate::git::listed(root, &["ls-files", "-z", "--others", "--", output_dir])?;
    Ok(files.into_iter().filter(|file| !file.rsplit('/').next().is_some_and(|name| crate::layout::IGNORED_NAMES.contains(&name))).collect())
}

/// A generator's own output, so a generator that left a file from a previous run in place cannot hide it
/// from the comparison.
fn generate_into(generator: &Generator, out_dir: &Path) -> Result<(), String> {
    if out_dir.exists() {
        fs::remove_dir_all(out_dir).map_err(|error| format!("could not clear {}: {error}", out_dir.display()))?;
    }
    fs::create_dir_all(out_dir).map_err(|error| format!("could not create {}: {error}", out_dir.display()))?;
    (generator.generate)(out_dir)
}

/// Compare two directory trees byte for byte, listing every file that was added, removed or changed,
/// one line per file. A tree that does not exist is empty, so a generator whose output was never
/// written shows every file as added. `writer` and `tree` are what a line calls the one that wrote the
/// fresh tree and the one it is compared against, so the check that rebuilds something says so in its
/// own words: the same comparison stands behind `generate --check` and `plan-views --check`.
pub(crate) fn tree_differences(regenerated: &Path, committed: &Path, writer: &str, tree: &str) -> Result<Vec<String>, String> {
    let fresh = collect_tree(regenerated)?;
    let existing = collect_tree(committed)?;
    let mut names: BTreeSet<&String> = BTreeSet::new();
    names.extend(fresh.keys());
    names.extend(existing.keys());
    let mut differences = Vec::new();
    for name in names {
        match (fresh.get(name), existing.get(name)) {
            (Some(bytes), Some(old)) if bytes == old => {}
            (Some(_), Some(_)) => differences.push(format!("{name}: changed")),
            (Some(_), None) => differences.push(format!("{name}: {writer} writes it, and {tree} does not hold it")),
            (None, Some(_)) => differences.push(format!("{name}: in {tree}, but not written by {writer}")),
            (None, None) => {}
        }
    }
    Ok(differences)
}

/// Every file under `root`, keyed by its path relative to `root` so two trees can be matched. A file or
/// directory that cannot be read fails the comparison: reading it as empty could match an empty file.
fn collect_tree(root: &Path) -> Result<Tree, String> {
    let mut files = Tree::new();
    if !root.exists() {
        return Ok(files);
    }
    let mut stack = vec![root.to_path_buf()];
    while let Some(dir) = stack.pop() {
        for entry in fs::read_dir(&dir).map_err(|error| format!("{}: {error}", dir.display()))? {
            let path = entry.map_err(|error| format!("{}: {error}", dir.display()))?.path();
            // A committed tree on macOS gains a `.DS_Store` once Finder opens it; it was never generated.
            if path.file_name().is_some_and(|name| crate::layout::IGNORED_NAMES.iter().any(|ignored| name == *ignored)) {
                continue;
            }
            if path.is_dir() {
                stack.push(path);
                continue;
            }
            let relative = path.strip_prefix(root).unwrap_or(&path).to_string_lossy().replace('\\', "/");
            let bytes = fs::read(&path).map_err(|error| format!("{}: {error}", path.display()))?;
            files.insert(relative, bytes);
        }
    }
    Ok(files)
}

/// Relative path to bytes: one tree's files.
type Tree = std::collections::BTreeMap<String, Vec<u8>>;

/// A small generator used only by the tests below: it writes the files its name describes.
#[cfg(test)]
pub(crate) fn fake_generator(out_dir: &Path) -> Result<(), String> {
    fs::create_dir_all(out_dir.join("nested")).map_err(|error| error.to_string())?;
    fs::write(out_dir.join("first.txt"), format!("// {} by the test generator\none\n", crate::generated::MARKER)).map_err(|error| error.to_string())?;
    fs::write(out_dir.join("nested/second.txt"), "two\n").map_err(|error| error.to_string())?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::scratch::Scratch;

    #[test]
    fn an_identical_tree_has_no_differences() {
        let fresh = Scratch::new("equal-fresh");
        let committed = Scratch::new("equal-committed");
        fake_generator(&fresh.0).unwrap();
        fake_generator(&committed.0).unwrap();
        assert!(tree_differences(&fresh.0, &committed.0, "the generator", "the working tree").unwrap().is_empty());
    }

    #[test]
    fn a_changed_file_is_listed() {
        let fresh = Scratch::new("changed-fresh");
        let committed = Scratch::new("changed-committed");
        fake_generator(&fresh.0).unwrap();
        fake_generator(&committed.0).unwrap();
        committed.write("nested/second.txt", "two, edited by hand\n");
        let differences = tree_differences(&fresh.0, &committed.0, "the generator", "the working tree").unwrap();
        assert_eq!(differences, vec!["nested/second.txt: changed"]);
    }

    #[test]
    fn an_added_and_a_removed_file_are_both_listed() {
        let fresh = Scratch::new("added-fresh");
        let committed = Scratch::new("added-committed");
        fake_generator(&fresh.0).unwrap();
        // The committed tree kept `first.txt` byte-identical and a file the generator no longer writes,
        // and lacks `surprise.txt` the generator now writes. Ordered by name: the removal sits between
        // the two additions, each difference on its own side of the comparison.
        committed.write("first.txt", fs::read_to_string(fresh.0.join("first.txt")).unwrap());
        committed.write("stale.txt", "the generator dropped this\n");
        fresh.write("surprise.txt", "new in the generator\n");
        let differences = tree_differences(&fresh.0, &committed.0, "the generator", "the working tree").unwrap();
        assert_eq!(
            differences,
            vec![
                "nested/second.txt: the generator writes it, and the working tree does not hold it",
                "stale.txt: in the working tree, but not written by the generator",
                "surprise.txt: the generator writes it, and the working tree does not hold it"
            ]
        );
    }

    #[test]
    fn a_folder_only_on_one_side_is_reported_by_its_files() {
        let fresh = Scratch::new("dir-fresh");
        let committed = Scratch::new("dir-committed");
        fake_generator(&fresh.0).unwrap();
        fs::remove_dir_all(fresh.0.join("nested")).unwrap();
        fake_generator(&committed.0).unwrap();
        let differences = tree_differences(&fresh.0, &committed.0, "the generator", "the working tree").unwrap();
        assert_eq!(differences, vec!["nested/second.txt: in the working tree, but not written by the generator"]);
    }

    #[test]
    fn a_finder_file_in_the_committed_tree_is_no_difference() {
        let fresh = Scratch::new("finder-fresh");
        let committed = Scratch::new("finder-committed");
        fake_generator(&fresh.0).unwrap();
        fake_generator(&committed.0).unwrap();
        committed.write("nested/.DS_Store", [0u8, 1]);
        assert!(tree_differences(&fresh.0, &committed.0, "the generator", "the working tree").unwrap().is_empty());
    }

    #[test]
    fn a_missing_output_directory_counts_as_everything_added() {
        let fresh = Scratch::new("missing-fresh");
        let missing = Scratch::new("missing-committed");
        fs::remove_dir_all(&missing.0).unwrap();
        fake_generator(&fresh.0).unwrap();
        let differences = tree_differences(&fresh.0, &missing.0, "the generator", "the working tree").unwrap();
        assert_eq!(differences.len(), 2, "{differences:?}");
    }

    /// ExitCode is opaque to read, so the tests compare it against the code the command promises.
    fn code(exit: std::process::ExitCode) -> u8 {
        if exit == std::process::ExitCode::SUCCESS {
            0
        } else if exit == std::process::ExitCode::from(1) {
            1
        } else {
            2
        }
    }

    #[test]
    fn generate_into_clears_the_output_before_writing() {
        let scratch = Scratch::new("clear");
        scratch.write("left-over.txt", "from a previous run\n");
        fake_generator(&scratch.0).unwrap();
        assert!(scratch.0.join("left-over.txt").exists(), "fake_generator does not clear; generate_into does");
        let generator = Generator { name: "fake", output_dir: "gen/generated", generate: fake_generator };
        generate_into(&generator, &scratch.0).unwrap();
        assert!(!scratch.0.join("left-over.txt").exists(), "a file from an earlier run cannot survive into the comparison");
        assert!(scratch.0.join("first.txt").exists());
    }

    #[test]
    fn the_check_path_matches_and_reports_a_committed_tree() {
        let root = Scratch::new("check-ok");
        root.write("gen/generated/first.txt", format!("// {} by the test generator\none\n", crate::generated::MARKER));
        root.write("gen/generated/nested/second.txt", "two\n");
        let registry = vec![Generator { name: "fake", output_dir: "gen/generated", generate: fake_generator }];
        assert_eq!(code(check_against_registry(&root.0, &registry)), 0);
    }

    #[test]
    fn the_check_path_fails_on_a_hand_edit_and_removes_its_scratch() {
        let root = Scratch::new("check-bad");
        root.write("gen/generated/first.txt", format!("// {} by the test generator\nchanged by hand\n", crate::generated::MARKER));
        let registry = vec![Generator { name: "fake", output_dir: "gen/generated", generate: fake_generator }];
        let scratch = crate::scratch::create("generate-test").unwrap();
        assert_eq!(code(check_in(&root.0, &registry, &scratch)), 1);
        assert!(!scratch.exists(), "the scratch directory must not outlive the run");
        assert!(
            fs::read_to_string(root.0.join("gen/generated/first.txt")).unwrap().contains("changed by hand"),
            "the check must not touch the committed files"
        );
    }

    #[test]
    fn a_failing_generator_is_reported_and_leaves_nothing_behind() {
        fn failing(_out_dir: &Path) -> Result<(), String> {
            Err("the engine's registry could not be read".to_string())
        }
        let root = Scratch::new("failing");
        let registry = vec![Generator { name: "failing", output_dir: "gen/generated", generate: failing }];
        assert_eq!(code(check_against_registry(&root.0, &registry)), 1);
        assert!(!root.0.join("gen").exists(), "a failed generator must not write into the repository");
        assert_eq!(code(write_registry(&root.0, &registry)), 1);
        assert!(
            !root.0.join("gen").exists(),
            "the write path stages beside the target, yet a failed generator still leaves no folder of its own beneath the root"
        );
    }

    /// A run stopped at each gap of a replacement leaves the tracked folder whole on one side of the
    /// gap or the other — the old contents standing while the new wait whole beside them, the old
    /// standing beside the empty place while the new has not been moved in, the new standing while
    /// the old have not been discarded — never a folder that is neither, because every move of the
    /// swap is a rename. After each stop the next whole run answers for the state: whatever it found
    /// half-done it put right first, and the folder then stands with the new contents and nothing
    /// beside them.
    #[test]
    fn a_run_stopped_at_each_gap_of_a_replacement_leaves_the_folder_whole() {
        let registry = vec![Generator { name: "fake", output_dir: "gen/generated", generate: fake_generator }];
        let new_first = format!("// {} by the test generator\none\n", crate::generated::MARKER);
        let holds = |folder: &Path, first: &str, second: &str| {
            fs::read_to_string(folder.join("first.txt")).is_ok_and(|text| text == first)
                && fs::read_to_string(folder.join("nested/second.txt")).is_ok_and(|text| text == second)
        };
        for stop in [Swap::Staged, Swap::OldAside, Swap::NewInPlace] {
            let root = Scratch::new("swap-gap");
            root.write("gen/generated/first.txt", "the old one\n");
            root.write("gen/generated/nested/second.txt", "the old two\n");
            assert_eq!(code(write_registry_stopping_at(&root.0, &registry, Some(stop))), 0);
            let to = root.0.join("gen/generated");
            let new_beside = sibling_of(&to, SIBLING_NEW);
            let old_beside = sibling_of(&to, SIBLING_OLD);
            match stop {
                Swap::Staged => {
                    assert!(holds(&to, "the old one\n", "the old two\n"), "{stop:?}: the folder still holds its old contents whole");
                    let runs: Vec<PathBuf> = fs::read_dir(&new_beside).unwrap().map(|entry| entry.unwrap().path()).collect();
                    assert!(
                        matches!(runs.as_slice(), [run] if holds(run, &new_first, "two\n")),
                        "{stop:?}: the new contents stand whole beside them, in the run's own folder alone: {runs:?}"
                    );
                }
                Swap::OldAside => {
                    assert!(!to.exists(), "{stop:?}: the place stands empty");
                    assert!(holds(&old_beside, "the old one\n", "the old two\n"), "{stop:?}: the old contents stand whole beside the empty place");
                }
                Swap::NewInPlace => {
                    assert!(holds(&to, &new_first, "two\n"), "{stop:?}: the new contents stand in the folder");
                    assert!(holds(&old_beside, "the old one\n", "the old two\n"), "{stop:?}: the old are kept until the new stand");
                }
            }
            assert_eq!(
                code(write_registry_stopping_at(&root.0, &registry, None)),
                0,
                "{stop:?}: the next run, which puts any half-done swap right first, finishes the replacement"
            );
            assert!(holds(&to, &new_first, "two\n"), "{stop:?}: the folder then holds the new contents whole");
            assert!(!new_beside.exists() && !old_beside.exists(), "{stop:?}: a whole swap leaves nothing beside the folder");
        }
    }

    /// The state a stopped swap leaves — the old contents kept beside the empty place they held —
    /// goes back before anything else of the next run is written: here a run whose generator then
    /// fails had already put the folder back standing with its old contents when it answered.
    #[test]
    fn a_half_done_swap_goes_back_before_anything_else_a_run_writes() {
        fn failing(_out_dir: &Path) -> Result<(), String> {
            Err("the generator cannot stand here".to_string())
        }
        let root = Scratch::new("half-swap");
        root.write("gen/.replacing-old-generated/first.txt", "the old one\n");
        let registry = vec![Generator { name: "failing", output_dir: "gen/generated", generate: failing }];
        assert_eq!(code(write_registry(&root.0, &registry)), 1);
        assert_eq!(fs::read_to_string(root.0.join("gen/generated/first.txt")).unwrap(), "the old one\n", "the kept old contents went back where they belong");
        assert!(!sibling_of(&root.0.join("gen/generated"), SIBLING_OLD).exists(), "nothing stands beside the folder that went back");
    }

    /// A stop between the two renames leaves the folder absent with its old contents whole beside it,
    /// as the documentation says: `generate --check` reports the folder missing and repairs nothing,
    /// and only a write run puts the old contents back, before it writes anything.
    #[test]
    fn a_stop_between_the_renames_leaves_the_folder_absent_and_only_a_write_run_restores_it() {
        fn failing(_out_dir: &Path) -> Result<(), String> {
            Err("the generator cannot stand here".to_string())
        }
        let root = Scratch::new("old-aside");
        root.write("gen/generated/first.txt", "the old one\n");
        let registry = vec![Generator { name: "fake", output_dir: "gen/generated", generate: fake_generator }];
        assert_eq!(code(write_registry_stopping_at(&root.0, &registry, Some(Swap::OldAside))), 0);
        let to = root.0.join("gen/generated");
        let kept = sibling_of(&to, SIBLING_OLD);
        assert!(!to.exists() && kept.join("first.txt").is_file(), "the folder is absent and its old contents stand whole beside it");
        let scratch = crate::scratch::create("generate-test").unwrap();
        assert_eq!(code(check_in(&root.0, &registry, &scratch)), 1, "the check reports the missing folder");
        assert!(!to.exists() && kept.join("first.txt").is_file(), "the check repaired nothing");
        let failing = vec![Generator { name: "failing", output_dir: "gen/generated", generate: failing }];
        assert_eq!(code(write_registry(&root.0, &failing)), 1);
        assert_eq!(fs::read_to_string(to.join("first.txt")).unwrap(), "the old one\n", "a write run puts the old contents back before it writes");
    }

    /// How long a test waits for a run it is not racing.
    const TURN_PATIENCE: std::time::Duration = std::time::Duration::from_secs(60);

    /// What a second run tells the test: that it found the turn held, or that it ended.
    enum Second {
        Waiting,
        Done,
    }

    thread_local! {
        /// The first run's generator, on that run's own thread: it says which folder of the staging
        /// folder it stands in, then holds there until the test lets it go.
        static HOLD: std::cell::RefCell<Option<(std::sync::mpsc::Sender<PathBuf>, std::sync::mpsc::Receiver<()>)>> = const { std::cell::RefCell::new(None) };
    }

    fn holds_staging(out_dir: &Path) -> Result<(), String> {
        fs::write(out_dir.join("who"), "first").map_err(|error| error.to_string())?;
        let (arrived, release) = HOLD.with(|hold| hold.borrow_mut().take()).ok_or("not the first run's thread")?;
        arrived.send(out_dir.to_path_buf()).map_err(|error| error.to_string())?;
        release.recv_timeout(TURN_PATIENCE).map_err(|error| error.to_string())
    }

    fn writes_second(out_dir: &Path) -> Result<(), String> {
        fs::write(out_dir.join("who"), "second").map_err(|error| error.to_string())
    }

    /// While one run stands in its staging folder, a second write run in the same checkout finds the
    /// turn held and waits: it neither clears nor rewrites the staging folder, and it writes once the
    /// first has let go.
    #[test]
    fn a_second_write_run_in_one_checkout_waits_while_the_first_stands_in_the_staging_folder() {
        let root = Scratch::new("two-runs");
        let first = vec![Generator { name: "first", output_dir: "gen/generated", generate: holds_staging }];
        let second = vec![Generator { name: "second", output_dir: "gen/generated", generate: writes_second }];
        let (arrived, arrival) = std::sync::mpsc::channel();
        let (release, released) = std::sync::mpsc::channel();
        let path = root.0.clone();
        let first_run = std::thread::spawn(move || {
            HOLD.with(|hold| *hold.borrow_mut() = Some((arrived, released)));
            code(write_registry_in_turn(&path, &first, None, &|| {}))
        });
        let staging = arrival.recv_timeout(TURN_PATIENCE).expect("the first run never reached the staging folder");
        let (told, hears) = std::sync::mpsc::channel();
        let (path, told_waiting) = (root.0.clone(), told.clone());
        let second_run = std::thread::spawn(move || {
            let ran = code(write_registry_in_turn(&path, &second, None, &|| {
                let _ = told_waiting.send(Second::Waiting);
            }));
            let _ = told.send(Second::Done);
            ran
        });
        assert!(matches!(hears.recv_timeout(TURN_PATIENCE), Ok(Second::Waiting)), "the second run did not find the first holding the checkout's turn");
        assert_eq!(fs::read_to_string(staging.join("who")).unwrap(), "first", "the second run touched the staging folder the first stands in");
        release.send(()).unwrap();
        assert_eq!(first_run.join().unwrap(), 0);
        assert_eq!(second_run.join().unwrap(), 0);
        assert_eq!(fs::read_to_string(root.0.join("gen/generated/who")).unwrap(), "second", "the second run wrote once the first let go");
    }

    thread_local! {
        /// The first run's generator, on the test's own thread: where it hands the folder it writes
        /// into on to a writer of its own, which outlives the run.
        static HANDS: std::cell::RefCell<Option<std::sync::mpsc::Sender<PathBuf>>> = const { std::cell::RefCell::new(None) };
        /// The second run's generator, on the same thread: what it does in the middle of its own
        /// writing, which is to let that writer write and wait until it has.
        static MEANWHILE: std::cell::RefCell<Option<Box<dyn FnOnce() -> Result<(), String>>>> = const { std::cell::RefCell::new(None) };
    }

    fn hands_its_folder_on(out_dir: &Path) -> Result<(), String> {
        fs::write(out_dir.join("who"), "first").map_err(|error| error.to_string())?;
        let hand = HANDS.with(|hands| hands.borrow_mut().take()).ok_or("not the first run's thread")?;
        hand.send(out_dir.to_path_buf()).map_err(|error| error.to_string())
    }

    fn writes_while_the_first_runs_writer_writes(out_dir: &Path) -> Result<(), String> {
        fs::write(out_dir.join("who"), "second").map_err(|error| error.to_string())?;
        MEANWHILE.with(|meanwhile| meanwhile.borrow_mut().take()).ok_or("not the second run's thread")?()
    }

    /// A process a run starts is ended by its group's watchers only once the run has gone, so it can
    /// still write after the next run has taken the turn. Here the first run ends with its contents
    /// staged and nothing swapped, as a stop leaves it, while the writer it handed its folder to stands
    /// on, held, past any watcher's delay, until the middle of the second run's own writing; it then
    /// makes that folder again, as the codegen does, and writes there. What the second run publishes
    /// holds the second run's files alone; the writer did write, into its own run's folder, which the
    /// second run had already discarded unread; and the run after discards what it left there.
    #[test]
    fn a_writer_an_ended_run_left_cannot_reach_what_the_next_run_publishes() {
        let root = Scratch::new("left-writing");
        let to = root.0.join("gen/generated");
        let (hand, handed) = std::sync::mpsc::channel();
        HANDS.with(|hands| *hands.borrow_mut() = Some(hand));
        let first = vec![Generator { name: "first", output_dir: "gen/generated", generate: hands_its_folder_on }];
        assert_eq!(code(write_registry_in_turn(&root.0, &first, Some(Swap::Staged), &|| {})), 0);
        let folder: PathBuf = handed.recv_timeout(TURN_PATIENCE).expect("the first run never handed its folder on");
        let (let_write, write_now) = std::sync::mpsc::channel::<()>();
        let (wrote, written) = std::sync::mpsc::channel::<()>();
        let writes_into = folder.clone();
        let writer = std::thread::spawn(move || {
            write_now.recv_timeout(TURN_PATIENCE).expect("the second run never let the writer write");
            fs::create_dir_all(&writes_into).unwrap();
            fs::write(writes_into.join("who"), "the first run's writer").unwrap();
            fs::write(writes_into.join("left"), "the first run's writer").unwrap();
            wrote.send(()).unwrap();
        });
        let (saw, seen) = std::sync::mpsc::channel();
        let earlier = folder.clone();
        MEANWHILE.with(|meanwhile| {
            *meanwhile.borrow_mut() = Some(Box::new(move || {
                let _ = saw.send(earlier.exists());
                let_write.send(()).map_err(|error| error.to_string())?;
                written.recv_timeout(TURN_PATIENCE).map_err(|error| error.to_string())
            }))
        });
        let second = vec![Generator { name: "second", output_dir: "gen/generated", generate: writes_while_the_first_runs_writer_writes }];
        assert_eq!(code(write_registry_in_turn(&root.0, &second, None, &|| {})), 0);
        writer.join().unwrap();
        assert_eq!(
            collect_tree(&to).unwrap(),
            Tree::from([("who".to_string(), b"second".to_vec())]),
            "the first run's writer wrote into what the second run published"
        );
        assert_eq!(seen.recv_timeout(TURN_PATIENCE), Ok(false), "the folder the first run wrote into still stood while the second run wrote");
        assert_eq!(fs::read_to_string(folder.join("left")).unwrap(), "the first run's writer", "the writer wrote, into its own run's folder");
        let fake = vec![Generator { name: "fake", output_dir: "gen/generated", generate: fake_generator }];
        assert_eq!(code(write_registry(&root.0, &fake)), 0);
        assert!(!sibling_of(&to, SIBLING_NEW).exists(), "the next run discards what the writer left, and leaves nothing beside the folder");
    }

    /// The turn is taken before the half-done swap is put right, not after: a run that waits behind
    /// another has repaired nothing, since the other may be the very run whose swap stands half done.
    #[test]
    fn a_run_that_waits_for_the_turn_has_put_no_half_done_swap_right() {
        let root = Scratch::new("turn-before-repair");
        root.write("gen/.replacing-old-generated/first.txt", "the old one\n");
        let registry = vec![Generator { name: "fake", output_dir: "gen/generated", generate: fake_generator }];
        let turn = crate::filelock::hold(&root.0).unwrap();
        let (told, hears) = std::sync::mpsc::channel();
        let path = root.0.clone();
        let run = std::thread::spawn(move || {
            code(write_registry_in_turn(&path, &registry, None, &|| {
                let _ = told.send(());
            }))
        });
        hears.recv_timeout(TURN_PATIENCE).expect("the run did not find the turn held");
        assert!(!root.0.join("gen/generated").exists(), "the run put the swap right before it held the turn");
        drop(turn);
        assert_eq!(run.join().unwrap(), 0);
        assert!(root.0.join("gen/generated/first.txt").is_file());
    }

    #[test]
    fn an_output_directory_that_is_not_a_generated_one_is_refused() {
        let generator = |name: &'static str, output_dir: &'static str| Generator { name, output_dir, generate: fake_generator };
        assert!(registry_problems(&[generator("a", "ios/sdk/Sources/CraftBridgeFFI/Generated"), generator("b", "rust/x/src/generated")]).is_empty());
        for unsafe_output in ["", ".", "rust", "../generated", "rust/../generated", "/tmp/generated"] {
            assert!(!registry_problems(&[generator("a", unsafe_output)]).is_empty(), "{unsafe_output:?} must be refused");
        }
        let nested = registry_problems(&[generator("a", "x/generated"), generator("b", "x/generated/y/generated")]);
        assert!(nested.iter().any(|problem| problem.starts_with("b:")), "{nested:?}");
    }

    #[test]
    fn generators_may_each_own_a_package_folder_of_one_generated_source_folder() {
        let generator = |name: &'static str, output_dir: &'static str| Generator { name, output_dir, generate: fake_generator };
        let effects = "android/sdk/effects/src/generated/kotlin/io/github/christopherlinnett/craftbridge/effects";
        let ffi = "android/sdk/effects/src/generated/kotlin/io/github/christopherlinnett/craftbridge/ffi/effects";
        assert!(registry_problems(&[generator("facade", effects), generator("bindings", ffi)]).is_empty());
        let inside = registry_problems(&[
            generator("facade", effects),
            generator("bindings", "android/sdk/effects/src/generated/kotlin/io/github/christopherlinnett/craftbridge/effects/ffi"),
        ]);
        assert!(inside.iter().any(|problem| problem.starts_with("bindings:") && problem.contains("lies in facade's")), "{inside:?}");
        let outside = registry_problems(&[generator("facade", "android/sdk/effects/src/main/kotlin/effects")]);
        assert!(!outside.is_empty(), "a folder with no generated directory above it is refused: {outside:?}");
    }

    /// The real registry's own shape, as far as a reader of a generated docs file needs to trust it:
    /// the command reference is rendered from the surface file, so the generator that writes that file
    /// must run before the one that reads it, and the reference lives in the docs tree's generated
    /// folder, which no other generator writes into.
    #[test]
    fn the_command_reference_is_rendered_after_the_surface_it_reads() {
        let registry = generators();
        let place = |name: &str| registry.iter().position(|generator| generator.name == name);
        let (surface, reference) = (place("effects-api-surface"), place("docs-commands"));
        assert!(surface.is_some() && reference.is_some(), "both generators are in the registry");
        assert!(surface < reference, "the reference reads the file the surface generator writes");
        let docs = registry.iter().find(|generator| generator.name == "docs-commands").unwrap();
        assert_eq!(docs.output_dir, "docs/generated");
        assert!(registry_problems(&registry).is_empty(), "{:?}", registry_problems(&registry));
    }

    #[test]
    fn a_registry_with_two_names_alike_or_an_output_outside_the_trees_is_refused() {
        let generator = |name: &'static str, output_dir: &'static str| Generator { name, output_dir, generate: fake_generator };
        let twice = registry_problems(&[generator("a", "rust/x/generated"), generator("a", "rust/y/generated")]);
        assert!(twice.iter().any(|problem| problem == "a: a second generator of that name"), "{twice:?}");
        let shared = registry_problems(&[generator("a", "rust/x/generated"), generator("b", "rust/x/generated")]);
        assert_eq!(shared.len(), 1, "one output shared by two generators is reported once: {shared:?}");
        let plan = registry_problems(&[generator("a", "plan/generated")]);
        assert!(plan.iter().any(|problem| problem.contains("outside the trees")), "{plan:?}");
    }

    #[test]
    fn a_failing_write_leaves_the_committed_files_in_place() {
        fn failing(out_dir: &Path) -> Result<(), String> {
            fs::write(out_dir.join("half.txt"), "half\n").map_err(|error| error.to_string())?;
            Err("the engine's registry could not be read".to_string())
        }
        let root = Scratch::new("write-failing");
        root.write("conformance/generated/first.txt", "committed\n");
        let registry = vec![Generator { name: "failing", output_dir: "conformance/generated", generate: failing }];
        assert_eq!(code(write_registry(&root.0, &registry)), 1);
        assert_eq!(fs::read_to_string(root.0.join("conformance/generated/first.txt")).unwrap(), "committed\n");
        assert!(!root.0.join("conformance/generated/half.txt").exists());
        // A generator that succeeds replaces the directory with exactly what it wrote.
        let registry = vec![Generator { name: "fake", output_dir: "conformance/generated", generate: fake_generator }];
        assert_eq!(code(write_registry(&root.0, &registry)), 0);
        assert!(root.0.join("conformance/generated/nested/second.txt").exists() && !root.0.join("conformance/generated/half.txt").exists());
    }

    #[test]
    fn generated_files_git_does_not_track_fail_the_check() {
        let root = Scratch::new("check-untracked");
        let git = |args: &[&str]| crate::git::output(&root.0, args).unwrap();
        git(&["init", "-q"]);
        fake_generator(&root.0.join("conformance/generated")).unwrap();
        let registry = vec![Generator { name: "fake", output_dir: "conformance/generated", generate: fake_generator }];
        assert_eq!(uncommitted(&root.0, "conformance/generated").unwrap(), ["conformance/generated/first.txt", "conformance/generated/nested/second.txt"]);
        assert_eq!(code(check_against_registry(&root.0, &registry)), 1, "the files match but no commit holds them");
        // An ignored file is no more committed than an untracked one.
        root.write(".gitignore", "conformance/generated/\n");
        assert_eq!(uncommitted(&root.0, "conformance/generated").unwrap().len(), 2);
        fs::remove_file(root.0.join(".gitignore")).unwrap();
        git(&["add", "conformance"]);
        assert!(uncommitted(&root.0, "conformance/generated").unwrap().is_empty());
        assert_eq!(code(check_against_registry(&root.0, &registry)), 0);
        // Finder's file in a tracked output is no difference and nothing git should hold.
        root.write("conformance/generated/.DS_Store", [0u8, 1]);
        root.write("conformance/generated/nested/.DS_Store", [0u8, 1]);
        assert!(uncommitted(&root.0, "conformance/generated").unwrap().is_empty());
        assert_eq!(code(check_against_registry(&root.0, &registry)), 0);
    }

    #[test]
    fn a_git_that_cannot_answer_in_a_checkout_fails_the_check() {
        let root = Scratch::new("check-git-broken");
        root.write(".git", "not a gitdir line\n");
        fake_generator(&root.0.join("conformance/generated")).unwrap();
        assert!(uncommitted(&root.0, "conformance/generated").is_err(), "a checkout whose git fails is not a tree with nothing untracked");
        let registry = vec![Generator { name: "fake", output_dir: "conformance/generated", generate: fake_generator }];
        assert_eq!(code(check_against_registry(&root.0, &registry)), 1);
        // A scratch tree with no `.git` at all has no commit to compare with.
        let scratch = Scratch::new("check-no-git");
        fake_generator(&scratch.0.join("conformance/generated")).unwrap();
        assert!(uncommitted(&scratch.0, "conformance/generated").unwrap().is_empty());
    }

    #[test]
    fn the_registry_is_safe_to_run_and_holds_the_effects_surface_its_facades_and_version_constants() {
        let registry = generators();
        assert!(registry_problems(&registry).is_empty(), "{:?}", registry_problems(&registry));
        assert!(registry.iter().any(|generator| generator.name == "effects-api-surface" && generator.output_dir.ends_with("/generated")));
        assert!(registry.iter().any(|generator| generator.name == "effects-swift-facade" && generator.output_dir.ends_with("/CraftBridgeEffects/Generated")));
        assert!(registry.iter().any(|generator| generator.name == "effects-kotlin-facade" && generator.output_dir.ends_with("/craftbridge/effects")));
        assert!(registry.iter().any(|generator| generator.name == "effects-version" && generator.output_dir == crate::effects_api::VERSION_OUTPUT_DIR));
        assert!(registry.iter().any(|generator| generator.name == "swift-bindings" && generator.output_dir == crate::swift_bindings::OUTPUT_DIR));
        assert!(registry.iter().any(|generator| generator.name == "kotlin-bindings-core" && generator.output_dir == crate::kotlin_bindings::CORE_OUTPUT_DIR));
        assert!(
            registry.iter().any(|generator| generator.name == "kotlin-bindings-effects" && generator.output_dir == crate::kotlin_bindings::EFFECTS_OUTPUT_DIR)
        );
        // The surface the device smoke checks call is written from the library's metadata, into the
        // corpus's folder, which is where the instrumented checks already find their assets.
        assert!(registry.iter().any(|generator| generator.name == "boundary-surface" && generator.output_dir == crate::boundary_surface::OUTPUT_DIR));
        // The bindings' folders sit beside the facade's, never in it: each generator replaces its own folder whole.
        assert!(!crate::kotlin_bindings::EFFECTS_OUTPUT_DIR.starts_with(crate::effects_api::KOTLIN_OUTPUT_DIR));
    }
}
