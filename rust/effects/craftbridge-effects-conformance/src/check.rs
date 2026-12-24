//! Running one scenario on each side it names and checking what they produced.

use crate::corpus::{Compare, Expect, Fixture, Folder, Same, Scenario, in_folder};
use crate::documents::{canonical, difference, same, set_aside, stream, without_folder};
use crate::frames::{Clip, Closeness, NAMED, conform, pixels};
use crate::oracle::{Outcome, Side};
use crate::timings;
use serde_json::Value;
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

/// The two sides a scenario may run on.
pub(crate) struct Sides<'a> {
    pub(crate) oracle: &'a dyn Side,
    pub(crate) plugin: &'a dyn Side,
}

/// What a side left behind: the folder its steps ran in and what each step printed.
pub(crate) struct Ran {
    pub(crate) folder: PathBuf,
    pub(crate) outputs: Vec<Outcome>,
}

/// The failures of one scenario; none means it passed. Every failure is found, not only the first, so one
/// run says everything that is wrong with a scenario. A step that fails ends its side, since what it should
/// have written is not there to check; the other side still runs. `corpus` is the folder of the corpus
/// file, which the scenario's fixtures are read from.
pub(crate) fn run(sides: &Sides, scenario: &Scenario, corpus: &Path) -> Vec<String> {
    // A fresh, uniquely named folder, removed when the scenario ends, passed or failed, so a scenario starts
    // from nothing and leaves nothing behind. A run killed outright (SIGKILL, or a Ctrl-C, whose default
    // action runs no destructor) leaves its folder for the system to clear from its temporary folder, and
    // nothing sweeps it on the next run: no later run can meet it, since every name is new, while a sweep
    // of that shared folder could take the folder of a run another worktree's gate has going at the time.
    let scratch = match tempfile::Builder::new().prefix("craftbridge-conformance-").tempdir() {
        Ok(scratch) => scratch,
        Err(error) => return vec![format!("cannot make a scratch folder: {error}")],
    };
    let mut failures = Vec::new();
    let mut ran = |name: &str, side: &dyn Side, command_line: bool| match run_steps(side, command_line, scenario, &scratch.path().join(name), corpus) {
        Ok(ran) => Some(ran),
        Err(error) => {
            failures.push(format!("{name}: {error}"));
            None
        }
    };
    let oracle = scenario.sides.runs_oracle().then(|| ran("oracle", sides.oracle, true)).flatten();
    let plugin = scenario.sides.runs_plugin().then(|| ran("plug-in", sides.plugin, false)).flatten();
    for (name, side) in [("oracle", &oracle), ("plug-in", &plugin)] {
        if let Some(side) = side {
            failures.extend(unheld(scenario, side).into_iter().map(|failure| format!("{name}: {failure}")));
        }
    }
    // A comparison holds the plug-in's files against the oracle's; a scenario that runs on one side alone
    // holds that side's files against each other, so every comparison it states is made. A side that did
    // not run has failed already, and nothing is compared with a side that is not there.
    let (actual, reference) = match (scenario.sides.runs_oracle(), scenario.sides.runs_plugin()) {
        (true, true) => (plugin.as_ref(), oracle.as_ref()),
        (true, false) => (oracle.as_ref(), oracle.as_ref()),
        (false, _) => (plugin.as_ref(), plugin.as_ref()),
    };
    if let (Some(actual), Some(reference)) = (actual, reference) {
        failures.extend(scenario.sames.iter().flat_map(|same| compared_outputs(same, actual, reference)));
        failures.extend(scenario.compares.iter().flat_map(|compare| compared(compare, actual, reference)));
    }
    failures
}

/// Every step of the scenario on one side, in a folder of its own that holds the scenario's fixtures
/// first; the first step that cannot run, or ends badly, is the side's failure.
pub(crate) fn run_steps(side: &dyn Side, command_line: bool, scenario: &Scenario, folder: &Path, corpus: &Path) -> Result<Ran, String> {
    std::fs::create_dir_all(folder).map_err(|error| format!("cannot make {}: {error}", folder.display()))?;
    for fixture in &scenario.fixtures {
        place(fixture, corpus, folder)?;
    }
    let mut outputs = Vec::new();
    for (index, step) in scenario.steps.iter().enumerate() {
        let shown = if step.args.is_empty() { format!("{} calls", step.calls.len()) } else { step.args.join(" ") };
        match side.run(folder, step) {
            Err(error) => return Err(format!("step {index} (`{shown}`): {error}")),
            // A step the corpus says fails, on the command line, must: its status is part of what it does.
            Ok(outcome) if outcome.success && command_line && step.fails => {
                return Err(format!("step {index} (`{shown}`) ended well, where the scenario says it fails"));
            }
            Ok(outcome) if !outcome.success && !(command_line && step.fails) => {
                return Err(format!("step {index} (`{shown}`) ended with {}: {}", outcome.ended, outcome.stderr.trim()));
            }
            Ok(outcome) => outputs.push(outcome),
        }
    }
    Ok(Ran { folder: folder.to_path_buf(), outputs })
}

/// What `scenario` states of one side's run that the run does not hold, in the checker's words: each
/// expectation of a step's output, each failure the step answers in its reply that the scenario states
/// nothing of, and each folder rule. Every run of the corpus that reads a side's outputs holds them to the
/// scenario through this, so a step is held to what its scenario states one way.
pub(crate) fn unheld(scenario: &Scenario, side: &Ran) -> Vec<String> {
    let expects = scenario.expects.iter().filter_map(|expect| expected(expect, &side.outputs));
    let unstated = unstated(scenario, side);
    let folders = scenario.folders.iter().filter_map(|rule| match names_in(&side.folder.join(&rule.path)) {
        Ok(names) => held(rule, names),
        Err(error) => Some(format!("{}: {error}", rule.path)),
    });
    expects.chain(unstated).chain(folders).collect()
}

/// A failure a step can answer inside its output: how its writer writes it, and the fields that are the failure
/// itself.
struct Failure {
    /// Whether `document` reports the failure, read at its top level as the writer writes it.
    reports: fn(&Value) -> bool,
    /// The failure's own fields, as pointers, `*` standing for any index of a list. A failure is stated only by an
    /// expectation at one of them or below one: a field a successful answer would hold as well never states it.
    fields: &'static [&'static str],
}

/// Every failure the corpus's writers answer inside a document, each with its own fields: the one list of what a
/// failure is and where it is stated, which [`reported`], [`stated_by`] and [`unstated`] read and nothing else
/// repeats. Each row's `reports` says which writer answers it, and how.
static FAILURES: [Failure; 4] = [
    Failure { reports: refused_call, fields: &["/kind", "/error"] },
    Failure { reports: refused_tool, fields: &["/result/isError", "/result/content/*/text"] },
    Failure { reports: rpc_error, fields: &["/error"] },
    Failure { reports: failed_replay, fields: &["/ok", "/first_failure"] },
];

/// A plug-in call's failure, the whole answer, `{"error", "kind"}` ([`crate::host::failure`]).
fn refused_call(document: &Value) -> bool {
    document.get("kind").is_some_and(Value::is_string) && document.get("error").is_some_and(Value::is_string)
}

/// An MCP reply whose tool refused the call inside its `result`, flagging it and saying why in the texts of its
/// `content`.
fn refused_tool(document: &Value) -> bool {
    document.get("jsonrpc").is_some_and(Value::is_string) && document.pointer("/result/isError").and_then(Value::as_bool) == Some(true)
}

/// An MCP reply that answers a JSON-RPC error in place of a result.
fn rpc_error(document: &Value) -> bool {
    document.get("jsonrpc").is_some_and(Value::is_string) && document.get("error").is_some()
}

/// A replay's report of a script that failed, in its `ok`, naming where in its `first_failure`.
fn failed_replay(document: &Value) -> bool {
    document.get("ok").and_then(Value::as_bool) == Some(false)
}

/// The failures of [`FAILURES`] `document` reports, each with the pointer of the answer it is in: a document that is
/// a list, as an MCP batch line answers, is an answer at each index, whose own fields carry that index in front, and
/// any other document is one answer. None for a document that reports no failure. Only the corpus reads these: they
/// are an answer, not a run that ended, so nothing outside this rule holds a step to them.
fn reported(document: &Value) -> Vec<(String, &'static Failure)> {
    let answers: Vec<(String, &Value)> = match document {
        Value::Array(members) => members.iter().enumerate().map(|(index, member)| (format!("/{index}"), member)).collect(),
        answer => vec![(String::new(), answer)],
    };
    answers.into_iter().flat_map(|(at, answer)| FAILURES.iter().filter(|failure| (failure.reports)(answer)).map(move |failure| (at.clone(), failure))).collect()
}

/// Whether a call's answer, as its step prints it, reports a failure of [`FAILURES`] in any of its documents: such a
/// call ends its step, as a refused call does ([`crate::host::run`]).
pub(crate) fn reports_a_failure(answer: &str) -> bool {
    stream(answer).is_ok_and(|documents| documents.iter().any(|document| !reported(document).is_empty()))
}

/// Whether an expectation of `pointer` is at the failure's own `field`, of [`FAILURES`], or below it: a replay's
/// failure is stated by the line of the script its `first_failure` names, as T19 states its failing script. A
/// pointer above the field, or beside it, is at a field a successful answer would hold as well.
fn stated_by(pointer: &str, field: &str) -> bool {
    let mut tokens = pointer.split('/');
    field.split('/').all(|wanted| tokens.next().is_some_and(|token| wanted == "*" || token == wanted))
}

/// The failures a step answers in its output that its scenario says nothing of, each naming the step. A failure is
/// stated only by what the scenario holds of the document it is in, at one of the failure's own fields or below
/// one ([`FAILURES`]): an MCP step answers a document for each line, and what is held of one says nothing of
/// another. A refusal, or a failure reported inside a reply, is as much the corpus's to state as any value it
/// holds of an answer: the conformance stage only notices one because it compares the side with the command
/// line, and a run that gathers the reads compares a step with nothing, so without this a document left by calls
/// that ended in a failure would be described as readily as one a whole step answered.
fn unstated(scenario: &Scenario, side: &Ran) -> Vec<String> {
    let mut failures = Vec::new();
    for (step, output) in side.outputs.iter().enumerate() {
        // An output that is no JSON reports nothing: the expectation that reads it names it in its own words.
        let Ok(documents) = stream(&output.stdout) else { continue };
        for (index, document) in documents.into_iter().enumerate() {
            let held: Vec<&Expect> = scenario.expects.iter().filter(|expect| expect.step == step && expect.output == index).collect();
            let stated = |(at, failure): &(String, &Failure)| {
                held.iter().any(|expect| failure.fields.iter().any(|field| stated_by(&expect.pointer, &format!("{at}{field}"))))
            };
            if !reported(&document).iter().all(stated) {
                failures.push(format!("step {step}: the answer reports a failure the scenario states nothing of: {}", canonical(&document)));
            }
        }
    }
    failures
}

/// A fixture copied from the corpus's folder into a side's.
pub(crate) fn place(fixture: &Fixture, corpus: &Path, folder: &Path) -> Result<(), String> {
    let (from, to) = (corpus.join(&fixture.from), folder.join(&fixture.to));
    if let Some(parent) = to.parent() {
        std::fs::create_dir_all(parent).map_err(|error| format!("cannot make {}: {error}", parent.display()))?;
    }
    let copied = |error: std::io::Error| format!("cannot copy the fixture {} to {}: {error}", from.display(), to.display());
    if fixture.names_container {
        let text = std::fs::read_to_string(&from).map_err(copied)?;
        return std::fs::write(&to, in_folder(&text, folder)).map_err(copied);
    }
    std::fs::copy(&from, &to).map(drop).map_err(copied)
}

/// The failure of one folder rule, if `names`, what the side's folder holds, in order, are not exactly the names it
/// says.
fn held(rule: &Folder, names: Vec<String>) -> Option<String> {
    let mut wanted = rule.holds.clone();
    wanted.sort();
    (names != wanted).then(|| format!("{} holds {}, expected {}", rule.path, listed(&names), listed(&wanted)))
}

/// A list of names as a failure writes it.
fn listed<'a>(names: impl IntoIterator<Item = &'a String>) -> String {
    canonical(&names.into_iter().map(String::as_str).collect())
}

/// The names of what a folder holds that count ([`counted`]).
fn names_in(folder: &Path) -> Result<Vec<String>, String> {
    let named = |entry: std::io::Result<std::fs::DirEntry>| Ok(entry?.file_name().to_string_lossy().into_owned());
    let names = std::fs::read_dir(folder).and_then(|entries| entries.map(named).collect::<std::io::Result<Vec<_>>>());
    names.map(counted).map_err(|error| format!("cannot read {}: {error}", folder.display()))
}

/// `names` in order, without those that start with a dot, which are the side's own working files.
fn counted(mut names: Vec<String>) -> Vec<String> {
    names.retain(|name| !name.starts_with('.'));
    names.sort();
    names
}

/// The files of a folder by name with their bytes: what two folders are compared by. A name that is no
/// file (a folder inside) is a failure, since nothing here compares one.
fn files_in(folder: &Path) -> Result<BTreeMap<String, Vec<u8>>, String> {
    let mut files = BTreeMap::new();
    for name in names_in(folder)? {
        let path = folder.join(&name);
        let bytes = std::fs::read(&path).map_err(|error| format!("{}: {error}", path.display()))?;
        files.insert(name, bytes);
    }
    Ok(files)
}

/// The failures of two folders that hold the same files with the same bytes.
fn identical_folders(actual: &str, reference: &str, ours: &Path, theirs: &Path) -> Vec<String> {
    let (ours, theirs) = match (files_in(ours), files_in(theirs)) {
        (Ok(ours), Ok(theirs)) => (ours, theirs),
        (Err(error), _) | (_, Err(error)) => return vec![error],
    };
    if ours.keys().ne(theirs.keys()) {
        return vec![format!("{actual} holds {}, where {reference} holds {}", listed(ours.keys()), listed(theirs.keys()))];
    }
    let differing: Vec<&String> = ours.iter().filter(|(name, bytes)| theirs.get(*name) != Some(*bytes)).map(|(name, _)| name).collect();
    let mut failures: Vec<String> = differing.iter().take(NAMED).map(|name| format!("{actual}/{name} is not byte-identical to {reference}/{name}")).collect();
    if differing.len() > NAMED {
        failures.push(format!("{} more files in {actual} are not byte-identical to {reference}'s", differing.len() - NAMED));
    }
    failures
}

/// The failure of one expectation, if it does not hold.
fn expected(expect: &Expect, outputs: &[Outcome]) -> Option<String> {
    let at = format!("step {} {}", expect.step, expect.pointer);
    let Some(output) = outputs.get(expect.step) else { return Some(format!("{at}: the step did not run")) };
    let mut documents = match stream(&output.stdout) {
        Ok(documents) => documents,
        Err(error) => return Some(format!("{at}: the step's {error}")),
    };
    let printed = documents.len();
    let Some(document) = documents.get_mut(expect.output) else {
        return Some(format!("{at}: the step printed {printed} documents, none at {}", expect.output));
    };
    let tokens = match crate::pointer::parse(&expect.pointer) {
        Ok(tokens) => tokens,
        Err(refused) => return Some(format!("{at}: {refused}")),
    };
    let Some(found) = crate::pointer::resolve(document, &tokens) else { return Some(format!("{at}: the output has no such value")) };
    let found: &Value = found;
    if let Some(length) = expect.length {
        let held = match found {
            Value::Array(items) => Some(items.len()),
            Value::Object(entries) => Some(entries.len()),
            _ => None,
        };
        return match held {
            Some(held) if held == length => None,
            Some(held) => Some(format!("{at}: holds {held} items, expected {length}")),
            None => Some(format!("{at}: found {}, which holds no items", canonical(found))),
        };
    }
    if let Some(text) = &expect.contains {
        let holds = found.as_str().is_some_and(|found| found.contains(text.as_str()));
        return (!holds).then(|| format!("{at}: found {}, which does not hold the text {}", canonical(found), Value::from(text.as_str())));
    }
    let wanted = match serde_json::to_value(&expect.equals) {
        Ok(wanted) => wanted,
        Err(error) => return Some(format!("{at}: the expected value is not JSON: {error}")),
    };
    if same(found, &wanted) { None } else { Some(format!("{at}: found {}, expected {}", canonical(found), canonical(&wanted))) }
}

/// The failures of one comparison of the sides' output of a step.
fn compared_outputs(compare: &Same, under_test: &Ran, oracle: &Ran) -> Vec<String> {
    let step = compare.step();
    let (Some(ours), Some(theirs)) = (under_test.outputs.get(step), oracle.outputs.get(step)) else {
        return vec![format!("step {step}: the step did not run")];
    };
    match compare {
        Same::Timings { .. } => {
            // The command line prints its benchmark on both outputs, one after the other.
            let text = format!("{}\n{}", theirs.stderr, theirs.stdout);
            let answer = stream(&ours.stdout).map(|documents| documents.first().map(timings::from_json).unwrap_or_default());
            match answer {
                Ok(timed) => timings::failures(&timings::from_text(&text), &timed).into_iter().map(|failure| format!("step {step}: {failure}")).collect(),
                Err(error) => vec![format!("step {step}: the plug-in's {error}")],
            }
        }
        Same::Output { omit, entries, within, .. } => {
            let read = |ran: &Ran, output: &Outcome| {
                stream(&without_folder(&output.stdout, &ran.folder)).map(|mut documents| {
                    documents.iter_mut().for_each(|document| set_aside(document, omit, entries, within));
                    documents
                })
            };
            match (read(under_test, ours), read(oracle, theirs)) {
                (Ok(ours), Ok(theirs)) => {
                    if ours.len() != theirs.len() {
                        return vec![format!("step {step}: the plug-in printed {} documents, the command line {}", ours.len(), theirs.len())];
                    }
                    ours.iter()
                        .zip(&theirs)
                        .enumerate()
                        .filter_map(|(index, (a, b))| difference(a, b).map(|at| format!("step {step} document {index}, {at}")))
                        .collect()
                }
                (Err(error), _) => vec![format!("step {step}: the plug-in's {error}")],
                (_, Err(error)) => vec![format!("step {step}: the command line's {error}")],
            }
        }
    }
}

/// The failures of one comparison of two files the steps wrote: `actual` in the side under test's folder,
/// `reference` in the oracle's.
fn compared(compare: &Compare, under_test: &Ran, oracle: &Ran) -> Vec<String> {
    let [name_ours, name_theirs] = compare.files();
    let (ours, theirs) = (under_test.folder.join(name_ours), oracle.folder.join(name_theirs));
    match compare {
        Compare::Identical { actual, reference } if ours.is_dir() && theirs.is_dir() => identical_folders(actual, reference, &ours, &theirs),
        Compare::Identical { actual, reference } => match (std::fs::read(&ours), std::fs::read(&theirs)) {
            (Ok(ours), Ok(theirs)) if ours == theirs => Vec::new(),
            (Ok(_), Ok(_)) => vec![format!("{actual} is not byte-identical to {reference}")],
            (Err(error), _) => vec![format!("{actual}: {error}")],
            (_, Err(error)) => vec![format!("{reference}: {error}")],
        },
        Compare::Frames { actual, reference, actual_frame, reference_frame, exact } => match (Clip::open(&ours), Clip::open(&theirs)) {
            (Ok(ours), Ok(theirs)) => {
                let closeness = if *exact { Closeness::Exact } else { Closeness::D12 };
                conform(&ours, &theirs, *actual_frame, *reference_frame, closeness).into_iter().map(|f| format!("{actual} against {reference}: {f}")).collect()
            }
            (Err(error), _) | (_, Err(error)) => vec![error],
        },
        Compare::Pixels { actual, reference, tolerance, allowed_fraction, cap } => {
            pixels(&ours, &theirs, *tolerance, *allowed_fraction, cap.unwrap_or(*tolerance))
                .into_iter()
                .map(|f| format!("{actual} against {reference}: {f}"))
                .collect()
        }
        Compare::Json { actual, reference } => {
            let read = |path: &Path, folder: &Path| -> Result<Value, String> {
                let text = std::fs::read_to_string(path).map_err(|error| format!("{}: {error}", path.display()))?;
                serde_json::from_str(&without_folder(&text, folder)).map_err(|error| format!("{}: not JSON: {error}", path.display()))
            };
            match (read(&ours, &under_test.folder), read(&theirs, &oracle.folder)) {
                (Ok(ours), Ok(theirs)) => difference(&ours, &theirs).map(|at| format!("{actual} against {reference}: {at}")).into_iter().collect(),
                (Err(error), _) | (_, Err(error)) => vec![error],
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::corpus::{Corpus, Step};
    use crate::testing::png_bytes;
    use std::cell::RefCell;

    /// A side that prints canned output and writes canned files: the comparison is tested on its own.
    struct Fake {
        stdout: String,
        stderr: String,
        files: Vec<(&'static str, Vec<u8>)>,
        fail: bool,
        calls: RefCell<Vec<Vec<String>>>,
        folders: RefCell<Vec<PathBuf>>,
    }

    impl Fake {
        fn new(stdout: &str) -> Fake {
            Fake {
                stdout: stdout.to_string(),
                stderr: String::new(),
                files: Vec::new(),
                fail: false,
                calls: RefCell::new(Vec::new()),
                folders: RefCell::new(Vec::new()),
            }
        }
    }

    impl Side for Fake {
        fn run(&self, folder: &Path, step: &Step) -> Result<Outcome, String> {
            self.calls.borrow_mut().push(step.args.clone());
            self.folders.borrow_mut().push(folder.to_path_buf());
            for (name, bytes) in &self.files {
                // A file that is text names the folder it was written in where it says <HERE>, as a side's own does.
                let bytes = match std::str::from_utf8(bytes) {
                    Ok(text) => text.replace("<HERE>", &folder.display().to_string()).into_bytes(),
                    Err(_) => bytes.clone(),
                };
                let file = folder.join(name);
                if let Some(parent) = file.parent() {
                    std::fs::create_dir_all(parent).map_err(|error| error.to_string())?;
                }
                std::fs::write(file, bytes).map_err(|error| error.to_string())?;
            }
            // The folder the step ran in is what a side's own output spells paths with.
            let stdout = self.stdout.replace("<HERE>", &folder.display().to_string());
            Ok(Outcome {
                success: !self.fail,
                ended: "exit status: 1".to_string(),
                stdout,
                stderr: if self.fail { "boom\n".to_string() } else { self.stderr.clone() },
            })
        }
    }

    /// The scenario `body` finishes: one step that runs on `sides`, with a call for the plug-in.
    fn scenario(sides: &str, body: &str) -> Scenario {
        Corpus::parse(&scenario_text(sides, body)).expect("parses").scenarios.remove(0)
    }

    fn scenario_text(sides: &str, body: &str) -> String {
        format!(
            "[[scenario]]\nid = \"T5\"\ntitle = \"x\"\nsides = \"{sides}\"\n[[scenario.step]]\n{}{body}",
            match sides {
                "oracle" => "args = [\"get\", \"--json\"]\n",
                "plugin" => "[[scenario.step.call]]\nkind = \"mcp\"\n",
                _ => "args = [\"get\", \"--json\"]\n[[scenario.step.call]]\nkind = \"mcp\"\n",
            }
        )
    }

    fn both(oracle: &Fake, plugin: &Fake, scenario: &Scenario) -> Vec<String> {
        run(&Sides { oracle, plugin }, scenario, Path::new("/nowhere"))
    }

    fn alone(oracle: &Fake, scenario: &Scenario) -> Vec<String> {
        both(oracle, &Fake::new(""), scenario)
    }

    const EXPECT_90: &str = "[[scenario.expect]]\nstep = 0\npointer = \"/evaluated\"\nequals = 90\n";

    #[test]
    fn an_expected_value_the_oracle_prints_passes_whatever_number_form_it_uses() {
        let oracle = Fake::new("{\"evaluated\":90.0}");
        assert_eq!(alone(&oracle, &scenario("oracle", EXPECT_90)), Vec::<String>::new());
        assert_eq!(oracle.calls.borrow().as_slice(), [vec!["get".to_string(), "--json".to_string()]]);
    }

    #[test]
    fn a_wrong_expected_value_fails_and_says_what_was_found() {
        let failures = alone(&Fake::new("{\"evaluated\":91.0}"), &scenario("oracle", EXPECT_90));
        assert_eq!(failures, ["oracle: step 0 /evaluated: found 91, expected 90"]);
        assert!(alone(&Fake::new("{}"), &scenario("oracle", EXPECT_90)).iter().any(|f| f.contains("no such value")));
        assert!(alone(&Fake::new("not json"), &scenario("oracle", EXPECT_90)).iter().any(|f| f.contains("not JSON")));
    }

    #[test]
    fn an_expectation_reads_the_document_it_names_and_counts_items() {
        let replies = Fake::new("{\"a\":1}\n{\"tools\":[1,2,3],\"n\":{\"x\":1}}");
        let body = |output: usize, pointer: &str, check: &str| format!("[[scenario.expect]]\nstep = 0\noutput = {output}\npointer = \"{pointer}\"\n{check}\n");
        assert!(alone(&replies, &scenario("oracle", &body(1, "/tools", "length = 3"))).is_empty());
        assert!(alone(&replies, &scenario("oracle", &body(1, "/n", "length = 1"))).is_empty());
        assert_eq!(alone(&replies, &scenario("oracle", &body(1, "/tools", "length = 4"))), ["oracle: step 0 /tools: holds 3 items, expected 4"]);
        assert!(alone(&replies, &scenario("oracle", &body(1, "/n/x", "length = 1"))).iter().any(|f| f.contains("holds no items")));
        assert!(alone(&replies, &scenario("oracle", &body(2, "/a", "equals = 1"))).iter().any(|f| f.contains("printed 2 documents, none at 2")));
        assert!(alone(&replies, &scenario("oracle", &body(0, "/a", "equals = 1"))).is_empty());
    }

    #[test]
    fn a_text_is_looked_for_in_a_string_and_in_no_other_value() {
        let printed = Fake::new("{\"error\":\"left out: a, b. More\",\"n\":[\"left out\"]}");
        let held = |pointer: &str, text: &str| {
            alone(&printed, &scenario("oracle", &format!("[[scenario.expect]]\nstep = 0\npointer = \"{pointer}\"\ncontains = \"{text}\"\n")))
        };
        assert_eq!(held("/error", "left out: a, b. "), Vec::<String>::new());
        let missed = "oracle: step 0 /error: found \"left out: a, b. More\", which does not hold the text \"left out: a. \"";
        assert_eq!(held("/error", "left out: a. "), [missed]);
        assert_eq!(held("/n", "left out"), ["oracle: step 0 /n: found [\"left out\"], which does not hold the text \"left out\""]);
    }

    #[test]
    fn a_failing_step_ends_its_side_with_the_sides_own_message_and_the_other_still_runs() {
        let mut oracle = Fake::new("");
        oracle.fail = true;
        let plugin = Fake::new("{\"evaluated\":91}");
        let failures = both(&oracle, &plugin, &scenario("both", EXPECT_90));
        assert!(failures.iter().any(|f| f.starts_with("oracle: step 0 (`get --json`) ended with exit status: 1: boom")), "{failures:?}");
        assert!(failures.iter().any(|f| f == "plug-in: step 0 /evaluated: found 91, expected 90"), "{failures:?}");
        assert_eq!(failures.len(), 2, "{failures:?}");
    }

    #[test]
    fn a_step_the_corpus_says_fails_must_fail_on_the_command_line_and_still_has_its_output_read() {
        let with_fails = scenario_text("both", EXPECT_90).replace("args = [\"get\", \"--json\"]\n", "args = [\"get\", \"--json\"]\nfails = true\n");
        let failing = Corpus::parse(&with_fails).expect("parses").scenarios.remove(0);
        let mut oracle = Fake::new("{\"evaluated\":90}");
        oracle.fail = true;
        // The command line ends with a failure and prints its answer; the plug-in has no status to fail with.
        assert_eq!(both(&oracle, &Fake::new("{\"evaluated\":90}"), &failing), Vec::<String>::new());
        let ended_well = both(&Fake::new("{\"evaluated\":90}"), &Fake::new("{\"evaluated\":90}"), &failing);
        assert_eq!(ended_well, ["oracle: step 0 (`get --json`) ended well, where the scenario says it fails"]);
        // Without `fails` the same failure ends the step as any other.
        assert!(
            both(&oracle, &Fake::new("{\"evaluated\":90}"), &scenario("both", EXPECT_90))
                .iter()
                .any(|f| f.starts_with("oracle: step 0 (`get --json`) ended with"))
        );
    }

    #[test]
    fn every_expectation_holds_on_each_side_and_a_failure_names_its_side() {
        let (good, bad) = (Fake::new("{\"evaluated\":90}"), Fake::new("{\"evaluated\":89}"));
        assert!(both(&good, &good, &scenario("both", EXPECT_90)).is_empty());
        assert_eq!(both(&good, &bad, &scenario("both", EXPECT_90)), ["plug-in: step 0 /evaluated: found 89, expected 90"]);
        assert_eq!(both(&bad, &good, &scenario("both", EXPECT_90)), ["oracle: step 0 /evaluated: found 89, expected 90"]);
        // A scenario of one side leaves the other alone entirely.
        let plugin = Fake::new("{\"evaluated\":90}");
        assert!(both(&Fake::new("garbage"), &plugin, &scenario("plugin", EXPECT_90)).is_empty());
        assert!(plugin.calls.borrow().len() == 1);
    }

    /// A step that answers a failure its scenario says nothing of fails the side that answered it, naming the step,
    /// for each row of [`FAILURES`]: the row's failure is stated at each of its own fields, or below one, at any
    /// index a field spells with `*`, and never by an expectation of a field a successful answer would hold as
    /// well — the answer whole, or a field beside the failure's own. Nothing else reads these: the conformance
    /// stage only notices one because it compares the side with the command line, and a run that gathers the reads
    /// compares nothing. A refusal stated at another step vouches for that step alone, and an answer that only
    /// looks like a failure passes unstated.
    #[test]
    fn a_failure_the_scenario_states_nothing_of_fails_the_side_that_answered_it() {
        let plugin = |stdout: &str, states: &str| both(&Fake::new(""), &Fake::new(stdout), &scenario("plugin", states));
        let expect = |(pointer, holds): (&str, &str)| format!("[[scenario.expect]]\nstep = 0\npointer = \"{pointer}\"\n{holds}\n");
        let refusal = "{\"error\":\"no such command\",\"kind\":\"InvalidParams\"}";
        // A tool that refused a call and then could not checkpoint answers its sentence and the warning beside it,
        // which the framing appends to the refusal's own text: a refusal's texts are at any index, not just one.
        let refused_tool = "{\"jsonrpc\":\"2.0\",\"id\":1,\"result\":{\"content\":[{\"type\":\"text\",\"text\":\"no\"},\
            {\"type\":\"text\",\"text\":\"Warning: Permission denied.\"}],\"isError\":true}}";
        // For each row: what the writer answers, what states it at each of its own fields, and what a success
        // holds too — a field the answer holds however it ended, which states nothing of the failure.
        let rows: [(&str, &[(&str, &str)], &[(&str, &str)]); 4] = [
            (refusal, &[("/kind", "equals = \"InvalidParams\""), ("/error", "equals = \"no such command\"")], &[("", "length = 2")]),
            (
                refused_tool,
                &[
                    ("/result/isError", "equals = true"),
                    ("/result/content/0/text", "equals = \"no\""),
                    ("/result/content/1/text", "equals = \"Warning: Permission denied.\""),
                ],
                &[("/result/content/0/type", "equals = \"text\""), ("/result", "length = 2"), ("", "length = 3")],
            ),
            (
                "{\"jsonrpc\":\"2.0\",\"id\":1,\"error\":{\"code\":-32601,\"message\":\"no such method\"}}",
                &[("/error/code", "equals = -32601"), ("/error/message", "equals = \"no such method\"")],
                &[("/id", "equals = 1"), ("/jsonrpc", "equals = \"2.0\""), ("", "length = 3")],
            ),
            (
                "{\"ok\":false,\"panicked\":false,\"steps\":[{\"line\":3}],\"first_failure\":{\"line\":3},\"skipped\":0}",
                &[("/ok", "equals = false"), ("/first_failure/line", "equals = 3")],
                &[("/skipped", "equals = 0"), ("/panicked", "equals = false"), ("/steps", "length = 1"), ("", "length = 5")],
            ),
        ];
        for (row, (answered, own, success)) in rows.into_iter().enumerate() {
            let document: Value = serde_json::from_str(answered).unwrap();
            let read: Vec<_> = reported(&document).into_iter().map(|(at, failure)| (at, failure.fields)).collect();
            assert_eq!(read, [(String::new(), FAILURES[row].fields)], "{answered} is the row's failure alone, the whole answer");
            let said = format!("plug-in: step 0: the answer reports a failure the scenario states nothing of: {document}");
            assert_eq!(plugin(answered, ""), [said.as_str()], "{answered} answered where nothing states it");
            for field in own {
                assert!(plugin(answered, &expect(*field)).is_empty(), "{answered} stated at its own field {}", field.0);
            }
            for field in success {
                assert_eq!(plugin(answered, &expect(*field)), [said.as_str()], "{answered}: a success holds `{}` as well", field.0);
            }
        }
        // A refusal the scenario states at another step says nothing of this one.
        let second =
            "[[scenario.step]]\n[[scenario.step.call]]\nkind = \"mcp\"\n[[scenario.expect]]\nstep = 1\npointer = \"/kind\"\nequals = \"InvalidParams\"\n";
        let two_steps = Corpus::parse(&format!("{}{second}", scenario_text("plugin", ""))).expect("parses").scenarios.remove(0);
        let apart = both(&Fake::new(""), &Fake::new(refusal), &two_steps);
        assert_eq!(
            apart,
            ["plug-in: step 0: the answer reports a failure the scenario states nothing of: {\"error\":\"no such command\",\"kind\":\"InvalidParams\"}"]
        );
        // An answer that only looks like a failure is an answer.
        for answered in [
            "{\"ok\":true}",
            "{\"kind\":\"Solid\"}",
            "{\"error\":\"no such command\"}",
            "{\"error\":{\"code\":5}}",
            "{\"jsonrpc\":\"2.0\",\"id\":1,\"result\":{\"isError\":false}}",
        ] {
            assert!(plugin(answered, "").is_empty(), "{answered} answers no failure");
        }
    }

    /// A document that is a list, as an MCP batch line answers, is judged member by member: each member's failure is
    /// stated only at its own fields with the member's index in front, so what the scenario holds of one member says
    /// nothing of another's failure.
    #[test]
    fn a_batch_is_judged_member_by_member() {
        let reply = |id: u8, refused: bool| {
            format!("{{\"jsonrpc\":\"2.0\",\"id\":{id},\"result\":{{\"content\":[{{\"type\":\"text\",\"text\":\"x\"}}],\"isError\":{refused}}}}}")
        };
        let batch = format!("[{},{}]", reply(1, false), reply(2, true));
        let plugin = |states: &str| both(&Fake::new(""), &Fake::new(&batch), &scenario("plugin", states));
        let said = format!("plug-in: step 0: the answer reports a failure the scenario states nothing of: {}", serde_json::from_str::<Value>(&batch).unwrap());
        let at = |pointer: &str, equals: &str| format!("[[scenario.expect]]\nstep = 0\npointer = \"{pointer}\"\nequals = {equals}\n");
        assert_eq!(plugin(""), [said.as_str()], "the second member's refusal, stated nowhere");
        assert!(plugin(&at("/1/result/isError", "true")).is_empty(), "stated at the member's own field");
        assert_eq!(plugin(&at("/0/result/isError", "false")), [said.as_str()], "what is held of the first member says nothing of the second");
    }

    /// A failure is stated only by what its scenario holds of the answer it is in: an expectation of one document of
    /// a step that answers several, as an MCP step answers one for each line, says nothing of a failure another
    /// document reports.
    #[test]
    fn a_failure_is_stated_only_by_what_its_scenario_holds_of_the_answer_it_is_in() {
        let refused =
            |id: u8| format!("{{\"jsonrpc\":\"2.0\",\"id\":{id},\"result\":{{\"content\":[{{\"type\":\"text\",\"text\":\"no\"}}],\"isError\":true}}}}");
        let lines = format!("{}\n{}", refused(1), refused(2));
        let plugin = |states: &str| both(&Fake::new(""), &Fake::new(&lines), &scenario("plugin", states));
        let second = "[[scenario.expect]]\nstep = 0\noutput = 1\npointer = \"/result/isError\"\nequals = true\n";
        let first_text = "[[scenario.expect]]\nstep = 0\npointer = \"/result/content/0/text\"\nequals = \"no\"\n";
        let first = serde_json::from_str::<Value>(&refused(1)).unwrap();
        let said = format!("plug-in: step 0: the answer reports a failure the scenario states nothing of: {first}");
        assert_eq!(plugin(second), [said.as_str()], "what the second reply is held to says nothing of the first");
        assert!(plugin(&format!("{first_text}{second}")).is_empty(), "each reply stated, the first by the text that says why");
    }

    #[test]
    fn the_sides_outputs_are_one_document_apart_from_what_the_scenario_sets_aside() {
        let oracle = Fake::new("{\"a\":1.0,\"mode\":\"cli\",\"dir\":\"<HERE>/x\"}\n{\"b\":[2]}");
        let plugin = Fake::new("{\"a\":1,\"engine\":\"effectcraft\",\"dir\":\"<HERE>/x\"}\n{\"b\":[2]}");
        let aside = "[[scenario.same]]\nkind = \"output\"\nstep = 0\nomit = [\"/engine\", \"/mode\"]\n";
        assert_eq!(both(&oracle, &plugin, &scenario("both", aside)), Vec::<String>::new(), "folders differ by side and are one marker");
        // Without the set-aside the two differ, and the failure says where.
        let found = both(&oracle, &plugin, &scenario("both", "[[scenario.same]]\nkind = \"output\"\nstep = 0\n"));
        assert_eq!(found, ["step 0 document 0, the document: only the actual has `engine`"]);
        let other = Fake::new("{\"a\":2,\"engine\":\"effectcraft\",\"dir\":\"<HERE>/x\"}\n{\"b\":[2]}");
        assert_eq!(both(&oracle, &other, &scenario("both", aside)), ["step 0 document 0, /a: 2 against 1"]);
        let fewer = Fake::new("{\"a\":1}");
        assert!(both(&oracle, &fewer, &scenario("both", aside)).iter().any(|f| f.contains("printed 1 documents, the command line 2")));
        assert!(both(&oracle, &Fake::new("nope"), &scenario("both", aside)).iter().any(|f| f.contains("the plug-in's the output is not JSON")));
        let entries =
            "[[scenario.same]]\nkind = \"output\"\nstep = 0\n[[scenario.same.entries]]\npointer = \"/list\"\nkey = \"id\"\nprefix = \"h.\"\nomit = [\"/on\"]\n";
        let a = Fake::new("{\"list\":[{\"id\":\"h.x\",\"on\":true,\"label\":\"X\"},{\"id\":\"c\",\"on\":true}]}");
        let b = Fake::new("{\"list\":[{\"id\":\"h.x\",\"on\":false,\"label\":\"X\"},{\"id\":\"c\",\"on\":true}]}");
        assert!(both(&a, &b, &scenario("both", entries)).is_empty());
        // The rest of a named entry is still compared, and an entry the rule does not name is compared whole.
        let relabelled = Fake::new("{\"list\":[{\"id\":\"h.x\",\"on\":false,\"label\":\"Y\"},{\"id\":\"c\",\"on\":true}]}");
        assert_eq!(both(&a, &relabelled, &scenario("both", entries)), ["step 0 document 0, /list/0/label: \"Y\" against \"X\""]);
        let other = Fake::new("{\"list\":[{\"id\":\"h.x\",\"on\":false,\"label\":\"X\"},{\"id\":\"c\",\"on\":false}]}");
        assert_eq!(both(&a, &other, &scenario("both", entries)), ["step 0 document 0, /list/1/on: false against true"]);
    }

    #[test]
    fn timings_are_the_same_rows_whatever_the_numbers() {
        let mut oracle = Fake::new("");
        oracle.stderr = "bench (no cache): 2 runs\n  Title process 1.0 ms\n    fx ec.blur 0.3 ms\n".to_string();
        let same = "[[scenario.same]]\nkind = \"timings\"\nstep = 0\n";
        let good = Fake::new("{\"runs\":2,\"frame\":{\"layers\":[{\"layer\":\"Title\",\"depth\":0,\"effects\":[{\"id\":\"ec.blur\"}]}]}}");
        assert!(both(&oracle, &good, &scenario("both", same)).is_empty());
        let wrong = Fake::new("{\"runs\":2,\"frame\":{\"layers\":[{\"layer\":\"Title\",\"depth\":0,\"effects\":[]}]}}");
        assert!(both(&oracle, &wrong, &scenario("both", same)).iter().any(|f| f.starts_with("step 0: the layers and effects timed differ")));
        assert!(both(&oracle, &Fake::new("nope"), &scenario("both", same)).iter().any(|f| f.contains("the plug-in's the output is not JSON")));
    }

    #[test]
    fn byte_identical_files_pass_and_a_difference_fails() {
        let compare = "[[scenario.compare]]\nkind = \"identical\"\nactual = \"a\"\nreference = \"b\"\n";
        let mut oracle = Fake::new("");
        oracle.files = vec![("a", vec![1, 2]), ("b", vec![1, 2])];
        assert!(alone(&oracle, &scenario("oracle", compare)).is_empty());
        oracle.files = vec![("a", vec![1, 2]), ("b", vec![1, 3])];
        assert_eq!(alone(&oracle, &scenario("oracle", compare)), ["a is not byte-identical to b"]);
        oracle.files = vec![("a", vec![1])];
        assert!(alone(&oracle, &scenario("oracle", compare)).iter().any(|f| f.starts_with("b: ")));
    }

    #[test]
    fn a_comparison_reads_the_actual_file_from_the_plug_ins_folder_and_the_reference_from_the_oracles() {
        let compare = "[[scenario.compare]]\nkind = \"identical\"\nactual = \"out\"\nreference = \"out\"\n";
        let (mut oracle, mut plugin) = (Fake::new(""), Fake::new(""));
        oracle.files = vec![("out", vec![1])];
        plugin.files = vec![("out", vec![1])];
        assert!(both(&oracle, &plugin, &scenario("both", compare)).is_empty());
        plugin.files = vec![("out", vec![2])];
        assert_eq!(both(&oracle, &plugin, &scenario("both", compare)), ["out is not byte-identical to out"]);
    }

    /// A scenario that runs on the plug-in alone compares the files it wrote with each other, as one that
    /// runs on the oracle alone does, and a scenario of both sides compares nothing once a side has failed.
    #[test]
    fn a_scenario_of_one_side_compares_that_sides_files_and_one_of_both_needs_both() {
        let compare = "[[scenario.compare]]\nkind = \"identical\"\nactual = \"a\"\nreference = \"b\"\n";
        let mut plugin = Fake::new("");
        plugin.files = vec![("a", vec![1]), ("b", vec![2])];
        assert_eq!(both(&Fake::new(""), &plugin, &scenario("plugin", compare)), ["a is not byte-identical to b"]);
        plugin.files = vec![("a", vec![1]), ("b", vec![1])];
        assert!(both(&Fake::new(""), &plugin, &scenario("plugin", compare)).is_empty());
        // The oracle's own two files differ, which only a comparison of the oracle with itself would see.
        let mut oracle = Fake::new("");
        oracle.files = vec![("a", vec![1]), ("b", vec![2])];
        let mut failing = Fake::new("");
        failing.fail = true;
        let failures = both(&oracle, &failing, &scenario("both", compare));
        assert!(matches!(failures.as_slice(), [only] if only.starts_with("plug-in: step 0")), "{failures:?}");
    }

    #[test]
    fn every_scenario_runs_in_a_folder_of_its_own_that_is_gone_afterwards_whether_it_passed_or_failed() {
        let compare = "[[scenario.compare]]\nkind = \"identical\"\nactual = \"a\"\nreference = \"b\"\n";
        let mut oracle = Fake::new("");
        oracle.files = vec![("a", vec![1]), ("b", vec![2])];
        assert!(!alone(&oracle, &scenario("oracle", compare)).is_empty());
        oracle.files = vec![("a", vec![1]), ("b", vec![1])];
        assert!(alone(&oracle, &scenario("oracle", compare)).is_empty());
        let folders = oracle.folders.borrow();
        assert!(matches!(folders.as_slice(), [first, second] if first != second && !first.exists() && !second.exists()), "{folders:?}");
    }

    #[test]
    fn each_side_runs_in_a_folder_of_its_own_with_the_scenarios_fixtures_in_it() {
        let corpus = tempfile::tempdir().expect("scratch");
        std::fs::write(corpus.path().join("seed.txt"), "seed").expect("written");
        let body = "[[scenario.fixture]]\nfrom = \"seed.txt\"\nto = \"deep/seed.txt\"\n";
        let (oracle, plugin) = (Fake::new(""), Fake::new(""));
        let scenario = scenario("both", body);
        let sides = Sides { oracle: &oracle, plugin: &plugin };
        assert!(run(&sides, &scenario, corpus.path()).is_empty());
        let (a, b) = (oracle.folders.borrow()[0].clone(), plugin.folders.borrow()[0].clone());
        assert!(a != b && a.ends_with("oracle") && b.ends_with("plug-in"), "{a:?} {b:?}");
        // The copy is made before the first step: a missing fixture is a failure of the side that needed it.
        let missing = run(&sides, &scenario, &corpus.path().join("absent"));
        assert!(missing.iter().any(|f| f.starts_with("oracle: cannot copy the fixture") && f.contains("seed.txt")), "{missing:?}");
        assert!(missing.iter().any(|f| f.starts_with("plug-in: cannot copy the fixture")), "{missing:?}");
    }

    #[test]
    fn a_frames_comparison_names_the_files_and_the_frame() {
        let compare = "[[scenario.compare]]\nkind = \"frames\"\nactual = \"a.png\"\nreference = \"b.png\"\n";
        let png = |shade: u8| png_bytes(16, 16, |_, _| [shade; 3]);
        let mut oracle = Fake::new("");
        oracle.files = vec![("a.png", png(100)), ("b.png", png(100))];
        assert!(alone(&oracle, &scenario("oracle", compare)).is_empty());
        oracle.files = vec![("a.png", png(100)), ("b.png", png(160))];
        let failures = alone(&oracle, &scenario("oracle", compare));
        assert!(failures.iter().any(|f| f.starts_with("a.png against b.png: frame 0 is ") && f.contains("below the 40 dB")), "{failures:?}");
    }

    #[test]
    fn a_frames_comparison_that_is_exact_holds_every_pixel_where_d12_allows_a_level() {
        let compare = |extra: &str| format!("[[scenario.compare]]\nkind = \"frames\"\nactual = \"a.png\"\nreference = \"b.png\"\n{extra}");
        let png = |shade: u8| png_bytes(16, 16, |_, _| [shade; 3]);
        let mut oracle = Fake::new("");
        oracle.files = vec![("a.png", png(101)), ("b.png", png(100))];
        assert!(alone(&oracle, &scenario("oracle", &compare(""))).is_empty(), "one level is far above 40 dB");
        let failures = alone(&oracle, &scenario("oracle", &compare("exact = true")));
        assert_eq!(failures, ["a.png against b.png: frame 0 is not the reference's frame 0, pixel for pixel"]);
        oracle.files = vec![("a.png", png(100)), ("b.png", png(100))];
        assert!(alone(&oracle, &scenario("oracle", &compare("exact = true"))).is_empty());
    }

    #[test]
    fn a_pixels_comparison_holds_the_files_to_its_tolerance() {
        let compare = |extra: &str| format!("[[scenario.compare]]\nkind = \"pixels\"\nactual = \"a.png\"\nreference = \"b.png\"\n{extra}");
        let png = |shade: u8| png_bytes(8, 8, |_, _| [shade; 3]);
        let mut oracle = Fake::new("");
        oracle.files = vec![("a.png", png(101)), ("b.png", png(100))];
        assert!(alone(&oracle, &scenario("oracle", &compare("tolerance = 1"))).is_empty());
        let failures = alone(&oracle, &scenario("oracle", &compare("")));
        assert!(failures.iter().any(|f| f.starts_with("a.png against b.png: 64 of 64 pixels are more than 0 levels")), "{failures:?}");
        // One pixel in 64 is four levels out: the fraction allows it and `cap` says how far, which is the
        // tolerance when the comparison names none.
        oracle.files = vec![("a.png", png_bytes(8, 8, |x, y| if (x, y) == (0, 0) { [104; 3] } else { [100; 3] })), ("b.png", png(100))];
        let held = |extra: &str| alone(&oracle, &scenario("oracle", &compare(extra)));
        assert!(held("tolerance = 1\nallowed_fraction = 0.02\ncap = 4").is_empty());
        assert!(held("tolerance = 1\nallowed_fraction = 0.02\ncap = 3").iter().any(|f| f.contains("4 levels from the reference's, past the 3 allowed")));
        assert!(held("tolerance = 1\nallowed_fraction = 0.02").iter().any(|f| f.contains("past the 1 allowed")));
        assert!(held("tolerance = 1\nallowed_fraction = 0.01\ncap = 4").iter().any(|f| f.contains("1 of 64 pixels")));
    }

    #[test]
    fn a_json_comparison_reads_each_file_as_its_sides_folder_spells_it() {
        let compare = "[[scenario.compare]]\nkind = \"json\"\nactual = \"p.json\"\nreference = \"p.json\"\n";
        let mut oracle = Fake::new("");
        oracle.files = vec![("p.json", br#"{"n": 1.0}"#.to_vec())];
        assert!(alone(&oracle, &scenario("oracle", compare)).is_empty());
        let (mut a, mut b) = (Fake::new(""), Fake::new(""));
        a.files = vec![("p.json", br#"{"n": [1], "t": "x"}"#.to_vec())];
        b.files = vec![("p.json", br#"{"n": [2], "t": "x"}"#.to_vec())];
        assert_eq!(both(&b, &a, &scenario("both", compare)), ["p.json against p.json: /n/0: 1 against 2"]);
        // Each file spells its own side's folder, which the comparison reads as one marker.
        (a.files, b.files) = (vec![("p.json", br#"{"at": "<HERE>/p.json"}"#.to_vec())], vec![("p.json", br#"{"at": "<HERE>/p.json"}"#.to_vec())]);
        assert!(both(&b, &a, &scenario("both", compare)).is_empty());
        b.files = vec![("p.json", b"not json".to_vec())];
        assert!(both(&b, &a, &scenario("both", compare)).iter().any(|f| f.contains("not JSON")));
    }

    #[test]
    fn a_fixture_that_names_the_container_has_its_sides_folder_written_in_and_any_other_is_copied_as_it_is() {
        let (corpus, side) = (tempfile::tempdir().expect("scratch"), tempfile::tempdir().expect("scratch"));
        let text = "{\"at\": \"<container>/sam.png\"}";
        std::fs::write(corpus.path().join("a.json"), text).expect("written");
        let fixture = |names_container: bool, to: &str| Fixture { from: "a.json".to_string(), to: to.to_string(), names_container };
        place(&fixture(true, "named.json"), corpus.path(), side.path()).expect("placed");
        place(&fixture(false, "plain.json"), corpus.path(), side.path()).expect("placed");
        let read = |name: &str| std::fs::read_to_string(side.path().join(name)).expect("read");
        assert_eq!(read("named.json"), format!("{{\"at\": \"{}/sam.png\"}}", side.path().display()));
        assert_eq!(read("plain.json"), text);
        assert!(place(&fixture(true, "x"), &corpus.path().join("absent"), side.path()).is_err_and(|error| error.contains("cannot copy the fixture")));
    }

    /// Every folder rule of the table `folder` of `runner-rules.toml` holds or fails as it says.
    #[test]
    fn every_folder_rule_is_held_as_the_table_says() {
        #[derive(serde::Deserialize)]
        #[serde(deny_unknown_fields)]
        struct Case {
            names: Vec<String>,
            rule: Folder,
            fails: Option<String>,
        }
        for case in crate::testing::runner_rules::<Case>("folder") {
            assert_eq!(held(&case.rule, counted(case.names)), case.fails);
        }
    }

    const FOLDER: &str = "[[scenario.folder]]\npath = \".\"\nholds = [\"b\", \"a\"]\n";

    #[test]
    fn a_folder_holds_exactly_the_names_a_scenario_says_on_every_side_that_ran_and_ignores_the_sides_own_dot_files() {
        let mut oracle = Fake::new("");
        oracle.files = vec![("a", vec![1]), ("b", vec![2]), (".config/x", vec![3])];
        assert!(alone(&oracle, &scenario("oracle", FOLDER)).is_empty(), "the order of the names is no matter, and a dot name is not counted");
        oracle.files = vec![("a", vec![1])];
        assert_eq!(alone(&oracle, &scenario("oracle", FOLDER)), ["oracle: . holds [\"a\"], expected [\"a\",\"b\"]"]);
        oracle.files = vec![("a", vec![1]), ("b", vec![2]), ("c", vec![3])];
        assert_eq!(alone(&oracle, &scenario("oracle", FOLDER)), ["oracle: . holds [\"a\",\"b\",\"c\"], expected [\"a\",\"b\"]"]);
        // A rule that holds nothing is a folder with no output in it, the cancelled export's.
        let nothing = "[[scenario.folder]]\npath = \".\"\nholds = []\n";
        oracle.files = vec![("a", vec![1])];
        assert!(alone(&oracle, &scenario("oracle", nothing)).iter().any(|f| f.contains("holds [\"a\"], expected []")));
        oracle.files = Vec::new();
        assert!(alone(&oracle, &scenario("oracle", nothing)).is_empty());
        // Each side that ran is held to it, the plug-in alone as well as the oracle.
        let (good, mut bad) = (Fake::new(""), Fake::new(""));
        bad.files = vec![("a", vec![1])];
        assert_eq!(both(&good, &bad, &scenario("both", nothing)), ["plug-in: . holds [\"a\"], expected []"]);
        assert_eq!(both(&bad, &good, &scenario("both", nothing)), ["oracle: . holds [\"a\"], expected []"]);
        assert_eq!(both(&Fake::new("garbage"), &bad, &scenario("plugin", nothing)), ["plug-in: . holds [\"a\"], expected []"]);
    }

    #[test]
    fn a_folder_that_is_not_there_fails_where_an_empty_one_passes() {
        let missing = "[[scenario.folder]]\npath = \"out\"\nholds = []\n";
        let failures = alone(&Fake::new(""), &scenario("oracle", missing));
        assert!(failures.iter().any(|f| f.starts_with("oracle: out: cannot read ")), "{failures:?}");
        let mut oracle = Fake::new("");
        oracle.files = vec![("out/a", vec![1]), ("out/.hidden", vec![2])];
        assert_eq!(alone(&oracle, &scenario("oracle", missing)), ["oracle: out holds [\"a\"], expected []"]);
    }

    #[test]
    fn two_folders_are_identical_when_they_hold_the_same_files_with_the_same_bytes() {
        let compare = "[[scenario.compare]]\nkind = \"identical\"\nactual = \"seq\"\nreference = \"seq\"\n";
        let (mut a, mut b) = (Fake::new(""), Fake::new(""));
        a.files = vec![("seq/f0", vec![1]), ("seq/f1", vec![2])];
        b.files = vec![("seq/f0", vec![1]), ("seq/f1", vec![2])];
        assert!(both(&b, &a, &scenario("both", compare)).is_empty());
        a.files = vec![("seq/f0", vec![1]), ("seq/f1", vec![9])];
        assert_eq!(both(&b, &a, &scenario("both", compare)), ["seq/f1 is not byte-identical to seq/f1"]);
        a.files = vec![("seq/f0", vec![1])];
        assert_eq!(both(&b, &a, &scenario("both", compare)), ["seq holds [\"f0\"], where seq holds [\"f0\",\"f1\"]"]);
        a.files = vec![("seq/f0", vec![1]), ("seq/f1", vec![2]), ("seq/f2", vec![3])];
        assert_eq!(both(&b, &a, &scenario("both", compare)), ["seq holds [\"f0\",\"f1\",\"f2\"], where seq holds [\"f0\",\"f1\"]"]);
        // The first few differing files are named and the rest counted, as a movie's frames are.
        const NAMES: [&str; 6] = ["seq/f0", "seq/f1", "seq/f2", "seq/f3", "seq/f4", "seq/f5"];
        a.files = NAMES.iter().map(|name| (*name, vec![1])).collect();
        b.files = NAMES.iter().map(|name| (*name, vec![2])).collect();
        let failures = both(&b, &a, &scenario("both", compare));
        assert_eq!(failures.len(), NAMED + 1, "{failures:?}");
        assert_eq!(failures.last().map(String::as_str), Some("3 more files in seq are not byte-identical to seq's"));
        // An empty folder is the same as an empty folder, and a folder is never a file's equal.
        a.files = vec![("seq/.x", vec![1])];
        b.files = vec![("seq/.x", vec![2])];
        assert!(both(&b, &a, &scenario("both", compare)).is_empty(), "the side's own dot files are not output");
        b.files = vec![("seq", vec![1])];
        assert!(!both(&b, &a, &scenario("both", compare)).is_empty());
    }
}
