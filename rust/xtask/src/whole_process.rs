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
//! by the same path the nested declaration gives and not by the dots Swift writes it with — built from the
//! extended type's own names, one per level, so a comment written among them is trivia that changes no
//! identifier — and one test, one identifier, whichever way it is written. A second of a target's marked
//! tests answering one identifier refuses the target naming both files: an identifier promises one test
//! run alone, and `-only-testing` has no source-location form to split a shared one. An extended type the
//! names do not spell plainly — a generic argument, an optional, a composition — nests no suite a run
//! could name, and an extension wearing the target's own name first could name a type of it as well as the
//! module, which no reading of the sources alone tells apart: both are refused by name, never guessed at —
//! asked where a marked test inside the extension needs a selector, not where the reading merely passes
//! into it, since a shape nothing is written from protects no isolated run and refusing it would stop every
//! suite run for nothing. Names everywhere are the compiler's identifiers: the trait's since CR1, the owner's
//! since CR3, and the test's as much — backticks are an escaped identifier's spelling and no part of a name,
//! and a selector written with them in it answers to no test. Attributes are what hangs on the declaration
//! and nothing else: a `)` inside a comment or a display name is text, never the end of the argument list,
//! and the trait counts only as an expression inside it — its name spelt in prose or in a comment marks
//! nothing. A marked test this reading cannot turn into an identifier is refused by name, never passed over
//! as unmarked: the stage reads this list as the whole truth about which tests limit the process, so a
//! marked test silently left off would run in no check at all; a shape it cannot name where nothing is
//! marked writes nothing and owes no refusal, the way a target with no marked test answers no name. A
//! marked declaration standing inside a
//! conditional compilation block is refused that way: this list is read once and asked of every
//! destination, and what an `#if` compiles is a question of the build, not of the source. And the reading
//! accounts for every mention of the trait's name — every token the parser reads as that identifier — and
//! each must stand in a test the reading enrols or at the trait's own declaration, with the file and line
//! refused at any mention it cannot answer for: a shape the reading does not model, an attribute an `#if`
//! wraps among the attributes among them, then fails closed as a refusal instead of passing as unmarked.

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
    for (target, files) in test_targets(&sdk, &targets) {
        ids.extend(whole_process_ids(&script, &target, &files)?);
    }
    Ok(ids)
}

/// The package's test targets as `-only-testing` prefixes with the files each compiles: what a test target
/// is, what it is named, and what it compiles is SwiftPM's answer, never a walk's guess. Every name is read
/// past here, refusing none: the naming restriction falls on a target only where an identifier is written
/// for its tests (`whole_process_ids`), because a target with no whole-process test contributes no run to
/// name, and refusing such a name at the listing would hold the suite on every destination over a target
/// that runs nothing of it alone.
fn test_targets(package: &Path, targets: &[SwiftTarget]) -> Vec<(String, Vec<PathBuf>)> {
    let mut named: Vec<(String, Vec<PathBuf>)> = targets
        .iter()
        .filter(|target| target.kind == "test")
        .map(|target| {
            let files = target.sources.iter().filter(|source| source.ends_with(".swift")).map(|source| package.join(source)).collect::<Vec<_>>();
            (target.name.clone(), files)
        })
        .collect();
    named.sort_by(|left, right| left.0.cmp(&right.0));
    for (_, files) in named.iter_mut() {
        files.sort();
    }
    named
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
/// name as the module it is: an extension wearing that name first could name a type of it as easily as the
/// module, and the helper refuses such an extension rather than dropping the component and guessing at a
/// type. A target the reading gives tests to is then held to a name a run can be written with — the name
/// prefixes every identifier written for its tests — while a target with no marked test writes no name and
/// so answers none.
fn whole_process_ids(script: &Path, target: &str, files: &[PathBuf]) -> Result<Vec<String>, String> {
    if files.is_empty() {
        return Ok(Vec::new());
    }
    let answer = crate::swift_syntax::answer(script, &[("--trait", TRAIT), ("--module", target)], files)?;
    let (answered, ids) = whole_process_answer(&answer, target)?;
    if !ids.is_empty() {
        target_filter(target)?;
    }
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
/// it says, and refused the same way. An identifier is a promise to run one marked test alone, so it must
/// select exactly one: two of a target's `T`s answering one identifier — two files each giving its module
/// a top-level test of the name the other already took, one name in two spellings — would be run by the one
/// selector as a single process, breaking the isolation the trait asks for, or as one of the two while the
/// other stands unrun and the run passes; `-only-testing` names a test by bundle, suites and name alone
/// and has no source-location form to tell such a pair apart. So a repeat refuses naming both files and the
/// identifier, and nothing is written for the target.
fn whole_process_answer(answer: &str, target: &str) -> Result<(Vec<PathBuf>, Vec<String>), String> {
    let mut answered: Vec<PathBuf> = Vec::new();
    let mut written: Vec<(String, &str)> = Vec::new();
    for line in answer.lines() {
        let fields: Vec<&str> = line.split('\t').collect();
        match fields.as_slice() {
            ["S", file] => answered.push(PathBuf::from(file)),
            ["T", file, test] => {
                if !answered.contains(&PathBuf::from(file)) {
                    return Err(format!("{line:?}: a test answer names a file no answer before it said was read"));
                }
                let identifier = format!("{target}/{test}");
                if let Some((_, first)) = written.iter().find(|(other, _)| *other == identifier) {
                    return Err(format!(
                        "{first} and {file}: their marked tests answer the one identifier `{identifier}`, which no selector can split: `-only-testing` has no source-location form, so the one filter either runs both tests in one process — the isolation the trait asks for, gone — or runs one and leaves the other unrun while the run passes"
                    ));
                }
                written.push((identifier, file));
            }
            ["E", file, reason] => return Err(format!("{file}: {reason}")),
            _ => return Err(format!("{line:?}: no answer the reading protocol knows: `S`, `T` or `E`, each with its own fields between tabs")),
        }
    }
    Ok((answered, written.into_iter().map(|(identifier, _)| identifier).collect()))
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

    /// That a read refused its file: an error naming the file and what it saw there, where the reading answered
    /// nothing for the file at all. A refusal is the whole answer, so no identifier stands beside it.
    fn assert_refused(read: &Result<Vec<String>, String>, file: &Path, saw: &str) {
        assert!(
            read.as_ref().is_err_and(|error| error.contains(&format!("{}:", file.display())) && error.contains(saw)),
            "the refusal names the file and what it saw there: {read:?}"
        );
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
        // name in a comment after the attribute, and a different trait's name held by a different
        // attribute's arguments are nothing: only the test attribute's own arguments, read as code, mark a
        // test. The trait's own name held by a different attribute is something else — a mention of it this
        // reading cannot enrol — and the account test below shows it refuses the file.
        let scratch = Scratch::new("whole-process");
        scratch.write(
            "AttributeRules.swift",
            "\
@Suite struct One {
    @Test(.other()) // says limitsTheWholeProcess
    func saidInComment() {}
    @Test(.other()) @wrapped(anotherTrait)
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
        // would be asked for a run that selects nothing. The owner is the type's own names, one per level,
        // and not the text written among them: a comment standing inside the extended type is trivia, and
        // trivia is no part of a name, so an extension written around is the same extension read.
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
extension Outer/*owner*/.Inner {
    @Test(.limitsTheWholeProcess)
    func commented() {}
}
",
        );
        let ids = whole_process_ids(&script(), "ProbeTarget", std::slice::from_ref(&scratch.0.join("BothOwnerForms.swift"))).unwrap();
        assert_eq!(
            ids,
            ["ProbeTarget/Outer/Inner/nested()", "ProbeTarget/Outer/Inner/extended()", "ProbeTarget/Outer/Inner/commented()"],
            "the extension writes the path the nested declaration writes, however a comment is written inside the type it extends"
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

    #[cfg_attr(not(target_os = "macos"), ignore = "reads the fixtures with the compiler's parser through xcrun, which only macOS has")]
    #[test]
    fn an_extension_of_a_shape_that_owns_no_plain_suite_is_refused_by_name() {
        // An extension of `Outer<Int>`, of an optional, or of a composition extends no plain type nesting a
        // plain type, so no `-only-testing` identifier this reading can write names a suite of it. Such a
        // shape is refused by name, the way every shape the reading cannot answer for is, and never folded
        // into an identifier that selects no test.
        let scratch = Scratch::new("whole-process");
        for (written, name) in [("Outer<Int>", "GenericOwner.swift"), ("Outer?", "OptionalOwner.swift"), ("A & B", "ComposedOwner.swift")] {
            let file = scratch.0.join(name);
            scratch.write(name, format!("extension {written} {{\n    @Test(.limitsTheWholeProcess)\n    func marked() {{}}\n}}\n"));
            let read = whole_process_ids(&script(), "ProbeTarget", std::slice::from_ref(&file));
            assert!(
                read.as_ref().is_err_and(|error| error.contains(written) && error.contains(name)),
                "the refusal names the extended type no owner can be built from, in its file: {read:?}"
            );
        }
    }

    #[cfg_attr(not(target_os = "macos"), ignore = "reads the fixtures with the compiler's parser through xcrun, which only macOS has")]
    #[test]
    fn an_extension_wearing_the_module_name_first_is_refused_by_name() {
        // A first component spelt like the module could be the module qualifying a nested type or a type
        // that shares the module's name, which Swift reads first — only the module's whole type table tells
        // the two apart, and no reading of the sources holds one. The tree spells neither spelling today in
        // a test target, so the extension is refused by name rather than the reader guessing at which it
        // extends, and a marked test there waits for a reading that can tell.
        let scratch = Scratch::new("whole-process");
        let file = scratch.0.join("ModuleFirst.swift");
        scratch.write(
            "ModuleFirst.swift",
            "\
@Suite struct Outer {
    @Suite struct Inner {
        @Test(.limitsTheWholeProcess)
        func nested() {}
    }
}
struct ProbeTarget {
    struct Inner {}
}
extension ProbeTarget.Inner {
    @Test(.limitsTheWholeProcess)
    func moduleFirst() {}
}
",
        );
        let read = whole_process_ids(&script(), "ProbeTarget", std::slice::from_ref(&file));
        assert!(
            read.as_ref().is_err_and(|error| error.contains("ProbeTarget.Inner") && !error.contains("ProbeTarget/Outer")),
            "the refusal stands where the reading cannot tell the module from a type of that name, and answers no identifier for the file: {read:?}"
        );
    }

    #[cfg_attr(not(target_os = "macos"), ignore = "reads the fixtures with the compiler's parser through xcrun, which only macOS has")]
    #[test]
    fn two_marked_tests_answering_one_identifier_refuse_the_target_naming_both_files() {
        // Two marked top-level `fileprivate` tests named `limited()`, one in each of one target's two
        // files, build together and stay two tests — a fileprivate test reaches no further than its own
        // file, and `swift test --list-tests` at the pinned toolchain lists both, telling them apart
        // only by the source location after their shared name. But both answer `ProbeTarget/limited()`,
        // and `-only-testing` has no source-location form: the one selector either asks both tests in
        // one process, which breaks the isolation the trait exists for, or runs one and leaves the other
        // unrun while the stage still passes. So every identifier the answer writes must select exactly
        // one marked test, and a target whose marked tests answer one identifier twice is refused
        // naming both files and the identifier, with nothing written for it. Two spellings of one name
        // answer one identifier the same way — backticks are spelling, not part of a name — so the
        // plain file and the escaped one refuse together under the same rule.
        let scratch = Scratch::new("whole-process");
        for (spelling, plain, other, case) in [("", "DupOne.swift", "DupTwo.swift", "same-name"), ("`", "EscOne.swift", "EscTwo.swift", "escaped-name")] {
            let first = scratch.0.join(plain);
            let second = scratch.0.join(other);
            scratch.write(plain, format!("@Test(.limitsTheWholeProcess)\nfileprivate func {spelling}limited{spelling}() {{}}\n"));
            scratch.write(other, "@Test(.limitsTheWholeProcess)\nfileprivate func limited() {}\n");
            let read = whole_process_ids(&script(), "ProbeTarget", &[first.clone(), second.clone()]);
            assert!(
                read.as_ref().is_err_and(|error| error.contains("ProbeTarget/limited()")
                    && error.contains(&first.display().to_string())
                    && error.contains(&second.display().to_string())),
                "the {case} case: the refusal names both files and the one identifier no selector can split: {read:?}"
            );
        }
    }

    #[cfg_attr(not(target_os = "macos"), ignore = "reads the fixtures with the compiler's parser through xcrun, which only macOS has")]
    #[test]
    fn a_marked_test_spelt_as_an_escaped_identifier_is_written_the_name_the_run_matches() {
        // Backticks are an escaped identifier's spelling and no part of its name — the reading has said
        // so of the trait since CR1, and a tool listing a package's tests at the pinned toolchain named
        // an escaped test function by its plain name: the run knows `limited`, never `` `limited` ``. An
        // identifier written with the backticks in it matches no test, so the marked test would run in
        // no isolated run while the stage stayed green: names are written from the parser's identifiers,
        // the owner's since CR3 and the test's here, and never from the spelling.
        let scratch = Scratch::new("whole-process");
        scratch.write("EscapedTestName.swift", "@Suite struct One {\n    @Test(.limitsTheWholeProcess)\n    func `limited`() {}\n}\n");
        let ids = whole_process_ids(&script(), "ProbeTarget", std::slice::from_ref(&scratch.0.join("EscapedTestName.swift"))).unwrap();
        assert_eq!(ids, ["ProbeTarget/One/limited()"], "the selector carries the name, not the backticked spelling of it");
    }

    #[cfg_attr(not(target_os = "macos"), ignore = "reads the fixtures with the compiler's parser through xcrun, which only macOS has")]
    #[test]
    fn an_extension_with_no_marked_test_refuses_nothing_whatever_it_extends() {
        // The owner is asked for where a selector has to be written, not where the reader walks in: an
        // extension of a shape no names spell — a generic argument, an optional — or one wearing the
        // module's own name first holds nothing this reading writes an identifier from, but with no
        // marked test inside it the reading writes nothing at all, and a refusal there stops every
        // suite run on every destination while protecting no isolated run. This is CR3's rule for target
        // names, aimed at owners: a helper, or a test no trait marks, in such an extension passes. And a
        // marked test standing in another file of the same target keeps its own run: one file's shape
        // held it hostage before, which is how a helper-only extension took the whole stage down.
        let scratch = Scratch::new("whole-process");
        for (written, name) in [("Array<Int>", "HelperGeneric.swift"), ("Outer?", "HelperOptional.swift"), ("ProbeTarget", "HelperModuleNamed.swift")] {
            let file = scratch.0.join(name);
            scratch.write(name, format!("extension {written} {{\n    func helper() {{}}\n    @Test\n    func unmarked() {{}}\n}}\n"));
            let ids = whole_process_ids(&script(), "ProbeTarget", std::slice::from_ref(&file))
                .unwrap_or_else(|error| panic!("a file of {written} holding no marked test answers what it can say: {error}"));
            assert!(ids.is_empty(), "no marked test, so no identifier: {name} answered {ids:?}");
        }
        let helper = scratch.0.join("HelperNextToMarked.swift");
        let marked = scratch.0.join("Good.swift");
        scratch.write("HelperNextToMarked.swift", "extension Outer<Int> {\n    func helper() {}\n}\n");
        scratch.write("Good.swift", "@Suite struct One {\n    @Test(.limitsTheWholeProcess)\n    func marked() {}\n}\n");
        let ids = whole_process_ids(&script(), "ProbeTarget", &[marked, helper])
            .unwrap_or_else(|error| panic!("a marked test stands on nothing else in its target: {error}"));
        assert_eq!(ids, ["ProbeTarget/One/marked()"], "the marked test of the readable file keeps its run beside an unwritable shape in another file");
    }

    #[cfg_attr(not(target_os = "macos"), ignore = "asks the compiler's parser through xcrun, which only macOS has")]
    #[test]
    fn a_test_target_holding_no_marked_test_cannot_block_the_suite_with_its_name() {
        // The naming restriction is about writing a run's identifier, so it falls on a target only when the
        // target has a marked test whose identifier the stage would have to write: a whole-process test of a
        // target no run names blocks no run, and refusing its name at the listing blocked the suite on every
        // destination over a target that contributes nothing. Here is a whole package SwiftPM reads — its
        // one test target carries a dash SwiftPM itself allows — holding no marked test: the whole command
        // reads it and answers an empty list, refusing nothing.
        let scratch = Scratch::new("whole-process");
        let sdk = scratch.0.join("ios").join("sdk");
        std::fs::create_dir_all(sdk.join("Tests").join("craft-bridge-tests")).expect("the scratch package's test folder is created");
        std::fs::write(
            sdk.join("Package.swift"),
            "// swift-tools-version: 6.0\nimport PackageDescription\n\nlet package = Package(name: \"Scratch\", targets: [.testTarget(name: \"craft-bridge-tests\")])\n",
        )
        .expect("the scratch package's manifest is written");
        std::fs::write(sdk.join("Tests").join("craft-bridge-tests").join("Plain.swift"), "@Suite struct Plain {\n    @Test\n    func unmarked() {}\n}\n")
            .expect("the scratch target's file is written");
        // The whole command reads its helper from the package's own tree, so the scratch tree carries the
        // same script the repository ships: the run below is the command's own, helper included.
        std::fs::create_dir_all(scratch.0.join("tools")).expect("the scratch tree gets the helper's folder");
        std::fs::copy(script(), scratch.0.join("tools").join("whole-process-tests.swift"))
            .expect("the scratch tree carries the reader script the command runs");
        let ids = whole_process(&scratch.0).unwrap_or_else(|error| panic!("a test target with no marked test is read whatever it is named: {error}"));
        assert!(ids.is_empty(), "no test carries the trait, so no identifier names a run");
    }

    #[cfg_attr(not(target_os = "macos"), ignore = "asks the compiler's parser and SwiftPM through xcrun, which only macOS has")]
    #[test]
    fn a_target_that_contributes_a_marked_test_must_still_be_a_name_a_run_can_write() {
        // What moves is when the name is asked, not whether it holds: the moment a marked test of such a
        // target joins the list, the stage has to write a run for it and the name fails — refused by name,
        // with no run for it.
        let scratch = Scratch::new("whole-process");
        let file = scratch.0.join("Marked.swift");
        scratch.write("Marked.swift", "@Suite struct One {\n    @Test(.limitsTheWholeProcess)\n    func limited() {}\n}\n");
        let read = whole_process_ids(&script(), "craft-bridge-tests", std::slice::from_ref(&file));
        assert!(read.is_err(), "a target whose marked test would be listed is held to a name the run can be written with: {read:?}");
    }

    #[cfg_attr(not(target_os = "macos"), ignore = "reads the fixtures with the compiler's parser through xcrun, which only macOS has")]
    #[test]
    fn a_marked_attribute_a_conditional_block_holds_among_the_attributes_is_refused_by_name() {
        // An `#if` may wrap a whole marked declaration — the rule above refuses that one — or stand inside
        // the attribute list and wrap the `Test` attribute alone: the compiler parses it, and the reader of
        // the direct attributes sees no `Test`, so the marked test neither enrols nor falls under the rule
        // over a declaration in a block. It is refused by name too, the line the attribute stands on named:
        // a list this reading did not answer is no answer at all.
        let scratch = Scratch::new("whole-process");
        let file = scratch.0.join("WrappedAttribute.swift");
        scratch.write(
            "WrappedAttribute.swift",
            "\
@Suite struct One {
    #if DEBUG
    @Test(.limitsTheWholeProcess)
    #endif
    func hidden() {}
}
",
        );
        let read = whole_process_ids(&script(), "ProbeTarget", std::slice::from_ref(&file));
        assert_refused(&read, &file, "line 3");
    }

    #[cfg_attr(not(target_os = "macos"), ignore = "reads the fixtures with the compiler's parser through xcrun, which only macOS has")]
    #[test]
    fn a_trait_mention_the_reading_cannot_answer_for_refuses_the_file_by_name() {
        // The account is the reading's promise about its own blind spots: every token the parser reads as
        // the trait's name stands in a test this reading enrols or at the trait's own declaration, and one
        // standing anywhere else — an expression handed to a different attribute, text this reading reads
        // as no trait — is a mention the reading cannot answer for, and it refuses the file naming the
        // line. Comments and string literals hold text, not identifiers: nothing written in them is a
        // mention this rule speaks of.
        let scratch = Scratch::new("whole-process");
        let file = scratch.0.join("UnansweredMention.swift");
        scratch.write(
            "UnansweredMention.swift",
            "\
@Suite struct One {
    @Test(.other()) @wrapped(limitsTheWholeProcess)
    func heldByAnotherAttribute() {}
}
",
        );
        let read = whole_process_ids(&script(), "ProbeTarget", std::slice::from_ref(&file));
        assert_refused(&read, &file, "line 2");
    }

    #[cfg_attr(not(target_os = "macos"), ignore = "asks the compiler's parser and SwiftPM through xcrun, which only macOS has")]
    #[test]
    fn the_package_ships_its_whole_process_test_under_the_name_the_command_gives() {
        let root = crate::repo_root();
        let sdk = root.join("ios").join("sdk");
        let file = sdk.join("Tests/CraftBridgeEffectsTests/FailedExportTests.swift");
        let target = test_target_of(&sdk, &file);
        // The unwrap is part of the claim: a refusal of the package's own test file fails here. The
        // reading no longer needs the shipped set to be a singleton — every identifier it answers selects
        // exactly one marked test however many join — so this asks only that the shipped test's own
        // selector is there and nothing was refused, and another marked test may arrive without editing it.
        let ids = whole_process_ids(&script(), &target, std::slice::from_ref(&file)).unwrap();
        assert_eq!(target, "CraftBridgeEffectsTests", "the manifest's test target that owns the file, which is what a run names its bundle by");
        let expected = format!("{target}/FailedExportTests/aMovieTheDiskStopsPartWayLeavesNoFile()");
        assert!(ids.contains(&expected), "the marked test the package ships is named by its selector, whatever else joins it: {ids:?}");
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
