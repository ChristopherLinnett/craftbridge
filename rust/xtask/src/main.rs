//! CraftBridge's rule checks and regeneration: `cargo xtask rules` and `cargo xtask generate`; the plan's
//! views, `cargo xtask plan-views --check`, rebuilt from their sources and compared; the judgements
//! `tools/ci.sh` hands over from the stages it runs, `cargo xtask skipped-tasks <gradle log>`,
//! `cargo xtask compiled`, and the lint library's run under its lock, `cargo xtask dylint …`; the file
//! lists its stages read, `cargo xtask files <kind>`; the pins the doctor and the gate read,
//! `cargo xtask pins`, the per-device record of each acceptance phone a release's notes read,
//! `cargo xtask baseline`, and a release's own measured runs, added to their file and judged by it,
//! `cargo xtask release-figures add|judge …`; the Swift package's builds `cargo xtask swift-builds`, and the one of those the
//! Swift Testing suite runs on, `cargo xtask swift-suite`, and the iPhone simulator it runs on, shared
//! with every other run on the machine, `cargo xtask simulator -- <program>…`; the package's library products,
//! which an app's own extension links too, `cargo xtask swift-products`, and the samples' Xcode projects,
//! `cargo xtask swift-samples`, and the Android samples' builds, `cargo xtask android-samples`; the Swift stage's
//! formatter check,
//! `cargo xtask swift-format`, and its check of the names hand-written Swift gives beside generated Swift,
//! `cargo xtask swift-api <graphs>…`; the XCFramework `tools/build-xcframework.sh` builds,
//! `cargo xtask xcframework`; and for `tools/build-android.sh`, the native library the SDK ships,
//! `cargo xtask sdk-library`, and whether each library it built was linked as the SDK ships it, `cargo xtask
//! android-library <llvm-readelf> <library>…`, and the read of a published AAR that the release and the
//! publish task run both, `cargo xtask aar-native-libraries <jar> <module> <aar>`; and what no shell linter reads but the
//! `shell` stage must refuse, `cargo xtask early-pipes`.
//!
//! The rules in `AGENTS.md` that no compiler, formatter or linter already enforces are checked here,
//! behind one command, so a change cannot merge with one broken. Each check lives in its own module: a
//! `check` that reads the repository and hands what it read to pure functions, which the module's tests
//! feed with input built in memory.
//!
//! Checks run even when an earlier one fails: one run reports everything that is broken, because a
//! half-fixed change still gates.

mod aar_native_libraries;
mod adaptations;
mod android_library;
mod attributes;
mod baseline;
mod bindings;
mod boundary_surface;
mod buildfiles;
mod citations;
mod clock;
mod compiled;
mod corpus_fixtures;
mod device_lock;
mod direction;
mod duplicates;
mod early_pipes;
mod effects_api;
mod filelock;
mod files;
mod generate;
mod generated;
mod git;
mod gradle_log;
mod gradle_run;
mod guide_samples;
mod home;
mod hygiene;
mod kotlin_bindings;
mod layers;
mod layout;
mod licences;
mod lints;
mod lock_run;
mod lsp;
mod machinery;
mod meta;
mod pin;
mod pins;
mod plan_views;
mod plist;
mod proposals;
mod release_figures;
mod release_lock;
#[cfg(test)]
mod release_staging;
mod report;
mod rust_syntax;
mod samples;
mod scan;
mod scratch;
mod simulator;
mod sources;
mod swap;
mod swift_api;
mod swift_bindings;
mod swift_format;
mod swift_lint;
mod swift_syntax;
mod unsafe_check;
mod update;
mod upstream;
mod versions;
mod whole_process;
mod xcframework;

use std::path::{Path, PathBuf};
use std::process::ExitCode;

/// The files a CraftBridge tree holds. Every folder this run takes as its repository must hold all of
/// them, so a folder that is not the repository is refused by name instead of being read as if it were.
const REPOSITORY_MARKERS: [&str; 4] = ["AGENTS.md", "rust/Cargo.toml", "rust/xtask/Cargo.toml", "tools/ci.sh"];

/// The variable a `tools/` script names its own tree in (`tools/env.sh`).
const NAMED_TREE: &str = "CRAFTBRIDGE_ROOT";

/// The repository this run works on: xtask's one reading of the root, which every caller goes through.
///
/// It is found from the run, not from where the binary was compiled. A binary that takes its root from
/// its own compile-time manifest folder writes the tree it was built in, wherever it is run: a copy of
/// a tree whose build folder and file times came from another tree (an `rsync -a` keeps both) reuses
/// that other tree's compiled xtask, which would write the original's `rust/Cargo.toml` and
/// `rust/Cargo.lock` on the copy's say-so. So the tree comes from the working folder and what the run
/// is handed there (`found_root`), and a run whose tree is not the one the binary was built for is
/// refused naming both folders, so a stale binary never reads or writes another tree.
fn repository_root() -> Result<PathBuf, String> {
    let here = std::env::current_dir().map_err(|error| format!("the working folder cannot be read: {error}"))?;
    let named = std::env::var_os(NAMED_TREE).filter(|named| !named.is_empty());
    root_of_run(&built_root()?, &here, named.as_deref().map(Path::new))
}

/// The tree a run standing in `here`, and handed `named`, works on with a binary built in `built`: the
/// tree it finds, when that is the very folder the binary was built in. Folders are compared as the file
/// system identifies them (`same_folder`), so the refusal neither misses a copy nor refuses the tree
/// itself reached by another path. The tree is named as the build names it, which is how cargo spells
/// every path it reports, and the checks relate those paths to the root: a script's own spelling of its
/// tree, through a firmlink, would leave every one of them outside it.
fn root_of_run(built: &Path, here: &Path, named: Option<&Path>) -> Result<PathBuf, String> {
    let found = found_root(here, named)?;
    if same_folder(&found, built) {
        return Ok(built.to_path_buf());
    }
    Err(format!(
        "this binary was built in `{}` but was run for `{}`; a copy of a tree that kept another tree's build folder runs that other tree's xtask: build in the tree to work on, or run that tree's own tools/ scripts",
        built.display(),
        found.display()
    ))
}

/// Write `text` whole to `out`, answering a write that fails, where `print!` and `println!` would panic: a
/// run that holds work to put back, as an update does until its gate, then still puts it back. The one way
/// such a run writes what a person reads.
pub(crate) fn written(out: &mut dyn std::io::Write, text: &str) -> Result<(), String> {
    out.write_all(text.as_bytes()).map_err(|error| format!("could not write {:?}: {error}", text.trim_end()))
}

/// The line `<tool>: <line>`, as [`written`] writes it to `out`.
fn said(out: &mut dyn std::io::Write, tool: &str, line: &str) -> Result<(), String> {
    written(out, &format!("{tool}: {line}\n"))
}

/// [`said`] on the standard output, where a command says what it does.
pub(crate) fn say(tool: &str, line: &str) -> Result<(), String> {
    said(&mut std::io::stdout(), tool, line)
}

/// An output that takes nothing, as a pipe whose reader has gone: for the tests of what cannot be written.
#[cfg(test)]
struct Refuses;

#[cfg(test)]
impl std::io::Write for Refuses {
    fn write(&mut self, _: &[u8]) -> std::io::Result<usize> {
        Err(std::io::ErrorKind::BrokenPipe.into())
    }
    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

/// This crate's own tests read their repository through the same definition: a stale test binary,
/// compiled in one tree and run from a copy of it, fails here naming both trees rather than judge
/// the copy against the tree it was built in.
#[cfg(test)]
fn repo_root() -> PathBuf {
    repository_root().unwrap_or_else(|reason| panic!("xtask: refused: {reason}"))
}

/// A script of `tools/` run with a command line it refuses ends with 64, `EX_USAGE`, before it builds
/// anything, and says `usage` on its standard error, so a failed build is never taken for a wrong command
/// line. One definition for the tests of every script that takes arguments.
#[cfg(test)]
fn assert_script_refuses(script: &str, misused: &[&[&str]], usage: &str) {
    let path = repo_root().join("tools").join(script);
    for args in misused {
        let output = std::process::Command::new("bash").arg(&path).args(*args).output().unwrap();
        assert_eq!(output.status.code(), Some(MISUSE.into()), "{script} {args:?}: {}", String::from_utf8_lossy(&output.stderr));
        assert!(String::from_utf8_lossy(&output.stderr).contains(usage), "{script} {args:?}: {}", String::from_utf8_lossy(&output.stderr));
    }
}

/// The tree this binary was built in: its manifest folder, two parents up, as the system resolves it.
fn built_root() -> Result<PathBuf, String> {
    let manifest = Path::new(env!("CARGO_MANIFEST_DIR"));
    let root = manifest
        .parent()
        .and_then(Path::parent)
        .filter(|root| !root.as_os_str().is_empty())
        .ok_or_else(|| format!("this binary names its build folder `{}`, which has no repository above it", manifest.display()))?;
    resolved(root).ok_or_else(|| format!("this binary was built in `{}`, which no longer resolves", root.display()))
}

/// The tree to work on, as the run standing in `here` names it: the tree a `tools/` script names in
/// `named`, its own, when the run stands inside it, as every `tools/` script starts xtask from inside its
/// tree — git need not know that tree; or else the git top level of the working folder, so a run by
/// hand finds the tree it stands in. A copy answers git with its own `.git` file, so even a copied tree
/// is named as itself, not as the tree it was copied from.
///
/// The variable counts only inside its tree because it outlives the script that set it: everything a
/// script starts inherits it, and so does a shell that sourced `tools/env.sh`. Taken wherever it was met,
/// a variable naming the original tree would hand the original's stale binary, run in a copy, the very
/// tree it was built for, and the copy's run would write the original.
fn found_root(here: &Path, named: Option<&Path>) -> Result<PathBuf, String> {
    if let Some(named) = named.filter(|named| stands_inside(here, named)) {
        return craftbridge_tree(named, &format!("the tools script that started this run ({NAMED_TREE})"));
    }
    if let Some(top) = git_top_level(here) {
        return craftbridge_tree(&top, "the git top level of the working folder");
    }
    let unnamed = match named {
        Some(named) => format!("`{}` stands outside `{}`, the tree {NAMED_TREE} names, and inside no git checkout", here.display(), named.display()),
        None => format!("no tools script set {NAMED_TREE} and `{}` stands inside no git checkout", here.display()),
    };
    Err(format!("no tree to work on is named: {unnamed}; run xtask from inside a CraftBridge tree or through its tools/ scripts"))
}

/// Does `here` stand inside `tree`, or is it `tree`? Asked of each folder above it, as the file system
/// identifies folders.
fn stands_inside(here: &Path, tree: &Path) -> bool {
    here.ancestors().any(|folder| same_folder(folder, tree))
}

/// Are `one` and `other` one folder? The file system's own identity of a file, its device and inode,
/// answers for every path to one folder: through a link, `/tmp` for `/private/tmp`, in a case the disk
/// folds, and through a macOS firmlink (`/System/Volumes/Data/Users/…` for `/Users/…`), which resolving a
/// path leaves as spelt. A copy is a folder of its own, and never the same.
fn same_folder(one: &Path, other: &Path) -> bool {
    use std::os::unix::fs::MetadataExt;
    match (std::fs::metadata(one), std::fs::metadata(other)) {
        (Ok(one), Ok(other)) => one.dev() == other.dev() && one.ino() == other.ino(),
        _ => false,
    }
}

/// The top level of the git checkout enclosing `dir`, if git finds one. Every git command starts
/// through `crate::git`, which removes git's repository variables: the top level is the checkout the
/// folder stands in, never a repository a hook's or a parent's exported variables name.
fn git_top_level(dir: &Path) -> Option<PathBuf> {
    let top = String::from_utf8(crate::git::output(dir, &["rev-parse", "--show-toplevel"]).ok()?).ok()?;
    Some(PathBuf::from(top.trim_end()))
}

/// Is `candidate` a CraftBridge tree? It must hold every marker file, and resolve; the resolved path
/// is the answer, so a refusal names the tree as the system does.
fn craftbridge_tree(candidate: &Path, named: &str) -> Result<PathBuf, String> {
    let missing: Vec<&str> = REPOSITORY_MARKERS.iter().copied().filter(|marker| !candidate.join(marker).exists()).collect();
    if !missing.is_empty() {
        return Err(format!("{named} `{}` holds no CraftBridge tree (no {})", candidate.display(), missing.join(", no ")));
    }
    resolved(candidate).ok_or_else(|| format!("{named} `{}` does not resolve", candidate.display()))
}

/// The path as the system resolves it: links followed, `/tmp` become `/private/tmp`, case as stored.
fn resolved(path: &Path) -> Option<PathBuf> {
    std::fs::canonicalize(path).ok()
}

fn main() -> ExitCode {
    // `args_os`, never `args`: one argument that is not valid Unicode panics the UTF-8 iterator
    // mid-iteration (AGENTS.md §3).
    dispatch(std::env::args_os().skip(1))
}

/// Run the command `arguments` name. They are collected into `String`s, and a non-Unicode one ends the
/// run with a line naming it, not with a panic.
fn dispatch(arguments: impl Iterator<Item = std::ffi::OsString>) -> ExitCode {
    let args: Vec<String> = match arguments.map(std::ffi::OsString::into_string).collect::<Result<Vec<_>, _>>() {
        Ok(args) => args,
        Err(argument) => {
            eprintln!("xtask: argument `{}` is not valid Unicode; nothing ran", argument.to_string_lossy());
            return ExitCode::from(MISUSE);
        }
    };
    // The tree to work on is settled before anything else runs: a stale binary is refused here, so no
    // command — the ones that write above all — can reach a tree other than the one it was built for.
    let root = match repository_root() {
        Ok(root) => root,
        Err(reason) => {
            eprintln!("xtask: refused: {reason}");
            return ExitCode::from(MISUSE);
        }
    };
    // Every argument is matched whole: a misspelt `--check` must not quietly become a run that writes.
    match args.iter().map(String::as_str).collect::<Vec<_>>().as_slice() {
        ["rules"] => rules::run(&root),
        ["generate"] => generate::run(&root, false),
        ["generate", "--check"] => generate::run(&root, true),
        ["guide-samples"] => guide_samples::run(&root),
        ["plan-views", "--check"] => plan_views::run(&root),
        ["skipped-tasks", log] => gradle_log::run(log),
        ["files", kind] => files::run(&root, kind),
        ["early-pipes"] => early_pipes::run(&root),
        ["compiled"] => compiled::run(&root),
        ["dylint", arguments @ ..] => lints::run_dylint(&root, arguments),
        ["upstream", "update", rev] => update::run(&root, rev),
        ["upstream", "source"] => upstream::run_source(&root),
        ["upstream", "pin"] => upstream::run_pin(&root),
        ["swift-format"] => swift_format::run(&root),
        ["swift-lint"] => swift_lint::run(&root),
        ["swift-api", folders @ ..] => swift_api::run(&root, folders),
        ["pins"] => pins::run(&root),
        ["baseline"] => baseline::run(&root),
        ["release-figures", "add", file, device, commit, output] => release_figures::run_add(&root, file, device, commit, output),
        ["release-figures", "judge", file, commit] => release_figures::run_judge(&root, file, commit),
        ["android-library", readelf, libraries @ ..] => android_library::run(readelf, libraries),
        ["aar-native-libraries", jar, module, aar] => aar_native_libraries::run(&root, jar, module, aar),
        ["home-paths", jar, folder, names @ ..] if !names.is_empty() => home::run_shipped(jar, folder, names),
        ["swift-builds"] => pins::builds(&root),
        ["swift-suite"] => pins::suite(&root),
        ["swift-products"] => pins::products(&root),
        ["swift-whole-process"] => whole_process::run(&root),
        ["swift-samples"] => samples::run_swift(&root),
        ["android-samples"] => samples::run_android(&root),
        ["device-lock", device, "--", program, arguments @ ..] => device_lock::run(device, program, arguments),
        ["release-lock", lock, "--", program, arguments @ ..] => release_lock::run(lock, program, arguments),
        ["simulator", "--", program @ ..] => simulator::run(program),
        ["xcframework"] => xcframework::run(&root),
        ["sdk-library"] => layers::run_sdk_library(),
        _ => {
            usage();
            ExitCode::from(MISUSE)
        }
    }
}

/// The exit of a run that cannot proceed and ran nothing, sysexits' `EX_USAGE`: a misused command, an
/// argument that is not Unicode, a run refused its tree. 1 is a check or step that failed, and 2 is the
/// upstream update's breaking API change, so a run that cannot proceed must be neither.
const MISUSE: u8 = 64;

fn usage() {
    eprintln!("usage: cargo xtask rules");
    eprintln!("       cargo xtask generate [--check]");
    eprintln!("       cargo xtask guide-samples   (every Swift and Kotlin block of the guides is a run of lines of a file the samples' builds compile)");
    eprintln!("       cargo xtask plan-views --check");
    eprintln!("       cargo xtask skipped-tasks <gradle log>");
    eprintln!("       cargo xtask files <swift|shell|duplicates>");
    eprintln!("       cargo xtask early-pipes   (the shell stage's own rule, read through shfmt: no pipe under pipefail feeds a reader that can quit early)");
    eprintln!("       cargo xtask upstream update <rev>   (through tools/update-upstream.sh: plan \u{a7}24 to <rev>, a commit of official EffectCraft main)");
    eprintln!("       cargo xtask upstream source   (the official URL and the full commit the pin names on official main, for tools/oracle.sh)");
    eprintln!("       cargo xtask upstream pin   (the EffectCraft revision rust/Cargo.toml pins, for tools/update-upstream.sh to fetch into a new cache)");
    eprintln!("       cargo <check|clippy|test> --message-format=json … | cargo xtask compiled");
    eprintln!("       cargo xtask dylint <cargo-dylint arguments…>   (cargo dylint, taking turns on the lock every lint library run shares)");
    eprintln!("       cargo xtask swift-format");
    eprintln!("       cargo xtask swift-lint");
    eprintln!(
        "       cargo xtask swift-api <symbol graph folder>...   (one folder for each Swift build: no hand-written public member named like a generated one of its type)"
    );
    eprintln!("       cargo xtask pins");
    eprintln!("       cargo xtask baseline   (what each acceptance phone recorded of the running example, as a release's notes read it)");
    eprintln!(
        "       cargo xtask release-figures add <file> <device id> <commit> <run output>   (the one line a measuring test printed in a run's output, added to the file of the runs the owner measured of a release at that commit)"
    );
    eprintln!(
        "       cargo xtask release-figures judge <file> <commit>   (that file's runs made in the record's conditions, judged by baseline.toml's own rule: flagged, within, unheld, uncompared or reported)"
    );
    eprintln!(
        "       cargo xtask android-library <llvm-readelf> <library>...   (every library aligned to 16 KB pages, its relative relocations packed, optimised at the link)"
    );
    eprintln!(
        "       cargo xtask aar-native-libraries <jar> <module> <aar>   (the AAR of the module that packages the SDK's native library holds it under every Android ABI the toolchain names)"
    );
    eprintln!(
        "       cargo xtask home-paths <jar> <folder> <name>...   (no file a release staged in the folder, inside an archive too, holds an absolute home-folder path)"
    );
    eprintln!("       cargo xtask swift-builds   (every build the Swift package ships: a configuration, a destination and its architectures per line)");
    eprintln!("       cargo xtask swift-suite   (the build the Swift Testing suite runs on, read from that same table)");
    eprintln!("       cargo xtask swift-products   (the Swift package's library products, as its manifest lists them: what an app's extension links)");
    eprintln!(
        "       cargo xtask swift-whole-process   (the Swift tests that limit the whole process, named as `xcodebuild -only-testing` runs each alone, read from the package's own test sources)"
    );
    eprintln!(
        "       cargo xtask swift-samples   (the Xcode projects of the iOS samples, which the Swift build builds and the licence check reads the pins of)"
    );
    eprintln!(
        "       cargo xtask android-samples   (the Gradle builds of the Android samples, which the gate builds and the licence check and the build-file rules read)"
    );
    eprintln!(
        "       cargo xtask simulator -- <program> <argument>...   (the program on one of the machine's iPhone simulators, its id where an argument says {{simulator}})"
    );
    eprintln!(
        "       cargo xtask device-lock <device> -- <program> <argument>...   (the program under the machine's lock for one device, which the runs of one device take turns on)"
    );
    eprintln!(
        "       cargo xtask release-lock <lock> -- <program> <argument>...   (the program under the machine's lock for one repository's staging, which a second staging run of it is refused, not queued, naming the lock)"
    );
    eprintln!("       cargo xtask xcframework   (through tools/build-xcframework.sh: the native library's XCFramework, joined again only when it changed)");
    eprintln!("       cargo xtask sdk-library   (the native library the SDK ships, as the layer table gives it, for tools/build-android.sh)")
}

/// Run every check, print one line per failure and `ok` per clean check, and fail if any failed.
mod rules {
    use crate::report;
    use std::path::Path;
    use std::process::ExitCode;

    /// One check: its name, and what it reads from the repository to return its errors.
    type Check = (&'static str, fn(&Path) -> Result<Vec<String>, String>);

    pub(super) fn run(root: &Path) -> ExitCode {
        let checks: [Check; 15] = [
            ("hygiene", crate::hygiene::check),
            ("home", crate::home::check),
            ("citations", crate::citations::check),
            ("layout", crate::layout::check),
            ("machinery", crate::machinery::check),
            ("buildfiles", crate::buildfiles::check),
            ("layers", crate::layers::check),
            ("direction", crate::direction::check),
            ("lints", crate::lints::check),
            ("unsafe", crate::unsafe_check::check),
            ("sources", crate::sources::check),
            ("generated", crate::generated::check),
            ("licences", crate::licences::check),
            ("duplicates", crate::duplicates::check),
            ("upstream", crate::upstream::check),
        ];
        let (failed, lines) = outcome(root, &checks);
        for line in lines {
            println!("{line}");
        }
        if failed { ExitCode::from(1) } else { ExitCode::SUCCESS }
    }

    /// Run every check, even after one fails, and return whether any did with the lines to print: one
    /// per failure, `ok` per clean check, and a check that could not run is a failure in its own words.
    fn outcome(root: &Path, checks: &[Check]) -> (bool, Vec<String>) {
        let mut failed = false;
        let mut lines = Vec::new();
        for (name, run_check) in checks {
            match run_check(root) {
                Ok(errors) if errors.is_empty() => lines.push(report::ok_line(name)),
                Ok(errors) => {
                    failed = true;
                    lines.extend(errors.into_iter().map(|error| report::error_line(name, error)));
                }
                Err(failure) => {
                    failed = true;
                    lines.push(report::error_line(name, format!("could not run this check: {failure}")));
                }
            }
        }
        (failed, lines)
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        #[test]
        fn every_check_runs_after_one_fails_and_one_that_cannot_run_fails() {
            let checks: [Check; 3] = [
                ("first", |_| Ok(vec!["broken here".to_string()])),
                ("second", |_| Err("cargo metadata exited with 101".to_string())),
                ("third", |_| Ok(Vec::new())),
            ];
            let (failed, lines) = outcome(Path::new("."), &checks);
            assert!(failed);
            assert_eq!(lines, ["rules: first: broken here", "rules: second: could not run this check: cargo metadata exited with 101", "rules: third: ok"]);
            let (failed, lines) = outcome(Path::new("."), &checks[2..]);
            assert!(!failed && lines == ["rules: third: ok"]);
        }
    }
}

#[cfg(test)]
mod tests {
    use std::ffi::OsString;
    use std::process::ExitCode;

    /// A misused command exits 64, never 2, which the upstream update keeps for a breaking API change:
    /// an argument that is not Unicode, which `tools/update-upstream.sh` passes through, and a command
    /// missing a word, a search for home-folder paths that names no file of the release among them.
    #[test]
    fn a_misused_command_exits_64() {
        use std::os::unix::ffi::OsStringExt;
        let not_unicode = OsString::from_vec(vec![0xff]);
        assert_eq!(super::dispatch([OsString::from("upstream"), OsString::from("update"), not_unicode].into_iter()), ExitCode::from(64));
        assert_eq!(super::dispatch([OsString::from("upstream"), OsString::from("update")].into_iter()), ExitCode::from(64));
        assert_eq!(super::dispatch(["home-paths", "jar", "."].map(OsString::from).into_iter()), ExitCode::from(64));
    }

    /// `upstream pin` is a command a script runs on the tree as it stands: it answers with the tree's pin,
    /// never the usage a word the dispatch does not know gets.
    #[test]
    fn the_pin_is_answered_for_the_tree() {
        assert_eq!(super::dispatch([OsString::from("upstream"), OsString::from("pin")].into_iter()), ExitCode::SUCCESS);
    }

    /// A line the output cannot take is answered as an error naming it, never a panic as `println!`'s is; one
    /// it takes is written whole.
    #[test]
    fn a_line_the_output_cannot_take_is_an_error_and_never_a_panic() {
        let refused = super::said(&mut super::Refuses, "upstream", "pinned").unwrap_err();
        assert!(refused.starts_with("could not write \"upstream: pinned\": "), "{refused}");
        let mut taken = Vec::new();
        super::said(&mut taken, "upstream", "pinned").unwrap();
        assert_eq!(String::from_utf8(taken).unwrap(), "upstream: pinned\n");
    }

    /// What the gate at `gate` does with a selection it only reads, a refusal or `--list`, for a runner whose
    /// system is `runner` (`RUNNER_OS`, which a hosted runner sets in every test's environment too).
    fn gate_output_of(gate: &std::path::Path, runner: Option<&str>, args: &[&str]) -> std::process::Output {
        let mut command = std::process::Command::new("bash");
        command.arg(gate).args(args);
        match runner {
            Some(system) => command.env("RUNNER_OS", system),
            None => command.env_remove("RUNNER_OS"),
        };
        command.output().unwrap()
    }

    /// [`gate_output_of`] for the tree's own `tools/ci.sh`.
    fn gate_output(runner: Option<&str>, args: &[&str]) -> std::process::Output {
        gate_output_of(&crate::repo_root().join("tools/ci.sh"), runner, args)
    }

    /// The gate refuses a selection it cannot run before any stage starts, in its own words: a stage name
    /// it does not know, `--except` naming nothing, `--except` leaving nothing, and `--except` anywhere but
    /// first, which is no stage; `--hosted` on a runner whose system it has no job for, none at all, or
    /// with a stage named beside it; and `--results` naming no file, while one that names a file goes on. So
    /// a selection that misspells a stage or whose list empties, and a hosted job on a runner the gate has no
    /// job for, fail rather than pass on less. Every stage is read from the gate's own refusal, so no second
    /// list of them stands here. Each selection is asked behind `--list`, or `--results` before it, which
    /// reaches every refusal first, so a gate that stopped refusing one lists its stages here rather than
    /// running them, this test among them.
    #[test]
    fn the_gate_refuses_a_selection_it_cannot_run() {
        let gate = |runner: Option<&str>, args: &[&str]| {
            let output = gate_output(runner, &[&["--list"], args].concat());
            (output.status.code(), String::from_utf8_lossy(&output.stderr).trim_end().to_string())
        };
        let (code, misspelt) = gate(None, &["rust_fmtt"]);
        assert_eq!(code, Some(2), "{misspelt}");
        let stages = misspelt
            .strip_prefix("ci: no stage 'rust_fmtt' (stages: ")
            .and_then(|rest| rest.strip_suffix("; groups: rust, swift)"))
            .unwrap_or_else(|| panic!("the refusal names every stage: {misspelt}"));
        assert_eq!(
            gate(None, &["--except"]),
            (Some(2), "ci: --except names no stage to leave out: name them, or run tools/ci.sh alone for every stage".to_string())
        );
        let every: Vec<&str> = std::iter::once("--except").chain(stages.split(' ')).collect();
        assert_eq!(gate(None, &every), (Some(2), "ci: --except leaves no stage to run".to_string()));
        let (code, late) = gate(None, &["shell", "--except", "rules"]);
        assert!(code == Some(2) && late.starts_with("ci: no stage '--except' (stages: "), "{late}");
        for (runner, named) in [(Some("Windows"), "Windows"), (Some("linux"), "linux"), (None, "")] {
            assert_eq!(
                gate(runner, &["--hosted"]),
                (Some(2), format!("ci: --hosted runs the hosted job of the runner's system, which RUNNER_OS names Linux or macOS; it names '{named}'"))
            );
        }
        assert_eq!(
            gate(Some("Linux"), &["--hosted", "rules"]),
            (Some(2), "ci: --hosted names no stage: RUNNER_OS, the runner's system, chooses the hosted job's stages".to_string())
        );
        for (results, refused) in [("", Some("ci: --results names no file to write each stage's verdict in")), ("verdicts", None)] {
            let output = gate_output(None, &["--results", results, "--list", "rules"]);
            let answer = (output.status.code(), String::from_utf8_lossy(&output.stderr).trim_end().to_string());
            assert_eq!(answer, refused.map_or((Some(0), String::new()), |refused| (Some(2), refused.to_string())), "--results {results:?}");
        }
    }

    /// The hosted jobs' stages, read as each job asks for them (`tools/ci.sh --hosted`, the workflow's only
    /// words for them): the Linux job runs the host tools' clippy and lint library runs and their tests, so
    /// the code only Linux compiles (`cfg(target_os = "linux")`) meets a compiler, the lints and a test
    /// there; it runs the core's own clippy and lint library runs and its memory tests too, which build the
    /// core for Linux without running the tests that draw, so those lines meet the same lints and the live
    /// memory test reads the figure the Linux kernel answers; the macOS job runs the whole workspace's,
    /// which those runs are part of, so Linux alone runs those as stages of their own; and the stages that
    /// need Xcode, macOS's own tools, the phones' SDKs, the iOS Simulator or the host's GPU stay on macOS,
    /// the guides' quotations among them, with the sample builds that compile what they quote.
    #[test]
    fn the_linux_job_runs_the_host_tools_and_the_core_and_macos_keeps_the_rest() {
        let job = |system: &str| {
            let output = gate_output(Some(system), &["--list", "--hosted"]);
            assert_eq!(output.status.code(), Some(0), "{}", String::from_utf8_lossy(&output.stderr));
            String::from_utf8_lossy(&output.stdout).split_whitespace().map(str::to_string).collect::<Vec<_>>()
        };
        let linux = job("Linux");
        let macos = job("macOS");
        for (host, whole) in
            [("rust_host_clippy", "rust_clippy"), ("rust_host_test", "rust_test"), ("rust_core_clippy", "rust_clippy"), ("rust_core_memory", "rust_test")]
        {
            assert!(linux.contains(&host.to_string()), "the Linux job does not run {host}: {linux:?}");
            assert!(!macos.contains(&host.to_string()), "the macOS job runs {host} through {whole}: {macos:?}");
        }
        for stage in [
            "doctor",
            "rules",
            "rust_clippy",
            "rust_test",
            "conformance",
            "rust_mobile",
            "generated",
            "guide_samples",
            "swift_format",
            "swift_build",
            "swift_test",
            "swift_lint",
            "android_samples",
            "shell",
        ] {
            assert!(macos.contains(&stage.to_string()) && !linux.contains(&stage.to_string()), "{stage} runs on macOS alone: linux {linux:?}, macos {macos:?}");
        }
    }

    /// The workflow names no stage: its one gate step is `tools/ci.sh --hosted`, which takes each job's stages
    /// from the runner's system, and nothing in it sets that system. A workflow that ran the gate another way
    /// would choose stages in YAML, where the split tests above cannot see it. A cache key that hashes
    /// `tools/ci.sh` reads the file and runs nothing, so the arguments of a `hashFiles` call are not read as a run.
    #[test]
    fn the_workflow_runs_the_hosted_gate_and_names_no_stage() {
        let workflow = std::fs::read_to_string(crate::repo_root().join(".github/workflows/ci.yml")).unwrap();
        let code: Vec<&str> = workflow.lines().map(str::trim).filter(|line| !line.starts_with('#')).collect();
        let outside_hashes = |line: &str| {
            let mut parts = line.split("hashFiles(");
            let first = parts.next().unwrap_or_default().to_string();
            first + &parts.map(|part| part.split_once(')').map_or(part, |(_, rest)| rest)).collect::<String>()
        };
        let gate: Vec<&&str> = code.iter().filter(|line| outside_hashes(line).contains("ci.sh") && !line.starts_with("- name:")).collect();
        assert_eq!(gate, [&"run: tools/ci.sh --hosted"], "the workflow runs the gate other than as `tools/ci.sh --hosted`");
        assert!(code.iter().all(|line| !line.contains("RUNNER_OS")), "the workflow sets or reads the runner's system, which only the runner may");
    }

    /// What `tools/ci.sh` holds from the stage `from` through the first line of the stage `next`: the text a
    /// stage's package list must appear whole in, and a clippy stage's linting shape is read from, for the
    /// tests below.
    fn gate_stages(from: &str, next: &str) -> String {
        let gate = std::fs::read_to_string(crate::repo_root().join("tools/ci.sh")).unwrap();
        let (_, from_body) = gate.split_once(&format!("stage_{from}() {{")).unwrap_or_else(|| panic!("the gate has the {from} stage"));
        let (body, to_next) = from_body.split_once(&format!("stage_{next}()")).unwrap_or_else(|| panic!("the gate has the {next} stage after {from}"));
        format!("{body}{}", to_next.lines().next().expect("the next stage ends its line"))
    }

    /// The host tools' clippy, lint library and test runs read one list of packages, `host_tools`, so a tool
    /// added to it is linted and tested by all three, and none of them can quietly keep a list of its own:
    /// the lines of the two stages name no package, the lints are `lint_runs` over the list — clippy's runs
    /// of what ships and of the tests, then the lint library's, as `rust_clippy` makes them over the whole
    /// workspace — and the tests take the list too.
    #[test]
    fn the_host_tools_stages_share_one_list_of_packages() {
        let stages = gate_stages("rust_host_clippy", "rust_host_test");
        assert!(!stages.contains("--package") && !stages.contains("-p "), "a host tools stage names a package of its own:\n{stages}");
        assert!(stages.contains("lint_runs \"${host_tools[@]}\""), "the host tools are not linted by every run lint_runs makes:\n{stages}");
        assert_eq!(stages.matches("\"${host_tools[@]}\"").count(), 2, "the lint runs and the tests each take the list:\n{stages}");
    }

    /// The core's clippy stage and its memory stage read the crate through one list, `core_packages`, too:
    /// neither stage names a package; the clippy stage is `lint_runs` over the list, so its clippy reads the
    /// core's tests, where its Linux-only lines are, as well as what ships, and the lint library what ships;
    /// and the memory stage takes the list in its run and in its list check, so the crate the stage lints
    /// and the crate whose memory tests run cannot drift apart, and neither stage can name another crate.
    #[test]
    fn the_core_stages_share_one_list_of_packages() {
        let clippy = gate_stages("rust_core_clippy", "rust_core_memory");
        assert!(!clippy.contains("--package") && !clippy.contains("-p "), "the core's clippy stage names a package of its own:\n{clippy}");
        assert!(clippy.contains("lint_runs \"${core_packages[@]}\""), "the core is not linted by every run lint_runs makes:\n{clippy}");
        assert_eq!(clippy.matches("\"${core_packages[@]}\"").count(), 1, "the lint runs alone take the list:\n{clippy}");
        let memory = gate_stages("rust_core_memory", "conformance");
        assert!(!memory.contains("--package") && !memory.contains("-p "), "the core's memory stage names a package of its own:\n{memory}");
        assert_eq!(memory.matches("\"${core_packages[@]}\"").count(), 2, "the memory run and its list check each take the list:\n{memory}");
    }

    /// The whole workspace's clippy stage makes its runs through `lint_runs` too, so no run can be dropped
    /// there either: the macOS-only lines, and the shipping code no Linux or phone run reads, are linted by
    /// exactly the runs `lint_runs` makes, and a stage that went back to runs of its own is refused here.
    #[test]
    fn the_workspace_clippy_stage_lints_through_the_shared_helper() {
        let stages = gate_stages("rust_clippy", "rust_test");
        assert!(stages.contains("lint_runs --workspace"), "the whole workspace is not linted by every run lint_runs makes:\n{stages}");
    }

    /// The gate holds its hosted split before it reads any name, `--list` too: a stage function `stages` does
    /// not list, which neither job would run; a stage the Linux job does not run that gives no reason it is
    /// left to macOS, whether it is new or its reason went; and a reason for a stage the Linux job runs, for no
    /// stage, a second one, or one that is no `<stage>: <reason>` — each refused in its own words. Each plant
    /// is made in a copy of the tree's own gate, which passes untouched.
    #[test]
    fn the_gate_refuses_a_hosted_split_that_loses_a_stage_or_its_reason() {
        let planted = |plants: &[(&str, &str)]| {
            let scratch = crate::scratch::planted_gate("ci-split", plants);
            let output = gate_output_of(&scratch.0.join("tools/ci.sh"), None, &["--list", "rules"]);
            (output.status.code(), String::from_utf8_lossy(&output.stderr).trim_end().to_string())
        };
        let refused = |messages: &[&str]| (Some(2), messages.iter().map(|message| format!("ci: {message}")).collect::<Vec<_>>().join("\n"));
        assert_eq!(planted(&[]), (Some(0), String::new()), "the tree's own split");
        let function = ("\nstage_rules() {", "\nstage_planted() { :; }\nstage_rules() {");
        let listed = ("stages=(doctor rules ", "stages=(doctor rules planted ");
        let doctor = "  \"doctor: it checks Xcode, the NDK and the phone targets\"\n";
        let reason = |entry: &str| format!("left_to_macos=(\n  \"{entry}\"\n");
        let no_reason = |stage: &str| format!("{stage} runs in no Linux job, and left_to_macos gives no reason it is left to macOS");
        assert_eq!(planted(&[function]), refused(&["stage_planted is a stage `stages` does not list, so no hosted job runs it"]));
        assert_eq!(planted(&[function, listed]), refused(&[&no_reason("planted")]));
        assert_eq!(planted(&[(doctor, "")]), refused(&[&no_reason("doctor")]));
        for (stage, why) in [("rust_fmt", "which the Linux job runs"), ("rust_host_clippy", "which the Linux job runs"), ("rust_fmtt", "which is no stage")] {
            let entry = reason(&format!("{stage}: planted"));
            assert_eq!(planted(&[("left_to_macos=(\n", &entry)]), refused(&[&format!("left_to_macos gives a reason for {stage}, {why}")]));
        }
        let twice = reason("shell doctor: planted");
        assert_eq!(
            planted(&[("left_to_macos=(\n", &twice)]),
            refused(&["left_to_macos gives doctor a second reason", "left_to_macos gives shell a second reason"])
        );
        for malformed in ["doctor:", "doctor: ", "doctor - planted", ": planted", " : planted"] {
            let entry = format!("  \"{malformed}\"\n");
            assert_eq!(
                planted(&[(doctor, &entry)]),
                refused(&[&format!("left_to_macos holds '{malformed}', which is no '<stage>…: <reason>'"), &no_reason("doctor")])
            );
        }
    }

    /// A script that removes its run's folder through `craftbridge_remove_on_exit` passes only by saying
    /// so: one stopped by an unset variable under `set -u` fails, which bash 3.2 would otherwise end with
    /// the 0 of its EXIT trap; one that exits with a status of its own keeps it; and every way out removes
    /// the folder. A cleanup the script names runs on every way out, while the folder is still there, and
    /// stops at its first failing command, however the script ended; one that fails, or that an unset
    /// variable stops, fails a run that would have passed and still lets the folder go, as a folder that
    /// will not go fails it. A second folder, and a cleanup that names no function, are refused at the call
    /// in their own words, and both folders go. Run with the bash on the search path, macOS's 3.2 here, as
    /// the scripts' `#!` line runs.
    #[test]
    fn a_script_s_run_folder_goes_and_only_a_finished_script_passes() {
        use std::os::unix::fs::PermissionsExt;
        let scratch = crate::scratch::Scratch::new("env-remove-on-exit");
        let env = crate::repo_root().join("tools/env.sh");
        let folder = scratch.0.join("run");
        let marker = scratch.0.join("cleaned");
        let run_said = |call: &str, body: &str| {
            std::fs::create_dir_all(&folder).unwrap();
            let _ = std::fs::remove_file(&marker);
            let script = format!("set -euo pipefail\nsource \"$1\"\nfolder=\"$2\" marker=\"$3\"\n{call}\n{body}\n");
            let output = std::process::Command::new("bash").arg("-c").arg(script).arg("bash").arg(&env).arg(&folder).arg(&marker).output().unwrap();
            (output.status.code(), folder.exists(), marker.exists(), String::from_utf8_lossy(&output.stderr).trim_end().to_string())
        };
        let run = |cleanup: Option<&str>, body: &str| {
            let call = match cleanup {
                Some(cleanup) => format!("tidy() {{ {cleanup}; }}\ncraftbridge_remove_on_exit \"$folder\" tidy"),
                None => "craftbridge_remove_on_exit \"$folder\"".to_string(),
            };
            let (code, left, cleaned, _) = run_said(&call, body);
            (code, left, cleaned)
        };
        assert_eq!(run(None, "echo \"$craftbridge_no_such_variable\"\ncraftbridge_passed=1"), (Some(1), false, false), "stopped by an unset variable");
        assert_eq!(
            run(None, "f() { echo \"$craftbridge_no_such_variable\"; }\nif f; then :; fi\ncraftbridge_passed=1"),
            (Some(1), false, false),
            "inside a test"
        );
        assert_eq!(run(None, "true"), (Some(1), false, false), "ended without saying it passed");
        assert_eq!(run(None, "exit 64"), (Some(64), false, false), "an exit of its own");
        assert_eq!(run(None, "sh -c 'exit 2'\ncraftbridge_passed=1"), (Some(2), false, false), "a failure set -e stops on");
        assert_eq!(run(None, "craftbridge_passed=1"), (Some(0), false, false), "finished");
        let tidy = Some("[ -d \"$folder\" ] && touch \"$marker\"");
        assert_eq!(run(tidy, "craftbridge_passed=1"), (Some(0), false, true), "the cleanup runs before the folder goes, and a pass stays one");
        assert_eq!(
            run(tidy, "echo \"$craftbridge_no_such_variable\"\ncraftbridge_passed=1"),
            (Some(1), false, true),
            "the cleanup runs after an unset variable"
        );
        assert_eq!(run(tidy, "exit 64"), (Some(64), false, true), "the cleanup runs after an exit of its own, which keeps its status");
        assert_eq!(run(Some("false"), "craftbridge_passed=1"), (Some(1), false, false), "a cleanup that fails fails the run");
        assert_eq!(run(Some("echo \"$craftbridge_no_such_variable\""), "craftbridge_passed=1"), (Some(1), false, false), "a cleanup an unset variable stops");
        assert_eq!(run(Some("false"), "exit 64"), (Some(64), false, false), "a failed cleanup keeps a failure's own status");
        let stops = Some("false\ntouch \"$marker\"");
        assert_eq!(run(stops, "craftbridge_passed=1"), (Some(1), false, false), "a cleanup stops at its first failing command, which fails the run");
        assert_eq!(run(stops, "f() { exit 0; }\nif f; then :; fi"), (Some(1), false, false), "and so it does when the script ended inside a test");
        let kept = folder.join("kept");
        assert_eq!(
            run(None, "mkdir \"$folder/kept\"\ntouch \"$folder/kept/file\"\nchmod 500 \"$folder/kept\"\ncraftbridge_passed=1"),
            (Some(1), true, false),
            "a folder that will not go fails the run"
        );
        std::fs::set_permissions(&kept, std::fs::Permissions::from_mode(0o700)).unwrap();
        std::fs::remove_dir_all(&folder).unwrap();
        let second = scratch.0.join("run.second");
        assert_eq!(
            run_said("craftbridge_remove_on_exit \"$folder\"", "mkdir \"$folder.second\"\ncraftbridge_remove_on_exit \"$folder.second\"\ncraftbridge_passed=1"),
            (
                Some(1),
                false,
                false,
                format!(
                    "bash: craftbridge_remove_on_exit is called once a run, and {} is this run's folder: make {} inside it",
                    folder.display(),
                    second.display()
                )
            ),
            "a second folder is refused"
        );
        assert!(!second.exists(), "the refused folder goes too");
        assert_eq!(
            run_said("craftbridge_remove_on_exit \"$folder\" untidy", "craftbridge_passed=1"),
            (Some(1), false, false, "bash: craftbridge_remove_on_exit names the cleanup untidy, which is no function".to_string()),
            "a cleanup that names no function is refused"
        );
    }

    /// The stand-in `cargo` the tests below start a builder with, first on its PATH, and the `xtask` it
    /// builds: one script, which answers as the tool its own name says, so a call is recorded as that tool
    /// and its first word (`cargo build`, `xtask pins`). Told a call to stand on
    /// (`CRAFTBRIDGE_STANDIN_STEP`), it walks every other call as the real tool would leave a builder to go
    /// on: a build leaves this script as the xtask binary under the `--target-dir` it is given, an ndk build
    /// writes the library under its `-o` folder for each `-t` target, and `xtask pins` and `xtask sdk-library`
    /// answer in the shapes xtask answers, so the script's own parsing is what runs; each walked call is
    /// recorded as `ran <call>`, and beside the record its own words and the flags each target's compiler is
    /// given (`<record>.<call>`). Told nothing, it stands on every call, which is the first.
    /// Everything a standing call would signal through stands before the record it writes of starting — its
    /// own trap, and the sleep and neighbour it starts as its children and names through its own handles —
    /// so a builder that reads that record and ends the build the moment it sees it finds a build able to
    /// answer, not one still on the default dispositions of a fresh process. It stands by waiting on its own
    /// bounded sleep; if anything signals it, its own trap writes that it was ended and it writes nothing
    /// after that, ends the sleep it started through its own handle, waits for its neighbour, and ends with
    /// the status `CRAFTBRIDGE_STANDIN_ENDED` names (143 by default) — so a record that runs past
    /// `terminated` is a stand-in that was never signalled and ran to its own bound, and a script that left
    /// it running would end before its own record was finished. Given an exit status to stand in for,
    /// nothing stands to be ended: the standing call records its own start, which is what a script's run
    /// was, and takes that status, which is how a step that fails, and a script that is never stopped, are
    /// pinned.
    const STANDING_CARGO: &str = r#"#!/usr/bin/env bash
rec="$CRAFTBRIDGE_STANDIN_RECORD"
call="$(basename "$0") ${1:-}"
if [ -n "${CRAFTBRIDGE_STANDIN_STEP:-}" ] && [ "$call" != "$CRAFTBRIDGE_STANDIN_STEP" ]; then
  echo "ran $call" >> "$rec"
  last="" dir="" out="" targets=""
  for word in "$@"; do
    case "$last" in
      --target-dir) dir="$word" ;;
      -o) out="$word" ;;
      -t) targets="$targets $word" ;;
    esac
    last="$word"
  done
  case "$call" in
    "cargo build") mkdir -p "$dir/debug" && cp "$0" "$dir/debug/xtask" ;;
    "cargo ndk")
      for target in $targets; do mkdir -p "$out/$target" && : > "$out/$target/libstandin.so"; done
      ;;
    "xtask pins") printf '%s\n' rust-target=aarch64-apple-ios{,-sim} {rust,android}-target={aarch64,x86_64}-linux-android android-compileSdk=35 android-minSdk=26 android-buildTools=35.0.0 jdk=17 ;;
    "xtask sdk-library") printf '%s\n' package=craftbridge-standin android-file=libstandin.so ;;
  esac
  { echo "$*"; env | grep '^CARGO_TARGET_.*_RUSTFLAGS=' | sort; } > "$rec.$call"
  exit 0
fi
if [ -n "${CRAFTBRIDGE_STANDIN_EXIT:-}" ]; then
  echo "started $call" >> "$rec"
  exit "$CRAFTBRIDGE_STANDIN_EXIT"
fi
neighbour_pid=""
if [ -n "${CRAFTBRIDGE_STANDIN_NEIGHBOUR:-}" ]; then
  bash "$CRAFTBRIDGE_STANDIN_NEIGHBOUR" &
  neighbour_pid=$!
fi
sleep 30 &
sleep_pid=$!
trap 'echo terminated >> "$rec"; kill "$sleep_pid" 2>/dev/null || :; wait "$sleep_pid" 2>/dev/null || :; if [ -n "$neighbour_pid" ]; then wait "$neighbour_pid" 2>/dev/null || :; fi; exit "${CRAFTBRIDGE_STANDIN_ENDED:-143}"' TERM INT HUP
echo "started $call" >> "$rec"
wait "$sleep_pid"
echo ended-on-own-bound >> "$rec"
"#;

    /// The neighbour the stand-in starts as its own child, so it sits in the script's process group:
    /// whatever signal reaches it, whatever it names, it records that it was signalled and ends; a
    /// neighbour left the whole minute writes that nothing ever touched it. It is the witness that a
    /// script signals only the process it started and nothing that merely shares the way out.
    const STANDING_NEIGHBOUR: &str = r#"#!/usr/bin/env bash
m="$CRAFTBRIDGE_STANDIN_MARKER"
trap 'printf "signalled\n" > "$m.pending"; mv "$m.pending" "$m"; exit 143' TERM INT HUP
sleep 1
printf "alive\n" > "$m.pending"; mv "$m.pending" "$m"
"#;

    /// A run of the shared guard itself, written by the test below: `tools/env.sh` sourced as a builder
    /// sources it, one guarded run of the stand-in cargo, and a probe standing in the shell's `trap`
    /// builtin so the guarded run's first arming of a TERM handler carries the script's own cancellation
    /// with it. The handoff between a launch and its arming is far shorter than any signal aimed from
    /// outside can land inside, and this is the one moment of it a run can stand at exactly: the arming
    /// itself. An arming that finds the child already recorded, through the guard's own local reached by
    /// bash's dynamic scope, says the run launched before it armed — the cancellation it delivers then
    /// lands ahead of any handler, on the default disposition, and the build it started runs on; an
    /// arming that finds no child yet stands the handler first, so the cancellation is kept until the
    /// guard holds a child to answer it with. The record line the script writes after the guarded run
    /// returns pins that a cancelled run ended the script, and never carried on as a build that finished.
    const GUARDED_LAUNCH_RUN: &str = r#"#!/usr/bin/env bash
set -euo pipefail
source "$CRAFTBRIDGE_ENV_SH"
craftbridge_launch_probe_done=""
trap() {
  local craftbridge_probe_sigs=" $* "
  if [ "${1:-}" != "-" ] && [ -z "$craftbridge_launch_probe_done" ]; then
    case "$craftbridge_probe_sigs" in
      *" TERM "*)
        craftbridge_launch_probe_done=1
        if [ -z "${craftbridge_guard_child:-}" ]; then
          builtin trap "$@"
        fi
        kill -TERM $$
        return
        ;;
    esac
  fi
  builtin trap "$@"
}
guarded_build() {
  exec "$CRAFTBRIDGE_STANDIN_CARGO" build --stand-in
}
craftbridge_guarded_run guarded_build
echo "guard returned" >> "$CRAFTBRIDGE_STANDIN_RECORD"
"#;

    /// One scratch of a builder run under its stand-in: the record the stand-in cargo writes as it
    /// starts and ends, and the marker the neighbour writes as its last act, so either standing is
    /// the fact itself and not a snapshot taken around it.
    struct StoppedBuildStandin {
        scratch: crate::scratch::Scratch,
        record: std::path::PathBuf,
        marker: std::path::PathBuf,
    }

    impl StoppedBuildStandin {
        fn new(tag: &str) -> Self {
            let scratch = crate::scratch::Scratch::new(tag);
            scratch.program("bin/cargo", STANDING_CARGO);
            scratch.write("neighbour.sh", STANDING_NEIGHBOUR);
            let record = scratch.0.join("cargo-saw");
            let marker = scratch.0.join("neighbour-was");
            Self { scratch, record, marker }
        }

        /// The same stand-ins, and a copy of the tree a builder runs in whole: its scripts and the files
        /// of `tools/` they read, an empty `rust/`, a stand-in `rustc` that names the host, a stand-in
        /// `cargo-ndk` for the Android builder's check that one is installed, and a stand-in NDK of the major
        /// `tools/env.sh` pins, read by running the shell that sets it, holding the one `llvm-readelf` the
        /// script finds. A run in the copy writes its libraries and its run folder there alone, and the work
        /// tree keeps every byte.
        fn walking(tag: &str) -> Self {
            let standin = Self::new(tag);
            let tools = crate::repo_root().join("tools");
            for name in ["build-android.sh", "build-xcframework.sh", "answers.sh", "env.sh", "refused-switches.tsv"] {
                standin.scratch.write(&format!("tree/tools/{name}"), std::fs::read(tools.join(name)).unwrap());
            }
            standin.scratch.mkdir("tree/rust");
            standin.scratch.program("bin/cargo-ndk", "#!/bin/sh\nexit 0\n");
            standin.scratch.program("bin/rustc", "#!/bin/sh\necho standin-host\n");
            let major = craftbridge_process::output_of(
                std::process::Command::new("bash").args(["-c", "source \"$1\" && printf %s \"$CRAFTBRIDGE_NDK_MAJOR\"", "bash"]).arg(tools.join("env.sh")),
            )
            .unwrap();
            let major = String::from_utf8(major.stdout).unwrap();
            assert!(!major.is_empty(), "tools/env.sh names no NDK major");
            standin.scratch.write(&format!("android/ndk/{major}.0/toolchains/llvm/prebuilt/host/bin/llvm-readelf"), "");
            standin
        }

        /// The cleared environment every stand-in run starts on: nothing below what a bare build run
        /// needs — its PATH leads at the stand-in cargo — and the record and marker the stand-ins
        /// write through, so a fact is a standing file and never a snapshot taken around a running one.
        fn cleared(&self, bash: &std::path::Path, script: &std::path::Path) -> std::process::Command {
            let mut command = std::process::Command::new(bash);
            command
                .arg(script)
                .env_clear()
                .env("PATH", format!("{}:/usr/bin:/bin", self.scratch.0.join("bin").display()))
                .env("HOME", std::env::var_os("HOME").unwrap())
                .env("TMPDIR", &self.scratch.0)
                .env("CRAFTBRIDGE_STANDIN_RECORD", &self.record)
                .env("CRAFTBRIDGE_STANDIN_NEIGHBOUR", self.scratch.0.join("neighbour.sh"))
                .env("CRAFTBRIDGE_STANDIN_MARKER", &self.marker);
            command
        }

        /// Run `tools/<script>` under `bash` with the stand-ins: the cleared ground every stand-in run
        /// starts on, and a start in a process group of its own, so the only processes that group ever
        /// holds are its own children and the test's own handle leads the group; a fault in how the
        /// script signals reaches nothing the test did not start. How long the stand-in's bound or a
        /// neighbour is given to answer is bounded by the stand-ins themselves, never by a sleep here.
        fn start(&self, bash: &std::path::Path, script: &str, build_exit: Option<u8>) -> std::process::Child {
            Self::spawned(self.cleared(bash, &crate::repo_root().join("tools").join(script)), build_exit)
        }

        /// Run the copy's `tools/<script>` with `args`, as [`Self::start`] runs the work tree's, its
        /// stand-ins walking every call but `step`, which stands, or takes `exit` when one is given; a
        /// standing step ended by a signal ends with [`STEP_ENDED_WITH`]. Its home folder is `<scratch>/home`,
        /// which is not there.
        fn walk(&self, bash: &std::path::Path, script: &str, args: &[&str], step: &str, exit: Option<u8>) -> std::process::Child {
            let mut command = self.cleared(bash, &self.scratch.0.join("tree/tools").join(script));
            command
                .args(args)
                .env("HOME", self.scratch.0.join("home"))
                .env("ANDROID_HOME", self.scratch.0.join("android"))
                .env("CRAFTBRIDGE_STANDIN_STEP", step)
                .env("CRAFTBRIDGE_STANDIN_ENDED", STEP_ENDED_WITH.to_string());
            Self::spawned(command, exit)
        }

        /// Start `command` in a process group of its own, its standing call taking `exit` when one is given.
        fn spawned(mut command: std::process::Command, exit: Option<u8>) -> std::process::Child {
            use std::os::unix::process::CommandExt;
            if let Some(exit) = exit {
                command.env("CRAFTBRIDGE_STANDIN_EXIT", exit.to_string());
            }
            command.process_group(0);
            command.spawn().unwrap()
        }

        /// Run a script the test wrote itself, on the same cleared ground and the same process group
        /// of its own, plus the two paths only such a script needs: the gate's own shell to source and
        /// the stand-in cargo to exec.
        fn start_scratch(&self, bash: &std::path::Path, script: &str) -> std::process::Child {
            use std::os::unix::process::CommandExt;
            let mut command = self.cleared(bash, &self.scratch.0.join(script));
            command
                .env("CRAFTBRIDGE_STANDIN_CARGO", self.scratch.0.join("bin").join("cargo"))
                .env("CRAFTBRIDGE_ENV_SH", crate::repo_root().join("tools").join("env.sh"));
            command.process_group(0);
            command.spawn().unwrap()
        }

        /// Run `tools/<script>` to the middle of its build and end it there: the stand-in's own record
        /// showing the build started is the point the ending signal goes out — so the signal always
        /// falls on a standing build, never before the script got there, and the wait that follows is
        /// paced by the ending itself, not by a sleep here — sent through the test's own handle alone,
        /// and answered with the script's status once it has ended.
        fn ended_under(&self, bash: &std::path::Path, script: &str) -> std::process::ExitStatus {
            self.ended(self.start(bash, script, None), script)
        }

        /// End `child`, a run of the test's own, once its stand-in stands, through the test's own handle
        /// alone, and answer with the status it ended by; `shown` is how a failure names the run.
        fn ended(&self, mut child: std::process::Child, shown: &str) -> std::process::ExitStatus {
            assert!(craftbridge_process::poll_until(std::time::Duration::from_secs(30), || self.standing()), "{shown}: the stand-in never stood");
            let sent = craftbridge_process::output_of(std::process::Command::new("kill").args(["-s", "TERM", &child.id().to_string()])).unwrap();
            assert!(
                sent.status.success(),
                "{shown}: the ending signal did not reach the run the test started: {}",
                String::from_utf8_lossy(&sent.stderr).trim()
            );
            child.wait().unwrap()
        }

        /// Has the stand-in cargo started the build the script asked it for? The test signals only
        /// once this answers, so the signal always falls mid-build, never before the script got there.
        fn started(&self) -> bool {
            self.record_lines().first().is_some_and(|line| line.starts_with("started "))
        }

        /// Does the stand-in's record stand on its start and nothing after it: the build wrote that it
        /// started, and has ended since by neither its own trap nor its own bound? A run that answered a
        /// cancellation early leaves either no record at all — the build ended before it could write one —
        /// or a record the stand-in itself finished; only a build no one ever ended is left standing on
        /// its start.
        fn standing(&self) -> bool {
            self.record_lines().last().is_some_and(|line| line.starts_with("started "))
        }

        fn record_lines(&self) -> Vec<String> {
            std::fs::read_to_string(&self.record).map(|text| text.lines().map(str::to_string).collect()).unwrap_or_default()
        }

        /// What the neighbour wrote as it ended, once it has ended: its marker is renamed into place
        /// in that last act, so standing is the whole note and never half of it.
        fn neighbour_note(&self) -> Option<String> {
            std::fs::read_to_string(&self.marker).ok().map(|note| note.trim().to_string())
        }
    }

    /// A builder sent SIGTERM in the middle of its cargo leaves no cargo of its own running, and it is
    /// the stand-in's own record that says so: the trap in the script signalled the one build it started,
    /// the stand-in wrote that it was ended and wrote nothing after, and the script ended only then, with
    /// the status that ending built answered with. The proof that the script waited for its build to
    /// finish ending is order itself: the test reads the record only after the script's own handle has
    /// ended, and a record ended where a signalled stand-in ends it could only be written by a stand-in
    /// that was signalled, ended, and waited for by the script that ended it. Every builder runs the case,
    /// under every bash the machine runs the gate's scripts under, and fails by the builder's own name.
    #[test]
    fn a_script_ended_during_its_build_ends_the_build_it_started() {
        for script in ["build-android.sh", "build-xcframework.sh"] {
            for bash in the_bashes_the_gate_runs_under() {
                let standin = StoppedBuildStandin::new("ended-build");
                let status = standin.ended_under(&bash, script);
                assert_eq!(
                    status.code(),
                    Some(143),
                    "{script} under {}: the script was ended while its build was standing and must end once that build has ended with the status it ended by",
                    bash.display()
                );
                let lines = standin.record_lines();
                assert_eq!(
                    lines.last().map(String::as_str),
                    Some("terminated"),
                    "{script} under {}: the stand-in cargo records that it was ended, and writes nothing after — the build outlived the script instead: {:?}",
                    bash.display(),
                    lines
                );
            }
        }
    }

    /// The one process a builder ends is the one it started: the neighbour the stand-in started shares
    /// the script's process group but no handle the script holds, and a script that signals wider than
    /// its own build is written down by the neighbour as one. Passing is the neighbour ending untouched,
    /// which is the only note a never-signalled neighbour writes.
    #[test]
    fn a_script_ended_during_its_build_signals_only_the_build_it_started() {
        for script in ["build-android.sh", "build-xcframework.sh"] {
            for bash in the_bashes_the_gate_runs_under() {
                let standin = StoppedBuildStandin::new("ended-build-signals");
                standin.ended_under(&bash, script);
                let note = standin.neighbour_note();
                assert_eq!(
                    note.as_deref(),
                    Some("alive"),
                    "{script} under {}: nothing but the build the script started was signalled, and the neighbour standing beside it was {:?}",
                    bash.display(),
                    note
                );
            }
        }
    }

    /// A build that is not stopped behaves as it does today: the guarded run is invisible to it — the
    /// script ends as its build ends, with the build's own status, having run it. The status here is
    /// one no earlier step of either builder answers with, so only the build's own ending carries it
    /// out of the script, and the stand-in's own record says the build was reached and run.
    #[test]
    fn a_script_not_ended_during_its_build_ends_with_its_build_s_exit_status() {
        for script in ["build-android.sh", "build-xcframework.sh"] {
            for bash in the_bashes_the_gate_runs_under() {
                let standin = StoppedBuildStandin::new("unstopp-build");
                let mut child = standin.start(&bash, script, Some(23));
                let status = child.wait().unwrap();
                assert_eq!(
                    status.code(),
                    Some(23),
                    "{script} under {}: the script must end with the status its build ends by, as an unguarded run does",
                    bash.display()
                );
                assert!(
                    standin.started(),
                    "{script} under {}: the status the script ended by can be only the build's, so the build must have run",
                    bash.display()
                );
            }
        }
    }

    /// The status a standing step's stand-in ends by when it is signalled, which nothing else in a run ends
    /// by: a script that ends by it has it from that step's own end, which it waited for.
    const STEP_ENDED_WITH: u8 = 171;

    /// Each builder's steps that start a process, in order, as the stand-ins record them: today's steps,
    /// written out so a run that is never stopped is held to them, and so a stop is aimed at each in turn.
    const BUILDER_STEPS: [(&str, &[&str]); 2] = [
        ("build-android.sh", &["cargo build", "xtask pins", "xtask sdk-library", "cargo ndk", "xtask android-library", "xtask generate"]),
        ("build-xcframework.sh", &["cargo build", "xtask pins", "xtask generate", "xtask xcframework"]),
    ];

    /// A builder sent SIGTERM during any step that starts a process ends that step's process, waits for it,
    /// and signals nothing else: the script ends with the status the step's stand-in ended by, which it can
    /// have only from that process's own end; the stand-in's record ends where its trap ends it, so it wrote
    /// nothing after; and the neighbour it started beside it, in the script's own process group, was never
    /// signalled. Every step of each builder is stopped in turn, under every bash the gate runs, and a step
    /// run outside the guard fails by the builder's and the step's names.
    #[test]
    fn a_builder_stopped_during_a_step_ends_that_step_s_process_waits_for_it_and_signals_nothing_else() {
        for (script, steps) in BUILDER_STEPS {
            for step in steps {
                for bash in the_bashes_the_gate_runs_under() {
                    let shown = format!("{script} under {}, stopped during its {step} step", bash.display());
                    let standin = StoppedBuildStandin::walking("stopped-step");
                    let status = standin.ended(standin.walk(&bash, script, &[], step, None), &shown);
                    assert_eq!(status.code(), Some(STEP_ENDED_WITH.into()), "{shown}: the script must end with the status that step's process ended by");
                    let lines = standin.record_lines();
                    let ending = [format!("started {step}"), "terminated".to_string()];
                    assert_eq!(
                        lines.get(lines.len().saturating_sub(2)..),
                        Some(&ending[..]),
                        "{shown}: that step's process was ended and wrote nothing after: {lines:?}"
                    );
                    assert_eq!(standin.neighbour_note().as_deref(), Some("alive"), "{shown}: nothing but that step's process may be signalled");
                }
            }
        }
    }

    /// What each builder of a file that ships asks of the build it starts, and every flag it hands a target's
    /// compiler. All of them name the sources by no home folder. The Android builder asks for the one kind of
    /// library the AAR holds, its relative relocations packed as API 29 reads them and the aarch64 one with its
    /// CPU feature, and the iOS device's slice is built for its CPU target: Cargo reads a target's flags from one
    /// variable, so a flag set beside these would take their place without a word. The built files show it, but
    /// only once somebody has made the release builds, which no stage of the gate does; this holds what the
    /// builders ask for in every run of the tests.
    #[test]
    fn each_builder_of_what_ships_hands_every_target_all_its_flags() {
        let packed = "-C link-arg=-Wl,--pack-dyn-relocs=relr,--use-android-relr-tags";
        let android = [("AARCH64_LINUX_ANDROID", format!(" {packed} -C target-feature=+fp16")), ("X86_64_LINUX_ANDROID", format!(" {packed}"))];
        let ios = [("AARCH64_APPLE_IOS", " -C target-cpu=apple-a12".to_string()), ("AARCH64_APPLE_IOS_SIM", String::new())];
        let ndk = "ndk -t aarch64-linux-android -t x86_64-linux-android -o ../android/sdk/effects/src/main/jniLibs \
                   rustc --release --locked -p craftbridge-standin --crate-type cdylib";
        let answers = "build --package craftbridge-effects-conformance --release --locked --target standin-host --target-dir ";
        for (script, args, step, asked, targets) in [
            ("build-android.sh", &["--keep-bindings"][..], "cargo ndk", ndk, &android[..]),
            ("build-xcframework.sh", &["--keep-bindings"][..], "xtask xcframework", "xcframework", &[&ios[..], &android[..]].concat()[..]),
            ("answers.sh", &[][..], "cargo build", answers, &[("STANDIN_HOST", String::new())][..]),
        ] {
            for bash in the_bashes_the_gate_runs_under() {
                let shown = format!("{script} under {}", bash.display());
                let standin = StoppedBuildStandin::walking("asked-flags");
                let status = standin.walk(&bash, script, args, "no call a builder makes", None).wait().unwrap();
                assert_eq!(status.code(), Some(0), "{shown}");
                let home = standin.scratch.0.join("home").display().to_string();
                let sources = format!("--remap-path-prefix={home}=~ --remap-path-prefix={home}/.cargo=/cargo --remap-path-prefix={home}/.rustup=/rustup");
                let flags: Vec<_> = targets.iter().map(|(target, own)| format!("CARGO_TARGET_{target}_RUSTFLAGS={sources}{own}")).collect();
                let said = std::fs::read_to_string(standin.record.with_extension(step)).unwrap();
                let (call, given) = said.split_once('\n').unwrap();
                assert!(call.starts_with(asked), "{shown} asked for {call:?}");
                assert_eq!(given.lines().collect::<Vec<_>>(), flags, "{shown}");
            }
        }
    }

    /// The words that set the flags of a target and print them.
    const TARGET_FLAGS: &str = "craftbridge_target_env some-target; printf %s \"$CARGO_TARGET_SOME_TARGET_RUSTFLAGS\"";

    /// What `words` do in a script under `bash` that has sourced `tools/env.sh`, on a machine whose home, Cargo's and
    /// rustup's folders are these.
    fn shell_with_folders(bash: &std::path::Path, words: &str, [home, cargo, rustup]: [&std::path::Path; 3]) -> std::process::Output {
        let mut shell = std::process::Command::new(bash);
        shell.args(["-c", &format!("set -euo pipefail; source \"$1\"; {words}"), "bash"]).arg(crate::repo_root().join("tools/env.sh"));
        craftbridge_process::output_of(shell.env("HOME", home).env("CARGO_HOME", cargo).env("RUSTUP_HOME", rustup)).unwrap()
    }

    /// The path the compiler writes for the source of [`names_itself`] in `folder`, given `flags` as cargo reads them
    /// from a target's variable, split at each space. A line break in the name, escaped by [`names_itself`] to keep
    /// the report one line, is read back.
    fn compiled_name(scratch: &crate::scratch::Scratch, flags: &str, folder: &std::path::Path) -> String {
        let test = scratch.0.join("test");
        let mut rustc = std::process::Command::new("rustc");
        rustc.args(["--edition=2024", "--test", "--crate-name", "named", "-o"]).arg(&test).args(flags.split_whitespace()).arg(folder.join("lib.rs"));
        let built = craftbridge_process::output_of(&mut rustc).unwrap();
        assert!(built.status.success(), "{flags}: {}", String::from_utf8_lossy(&built.stderr));
        let said = String::from_utf8(craftbridge_process::output_of(std::process::Command::new(&test).arg("--nocapture")).unwrap().stdout).unwrap();
        said.lines().find_map(|line| line.strip_prefix("named ")).unwrap_or_else(|| panic!("the source names itself nowhere: {said}")).replace("\\n", "\n")
    }

    /// A source in `folder` of the scratch that says by what path it was compiled. A folder's name may hold a line
    /// break, so the path is reported with each written escaped: the report is one line, which `compiled_name` reads.
    fn names_itself(scratch: &crate::scratch::Scratch, folder: &str) {
        scratch.mkdir(folder);
        scratch.write(
            &format!("{folder}/lib.rs"),
            "pub const FILE: &str = file!();\n#[test]\nfn named() {\n    println!(\"\\nnamed {}\", FILE.replace('\\n', \"\\\\n\"));\n}\n",
        );
    }

    /// A library names its sources by no folder of the machine wherever its home, Cargo's and rustup's stand: each is
    /// renamed as it is set and as the system resolves it, since cargo writes the first and rustc may write the
    /// second, and one that lies in another stands after it, since the last flag that fits a path is the one rustc
    /// takes. A build is told of these through its flags alone, so the compiler itself is asked here what it writes.
    #[test]
    fn the_flags_of_a_target_rename_every_spelling_of_each_folder_a_source_stands_in() {
        let scratch = crate::scratch::Scratch::new("remapped");
        let real = scratch.0.canonicalize().unwrap();
        for folder in ["disk/cargo/registry", "home/dev", "home/tools/rustup/toolchains"] {
            names_itself(&scratch, folder);
        }
        let cargo = real.join("home/tools/cargo");
        std::os::unix::fs::symlink(real.join("disk/cargo"), &cargo).unwrap();
        let rustup = real.join("home/tools/rustup");
        for bash in the_bashes_the_gate_runs_under() {
            let flags = String::from_utf8(shell_with_folders(&bash, TARGET_FLAGS, [&real.join("home"), &cargo, &rustup]).stdout).unwrap();
            for (written, named) in [
                (cargo.join("registry"), "/cargo/registry"),
                (real.join("disk/cargo/registry"), "/cargo/registry"),
                (rustup.join("toolchains"), "/rustup/toolchains"),
                (real.join("home/dev"), "~/dev"),
            ] {
                let shown = format!("under {}, {} by {flags}", bash.display(), written.display());
                assert_eq!(compiled_name(&scratch, &flags, &written), format!("{named}/lib.rs"), "{shown}");
            }
        }
    }

    /// A folder whose path holds a whitespace character builds as it did before any folder was renamed, whichever of
    /// the three it is, and whichever the character: cargo splits a target's flags at a space, a tab or a line break,
    /// and half a flag stops the compiler, so that folder alone keeps its path. The run says so once, however many
    /// scripts it starts, by the variable that names the folder and never by the path. An accented letter is no
    /// whitespace, though a byte of its own stands for one in other encodings.
    #[test]
    fn a_folder_whose_path_holds_a_space_builds_under_its_own_name_and_the_run_says_so_once() {
        let scratch = crate::scratch::Scratch::new("spaced");
        let real = scratch.0.canonicalize().unwrap();
        let folders = [("HOME", "~"), ("CARGO_HOME", "/cargo"), ("RUSTUP_HOME", "/rustup")];
        let nested = "\"$BASH\" -c 'source \"$1\"; craftbridge_refuse_switches' bash \"$1\"";
        let words = format!("craftbridge_refuse_switches; {nested}; {TARGET_FLAGS}");
        for bash in the_bashes_the_gate_runs_under() {
            for space in [' ', '\t', '\n'] {
                for (spaced, _) in folders {
                    let named = |variable: &str| format!("{variable}{}", if variable == spaced { format!("{space}à{space}b") } else { "-à".to_string() });
                    let [home, cargo, rustup] = folders.map(|(variable, _)| real.join(named(variable)));
                    folders.iter().for_each(|(variable, _)| names_itself(&scratch, &named(variable)));
                    let ran = shell_with_folders(&bash, &words, [&home, &cargo, &rustup]);
                    let (flags, told) = (String::from_utf8(ran.stdout).unwrap(), String::from_utf8(ran.stderr).unwrap());
                    let shown = format!("a space in {spaced} under {}: {told}", bash.display());
                    assert!(ran.status.success(), "{shown}");
                    for (variable, name) in folders {
                        let folder = real.join(named(variable));
                        let expected = if variable == spaced { folder.display().to_string() } else { name.to_string() };
                        assert_eq!(compiled_name(&scratch, &flags, &folder), format!("{expected}/lib.rs"), "{shown}");
                    }
                    assert_eq!(told.lines().count(), 1, "{shown}");
                    assert!(told.starts_with(&format!("bash: a space in the path of {spaced}: ")), "{shown}");
                    assert!(!told.contains(real.to_str().unwrap()), "{shown}");
                }
            }
        }
    }

    /// A builder that is never stopped runs today's steps, in today's order, and ends as they do: it passes
    /// when every step passes, `--keep-bindings` leaving out the regeneration alone, and a step that fails
    /// ends the script with that step's own status, no step after it running.
    #[test]
    fn a_builder_never_stopped_runs_today_s_steps_in_order_and_ends_with_their_status() {
        for (script, steps) in BUILDER_STEPS {
            let kept: Vec<&str> = steps.iter().copied().filter(|step| *step != "xtask generate").collect();
            for bash in the_bashes_the_gate_runs_under() {
                for (args, walked) in [(&[][..], steps.to_vec()), (&["--keep-bindings"][..], kept.clone())] {
                    let shown = format!("{script} {} under {}", args.join(" "), bash.display());
                    let standin = StoppedBuildStandin::walking("walked-steps");
                    let status = standin.walk(&bash, script, args, "no call a builder makes", None).wait().unwrap();
                    assert_eq!(status.code(), Some(0), "{shown}: every step passed, so the script passes");
                    let ran: Vec<String> = walked.iter().map(|step| format!("ran {step}")).collect();
                    assert_eq!(standin.record_lines(), ran, "{shown}");
                }
                let failing = steps[steps.len() - 2];
                let shown = format!("{script} under {}, its {failing} step failing", bash.display());
                let standin = StoppedBuildStandin::walking("failed-step");
                let status = standin.walk(&bash, script, &[], failing, Some(3)).wait().unwrap();
                assert_eq!(status.code(), Some(3), "{shown}: the script ends with the status of the step that failed");
                let mut ran: Vec<String> = steps.iter().take_while(|step| **step != failing).map(|step| format!("ran {step}")).collect();
                ran.push(format!("started {failing}"));
                assert_eq!(standin.record_lines(), ran, "{shown}: no step after the one that failed runs");
            }
        }
    }

    /// A script ended at the very launching of its build, while the run held a started build but no
    /// answer to cancellation standing yet, still ends the build it started. The script cannot be ended
    /// at that handoff from outside — the handoff is shorter than any signal aimed from outside can land
    /// inside — so `GUARDED_LAUNCH_RUN` cancels itself at the guard's first arming of a TERM handler,
    /// the one moment of the handoff a run can stand at exactly, and the guard's own local says from
    /// which side of it the arming was reached: after the launch, the cancellation lands on the default
    /// disposition and the stand-in cargo runs on past the script's end; before it, the handler stands
    /// first and the kept cancellation ends the launched build before its start record is even written.
    /// Either way the script must end as one its cancellation ended, never carry on past the run.
    #[test]
    fn a_script_ended_as_its_build_launches_ends_the_build_it_started() {
        for bash in the_bashes_the_gate_runs_under() {
            let standin = StoppedBuildStandin::new("ended-launch");
            standin.scratch.write("guarded-run.sh", GUARDED_LAUNCH_RUN);
            let mut child = standin.start_scratch(&bash, "guarded-run.sh");
            let status = child.wait().unwrap();
            assert_eq!(
                status.code(),
                Some(143),
                "guarded-run.sh under {}: a run cancelled as its build launched must end as a run its cancellation ended, its build answered first",
                bash.display()
            );
            assert!(
                !craftbridge_process::poll_until(std::time::Duration::from_secs(2), || standin.standing()),
                "guarded-run.sh under {}: the build the script launched outlived the script, which ended without ending it",
                bash.display()
            );
            assert!(
                standin.record_lines().iter().all(|line| line != "guard returned"),
                "guarded-run.sh under {}: a run cancelled as its build launched must not return as a build that ran to its end",
                bash.display()
            );
        }
    }

    /// A run of the guard standing its late cancellation, written by the test below: the stand-in
    /// cargo here ends at once on its own bound, so the guard's normal wait is what ends the guarded
    /// run, and the script's own `wait` stands where that wait returns — that moment, the build
    /// waited off and the handler still armed, is the window itself, and a cancellation aimed from
    /// outside is far too late to land inside it. The one such cancellation the run can stand at
    /// exactly is its own: the `wait` answer carries a TERM to the script the instant its own wait
    /// has returned, when the waited-off build's number is the system's to hand to anyone and no
    /// longer the script's to signal. The handler's `kill` stands recorded, not signalled: a handler
    /// that reached for the saved number after the reap writes that down by name, and a handler that
    /// signals nothing writes nothing. `guard returned` says the run carried on as one never ended,
    /// which a run cancelled on its way out never may.
    const LATE_CANCEL_RUN: &str = r#"#!/usr/bin/env bash
set -euo pipefail
source "$CRAFTBRIDGE_ENV_SH"
craftbridge_late_probe_done=""
export CRAFTBRIDGE_STANDIN_EXIT=0
kill() {
  echo "late-handler signals $*" >> "$CRAFTBRIDGE_STANDIN_RECORD"
}
wait() {
  local craftbridge_late_rc=0
  builtin wait "$@" || craftbridge_late_rc=$?
  if [ -z "$craftbridge_late_probe_done" ]; then
    craftbridge_late_probe_done=1
    builtin kill -TERM $$
  fi
  return "$craftbridge_late_rc"
}
guarded_build() {
  exec "$CRAFTBRIDGE_STANDIN_CARGO" build --stand-in
}
craftbridge_guarded_run guarded_build
echo "guard returned" >> "$CRAFTBRIDGE_STANDIN_RECORD"
"#;

    /// A cancel that lands after the guard has waited its build off signals nothing. The wait that
    /// reaped the build took its number off the shell's own job list as it returned, and the system
    /// may hand that number to a process this script never started; a handler that signals what it
    /// saved then signals somebody else's build. The window sits between that wait and the taking
    /// back of the traps, and closes only when there is no standing after the reap the handler can
    /// signal through at all — so it stands open before the fix, whatever it is saved to name.
    #[test]
    fn a_cancel_late_after_the_build_was_waited_off_signals_nothing() {
        for bash in the_bashes_the_gate_runs_under() {
            let standin = StoppedBuildStandin::new("late-cancel");
            standin.scratch.write("late-cancel.sh", LATE_CANCEL_RUN);
            let mut child = standin.start_scratch(&bash, "late-cancel.sh");
            child.wait().unwrap();
            let lines = standin.record_lines();
            assert!(
                lines.first().is_some_and(|line| line.starts_with("started ")),
                "late-cancel.sh under {}: the build must have run, and been waited off, before the late cancel stands the handler: {:?}",
                bash.display(),
                lines
            );
            assert!(
                lines.iter().all(|line| !line.starts_with("late-handler signals")),
                "late-cancel.sh under {}: a cancel landing after the guard waited its build off may signal nothing — the waited-off build's number is no longer this script's to signal: {:?}",
                bash.display(),
                lines
            );
            assert!(
                lines.iter().all(|line| line != "guard returned"),
                "late-cancel.sh under {}: a run its cancellation ended on the way out must end as one, not return as a build that finished: {:?}",
                bash.display(),
                lines
            );
        }
    }

    /// The one reading of the builders' shared option, `craftbridge_regenerates_bindings` in
    /// `tools/env.sh`, answers `yes` when bare — a build regenerates the committed bindings, which is how
    /// a generation overwrites a hand edit the `generated` stage then finds — and `no` for `--keep-bindings`
    /// and for nothing else, which is how a release leaves the bindings it tags as they stand. The usage
    /// exit is the scripts' own, pinned where they are run; the yes and the no are pinned here because they
    /// are what a builder consumes, and a reading that mixed the two words up would otherwise leave every
    /// builder and the release passing while editing a tree it meant to leave whole.
    #[test]
    fn the_keep_bindings_reader_answers_yes_bare_and_no_only_for_the_option() {
        let env = crate::repo_root().join("tools/env.sh");
        let ask = |args: &[&str]| {
            let output = std::process::Command::new("bash")
                .arg("-c")
                .arg("set -euo pipefail\nsource \"$1\"\nregenerate=\"$(craftbridge_regenerates_bindings \"${@:2}\")\" || exit $?\nprintf '%s\\n' \"$regenerate\"\n")
                .arg("bash")
                .arg(&env)
                .args(args)
                .output()
                .unwrap();
            (output.status.code(), String::from_utf8_lossy(&output.stdout).trim().to_string(), String::from_utf8_lossy(&output.stderr).trim().to_string())
        };
        assert_eq!(ask(&[]), (Some(0), "yes".to_string(), String::new()), "bare asks for the bindings to be regenerated");
        assert_eq!(ask(&["--keep-bindings"]), (Some(0), "no".to_string(), String::new()), "the option alone is the only call that keeps them");
        for misused in [&["--bogus"][..], &["--keep-bindings", "again"], &["--keep-bindings "]] {
            let (code, said, _) = ask(misused);
            assert_eq!(code, Some(64), "{misused:?} is refused with the usage status: {code:?} {said:?}");
        }
    }

    /// Every bash this machine can run the gate's scripts with: the one `bash` names on the search
    /// path, plus every standard place a machine's own or an installed bash sits, each file named
    /// once. The two bashes the gate meets say different things about the names a shell cannot hold
    /// that an environment hands its children: bash 5 — the hosted Linux job's — leaves them out of
    /// `compgen -e` altogether, while bash 3.2, which macOS ships at `/bin/bash`, lists them beside
    /// every other exported name, and that is the only difference between the two listings, since
    /// `compgen -e` holds exported names and nothing else. So a case that catches a drop reading its
    /// names from `compgen -e` rather than from the environment can only fail under bash 5; every
    /// case therefore runs under every bash found, and the hosted Linux job is one that always finds
    /// one. Under bash 3.2 alone no such case is writable, which is why the loop asks for more.
    fn the_bashes_the_gate_runs_under() -> Vec<std::path::PathBuf> {
        let mut candidates: Vec<std::path::PathBuf> = Vec::new();
        let path = std::env::var_os("PATH").unwrap_or_default();
        candidates.extend(std::env::split_paths(&path).map(|folder| folder.join("bash")));
        candidates.extend(["/bin/bash", "/opt/homebrew/bin/bash", "/usr/local/bin/bash"].map(std::path::PathBuf::from));
        let mut found: Vec<std::path::PathBuf> = Vec::new();
        for candidate in candidates {
            if !candidate.is_file() {
                continue;
            }
            let Ok(bash) = candidate.canonicalize() else {
                continue;
            };
            if found.contains(&bash) {
                continue;
            }
            let answer = std::process::Command::new(&bash).arg("--version").output();
            if !matches!(answer, Ok(run) if run.status.success()) {
                continue;
            }
            found.push(bash);
        }
        assert!(!found.is_empty(), "these scripts run under a bash, and none answers here");
        found
    }

    /// The `swift_test` stage hands the suite's test run its environment through `craftbridge_set_test_runner_env`,
    /// because `xcodebuild test` gives every `TEST_RUNNER_<name>` variable of its environment to the test
    /// process under `<name>`, the prefix dropped, and `simctl` gives every `SIMCTL_CHILD_<name>` to what it
    /// starts in the simulator, the boot of the run's own simulator among them: left alone, a
    /// `TEST_RUNNER_CRAFTBRIDGE_BASELINE=1` or `SIMCTL_CHILD_CRAFTBRIDGE_BASELINE=1` still exported after a
    /// measurement run asked for by hand would ask that measurement for its figures beside every other
    /// suite. What the environment holds afterwards of either prefix is exactly the `TEST_RUNNER_`
    /// assignments the run names — an inherited one of the same name gives way to the run's — and every
    /// other variable stands as it was. A name is read off the environment whole, whatever its value
    /// holds: a value with a newline or another `=` in it drops as any other does, and the run's own
    /// assignment of such a value stands as any other does. A word that is no such assignment is
    /// refused in these words, and so is an inherited variable of either prefix whose name the shell
    /// will not unset, however it is spelt — a dash, a dot, a bang or a space in it: bash hands every
    /// such one on to the tests all the same. A refusal is status 2 whether the call stands alone or
    /// opens an `&&` as the stage runs it, and what follows the call never runs. Every case runs under
    /// every bash the machine has, which `the_bashes_the_gate_runs_under` lists; no simulator is
    /// asked for, since what is judged is the environment itself.
    #[test]
    fn the_suite_run_holds_only_the_test_environment_its_stage_names() {
        let env = crate::repo_root().join("tools/env.sh");
        let started = |bash: &std::path::Path, shape: &str, caller: &[(&str, &str)], named: &[&str]| {
            let script = match shape {
                // The stage calls the helper on the left of an `&&`, where bash holds its `set -e` off:
                // a refusal must skip what runs after it, and the call's own status must stand.
                "and" => "set -euo pipefail\nsource \"$1\"\nshift\ncraftbridge_set_test_runner_env \"$@\" && printenv\nexit $?",
                _ => "set -euo pipefail\nsource \"$1\"\nshift\ncraftbridge_set_test_runner_env \"$@\"\nprintenv",
            };
            let mut command = std::process::Command::new(bash);
            command.arg("-c").arg(script).arg("bash").arg(&env).args(named);
            for (name, value) in caller {
                command.env(name, value);
            }
            let output = command.output().unwrap();
            let stdout = String::from_utf8_lossy(&output.stdout).to_string();
            let mut held: Vec<&str> = stdout.lines().filter(|line| line.starts_with("TEST_RUNNER_") || line.starts_with("SIMCTL_CHILD_")).collect();
            held.sort_unstable();
            (output.status.code(), held.join("\n"), stdout, String::from_utf8_lossy(&output.stderr).trim_end().to_string())
        };
        for bash in the_bashes_the_gate_runs_under() {
            let (code, held, all, err) = started(
                &bash,
                "direct",
                &[
                    ("TEST_RUNNER_CRAFTBRIDGE_BASELINE", "1"),
                    ("SIMCTL_CHILD_CRAFTBRIDGE_BASELINE", "1"),
                    ("TEST_RUNNER_HOME", "/the/developer/home"),
                    ("TEST_RUNNER_TMPDIR", "/the/simulator/own/temp"),
                    ("CRAFTBRIDGE_NOT_A_RUNNER_VARIABLE", "stays"),
                ],
                &["TEST_RUNNER_HOME=/the/run/sandbox", "TEST_RUNNER_CFFIXED_USER_HOME=/the/run/sandbox", "TEST_RUNNER_TMPDIR=/the/run/sandbox/tmp/"],
            );
            assert_eq!(
                (code, held.as_str(), err.as_str()),
                (Some(0), "TEST_RUNNER_CFFIXED_USER_HOME=/the/run/sandbox\nTEST_RUNNER_HOME=/the/run/sandbox\nTEST_RUNNER_TMPDIR=/the/run/sandbox/tmp/", ""),
                "the run's own assignments are all the TEST_RUNNER_ and SIMCTL_CHILD_ environment holds"
            );
            assert!(
                all.lines().any(|line| line == "CRAFTBRIDGE_NOT_A_RUNNER_VARIABLE=stays"),
                "a variable without the prefix passes through as it was:\n{all}"
            );
            let (code, held, all, err) = started(
                &bash,
                "direct",
                &[("TEST_RUNNER_B3EQ", "a=b"), ("TEST_RUNNER_B3NL", "first\nsecond"), ("B3_PLAIN", "stays")],
                &["TEST_RUNNER_HOME=/run/a=b", "TEST_RUNNER_TMP=/run/x\ny"],
            );
            assert_eq!(
                (code, held.as_str(), err.as_str()),
                (Some(0), "TEST_RUNNER_HOME=/run/a=b\nTEST_RUNNER_TMP=/run/x", ""),
                "a name reads whole however its value spells itself: an inherited value with a newline or another = in it drops, and the run's own such value stands"
            );
            assert!(all.contains("TEST_RUNNER_TMP=/run/x\ny"), "the newline in the value passes into the environment whole:\n{all}");
            assert!(all.lines().any(|line| line == "B3_PLAIN=stays"), "a variable without the prefix passes through as it was:\n{all}");
            let (code, _, _, err) = started(&bash, "direct", &[], &["TEST_RUNNER_A B=x", "TEST_RUNNER_HOME=/ok"]);
            assert_eq!(
                (code, err.lines().last().unwrap_or("")),
                (Some(2), "bash: craftbridge_set_test_runner_env takes the run's TEST_RUNNER_ assignments, and TEST_RUNNER_A B=x is none"),
                "a word whose name the shell itself will not export is refused in the same words, even beside a good word after it"
            );
            for name in ["TEST_RUNNER_A-B", "SIMCTL_CHILD_C.D", "TEST_RUNNER_A!B", "SIMCTL_CHILD_A B"] {
                let (code, held, _, err) = started(&bash, "direct", &[(name, "1"), ("TEST_RUNNER_DROPPED", "1")], &["TEST_RUNNER_ONLY=one"]);
                assert_eq!(
                    (code, held.as_str(), err.lines().last().unwrap_or("")),
                    (
                        Some(2),
                        "",
                        format!(
                            "bash: craftbridge_set_test_runner_env cannot drop the inherited {name}, a name the shell will not unset, so it would reach the tests: run again without it"
                        )
                        .as_str()
                    ),
                    "an inherited variable whose name the shell will not unset stops the run"
                );
            }
            let (code, all, _, err) = started(&bash, "and", &[("TEST_RUNNER_A-B", "1"), ("TEST_RUNNER_DROPPED", "1")], &["TEST_RUNNER_ONLY=one"]);
            assert_eq!(
                (code, all.as_str(), err.lines().last().unwrap_or("")),
                (
                    Some(2),
                    "",
                    "bash: craftbridge_set_test_runner_env cannot drop the inherited TEST_RUNNER_A-B, a name the shell will not unset, so it would reach the tests: run again without it"
                ),
                "the stage's own shape — the call on the left of an `&&` — stops on the refusal with the same status and nothing after it running"
            );
            let (code, held, _, err) = started(&bash, "direct", &[("SIMCTL_CHILD_CRAFTBRIDGE_BASELINE", "1")], &["TEST_RUNNER_ONLY=one"]);
            assert_eq!(
                (code, held.as_str(), err.as_str()),
                (Some(0), "TEST_RUNNER_ONLY=one", ""),
                "a SIMCTL_CHILD_ variable inherited with no TEST_RUNNER_ one beside it"
            );
            let (code, held, _, err) = started(&bash, "direct", &[], &["TEST_RUNNER_ONLY=one"]);
            assert_eq!((code, held.as_str(), err.as_str()), (Some(0), "TEST_RUNNER_ONLY=one", ""), "a run of its own with nothing inherited");
            let (code, held, _, err) = started(&bash, "direct", &[], &[]);
            assert_eq!((code, held.as_str(), err.as_str()), (Some(0), "", ""), "a scrub with nothing to keep leaves none");
            assert_eq!(
                started(&bash, "direct", &[], &["PATH=/nowhere"]),
                (
                    Some(2),
                    String::new(),
                    String::new(),
                    "bash: craftbridge_set_test_runner_env takes the run's TEST_RUNNER_ assignments, and PATH=/nowhere is none".to_string()
                ),
                "a word that is no TEST_RUNNER_ assignment is refused"
            );
        }
    }

    /// Why a scheme or test plan git does not track is refused: the words `tools/env.sh` says, spelled once
    /// for the stages' test and the device runner's, which pin the same refusal together.
    const LEFTOVER_SCHEME_REASON: &str = "xcodebuild reads the schemes kept there in place of the ones it generates from the tree, and runs the test plans they name, so a run would answer for what this machine's Xcode left there, not for the tree";

    /// Why a workspace or project git does not track beside the package's manifest is refused, in the words
    /// `tools/env.sh` says.
    const LEFTOVER_BUNDLE_REASON: &str = "xcodebuild opens a workspace or project beside the package's manifest in place of the package, and runs the schemes it holds or names, so a run would answer for what this machine's Xcode left there, not for the tree";

    /// Why a file left in the package's own configuration folder is refused, in the words `tools/env.sh`
    /// says: `swift build` and `xcodebuild`, as the stages and the runner call them, read that configuration
    /// when they resolve the package's dependencies.
    const LEFTOVER_CONFIG_REASON: &str = "swift build and xcodebuild read the configuration written here when they resolve the package's dependencies, fetching what they build from the source a mirror here points at in place of the one a dependency's URL names, so a run would answer for what this machine's swift package configuration left there, not for the tree";

    /// The tree a run of `tools/` answers for, in a scratch folder: copies of the scripts named, from which
    /// `tools/env.sh` takes the scratch for the repository's root, and, when it is a checkout, git ignoring the
    /// package's state folder and tracking the package's manifest as the repository does, with `tracked`
    /// added to its index too and `left` on disk beside them, never added.
    fn scratch_tree(tag: &str, scripts: &[&str], checkout: bool, tracked: &[&str], left: &[&str]) -> crate::scratch::Scratch {
        let scratch = crate::scratch::Scratch::new(tag);
        let tools = crate::repo_root().join("tools");
        for name in scripts {
            scratch.write(&format!("tools/{name}"), std::fs::read(tools.join(name)).unwrap());
        }
        for path in tracked.iter().chain(left) {
            scratch.write(path, "planted by the test, untouched by the refusal\n");
        }
        if checkout {
            crate::git::output(&scratch.0, &["init", "-q"]).unwrap();
            scratch.write(".gitignore", "/ios/sdk/.swiftpm/\n");
            scratch.write("ios/sdk/Package.swift", "// swift-tools-version: 6.0\n");
            let mut add = vec!["add", "--", "ios/sdk/Package.swift"];
            add.extend(tracked);
            crate::git::output(&scratch.0, &add).unwrap();
        }
        scratch
    }

    /// `command` set to run in `scratch` as the gate starts its scripts, with git's repository variables removed,
    /// so a run from a hook asks the checkout it is in, not the repository the hook was started for; with the
    /// scratch's own `machine` folder for the home SwiftPM takes its machine-wide configuration from, and no
    /// `SWIFTPM_MIRROR_CONFIG`, so the mirrors of the machine and the shell the tests run in decide nothing.
    fn placed_in(scratch: &crate::scratch::Scratch, command: std::process::Command) -> std::process::Command {
        let mut command = crate::git::without_callers_repository(command);
        command.current_dir(&scratch.0).env("CFFIXED_USER_HOME", scratch.0.join("machine")).env_remove("SWIFTPM_MIRROR_CONFIG");
        command
    }

    /// `command` run in `scratch` ([`placed_in`]) with the variables `env` sets; its status, its output and its
    /// error output.
    fn run_in(scratch: &crate::scratch::Scratch, command: std::process::Command, env: &[(&str, &str)]) -> (Option<i32>, String, String) {
        let output = placed_in(scratch, command).envs(env.iter().copied()).output().unwrap();
        (output.status.code(), String::from_utf8_lossy(&output.stdout).trim_end().to_string(), String::from_utf8_lossy(&output.stderr).trim_end().to_string())
    }

    /// The script that calls the helper in one of its shapes: "direct" stands alone under `set -e`, as the
    /// stages' `... || return 1` does; "and" stands on the left of an `&&`, where bash holds its `set -e` off
    /// all the same; "from-package" is called from inside the package's own folder.
    fn leftover_script(shape: &str) -> &'static str {
        match shape {
            "and" => "set -euo pipefail\nsource tools/env.sh\ncraftbridge_refuse_leftover_xcode_and_swiftpm_settings \"$@\" && echo ran after\nexit $?",
            "from-package" => {
                "set -euo pipefail\ncd ios/sdk\nsource ../../tools/env.sh\ncraftbridge_refuse_leftover_xcode_and_swiftpm_settings \"$@\"\necho ran after"
            }
            _ => "set -euo pipefail\nsource tools/env.sh\ncraftbridge_refuse_leftover_xcode_and_swiftpm_settings \"$@\"\necho ran after",
        }
    }

    /// The helper as a stage's call runs it, in a scratch tree: `bash`, the call's shape (`leftover_script`),
    /// whether the scratch is a checkout at all, what its git tracks, what was left on its disk,
    /// and the sample bundles the call names; the run's status, output and error output, whether each planted
    /// file survived, and the scratch itself, which a caller that pastes a removal line back needs alive.
    fn leftover_call(
        bash: &std::path::Path,
        shape: &str,
        checkout: bool,
        tracked: &[&str],
        left: &[&str],
        projects: &[&str],
    ) -> (Option<i32>, String, String, Vec<bool>, crate::scratch::Scratch) {
        let scratch = scratch_tree("leftover-schemes", &["env.sh"], checkout, tracked, left);
        let mut command = std::process::Command::new(bash);
        command.arg("-c").arg(leftover_script(shape)).arg("bash").args(projects);
        let (code, out, err) = run_in(&scratch, command, &[]);
        let kept: Vec<bool> = tracked.iter().chain(left).map(|path| scratch.0.join(path).exists()).collect();
        (code, out, err, kept, scratch)
    }

    /// `leftover_call` in a checkout, without the scratch: every case that does not paste a removal line back.
    fn leftover_run(bash: &std::path::Path, shape: &str, tracked: &[&str], left: &[&str], projects: &[&str]) -> (Option<i32>, String, String, Vec<bool>) {
        let (code, out, err, kept, _) = leftover_call(bash, shape, true, tracked, left, projects);
        (code, out, err, kept)
    }

    /// The build and test stages refuse, before anything is built or any simulator is taken, the schemes and
    /// the test plans a developer's Xcode left where `xcodebuild` reads schemes: given `-scheme <name>` it
    /// runs the file `<name>.xcscheme` on disk — its test environment and any test plan it names included —
    /// instead of the scheme it generates from the tree, so under such a file the gate would answer for the
    /// machine rather than the tree. The package's places are the helper's own to read, and a caller names
    /// only the sample bundles it builds through a scheme; one refusal still lists what each folder holds,
    /// every file from the repository's root on a line of its own beside a removal command that, pasted as
    /// printed, removes that file whatever its name holds. Nothing is deleted or edited: a developer's file
    /// stays exactly as it was found, since removing it is the developer's choice, and the refusal is status
    /// 2, with nothing after the call running — whether the call stands alone under `set -e` or stands on the
    /// left of a list, where bash holds `set -e` off: the stages run it as `... || return 1`, and a case
    /// below runs it on the left of an `&&`. A scheme the tree commits is the tree's own and passes; a git
    /// that cannot answer, outside a checkout, refuses, since the check could not tell a left file from the
    /// tree's. No simulator is asked for: what is judged is the disk.
    #[test]
    fn the_stages_refuse_the_schemes_and_test_plans_xcode_left_on_disk() {
        let scheme = "ios/sdk/.swiftpm/xcode/xcshareddata/xcschemes/CraftBridge-Package.xcscheme";
        let plan = "ios/sdk/.swiftpm/xcode/xcshareddata/xcschemes/OneTest.xctestplan";
        let sample = "ios/samples/PostcardStudio/PostcardStudio.xcodeproj";
        let user_scheme =
            "ios/samples/PostcardStudio/PostcardStudio.xcodeproj/project.xcworkspace/xcuserdata/dev.xcuserdatad/xcschemes/PostcardStudio.xcscheme";
        let shared_scheme = "ios/samples/PostcardStudio/PostcardStudio.xcodeproj/xcshareddata/xcschemes/PostcardStudio.xcscheme";
        for bash in the_bashes_the_gate_runs_under() {
            let (code, out, err, kept) = leftover_run(&bash, "direct", &[], &[scheme], &[]);
            // The refusal this file should earn, spelled once: a later case compares the same words earned
            // from another folder.
            let expected_scheme = format!(
                "bash: craftbridge_refuse_leftover_xcode_and_swiftpm_settings refuses the scheme {scheme}, which git does not track: {LEFTOVER_SCHEME_REASON}\nbash:   remove it and run again: rm -f -- {scheme}"
            );
            assert_eq!(
                (code, out.as_str()),
                (Some(2), ""),
                "a scheme left in the package's ignored state folder is refused with no folder named, and nothing runs after it"
            );
            assert_eq!(err, expected_scheme, "the refusal names the file from the root, what it is, and the command that removes it");
            assert_eq!(kept, vec![true], "the developer's own file is left exactly as it was found");
            let (code, _out, err, _kept) = leftover_run(&bash, "from-package", &[], &[scheme], &[]);
            assert_eq!(
                (code, err.as_str()),
                (Some(2), expected_scheme.as_str()),
                "called from inside the package's folder, as a developer checking by hand stands, the refusal is the same: the names are the repository's root's, where the removal line pastes"
            );
            let (code, _out, err, kept) = leftover_run(&bash, "direct", &[], &[plan], &[]);
            assert_eq!(code, Some(2), "a test plan left beside the schemes is refused too: {err}");
            assert!(
                err.starts_with(&format!(
                    "bash: craftbridge_refuse_leftover_xcode_and_swiftpm_settings refuses the test plan {plan}, which git does not track:"
                )),
                "the refusal says which it is: {err}"
            );
            assert_eq!(kept, vec![true], "the developer's own file is left exactly as it was found");
            let (code, out, err, kept) = leftover_run(&bash, "direct", &[], &[scheme, plan, user_scheme], &[sample]);
            assert_eq!((code, out.as_str()), (Some(2), ""), "the stages name the sample projects, and one refusal lists them with the package's");
            for named in [scheme, plan, user_scheme] {
                assert!(
                    err.contains(&format!(
                        "refuses the {} {named}, which git does not track:",
                        if named.ends_with(".xcscheme") { "scheme" } else { "test plan" }
                    )),
                    "{named} is not named: {err}"
                );
            }
            assert_eq!(err.lines().count(), 6, "each file is named on its own line beside its removal line: {err}");
            assert_eq!(kept, vec![true, true, true], "no file of any folder is touched");
            let (code, out, _err, _) = leftover_run(&bash, "and", &[], &[scheme], &[]);
            assert_eq!(
                (code, out.as_str()),
                (Some(2), ""),
                "a call on the left of an `&&`, where bash holds `set -e` off as it does in the stages' `... || return 1`, stops on the refusal with its own status and nothing after it running"
            );
            let (code, out, err, kept) = leftover_run(&bash, "direct", &[shared_scheme], &[], &[sample]);
            assert_eq!(
                (code, out.as_str(), err.as_str(), kept),
                (Some(0), "ran after", "", vec![true]),
                "a shared scheme the tree commits is the tree's own, and passes"
            );
            let (code, _out, err, kept) = leftover_run(&bash, "direct", &[shared_scheme], &[user_scheme], &[sample]);
            assert_eq!(code, Some(2), "a user's scheme left beside a committed one is still refused: {err}");
            assert!(err.contains(user_scheme) && !err.contains(shared_scheme), "only the file git does not track is named: {err}");
            assert_eq!(kept, vec![true, true], "neither file is touched");
            let (code, out, err, _) = leftover_run(&bash, "direct", &[], &[], &[sample]);
            assert_eq!((code, out.as_str(), err.as_str()), (Some(0), "ran after", ""), "the tree with none of them left passes, state folders or not");
            let (code, out, err, _, _) = leftover_call(&bash, "direct", false, &[], &[], &[]);
            assert_eq!(
                (code, out.as_str(), err.lines().last().unwrap_or("")),
                (
                    Some(2),
                    "",
                    "bash: craftbridge_refuse_leftover_xcode_and_swiftpm_settings cannot ask git which files the tree tracks, so it cannot tell a scheme Xcode left from one the tree commits"
                ),
                "outside a checkout git cannot answer, and the check refuses rather than pass what it could not read"
            );
        }
    }

    /// The same call refuses, from the same one definition, what else stands where the tools read before they
    /// build: a workspace or project left beside the package's manifest, which `xcodebuild` opens in place of
    /// the package and runs the schemes it holds or names, refused whole whatever it holds inside; and every
    /// file left in the package's own configuration folder, which `swift build` and `xcodebuild` read when
    /// they resolve dependencies — a mirror written there changes from where a run's dependency sources are
    /// fetched. The rest of what Xcode and SwiftPM leave in the state folder passes, since no tool reads it;
    /// a workspace deeper in the package passes, since no call in the package's folder opens it; and a
    /// workspace the tree commits is the tree's own. A bundle's removal line removes the whole bundle, and a
    /// case below pastes both removal forms exactly as printed, through names that hold spaces and quotes.
    #[test]
    fn the_stages_refuse_the_workspace_and_package_configuration_left_on_disk() {
        let sample = "ios/samples/PostcardStudio/PostcardStudio.xcodeproj";
        let odd_plan = "ios/samples/PostcardStudio/PostcardStudio.xcodeproj/xcshareddata/xcschemes/it's a \"plan\".xctestplan";
        let workspace = "ios/sdk/Dev.xcworkspace";
        let workspace_files =
            ["ios/sdk/Dev.xcworkspace/contents.xcworkspacedata", "ios/sdk/Dev.xcworkspace/xcshareddata/xcschemes/CraftBridge-Package.xcscheme"];
        let project_file = "ios/sdk/Dev.xcodeproj/project.pbxproj";
        let mirror = "ios/sdk/.swiftpm/configuration/mirrors.json";
        let registry = "ios/sdk/.swiftpm/configuration/registries.json";
        for bash in the_bashes_the_gate_runs_under() {
            let (code, out, err, kept) = leftover_run(&bash, "direct", &[], &workspace_files, &[]);
            assert_eq!(
                (code, out.as_str(), err.as_str(), kept),
                (
                    Some(2),
                    "",
                    format!(
                        "bash: craftbridge_refuse_leftover_xcode_and_swiftpm_settings refuses the workspace {workspace}, which git does not track: {LEFTOVER_BUNDLE_REASON}\nbash:   remove it and run again: rm -rf -- {workspace}"
                    )
                    .as_str(),
                    vec![true, true]
                ),
                "a workspace left beside the manifest is refused whole, once, with the scheme it holds, and kept"
            );
            let (code, _out, err, _) = leftover_run(&bash, "direct", &[], &[project_file], &[]);
            assert_eq!(
                (code, err.lines().next().unwrap_or("")),
                (
                    Some(2),
                    format!("bash: craftbridge_refuse_leftover_xcode_and_swiftpm_settings refuses the project ios/sdk/Dev.xcodeproj, which git does not track: {LEFTOVER_BUNDLE_REASON}").as_str()
                ),
                "so is a project left there"
            );
            let (code, out, err, kept) = leftover_run(&bash, "direct", &workspace_files[..1], &[], &[]);
            assert_eq!(
                (code, out.as_str(), err.as_str(), kept),
                (Some(0), "ran after", "", vec![true]),
                "a workspace the tree commits beside the manifest is the tree's own, and passes"
            );
            // A folder git tracks a file of, so git names the workspace in it rather than the folder whole.
            let (code, out, err, _) =
                leftover_run(&bash, "direct", &["ios/sdk/Tests/Probe/Keep.swift"], &["ios/sdk/Tests/Probe/Inner.xcworkspace/contents.xcworkspacedata"], &[]);
            assert_eq!(
                (code, out.as_str(), err.as_str()),
                (Some(0), "ran after", ""),
                "a workspace deeper in the package is none that a call in its folder opens"
            );
            for (left, gone) in [(odd_plan, odd_plan), ("ios/sdk/it's \"mine\".xcworkspace/contents.xcworkspacedata", "ios/sdk/it's \"mine\".xcworkspace")] {
                let (code, _out, err, kept, scratch) = leftover_call(&bash, "direct", true, &[], &[left], &[sample]);
                assert_eq!((code, kept), (Some(2), vec![true]), "a name holding a space and quotes is refused like any other: {err}");
                let removal = err.lines().last().and_then(|line| line.strip_prefix("bash:   remove it and run again: ")).unwrap_or_default().to_string();
                let parent = std::path::Path::new(gone).parent().unwrap();
                let pasted = std::process::Command::new(&bash).arg("-c").arg(&removal).current_dir(&scratch.0).output().unwrap();
                assert!(
                    pasted.status.success() && !scratch.0.join(gone).exists() && scratch.0.join(parent).is_dir(),
                    "the removal line, pasted as printed, removes exactly what it names: {removal}"
                );
            }
            let (code, out, err, kept) = leftover_run(&bash, "direct", &[], &[mirror, registry], &[]);
            assert_eq!(
                (code, out.as_str(), err.lines().count(), kept),
                (Some(2), "", 4, vec![true, true]),
                "the configuration written into the package's own configuration folder is refused too, each file beside its own removal line: {err}"
            );
            assert_eq!(
                err,
                format!(
                    "bash: craftbridge_refuse_leftover_xcode_and_swiftpm_settings refuses the package configuration {mirror}, which git does not track: {LEFTOVER_CONFIG_REASON}\nbash:   remove it and run again: rm -f -- {mirror}\nbash: craftbridge_refuse_leftover_xcode_and_swiftpm_settings refuses the package configuration {registry}, which git does not track: {LEFTOVER_CONFIG_REASON}\nbash:   remove it and run again: rm -f -- {registry}"
                ),
                "a mirror written there is what replaces the source a dependency's URL names when a run fetches, and the registry beside it stands in the one folder no file of the tree ever reaches"
            );
            let (code, out, err, _) =
                leftover_run(&bash, "direct", &[], &["ios/sdk/.swiftpm/xcode/xcschememanagement.plist", "ios/sdk/.swiftpm/state/stub"], &[]);
            assert_eq!(
                (code, out.as_str(), err.as_str()),
                (Some(0), "ran after", ""),
                "the rest of what Xcode and SwiftPM leave in the state folder is nobody's business: only what the tools read from those folders refuses"
            );
        }
    }

    /// The same call refuses a mirror named from outside the tree, which `swift build` and `xcodebuild` read
    /// as they read one in the package's own folder: one in the machine's own SwiftPM configuration folder,
    /// under the home `CFFIXED_USER_HOME` names here, whether the command line's `.swiftpm/configuration`
    /// links to the `Library` folder Xcode reads, as SwiftPM lays it out, and is refused once, or the two
    /// stand apart, each refused; and the file `SWIFTPM_MIRROR_CONFIG` names, refused by the variable. The
    /// rest of the machine's folder passes — the package collections and registries it keeps decide nothing
    /// the gate builds — and so does the variable set empty.
    #[test]
    fn the_stages_refuse_a_mirror_the_machine_or_the_shell_names() {
        let machine_reason = "swift build and xcodebuild read the mirrors SwiftPM keeps for the whole machine when they resolve any package's dependencies, fetching what they build from the source a mirror there points at in place of the one a dependency's URL names, so a run would answer for this machine's configuration, not for the tree";
        let shell_reason = "swift build and xcodebuild read the mirrors the file it names holds when they resolve the package's dependencies, fetching what they build from the source a mirror there points at in place of the one a dependency's URL names, so a run would answer for what this shell exports, not for the tree";
        let library = "machine/Library/org.swift.swiftpm/configuration";
        for bash in the_bashes_the_gate_runs_under() {
            let run = |files: &[&str], linked: bool, env: &[(&str, &str)]| {
                let scratch = scratch_tree("leftover-mirrors", &["env.sh"], true, &[], files);
                if linked {
                    std::fs::create_dir_all(scratch.0.join("machine/.swiftpm")).unwrap();
                    std::os::unix::fs::symlink(scratch.0.join(library), scratch.0.join("machine/.swiftpm/configuration")).unwrap();
                }
                let mut command = std::process::Command::new(&bash);
                command.arg("-c").arg(leftover_script("direct")).arg("bash");
                let (code, out, err) = run_in(&scratch, command, env);
                (code, out, err, scratch)
            };
            let (code, out, err, scratch) = run(&[&format!("{library}/mirrors.json"), &format!("{library}/collections.json")], true, &[]);
            let mirrors = scratch.0.join("machine/.swiftpm/configuration/mirrors.json").display().to_string();
            assert_eq!(
                (code, out.as_str(), err),
                (
                    Some(2),
                    "",
                    format!(
                        "bash: craftbridge_refuse_leftover_xcode_and_swiftpm_settings refuses the machine's mirrors {mirrors}: {machine_reason}\nbash:   move it aside and run again: mv -- {mirrors} {mirrors}.aside"
                    )
                ),
                "a mirror kept for the whole machine is refused once, through the link SwiftPM lays from its command line's folder to Xcode's, and the collections beside it are not"
            );
            assert!(scratch.0.join(library).join("mirrors.json").exists(), "the machine's file is left exactly as it was found");
            let (code, _out, err, _) = run(&["machine/.swiftpm/configuration/mirrors.json", &format!("{library}/mirrors.json")], false, &[]);
            assert_eq!(
                (code, err.lines().filter(|line| line.contains("refuses the machine's mirrors")).count()),
                (Some(2), 2),
                "the two folders standing apart, as on a machine set up before SwiftPM moved its own, are each refused: {err}"
            );
            let (code, out, err, _) = run(&[&format!("{library}/collections.json"), &format!("{library}/registries.json")], true, &[]);
            assert_eq!((code, out.as_str(), err.as_str()), (Some(0), "ran after", ""), "the rest of the machine's folder decides nothing the gate builds");
            let (code, out, err, _) = run(&[], false, &[("SWIFTPM_MIRROR_CONFIG", "/somewhere/it's mine/mirrors.json")]);
            assert_eq!(
                (code, out.as_str(), err),
                (
                    Some(2),
                    "",
                    format!(
                        "bash: craftbridge_refuse_leftover_xcode_and_swiftpm_settings refuses SWIFTPM_MIRROR_CONFIG=/somewhere/it\\'s\\ mine/mirrors.json: {shell_reason}\nbash:   unset it and run again: unset SWIFTPM_MIRROR_CONFIG"
                    )
                ),
                "a mirror file the shell names is refused by the variable that names it"
            );
            let (code, out, err, _) = run(&[], false, &[("SWIFTPM_MIRROR_CONFIG", "")]);
            assert_eq!((code, out.as_str(), err.as_str()), (Some(0), "ran after", ""), "the variable set empty names no file");
        }
    }

    /// The device runner refuses, before it builds anything, takes the device's lock or looks at the phone,
    /// a scheme, test plan or package configuration an Xcode session or the official `swift package config`
    /// left where `xcodebuild` and `swift build` read the package's schemes and resolve, or a workspace or
    /// project beside the manifest: its `--swift` run builds the package's tests through
    /// `-scheme CraftBridge-Package`, so under such a file the phone run would answer for what this machine
    /// left, not for the tree. The refusal is status 2, the runner's own way of saying the run never started
    /// — no test ran, so it is no test failure's 1 — and it stands ahead of every other ask: the runner names
    /// its device, identity and profile only after it, so a run meets it before any lock is taken, anything is
    /// built or any tool of the phone is asked for. With nothing left the run goes on to exactly that first
    /// ask, which is as far as a run without a phone gets. A run of a package's cargo test binaries builds nothing an `xcodebuild`
    /// scheme can redirect, so a left scheme does not refuse it and it reaches that same ask with one left.
    /// The run is of a copy of the script in a scratch checkout, so no plant stands in this repository while
    /// other tests of the same script run beside this one, and no lock of the machine is taken.
    #[test]
    fn the_device_runner_refuses_a_leftover_scheme_before_it_locks_the_phone() {
        let started = |args: &[&str], left: &[&str]| {
            // The script as it stands, with the environment it sources and the switch list it refuses by.
            let scratch = scratch_tree("device-runner-leftovers", &["ios-device-test.sh", "env.sh", "refused-switches.tsv"], true, &[], left);
            let mut command = std::process::Command::new("bash");
            command
                .arg(scratch.0.join("tools/ios-device-test.sh"))
                .args(args)
                // No phone is set up here, and none may be reached: the run ends at the scheme refusal or,
                // with no scheme, at its first ask — which stands where no phone, lock or build is reached.
                .env_remove("CRAFTBRIDGE_DEVICE_ID")
                .env_remove("CRAFTBRIDGE_SIGNING_IDENTITY")
                .env_remove("CRAFTBRIDGE_PROVISIONING_PROFILE");
            let (code, out, err) = run_in(&scratch, command, &[]);
            (code, out, err, scratch)
        };
        let scheme = "ios/sdk/.swiftpm/xcode/xcshareddata/xcschemes/CraftBridge-Package.xcscheme";
        let ask = "ios-device-test: CRAFTBRIDGE_DEVICE_ID is not set: see the header of tools/ios-device-test.sh";
        let (code, out, err, scratch) = started(&["--swift"], &[scheme]);
        assert_eq!(
            (code, out.as_str()),
            (Some(2), ""),
            "a scheme left in the package's ignored state folder stops the run before it builds, locks the device or touches the phone: {err}"
        );
        assert_eq!(
            err,
            format!(
                "ios-device-test: craftbridge_refuse_leftover_xcode_and_swiftpm_settings refuses the scheme {scheme}, which git does not track: {LEFTOVER_SCHEME_REASON}\nios-device-test:   remove it and run again: rm -f -- {scheme}"
            ),
            "the refusal names the file from the root, what it is, and the command that removes it, and nothing else the run would ask for stands before it"
        );
        assert!(scratch.0.join(scheme).exists(), "the developer's own file is left exactly as it was found");
        let (code, _out, err, _) = started(&["--swift"], &["ios/sdk/Dev.xcworkspace/contents.xcworkspacedata"]);
        assert_eq!(
            (code, err.lines().next().unwrap_or("")),
            (
                Some(2),
                format!("ios-device-test: craftbridge_refuse_leftover_xcode_and_swiftpm_settings refuses the workspace ios/sdk/Dev.xcworkspace, which git does not track: {LEFTOVER_BUNDLE_REASON}").as_str()
            ),
            "a workspace left beside the manifest, which the run's xcodebuild would open in place of the package, stops it too"
        );
        let (code, _out, err, _) = started(&["--swift"], &["ios/sdk/.swiftpm/configuration/mirrors.json"]);
        assert_eq!(
            (code, err.lines().next().unwrap_or("")),
            (
                Some(2),
                format!("ios-device-test: craftbridge_refuse_leftover_xcode_and_swiftpm_settings refuses the package configuration ios/sdk/.swiftpm/configuration/mirrors.json, which git does not track: {LEFTOVER_CONFIG_REASON}").as_str()
            ),
            "a mirror written into the package's own configuration folder, which the run's own resolve would fetch a dependency through, stops the phone run too"
        );
        let (code, out, err, _) = started(&["--swift"], &[]);
        assert_eq!(
            (code, out.as_str(), err.as_str()),
            (Some(1), "", ask),
            "with nothing left the run passes the check and is stopped by its first ask, so no other refusal or ask stands ahead of the scheme check"
        );
        let (code, out, err, scratch) = started(&["craftbridge-core"], &[scheme]);
        assert_eq!(
            (code, out.as_str(), err.as_str()),
            (Some(1), "", ask),
            "a run of a package's cargo test binaries builds nothing through a scheme, so the left scheme does not refuse it"
        );
        assert!(scratch.0.join(scheme).exists(), "the untouched scheme stays exactly as it was found");
    }

    /// The phone and the tools of a device run, played by one script under several names ([`PLAYED`]). What a phone
    /// holds and does is in the folder the run names for it: the files a test puts there say what goes wrong, and the
    /// script's say what the runner asked of it.
    ///
    /// - It builds one bundle, of the one test target it describes, marked as this phone's run's, or none beside a file
    ///   named `unbuilt`. It says in `built` that the build is done, and describes the target once `held` has gone. An
    ///   install keeps the bundle's mark in `installed`.
    /// - The apps on it are the folders of `apps`, by bundle id, each with its Documents folder, which an install over
    ///   the app keeps. It refuses to say which there are as often as the number in `unlisted` says, and to take one off
    ///   as often as `kept` says.
    /// - It notes each launch in `launches`, and each process the runner resumes in `resumed`. A launch's process is
    ///   10 and the launch's number, listed after one with no executable named, as a phone lists some, from when the
    ///   launch begins until it is resumed. The launch then prints `console`, and ends once `busy` has gone. What the
    ///   phone lists is in `processes`: a file for each process that stands stopped, which holds its app's name.
    /// - A phone starts no app while another one stands stopped. It keeps the launch, and starts that app, stopped, once
    ///   it can, though nothing waits for it any more: here, as the next launch begins, from a file named `late.` and
    ///   the process. An install over an app ends its process and drops the launch that was kept, as an uninstall does.
    /// - What the host keeps for the runner, `results`, or `results.<n>` for the launch of that number, it puts under
    ///   the name the launch gave the host, in its app's Documents folder: never over a file that folder already holds,
    ///   which the host refuses, and nothing at all beside a file named `silent`, as a host that died before it kept
    ///   any. The phone refuses as many copies of them as `uncopied` says.
    /// - Beside a file named `unconfirmed`, a resume does what it is asked and is answered as one that failed.
    /// - Beside a file named `drops`, the first launch loses its connection before the phone has started its app, which
    ///   it starts all the same as the next launch begins.
    /// - What stands in the folder `later` is in the phone's own folder from the first launch on, and not before.
    /// - The ten seconds the runner gives a phone before it asks the same again pass at once.
    const FAKE_PHONE_TOOLS: &str = r#"#!/bin/bash
set -euo pipefail
phone="$CRAFTBRIDGE_STANDIN_PHONE"
said=" ${0##*/} $* "
after() { local wanted="$1"; shift; while [ "$1" != "$wanted" ]; do shift; done; printf '%s' "$2"; }
# `within <command>…`: waits for the command to hold, for two minutes at most, which only a wait with no end meets.
within() { for _ in $(seq 1200); do "$@" && return 0; /bin/sleep 0.1; done; return 1; }
resumed() { grep -qx "$1" "$phone/resumed" 2>/dev/null; }
# `answers <file>`: ends this ask as one whose connection was lost, as many times as the number in the file says.
answers() {
  local refusals; refusals="$(cat "$phone/$1" 2>/dev/null || echo 0)"
  [ "$refusals" = 0 ] || { echo $((refusals - 1)) >"$phone/$1"; echo "the connection was lost"; exit 1; }
}
# `stopped <grep's choice> <app>`: the stopped processes, those still to start among them, of that app or of any other.
stopped() { grep "$1" -x "$2" "$phone"/processes/* "$phone"/late.* 2>/dev/null; }
ends() { local process; for process in $(stopped -l "$1"); do rm "$process"; done; }
case "$said" in
  " security "*) printf '<?xml version="1.0" encoding="UTF-8"?><plist version="1.0"><dict><key>TeamIdentifier</key><array><string>TEAM</string></array></dict></plist>' ;;
  " codesign "*) ;;
  " sleep 10 ") ;;
  " sleep "*) exec /bin/sleep "$@" ;;
  " xcodebuild "*)
    bundle=.build/device-tests/Build/Products/Debug-iphoneos/SuiteTests.xctest
    [ -e "$phone/unbuilt" ] || { mkdir -p "$bundle"; printf '%s' "$phone" >"$bundle/SuiteTests"; } ;;
  *" swift package describe "*)
    : >"$phone/built"
    within [ ! -e "$phone/held" ]
    printf '{"targets":[{"name":"SuiteTests","type":"test"}]}' ;;
  *" vtool "*) echo "minos 17.0" ;;
  *" swiftc "*) : >"$(after -o "$@")" ;;
  *" --show-sdk-"*) printf '%s' "$phone" ;;
  *" device info apps "*)
    answers unlisted
    ls "$phone/apps" | jq -nR '{result: {apps: [inputs | {bundleIdentifier: .}]}}' >"$(after --json-output "$@")" ;;
  *" device info processes "*)
    listed=""
    for process in "$phone"/processes/*; do
      app="$(cat "$process" 2>/dev/null)" && [ -n "$app" ] || continue
      listed+=",{\"executable\":\"file:///private/$app.app/$app\",\"processIdentifier\":${process##*/}}"
    done
    printf '{"result":{"runningProcesses":[{"processIdentifier":3}%s]}}' "$listed" >"$(after --json-output "$@")" ;;
  *" device process resume "*) after --pid "$@" >>"$phone/resumed"; echo >>"$phone/resumed"; [ ! -e "$phone/unconfirmed" ] ;;
  *" device process launch "*)
    echo launch >>"$phone/launches"
    [ ! -d "$phone/later" ] || { cp -R "$phone/later/." "$phone"; rm -r "$phone/later"; }
    number="$(grep -c launch "$phone/launches")"
    process=$((10 + number))
    for bundle in "$@"; do case "$bundle" in *.devtest.*) app="${bundle#*.devtest.}"; break ;; esac; done
    mkdir -p "$phone/processes"
    if [ -e "$phone/drops" ] || [ -n "$(stopped -L "$app")" ]; then
      rm -f "$phone/drops"
      echo "$app" >"$phone/late.$process"
      echo "the phone had not started the app when the connection was lost"
      exit 1
    fi
    for late in "$phone"/late.*; do [ ! -e "$late" ] || mv "$late" "$phone/processes/${late##*.}"; done
    echo "$app" >"$phone/processes/$process"
    within resumed "$process" || { echo "the app was never resumed"; exit 1; }
    rm "$phone/processes/$process"
    if [ -n "${DEVICECTL_CHILD_CRAFTBRIDGE_RUNNER_RESULTS:-}" ] && [ ! -e "$phone/silent" ]; then
      results="$phone/results.$number"
      [ -e "$results" ] || results="$phone/results"
      kept="$phone/apps/$bundle/Documents/$DEVICECTL_CHILD_CRAFTBRIDGE_RUNNER_RESULTS"
      [ -e "$kept" ] || cp "$results" "$kept"
    fi
    cat "$phone/console"
    within [ ! -e "$phone/busy" ] ;;
  *" device copy from "*)
    answers uncopied
    cp "$phone/apps/$(after --domain-identifier "$@")/$(after --source "$@")" "$(after --destination "$@")" ;;
  *" device install app "*)
    app="${!#}"
    mkdir -p "$phone/apps/$(/usr/libexec/PlistBuddy -c 'Print :CFBundleIdentifier' "$app/Info.plist")/Documents"
    ends "$(basename "$app" .app)"
    [ ! -d "$app/PlugIns" ] || cp "$app/PlugIns/SuiteTests.xctest/SuiteTests" "$phone/installed" ;;
  *" device uninstall app "*)
    answers kept
    app="${!#}"
    ends "${app#*.devtest.}"
    rm -r "$phone/apps/$app" ;;
  *) echo "the test's phone knows no$said" >&2; exit 1 ;;
esac
"#;

    /// The programs [`FAKE_PHONE_TOOLS`] stands in for.
    const PLAYED: [&str; 5] = ["xcrun", "xcodebuild", "security", "codesign", "sleep"];

    /// The runner's scripts and the stand-ins for a phone and its tools, in a scratch folder that keeps what each
    /// run leaves on the phone, in the build folder and among the logs.
    fn swift_phone() -> crate::scratch::Scratch {
        let scripts = ["ios-device-test.sh", "ios-test-host.swift", "device-tests.tsv", "env.sh", "refused-switches.tsv"];
        let scratch = scratch_tree("device-runner-results", &scripts, true, &[], &["conformance/effects/corpus.jsonl", "profile"]);
        scratch.program("tools/build-xcframework.sh", "#!/bin/bash\n");
        for tool in PLAYED {
            scratch.program(&format!("bin/{tool}"), FAKE_PHONE_TOOLS);
        }
        for (phone, _) in [PHONE, OTHER_PHONE] {
            scratch.mkdir(&format!("{phone}/apps/{NOT_THE_RUNNERS}"));
        }
        scratch
    }

    /// The stand-ins for two phones: the folder in the scratch that is each one's own, and the name CoreDevice gives it.
    const PHONE: (&str, &str) = ("phone", "00000000-0000-4000-8000-0000000000A1");
    const OTHER_PHONE: (&str, &str) = ("other-phone", "00000000-0000-4000-8000-0000000000A2");

    /// An app on each phone that the runner did not put there, and the start of the bundle ids of those it does.
    const NOT_THE_RUNNERS: &str = "com.example.notes";
    const RUNNERS: &str = "io.github.christopherlinnett.craftbridge.devtest.";

    /// The apps on the phone, by bundle id.
    fn apps_on(checkout: &crate::scratch::Scratch, (phone, _): (&str, &str)) -> Vec<String> {
        let apps = std::fs::read_dir(checkout.0.join(phone).join("apps")).unwrap();
        let mut apps: Vec<String> = apps.map(|app| app.unwrap().file_name().into_string().unwrap()).collect();
        apps.sort();
        apps
    }

    /// A Swift run in `checkout` on a phone, ready to start, of a launch whose console holds `console` and whose host
    /// writes `results` for the runner. Its logs are kept in `logs` in the phone's folder.
    fn swift_run_on((phone, device): (&str, &str), checkout: &crate::scratch::Scratch, console: &str, results: &str) -> std::process::Command {
        // The console a phone hands on ends its lines with a carriage return.
        checkout.write(&format!("{phone}/console"), console.replace('\n', "\r\n"));
        checkout.write(&format!("{phone}/results"), results);
        let mut command = std::process::Command::new("bash");
        command
            .arg(checkout.0.join("tools/ios-device-test.sh"))
            .arg("--swift")
            .env("PATH", format!("{}:{}", checkout.0.join("bin").display(), std::env::var("PATH").unwrap()))
            .env("CRAFTBRIDGE_STANDIN_PHONE", checkout.0.join(phone))
            // The run under the device's lock is the one whose parent holds it: no phone is here to share.
            .env("CRAFTBRIDGE_DEVICE_LOCK", format!("{device}:{}", std::process::id()))
            .env("CRAFTBRIDGE_DEVICE_ID", device)
            .env("CRAFTBRIDGE_SIGNING_IDENTITY", "no identity")
            .env("CRAFTBRIDGE_PROVISIONING_PROFILE", checkout.0.join("profile"))
            .env("CRAFTBRIDGE_DEVICE_LOGS", checkout.0.join(phone).join("logs"));
        placed_in(checkout, command)
    }

    /// What a Swift run on the phone prints ([`swift_run_on`]): its exit status, its output and its error output.
    fn swift_run(checkout: &crate::scratch::Scratch, console: &str, results: &str) -> (Option<i32>, String, String) {
        run_in(checkout, swift_run_on(PHONE, checkout, console, results), &[])
    }

    /// What `file` of the phone's folder holds, where a stand-in keeps what was asked of it; nothing for none.
    fn on_the_phone(checkout: &crate::scratch::Scratch, (phone, _): (&str, &str), file: &str) -> String {
        std::fs::read_to_string(checkout.0.join(phone).join(file)).unwrap_or_default()
    }

    /// [`swift_run`] on a phone and in folders no run has used.
    fn swift_run_on_a_phone_that_says(console: &str, results: &str) -> (Option<i32>, String, String) {
        swift_run(&swift_phone(), console, results)
    }

    /// Every failed test of a device run is named and counted, whatever else writes to the app's console: Swift
    /// Testing's own lines, a test's and the system's all go there beside the host's, and one written while
    /// another is under way cuts it in two, so a reader of the console loses the test whose line was cut. The run
    /// below fails three tests whose lines the console cut, as a phone's did.
    #[test]
    #[cfg_attr(not(target_os = "macos"), ignore = "the runner writes the app's property lists with PlistBuddy, which only macOS has")]
    fn a_device_run_names_and_counts_every_failure_whatever_the_console_cut() {
        let console = "running 5 tests\ntest S/passes() ... ok\n\
            test S/fir\u{1b}[91m✘\u{1b}[0m Test first() failed after 2 seconds with 1 issue.\nst() ... FAILED\n\
            failure S/second(): Expectation failed\ntest S/second() ... FAI\u{1b}[90m◇\u{1b}[0m Test third() started.\nLED\n\
            \u{1b}[91m✘\u{1b}[0m Test third() failed.test S/third() ... FAILED\n";
        let results = "running 5 tests\nbegun S/passes()\ntest S/passes() ... ok\nbegun S/first()\nfailure S/first(): one\ntest S/first() ... FAILED\n\
            begun S/second()\nfailure S/second(): two\ntest S/second() ... FAILED\nbegun S/third()\nfailure S/third(): three\ntest S/third() ... FAILED\n";
        let result =
            "begun S/last()\ntest S/last() ... ok\ntest result: FAILED. 2 passed; 3 failed; 0 ignored; 0 measured; 0 filtered out; finished in 1.00s\n";
        let failures =
            "  cause of S/first(): one\n  cause of S/second(): two\n  cause of S/third(): three\n  FAILED S/first()\n  FAILED S/second()\n  FAILED S/third()\n";

        let (code, out, err) = swift_run_on_a_phone_that_says(&format!("{console}{result}"), &format!("{results}{result}"));
        let verdict = "swift-tests SuiteTests: FAILED (2 passed, 3 failed)\nswift-tests: 2 passed, 3 failed";
        assert_eq!((code, out.split_once("swift-tests\n").map(|(_, said)| said)), (Some(1), Some(format!("{failures}{verdict}").as_str())), "{err}");

        // The system ends the app while the last test runs: that test failed too, by name, and a run that
        // reached all but one of its tests says so.
        let (code, out, err) = swift_run_on_a_phone_that_says(
            &format!("{console}App terminated due to signal 9.\n"),
            &format!("{results}begun S/last()\n").replace("running 5", "running 6"),
        );
        let said = out.split_once("swift-tests\n").map_or("", |(_, said)| said);
        assert_eq!(code, Some(1), "{out}\n{err}");
        assert!(said.starts_with("  SuiteTests: the app ended before its host did"), "{out}\n{err}");
        let ended = "  FAILED S/last(): the app ended while it ran\nswift-tests SuiteTests: FAILED (1 passed, 4 failed, 1 never ran)\n  SuiteTests: 1 of its 6 tests never ran, and the last that began was S/last()\nswift-tests: 1 passed, 4 failed, 1 never ran";
        assert!(said.ends_with(&format!("{failures}{ended}")), "{out}\n{err}");

        // A test's failures may quote a passing test's line and a whole run's result. Only a line that begins as the
        // host's own says what ran, and here, where the app ended before the host's own result, a quoted one read as
        // the run's would pass it.
        let quoted = "failure S/quotes(): test S/other() ... ok\nfailure S/quotes(): test result: ok. 99 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s\n";
        let results = format!("running 2 tests\nbegun S/passes()\ntest S/passes() ... ok\nbegun S/quotes()\n{quoted}test S/quotes() ... FAILED\n");
        let (code, out, err) = swift_run_on_a_phone_that_says(&results, &results);
        assert_eq!(code, Some(1), "{out}\n{err}");
        let causes = quoted.replace("failure ", "  cause of ");
        let verdict =
            "swift-tests SuiteTests: FAILED (1 passed, 1 failed, 1 failed outside every test)\nswift-tests: 1 passed, 1 failed, 1 failed outside every test";
        assert!(
            out.ends_with(&format!("{causes}  FAILED S/quotes()\n{verdict}")),
            "the test that failed, and the app's early end, are what failed: {out}\n{err}"
        );

        // A filter that reaches nothing: the host says it runs no test, which is no failure of its bundle,
        // and a run that ran nothing anywhere is not a pass.
        let nothing = "running 0 tests\ntest result: ok. 0 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s\n";
        let (code, out, err) = swift_run_on_a_phone_that_says(nothing, nothing);
        assert_eq!(
            (code, out.split_once("swift-tests\n").map_or("", |(_, said)| said)),
            (Some(1), "swift-tests SuiteTests: no test ran\nswift-tests: 0 passed, 0 failed"),
            "a launch whose filter reached nothing is no failure, and a run that ran no test at all fails: {err}"
        );
    }

    /// A run accounts for every test its host announced, however it ends: what passed, failed, was left out and never
    /// ran add up to them, whatever the host's own last line counts, and a test that never ran fails the run. A failure
    /// that is no test's is counted apart, so it takes no test's place.
    #[test]
    #[cfg_attr(not(target_os = "macos"), ignore = "the runner writes the app's property lists with PlistBuddy, which only macOS has")]
    fn a_runs_counts_add_up_to_the_tests_announced_however_it_ends() {
        let passes = "begun S/passes()\ntest S/passes() ... ok\ntest S/off() ... ignored\n";
        let fails = "begun S/fails()\nfailure S/fails(): nope\ntest S/fails() ... FAILED\n";
        let ended = |counts: &str| format!("test result: {counts}; 0 measured; 0 filtered out; finished in 1.00s\n");
        let stopped = |never: u32, of: u32, last: &str| format!("  SuiteTests: {never} of its {of} tests never ran, and the last that began was {last}\n");
        for (ends, results, code, counts, stops) in [
            (
                "every test ran or was left out",
                format!("running 2 tests\n{passes}{}", ended("ok. 1 passed; 0 failed; 1 ignored")),
                0,
                "1 passed, 0 failed, 1 left out",
                String::new(),
            ),
            (
                "one failed and the rest ran",
                format!("running 3 tests\n{fails}{passes}{}", ended("FAILED. 1 passed; 1 failed; 1 ignored")),
                1,
                "1 passed, 1 failed, 1 left out",
                String::new(),
            ),
            (
                "the host ended the app at a test's time limit",
                format!("running 9 tests\n{passes}{fails}{}", ended("FAILED. 1 passed; 1 failed; 1 ignored")),
                1,
                "1 passed, 1 failed, 1 left out, 6 never ran",
                stopped(6, 9, "S/fails()"),
            ),
            (
                "the system ended the app between two tests",
                format!("running 9 tests\n{passes}"),
                1,
                "1 passed, 0 failed, 1 left out, 7 never ran, 1 failed outside every test",
                stopped(7, 9, "S/passes()"),
            ),
            (
                "the host's last line says that all is well",
                format!("running 3 tests\n{passes}{}", ended("ok. 1 passed; 0 failed; 1 ignored")),
                1,
                "1 passed, 0 failed, 1 left out, 1 never ran",
                stopped(1, 3, "S/passes()"),
            ),
            (
                "a suite failed though each of its tests passed",
                format!("running 2 tests\n{passes}test S/Inner ... FAILED\n{}", ended("FAILED. 1 passed; 1 failed; 1 ignored")),
                1,
                "1 passed, 0 failed, 1 left out, 1 failed outside every test",
                String::new(),
            ),
            (
                "a test failed after it ended, another in place of beginning, and a suite failed",
                format!(
                    "running 3 tests\n{passes}test S/passes() ... FAILED\ntest S/unbegun()/S.swift:6:6 ... FAILED\ntest S/Inner ... FAILED\n{}",
                    ended("FAILED. 1 passed; 3 failed; 1 ignored")
                ),
                1,
                "0 passed, 2 failed, 1 left out, 1 failed outside every test",
                String::new(),
            ),
        ] {
            let (exit, out, err) = swift_run_on_a_phone_that_says(&results, &results);
            let verdict = if code == 0 { format!("ok ({})", counts.replace(", 0 failed", "")) } else { format!("FAILED ({counts})") };
            assert_eq!(exit, Some(code), "{ends}: {out}\n{err}");
            assert!(out.ends_with(&format!("swift-tests SuiteTests: {verdict}\n{stops}swift-tests: {counts}")), "{ends}: {out}\n{err}");
        }
    }

    /// Results that stop in the middle of the host's last line fail the run, though every test above it passed: that line
    /// is what says that the host ended, and only whole does it say it, whatever counts it holds by then. What the run
    /// says of the launch and what it counts go by one reading of that line, `result_of`, which reads the output of a
    /// Rust binary's harness too: so that reading is held to give no counts of the line cut at each of its bytes, its
    /// newline the last, and the run to fail on one it gives none of.
    #[test]
    #[cfg_attr(not(target_os = "macos"), ignore = "the runner writes the app's property lists with PlistBuddy, which only macOS has")]
    fn a_results_file_cut_in_the_middle_of_the_hosts_last_line_fails_the_run() {
        let whole = "running 2 tests\nbegun S/passes()\ntest S/passes() ... ok\ntest S/off() ... ignored\n\
            test result: ok. 1 passed; 0 failed; 1 ignored; 0 measured; 0 filtered out; finished in 1.00s\n";
        let (code, out, err) = swift_run_on_a_phone_that_says(whole, whole);
        assert_eq!(code, Some(0), "{out}\n{err}");
        assert!(out.ends_with("swift-tests SuiteTests: ok (1 passed, 1 left out)\nswift-tests: 1 passed, 0 failed, 1 left out"), "{out}\n{err}");

        let (above, last) = whole.split_at(whole.find("test result").unwrap());
        let runner = std::fs::read_to_string(crate::repo_root().join("tools/ios-device-test.sh")).unwrap();
        let (_, reading) = runner.split_once("\nresult_of() {\n").unwrap();
        let (reading, _) = reading.split_once("\n}\n").unwrap();
        let results = crate::scratch::Scratch::new("last-line");
        for cut in 0..=last.len() {
            results.write(&format!("{cut:03}"), format!("{above}{}", last.split_at(cut).0));
        }
        let mut read_each = std::process::Command::new("bash");
        read_each.args(["-euo", "pipefail", "-c", &format!("result_of() {{\n{reading}\n}}\nfor cut in *; do echo \"$cut:$(result_of \"$cut\")\"; done")]);
        let read = read_each.current_dir(&results.0).output().unwrap();
        let counts: String = (0..=last.len()).map(|cut| format!("{cut:03}:{}\n", if cut == last.len() { "1 0" } else { "" })).collect();
        assert_eq!(String::from_utf8(read.stdout).unwrap(), counts, "{}", String::from_utf8_lossy(&read.stderr));

        let torn = whole.split_once(" 1 ignored").unwrap().0;
        let (code, out, err) = swift_run_on_a_phone_that_says(torn, torn);
        assert_eq!(code, Some(1), "a host's last line cut in the middle: {out}\n{err}");
        assert!(out.contains("the app ended before its host did"), "the run says what it found: {out}\n{err}");
        let said = "swift-tests SuiteTests: FAILED (1 passed, 0 failed, 1 left out, 1 failed outside every test)\n\
            swift-tests: 1 passed, 0 failed, 1 left out, 1 failed outside every test";
        assert!(out.ends_with(said), "{out}\n{err}");
    }

    /// What the host of a run that passes writes for the runner.
    const PASSED: &str = "running 1 test\nbegun S/passes()\ntest S/passes() ... ok\ntest result: ok. 1 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 1.00s\n";

    /// What the host of a run that fails its one test writes for the runner.
    const FAILED: &str = "running 1 test\nbegun S/fails()\nfailure S/fails(): nope\ntest S/fails() ... FAILED\ntest result: FAILED. 0 passed; 1 failed; 0 ignored; 0 measured; 0 filtered out; finished in 1.00s\n";

    /// What the runner says of [`FAILED`], the failure named and counted.
    const SAID_OF_FAILED: &str =
        "  cause of S/fails(): nope\n  FAILED S/fails()\nswift-tests SuiteTests: FAILED (0 passed, 1 failed)\nswift-tests: 0 passed, 1 failed";

    /// A run reads only the results its own host wrote. An install over an app keeps the app's Documents folder, so
    /// a run killed before its uninstall leaves its results on the phone, where the host writes over no file, and
    /// a folder of logs used again holds the copy that run took of them. Here a run passes and leaves both: the next
    /// one, which fails a test, says so, and one whose host keeps no results fails with nothing claimed of any test.
    #[test]
    #[cfg_attr(not(target_os = "macos"), ignore = "the runner writes the app's property lists with PlistBuddy, which only macOS has")]
    fn a_run_never_passes_on_results_its_own_host_did_not_write() {
        let phone = swift_phone();
        let (code, out, err) = swift_run(&phone, PASSED, PASSED);
        assert_eq!(code, Some(0), "{out}\n{err}");
        assert!(out.ends_with("swift-tests SuiteTests: ok (1 passed)\nswift-tests: 1 passed, 0 failed"), "{out}\n{err}");
        let killed_before_its_uninstall = || phone.write(&format!("phone/apps/{RUNNERS}swift-tests/Documents/results-1.txt"), PASSED);

        killed_before_its_uninstall();
        let (code, out, err) = swift_run(&phone, FAILED, FAILED);
        assert_eq!(
            (code, out.split_once("swift-tests\n").map_or("", |(_, said)| said)),
            (Some(1), SAID_OF_FAILED),
            "a run after one that passed says its own failure: {err}"
        );

        killed_before_its_uninstall();
        phone.write("phone/silent", "");
        let (code, out, err) = swift_run(&phone, PASSED, PASSED);
        assert_eq!(code, Some(1), "{out}\n{err}");
        assert!(out.ends_with("swift-tests"), "nothing is claimed of a launch that kept no results: {out}\n{err}");
        assert!(err.contains("swift-tests SuiteTests did not start its tests on the phone"), "{err}");
    }

    /// A launch whose app was let run is made once, whatever the runner could read of it: it may have failed a test, and
    /// a second launch that passed would pass over that. Here the one that runs fails a test, and a second would pass.
    /// The phone does not hand its results over, or the host kept none, or none that say its tests began: the run fails,
    /// says that what failed is not known and claims nothing of any test. The run says its failure where the phone hands
    /// the results over when it is asked again, and where it let the app run and answered that it had not.
    #[test]
    #[cfg_attr(not(target_os = "macos"), ignore = "the runner writes the app's property lists with PlistBuddy, which only macOS has")]
    fn a_launch_whose_app_ran_is_never_made_again() {
        let run_with = |file: &str, holds: &str| {
            let phone = swift_phone();
            phone.write("phone/results.2", PASSED);
            phone.write(&format!("phone/{file}"), holds);
            let (code, out, err) = swift_run(&phone, FAILED, FAILED);
            assert_eq!((code, on_the_phone(&phone, PHONE, "launches").as_str()), (Some(1), "launch\n"), "{file}: {out}\n{err}");
            (out, err)
        };
        for (file, holds) in [("uncopied", "1000"), ("silent", ""), ("results.1", "")] {
            let (out, err) = run_with(file, holds);
            assert!(out.ends_with("swift-tests"), "{file}: nothing is claimed of a launch whose results could not be read: {out}\n{err}");
            assert!(err.contains("though its app ran: what failed in it is not known"), "{file}: {err}");
            assert!(err.contains("test S/fails() ... FAILED"), "{file}: the launch's console is shown: {err}");
        }
        for (file, holds) in [("uncopied", "2"), ("unconfirmed", "")] {
            let (out, err) = run_with(file, holds);
            assert!(out.ends_with(SAID_OF_FAILED), "{file}: {out}\n{err}");
        }
    }

    /// A launch whose app was never let run did nothing, so it is made again. The app of the first, which the phone starts
    /// only as the second launch begins, is not that launch's own and is never let run: its tests would run with nothing
    /// to read them, and what failed in them would be lost behind a launch that passes. When the run ends, none of its
    /// apps is on the phone, and the one that is not the runner's still is.
    #[test]
    #[cfg_attr(not(target_os = "macos"), ignore = "the runner writes the app's property lists with PlistBuddy, which only macOS has")]
    fn a_launch_whose_app_never_ran_is_made_again_and_the_app_it_left_never_runs() {
        let phone = swift_phone();
        phone.write("phone/drops", "");
        let (code, out, err) = swift_run(&phone, PASSED, PASSED);
        assert_eq!((code, on_the_phone(&phone, PHONE, "launches").as_str()), (Some(0), "launch\nlaunch\n"), "{out}\n{err}");
        assert_eq!(on_the_phone(&phone, PHONE, "resumed"), "12\n", "only the second launch's own app was let run");
        assert_eq!(apps_on(&phone, PHONE), [NOT_THE_RUNNERS], "{out}\n{err}");
    }

    /// A run killed outright leaves its app on the phone, stopped or still to be started, and the next run lets only its
    /// own run: of the same app, whose tests would run with nothing to read them, and of another, beside which the phone
    /// starts no app at all. A run that cannot clear the phone of them stops before it builds anything, and names those
    /// the phone keeps.
    #[test]
    #[cfg_attr(not(target_os = "macos"), ignore = "the runner writes the app's property lists with PlistBuddy, which only macOS has")]
    fn an_app_an_earlier_run_left_on_the_phone_is_never_let_run() {
        let left_there = |process: &str, app: &str| {
            let phone = swift_phone();
            phone.mkdir(&format!("phone/apps/{RUNNERS}{app}/Documents"));
            phone.write(&format!("phone/{process}"), format!("{app}\n"));
            phone
        };
        for process in ["processes/9", "late.9"] {
            for app in ["swift-tests", "craftbridge-core-lib"] {
                let phone = left_there(process, app);
                let (code, out, err) = swift_run(&phone, PASSED, PASSED);
                assert_eq!((code, on_the_phone(&phone, PHONE, "launches").as_str()), (Some(0), "launch\n"), "{process} {app}: {out}\n{err}");
                assert_eq!(on_the_phone(&phone, PHONE, "resumed"), "11\n", "{process} {app}: only the launch's own app was let run");
                assert_eq!(apps_on(&phone, PHONE), [NOT_THE_RUNNERS], "{process} {app}: {out}\n{err}");
            }
        }
        for (file, named) in STAYS {
            let phone = left_there("processes/9", "swift-tests");
            phone.write(&format!("phone/{file}"), "1000");
            let (code, _, err) = swift_run(&phone, PASSED, PASSED);
            assert_eq!((code, on_the_phone(&phone, PHONE, "launches").as_str()), (Some(1), ""), "{file}: {err}");
            assert!(!phone.0.join("phone/built").exists(), "{file}: the run stops before it builds: {err}");
            assert!(err.contains(&format!("may still be on the phone: {named}")), "{file}: {err}");
            assert!(err.contains("the phone is not clear of what earlier runs put on it. "), "{file}: {err}");
            assert!(!err.contains("the tests passed"), "{file}: nothing was tested: {err}");
            assert_eq!(err.matches("may still be on the phone").count(), 1, "{file}: the phone is not asked all over again: {err}");
        }
    }

    /// What keeps an app of the runner's on the phone, and what the runner says may still be there: the phone does not
    /// list its apps, or does not take one off.
    const STAYS: [(&str, &str); 2] = [
        ("unlisted", "every app under io.github.christopherlinnett.craftbridge.devtest."),
        ("kept", "io.github.christopherlinnett.craftbridge.devtest.swift-tests"),
    ];

    /// A run that leaves an app of its own on the phone ends as a failed one, though every test passed: it names what may
    /// be there, and says that nothing else failed it. Where a test failed it says that failure as it always does, and
    /// not that the tests passed. A phone that refuses once and answers when it is asked again costs no run anything.
    #[test]
    #[cfg_attr(not(target_os = "macos"), ignore = "the runner writes the app's property lists with PlistBuddy, which only macOS has")]
    fn a_run_that_leaves_an_app_on_the_phone_ends_as_a_failed_one() {
        let run_with = |file: &str, refusals: &str, results: &str| {
            let phone = swift_phone();
            phone.write(&format!("phone/later/{file}"), refusals);
            let (code, out, err) = swift_run(&phone, results, results);
            (code, out, err, apps_on(&phone, PHONE))
        };
        for (file, named) in STAYS {
            let (code, out, err, apps) = run_with(file, "1", PASSED);
            assert_eq!((code, err.as_str(), apps.as_slice()), (Some(0), "", [NOT_THE_RUNNERS.to_string()].as_slice()), "{file}, once: {out}");

            for (results, said, passed) in [(PASSED, "swift-tests: 1 passed, 0 failed", true), (FAILED, SAID_OF_FAILED, false)] {
                let (code, out, err, apps) = run_with(file, "1000", results);
                assert_eq!((code, apps.len()), (Some(1), 3), "{file}: both apps stay beside the one that is not the runner's: {out}\n{err}");
                assert!(out.ends_with(said), "{file}: {out}");
                assert!(err.contains(&format!("may still be on the phone: {named}")), "{file}: {err}");
                assert_eq!(err.contains("the tests passed, and the run fails for that alone"), passed, "{file}: {err}");
            }
        }
    }

    /// Two runs for two phones may share a checkout, and with it the build folder. Each puts on its phone the bundle its
    /// own build made. Here the second starts once the first has built its bundle and before the first has taken it: it
    /// waits, and builds as soon as the first has, while that one's tests still run.
    #[test]
    #[cfg_attr(not(target_os = "macos"), ignore = "the runner writes the app's property lists with PlistBuddy, which only macOS has")]
    fn a_run_tests_what_it_built_though_another_run_of_the_checkout_builds_too() {
        use crate::lock_run::tests::PATIENCE;
        let checkout = swift_phone();
        let of = |(phone, _): (&str, &str), file: &str| checkout.0.join(phone).join(file);
        checkout.write("phone/held", "");
        checkout.write("phone/busy", "");
        std::thread::scope(|runs| {
            let first = runs.spawn(|| swift_run(&checkout, PASSED, PASSED));
            let first_built = craftbridge_process::poll_until(PATIENCE, || of(PHONE, "built").exists());
            let said = checkout.0.join("second-run.txt");
            let mut second = swift_run_on(OTHER_PHONE, &checkout, PASSED, PASSED);
            let mut second = second.stdout(std::fs::File::create(&said).unwrap()).spawn().unwrap();
            let waits = || std::fs::read_to_string(&said).unwrap().contains(crate::swap::WAITING);
            craftbridge_process::poll_until(PATIENCE, || waits() || of(OTHER_PHONE, "built").exists());
            let built_over_the_first = of(OTHER_PHONE, "built").exists();
            std::fs::remove_file(of(PHONE, "held")).unwrap();
            let built_beside_its_tests = craftbridge_process::poll_until(PATIENCE / 2, || of(OTHER_PHONE, "built").exists());
            std::fs::remove_file(of(PHONE, "busy")).unwrap();
            let (first, second) = (first.join().unwrap(), second.wait().unwrap());
            assert_eq!((first.0, second.code()), (Some(0), Some(0)), "{first:?}");
            assert_eq!(
                [PHONE, OTHER_PHONE].map(|phone| on_the_phone(&checkout, phone, "installed")),
                [PHONE, OTHER_PHONE].map(|(phone, _)| checkout.0.join(phone).display().to_string()),
                "each phone holds the bundle its own run built"
            );
            assert_eq!((first_built, built_over_the_first, built_beside_its_tests), (true, false, true));
        });
    }

    /// A run tests only what its own build made. The build folder keeps the bundles of earlier builds, and a test
    /// target this build made no bundle of would pass on the tests an earlier one built.
    #[test]
    #[cfg_attr(not(target_os = "macos"), ignore = "the runner writes the app's property lists with PlistBuddy, which only macOS has")]
    fn a_run_takes_no_test_bundle_an_earlier_build_left() {
        let phone = swift_phone();
        let products = "ios/sdk/.build/device-tests/Build/Products/Debug-iphoneos";
        phone.write(&format!("{products}/SuiteTests.xctest/SuiteTests"), "built by an earlier run\n");
        phone.write("phone/unbuilt", "");
        let (code, _, err) = swift_run(&phone, PASSED, PASSED);
        assert_eq!((code, err), (Some(1), format!("ios-device-test: no test bundle SuiteTests.xctest in {products}")));
    }

    /// A launch does only what its own app asks. The runner reads the app's requests from the launch's log from its
    /// first moment, and a folder of logs used again holds an earlier run's under the same name. The one here cannot
    /// be written over, so no output of the launch's own takes its place before the runner reads it.
    #[test]
    #[cfg_attr(not(target_os = "macos"), ignore = "the runner writes the app's property lists with PlistBuddy, which only macOS has")]
    fn a_launch_does_nothing_an_earlier_run_asked_for() {
        let phone = swift_phone();
        let log = "phone/logs/swift-tests.SuiteTests.log";
        phone.write(log, "craftbridge-runner: send the app to the background for 1 seconds\n");
        let _unwritable = crate::scratch::Withheld::new(phone.0.join(log), 0o400);
        let (code, _, err) = swift_run(&phone, PASSED, PASSED);
        assert_eq!((code, err.as_str()), (Some(0), ""), "an earlier run's request is not this app's");
    }
}

/// The one reading of the root, proved: the folder found from the run, its checks, and the refusal of
/// a binary that belongs to one tree but was handed another.
#[cfg(test)]
mod repository {
    use super::*;
    use crate::scratch::Scratch;
    use std::ffi::OsString;

    /// A scratch folder under `inside` holding every marker file: a CraftBridge tree as far as these
    /// checks go.
    fn tree_in(inside: &Path, tag: &str) -> Scratch {
        let scratch = Scratch(crate::scratch::create_in(inside, tag).unwrap());
        for marker in REPOSITORY_MARKERS {
            scratch.write(marker, "x\n");
        }
        scratch
    }

    fn tree(tag: &str) -> Scratch {
        tree_in(&std::env::temp_dir(), tag)
    }

    /// A tree that is a git checkout of its own, as a copy of a checkout is to git.
    fn checkout(tag: &str) -> Scratch {
        let checkout = tree(tag);
        crate::git::output(&checkout.0, &["init", "-q"]).unwrap();
        checkout
    }

    /// The refusal of a binary built in `built` and run for the tree `copy`, in its exact words.
    fn refusal(built: &Path, copy: &Path) -> String {
        format!(
            "this binary was built in `{}` but was run for `{}`; a copy of a tree that kept another tree's build folder runs that other tree's xtask: build in the tree to work on, or run that tree's own tools/ scripts",
            built.display(),
            resolved(copy).unwrap().display()
        )
    }

    /// A run in its own tree passes the whole check: the tree found from the run is the tree the
    /// binary was built in, whichever hand named it — a `tools/` script's or the working folder's.
    #[test]
    fn this_binary_finds_the_tree_it_was_built_in() {
        assert_eq!(repo_root(), built_root().unwrap());
    }

    /// The variable xtask reads is the one every `tools/` script exports, spelt once on each side.
    #[test]
    fn the_variable_read_is_the_one_tools_env_sh_exports() {
        let env = std::fs::read_to_string(repo_root().join("tools/env.sh")).unwrap();
        assert!(env.lines().any(|line| line == format!("export {NAMED_TREE}")), "tools/env.sh exports no {NAMED_TREE}");
    }

    /// A binary built here and run in a copy refuses, whether a `tools/` script of the copy named the copy
    /// or the copy's own checkout answers git, and its words name both trees: the tree it was built in,
    /// which it would otherwise rewrite, and the copy it was run for.
    #[test]
    fn a_binary_run_in_a_copy_is_refused_naming_both_trees() {
        let built = built_root().unwrap();
        let named = tree("root-named-copy");
        assert_eq!(root_of_run(&built, &named.0.join("rust"), Some(&named.0)).unwrap_err(), refusal(&built, &named.0));
        let checkout = checkout("root-git-copy");
        assert_eq!(root_of_run(&built, &checkout.0.join("tools"), None).unwrap_err(), refusal(&built, &checkout.0));
    }

    /// The variable a `tools/` script sets outlives the script, so it counts only for a run standing
    /// inside the tree it names. A run in a copy that inherited the original's variable is refused as the
    /// copy: taking the variable there would hand the original's stale binary its own tree to write. A run
    /// in its own tree works on it, whatever tree an inherited variable names.
    #[test]
    fn a_tree_a_tools_script_named_counts_only_for_a_run_inside_it() {
        let built = built_root().unwrap();
        let checkout = checkout("root-inherited");
        assert_eq!(root_of_run(&built, &checkout.0, Some(&built)).unwrap_err(), refusal(&built, &checkout.0));
        let plain = tree("root-inherited-plain");
        assert_eq!(
            root_of_run(&built, &plain.0, Some(&built)).unwrap_err(),
            format!(
                "no tree to work on is named: `{}` stands outside `{}`, the tree CRAFTBRIDGE_ROOT names, and inside no git checkout; run xtask from inside a CraftBridge tree or through its tools/ scripts",
                plain.0.display(),
                built.display()
            )
        );
        assert_eq!(root_of_run(&built, &built.join("rust/xtask"), Some(&checkout.0)).unwrap(), built);
    }

    /// The tree a `tools/` script names, and its run stands in, passes, whether or not git knows it and
    /// whatever path the script reached it by: this is every gate run, every doctor run, every tools
    /// script. The tree is named as the build names it.
    #[test]
    fn the_tree_a_tools_script_names_and_stands_in_passes() {
        let built = built_root().unwrap();
        assert_eq!(root_of_run(&built, &built.join("rust/xtask"), Some(&built)).unwrap(), built);
        let unknown_to_git = tree("root-unknown-to-git");
        let own = resolved(&unknown_to_git.0).unwrap();
        let parent = Scratch::new("root-named-through-a-link");
        let link = parent.0.join("tree");
        std::os::unix::fs::symlink(&unknown_to_git.0, &link).unwrap();
        for named in [unknown_to_git.0.as_path(), link.as_path()] {
            assert_eq!(root_of_run(&own, &own.join("tools"), Some(named)).unwrap(), own, "{}", named.display());
        }
        assert_eq!(
            root_of_run(&own, &own, None).unwrap_err(),
            format!(
                "no tree to work on is named: no tools script set CRAFTBRIDGE_ROOT and `{}` stands inside no git checkout; run xtask from inside a CraftBridge tree or through its tools/ scripts",
                own.display()
            ),
            "by hand, a tree git does not know is named by nothing"
        );
    }

    /// Every path to the tree is the tree, and a copy is never it: through a link, which resolving the
    /// path also settles, and in another case where the disk folds case.
    #[test]
    fn a_tree_reached_through_a_link_or_in_another_case_is_the_tree_itself_and_a_copy_is_not() {
        let real = tree("root-real");
        let parent = Scratch::new("root-link");
        let link = parent.0.join("worktree");
        std::os::unix::fs::symlink(&real.0, &link).unwrap();
        assert!(same_folder(&real.0, &link));
        assert_eq!(craftbridge_tree(&link, "the hand").unwrap(), resolved(&real.0).unwrap());
        assert!(!same_folder(&real.0, &tree("root-copy").0));
        let built = built_root().unwrap();
        let shouted = PathBuf::from(built.to_string_lossy().to_uppercase());
        if shouted.exists() {
            assert!(same_folder(&built, &shouted), "{} is {} on a disk that folds case", shouted.display(), built.display());
        }
    }

    /// On macOS the data volume's own path to a folder, behind a firmlink, is the folder itself, though
    /// resolving the path leaves it as spelt: a `tools/` script started through it names its own tree.
    #[test]
    #[cfg(target_os = "macos")]
    fn a_tree_reached_through_a_firmlink_is_the_tree_itself() {
        let real = tree_in(Path::new("/private/tmp"), "root-firmlink");
        let own = resolved(&real.0).unwrap();
        let firmlinked = Path::new("/System/Volumes/Data").join(own.strip_prefix("/").unwrap());
        assert!(same_folder(&own, &firmlinked), "{} is {} through the data volume's firmlink", firmlinked.display(), own.display());
        assert_eq!(root_of_run(&own, &own.join("rust"), Some(&firmlinked)).unwrap(), own);
    }

    /// A command is refused before it runs, any command, even one that reads no tree: `dispatch` takes
    /// its tree from the one reading, never from where the binary was built. The child runs a command in
    /// its own tree, where it passes, and the same command in a copy whose tools script named it.
    #[test]
    fn a_command_run_in_a_copy_is_refused_before_it_runs() {
        let copy = tree("root-command");
        craftbridge_process::rerun(
            "repository::child_runs_a_command_here_and_in_the_copy",
            &[(NAMED_TREE, copy.0.as_os_str())],
            "the command ran in the copy, or not in its own tree",
        )
        .unwrap();
    }

    /// The child half of the test above: alone in a process of its own, it may move its working folder.
    #[test]
    #[ignore = "run by a_command_run_in_a_copy_is_refused_before_it_runs, with a copy's tools script's variable"]
    fn child_runs_a_command_here_and_in_the_copy() {
        let copy = PathBuf::from(std::env::var_os(NAMED_TREE).unwrap());
        let log = Scratch::new("root-command-log");
        log.write("gradle.log", "> Task :core:compileKotlin\n");
        let skipped_tasks = || dispatch([OsString::from("skipped-tasks"), log.0.join("gradle.log").into_os_string()].into_iter());
        assert_eq!(skipped_tasks(), ExitCode::SUCCESS, "standing in its own tree, under a variable naming another, the binary runs the command");
        std::env::set_current_dir(&copy).unwrap();
        assert_eq!(
            skipped_tasks(),
            ExitCode::from(MISUSE),
            "standing in the copy its tools script named, the binary must refuse the command with the exit of a run that cannot proceed"
        );
    }

    /// The top level is the checkout the folder stands in, found through `crate::git` — whose removal
    /// of git's repository variables is what keeps a hook's git folder from naming it — and nothing is
    /// found where no checkout stands. A worktree's top level is the worktree, and a plain copy of it
    /// answers git with itself: carrying its own `.git` file, it is a tree of its own to git wherever
    /// it stands, which is what makes a copy differ from the tree the copied binary was built for —
    /// and so be refused.
    #[test]
    fn the_git_top_level_names_the_checkout_a_folder_stands_in() {
        let checkout = checkout("root-git");
        let nested = checkout.0.join("rust/xtask");
        std::fs::create_dir_all(&nested).unwrap();
        assert_eq!(git_top_level(&nested).unwrap(), resolved(&checkout.0).unwrap());
        assert_eq!(git_top_level(&Scratch::new("root-nogit").0), None);
        crate::git::commit_all(&checkout.0, "base");
        let worktree = checkout.0.join("wt");
        crate::git::output(&checkout.0, &["worktree", "add", "-q", worktree.to_str().unwrap(), "-b", "wt"]).unwrap();
        assert_eq!(git_top_level(&worktree).unwrap(), resolved(&worktree).unwrap());
        let copy = Scratch::new("root-wtcopy");
        crate::scratch::copy_tree(&worktree, &copy.0);
        assert_eq!(git_top_level(&copy.0).unwrap(), resolved(&copy.0).unwrap());
    }

    /// A folder is refused as what it lacks, so the fix says what the tree is missing.
    #[test]
    fn a_folder_that_holds_nothing_of_a_tree_is_named_by_what_it_lacks() {
        let scratch = Scratch::new("root-plain");
        let (held, lacked) = REPOSITORY_MARKERS.split_first().unwrap();
        scratch.write(held, "x\n");
        let error = craftbridge_tree(&scratch.0, "the hand").unwrap_err();
        assert_eq!(error, format!("the hand `{}` holds no CraftBridge tree (no {})", scratch.0.display(), lacked.join(", no ")));
        let ok = tree("root-ok");
        assert_eq!(craftbridge_tree(&ok.0, "the hand").unwrap(), resolved(&ok.0).unwrap());
    }
}
