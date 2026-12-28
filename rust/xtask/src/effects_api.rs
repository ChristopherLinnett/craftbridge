//! The generators behind `generated/api-surface.json` and the facade model planned from it, the Swift and
//! Kotlin facades, the conformance corpus's item references and the figures of the pin it names, the
//! descriptions of the read tools' replies the surface carries, and the comparison of two surfaces the upstream
//! update makes: the codegen binary, and the conformance runner, built and run by cargo; and the generator of
//! the plugin's pin constant, which builds nothing.
//!
//! The codegen links the pinned EffectCraft and reads its command registry at run time, and xtask may not
//! depend on a host tool, so xtask asks cargo for the binary and runs it. The pin the surface records is
//! the commit Cargo builds for the pin `rust/Cargo.toml` writes, in full as `rust/Cargo.lock` records it,
//! read by the upstream rule's own readers: the rule takes the pin in full or abbreviated, and the
//! surface's schema wants at least eight digits, so the spelling never reaches the surface. The pin constant
//! takes the same full commit. Its file is a module of the plugin, which both binaries link, so neither can be
//! built in a checkout that lacks it: xtask writes it itself, before them (`crate::generate`).

use std::path::{Path, PathBuf};
use std::process::Command;

/// Where the surface lives: the folder of the crate that writes it.
pub(crate) const OUTPUT_DIR: &str = "rust/effects/craftbridge-effects-codegen/generated";

/// Where the Swift facade lives: the generated folder of the plugin's Swift target.
pub(crate) const SWIFT_OUTPUT_DIR: &str = "ios/sdk/Sources/CraftBridgeEffects/Generated";

/// Where the Kotlin facade lives: the folder of the package it declares, inside the generated Kotlin source
/// folder of the plugin's Android module. It owns that folder alone, so the UniFFI bindings generator can
/// own the module's `ffi` package folder beside it.
pub(crate) const KOTLIN_OUTPUT_DIR: &str = "android/sdk/effects/src/generated/kotlin/io/github/christopherlinnett/craftbridge/effects";

/// Where the plugin's pin constant lives: the generated folder of the plugin's own source.
pub(crate) const VERSION_OUTPUT_DIR: &str = "rust/effects/craftbridge-effects/src/generated";

/// The pin constant's generator, as the registry and the file's own header name it.
pub(crate) const VERSION_GENERATOR: &str = "effects-version";

/// The pin constant's file inside [`VERSION_OUTPUT_DIR`], a module of the plugin.
const VERSION_FILE_NAME: &str = "version.rs";

/// Where the command reference lives: the generated folder of the docs tree.
pub(crate) const DOCS_OUTPUT_DIR: &str = "docs/generated";

/// Where the corpus's item references live: a generated folder inside the corpus's own, which the emulator's
/// instrumented checks get as assets of the folder the build already packs, and the simulator's read beside
/// the corpus, as both read the corpus.
pub(crate) const REFERENCES_OUTPUT_DIR: &str = "conformance/effects/references/generated";

/// Where the figures of the pin the corpus names live: a folder beside the references', which the phones'
/// tests get as they get that one.
pub(crate) const FIGURES_OUTPUT_DIR: &str = "conformance/effects/figures/generated";

/// The figures' file inside [`FIGURES_OUTPUT_DIR`], which the descriptions' generator hands the runner.
const FIGURES_FILE_NAME: &str = "pin-figures.json";

/// The conformance corpus the references are read from.
const CORPUS_FILE: &str = "conformance/effects/corpus.toml";

/// The codegen's package, and the binary it builds.
const CODEGEN: &str = "craftbridge-effects-codegen";

/// Where the descriptions of the read tools' replies live: the folder of the conformance runner, which
/// writes them.
pub(crate) const REPLIES_OUTPUT_DIR: &str = "rust/effects/craftbridge-effects-conformance/generated";

/// The descriptions' file inside [`REPLIES_OUTPUT_DIR`], which the surface's generator hands the codegen: the
/// name the crate that holds the descriptions' definition gives it, under which the runner writes it.
pub(crate) const REPLIES_FILE_NAME: &str = craftbridge_read_replies::FILE_NAME;

/// The conformance runner's package, and the binary it builds.
const CONFORMANCE: &str = "craftbridge-effects-conformance";

/// The codegen's command that prints how many words the largest enum key of the pinned registry's commands
/// offers.
const LARGEST_ENUM: &str = "largest-enum";

/// Write the surface into `out_dir`, carrying the descriptions of the read tools' replies this run wrote
/// ([`generate_replies`], which the registry runs before it), and then the facade model planned from it. Both
/// files are this one step's, written into this one folder: the model is rendered from the surface file the
/// step has just written, so the pair cannot come apart — a pin move rewrites the surface and the model with it.
pub(crate) fn generate(out_dir: &Path, written: &crate::generate::Written) -> Result<(), String> {
    let replies = written.output(REPLIES_OUTPUT_DIR)?.join(REPLIES_FILE_NAME);
    run_codegen(&["surface", "--pin", &pinned_commit(&crate::repository_root()?)?, &replies.to_string_lossy()], out_dir)?;
    run_codegen(&["facade-model", &out_dir.join(SURFACE_FILE_NAME).to_string_lossy()], out_dir)
}

/// Write the pin constant into `out_dir`.
pub(crate) fn generate_version(out_dir: &Path, _written: &crate::generate::Written) -> Result<(), String> {
    write_version(&crate::repository_root()?, out_dir)
}

/// Write the constant of the pin the tree at `root` holds into `out_dir`, from its manifest and lock alone.
fn write_version(root: &Path, out_dir: &Path) -> Result<(), String> {
    let file = out_dir.join(VERSION_FILE_NAME);
    std::fs::write(&file, version_module(&pinned_commit(root)?)?).map_err(|error| format!("could not write {}: {error}", file.display()))
}

/// The text of the plugin's module that holds `pin`, the full commit, refused unless it is a commit id, which a
/// string literal holds as it is.
fn version_module(pin: &str) -> Result<String, String> {
    crate::upstream::commit_id(pin)?;
    Ok(format!(
        "{}\
         // Change the generator, which takes the commit rust/Cargo.toml pins.\n\
         \n\
         /// The commit of EffectCraft this plugin is built from, in full, so the same pin reads the same however `rust/Cargo.toml` spells it.\n\
         pub(crate) const ENGINE_PIN: &str = \"{pin}\";\n",
        crate::generated::notice(VERSION_GENERATOR)
    ))
}

/// Write the figures of the pin the corpus names into `out_dir`.
pub(crate) fn generate_figures(out_dir: &Path, _written: &crate::generate::Written) -> Result<(), String> {
    run_codegen(&["figures"], out_dir)
}

/// The commit Cargo builds for the pin `rust/Cargo.toml` writes, in full.
fn pinned_commit(root: &Path) -> Result<String, String> {
    let pin = crate::upstream::manifest_pin(root)?;
    crate::upstream::locked_effectcraft_commit(&crate::scan::read_text(&root.join("rust/Cargo.lock"))?, &pin)
}

/// Write the Swift facade into `out_dir`, from the surface file this run wrote ([`written_surface`]).
pub(crate) fn generate_swift(out_dir: &Path, written: &crate::generate::Written) -> Result<(), String> {
    run_codegen(&["swift", &written_surface(written)?], out_dir)
}

/// Write the command reference into `out_dir`, from the surface file this run wrote ([`written_surface`]).
pub(crate) fn generate_docs(out_dir: &Path, written: &crate::generate::Written) -> Result<(), String> {
    run_codegen(&["docs", &written_surface(written)?], out_dir)
}

/// Write the corpus's item references into `out_dir`, their keys typed by the surface file this run wrote, as
/// the facades' are ([`written_surface`]).
pub(crate) fn generate_corpus_references(out_dir: &Path, written: &crate::generate::Written) -> Result<(), String> {
    let corpus = crate::repository_root()?.join(CORPUS_FILE);
    run_codegen(&["corpus-references", &written_surface(written)?, &corpus.to_string_lossy()], out_dir)
}

/// Write the Kotlin facade into `out_dir`, from the surface file this run wrote ([`written_surface`]).
pub(crate) fn generate_kotlin(out_dir: &Path, written: &crate::generate::Written) -> Result<(), String> {
    run_codegen(&["kotlin", &written_surface(written)?], out_dir)
}

/// The surface file this run wrote, which both facades, the command reference and the corpus's item references
/// are made from, as the facade model is: the surface holds the keys the codegen's probe found, which only the
/// run that probed knows. The registry runs their generators after the one that writes the
/// file, so each reads the surface the same run puts in place, or compares under `--check`, never the copy
/// the tree held before.
fn written_surface(written: &crate::generate::Written) -> Result<String, String> {
    Ok(written.output(OUTPUT_DIR)?.join(SURFACE_FILE_NAME).to_string_lossy().into_owned())
}

/// Write the descriptions of the read tools' replies into `out_dir`: the conformance runner runs the corpus
/// on the plug-in to read them, and holds a field of words to the most words an enum key of the engine's
/// commands offers, which the codegen reads from the pinned registry as the surface types its keys. The
/// surface carries the descriptions, so they are made before it, and after the figures the corpus names. A step
/// of the corpus asks for the GPU, so on a machine that gives none a plain regeneration keeps the folder as the
/// repository holds it ([`made_or_kept`]), and the surface carries the descriptions it holds: the hosted macOS job,
/// which has a GPU, makes them again, and its `generated` stage fails on a file that parts from what it makes. A pin
/// move keeps nothing so, and stops there.
pub(crate) fn generate_replies(out_dir: &Path, written: &crate::generate::Written) -> Result<(), String> {
    let largest = String::from_utf8_lossy(&run_built(CODEGEN, &[LARGEST_ENUM], None)?).trim().to_string();
    // This run's figures, never the tree's: the runner holds each step to the corpus, and on a pin move the tree
    // still holds the figures of the revision before.
    let figures = written.output(FIGURES_OUTPUT_DIR)?.join(FIGURES_FILE_NAME);
    let output = output_of(CONFORMANCE, &["--figures", &figures.to_string_lossy(), "--largest-enum", &largest, "--replies"], Some(out_dir))?;
    let committed = crate::repository_root()?.join(REPLIES_OUTPUT_DIR);
    made_or_kept(output.status.code(), &output.stderr, &committed, out_dir, written.keeping())
}

/// The conformance runner's status for `--replies` on a machine that gives no GPU, where a step of the corpus
/// asks for one (its `main.rs`): it describes nothing, and says why on one line.
const NO_GPU: i32 = 3;

/// The descriptions the runner was asked for, judged from how it ended: written into `out_dir`; or, on a machine
/// that gives no GPU, the files of `committed`, the folder as the repository holds it, copied there unchanged and
/// the runner's reason said on one line, so the other generators still put theirs in place; or its failure. A run
/// that keeps nothing as the tree holds it, as a pin move's, stops on a machine that gives no GPU: its surface is
/// judged against the revision before, and descriptions kept from that revision say nothing of the new one's
/// replies, so no verdict on them may stand.
fn made_or_kept(code: Option<i32>, stderr: &[u8], committed: &Path, out_dir: &Path, keeping: crate::generate::Keeping) -> Result<(), String> {
    let said = String::from_utf8_lossy(stderr).trim().to_string();
    match code {
        Some(0) => Ok(()),
        Some(NO_GPU) if keeping == crate::generate::Keeping::Refused => Err(format!(
            "the descriptions of the read tools' replies need a GPU host to be made fresh for the new revision, and this machine gives none: run the move where one is ({said})"
        )),
        Some(NO_GPU) => {
            crate::bindings::copy_into(committed, &crate::bindings::files_under(committed)?, out_dir)?;
            crate::say(
                "generate",
                &format!("effects-read-replies keeps {REPLIES_OUTPUT_DIR} as the repository holds it, for the hosted macOS job to make again: {said}"),
            )
        }
        other => Err(format!("{CONFORMANCE} ended with {other:?}: {said}")),
    }
}

/// Build the codegen and run it with `args` and the output folder.
fn run_codegen(args: &[&str], out_dir: &Path) -> Result<(), String> {
    run_built(CODEGEN, args, Some(out_dir)).map(drop)
}

/// Build `package` and run its binary with `args`, and the output folder after them when there is one: what
/// it wrote on standard output, once it ended well.
fn run_built(package: &str, args: &[&str], out_dir: Option<&Path>) -> Result<Vec<u8>, String> {
    let output = output_of(package, args, out_dir)?;
    if output.status.success() {
        Ok(output.stdout)
    } else {
        Err(format!("{package} exited with {}: {}", output.status, String::from_utf8_lossy(&output.stderr).trim()))
    }
}

/// Build `package` and run its binary with `args`, and the output folder after them when there is one, however
/// it ends.
fn output_of(package: &str, args: &[&str], out_dir: Option<&Path>) -> Result<std::process::Output, String> {
    let binary = build_binary(&crate::repository_root()?.join("rust"), package)?;
    craftbridge_process::guarded_output_of(Command::new(&binary).args(args).args(out_dir))
}

/// The surface file's name, inside [`OUTPUT_DIR`] and inside any folder the codegen's `surface` command is
/// asked to write into.
pub(crate) const SURFACE_FILE_NAME: &str = "api-surface.json";

/// The surface file inside [`OUTPUT_DIR`].
pub(crate) const SURFACE_FILE: &str = "rust/effects/craftbridge-effects-codegen/generated/api-surface.json";

/// The facade model inside [`OUTPUT_DIR`], whose namespaces hold the commands an app can call and no other.
pub(crate) const FACADE_MODEL_FILE: &str = "rust/effects/craftbridge-effects-codegen/generated/facade-model.json";

/// What the codegen's `diff` found between two surfaces.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct SurfaceDiff {
    /// An app written against the old surface can fail to build or run against the new one.
    pub(crate) breaking: bool,
    /// The codegen's listing of what was added, removed and changed.
    pub(crate) report: String,
}

/// The codegen's exit code for a breaking change (`craftbridge-effects-codegen diff`): 0 is a compatible
/// difference, and any other code is the tool failing.
const BREAKING: i32 = 2;

/// Read the codegen's judgement of `diff <old> <new>` from how it ended.
fn judged(code: Option<i32>, stdout: &[u8], stderr: &[u8]) -> Result<SurfaceDiff, String> {
    let report = String::from_utf8_lossy(stdout).trim_end().to_string();
    match code {
        Some(0) => Ok(SurfaceDiff { breaking: false, report }),
        Some(BREAKING) => Ok(SurfaceDiff { breaking: true, report }),
        other => Err(format!("{CODEGEN} diff ended with {other:?}: {}", String::from_utf8_lossy(stderr).trim())),
    }
}

/// Run the codegen's `diff`, built from the workspace at `root`, on two surface files: what changed, and
/// whether it breaks an app.
pub(crate) fn diff(root: &Path, old: &Path, new: &Path) -> Result<SurfaceDiff, String> {
    let binary = build_binary(&root.join("rust"), CODEGEN)?;
    let output = Command::new(&binary).arg("diff").arg(old).arg(new).output().map_err(|error| format!("cannot run {}: {error}", binary.display()))?;
    judged(output.status.code(), &output.stdout, &output.stderr)
}

/// Build `package` and return the path of its binary, as Cargo reports it.
fn build_binary(rust_dir: &Path, package: &str) -> Result<PathBuf, String> {
    let artifacts = crate::compiled::build(rust_dir, &[package])?;
    crate::compiled::executable_of(&artifacts, package).ok_or_else(|| format!("cargo built {package} but reported no binary for it"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::generate::Keeping;

    #[test]
    fn a_diff_is_breaking_only_when_the_codegen_says_so() {
        assert_eq!(judged(Some(0), b"+ command a\n", b"").map(|found| found.breaking), Ok(false));
        let breaking = judged(Some(2), b"- command a\n", b"").unwrap();
        assert!(breaking.breaking && breaking.report == "- command a");
        assert!(judged(Some(1), b"", b"no such file").is_err_and(|error| error.contains("no such file")), "a tool that failed judged nothing");
        assert!(judged(None, b"", b"").is_err(), "nor one a signal ended");
    }

    /// The runner's descriptions stand where it wrote them; on a machine that gives no GPU the repository's
    /// folder is kept unchanged, so the run goes on and the other generators put theirs in place; any other end
    /// is the run's failure, in the runner's words.
    #[test]
    fn the_descriptions_are_kept_as_the_repository_holds_them_where_the_machine_gives_no_gpu() {
        let scratch = crate::scratch::Scratch::new("replies-kept");
        let (committed, out_dir) = (scratch.0.join("committed"), scratch.0.join("out"));
        std::fs::create_dir_all(&committed).unwrap();
        std::fs::write(committed.join(REPLIES_FILE_NAME), "{\"reads\": []}\n").unwrap();
        assert_eq!(made_or_kept(Some(0), b"", &committed, &out_dir, Keeping::Allowed), Ok(()));
        assert!(!out_dir.exists(), "the runner's own file is the one that stands");
        let said = b"craftbridge-effects-conformance: T8 asks for the GPU, and this machine gives none (cpu)\n";
        assert_eq!(made_or_kept(Some(NO_GPU), said, &committed, &out_dir, Keeping::Allowed), Ok(()));
        assert_eq!(std::fs::read(out_dir.join(REPLIES_FILE_NAME)).unwrap(), std::fs::read(committed.join(REPLIES_FILE_NAME)).unwrap());
        let failed = made_or_kept(Some(2), b"T8: step 0 failed", &committed, &out_dir, Keeping::Allowed).unwrap_err();
        assert!(failed.contains("ended with Some(2): T8: step 0 failed"), "{failed}");
        assert!(made_or_kept(None, b"", &committed, &out_dir, Keeping::Allowed).is_err(), "nor one a signal ended");
    }

    /// A pin move keeps no descriptions on a machine that gives no GPU, as the runner's status for it says: the move
    /// stops there, saying that the descriptions need a GPU host to be made fresh and that the move must run where one
    /// is, and nothing is copied for the surface to carry, so no verdict on replies it did not see is ever reached.
    /// Where the runner made them, the move goes on.
    #[test]
    fn a_pin_move_stops_where_the_machine_gives_no_gpu_to_make_the_descriptions_fresh() {
        let scratch = crate::scratch::Scratch::new("replies-move");
        let (committed, out_dir) = (scratch.0.join("committed"), scratch.0.join("out"));
        std::fs::create_dir_all(&committed).unwrap();
        std::fs::write(committed.join(REPLIES_FILE_NAME), "{\"reads\": []}\n").unwrap();
        let said = b"craftbridge-effects-conformance: T8 asks for the GPU, and this machine gives none (cpu)\n";
        assert_eq!(
            made_or_kept(Some(NO_GPU), said, &committed, &out_dir, Keeping::Refused),
            Err("the descriptions of the read tools' replies need a GPU host to be made fresh for the new revision, and this machine gives none: run the move where one is (craftbridge-effects-conformance: T8 asks for the GPU, and this machine gives none (cpu))".to_string())
        );
        assert!(!out_dir.exists(), "nothing kept for the surface to carry");
        assert_eq!(made_or_kept(Some(0), b"", &committed, &out_dir, Keeping::Refused), Ok(()), "descriptions made fresh");
        assert!(made_or_kept(Some(2), b"T8: step 0 failed", &committed, &out_dir, Keeping::Refused).is_err());
    }

    #[test]
    fn the_surface_file_is_where_the_generator_writes_it() {
        assert_eq!(SURFACE_FILE, format!("{OUTPUT_DIR}/{SURFACE_FILE_NAME}"));
        assert_eq!(FACADE_MODEL_FILE, format!("{OUTPUT_DIR}/facade-model.json"));
    }

    #[test]
    fn a_surface_that_lost_a_command_is_a_breaking_change_to_the_real_codegen() {
        let root = crate::repo_root();
        let smaller: serde_json::Value = serde_json::from_str(&std::fs::read_to_string(root.join(SURFACE_FILE)).unwrap()).unwrap();
        // The command lost is one no mark keeps from apps, which is what the schema's defaults leave it: the
        // loss of a command the confined engine or the plugin refuses breaks no app, so whichever command a
        // pin happens to list must not decide what this test expects.
        let mut surface = smaller.clone();
        let commands = surface.get_mut("commands").and_then(serde_json::Value::as_array_mut).expect("the surface lists its commands");
        commands.push(serde_json::json!({"id": "probe.lost", "label": "Lost", "params": "{}", "journal": false, "keys": []}));
        let scratch = crate::scratch::Scratch::new("surface-diff");
        scratch.write("old.json", serde_json::to_string(&surface).unwrap());
        scratch.write("new.json", serde_json::to_string(&smaller).unwrap());
        let found = diff(&root, &scratch.0.join("old.json"), &scratch.0.join("new.json")).unwrap();
        assert!(found.breaking && found.report.contains("probe.lost"), "the loss of a command an app can call breaks it: {}", found.report);
        let same = diff(&root, &scratch.0.join("old.json"), &scratch.0.join("old.json")).unwrap();
        assert!(!same.breaking && same.report.contains("0 added, 0 removed, 0 changed"), "{}", same.report);
    }

    #[test]
    fn the_binary_is_the_codegens_own_executable() {
        let messages = [
            r#"{"reason":"compiler-artifact","target":{"name":"serde_json","kind":["lib"]},"executable":null}"#,
            r#"{"reason":"compiler-artifact","target":{"name":"craftbridge-effects-codegen","kind":["bin"]},"executable":"/t/debug/craftbridge-effects-codegen"}"#,
            r#"{"reason":"build-finished","success":true}"#,
        ]
        .join("\n");
        let artifacts = crate::compiled::read_messages(messages.as_bytes()).unwrap();
        assert_eq!(crate::compiled::executable_of(&artifacts, CODEGEN), Some(PathBuf::from("/t/debug/craftbridge-effects-codegen")));
    }

    #[test]
    fn a_build_that_reports_no_codegen_binary_has_none() {
        let other_binary = r#"{"reason":"compiler-artifact","target":{"name":"xtask","kind":["bin"]},"executable":"/t/debug/xtask"}"#;
        let codegen_test =
            r#"{"reason":"compiler-artifact","target":{"name":"craftbridge-effects-codegen","kind":["test"]},"executable":"/t/debug/deps/codegen-1"}"#;
        let artifacts = crate::compiled::read_messages(format!("{other_binary}\n{codegen_test}\n").as_bytes()).unwrap();
        assert_eq!(crate::compiled::executable_of(&artifacts, CODEGEN), None);
    }

    #[test]
    fn the_pin_constant_lives_in_the_plugins_own_generated_folder() {
        assert_eq!(VERSION_OUTPUT_DIR, "rust/effects/craftbridge-effects/src/generated");
    }

    /// The pin constant is written in a tree that holds the manifest and the lock and nothing to build, as a
    /// checkout that lacks the module is to every crate that links the plugin; the file it writes is the
    /// committed one, byte for byte, holding the full commit under the generated marker and no copy of the
    /// engine's version.
    #[test]
    fn the_pin_constant_is_written_with_no_crate_to_build_and_is_the_committed_file() {
        let (root, scratch) = (crate::repo_root(), crate::scratch::Scratch::new("version-alone"));
        for file in crate::upstream::PIN_FILES {
            scratch.write(file, std::fs::read(root.join(file)).unwrap());
        }
        scratch.mkdir("out");
        write_version(&scratch.0, &scratch.0.join("out")).unwrap();
        let text = std::fs::read_to_string(scratch.0.join("out").join(VERSION_FILE_NAME)).unwrap();
        assert_eq!(text, std::fs::read_to_string(root.join(VERSION_OUTPUT_DIR).join(VERSION_FILE_NAME)).unwrap());
        assert!(text.starts_with("// @generated by `cargo xtask generate` (effects-version): do not edit by hand.\n"), "{text}");
        assert!(text.ends_with(&format!("\npub(crate) const ENGINE_PIN: &str = \"{}\";\n", pinned_commit(&root).unwrap())), "{text}");
        assert!(!text.contains("VERSION"), "the file holds a copy of the engine's version: {text}");
    }

    #[test]
    fn a_pin_that_would_not_be_a_plain_literal_writes_no_module() {
        for pin in ["", "main", "0123ABCD", "0123abcd\"", &"a".repeat(41)] {
            assert!(version_module(pin).is_err(), "{pin:?}");
        }
    }

    #[test]
    fn the_surface_lives_in_the_codegens_own_generated_folder() {
        assert_eq!(OUTPUT_DIR, format!("rust/effects/{CODEGEN}/generated"));
    }

    #[test]
    fn the_facades_live_in_their_modules_generated_folders() {
        assert!(SWIFT_OUTPUT_DIR.ends_with("/Generated") && SWIFT_OUTPUT_DIR.starts_with("ios/sdk/"), "{SWIFT_OUTPUT_DIR}");
        assert!(
            KOTLIN_OUTPUT_DIR.starts_with("android/sdk/effects/src/generated/kotlin/") && KOTLIN_OUTPUT_DIR.ends_with("/craftbridge/effects"),
            "{KOTLIN_OUTPUT_DIR}"
        );
    }
}
