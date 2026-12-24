//! The `replay` method: EffectCraft's own replay of a JSON-lines repro script, run on the confined
//! session (plan §14).
//!
//! `replay::run` executes each line on the session itself, so a line never passes the checks
//! `Backend::exec` makes. Each is checked instead by the engine's own gate, which the session asks
//! before it runs a command (`Session::command_gate`), set for the length of the replay
//! ([`crate::gate`]): the door that withholds the model downloads and the renders and fills no one has
//! listed (AD11, AD3, AD20), then the confinement (`Confinement::gate`), in the order and the words `exec`
//! answers in, and then the copies a conversion of vector footage reads where the session may not write
//! beside it (AD22). A line is checked as the replay reaches it, on the session the lines before it have
//! made, so a command whose destination only the open project can tell, Save among them, runs as it runs
//! through `exec`; a line the gate refuses is a step that failed, as a command that fails is one: the
//! report names the line and gives the refusal's words, what the lines before it did stays, each its own
//! undo step, and the replay stops there unless the call asks it to go on.
//!
//! So `ok` is the verdict of the script on itself, not word that every line ran: a refusal is an error
//! like any other to a line that expects one and to a script that allows them, and the report is then
//! `ok`, with the refusal's words on the step of a script that allows errors and nowhere for a line that
//! expected them. The script has said so, and nothing refused has run.
//!
//! Before it runs, the script's lines pass the door that hands a command writing beside its source the
//! copy to read (AD22), and a line whose parameters it rewrote is written again in the script the
//! replay runs; a line the door or the confinement would refuse is handed none, so its source is
//! neither read nor copied. What the copies' door refuses, a batch that opens a project and converts
//! what it shows or a copy the disk will not take, is refused before any line runs.
//!
//! A command can succeed and leave a file out, as a conversion does with an image it may not write, and say
//! so in its answer alone. EffectCraft's report holds no command's answer, so the files each line could not
//! write are noted as it asks for them ([`Unwritten`]), and named on its step.

use std::borrow::Cow;
use std::io;
use std::path::PathBuf;
use std::sync::{Arc, Mutex, PoisonError};

use craftbridge_core::{CraftError, Result};
use effectcraft_automation::Backend;
use effectcraft_automation::confine::Confinement;
use effectcraft_engine::{CommandGate, Services, Session, replay};
use serde_json::Value;

use crate::app::Kept;
use crate::imports::{self, StagedInTurn};
use crate::methods::{bool_param, empty_params, object_params, reject_unknown, string_param, withheld};
use crate::open_check;
use crate::services::{StandIn, Writes};
use crate::shape::{Kind, Param, names};

/// The method's name, and the parameter that holds its script.
pub(crate) const METHOD: &str = "replay";
const SCRIPT: &str = "script";

/// What `replay` takes.
pub(crate) const REPLAY: [Param; 2] = [Param::new(SCRIPT, Kind::Str).required(), Param::new("keepGoing", Kind::Bool)];

/// A command a replay of a script could run: its line, counted from one as the report counts them,
/// the command, its parameters, and where they sit in the line's object, `None` for the `start`
/// line's project, whose parameters the replay builds itself.
type Found = (usize, String, Value, Option<&'static str>);

/// `replay`: `{script, keepGoing?}`, answering the report EffectCraft's replay makes — what the command
/// line prints with `--json`. A script whose steps fail is an answer, `ok: false` with the first failure
/// named, as it is the command line's report, and a line the door or the confinement refuses is such a
/// step: it runs nothing, its `error` is the words `exec` refuses the command in, cut at the length the
/// report cuts every error at, and the lines before it have run and stay, as they do before any step that
/// fails; `keepGoing` runs the lines after it, each checked as it is reached. A line that would write
/// beside a source in a folder the session may not write reads a copy in the app's staged folder, whether a
/// line names that source or it is footage of the project a conversion reads by then; a script that door cannot
/// hand its copies is an error, and runs nothing.
///
/// A step whose command could not write a file names it under `unwritten`, each as `{path, error}`, whether or
/// not the command failed for it: a batch that brings a bundled vector file in from a file it does not name and
/// converts it runs, and leaves out the images it may not write there. The report's `ok` does not count them.
/// No other step has the key, so the report of a script that wrote its files is the command line's.
///
/// A project the script opened or began and leaves open has its media checked before the report is
/// answered, however the report says the script ended ([`crate::open_check`]).
pub(crate) fn replay(backend: &mut Backend, kept: &Kept, params: &Value) -> Result<Value> {
    let obj = object_params(params, "replay")?;
    reject_unknown(&obj, "replay", &names(&REPLAY))?;
    let script = string_param(&obj, SCRIPT, "replay")?.ok_or_else(|| CraftError::invalid_params("`replay`: needs a `script`"))?;
    let options = replay::Options { keep_going: bool_param(&obj, "keepGoing", "replay")?.unwrap_or(false), base_dir: None };
    let mut found = commands_of(script);
    let mut calls: Vec<(&str, &mut Value)> = found.iter_mut().map(|(_, command, step_params, _)| (command.as_str(), step_params)).collect();
    let staged = imports::staged_in_turn(backend, Some(&kept.staged), &mut calls, Session::execute)?;
    let script = if staged.rewritten() { Cow::Owned(rewritten(script, &found)) } else { Cow::Borrowed(script) };
    let staged: StagedInTurn = Arc::new(Mutex::new(staged));
    let unwritten = Unwritten::default();
    let gate = unwritten.by_command(checks(backend.confinement().cloned(), kept.staged.clone(), Arc::clone(&staged)));
    let report = open_check::watching(backend, Some(&kept.former), Some(gate), |backend| {
        let session = backend.session()?;
        let report = unwritten.noting(session, |session| replay::run(session, &script, &options));
        imports::finish(&staged, session);
        Some(report)
    });
    let report = report.ok_or_else(|| CraftError::internal("`replay`: the backend holds no session"))?;
    let report = serde_json::to_value(&report).map_err(|error| CraftError::internal(format!("`replay`: the report cannot be written: {error}")))?;
    Ok(unwritten.told_in(report))
}

/// The key of a step's files that could not be written.
const UNWRITTEN: &str = "unwritten";

/// The files each command of a replay asked the session's file service for and could not write, one list for
/// each command the session has reached.
#[derive(Clone, Default)]
struct Unwritten(Arc<Mutex<Vec<Vec<Value>>>>);

impl Unwritten {
    /// `gate`, each command it is asked of beginning a list of its own.
    fn by_command(&self, gate: CommandGate) -> CommandGate {
        let lists = Arc::clone(&self.0);
        Arc::new(move |session: &mut Session, command: &str, params: &Value| {
            lists.lock().unwrap_or_else(PoisonError::into_inner).push(Vec::new());
            gate(session, command, params)
        })
    }

    /// Run `call` with the writes that fail in it noted. The session's own service answers every one, so a
    /// panic that ends the call before the service is put back leaves the session one that answers alike.
    fn noting<T>(&self, session: &mut Session, call: impl FnOnce(&mut Session) -> T) -> T {
        let own = Arc::clone(&session.services);
        session.services = Arc::new(StandIn { own: Arc::clone(&own), writes: self.clone() });
        let answered = call(session);
        session.services = own;
        answered
    }

    fn note(&self, path: &str, written: io::Result<()>) -> io::Result<()> {
        if let Err(error) = &written
            && let Some(files) = self.0.lock().unwrap_or_else(PoisonError::into_inner).last_mut()
        {
            files.push(crate::methods::object([("path", Value::from(path)), ("error", Value::from(error.to_string()))]));
        }
        written
    }

    /// `report` with each step's files named on it. A step that ran a command names it, a step that ran none
    /// (a line that is no step, an `expect_no_error`) names none, and the session asks its gate once of each
    /// command a step runs (`crates/engine/src/replay.rs`:363-370, :402-501), so the lists and those steps go in pairs.
    fn told_in(&self, mut report: Value) -> Value {
        let lists = std::mem::take(&mut *self.0.lock().unwrap_or_else(PoisonError::into_inner));
        let steps = report.get_mut("steps").and_then(Value::as_array_mut).into_iter().flatten().filter_map(Value::as_object_mut);
        for (step, files) in steps.filter(|step| step.contains_key("command")).zip(lists) {
            if !files.is_empty() {
                step.insert(UNWRITTEN.to_string(), Value::Array(files));
            }
        }
        report
    }
}

impl Writes for Unwritten {
    fn write_file(&self, own: &dyn Services, path: &str, data: &[u8]) -> io::Result<()> {
        self.note(path, own.write_file(path, data))
    }

    fn store_file(&self, own: &dyn Services, path: &str, data: &[u8]) -> io::Result<()> {
        self.note(path, own.store_file(path, data))
    }
}

/// What the session asks of each line before it runs it, in the words `exec` refuses a command in: the
/// door's refusal ([`withheld`]), which every path asks first, then the confinement's own gate, which
/// looks up on the session what the parameters do not say, such as the file a Save writes, and last the
/// copies of the footage a conversion reads then ([`imports::handing`]), made in `folder`; `staged`
/// is what the door left for the script's imports.
fn checks(confinement: Option<Confinement>, folder: PathBuf, staged: StagedInTurn) -> CommandGate {
    let confined = confinement.map(|confinement| (confinement.clone().gate(), imports::handing(confinement, folder, staged)));
    Arc::new(move |session: &mut Session, command: &str, params: &Value| {
        if let Some(words) = withheld(command, params) {
            return Err(words);
        }
        let Some((gate, hand)) = &confined else { return Ok(()) };
        gate(session, command, params)?;
        hand(session, command, params)
    })
}

/// The commands a request of `method` given `params` hands the engine in a script it takes as text, each as
/// `{"command", "params"}`: a `replay`'s, read as the replay reads its script before it runs any line
/// ([`commands_of`]), and none for any other request, whose commands its parameters hold as they are. A host that
/// records what an app's calls sent reads a script through this, so a script is read the one way the replay reads
/// it, and a line the replay cannot read as a command sends nothing.
pub fn sent_in_script(method: &str, params: &Value) -> Vec<Value> {
    let script = params.get(SCRIPT).and_then(Value::as_str).filter(|_| method == METHOD);
    let commands = script.map(commands_of).unwrap_or_default().into_iter();
    commands.map(|(_, command, params, _)| crate::methods::object([("command", Value::from(command)), ("params", params)])).collect()
}

/// Every command a replay of `script` could run, with its line (counted from one, as the report
/// counts them) and parameters. EffectCraft's replay reads these lines with a parser it keeps to
/// itself, from the format its own documentation gives (`crates/engine/src/replay.rs`:1-27): a
/// command is a line's `command`, a query assertion's `expect.query` and a `start` object's
/// `project`, which opens it. This reads every line for all three, whichever position the line
/// holds, so it names every command a line gives with its parameters and may name one the replay would not
/// run, such as a `start` that is not the first line. The new or the demo project the replay begins on when
/// no line names one is not among them, since no line holds a file of it. No line is let through by this
/// reading, which the session's gate does as each is reached: it tells the door that hands out copies what
/// the script reads, where a command too many costs a copy no line reads and one missed goes without its
/// copy. Blank lines, `//` and `#` comments, a
/// leading byte order mark and the replay's limits on size and lines are skipped as the replay skips them;
/// a script past the size limit holds no step, because the replay refuses it unread.
fn commands_of(script: &str) -> Vec<Found> {
    if script.len() > replay::MAX_SCRIPT_BYTES {
        return Vec::new();
    }
    let mut found = Vec::new();
    for (index, text) in lines_of(script).enumerate().take(replay::MAX_LINES) {
        let text = text.trim();
        if text.is_empty() || text.starts_with("//") || text.starts_with('#') {
            continue;
        }
        let Ok(Value::Object(line)) = serde_json::from_str::<Value>(text) else { continue };
        let number = index.saturating_add(1);
        if let Some(command) = line.get("command").and_then(Value::as_str) {
            found.push((number, command.to_string(), params_of(line.get("params")), Some("/params")));
        }
        if let Some(expect) = line.get("expect")
            && let Some(query) = expect.get("query").and_then(Value::as_str)
        {
            found.push((number, query.to_string(), params_of(expect.get("params")), Some("/expect/params")));
        }
        if let Some(path) = line.get("start").and_then(|start| start.get("project")).and_then(Value::as_str) {
            found.push((number, "file.open".to_string(), crate::methods::object([("path", Value::from(path))]), None));
        }
    }
    found
}

/// The lines of a script as the replay reads them, past a leading byte order mark.
fn lines_of(script: &str) -> std::str::Lines<'_> {
    script.strip_prefix('\u{feff}').unwrap_or(script).lines()
}

/// `script` with the parameters of each command `found` names written again where its line holds
/// them, every other line as it was. A line's parameters that were not an object, which the replay
/// reads as none, stay as they were, as do the `start` line's.
fn rewritten(script: &str, found: &[Found]) -> String {
    let mut lines: Vec<String> = lines_of(script).map(str::to_string).collect();
    for (number, _, params, at) in found {
        let (Some(at), Some(text)) = (at, number.checked_sub(1).and_then(|index| lines.get_mut(index))) else { continue };
        let Ok(mut line) = serde_json::from_str::<Value>(text.trim()) else { continue };
        if let Some(slot) = line.pointer_mut(at).filter(|slot| slot.is_object()) {
            *slot = params.clone();
            *text = line.to_string();
        }
    }
    lines.join("\n")
}

/// A line's parameters as the replay reads them: an object, or none. Anything else is a line the
/// replay reports invalid and never runs.
fn params_of(params: Option<&Value>) -> Value {
    match params {
        Some(object @ Value::Object(_)) => object.clone(),
        _ => empty_params(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::gate::Gated;
    use crate::services::tests::passes_every_call_on;
    use serde_json::json;
    use std::panic::{AssertUnwindSafe, catch_unwind};

    /// A file service that panics when it is asked to write, so a line that saves panics.
    struct NeverWrites;

    impl Writes for NeverWrites {
        fn write_file(&self, _: &dyn Services, path: &str, _: &[u8]) -> std::io::Result<()> {
            panic!("asked to write {path}")
        }

        fn store_file(&self, own: &dyn Services, path: &str, data: &[u8]) -> std::io::Result<()> {
            self.write_file(own, path, data)
        }
    }

    /// The engine's replay of `script`, each command it runs on the session checked by `gate` first.
    fn run_gated(session: &mut Session, gate: CommandGate, script: &str, options: &replay::Options) -> replay::Report {
        open_check::watching(session, None, Some(gate), |session| replay::run(session, script, options))
    }

    /// The gate a session had before a replay, a caller's own, is the one it has after it, and one that had
    /// none has none: when the script was answered, when a line was refused, when a line's command panicked,
    /// after which the next lines are still checked, and when a panic ends the call itself.
    #[test]
    fn a_session_has_the_gate_it_had_whatever_ends_the_replay() {
        let callers: CommandGate = Arc::new(|_: &mut Session, command: &str, _: &Value| Err(format!("the caller's gate was asked of `{command}`")));
        let download = json!({"command": "roto.model.download", "params": {"id": "no-such-model"}});
        let answered = json!({"command": "comp.new"}).to_string();
        let refused = format!("{download}\n{answered}");
        let panicked = format!("{}\n{download}\n{answered}", json!({"command": "file.saveAs", "params": {"path": "/a/b.ecproj"}}));
        let options = replay::Options { keep_going: true, base_dir: None };
        for before in [None, Some(callers)] {
            let mut session = Session::new();
            session.services = Arc::new(StandIn { own: session.services.clone(), writes: NeverWrites });
            session.command_gate = before.clone();
            let as_before = |session: &Session| match (&before, &session.command_gate) {
                (None, None) => true,
                (Some(before), Some(now)) => Arc::ptr_eq(before, now),
                _ => false,
            };
            // The refused line is told by the door's words: the command would fail without the door too.
            let words = withheld("roto.model.download", &Value::Null);
            for (script, panics, refuses) in [(&answered, None, None), (&refused, None, Some(1)), (&panicked, Some(1), Some(2))] {
                let report = run_gated(&mut session, checks(None, PathBuf::new(), StagedInTurn::default()), script, &options);
                let first = |test: &dyn Fn(&replay::StepReport) -> bool| report.steps.iter().find(|step| test(step)).map(|step| step.line);
                assert_eq!(
                    (first(&|step| step.panicked), first(&|step| step.error.is_some() && step.error == words)),
                    (panics, refuses),
                    "{script}: {report:?}"
                );
                assert_eq!(session.project.items.len(), 1, "{script}: the line after each failed one ran");
                assert!(as_before(&session), "{script}: the session has another gate than it had");
            }
            let ended = catch_unwind(AssertUnwindSafe(|| {
                let gated = Gated::set(&mut session, checks(None, PathBuf::new(), StagedInTurn::default()));
                assert!(gated.host.command_gate.is_some(), "the replay's gate is set");
                panic!("the call ends here");
            }));
            assert!(ended.is_err() && as_before(&session), "a panic that ends the call leaves the session another gate than it had");
        }
    }

    /// A gate that panics refuses the command it was asked of, its line marked as one that panicked with the
    /// panic's words in its error, and is asked of the next one all the same: a session that lost its gate to
    /// the panic would run the line after it unchecked.
    #[test]
    fn a_gate_that_panics_refuses_and_is_asked_of_the_next_line() {
        let gate: CommandGate = Arc::new(|_: &mut Session, command: &str, _: &Value| match command {
            "comp.info" => panic!("no answer for `{command}`"),
            "comp.new" => Err("no compositions".to_string()),
            _ => Ok(()),
        });
        let mut session = Session::new();
        let options = replay::Options { keep_going: true, base_dir: None };
        let report = run_gated(&mut session, gate, "{\"command\": \"comp.info\"}\n{\"command\": \"comp.new\"}", &options);
        let ended: Vec<(bool, Option<&str>)> = report.steps.iter().map(|step| (step.panicked, step.error.as_deref())).collect();
        assert!(
            matches!(ended.as_slice(), [(false, None), (true, Some(words)), (false, Some("no compositions"))] if words.contains("no answer for `comp.info`")),
            "{report:?}"
        );
        assert!(report.panicked, "the report says a line panicked");
        assert!(session.project.items.is_empty(), "the line after the panic ran unchecked");
        assert!(session.command_gate.is_none(), "the session had no gate before the replay");
    }

    /// The files a command could not write are named on its own step, in the order it asked for them, and on no
    /// other: not on one that wrote its file, on a step that runs no command, or on one that failed for
    /// something else. The session has the service it had afterwards.
    #[test]
    fn a_step_names_the_files_its_command_could_not_write() {
        let folder = tempfile::tempdir().expect("a folder");
        let at = |name: &str| folder.path().join(name).display().to_string();
        std::fs::create_dir(folder.path().join("taken")).expect("a folder where a file would go");
        let save = |name: &str| json!({"command": "file.saveAs", "params": {"path": at(name)}});
        let both = json!({"command": "engine.batch", "params": {"atomic": false, "steps": [save("taken"), save("b.ecproj")]}});
        let lines = [save("a.ecproj"), json!({"expect_no_error": true}), save("taken"), json!({"command": "no.such"}), both, json!({"command": "comp.new"})];
        let script = lines.map(|line| line.to_string()).join("\n");
        let mut session = Session::new();
        let own = Arc::clone(&session.services);
        let unwritten = Unwritten::default();
        let gate = unwritten.by_command(Arc::new(|_: &mut Session, _: &str, _: &Value| Ok(())));
        let options = replay::Options { keep_going: true, base_dir: None };
        let report = unwritten.noting(&mut session, |session| run_gated(session, gate, &script, &options));
        assert!(Arc::ptr_eq(&own, &session.services), "the session has another file service than it had");
        let report = unwritten.told_in(serde_json::to_value(&report).expect("the report is written"));
        let steps = report["steps"].as_array().expect("the steps");
        let named: Vec<(u64, Vec<&str>)> = steps
            .iter()
            .filter_map(|step| Some((step["line"].as_u64()?, step.get(UNWRITTEN)?.as_array()?.iter().filter_map(|file| file["path"].as_str()).collect())))
            .collect();
        let taken = at("taken");
        assert_eq!(named, [(3, vec![taken.as_str()]), (5, vec![taken.as_str()])], "{report}");
        let words = steps.get(3).and_then(|step| step[UNWRITTEN][0]["error"].as_str()).unwrap_or_default();
        assert!(!words.is_empty() && steps.get(3).is_some_and(|step| step["error"].as_str().is_some_and(|error| error.contains(words))), "{report}");
    }

    /// The service a replay notes its writes through answers every call as the session's own does.
    #[test]
    fn the_noting_service_passes_every_call_on() {
        passes_every_call_on(Unwritten::default());
    }

    /// Each spelling a replay script gives a command, and each line it skips.
    #[test]
    fn the_commands_of_a_script_are_those_the_replay_reads() {
        let script = [
            "\u{feff}{\"start\": {\"project\": \"/a/b.ecproj\"}, \"allow_errors\": true}",
            "",
            "// a comment",
            "# another",
            "  {\"command\": \"comp.new\", \"params\": {\"name\": \"A\"}}  ",
            "{\"expect\": {\"query\": \"comp.info\", \"params\": {\"comp\": 1}, \"pointer\": \"/name\"}}",
            "{\"expect_no_error\": true}",
            "not json",
            "[1, 2]",
            "{\"command\": \"layer.newSolid\", \"params\": [1]}",
        ]
        .join("\n");
        let commands: Vec<Found> = commands_of(&script);
        assert_eq!(
            commands,
            vec![
                (1, "file.open".to_string(), json!({"path": "/a/b.ecproj"}), None),
                (5, "comp.new".to_string(), json!({"name": "A"}), Some("/params")),
                (6, "comp.info".to_string(), json!({"comp": 1}), Some("/expect/params")),
                (10, "layer.newSolid".to_string(), json!({}), Some("/params")),
            ]
        );
    }

    /// A rewritten script holds each command's parameters where its line had them, a command's and
    /// a query's in one line alike, and every other line as it was, the `start` line and a line whose
    /// parameters the replay reads as none among them.
    #[test]
    fn a_rewritten_script_holds_each_commands_parameters_where_its_line_had_them() {
        let script = [
            "\u{feff}{\"start\": {\"project\": \"/b/p.ecproj\"}}",
            "# a comment",
            "{\"command\": \"file.importLottie\", \"params\": {\"path\": \"/b/a.json\"}, \"expect\": {\"query\": \"comp.info\", \"params\": {\"path\": \"/b/a.json\"}}}",
            "{\"command\": \"layer.newSolid\", \"params\": [1]}",
        ]
        .join("\r\n");
        let mut found = commands_of(&script);
        for (.., params, _) in &mut found {
            if let Some(path) = params.get_mut("path").filter(|path| *path == "/b/a.json") {
                *path = json!("/s/1/a.json");
            }
        }
        let lines: Vec<String> = rewritten(&script, &found).lines().map(str::to_string).collect();
        assert_eq!(lines.len(), 4);
        assert_eq!(lines[0], "{\"start\": {\"project\": \"/b/p.ecproj\"}}");
        assert_eq!(lines[1], "# a comment");
        let line: Value = serde_json::from_str(&lines[2]).expect("the line is JSON");
        assert_eq!(
            line,
            json!({"command": "file.importLottie", "params": {"path": "/s/1/a.json"}, "expect": {"query": "comp.info", "params": {"path": "/s/1/a.json"}}})
        );
        assert_eq!(lines[3], "{\"command\": \"layer.newSolid\", \"params\": [1]}");
        assert_eq!(commands_of(&rewritten(&script, &found)), found, "the replay reads the rewritten script as the parameters say");
    }

    /// A `replay` sends the commands the replay reads in its script, and a line it cannot read as a command sends
    /// nothing; no other request sends a script's commands, whatever its parameters hold.
    #[test]
    fn a_replay_sends_the_commands_its_script_holds_as_the_replay_reads_them() {
        let script = "{\"command\": \"comp.new\", \"params\": {\"name\": \"A\"}}\nnot json {\"command\": \"comp.new\"}\n{\"expect\": {\"query\": \"comp.info\", \"params\": {\"comp\": 1}}}";
        let params = json!({ "script": script });
        let sent = vec![json!({"command": "comp.new", "params": {"name": "A"}}), json!({"command": "comp.info", "params": {"comp": 1}})];
        assert_eq!(sent_in_script(METHOD, &params), sent);
        assert_eq!(sent_in_script("exec", &params), Vec::<Value>::new());
        assert_eq!(sent_in_script(METHOD, &json!({ "script": 1 })), Vec::<Value>::new());
    }

    /// A script past the replay's size limit holds no step (the replay refuses it unread), and one
    /// past its line limit is read only as far as the replay reads it.
    #[test]
    fn the_replays_own_limits_bound_the_read() {
        let oversize = " ".repeat(replay::MAX_SCRIPT_BYTES + 1);
        assert!(commands_of(&oversize).is_empty());
        let mut lines = vec!["{\"command\": \"comp.new\"}"; replay::MAX_LINES];
        lines.push("{\"command\": \"roto.model.download\"}");
        let found = commands_of(&lines.join("\n"));
        assert_eq!(found.len(), replay::MAX_LINES, "the line past the limit is never run, so never named");
    }
}
