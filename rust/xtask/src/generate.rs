//! Rule 6 — `cargo xtask generate`: the only thing allowed to write a generated file.
//!
//! A generated file is committed and never edited by hand, so the generator that writes it has to be the
//! only writer, and the gate has to prove nobody hand-edited one. Both come from one registry: each
//! generator names the output directory it owns and writes its files there. `generate` runs every
//! generator into a folder of its own and, only once every one has succeeded, puts them all in place of
//! their real directories through the one swap of `crate::swap`. So a run that fails, at a generator
//! wherever it stands in the registry or at an output that cannot go in, leaves every output as it was.
//! One stopped among the swap's moves may leave some outputs new and some old, each whole, as that module
//! says, and running it again writes them all. `generate --check` runs them into a scratch copy and compares
//! it byte for byte with the working tree, so a hand edit or a generator that depends on the date fails
//! the gate with the file named, and asks git whether every file there is tracked, because a comparison
//! with the working tree alone would pass files that were never added or that a `.gitignore` hides.
//! An output in a crate's source is the one that goes in ahead of the others, as soon as it is made
//! ([`Generator::in_crate_source`]): the generators after it build that crate from the checkout, which need
//! not hold it yet. It comes out again when the run fails, and no `--check` puts it there.
//! Either run ends at the first generator that returns an error and names the ones that did not run:
//! generators run in the registry's order, a later one reads what an earlier one writes (the command
//! reference reads the surface), and the ones that build the codegen crate fail again for a cause they
//! share, so running them would only repeat that error. Files that merely differ end no `--check` run, so
//! one run names every difference.
//!
//! Every generator registers itself in [`generators`], in the change that adds it, so the gate regenerates
//! and compares its files from that change on.

use std::collections::BTreeSet;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::ExitCode;

/// A generator's work: write its files into `out_dir`, a staged folder or a scratch copy of the output
/// directory, reading any other generator's output where this run wrote it ([`Written`]).
pub(crate) type GenerateFn = fn(&Path, &Written) -> Result<(), String>;

/// Where this run has written each output so far, by its path from the root, and whether the run may keep an
/// output as the tree holds it ([`Keeping`]). A generator that reads another's output reads it here, where this
/// run wrote it, never the copy the tree held before: no output but one in a crate's source is in place until
/// every generator has succeeded ([`write_registry`]), so the tree's copy may be of another revision.
#[derive(Default)]
pub(crate) struct Written(Vec<(&'static str, PathBuf)>, Keeping);

/// Whether a run may keep, as the tree holds it, an output its generator cannot make on this machine.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum Keeping {
    /// A regeneration of the revision the tree holds may: what it keeps is that revision's own output.
    #[default]
    Allowed,
    /// A pin move's may not: its outputs are read as what the new revision says, and an output kept from the
    /// revision before says nothing of the new one.
    Refused,
}

impl Written {
    /// A run that has written nothing yet and keeps outputs as `keeping` says.
    pub(crate) fn new(keeping: Keeping) -> Self {
        Written(Vec::new(), keeping)
    }

    /// Whether this run may keep an output as the tree holds it.
    pub(crate) fn keeping(&self) -> Keeping {
        self.1
    }

    /// Where this run wrote the output `output_dir`, whose generator the registry runs before the caller.
    pub(crate) fn output(&self, output_dir: &str) -> Result<&Path, String> {
        self.0
            .iter()
            .find(|(written, _)| *written == output_dir)
            .map(|(_, at)| at.as_path())
            .ok_or_else(|| format!("this run has not written `{output_dir}`: its generator failed, or runs after the one that reads it"))
    }
}

/// One entry of the registry.
pub(crate) struct Generator {
    /// Named how a message would say it, e.g. `effects-api`.
    pub(crate) name: &'static str,
    /// The directory this generator owns, relative to the repository root.
    pub(crate) output_dir: &'static str,
    pub(crate) generate: GenerateFn,
}

impl Generator {
    /// Whether cargo compiles this output from the checkout, as it does what lies in the `src` of a crate: no
    /// generator that builds that crate, or one that links it, can run in a checkout that lacks the output.
    fn in_crate_source(&self) -> bool {
        let mut folders = self.output_dir.split('/');
        folders.next() == Some("rust") && folders.any(|folder| folder == "src")
    }
}

/// The registry. Add a generator here when its files start being generated, after each one whose output it
/// reads. The order decides that and which generators a failure keeps from running, never which outputs a
/// failed write changes: none, or every one where it fails only once they all stand ([`write_registry`]).
/// One that writes in a crate's source stands before every other, since the others may build that crate.
pub(crate) fn generators() -> Vec<Generator> {
    vec![
        Generator {
            name: crate::effects_api::VERSION_GENERATOR,
            output_dir: crate::effects_api::VERSION_OUTPUT_DIR,
            generate: crate::effects_api::generate_version,
        },
        Generator { name: "effects-pin-figures", output_dir: crate::effects_api::FIGURES_OUTPUT_DIR, generate: crate::effects_api::generate_figures },
        Generator { name: "effects-read-replies", output_dir: crate::effects_api::REPLIES_OUTPUT_DIR, generate: crate::effects_api::generate_replies },
        Generator { name: "effects-api-surface", output_dir: crate::effects_api::OUTPUT_DIR, generate: crate::effects_api::generate },
        Generator { name: "effects-swift-facade", output_dir: crate::effects_api::SWIFT_OUTPUT_DIR, generate: crate::effects_api::generate_swift },
        Generator { name: "effects-kotlin-facade", output_dir: crate::effects_api::KOTLIN_OUTPUT_DIR, generate: crate::effects_api::generate_kotlin },
        Generator { name: "docs-commands", output_dir: crate::effects_api::DOCS_OUTPUT_DIR, generate: crate::effects_api::generate_docs },
        Generator {
            name: "effects-corpus-references",
            output_dir: crate::effects_api::REFERENCES_OUTPUT_DIR,
            generate: crate::effects_api::generate_corpus_references,
        },
        Generator { name: "swift-bindings", output_dir: crate::swift_bindings::OUTPUT_DIR, generate: crate::swift_bindings::generate },
        Generator { name: "kotlin-bindings-core", output_dir: crate::kotlin_bindings::CORE_OUTPUT_DIR, generate: crate::kotlin_bindings::generate_core },
        Generator {
            name: "kotlin-bindings-effects",
            output_dir: crate::kotlin_bindings::EFFECTS_OUTPUT_DIR,
            generate: crate::kotlin_bindings::generate_effects,
        },
        Generator { name: "boundary-surface", output_dir: crate::boundary_surface::OUTPUT_DIR, generate: crate::boundary_surface::generate },
        Generator { name: crate::corpus_fixtures::GENERATOR, output_dir: crate::corpus_fixtures::OUTPUT_DIR, generate: crate::corpus_fixtures::generate },
    ]
}

/// Run `cargo xtask generate`, with or without `--check`.
pub(crate) fn run(root: &Path, check: bool) -> ExitCode {
    if check {
        return registered().map_or(ExitCode::from(1), |registry| check_against_registry(root, &registry, &failing));
    }
    match crate::swap::Turn::take(root, &say) {
        Ok(turn) => write_under(&turn, Keeping::Allowed),
        Err(error) => {
            failing(&error);
            ExitCode::from(1)
        }
    }
}

/// Write every generator's folder under `turn`, the checkout's turn its caller holds: an update holds its
/// own from before it reads the tree until its last stage has answered, and a second take of the turn in one
/// process would only add a second turn to the one it holds. `keeping` says whether a generator may keep its
/// output as the tree holds it where this machine cannot make it.
pub(crate) fn write_under(turn: &crate::swap::Turn, keeping: Keeping) -> ExitCode {
    registered().map_or(ExitCode::from(1), |registry| write_registry(turn, &registry, keeping, &say))
}

/// What a run says, a line at a time, answering a line it cannot write.
fn say(line: &str) -> Result<(), String> {
    crate::say("generate", line)
}

/// A line of a run that has failed: the exit code says so, so a line that cannot be written loses only
/// itself.
fn failing(line: &str) {
    let _ = say(line);
}

/// The registry, when nothing makes it unsafe to run: otherwise each of its problems is said, and none.
fn registered() -> Option<Vec<Generator>> {
    let registry = generators();
    let problems = registry_problems(&registry);
    for problem in &problems {
        failing(problem);
    }
    problems.is_empty().then_some(registry)
}

/// Say, after the line of the generator that ended the run, each generator of `later` that did not run,
/// in the registry's order, when any did not.
fn not_run(failed: &Generator, later: &[Generator], say: &dyn Fn(&str)) {
    if !later.is_empty() {
        let names: Vec<&str> = later.iter().map(|generator| generator.name).collect();
        say(&format!("not run, since {} failed: {}", failed.name, names.join(", ")));
    }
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

/// What a run that ends at a generator says once every output stands as it was.
const NOTHING_PUBLISHED: &str = "no output was changed: a run's outputs stay in place only once every generator has succeeded";

/// What a check that found an output differing says last, whichever difference it is.
const MENDED_BY: &str = "run `cargo xtask generate`, which writes every output anew";

/// Write every generator into the directory it owns, saying each line through `say`: each into a staged
/// folder first, and only once every one has succeeded, all of them in place of their committed directories by
/// one publish (`crate::swap`). A generator that fails, or an output that cannot go in, leaves every output as
/// it was, the ones that succeeded included, since the outputs are generated from one revision of the engine
/// and the plugin, and some new ones would otherwise stand beside others' old ones. A generator that fails ends
/// the run, which names the generators that did not run. The lines naming the outputs are said once all of them
/// stand, so one that cannot be said fails the run with every output new: an update regenerating under its turn
/// then puts its tree back rather than carry on unheard. `turn`, the checkout's turn (`crate::swap`), is held
/// from before anything is staged until the last output is in place.
/// An output in a crate's source goes in ahead of the others by that same publish, as soon as it is made
/// ([`Generator::in_crate_source`]).
fn write_registry(turn: &crate::swap::Turn, registry: &[Generator], keeping: Keeping, say: &dyn Fn(&str) -> Result<(), String>) -> ExitCode {
    let failure = |line: &str| {
        let _ = say(line);
    };
    // Cargo builds from what the generators write, and judges a build fresh by its sources' times, so each
    // output goes in with the present as its time.
    let mut publish = turn.publishing(crate::swap::Times::Now);
    let (mut staged, mut written) = (Vec::new(), Written::new(keeping));
    let mut rest = registry;
    while let Some((generator, later)) = rest.split_first() {
        rest = later;
        let made = turn.stage(Path::new(generator.output_dir)).and_then(|entry| {
            let tree = entry.tree();
            generate_into(generator, &tree, &written)?;
            if generator.in_crate_source() {
                return publish.put(vec![entry]).map(|()| turn.root().join(generator.output_dir));
            }
            staged.push(entry);
            Ok(tree)
        });
        match made {
            Ok(at) => written.0.push((generator.output_dir, at)),
            Err(error) => {
                // Each staged entry goes as it is dropped.
                failure(&format!("{}: {error}", generator.name));
                not_run(generator, later, &failure);
                failure(&publish.undo().err().unwrap_or_else(|| NOTHING_PUBLISHED.to_string()));
                return ExitCode::from(1);
            }
        }
    }
    if let Err(error) = publish.end(staged) {
        failure(&error);
        return ExitCode::from(1);
    }
    for generator in registry {
        if let Err(error) = say(&format!("{} wrote {}", generator.name, generator.output_dir)) {
            failure(&format!("{}: {error}", generator.name));
            return ExitCode::from(1);
        }
    }
    ExitCode::SUCCESS
}

/// Regenerate everything into a scratch directory and compare it with what is committed.
fn check_against_registry(root: &Path, registry: &[Generator], say: &dyn Fn(&str)) -> ExitCode {
    match crate::scratch::create("generate") {
        Ok(scratch) => check_in(root, registry, &scratch, say),
        Err(error) => {
            say(&error);
            ExitCode::from(1)
        }
    }
}

/// The comparison, regenerating into `scratch`, which it removes whatever happens, so a run that fails
/// leaves nothing behind, and saying each line through `say`. Given the directory rather than making it, so
/// a test can watch that one directory go instead of counting a temporary folder that other runs write to as
/// well. A generator that returns an error ends the comparison; one whose files merely differ does not. The
/// last line of a check that found a difference names the command that mends it.
fn check_in(root: &Path, registry: &[Generator], scratch: &Path, say: &dyn Fn(&str)) -> ExitCode {
    let (mut failed, mut differs, mut written) = (false, false, Written::default());
    let mut rest = registry;
    while let Some((generator, later)) = rest.split_first() {
        rest = later;
        let out_dir = scratch.join(generator.output_dir);
        let committed = root.join(generator.output_dir);
        let made = generate_into(generator, &out_dir, &written);
        // Only a generator that succeeded wrote an output a later one may read: a failed one may have left
        // part of it, which a reader would take for the whole.
        if made.is_ok() {
            written.0.push((generator.output_dir, out_dir.clone()));
        }
        match made {
            Err(error) => {
                failed = true;
                say(&format!("{}: {error}", generator.name));
                not_run(generator, later, say);
                break;
            }
            Ok(()) => match tree_differences(&out_dir, &committed, "the generator", "the working tree") {
                Ok(differences) if differences.is_empty() => {}
                Ok(differences) => {
                    (failed, differs) = (true, true);
                    say(&format!("{} ({}) is not what the committed files say it should be", generator.name, generator.output_dir));
                    for difference in differences {
                        say(&format!("{}/{difference}", generator.output_dir.trim_end_matches('/')));
                    }
                }
                Err(error) => {
                    failed = true;
                    say(&format!("{}: {error}", generator.name));
                }
            },
        }
        match uncommitted(root, generator.output_dir) {
            Ok(files) => {
                for file in files {
                    failed = true;
                    say(&format!("{file}: git does not track it, so no commit holds the file the gate compared"));
                }
            }
            Err(error) => {
                failed = true;
                say(&format!("{}: cannot ask git which files it tracks: {error}", generator.output_dir));
            }
        }
    }
    if differs {
        say(MENDED_BY);
    }
    if let Err(error) = fs::remove_dir_all(scratch) {
        say(&format!("could not remove {}: {error}", scratch.display()));
        failed = true;
    }
    if failed { ExitCode::from(1) } else { ExitCode::SUCCESS }
}

/// The files under `output_dir` git does not track, ignored ones included (`git ls-files --others` applies
/// no ignore rules unless asked to), as paths from the root, bar the names no rule counts: Finder's
/// `.DS_Store`, which the comparison skips too. Outside a git checkout there is no commit to compare with,
/// so there is nothing to report; inside one, a git that cannot answer is an error, never an empty answer,
/// or the check would pass files nobody looked at.
pub(crate) fn uncommitted(root: &Path, output_dir: &str) -> Result<Vec<String>, String> {
    untracked(root, &[output_dir], &[])
}

/// The files under `folders` that `git ls-files --others` with `options` lists, bar the names no rule
/// counts, as [`uncommitted`] says.
fn untracked(root: &Path, folders: &[&str], options: &[&str]) -> Result<Vec<String>, String> {
    if !crate::git::is_checkout(root) {
        return Ok(Vec::new());
    }
    let args: Vec<&str> = ["ls-files", "-z", "--others"].iter().chain(options).chain(&["--"]).chain(folders).copied().collect();
    let files = crate::git::listed(root, &args)?;
    Ok(files.into_iter().filter(|file| !file.rsplit('/').next().is_some_and(|name| crate::layout::IGNORED_NAMES.contains(&name))).collect())
}

/// Each file of a generator's folder git neither tracks nor ignores, which an update marks for git ([`mark`])
/// once its regeneration has put every folder in place, when each such file is one a generator writes at the
/// new revision, and the change that takes the update commits it.
pub(crate) fn unmarked(root: &Path) -> Result<Vec<String>, String> {
    let folders: Vec<&str> = generators().iter().map(|generator| generator.output_dir).collect();
    untracked(root, &folders, &["--exclude-standard"])
}

/// Mark `files` for git, as `git add --intent-to-add` does, so the check reads them as tracked. The check
/// itself reads as before: it fails on a file git ignores, which [`unmarked`] leaves out, on a file no
/// generator writes, and on one that differs, and hosted CI's checkout holds no untracked file at all.
pub(crate) fn mark(root: &Path, files: &[String]) -> Result<(), String> {
    if files.is_empty() {
        return Ok(());
    }
    let args: Vec<&str> = ["add", "--intent-to-add", "--"].into_iter().chain(files.iter().map(String::as_str)).collect();
    crate::git::output(root, &args).map(drop)
}

/// A generator's own output, so a generator that left a file from a previous run in place cannot hide it
/// from the comparison.
fn generate_into(generator: &Generator, out_dir: &Path, written: &Written) -> Result<(), String> {
    if out_dir.exists() {
        fs::remove_dir_all(out_dir).map_err(|error| format!("could not clear {}: {error}", out_dir.display()))?;
    }
    fs::create_dir_all(out_dir).map_err(|error| format!("could not create {}: {error}", out_dir.display()))?;
    (generator.generate)(out_dir, written)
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
pub(crate) fn fake_generator(out_dir: &Path, _written: &Written) -> Result<(), String> {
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
        fake_generator(&fresh.0, &Written::default()).unwrap();
        fake_generator(&committed.0, &Written::default()).unwrap();
        assert!(tree_differences(&fresh.0, &committed.0, "the generator", "the working tree").unwrap().is_empty());
    }

    #[test]
    fn a_changed_file_is_listed() {
        let fresh = Scratch::new("changed-fresh");
        let committed = Scratch::new("changed-committed");
        fake_generator(&fresh.0, &Written::default()).unwrap();
        fake_generator(&committed.0, &Written::default()).unwrap();
        committed.write("nested/second.txt", "two, edited by hand\n");
        let differences = tree_differences(&fresh.0, &committed.0, "the generator", "the working tree").unwrap();
        assert_eq!(differences, vec!["nested/second.txt: changed"]);
    }

    #[test]
    fn an_added_and_a_removed_file_are_both_listed() {
        let fresh = Scratch::new("added-fresh");
        let committed = Scratch::new("added-committed");
        fake_generator(&fresh.0, &Written::default()).unwrap();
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
        fake_generator(&fresh.0, &Written::default()).unwrap();
        fs::remove_dir_all(fresh.0.join("nested")).unwrap();
        fake_generator(&committed.0, &Written::default()).unwrap();
        let differences = tree_differences(&fresh.0, &committed.0, "the generator", "the working tree").unwrap();
        assert_eq!(differences, vec!["nested/second.txt: in the working tree, but not written by the generator"]);
    }

    #[test]
    fn a_finder_file_in_the_committed_tree_is_no_difference() {
        let fresh = Scratch::new("finder-fresh");
        let committed = Scratch::new("finder-committed");
        fake_generator(&fresh.0, &Written::default()).unwrap();
        fake_generator(&committed.0, &Written::default()).unwrap();
        committed.write("nested/.DS_Store", [0u8, 1]);
        assert!(tree_differences(&fresh.0, &committed.0, "the generator", "the working tree").unwrap().is_empty());
    }

    #[test]
    fn a_missing_output_directory_counts_as_everything_added() {
        let fresh = Scratch::new("missing-fresh");
        let missing = Scratch::new("missing-committed");
        fs::remove_dir_all(&missing.0).unwrap();
        fake_generator(&fresh.0, &Written::default()).unwrap();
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

    /// Says nothing: for the tests that read only a run's exit code and files.
    fn quiet(_: &str) {}

    /// A write of `registry` in `root` under a turn of its own, as `run` takes one.
    fn write_in_a_turn(root: &Path, registry: &[Generator], say: &dyn Fn(&str)) -> ExitCode {
        let heard = |line: &str| {
            say(line);
            Ok(())
        };
        write_registry(&crate::swap::Turn::take(root, &|_| Ok(())).unwrap(), registry, Keeping::Allowed, &heard)
    }

    /// Every line a run says, in order.
    #[derive(Default)]
    struct Said(std::cell::RefCell<Vec<String>>);

    impl Said {
        fn line(&self, line: &str) {
            self.0.borrow_mut().push(line.to_string());
        }
        fn lines(&self) -> Vec<String> {
            self.0.borrow().clone()
        }
    }

    /// A line the write cannot say ends it, and it exits 1, so an update regenerating puts its tree back. The
    /// lines come once every output stands, so all of them do, never the first alone.
    #[test]
    fn a_line_the_write_cannot_say_ends_it() {
        let root = Scratch::new("write-unsaid");
        let tried = Said::default();
        let refusing = |line: &str| {
            tried.line(line);
            Err("stdout is gone".to_string())
        };
        assert_eq!(code(write_registry(&crate::swap::Turn::take(&root.0, &|_| Ok(())).unwrap(), &three(fake_generator), Keeping::Allowed, &refusing)), 1);
        assert_eq!(tried.lines(), ["first wrote gen/first/generated", "first: stdout is gone"]);
        for output in ["first/generated/first.txt", "second/generated/first.txt", "third/generated/third.txt"] {
            assert!(root.0.join("gen").join(output).exists(), "{output}");
        }
    }

    /// A generator that writes `old.txt` with the time of the epoch, as a file written long before its publish.
    fn writes_long_ago(out_dir: &Path, _written: &Written) -> Result<(), String> {
        let file = out_dir.join("old.txt");
        fs::write(&file, "old\n").map_err(|error| error.to_string())?;
        fs::File::open(&file).and_then(|opened| opened.set_modified(std::time::SystemTime::UNIX_EPOCH)).map_err(|error| error.to_string())
    }

    /// What a write puts in place goes in with the time of its publish, however long before it was written, so
    /// no build Cargo made from the old output while the write ran reads as newer than the new one.
    #[test]
    fn a_written_output_goes_in_with_the_time_of_its_publish() {
        let root = Scratch::new("write-stamped");
        let started = std::time::SystemTime::now();
        assert_eq!(code(write_in_a_turn(&root.0, &three(writes_long_ago), &quiet)), 0);
        let published = fs::metadata(root.0.join("gen/second/generated/old.txt")).unwrap().modified().unwrap();
        assert!(published >= started, "the output went in with the time it was written with, {published:?}, before the run began at {started:?}");
    }

    /// A generator that can make its file only by keeping the tree's copy, which it may only where its run allows.
    fn keeps_where_allowed(out_dir: &Path, written: &Written) -> Result<(), String> {
        match written.keeping() {
            Keeping::Allowed => fake_generator(out_dir, written),
            Keeping::Refused => Err("this run keeps nothing as the tree holds it".to_string()),
        }
    }

    /// The run's word on keeping an output reaches every generator: a run that refuses kept outputs, as a pin move
    /// makes, ends at the generator that could only keep its output and puts nothing in place, naming it; a run
    /// that allows them, as a plain regeneration makes, writes every output.
    #[test]
    fn a_run_that_refuses_kept_outputs_says_so_to_each_generator() {
        let root = Scratch::new("write-keeping");
        let said = Said::default();
        let heard = |line: &str| {
            said.line(line);
            Ok(())
        };
        let turn = || crate::swap::Turn::take(&root.0, &|_| Ok(())).unwrap();
        assert_eq!(code(write_registry(&turn(), &three(keeps_where_allowed), Keeping::Refused, &heard)), 1);
        assert_eq!(said.lines(), ["second: this run keeps nothing as the tree holds it", "not run, since second failed: third", NOTHING_PUBLISHED]);
        assert!(!root.0.join("gen").exists(), "nothing was put in place");
        assert_eq!(code(write_registry(&turn(), &three(keeps_where_allowed), Keeping::Allowed, &heard)), 0);
        assert!(root.0.join("gen/second/generated/first.txt").exists() && root.0.join("gen/third/generated/third.txt").exists());
    }

    /// A generator that fails as one whose crate does not build at a new revision does.
    fn not_building(_out_dir: &Path, _written: &Written) -> Result<(), String> {
        Err("the codegen crate does not build".to_string())
    }

    /// A generator that writes the one file `third.txt`.
    fn writes_third(out_dir: &Path, _written: &Written) -> Result<(), String> {
        fs::write(out_dir.join("third.txt"), "third\n").map_err(|error| error.to_string())
    }

    /// Three generators, the second of them `second`.
    fn three(second: GenerateFn) -> Vec<Generator> {
        vec![
            Generator { name: "first", output_dir: "gen/first/generated", generate: fake_generator },
            Generator { name: "second", output_dir: "gen/second/generated", generate: second },
            Generator { name: "third", output_dir: "gen/third/generated", generate: writes_third },
        ]
    }

    /// The first generator that fails ends a write: nothing is put in place, the output of the one before it
    /// included, the third never runs, and the run names it and exits 1.
    #[test]
    fn a_failing_generator_ends_the_write_and_names_the_ones_not_run() {
        let root = Scratch::new("write-stops");
        for folder in ["second", "third"] {
            root.write(&format!("gen/{folder}/generated/committed.txt"), "committed\n");
        }
        let said = Said::default();
        assert_eq!(code(write_in_a_turn(&root.0, &three(not_building), &|line| said.line(line))), 1);
        assert_eq!(said.lines(), ["second: the codegen crate does not build", "not run, since second failed: third", NOTHING_PUBLISHED]);
        assert!(!root.0.join("gen/first/generated").exists(), "the generator before the failure put nothing in place");
        for folder in ["second", "third"] {
            assert_eq!(fs::read_to_string(root.0.join(format!("gen/{folder}/generated/committed.txt"))).unwrap(), "committed\n", "{folder}");
        }
        assert!(!root.0.join("gen/third/generated/third.txt").exists(), "the third never ran");
    }

    /// The same registry under `--check`: the failing generator ends the comparison and the third is named
    /// as not run. With a second generator that only writes other files than the committed ones instead,
    /// all three run and the run names both differences.
    #[test]
    fn a_failing_generator_ends_the_check_and_one_that_differs_does_not() {
        let root = Scratch::new("check-stops");
        fake_generator(&root.0.join("gen/first/generated"), &Written::default()).unwrap();
        for folder in ["second", "third"] {
            root.write(&format!("gen/{folder}/generated/third.txt"), "committed\n");
        }
        let said = Said::default();
        assert_eq!(code(check_against_registry(&root.0, &three(not_building), &|line| said.line(line))), 1);
        assert_eq!(said.lines(), ["second: the codegen crate does not build", "not run, since second failed: third"]);
        let said = Said::default();
        assert_eq!(code(check_against_registry(&root.0, &three(writes_third), &|line| said.line(line))), 1);
        assert_eq!(
            said.lines(),
            [
                "second (gen/second/generated) is not what the committed files say it should be",
                "gen/second/generated/third.txt: changed",
                "third (gen/third/generated) is not what the committed files say it should be",
                "gen/third/generated/third.txt: changed",
                MENDED_BY,
            ]
        );
    }

    /// A run in which no generator fails says and answers what it did before: each folder written, in
    /// order, and exit 0; and a check of the tree that holds what they write says nothing and passes.
    #[test]
    fn a_run_with_no_failure_names_each_folder_and_passes() {
        let root = Scratch::new("no-failure");
        let registry = three(fake_generator);
        let said = Said::default();
        assert_eq!(code(write_in_a_turn(&root.0, &registry, &|line| said.line(line))), 0);
        assert_eq!(said.lines(), ["first wrote gen/first/generated", "second wrote gen/second/generated", "third wrote gen/third/generated"]);
        let said = Said::default();
        assert_eq!(code(check_against_registry(&root.0, &registry, &|line| said.line(line))), 0);
        assert_eq!(said.lines(), Vec::<String>::new());
    }

    #[test]
    fn generate_into_clears_the_output_before_writing() {
        let scratch = Scratch::new("clear");
        scratch.write("left-over.txt", "from a previous run\n");
        fake_generator(&scratch.0, &Written::default()).unwrap();
        assert!(scratch.0.join("left-over.txt").exists(), "fake_generator does not clear; generate_into does");
        let generator = Generator { name: "fake", output_dir: "gen/generated", generate: fake_generator };
        generate_into(&generator, &scratch.0, &Written::default()).unwrap();
        assert!(!scratch.0.join("left-over.txt").exists(), "a file from an earlier run cannot survive into the comparison");
        assert!(scratch.0.join("first.txt").exists());
    }

    #[test]
    fn the_check_path_matches_and_reports_a_committed_tree() {
        let root = Scratch::new("check-ok");
        root.write("gen/generated/first.txt", format!("// {} by the test generator\none\n", crate::generated::MARKER));
        root.write("gen/generated/nested/second.txt", "two\n");
        let registry = vec![Generator { name: "fake", output_dir: "gen/generated", generate: fake_generator }];
        assert_eq!(code(check_against_registry(&root.0, &registry, &quiet)), 0);
    }

    #[test]
    fn the_check_path_fails_on_a_hand_edit_and_removes_its_scratch() {
        let root = Scratch::new("check-bad");
        root.write("gen/generated/first.txt", format!("// {} by the test generator\nchanged by hand\n", crate::generated::MARKER));
        let registry = vec![Generator { name: "fake", output_dir: "gen/generated", generate: fake_generator }];
        let scratch = crate::scratch::create("generate-test").unwrap();
        assert_eq!(code(check_in(&root.0, &registry, &scratch, &quiet)), 1);
        assert!(!scratch.exists(), "the scratch directory must not outlive the run");
        assert!(
            fs::read_to_string(root.0.join("gen/generated/first.txt")).unwrap().contains("changed by hand"),
            "the check must not touch the committed files"
        );
    }

    #[test]
    fn a_failing_generator_is_reported_and_leaves_nothing_behind() {
        fn failing(_out_dir: &Path, _written: &Written) -> Result<(), String> {
            Err("the engine's registry could not be read".to_string())
        }
        let root = Scratch::new("failing");
        let registry = vec![Generator { name: "failing", output_dir: "gen/generated", generate: failing }];
        assert_eq!(code(check_against_registry(&root.0, &registry, &quiet)), 1);
        assert!(!root.0.join("gen").exists(), "a failed generator must not write into the repository");
        assert_eq!(code(write_in_a_turn(&root.0, &registry, &quiet)), 1);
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

    /// The real registry's own shape, as far as a reader of a generated docs file or facade needs to trust
    /// it: the command reference and both facades are made from the surface file, the surface carries the
    /// read replies' descriptions from theirs, and the run of the corpus that describes them reads the pin's
    /// figures, so the generator that writes a file must run before each that
    /// reads it, and the reference lives in the docs tree's generated folder, which no other generator writes
    /// into. Each output in a crate's source, the plugin's pin constant among them, is written before every other,
    /// since any of those may build the crate.
    #[test]
    fn each_generator_that_reads_a_file_runs_after_the_one_that_writes_it() {
        let registry = generators();
        let place = |name: &str| registry.iter().position(|generator| generator.name == name);
        let surface = "effects-api-surface";
        let replies = "effects-read-replies";
        let reads = [
            ("effects-pin-figures", replies),
            (replies, surface),
            (surface, "docs-commands"),
            (surface, "effects-swift-facade"),
            (surface, "effects-kotlin-facade"),
        ];
        for (writer, reader) in reads {
            let (wrote, read) = (place(writer), place(reader));
            assert!(wrote.is_some() && read.is_some(), "{writer} and {reader} are in the registry");
            assert!(wrote < read, "{reader} reads the file {writer} writes");
        }
        let sources: Vec<&str> = registry.iter().take_while(|generator| generator.in_crate_source()).map(|generator| generator.name).collect();
        assert!(sources.contains(&crate::effects_api::VERSION_GENERATOR), "{sources:?}");
        assert!(!registry.iter().skip(sources.len()).any(Generator::in_crate_source), "a crate's source is written after a generator that may build it");
        let docs = registry.iter().find(|generator| generator.name == "docs-commands").unwrap();
        assert_eq!(docs.output_dir, "docs/generated");
        assert!(registry_problems(&registry).is_empty(), "{:?}", registry_problems(&registry));
    }

    /// The run of the corpus that describes the reads' replies takes the figures this run wrote, never the tree's,
    /// which on a pin move are the revision before's: handed a file that holds none, it stops at the first figure the
    /// corpus names.
    #[test]
    fn the_replies_are_described_with_the_figures_this_run_wrote() {
        let scratch = Scratch::new("generate-figures");
        scratch.write("pin-figures.json", "{}");
        let written = Written(vec![(crate::effects_api::FIGURES_OUTPUT_DIR, scratch.0.clone())], Keeping::Allowed);
        let refused = crate::effects_api::generate_replies(&scratch.0.join("out"), &written).unwrap_err();
        assert!(refused.contains("T1: the expectation of step 0: no figure of the pin is named \"version\""), "{refused}");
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
        fn failing(out_dir: &Path, _written: &Written) -> Result<(), String> {
            fs::write(out_dir.join("half.txt"), "half\n").map_err(|error| error.to_string())?;
            Err("the engine's registry could not be read".to_string())
        }
        let root = Scratch::new("write-failing");
        root.write("conformance/generated/first.txt", "committed\n");
        let registry = vec![Generator { name: "failing", output_dir: "conformance/generated", generate: failing }];
        assert_eq!(code(write_in_a_turn(&root.0, &registry, &quiet)), 1);
        assert_eq!(fs::read_to_string(root.0.join("conformance/generated/first.txt")).unwrap(), "committed\n");
        assert!(!root.0.join("conformance/generated/half.txt").exists());
        // A generator that succeeds replaces the directory with exactly what it wrote.
        let registry = vec![Generator { name: "fake", output_dir: "conformance/generated", generate: fake_generator }];
        assert_eq!(code(write_in_a_turn(&root.0, &registry, &quiet)), 0);
        assert!(root.0.join("conformance/generated/nested/second.txt").exists() && !root.0.join("conformance/generated/half.txt").exists());
    }

    /// Four generators, one for a crate's source, one for a folder where nothing stands yet, and the others over
    /// committed outputs of their own, as the source is.
    fn over_committed(root: &Scratch) -> [Generator; 4] {
        root.write("rust/x/src/generated/first.txt", "source committed\n");
        root.write("conformance/generated/first.txt", "first committed\n");
        root.write("conformance/generated/nested/old.txt", "first committed, no longer written\n");
        root.mkdir("docs");
        root.write("rust/x/generated/first.txt", "third committed\n");
        [("source", "rust/x/src/generated"), ("first", "conformance/generated"), ("second", "docs/generated"), ("third", "rust/x/generated")]
            .map(|(name, output_dir)| Generator { name, output_dir, generate: fake_generator })
    }

    /// One generator that fails, wherever it stands in the registry, leaves the tree byte for byte as it was, the
    /// outputs of the generators that succeeded included, so a failed write leaves no two outputs from different
    /// runs.
    #[test]
    fn a_failing_generator_leaves_every_output_as_it_was() {
        fn fails(_out_dir: &Path, _written: &Written) -> Result<(), String> {
            Err("the probe could not read the registry".to_string())
        }
        for failing_at in 0..4 {
            let root = Scratch::new("write-all-or-none");
            let mut registry = over_committed(&root);
            registry[failing_at].generate = fails;
            let before = collect_tree(&root.0).unwrap();
            assert_eq!(code(write_in_a_turn(&root.0, &registry, &quiet)), 1);
            assert_eq!(collect_tree(&root.0).unwrap(), before, "with the failing generator at {failing_at}");
        }
    }

    /// The outputs go in by the one publish of `crate::swap`, the crate's source ahead of the others. Where one of the
    /// last two cannot go in, here since its folder takes no change, every output before it, which had gone in, is put
    /// back, or taken out where nothing stood, so each is byte for byte as it was, and the run says so once and names
    /// no output as written.
    #[test]
    fn an_output_that_cannot_go_in_leaves_every_output_as_it_was() {
        for folder in ["docs", "rust/x"] {
            let root = Scratch::new("publish-all-or-none");
            let registry = over_committed(&root);
            let outputs = || registry.each_ref().map(|generator| collect_tree(&root.0.join(generator.output_dir)).unwrap());
            let (before, said) = (outputs(), Said::default());
            let closed = crate::scratch::Withheld::new(root.0.join(folder), 0o500);
            assert_eq!(code(write_in_a_turn(&root.0, &registry, &|line| said.line(line))), 1);
            drop(closed);
            assert_eq!(outputs(), before, "{folder}");
            let lines = said.lines();
            assert!(
                matches!(lines.as_slice(), [line] if line.starts_with("could not move ") && line.ends_with("; every output stands as it was")),
                "{lines:?}"
            );
        }
    }

    /// A checkout whose crate `rust/x` has the module `held` in the folder a generator writes, or lacks it.
    fn with_crate_x(tag: &str, held: Option<&str>) -> Scratch {
        let root = Scratch::new(tag);
        root.write("rust/x/src/lib.rs", "mod generated;\n");
        if let Some(text) = held {
            root.write("rust/x/src/generated/third.txt", text);
        }
        root
    }

    /// The generator of `rust/x`'s module, then two of folders that lie in no crate's source.
    fn over_crate_x(second: GenerateFn, third: GenerateFn) -> [Generator; 3] {
        [("source", "rust/x/src/generated", writes_third as GenerateFn), ("second", "docs/generated", second), ("third", "conformance/generated", third)]
            .map(|(name, output_dir, generate)| Generator { name, output_dir, generate })
    }

    /// The checkout a run that writes staged `out_dir` in.
    fn checkout_of(out_dir: &Path) -> &Path {
        out_dir.ancestors().find(|folder| folder.join("rust/x/src/lib.rs").is_file()).expect("the output is staged inside the checkout")
    }

    /// A generator that builds the crate `rust/x` from the checkout, as cargo does, whatever this run says it wrote:
    /// it fails where the checkout lacks the crate's module, and else writes the module it built from.
    fn builds_crate_x(out_dir: &Path, _written: &Written) -> Result<(), String> {
        let module = checkout_of(out_dir).join("rust/x/src/generated/third.txt");
        fs::copy(&module, out_dir.join("built-from.txt")).map(drop).map_err(|error| format!("file not found for module `generated`: {error}"))
    }

    /// A crate's source stands in the checkout, as the run writes it, before a generator that builds the crate runs,
    /// whether the checkout lacked it or held another, so one run writes both and leaves nothing of the swap's.
    #[test]
    fn a_crate_s_source_is_in_place_before_a_generator_builds_the_crate() {
        for held in [None, Some("another pin's\n")] {
            let root = with_crate_x("write-crate-source", held);
            let said = Said::default();
            assert_eq!(
                code(write_in_a_turn(&root.0, &over_crate_x(builds_crate_x, fake_generator), &|line| said.line(line))),
                0,
                "{held:?}: {:?}",
                said.lines()
            );
            for written in ["rust/x/src/generated/third.txt", "docs/generated/built-from.txt"] {
                assert_eq!(fs::read_to_string(root.0.join(written)).unwrap(), "third\n", "{held:?}: {written}");
            }
            assert_eq!(fs::read_dir(root.0.join(crate::swap::FOLDER)).unwrap().count(), 0, "{held:?}");
        }
    }

    /// Being in place before the others compile it and all or none both hold in one run: a crate's source that went
    /// in, and was built from, comes out again when a later generator fails, and the checkout holds the source it
    /// held, or lacks it as it did.
    #[test]
    fn a_crate_s_source_put_in_place_ahead_goes_back_when_a_later_generator_fails() {
        for held in [None, Some("another pin's\n"), Some("third\n")] {
            let root = with_crate_x("write-crate-source-fails", held);
            let (before, said) = (collect_tree(&root.0).unwrap(), Said::default());
            assert_eq!(code(write_in_a_turn(&root.0, &over_crate_x(builds_crate_x, not_building), &|line| said.line(line))), 1);
            assert_eq!(said.lines(), ["third: the codegen crate does not build", NOTHING_PUBLISHED], "{held:?}");
            assert_eq!(collect_tree(&root.0).unwrap(), before, "{held:?}");
            assert_eq!(root.0.join("rust/x/src/generated").exists(), held.is_some(), "{held:?}");
        }
    }

    /// A crate's source that cannot be taken out again when a later generator fails is named, and the run never says
    /// that no output was changed.
    #[test]
    fn a_crate_s_source_that_cannot_be_taken_out_again_is_named() {
        use std::os::unix::fs::PermissionsExt;
        fn set_mode(root: &Path, mode: u32) {
            fs::set_permissions(root.join("rust/x/src"), fs::Permissions::from_mode(mode)).unwrap();
        }
        fn closes_and_fails(out_dir: &Path, _written: &Written) -> Result<(), String> {
            set_mode(checkout_of(out_dir), 0o500);
            Err("the codegen crate does not build".to_string())
        }
        let root = with_crate_x("write-crate-source-stuck", None);
        let said = Said::default();
        let ended = code(write_in_a_turn(&root.0, &over_crate_x(closes_and_fails, fake_generator), &|line| said.line(line)));
        set_mode(&root.0, 0o755);
        assert_eq!(ended, 1);
        let lines = said.lines();
        assert!(
            matches!(lines.as_slice(), [_, _, last] if last.starts_with("the new rust/x/src/generated could not be taken out again: could not move ")),
            "{lines:?}"
        );
        assert_eq!(fs::read_to_string(root.0.join("rust/x/src/generated/third.txt")).unwrap(), "third\n", "it stays whole in its place");
    }

    /// A check of a checkout that lacks a crate's source, which no generator that builds the crate gets past, or holds
    /// another, names the file and, last, the command that writes it, and leaves the checkout as it was: the source is
    /// never put in place for the check. A checkout that holds the right one passes in silence.
    #[test]
    fn a_check_names_a_crate_s_source_that_is_missing_or_stale_and_the_command_that_mends_it() {
        let differs = "source (rust/x/src/generated) is not what the committed files say it should be";
        let missing = [
            differs,
            "rust/x/src/generated/third.txt: the generator writes it, and the working tree does not hold it",
            "second: the codegen crate does not build",
            "not run, since second failed: third",
            MENDED_BY,
        ];
        let stale = [differs, "rust/x/src/generated/third.txt: changed", MENDED_BY];
        let cases: [(_, GenerateFn, &[&str]); 3] =
            [(None, not_building, &missing), (Some("another pin's\n"), fake_generator, &stale), (Some("third\n"), fake_generator, &[])];
        for (held, second, expected) in cases {
            let root = with_crate_x("check-crate-source", held);
            fake_generator(&root.0.join("docs/generated"), &Written::default()).unwrap();
            fake_generator(&root.0.join("conformance/generated"), &Written::default()).unwrap();
            let (before, said) = (collect_tree(&root.0).unwrap(), Said::default());
            let ended = check_against_registry(&root.0, &over_crate_x(second, fake_generator), &|line| said.line(line));
            assert_eq!((code(ended), said.lines()), (u8::from(!expected.is_empty()), expected.iter().map(ToString::to_string).collect()), "{held:?}");
            assert_eq!(collect_tree(&root.0).unwrap(), before, "{held:?}");
        }
        assert!(MENDED_BY.contains("`cargo xtask generate`"), "{MENDED_BY}");
    }

    /// An output whose generator failed is no output of this run's, under `--check` as in a run that
    /// writes: the run ends at that generator and names the later one as not run, so nothing reads the part
    /// the failed one left, as a surface written before its model failed would be.
    #[test]
    fn a_generator_that_failed_leaves_no_output_for_a_later_one_to_read() {
        static READ: std::sync::Mutex<Vec<Result<(), String>>> = std::sync::Mutex::new(Vec::new());
        fn half(out_dir: &Path, _written: &Written) -> Result<(), String> {
            fs::write(out_dir.join("surface.json"), "{}\n").map_err(|error| error.to_string())?;
            Err("the facade model could not be planned".to_string())
        }
        fn reads(_out_dir: &Path, written: &Written) -> Result<(), String> {
            let found = written.output("rust/x/generated").map(|_| ());
            READ.lock().unwrap().push(found.clone());
            found
        }
        let root = Scratch::new("check-failed-output");
        let registry = [
            Generator { name: "surface", output_dir: "rust/x/generated", generate: half },
            Generator { name: "docs", output_dir: "docs/generated", generate: reads },
        ];
        let said = Said::default();
        assert_eq!(code(check_against_registry(&root.0, &registry, &|line| said.line(line))), 1);
        assert_eq!(code(write_in_a_turn(&root.0, &registry, &|line| said.line(line))), 1);
        assert!(READ.lock().unwrap().is_empty(), "the later generator never ran, under --check or writing: {:?}", READ.lock().unwrap());
        let ended = ["surface: the facade model could not be planned", "not run, since surface failed: docs"];
        assert_eq!(said.lines(), [&ended[..], &ended[..], &[NOTHING_PUBLISHED]].concat(), "under --check, then writing");
    }

    /// A generator that reads another's output reads the one this run wrote, in a run that writes and in
    /// a check alike, never the copy the tree holds, which stands as it was until every output is in place;
    /// one that reads an output no generator before it wrote fails, naming it.
    #[test]
    fn a_generator_reads_an_earlier_output_where_this_run_wrote_it() {
        fn copies(out_dir: &Path, written: &Written) -> Result<(), String> {
            let first = written.output("conformance/generated")?.join("first.txt");
            fs::copy(&first, out_dir.join("first.txt")).map(|_| ()).map_err(|error| error.to_string())
        }
        let root = Scratch::new("write-reads-written");
        root.write("conformance/generated/first.txt", "committed\n");
        let fake = || Generator { name: "fake", output_dir: "conformance/generated", generate: fake_generator };
        let copier = || Generator { name: "copies", output_dir: "rust/x/generated", generate: copies };
        assert_eq!(code(write_in_a_turn(&root.0, &[fake(), copier()], &quiet)), 0);
        let written = fs::read_to_string(root.0.join("conformance/generated/first.txt")).unwrap();
        assert!(written.contains("by the test generator"), "{written}");
        assert_eq!(fs::read_to_string(root.0.join("rust/x/generated/first.txt")).unwrap(), written);
        assert_eq!(code(check_against_registry(&root.0, &[fake(), copier()], &quiet)), 0);
        let unwritten = Written::default().output("conformance/generated").unwrap_err();
        assert_eq!(unwritten, "this run has not written `conformance/generated`: its generator failed, or runs after the one that reads it");
        assert_eq!(code(write_in_a_turn(&root.0, &[copier(), fake()], &quiet)), 1);
    }

    #[test]
    fn generated_files_git_does_not_track_fail_the_check() {
        let root = Scratch::new("check-untracked");
        let git = |args: &[&str]| crate::git::output(&root.0, args).unwrap();
        git(&["init", "-q"]);
        fake_generator(&root.0.join("conformance/generated"), &Written::default()).unwrap();
        let registry = vec![Generator { name: "fake", output_dir: "conformance/generated", generate: fake_generator }];
        assert_eq!(uncommitted(&root.0, "conformance/generated").unwrap(), ["conformance/generated/first.txt", "conformance/generated/nested/second.txt"]);
        assert_eq!(code(check_against_registry(&root.0, &registry, &quiet)), 1, "the files match but no commit holds them");
        // An ignored file is no more committed than an untracked one.
        root.write(".gitignore", "conformance/generated/\n");
        assert_eq!(uncommitted(&root.0, "conformance/generated").unwrap().len(), 2);
        fs::remove_file(root.0.join(".gitignore")).unwrap();
        git(&["add", "conformance"]);
        assert!(uncommitted(&root.0, "conformance/generated").unwrap().is_empty());
        assert_eq!(code(check_against_registry(&root.0, &registry, &quiet)), 0);
        // Finder's file in a tracked output is no difference and nothing git should hold.
        root.write("conformance/generated/.DS_Store", [0u8, 1]);
        root.write("conformance/generated/nested/.DS_Store", [0u8, 1]);
        assert!(uncommitted(&root.0, "conformance/generated").unwrap().is_empty());
        assert_eq!(code(check_against_registry(&root.0, &registry, &quiet)), 0);
    }

    #[test]
    fn a_git_that_cannot_answer_in_a_checkout_fails_the_check() {
        let root = Scratch::new("check-git-broken");
        root.write(".git", "not a gitdir line\n");
        fake_generator(&root.0.join("conformance/generated"), &Written::default()).unwrap();
        assert!(uncommitted(&root.0, "conformance/generated").is_err(), "a checkout whose git fails is not a tree with nothing untracked");
        let registry = vec![Generator { name: "fake", output_dir: "conformance/generated", generate: fake_generator }];
        assert_eq!(code(check_against_registry(&root.0, &registry, &quiet)), 1);
        // A scratch tree with no `.git` at all has no commit to compare with.
        let scratch = Scratch::new("check-no-git");
        fake_generator(&scratch.0.join("conformance/generated"), &Written::default()).unwrap();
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
        // The corpus's fixtures are compiled into the plugin's tests, so their module lies in that crate's `tests`.
        assert!(
            registry
                .iter()
                .any(|generator| generator.name == "effects-corpus-fixtures" && generator.output_dir.starts_with("rust/effects/craftbridge-effects/tests/"))
        );
        // The corpus's item references are typed by the surface this run writes, so they are written after it,
        // and live in the corpus's folder, where the instrumented checks find them as they find the corpus.
        let place = |name: &str| registry.iter().position(|generator| generator.name == name);
        let (surface, references) = (place("effects-api-surface").unwrap(), place("effects-corpus-references").unwrap());
        assert!(surface < references, "the references are written at {references}, before the surface at {surface}");
        assert!(crate::effects_api::REFERENCES_OUTPUT_DIR.starts_with("conformance/effects/"));
        // The bindings' folders sit beside the facade's, never in it: each generator replaces its own folder whole.
        assert!(!crate::kotlin_bindings::EFFECTS_OUTPUT_DIR.starts_with(crate::effects_api::KOTLIN_OUTPUT_DIR));
    }
}
