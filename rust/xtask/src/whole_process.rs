//! `cargo xtask swift-whole-process`: one line per Swift Testing test that limits the whole process, each
//! line an identifier `xcodebuild -only-testing` uses to run that one test alone: the test's own test
//! target, then the suites it sits in, then the test — which is how `xcodebuild` names a package's test in
//! the build of the whole package, one bundle per test target, the report of a suite run showing as much.
//! The `swift_test` stage runs every test so named in a run of its own after the suite, in that run's
//! sandbox, with the variable the trait reads set for the test runner (`tools/ci.sh`); this command is the
//! one place that stage reads which tests there are, so a test given the trait joins the gate with no
//! second list to keep.
//!
//! The tests live where SwiftPM says they do — `swift package describe`, the same answer every Swift check
//! reads — and the question of what a file holds, of what kind each declaration is and what its attributes
//! carry, goes to the compiler's own parser: `tools/whole-process-tests.swift`, run against the swift-syntax
//! the pinned toolchain carries, answers a target's files in one pass, as the guide check's helper reads
//! for that check (§10). Kind is the compiler's word, so only an enclosing type or extension owns the tests
//! written inside it, and a helper a test keeps to itself is trivia inside that one test, never a suite. An
//! extension of `Outer.Inner` owns the same suite as `Inner` written inside `Outer`, so its owner is named
//! by the same path the nested declaration gives and not by the dots Swift writes it with: one test, one
//! identifier, whichever way it is written. Attributes are what hangs on the declaration and nothing else:
//! a `)` inside a comment or a display name is text, never the end of the argument list, and the trait
//! counts only as an expression inside it — its name spelt in prose or in a comment marks nothing, while
//! an escaped identifier names the very trait its unescaped name names. A file or a declaration this
//! reading cannot turn into an identifier is refused by name, never passed over as unmarked: the stage
//! reads this list as the whole truth about which tests limit the process, so the reading answers for
//! every file it is asked about or says where it stopped. A marked declaration standing inside a
//! conditional compilation block is refused that way: this list is read once and asked of every
//! destination, and what an `#if` compiles is a question of the build, not of the source.

use crate::direction::{self, SwiftTarget};
use std::path::{Path, PathBuf};
use std::process::ExitCode;

/// The trait a test carries to be one of these: the name it is written by inside the `@Test` attribute. The
/// trait is defined once in the package's own test sources, under exactly this name; a test of this module
/// reads the real file and fails by name if the name standing there is no longer this one.
const TRAIT: &str = "limitsTheWholeProcess";

pub(crate) fn run(root: &Path) -> ExitCode {
    crate::report::print_lines(whole_process(root), "swift-whole-process")
}

/// The whole-process tests of the package: `-only-testing` identifiers, each under the test target that
/// compiles it, a target's files in path order and the targets themselves in name order, which is as stable
/// as the reading gets.
fn whole_process(root: &Path) -> Result<Vec<String>, String> {
    let sdk = root.join("ios").join("sdk");
    let targets =
        direction::describe_package(&sdk, direction::FILE)?.ok_or_else(|| format!("{}: no Swift package to read whole-process tests from", direction::FILE))?;
    let script = root.join("tools").join("whole-process-tests.swift");
    let mut ids = Vec::new();
    for (target, files) in test_targets(&sdk, &targets)? {
        ids.extend(whole_process_ids(&script, &target, &files)?);
    }
    Ok(ids)
}

/// The package's test targets as `-only-testing` prefixes with the files each compiles: what a test target
/// is, what it is named, and what it compiles is SwiftPM's answer, never a walk's guess. A name this reader
/// could not write into a run is refused here rather than passed on to fail as a mystery later.
fn test_targets(package: &Path, targets: &[SwiftTarget]) -> Result<Vec<(String, Vec<PathBuf>)>, String> {
    let mut named: Vec<(String, Vec<PathBuf>)> = targets
        .iter()
        .filter(|target| target.kind == "test")
        .map(|target| {
            let files = target.sources.iter().filter(|source| source.ends_with(".swift")).map(|source| package.join(source)).collect::<Vec<_>>();
            Ok((target_filter(&target.name)?.to_string(), files))
        })
        .collect::<Result<_, String>>()?;
    named.sort_by(|left, right| left.0.cmp(&right.0));
    for (_, files) in named.iter_mut() {
        files.sort();
    }
    Ok(named)
}

/// A test target's name as a filter prefix. A name written with characters outside a C identifier — a dash
/// or a dot, which SwiftPM allows — is refused rather than guessed at, and so is one that starts with a
/// digit: every other character of `1ProbeTests` passes the character check, and only the first character
/// says whether `xcodebuild` could ever match a name beginning with it, since no C identifier starts with a
/// digit. An identifier this reader wrote that `xcodebuild` then matched to no bundle is a failure to read,
/// not a fact about the package, and the run would say something false about the tests it ran.
fn target_filter(name: &str) -> Result<&str, String> {
    if name.is_empty() {
        return Err(format!("{}: a test target has no name to name its tests by", direction::FILE));
    }
    if name.starts_with(|c: char| c.is_ascii_digit()) || !name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_') {
        return Err(format!(
            "{}: the test target `{name}` is not named with a C identifier, so this reader cannot write an identifier `xcodebuild` would match",
            direction::FILE
        ));
    }
    Ok(name)
}

/// Ask the toolchain helper — the compiler's own parser, in one run for the target's files — for the tests
/// of each, and name them as `-only-testing` identifiers under `target`. The helper is told the target's
/// name as the module it is: an extension that spells the module in front of the type it extends writes the
/// name this reader is about to prefix every identifier with, and the helper drops the duplicate.
fn whole_process_ids(script: &Path, target: &str, files: &[PathBuf]) -> Result<Vec<String>, String> {
    if files.is_empty() {
        return Ok(Vec::new());
    }
    let answer = crate::swift_syntax::answer(script, &[("--trait", TRAIT), ("--module", target)], files)?;
    let (answered, ids) = whole_process_answer(&answer, target)?;
    for file in files {
        if !answered.contains(file) {
            return Err(format!("{}: the Swift helper answered nothing for it", file.display()));
        }
    }
    Ok(ids)
}

/// Read one answer: the files the reading was through, and the tests it named, each under the suites it
/// sits in. An answer is tab-separated lines, each with its fields — `S` and a file the parser read whole,
/// `T` with a file and one of its tests named under its suites, or `E`, a file and why the reading refused
/// it — and nothing else: an answer of any other shape is no noise to pass over but an answer this cannot
/// read, and is refused, since a whole-process test quietly missing from the list and one the reading
/// invented are the same failure. A `T` whose file no `S` before it answered is the reader not saying what
/// it says, and refused the same way.
fn whole_process_answer(answer: &str, target: &str) -> Result<(Vec<PathBuf>, Vec<String>), String> {
    let mut answered: Vec<PathBuf> = Vec::new();
    let mut ids = Vec::new();
    for line in answer.lines() {
        let fields: Vec<&str> = line.split('\t').collect();
        match fields.as_slice() {
            ["S", file] => answered.push(PathBuf::from(file)),
            ["T", file, test] => {
                if !answered.contains(&PathBuf::from(file)) {
                    return Err(format!("{line:?}: a test answer names a file no answer before it said was read"));
                }
                ids.push(format!("{target}/{test}"));
            }
            ["E", file, reason] => return Err(format!("{file}: {reason}")),
            _ => return Err(format!("{line:?}: no answer the reading protocol knows: `S`, `T` or `E`, each with its own fields between tabs")),
        }
    }
    Ok((answered, ids))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::scratch::Scratch;
    use serde_json::Value;

    /// The reader script's own path, so a fixture test runs the same helper the command runs.
    fn script() -> PathBuf {
        crate::repo_root().join("tools").join("whole-process-tests.swift")
    }

    #[test]
    fn a_test_target_named_like_a_run_can_be_written() {
        assert_eq!(target_filter("CraftBridgeEffectsTests"), Ok("CraftBridgeEffectsTests"));
    }

    #[test]
    fn a_target_name_swiftpm_allows_and_xcodebuild_may_not_match_is_refused_not_guessed() {
        let dashed = target_filter("craft-bridge-tests");
        assert!(dashed.as_ref().is_err_and(|error| error.contains("craft-bridge-tests")), "the refusal names the target: {dashed:?}");
        assert!(target_filter("").is_err(), "a nameless target says nothing about its tests");
    }

    #[test]
    fn a_target_name_whose_first_character_is_a_digit_is_refused_too() {
        // The other check reads every character, and every one of `1ProbeTests` passes it; what the name
        // fails on is the first character alone, which no C identifier may start with.
        let leading_digit = target_filter("1ProbeTests");
        assert!(leading_digit.as_ref().is_err_and(|error| error.contains("1ProbeTests")), "the refusal names the target: {leading_digit:?}");
    }

    #[cfg_attr(not(target_os = "macos"), ignore = "reads the fixtures with the compiler's parser through xcrun, which only macOS has")]
    #[test]
    fn only_a_trait_written_as_an_expression_inside_the_test_attribute_counts() {
        // The trait written over lines is still the trait; `@Test` written with no arguments, the trait's
        // name in a comment after the attribute, and the name held by a different attribute's arguments are
        // nothing: only the test attribute's own arguments, read as code, mark a test.
        let scratch = Scratch::new("whole-process");
        scratch.write(
            "AttributeRules.swift",
            "\
@Suite struct One {
    @Test(.other()) // says limitsTheWholeProcess
    func saidInComment() {}
    @Test(.other()) @wrapped(limitsTheWholeProcess)
    func heldByAnotherAttribute() {}
    @Test
    func withoutArguments() {}
    @Test(
        .timeLimit(.minutes(1)),
        .limitsTheWholeProcess,
    )
    func writtenOverLines() {}
}
",
        );
        let ids = whole_process_ids(&script(), "ProbeTarget", std::slice::from_ref(&scratch.0.join("AttributeRules.swift"))).unwrap();
        assert_eq!(ids, ["ProbeTarget/One/writtenOverLines()"], "the trait counts only as an expression inside the test attribute");
    }

    #[cfg_attr(not(target_os = "macos"), ignore = "reads the fixtures with the compiler's parser through xcrun, which only macOS has")]
    #[test]
    fn a_test_given_the_trait_joins_and_only_it_does() {
        let scratch = Scratch::new("whole-process");
        let source = "\
@Suite struct One {
    /// Prose that spells `@Test(.limitsTheWholeProcess)` the way the real thing is written, which is
    /// nothing: the parser reads a doc comment as comment, and only an attribute hung on the declaration marks a test.
    @Test
    func plain() {}
    @Test(.limitsTheWholeProcess)
    func limited() {}
    func notATestAtAll() {}
}
@Suite struct Two {
    @Test(
        .timeLimit(.minutes(1)),
        .limitsTheWholeProcess,
    )
    func late() {}
}
";
        scratch.write("WholeProcessFixture.swift", source);
        let ids = whole_process_ids(&script(), "ProbeTarget", std::slice::from_ref(&scratch.0.join("WholeProcessFixture.swift"))).unwrap();
        assert_eq!(ids, ["ProbeTarget/One/limited()", "ProbeTarget/Two/late()"], "a second test given the trait joins, and nothing that lacks it does");
    }

    #[cfg_attr(not(target_os = "macos"), ignore = "reads the fixtures with the compiler's parser through xcrun, which only macOS has")]
    #[test]
    fn a_marked_test_that_declares_a_local_function_is_still_only_a_test() {
        // A test that keeps a helper to itself is one test, not a suite: what makes it a test is its kind,
        // and a helper written inside its body names nothing.
        let scratch = Scratch::new("whole-process");
        scratch.write(
            "LocalHelper.swift",
            "\
@Suite struct One {
    @Test(.limitsTheWholeProcess)
    func withLocalHelper() {
        func helper() {}
        helper()
    }
    @Test(.limitsTheWholeProcess)
    func plain() {}
}
",
        );
        let ids = whole_process_ids(&script(), "ProbeTarget", std::slice::from_ref(&scratch.0.join("LocalHelper.swift"))).unwrap();
        assert_eq!(ids, ["ProbeTarget/One/withLocalHelper()", "ProbeTarget/One/plain()"], "the marked test joins with its local helper, which is no suite");
    }

    #[cfg_attr(not(target_os = "macos"), ignore = "reads the fixtures with the compiler's parser through xcrun, which only macOS has")]
    #[test]
    fn an_extension_names_the_same_identifier_as_the_declaration_it_extends() {
        // An extension of `Outer.Inner` owns the same suite `Inner` written inside `Outer` owns, so both
        // spellings must answer one identifier: `-only-testing` counts every level of nesting as its own
        // component and a dotted `Outer.Inner` owner matches no test, so a test written in the extension
        // would be asked for a run that selects nothing. A module spelt in front of the extended type is
        // the name this reader already prefixes every identifier with, and so drops out of the owner.
        let scratch = Scratch::new("whole-process");
        scratch.write(
            "BothOwnerForms.swift",
            "\
@Suite struct Outer {
    @Suite struct Inner {
        @Test(.limitsTheWholeProcess)
        func nested() {}
    }
}
extension Outer.Inner {
    @Test(.limitsTheWholeProcess)
    func extended() {}
}
extension ProbeTarget.Outer.Inner {
    @Test(.limitsTheWholeProcess)
    func moduleQualified() {}
}
",
        );
        let ids = whole_process_ids(&script(), "ProbeTarget", std::slice::from_ref(&scratch.0.join("BothOwnerForms.swift"))).unwrap();
        assert_eq!(
            ids,
            ["ProbeTarget/Outer/Inner/nested()", "ProbeTarget/Outer/Inner/extended()", "ProbeTarget/Outer/Inner/moduleQualified()"],
            "the extension writes the path the nested declaration writes, with no module repeated"
        );
    }

    #[cfg_attr(not(target_os = "macos"), ignore = "reads the fixtures with the compiler's parser through xcrun, which only macOS has")]
    #[test]
    fn a_parenthesis_in_a_comment_or_a_display_name_does_not_end_the_attribute() {
        // A `)` is one of the argument list's characters only where the compiler reads code: a comment and
        // a string hold text, and the attribute runs to the parenthesis that actually closes it.
        let scratch = Scratch::new("whole-process");
        scratch.write(
            "Parenthesis.swift",
            "\
@Suite struct One {
    @Test(/* ) */ .limitsTheWholeProcess)
    func hiddenInComment() {}
    @Test(\"A display name with ) inside\", .limitsTheWholeProcess)
    func heldInName() {}
    @Test(\"only a name\", .enabled(if: false))
    func unmarked() {}
}
",
        );
        let ids = whole_process_ids(&script(), "ProbeTarget", std::slice::from_ref(&scratch.0.join("Parenthesis.swift"))).unwrap();
        assert_eq!(
            ids,
            ["ProbeTarget/One/hiddenInComment()", "ProbeTarget/One/heldInName()"],
            "the marked tests join, though a `)` stands in a comment and a name"
        );
    }

    #[cfg_attr(not(target_os = "macos"), ignore = "reads the fixtures with the compiler's parser through xcrun, which only macOS has")]
    #[test]
    fn a_trait_spelt_inside_a_comment_marks_nothing() {
        // The trait is an expression in the attribute's arguments; the same letters in a comment are text
        // about it, which marks nothing — a test selected for the whole-process run on a comment would run
        // twice, once alone and once with its suite.
        let scratch = Scratch::new("whole-process");
        scratch.write(
            "SpelledTrait.swift",
            "\
@Suite struct One {
    @Test(/* limitsTheWholeProcess */ .enabled(if: true))
    func spelledInComment() {}
    @Test(.limitsTheWholeProcess)
    func writtenAsExpression() {}
}
",
        );
        let ids = whole_process_ids(&script(), "ProbeTarget", std::slice::from_ref(&scratch.0.join("SpelledTrait.swift"))).unwrap();
        assert_eq!(ids, ["ProbeTarget/One/writtenAsExpression()"], "the trait written in a comment is no trait");
    }

    #[cfg_attr(not(target_os = "macos"), ignore = "reads the fixtures with the compiler's parser through xcrun, which only macOS has")]
    #[test]
    fn a_trait_escaped_in_backticks_names_the_same_trait() {
        // Backticks are an escaped identifier's spelling and no part of its name: the compiler reads
        // ``.`limitsTheWholeProcess` `` as the very trait it reads plain, and a reading that compared the
        // raw text would miss the test and leave it running unisolated among its suite.
        let scratch = Scratch::new("whole-process");
        scratch.write(
            "EscapedTrait.swift",
            "\
@Suite struct One {
    @Test(.`limitsTheWholeProcess`)
    func escaped() {}
}
",
        );
        let ids = whole_process_ids(&script(), "ProbeTarget", std::slice::from_ref(&scratch.0.join("EscapedTrait.swift"))).unwrap();
        assert_eq!(ids, ["ProbeTarget/One/escaped()"], "the escaped spelling names the trait the plain one names");
    }

    #[cfg_attr(not(target_os = "macos"), ignore = "reads the fixtures with the compiler's parser through xcrun, which only macOS has")]
    #[test]
    fn a_marked_test_that_takes_parameters_is_refused_by_name() {
        // A test that takes parameters has one case per argument, and no `-only-testing` identifier this
        // reader could write names that run honestly: it is refused, naming itself, not taken for unmarked.
        let scratch = Scratch::new("whole-process");
        scratch.write(
            "Parameterised.swift",
            "\
@Suite struct One {
    @Test(.limitsTheWholeProcess, arguments: [1, 2])
    func takes(_ number: Int) {}
}
",
        );
        let read = whole_process_ids(&script(), "ProbeTarget", std::slice::from_ref(&scratch.0.join("Parameterised.swift")));
        assert!(read.as_ref().is_err_and(|error| error.contains("takes")), "the refusal names the declaration it cannot write: {read:?}");
    }

    #[cfg_attr(not(target_os = "macos"), ignore = "reads the fixtures with the compiler's parser through xcrun, which only macOS has")]
    #[test]
    fn a_marked_test_inside_a_conditional_block_is_refused_by_name() {
        // The list is read once and asked of every destination, and which destination an `#if` compiles is
        // a question of the build and not of the source: naming such a test would ask every destination to
        // run it and let the run that compiles it away fail as having run nothing, and passing it over
        // would leave it running unisolated wherever it is compiled. So it is refused, by file and by name.
        let scratch = Scratch::new("whole-process");
        let file = scratch.0.join("Conditional.swift");
        scratch.write(
            "Conditional.swift",
            "\
@Suite struct One {
    #if DEBUG
    @Test(.limitsTheWholeProcess)
    func onlyInDebug() {}
    #endif
}
",
        );
        let read = whole_process_ids(&script(), "ProbeTarget", std::slice::from_ref(&file));
        assert!(
            read.as_ref().is_err_and(|error| error.contains(&format!("{}: `onlyInDebug`", file.display()))),
            "the refusal names the file and the declaration it cannot promise to every destination: {read:?}"
        );
    }

    #[cfg_attr(not(target_os = "macos"), ignore = "reads the fixtures with the compiler's parser through xcrun, which only macOS has")]
    #[test]
    fn a_file_the_parser_cannot_read_is_refused_not_ignored() {
        // SwiftPM says the target compiles this file; if even the compiler's own parser cannot read it, no
        // reading can say which tests it holds, and silence would speak for a partial list.
        let scratch = Scratch::new("whole-process");
        scratch.write(
            "Broken.swift",
            "\
@Suite struct One {
    @Test(.limitsTheWholeProcess
    func broken() {}
}
",
        );
        let read = whole_process_ids(&script(), "ProbeTarget", std::slice::from_ref(&scratch.0.join("Broken.swift")));
        assert!(read.as_ref().is_err_and(|error| error.contains("Broken.swift")), "the refusal names the file nothing could be read from: {read:?}");
    }

    #[cfg_attr(not(target_os = "macos"), ignore = "asks the compiler's parser and SwiftPM through xcrun, which only macOS has")]
    #[test]
    fn the_package_ships_its_whole_process_test_under_the_name_the_command_gives() {
        let root = crate::repo_root();
        let sdk = root.join("ios").join("sdk");
        let file = sdk.join("Tests/CraftBridgeEffectsTests/FailedExportTests.swift");
        let target = test_target_of(&sdk, &file);
        let ids = whole_process_ids(&script(), &target, std::slice::from_ref(&file)).unwrap();
        assert_eq!(target, "CraftBridgeEffectsTests", "the manifest's test target that owns the file, which is what a run names its bundle by");
        assert_eq!(ids, [format!("{target}/FailedExportTests/aMovieTheDiskStopsPartWayLeavesNoFile()")]);
    }

    /// The manifest's test target that owns a file, read from the package dump — the manifest's own `path`
    /// for a target, and the conventional one where the manifest sets none — so the name a run would match
    /// comes from the package, not from the file's folder being guessed at.
    fn test_target_of(sdk: &Path, file: &Path) -> String {
        let package = direction::dump_package(sdk, direction::FILE).unwrap().expect("the repository has its package");
        let targets = package.get("targets").and_then(Value::as_array).expect("the package dump lists its targets");
        for target in targets {
            let name = target.get("name").and_then(Value::as_str).expect("a target of the dump has a name");
            let path = target.get("path").and_then(Value::as_str).map(str::to_string).unwrap_or(format!("Tests/{name}"));
            if file.starts_with(sdk.join(&path)) {
                return name.to_string();
            }
        }
        panic!("no target of the package owns {}", file.display());
    }
}
