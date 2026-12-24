//! Generates the EffectCraft API surface from the engine's command registry, the facade model planned
//! from it, the Swift and Kotlin facades over it, the constants the plugin's `info` reports, and the diff
//! between two surfaces. `cargo xtask generate` runs it.
//!
//! ```text
//! craftbridge-effects-codegen surface --pin <commit> <replies-file> <out-dir>
//! craftbridge-effects-codegen facade-model <surface-file> <out-dir>
//! craftbridge-effects-codegen swift <surface-file> <out-dir>
//! craftbridge-effects-codegen kotlin <surface-file> <out-dir>
//! craftbridge-effects-codegen docs <surface-file> <out-dir>
//! craftbridge-effects-codegen corpus-references <surface-file> <corpus-file> <out-dir>
//! craftbridge-effects-codegen version --pin <commit> <out-dir>
//! craftbridge-effects-codegen figures <out-dir>
//! craftbridge-effects-codegen diff <old> <new>
//! craftbridge-effects-codegen largest-enum
//! ```
//!
//! `surface` writes `api-surface.json` into `<out-dir>`, each read's replies described as `<replies-file>`,
//! the conformance runner's `read-replies.json`, describes them ([`replies`]), and reports, with what the
//! file holds, what the probe read of the same registry ([`probe::Probe::report`]) in a child process of
//! its own, the internal `probe-worker`, which is no command of this command line and runs only in a run folder its
//! parent made ([`probe::contained`], [`probe::work`]); `facade-model` the facade model — the
//! surface as [`facade::plan`] decides its facades, for a generator in a language this crate holds no
//! emitter of, from a surface file — `swift` one Swift file for each command namespace and `kotlin` one
//! Kotlin file for each, in the package the `:effects` module declares, `docs` the Markdown command
//! reference, and `corpus-references` the conformance corpus's item references, each with the form of
//! `ItemReference` that writes it ([`corpus_references`]), from the corpus too: each from a surface file,
//! read by the one reader the file has, so the model, the facades, the reference and the references cannot
//! disagree and the keys the probe found reach each of them, and `version` the plugin's Rust file of the
//! engine's version and pin.
//! `figures` writes the figures of the pinned EffectCraft the conformance corpus names ([`figures`]), read from
//! the registry as `largest-enum` is, since the corpus runs before the surface is written.
//! `largest-enum` prints how many words the largest enum key of the pinned registry's commands offers, as
//! the surface types their keys ([`surface::largest_enum`]): the conformance runner holds the descriptions of
//! the read tools' replies to it, since a field of more words than that names things rather than choosing
//! among the engine's words, and it is read before the surface, which carries those descriptions.
//! `diff` reads two surface files and lists, on standard output, the commands, keys and tools that were
//! added, removed or changed (see [`diff`] for the lines and for what breaks an app). Between two surfaces of
//! one pin, a reply whose new description still allows every reply the old one allowed breaks no reader. Its
//! exit code is 0 when no change breaks an app, 2 when one does and 1 when a file cannot be read or parsed, or
//! the report cannot be written, so that 2 means a breaking change and nothing else; a command line that is no
//! command also exits 1.

mod corpus_references;
mod diff;
mod docs;
mod facade;
mod facade_model;
mod figures;
mod kotlin;
mod model;
mod probe;
mod refused;
mod replies;
mod surface;
mod swift;
mod types;
mod version;

use std::ffi::{OsStr, OsString};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::ExitCode;

/// The exit code of a diff that found a breaking change.
const BREAKING: u8 = 2;

fn main() -> ExitCode {
    // `args_os`, not `args`: `args` panics on an argument that is not Unicode, and the output folder is a
    // path, which need not be.
    run(&std::env::args_os().skip(1).collect::<Vec<_>>())
}

/// Run the command line `args`, the program's name left out.
fn run(args: &[OsString]) -> ExitCode {
    match args {
        [command, flag, pin, replies, out_dir] if command == "surface" && flag == "--pin" => {
            report(pin_text(pin).and_then(|pin| write_surface(pin, Path::new(replies), Path::new(out_dir))))
        }
        [command, surface, out_dir] if command == swift::COMMAND => report(write_facade(&SWIFT, Path::new(surface), Path::new(out_dir))),
        [command, surface, out_dir] if command == kotlin::COMMAND => report(write_facade(&KOTLIN, Path::new(surface), Path::new(out_dir))),
        [command, surface, out_dir] if command == docs::COMMAND => write_reference(Path::new(surface), Path::new(out_dir)),
        [command, surface, out_dir] if command == facade_model::COMMAND => write_model(Path::new(surface), Path::new(out_dir)),
        [command, surface, corpus, out_dir] if command == corpus_references::COMMAND => {
            write_corpus_references(Path::new(surface), Path::new(corpus), Path::new(out_dir))
        }
        [command, flag, pin, out_dir] if command == version::COMMAND && flag == "--pin" => {
            report(pin_text(pin).and_then(|pin| write_version(pin, Path::new(out_dir))))
        }
        [command, out_dir] if command == figures::COMMAND => report(write_figures(Path::new(out_dir))),
        [command, old, new] if command == "diff" => diff_files(Path::new(old), Path::new(new)),
        [command, given @ ..] if command == probe::WORKER => report(probe::work(given)),
        [command] if command == LARGEST_ENUM => print_largest_enum(),
        _ => {
            say(
                std::io::stderr(),
                "usage: craftbridge-effects-codegen surface --pin <commit> <replies-file> <out-dir>\n       craftbridge-effects-codegen facade-model <surface-file> <out-dir>\n       craftbridge-effects-codegen swift <surface-file> <out-dir>\n       craftbridge-effects-codegen kotlin <surface-file> <out-dir>\n       craftbridge-effects-codegen docs <surface-file> <out-dir>\n       craftbridge-effects-codegen corpus-references <surface-file> <corpus-file> <out-dir>\n       craftbridge-effects-codegen version --pin <commit> <out-dir>\n       craftbridge-effects-codegen figures <out-dir>\n       craftbridge-effects-codegen diff <old> <new>\n       craftbridge-effects-codegen largest-enum",
            );
            ExitCode::FAILURE
        }
    }
}

/// The command that prints [`surface::largest_enum`].
const LARGEST_ENUM: &str = "largest-enum";

/// Print the pinned registry's [`surface::largest_enum`] on a line of its own.
fn print_largest_enum() -> ExitCode {
    match write_to(std::io::stdout(), &format!("{}\n", surface::largest_enum())) {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => report(Err(format!("cannot write the count: {error}"))),
    }
}

/// The pin a command line names, which is text: a commit id is hexadecimal digits.
fn pin_text(pin: &OsStr) -> Result<&str, String> {
    pin.to_str().ok_or_else(|| format!("`{}` is no pin: a commit id is hexadecimal digits", pin.to_string_lossy()))
}

/// Read the surfaces in `old` and `new` and print how they differ.
fn diff_files(old: &Path, new: &Path) -> ExitCode {
    let changes = match (read_surface(old), read_surface(new)) {
        (Ok(old), Ok(new)) => diff::compare(&old, &new),
        (Err(error), _) | (_, Err(error)) => return report(Err(error)),
    };
    if let Err(error) = write_to(std::io::stdout(), &diff::report(&changes)) {
        return report(Err(format!("cannot write the report: {error}")));
    }
    if diff::is_breaking(&changes) { ExitCode::from(BREAKING) } else { ExitCode::SUCCESS }
}

/// Write `text` to `stream` whole. Every word the program says goes through here, not through `print!` or
/// `eprint!`, which panic when the reader of the stream has gone: the exit code must still say how the run
/// went.
fn write_to(mut stream: impl Write, text: &str) -> std::io::Result<()> {
    stream.write_all(text.as_bytes())?;
    stream.flush()
}

/// Write `line` to `stream` where no one may be left to read it: what the run did stands either way, and
/// the exit code says it.
fn say(stream: impl Write, line: &str) {
    let _ = write_to(stream, &format!("{line}\n"));
}

/// The surface file at `path`; an error names the file.
fn read_surface(path: &Path) -> Result<model::Surface, String> {
    let text = std::fs::read_to_string(path).map_err(|error| format!("cannot read {}: {error}", path.display()))?;
    model::Surface::parse(&text).map_err(|error| format!("{}: {error}", path.display()))
}

fn report(outcome: Result<String, String>) -> ExitCode {
    match outcome {
        Ok(done) => {
            say(std::io::stdout(), &format!("craftbridge-effects-codegen: {done}"));
            ExitCode::SUCCESS
        }
        Err(error) => {
            say(std::io::stderr(), &format!("craftbridge-effects-codegen: {error}"));
            ExitCode::FAILURE
        }
    }
}

/// The first line of every file the generator writes in a format that holds comments (the surface's JSON
/// holds none), the marker the gate's `generated` stage recognises them by: `command` names the
/// subcommand that wrote it, as the module that writes the file names it for `run`.
pub(crate) fn generated_notice(command: &str) -> String {
    format!("// @generated by `cargo xtask generate` (craftbridge-effects-codegen {command}): do not edit by hand.\n")
}

/// Write `text` as the file `name` in `out_dir`, creating the folder first, and return the file's path:
/// every command's one way of writing what it generated, so each failure names the folder or file.
fn write_into(out_dir: &Path, name: &str, text: &str) -> Result<PathBuf, String> {
    std::fs::create_dir_all(out_dir).map_err(|error| format!("cannot create {}: {error}", out_dir.display()))?;
    let file = out_dir.join(name);
    std::fs::write(&file, text).map_err(|error| format!("cannot write {}: {error}", file.display()))?;
    Ok(file)
}

/// Build the surface at `pin`, with the replies the descriptions file `replies` describes, and write it into
/// `out_dir`, saying what it holds and what the probe read of the same registry. A descriptions file that
/// cannot be read is refused, naming it, before the probe runs.
fn write_surface(pin: &str, replies: &Path, out_dir: &Path) -> Result<String, String> {
    let text = std::fs::read_to_string(replies).map_err(|error| format!("cannot read {}: {error}", replies.display()))?;
    let reads = replies::parse(&text).map_err(|error| format!("{}: {error}", replies.display()))?;
    let (surface, probe) = surface::build_and_probe(pin, reads)?;
    let file = write_into(out_dir, surface::FILE, &surface.render()?)?;
    let counts = surface::type_counts(&surface).into_iter().map(|(name, count)| format!("{count} {name}")).collect::<Vec<_>>().join(", ");
    Ok(format!("{} holds {} commands and {} tools; keys typed {counts}\n{}", file.display(), surface.commands.len(), surface.tools.len(), probe.report()))
}

/// One facade's emitter: the checks of the names it declares for itself, then its files, each a path
/// below the output folder and the file's text.
struct Emitter {
    check: fn(&[facade::Namespace]) -> Result<(), String>,
    files: fn(&[facade::Namespace]) -> Vec<(String, String)>,
}

const SWIFT: Emitter = Emitter { check: swift::check, files: swift::files };
const KOTLIN: Emitter = Emitter { check: kotlin::check, files: kotlin::files };

/// Read the surface in `surface` and write one facade of every command an app can call into `out_dir`,
/// saying what it holds.
fn write_facade(emitter: &Emitter, surface: &Path, out_dir: &Path) -> Result<String, String> {
    let namespaces = facade::plan(&read_surface(surface)?.commands)?;
    (emitter.check)(&namespaces)?;
    let files = (emitter.files)(&namespaces);
    for (name, text) in &files {
        write_into(out_dir, name, text)?;
    }
    let methods: usize = namespaces.iter().map(|namespace| namespace.methods.len()).sum();
    Ok(format!("{} holds {} files with {methods} methods", out_dir.display(), files.len()))
}

/// Read the surface in `surface` and write the command reference into `out_dir`: the surface file is
/// read by the same reader the diff uses, so the reference cannot disagree with the facades.
fn write_reference(surface: &Path, out_dir: &Path) -> ExitCode {
    report(read_surface(surface).and_then(|surface| {
        let count = surface.commands.len();
        write_into(out_dir, docs::FILE, &docs::render(&surface))?;
        Ok(format!("{} holds {} with {count} commands", out_dir.display(), docs::FILE))
    }))
}

/// Read the surface in `surface` and write the facade model into `out_dir`: the model is planned from the
/// same surface file the reference is rendered from and the facades are typed from, so it cannot disagree
/// with either.
fn write_model(surface: &Path, out_dir: &Path) -> ExitCode {
    report(read_surface(surface).and_then(|surface| {
        facade_model::check_pin(&surface)?;
        let namespaces = facade::plan(&surface.commands)?;
        let methods: usize = namespaces.iter().map(|namespace| namespace.methods.len()).sum();
        write_into(out_dir, facade_model::FILE, &facade_model::render(&surface, &namespaces)?)?;
        Ok(format!("{} holds {} with {methods} methods in {} namespaces", out_dir.display(), facade_model::FILE, namespaces.len()))
    }))
}

/// Read the surface in `surface` and the conformance corpus in `corpus`, and write the corpus's item
/// references into `out_dir`: an engine command's keys that take a reference are typed by the same surface
/// file the facades are typed from. A corpus the list cannot be written from leaves no folder and no file.
fn write_corpus_references(surface: &Path, corpus: &Path, out_dir: &Path) -> ExitCode {
    report(read_surface(surface).and_then(|surface| {
        let text = std::fs::read_to_string(corpus).map_err(|error| format!("cannot read {}: {error}", corpus.display()))?;
        let (file, count) = corpus_references::render(&surface, &text).map_err(|error| format!("{}: {error}", corpus.display()))?;
        write_into(out_dir, corpus_references::FILE, &file)?;
        Ok(format!("{} holds {} with {count} references", out_dir.display(), corpus_references::FILE))
    }))
}

/// Write the engine's pin constant into `out_dir`.
fn write_version(pin: &str, out_dir: &Path) -> Result<String, String> {
    let file = write_into(out_dir, version::FILE, &version::build(pin)?)?;
    Ok(format!("{} holds pin {pin}", file.display()))
}

/// Write the figures the conformance corpus names into `out_dir`.
fn write_figures(out_dir: &Path) -> Result<String, String> {
    let file = write_into(out_dir, figures::FILE, &figures::render()?)?;
    Ok(format!("{} holds the pin's figures", file.display()))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp(name: &str) -> std::path::PathBuf {
        std::env::temp_dir().join(format!("craftbridge-codegen-test-{name}-{}", std::process::id()))
    }

    /// The command line's word for the largest enum takes nothing: it reads the registry it links
    /// ([`surface::largest_enum`]), not a surface file, which `cargo xtask generate` writes after the descriptions
    /// that read the count.
    #[test]
    fn the_largest_enum_is_read_from_the_registry_and_the_command_takes_no_file() {
        assert!(run(&[OsString::from(LARGEST_ENUM)]) == ExitCode::SUCCESS, "the command line's word for it");
        let from = pinned_surface_file(LARGEST_ENUM);
        assert!(run(&[OsString::from(LARGEST_ENUM), from.clone().into_os_string()]) == ExitCode::FAILURE, "a surface file is no part of it");
        std::fs::remove_file(&from).unwrap();
    }

    /// A descriptions file that cannot be read, or is none, writes no surface, and the run names it.
    #[test]
    fn a_descriptions_file_that_cannot_be_read_writes_no_surface() {
        let out = temp("no-replies");
        let (missing, junk) = (temp("no-replies-missing.json"), temp("no-replies-junk.json"));
        std::fs::write(&junk, "{\"reads\": 1}").unwrap();
        for file in [&missing, &junk] {
            let error = write_surface(surface::TEST_PIN, file, &out).unwrap_err();
            assert!(error.contains(&file.display().to_string()), "{error}");
            assert!(!out.exists(), "{error}");
        }
        std::fs::remove_file(&junk).unwrap();
    }

    #[test]
    fn the_surface_is_written_where_asked() {
        let out = temp("written");
        let _ = std::fs::remove_dir_all(&out);
        let done = write_surface(surface::TEST_PIN, &surface::committed_replies(), &out).unwrap();
        assert!(done.contains("commands") && done.contains("tools"), "{done}");
        let text = std::fs::read_to_string(out.join(surface::FILE)).unwrap();
        assert!(text.starts_with("{\n") && text.ends_with("}\n"));
        let surface = &surface::pinned().0;
        assert_eq!(text, surface.render().unwrap());
        let probed = format!("\nthe probe read {} commands: ", surface.commands.len());
        assert!(done.contains(&probed), "the run says what the probe read: {done}");
        let _ = std::fs::remove_dir_all(&out);
    }

    /// The pin's surface written to a file of the test's own, named for `name`, for a command that reads one.
    fn pinned_surface_file(name: &str) -> PathBuf {
        let file = temp(&format!("{name}-surface"));
        std::fs::write(&file, surface::pinned().0.render().unwrap()).unwrap();
        file
    }

    #[test]
    fn each_facade_is_written_one_file_for_each_namespace() {
        for (emitter, extension, call) in [(&SWIFT, "swift", "public func setRender("), (&KOTLIN, "kt", "public suspend fun setRender(")] {
            let out = temp(extension);
            let _ = std::fs::remove_dir_all(&out);
            let from = pinned_surface_file(extension);
            let done = write_facade(emitter, &from, &out).unwrap();
            std::fs::remove_file(&from).unwrap();
            let names: Vec<String> = std::fs::read_dir(&out).unwrap().map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned()).collect();
            for file in ["LayerCommands", "LayerMaskCommands"] {
                assert!(names.contains(&format!("{file}.{extension}")), "{names:?}");
            }
            assert!(done.contains(&format!("{} files with {} methods", names.len(), facade::callable_at_the_pin())), "{done}");
            let text = std::fs::read_to_string(out.join(format!("RenderQueueCommands.{extension}"))).unwrap();
            assert!(text.contains(call), "{text}");
            let _ = std::fs::remove_dir_all(&out);
        }
    }

    #[test]
    fn the_version_is_written_where_asked_and_a_bad_pin_writes_nothing() {
        let out = temp("version");
        let _ = std::fs::remove_dir_all(&out);
        let done = write_version(surface::TEST_PIN, &out).unwrap();
        assert!(done.contains(surface::TEST_PIN), "{done}");
        let text = std::fs::read_to_string(out.join(version::FILE)).unwrap();
        assert_eq!(text, version::build(surface::TEST_PIN).unwrap());
        let _ = std::fs::remove_dir_all(&out);
        assert!(write_version("main", &out).is_err());
        assert!(!out.exists());
    }

    /// A surface file as small as one can be and still be read: what the tests of the commands that read a
    /// surface file write for them to read.
    const ONE_COMMAND_SURFACE: &str = r#"{"app":"effectcraft","engineVersion":"9.9.9","pin":"0123456789abcdef0123456789abcdef01234567","commands":[{"id":"text.fonts","label":"List fonts","params":"","journal":false,"keys":[]}],"tools":[]}"#;

    #[test]
    fn the_command_reference_is_written_from_a_surface_file_and_a_missing_one_is_named() {
        let from = temp("reference-surface");
        let out = temp("reference");
        let _ = std::fs::remove_dir_all(&out);
        std::fs::write(&from, ONE_COMMAND_SURFACE).unwrap();
        assert_eq!(write_reference(&from, &out), ExitCode::SUCCESS);
        let text = std::fs::read_to_string(out.join(docs::FILE)).unwrap();
        assert!(text.starts_with("<!-- @generated by `cargo xtask generate` (craftbridge-effects-codegen docs): do not edit"), "{text}");
        assert!(text.contains("engine version `9.9.9`") && text.contains("### `text.fonts` — List fonts"), "{text}");
        assert_eq!(write_reference(&temp("no-surface-here"), &out), ExitCode::FAILURE);
        let _ = std::fs::remove_dir_all(&out);
        let _ = std::fs::remove_file(&from);
    }

    #[test]
    fn the_facade_model_is_written_from_a_surface_file_and_a_missing_one_is_named() {
        let from = temp("model-surface");
        let out = temp("model");
        let _ = std::fs::remove_dir_all(&out);
        std::fs::write(&from, ONE_COMMAND_SURFACE.replace("0123456789abcdef0123456789abcdef01234567", facade::REFERENCE_FORMS_PIN)).unwrap();
        assert_eq!(write_model(&from, &out), ExitCode::SUCCESS);
        let text = std::fs::read_to_string(out.join(facade_model::FILE)).unwrap();
        assert!(text.starts_with("{\n  \"app\": \"effectcraft\"") && text.ends_with("}\n"), "{text}");
        assert!(text.contains("\"id\": \"text.fonts\"") && text.contains("\"journal\": false") && text.contains("List fonts"), "{text}");
        assert_eq!(write_model(&temp("no-model-surface"), &out), ExitCode::FAILURE);
        let _ = std::fs::remove_dir_all(&out);
        let _ = std::fs::remove_file(&from);
    }

    /// The facade model describes how the engine at one pin reads a reference, so a surface of another pin is
    /// refused, naming both pins, before anything is written.
    #[test]
    fn a_facade_model_of_a_surface_from_another_pin_is_refused_and_nothing_is_written() {
        let from = temp("model-other-pin-surface");
        let out = temp("model-other-pin");
        let _ = std::fs::remove_dir_all(&out);
        std::fs::write(&from, ONE_COMMAND_SURFACE).unwrap();
        assert_eq!(write_model(&from, &out), ExitCode::FAILURE);
        assert!(!out.exists(), "a refused surface leaves no folder and no file");
        let _ = std::fs::remove_dir_all(&from);
    }

    /// The corpus's references are written from a surface file and a corpus; a corpus that lacks a form, and
    /// one that cannot be read, are refused and write nothing.
    #[test]
    fn the_corpus_references_are_written_from_a_surface_and_a_corpus_and_a_refused_corpus_writes_nothing() {
        let (from, corpus, out) = (temp("references-surface"), temp("references-corpus"), temp("references"));
        let _ = std::fs::remove_dir_all(&out);
        std::fs::write(&from, ONE_COMMAND_SURFACE).unwrap();
        let calls = [r##"{ comp = 1, layer = "#1" }"##, r#"{ comp = "Main", layer = "@2" }"#]
            .map(|params| format!("[[scenario.step.call]]\nkind = \"request\"\nmethod = \"props\"\nparams = {params}\n"))
            .concat();
        let every_form = format!("[[scenario]]\nid = \"X\"\ntitle = \"x\"\n[[scenario.step]]\n{calls}");
        std::fs::write(&corpus, every_form.replace("@2", "#2")).unwrap();
        assert_eq!(write_corpus_references(&from, &corpus, &out), ExitCode::FAILURE);
        assert!(!out.exists(), "a corpus that lacks a form leaves no folder and no file");
        assert_eq!(write_corpus_references(&from, &temp("no-corpus-here"), &out), ExitCode::FAILURE);
        assert!(!out.exists(), "a corpus that cannot be read leaves no folder and no file");
        std::fs::write(&corpus, &every_form).unwrap();
        assert_eq!(write_corpus_references(&from, &corpus, &out), ExitCode::SUCCESS);
        let text = std::fs::read_to_string(out.join(corpus_references::FILE)).unwrap();
        assert!(text.starts_with("{\n  \"references\": [") && text.contains(r#""text": "\"@2\"""#), "{text}");
        let _ = std::fs::remove_dir_all(&out);
        let _ = std::fs::remove_file(&from);
        let _ = std::fs::remove_file(&corpus);
    }

    #[test]
    fn a_pin_that_is_none_writes_nothing() {
        let out = temp("bad");
        assert!(write_surface("main", &surface::committed_replies(), &out).is_err());
        assert!(!out.exists());
    }

    #[cfg(unix)]
    #[test]
    fn the_command_line_is_read_whole_and_bytes_that_are_not_unicode_fail_without_a_crash() {
        use std::os::unix::ffi::{OsStrExt, OsStringExt};
        let out = temp("line");
        let _ = std::fs::remove_dir_all(&out);
        let line = |args: &[&[u8]]| args.iter().map(|arg| OsString::from_vec(arg.to_vec())).collect::<Vec<_>>();
        let pin = surface::TEST_PIN.as_bytes();
        let folder = out.as_os_str().as_bytes();
        let committed = surface::committed_replies();
        let replies = committed.as_os_str().as_bytes();
        assert!(run(&line(&[b"surface", b"--pin", pin, replies, folder])) == ExitCode::SUCCESS);
        assert!(out.join(surface::FILE).is_file());
        let _ = std::fs::remove_dir_all(&out);
        let from = pinned_surface_file("line");
        let surface_file = from.as_os_str().as_bytes();
        assert!(run(&line(&[b"swift", surface_file, folder])) == ExitCode::SUCCESS);
        assert!(out.join("LayerCommands.swift").is_file());
        let _ = std::fs::remove_dir_all(&out);
        assert!(run(&line(&[b"kotlin", surface_file, folder])) == ExitCode::SUCCESS);
        assert!(out.join("LayerCommands.kt").is_file());
        let _ = std::fs::remove_dir_all(&out);
        assert!(run(&line(&[b"version", b"--pin", pin, folder])) == ExitCode::SUCCESS);
        assert!(out.join(version::FILE).is_file());
        let _ = std::fs::remove_dir_all(&out);
        for usage in [
            &[b"surface" as &[u8], b"--pin", pin][..],
            &[b"surface", b"--pin", pin, folder],
            &[b"surfaces", b"--pin", pin, replies, folder],
            &[b"surface", b"--pins", pin, replies, folder],
            &[b"swift"],
            &[b"swift", folder],
            &[b"swift", surface_file, folder, b"more"],
            &[b"kotlin"],
            &[b"kotlin", folder],
            &[b"kotlin", surface_file, folder, b"more"],
            &[b"version", b"--pin", pin],
            &[b"version", b"--pins", pin, folder],
            &[b"version", b"--pin", pin, b"--engine-version", b"1.2.3", folder],
            &[b"diff", b"one"],
            &[],
        ] {
            assert!(run(&line(usage)) == ExitCode::FAILURE, "{usage:?} is no command, and 2 is for a breaking diff");
        }
        assert!(run(&line(&[b"surface", b"--pin", b"0123abc\xff", replies, folder])) == ExitCode::FAILURE, "a pin that is not Unicode");
        assert!(run(&line(&[b"version", b"--pin", b"0123abc\xff", folder])) == ExitCode::FAILURE, "a pin that is not Unicode");
        assert!(!out.exists());
        std::fs::remove_file(&from).unwrap();
        // macOS refuses to create a name that is not UTF-8 and Linux takes it: either way an outcome, no panic.
        let odd = [folder, b"-\xff"].concat();
        let _ = run(&line(&[b"surface", b"--pin", pin, replies, &odd]));
        let _ = std::fs::remove_dir_all(OsString::from_vec(odd));
    }

    /// A small surface with one thing of each kind a change can break, and a tool no app can call.
    fn fixture() -> model::Surface {
        let command = |id: &str, keys: Vec<model::Key>| model::Command::of(id, id, keys);
        let input = serde_json::json!({"type": "object", "properties": {"x": {"type": "integer"}}, "required": []});
        let mut hidden = model::Tool::of("ui_click", input.clone());
        hidden.bridge_only = true;
        model::Surface::of(
            vec![
                command(
                    "a.keep",
                    vec![
                        model::Key::raw("on", false, "bool", None),
                        model::Key::raw("must", true, "string", None),
                        model::Key::raw("mode", false, "enum", Some(&["x", "y"])),
                    ],
                ),
                command("b.gone", vec![]),
            ],
            vec![model::Tool::of("undo", input.clone()), hidden, model::Tool::of("redo", input)],
        )
    }

    /// Run `diff` on the fixture and the fixture with `edit` applied, in files of their own.
    fn exit_of_diff(name: &str, edit: impl FnOnce(&mut model::Surface)) -> ExitCode {
        exit_of_change(name, |_| {}, edit)
    }

    /// Run `diff` on the fixture with `before` applied as the old file and with `after` applied as the
    /// new one, so a test can move the old surface too.
    fn exit_of_change(name: &str, before: impl FnOnce(&mut model::Surface), after: impl FnOnce(&mut model::Surface)) -> ExitCode {
        let folder = temp(name);
        let _ = std::fs::remove_dir_all(&folder);
        std::fs::create_dir_all(&folder).unwrap();
        let (old, new) = (folder.join("old.json"), folder.join("new.json"));
        let (mut old_surface, mut new_surface) = (fixture(), fixture());
        before(&mut old_surface);
        after(&mut new_surface);
        std::fs::write(&old, old_surface.render().unwrap()).unwrap();
        std::fs::write(&new, new_surface.render().unwrap()).unwrap();
        let code = run(&[OsString::from("diff"), old.into_os_string(), new.into_os_string()]);
        let _ = std::fs::remove_dir_all(&folder);
        code
    }

    fn first_command(surface: &mut model::Surface) -> &mut model::Command {
        surface.commands.first_mut().unwrap()
    }

    #[test]
    fn a_diff_that_loses_a_command_key_or_tool_or_makes_one_stricter_exits_2() {
        type Edit = fn(&mut model::Surface);
        let breaking: [(&str, Edit); 10] = [
            ("removed-command", |s| drop(s.commands.pop())),
            ("removed-key", |s| drop(first_command(s).keys.remove(0))),
            ("removed-tool", |s| drop(s.tools.pop())),
            ("key-became-required", |s| first_command(s).keys.first_mut().unwrap().required = true),
            ("key-type-changed", |s| first_command(s).keys.first_mut().unwrap().key_type = "json".to_string()),
            ("new-required-key", |s| first_command(s).keys.push(model::Key::raw("fresh", true, "bool", None))),
            ("removed-enum-word", |s| first_command(s).keys.get_mut(2).unwrap().values = Some(vec!["x".to_string()])),
            ("removed-whole-word-list", |s| first_command(s).keys.get_mut(2).unwrap().values = None),
            ("keys-reordered", |s| first_command(s).keys.swap(0, 1)),
            ("tool-became-bridge-only", |s| s.tools.first_mut().unwrap().bridge_only = true),
        ];
        for (name, edit) in breaking {
            assert!(exit_of_diff(name, edit) == ExitCode::from(BREAKING), "{name}");
        }
    }

    #[test]
    fn a_diff_that_only_adds_or_loosens_exits_0() {
        type Edit = fn(&mut model::Surface);
        let compatible: [(&str, Edit); 9] = [
            ("nothing", |_| {}),
            ("new-command", |s| s.commands.push(model::Command { journal: false, ..model::Command::of("c.new", "", vec![]) })),
            ("new-optional-key-last", |s| first_command(s).keys.push(model::Key::raw("fresh", false, "bool", None))),
            ("new-optional-key-first", |s| first_command(s).keys.insert(0, model::Key::raw("fresh", false, "bool", None))),
            ("bridge-only-tool-removed", |s| s.tools.retain(|tool| !tool.bridge_only)),
            ("new-enum-word", |s| first_command(s).keys.get_mut(2).unwrap().values = Some(vec!["x".to_string(), "y".to_string(), "z".to_string()])),
            ("key-became-optional", |s| first_command(s).keys.get_mut(1).unwrap().required = false),
            ("new-label", |s| first_command(s).label = "Other".to_string()),
            ("new-tool", |s| s.tools.push(model::Tool::of("zoom", serde_json::json!({})))),
        ];
        for (name, edit) in compatible {
            assert!(exit_of_diff(name, edit) == ExitCode::SUCCESS, "{name}");
        }
    }

    /// The fixture with the tick given and its first tool's reply described: an object whose `kind` is one of
    /// two words.
    fn described(surface: &mut model::Surface) {
        surface.ticks_per_second = Some(254_016_000_000);
        let shape = serde_json::json!({"types": ["object"], "fields": {"kind": {"types": ["string"], "words": ["A", "B"]}}});
        surface.tools[0].replies = vec![model::Reply { arguments: serde_json::Map::new(), shape: serde_json::from_value(shape).unwrap() }];
    }

    /// The description of `kind` in [`described`]'s reply.
    fn kind(surface: &mut model::Surface) -> &mut model::Shape {
        surface.tools[0].replies[0].shape.fields.get_mut("kind").unwrap()
    }

    /// At another pin, a reply a reader of the old description would misread, or a tick that moved, exits 2, and a
    /// reply that narrows or gains a field exits 0; at one pin a description that says more of a reply exits 0, and
    /// one that says something else exits 2.
    #[test]
    fn a_diff_of_a_reply_or_the_tick_exits_2_where_it_breaks_a_reader_and_0_where_it_does_not() {
        type Edit = fn(&mut model::Surface);
        let cases: [(&str, Edit, u8); 7] = [
            ("reply-new-word", |s| kind(s).words.push("C".to_string()), BREAKING),
            ("reply-text-where-words-were", |s| kind(s).words.clear(), BREAKING),
            ("reply-field-optional", |s| kind(s).optional = true, BREAKING),
            ("tick-moved", |s| s.ticks_per_second = Some(705_600_000), BREAKING),
            ("reply-word-gone", |s| kind(s).words.retain(|word| word != "B"), 0),
            ("reply-words-reordered", |s| kind(s).words.reverse(), 0),
            ("reply-new-field", |s| drop(s.tools[0].replies[0].shape.fields.insert("note".to_string(), model::Shape::default())), 0),
        ];
        for (name, edit, code) in cases {
            let after = move |s: &mut model::Surface| {
                described(s);
                edit(s);
                s.pin = "4567cdef".to_string();
            };
            assert!(exit_of_change(name, described, after) == ExitCode::from(code), "{name}");
        }
        let reached = |s: &mut model::Surface| {
            described(s);
            kind(s).words.push("C".to_string());
        };
        assert!(exit_of_change("reply-new-word-at-one-pin", described, reached) == ExitCode::SUCCESS, "the corpus reached a word more");
        let replaced = |s: &mut model::Surface| {
            described(s);
            kind(s).types = [model::JsonType::Number].into();
        };
        assert!(exit_of_change("reply-another-type-at-one-pin", described, replaced) == ExitCode::from(BREAKING), "a number where every reply held text");
        // A reply that could be an object or null and can now be null alone holds none of its fields to a reader.
        let nullable = |s: &mut model::Surface| {
            described(s);
            s.tools[0].replies[0].shape.types.insert(model::JsonType::Null);
        };
        let null_alone = |s: &mut model::Surface| {
            described(s);
            s.tools[0].replies[0].shape = serde_json::from_value(serde_json::json!({"types": ["null"]})).unwrap();
        };
        assert!(exit_of_change("reply-no-longer-an-object", nullable, null_alone) == ExitCode::SUCCESS, "a narrowing to null breaks no reader");
    }

    #[test]
    fn a_change_to_a_refused_entry_exits_0_and_the_same_change_to_a_callable_one_exits_2() {
        type Edit = fn(&mut model::Surface);
        type Marks<'a> = &'a [(&'a str, Edit)];
        // Each mark that keeps the fixture's first command, or its first tool, from apps.
        let command_marks: [(&str, Edit); 2] =
            [("refused", |s| first_command(s).refused_under_confinement = true), ("withheld", |s| first_command(s).withheld_by_plugin = true)];
        let tool_marks: [(&str, Edit); 1] = [("refused", |s| s.tools.first_mut().unwrap().refused_under_confinement = true)];
        // Each edit falls on that first entry, open to apps in the fixture: the same edit on it once a
        // mark keeps it from apps, on both sides, is no call an app loses, since no facade offers one.
        let command_edits: [(&str, Edit); 5] = [
            ("marks-command-removed", |s| drop(s.commands.remove(0))),
            ("marks-key-removed", |s| drop(first_command(s).keys.remove(1))),
            ("marks-key-required", |s| first_command(s).keys.first_mut().unwrap().required = true),
            ("marks-key-retyped", |s| first_command(s).keys.first_mut().unwrap().key_type = "json".to_string()),
            ("marks-keys-reordered", |s| first_command(s).keys.swap(0, 1)),
        ];
        let tool_edits: [(&str, Edit); 3] = [
            ("marks-tool-removed", |s| drop(s.tools.remove(0))),
            ("marks-tool-input-changed", |s| s.tools.first_mut().unwrap().input_schema = serde_json::json!({})),
            ("marks-tool-input-required", |s| s.tools.first_mut().unwrap().input_schema["required"] = serde_json::json!(["x"])),
        ];
        let kinds: [(Marks, Marks); 2] = [(&command_marks, &command_edits), (&tool_marks, &tool_edits)];
        for (marks, edits) in kinds {
            for &(name, edit) in edits {
                assert!(exit_of_diff(name, edit) == ExitCode::from(BREAKING), "{name} on a callable entry");
                for &(mark_name, mark) in marks {
                    let marked_and_edited = move |s: &mut model::Surface| {
                        mark(s);
                        edit(s);
                    };
                    assert!(exit_of_change(name, mark, marked_and_edited) == ExitCode::SUCCESS, "{name} on a {mark_name} entry");
                }
            }
            for &(mark_name, mark) in marks {
                // Becoming refused or withheld takes a call away, whatever else stays: exit 2, like any
                // other breaking move; being released only frees a call: exit 0.
                assert!(exit_of_change("marks-set", |_| {}, mark) == ExitCode::from(BREAKING), "an entry became {mark_name}");
                assert!(exit_of_change("marks-lifted", mark, |_| {}) == ExitCode::SUCCESS, "a {mark_name} entry is callable again");
            }
        }
    }

    #[test]
    fn a_file_that_cannot_be_read_exits_1_naming_it() {
        let folder = temp("unreadable");
        let _ = std::fs::remove_dir_all(&folder);
        std::fs::create_dir_all(&folder).unwrap();
        let good = folder.join("good.json");
        std::fs::write(&good, fixture().render().unwrap()).unwrap();
        let cases = [
            ("missing.json", None),
            ("empty.json", Some("")),
            ("junk.json", Some("not json")),
            ("array.json", Some("[]")),
            ("twice.json", Some("{\"app\":\"effectcraft\"}")),
        ];
        for (name, text) in cases {
            let bad = folder.join(name);
            if let Some(text) = text {
                std::fs::write(&bad, text).unwrap();
            }
            for (old, new) in [(&bad, &good), (&good, &bad)] {
                assert!(diff_files(old, new) == ExitCode::FAILURE, "{name}");
                let message = read_surface(&bad).unwrap_err();
                assert!(message.contains(&bad.display().to_string()), "{message}");
            }
        }
        let _ = std::fs::remove_dir_all(&folder);
    }

    #[test]
    fn a_file_that_repeats_a_command_exits_1() {
        let folder = temp("repeat");
        let _ = std::fs::remove_dir_all(&folder);
        std::fs::create_dir_all(&folder).unwrap();
        let mut repeated = fixture();
        let again = repeated.commands.first().unwrap().clone();
        repeated.commands.push(again);
        let file = folder.join("repeated.json");
        std::fs::write(&file, serde_json::to_string(&repeated).unwrap()).unwrap();
        let message = read_surface(&file).unwrap_err();
        assert!(message.contains("repeated.json") && message.contains("`a.keep`"), "{message}");
        let _ = std::fs::remove_dir_all(&folder);
    }
}
