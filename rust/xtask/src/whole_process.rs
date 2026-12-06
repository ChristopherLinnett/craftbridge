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
//! reads — and the question of which declarations a file holds, and where each one starts, goes to the
//! compiler's language server ([`crate::lsp`]), asked with no workspace so every answer comes from the
//! file's own text: which declarations exist, how they nest, and what each is named are the compiler's to
//! say, not a text scanner's (§10). What makes one of those tests a whole-process one is then read off the
//! one place the trait can be written: the argument list of the `@Test` attribute above the test, inside
//! the region the language server bounds for the declaration, the same way the Swift rules read the
//! attributes the server bounds. A test whose `@Test` this reader cannot read runs with its suite and
//! nothing more: an attribute with no closed argument list is no attribute this command can trust, and a
//! whole-process run is only ever asked for what this command names.

use crate::direction::{self, SwiftTarget};
use crate::lsp::{self, ANSWER_WAIT, object, uri_of};
use serde_json::Value;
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
    let mut ids = Vec::new();
    for (target, files) in test_targets(&sdk, &targets)? {
        ids.extend(whole_process_ids(&target, &files)?);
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
/// or a dot, which SwiftPM allows — is refused rather than guessed at: an identifier this reader wrote that
/// `xcodebuild` then matched to no bundle is a failure to read, not a fact about the package, and the run
/// would say something false about the tests it ran.
fn target_filter(name: &str) -> Result<&str, String> {
    if name.is_empty() {
        return Err(format!("{}: a test target has no name to name its tests by", direction::FILE));
    }
    if !name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_') {
        return Err(format!(
            "{}: the test target `{name}` is not named with a C identifier, so this reader cannot write an identifier `xcodebuild` would match",
            direction::FILE
        ));
    }
    Ok(name)
}

/// Ask the language server, in a session of no workspace, for each file's symbols, and read the
/// whole-process tests out of them, as `-only-testing` identifiers under `target`.
fn whole_process_ids(target: &str, files: &[PathBuf]) -> Result<Vec<String>, String> {
    let (mut server, _initialized) = lsp::Pipes::spawn(None, object([]), capabilities())?;
    let mut ids = Vec::new();
    for file in files {
        let text = std::fs::read_to_string(file).map_err(|error| format!("{}: cannot read: {error}", file.display()))?;
        let uri = uri_of(file);
        server.notify(
            "textDocument/didOpen",
            object([(
                "textDocument",
                object([
                    ("uri", Value::from(uri.as_str())),
                    ("languageId", Value::from("swift")),
                    ("version", Value::from(1)),
                    ("text", Value::from(text.as_str())),
                ]),
            )]),
        )?;
        let symbols = server.request("textDocument/documentSymbol", object([("textDocument", object([("uri", Value::from(uri.as_str()))]))]), ANSWER_WAIT)?;
        let items = symbols
            .as_array()
            .ok_or_else(|| format!("{}: the language server answered the file's symbols in a shape this reader does not know", file.display()))?;
        read_symbols(items, &text, target, &mut Vec::new(), &mut ids)?;
    }
    Ok(ids)
}

/// The one capability this reading needs: a file's symbols as a tree, nested the way the source nests them.
fn capabilities() -> Value {
    object([("textDocument", object([("documentSymbol", object([("hierarchicalDocumentSymbolSupport", Value::from(true))]))]))])
}

/// Walk one answer of file symbols. A symbol with children is a type (or an extension of one) that tests
/// inside it are named under; a symbol without them is a declaration that could be a test, whose attribute
/// region says whether it is one of these. Names are taken as the server spells them, which is what
/// `xcodebuild` matches.
fn read_symbols(symbols: &[Value], text: &str, target: &str, suites: &mut Vec<String>, ids: &mut Vec<String>) -> Result<(), String> {
    for symbol in symbols {
        let name = symbol.get("name").and_then(Value::as_str).filter(|name| !name.is_empty()).ok_or("the language server answered a symbol with no name")?;
        match symbol.get("children").and_then(Value::as_array) {
            Some(children) if !children.is_empty() => {
                suites.push(name.to_string());
                read_symbols(children, text, target, suites, ids)?;
                suites.pop();
            }
            _ => {
                if test_arguments(symbol, text)?.is_some_and(|arguments| arguments.contains(TRAIT)) {
                    let mut id = String::from(target);
                    for suite in suites.iter() {
                        id.push('/');
                        id.push_str(suite);
                    }
                    id.push('/');
                    id.push_str(name);
                    ids.push(id);
                }
            }
        }
    }
    Ok(())
}

/// The argument text of a declaration's `@Test` attribute, if it wears one: read out of the region between
/// where the language server says the declaration starts and where its name starts, which is the
/// declaration's own attributes and modifiers and nothing else — so prose above the declaration, which
/// could spell the attribute to anyone reading text, is no attribute. `@Test` written with no arguments, or
/// an argument list whose parentheses do not close, is no test of these: it runs with its suite, as a test
/// without the trait does.
fn test_arguments(symbol: &Value, text: &str) -> Result<Option<String>, String> {
    let from = byte_of(text, position(symbol, "/range")?).ok_or("the language server gave a range starting past the file's end")?;
    let to = byte_of(text, position(symbol, "/selectionRange")?).ok_or("the language server named a declaration past the file's end")?;
    let region = text.get(from..to).ok_or("the language server's declaration region is not a piece of the file")?;
    let Some(at) = region.rfind("@Test") else { return Ok(None) };
    let Some(after) = region.get(at + "@Test".len()..) else { return Ok(None) };
    let Some(open) = after.find('(') else { return Ok(None) };
    let Some(arguments) = after.get(open + 1..) else { return Ok(None) };
    let mut depth = 1usize;
    for (index, character) in arguments.char_indices() {
        match character {
            '(' => depth += 1,
            ')' => {
                depth -= 1;
                if depth == 0 {
                    return Ok(arguments.get(..index).map(str::to_string));
                }
            }
            _ => {}
        }
    }
    Ok(None)
}

/// Where a symbol's `selectionRange` — or its `range` — starts, as line and character of the file.
fn position(symbol: &Value, path: &str) -> Result<(usize, usize), String> {
    let start = symbol.pointer(&format!("{path}/start")).ok_or_else(|| format!("the language server answered a symbol without a {path}"))?;
    let line = start.pointer("/line").and_then(Value::as_u64).ok_or_else(|| format!("the language server's {path} has no line"))?;
    let character = start.pointer("/character").and_then(Value::as_u64).ok_or_else(|| format!("the language server's {path} has no character"))?;
    Ok((line as usize, character as usize))
}

/// The byte a file line and character start at. Positions arrive in UTF-16 code units, which is what the
/// language server counts; characters outside the basic plane count twice there and once each here, so the
/// line is walked character by character, counting its UTF-16 width.
fn byte_of(text: &str, position: (usize, usize)) -> Option<usize> {
    let (line, character) = position;
    let mut offset = 0;
    for _ in 0..line {
        let rest = text.get(offset..)?;
        offset += rest.find('\n').map_or(rest.len(), |newline| newline + 1);
    }
    let rest = text.get(offset..)?;
    let mut units = 0;
    for (index, c) in rest.char_indices() {
        if units >= character {
            return Some(offset + index);
        }
        units += c.len_utf16();
    }
    // Past the line's last character: the line's own end is the furthest the position can honestly mean.
    Some(offset + rest.find('\n').unwrap_or(rest.len()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::scratch::Scratch;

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
    fn only_a_trait_written_inside_the_test_attribute_counts() {
        let carries = "@Test(.limitsTheWholeProcess)\n    func ";
        assert!(test_arguments_of(carries).is_some_and(|arguments| arguments.contains(TRAIT)), "{carries:?}");
        let over_lines = "@Test(\n        .timeLimit(.minutes(1)),\n        .limitsTheWholeProcess,\n    )\n    private func ";
        assert!(test_arguments_of(over_lines).is_some_and(|arguments| arguments.contains(TRAIT)), "{over_lines:?}");
        // The plain test, the test with other traits, a test whose comment spells the trait after the
        // attribute, and the declaration wearing no attribute at all.
        for no_trait in ["@Test\n    func ", "@Test(.enabled(if: true))\n    func ", "    static func ", "@available(iOS 17, *)\n    func "] {
            assert!(!test_arguments_of(no_trait).is_some_and(|arguments| arguments.contains(TRAIT)), "{no_trait:?} was read as a whole-process test");
        }
        // The same name outside the attribute's own parentheses — after them, in a later attribute or a
        // comment — names nothing this command runs: only the test attribute's arguments count. A comment
        // between an attribute and the name is inside the region, after the attribute's closing parenthesis.
        assert!(!test_arguments_of("@Test(.other()) // says limitsTheWholeProcess\n    func ").is_some_and(|arguments| arguments.contains(TRAIT)));
        assert!(!test_arguments_of("@Test(.other()) @wrapped(limitsTheWholeProcess)\n    func ").is_some_and(|arguments| arguments.contains(TRAIT)));
    }

    /// The attribute arguments of one imagined declaration, as `read_symbols` sees them: the region between
    /// a declaration's start and its name is the text given, with the name starting at the region's end.
    fn test_arguments_of(region: &str) -> Option<String> {
        let line = region.split_inclusive('\n').count().saturating_sub(1);
        let last_line = region.split_inclusive('\n').next_back().unwrap_or("");
        let character: u64 = last_line.chars().map(char::len_utf16).sum::<usize>() as u64;
        let symbol = object([
            ("range", object([("start", object([("line", Value::from(0u64)), ("character", Value::from(0u64))]))])),
            ("selectionRange", object([("start", object([("line", Value::from(line as u64)), ("character", Value::from(character))]))])),
        ]);
        test_arguments(&symbol, region).unwrap()
    }

    #[test]
    fn positions_count_utf16_units_not_bytes_or_characters() {
        let text = "let é 🔑 = 1\nfunc f() {}\n";
        assert_eq!(byte_of(text, (0, 0)), Some(0));
        assert_eq!(byte_of(text, (0, 4)), text.find('é'), "the accent counts one unit but two bytes");
        assert_eq!(byte_of(text, (0, 6)), text.find('🔑'), "the character after the two-unit one starts six units in");
        assert_eq!(byte_of(text, (1, 0)), text.find("func"), "the second line starts where the file says");
        assert_eq!(byte_of(text, (1, 5)), text.find("f()"), "five units into the second line is the name itself");
        assert_eq!(byte_of("abcd\n", (0, 9)), Some(4), "a position past the line ends at the line");
    }

    #[cfg_attr(not(target_os = "macos"), ignore = "asks the language server through xcrun, which only macOS has")]
    #[test]
    fn a_test_given_the_trait_joins_and_only_it_does() {
        let scratch = Scratch::new("whole-process");
        let source = "\
@Suite struct One {
    /// Prose that spells `@Test(.limitsTheWholeProcess)` the way the real thing is written, which is
    /// nothing: prose sits above the declaration, outside what the server bounds for it.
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
        let ids = whole_process_ids("ProbeTarget", std::slice::from_ref(&scratch.0.join("WholeProcessFixture.swift"))).unwrap();
        assert_eq!(ids, ["ProbeTarget/One/limited()", "ProbeTarget/Two/late()"], "a second test given the trait joins, and nothing that lacks it does");
    }

    #[cfg_attr(not(target_os = "macos"), ignore = "asks the language server and SwiftPM through xcrun, which only macOS has")]
    #[test]
    fn the_package_ships_its_whole_process_test_under_the_name_the_command_gives() {
        let root = crate::repo_root();
        let sdk = root.join("ios").join("sdk");
        let file = sdk.join("Tests/CraftBridgeEffectsTests/FailedExportTests.swift");
        let target = test_target_of(&sdk, &file);
        let ids = whole_process_ids(&target, std::slice::from_ref(&file)).unwrap();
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
