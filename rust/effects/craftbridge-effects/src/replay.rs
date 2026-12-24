//! The `replay` method: EffectCraft's own replay of a JSON-lines repro script, run on the confined
//! session (plan §14).
//!
//! `replay::run` executes each line on the session itself, so a line never passes the checks
//! `Backend::exec` makes. Each is checked instead by the engine's own gate, which the session asks
//! before it runs a command (`Session::command_gate`), set for the length of the replay ([`Gated`]):
//! the door that withholds the model downloads and the renders and fills no one has listed (AD11, AD3,
//! AD20), then the confinement (`Confinement::gate`), in the order and the words `exec` answers in,
//! and then what only the project the lines before it made can tell, whether a conversion would write
//! beside footage in a folder the session may not write (AD22, below). A line is checked as the replay
//! reaches it, on the session the lines before it have made, so a command whose destination only the
//! open project can tell, Save among them, runs as it runs through `exec`; a line the gate refuses is
//! a step that failed, as a command that fails is one: the report names the line and gives the
//! refusal's words, what the lines before it did stays, each its own undo step, and the replay stops
//! there unless the call asks it to go on.
//!
//! Before it runs, the script's lines pass the door that hands a command writing beside its source the
//! copy to read (AD22), and a line whose parameters it rewrote is written again in the script the
//! replay runs; a line the door or the confinement would refuse is handed none, so its source is
//! neither read nor copied. What the copies' door refuses, a script that opens a project and converts
//! what it shows or a copy the disk will not take, is refused before any line runs. It reads what the
//! lines name, so footage they bring in unnamed, from the template of the new project a script with no
//! `start` project begins on or from a folder missing footage is looked for in, is left to the gate,
//! which refuses the line that would convert it. A script whose lines all succeed and leave open the
//! project its `start` line or a later line opened checks that project's media before the report is
//! answered (AD25). Neither that door nor that check runs a command on the session, so the gate is set
//! after the one and gone before the other.

use std::borrow::Cow;
use std::sync::Arc;

use craftbridge_core::{CraftError, Result};
use effectcraft_automation::Backend;
use effectcraft_automation::confine::Confinement;
use effectcraft_engine::guard::guarded;
use effectcraft_engine::{CommandGate, EngineError, Session, replay};
use serde_json::Value;

use crate::app::Kept;
use crate::imports;
use crate::methods::{bool_param, empty_params, object_params, reject_unknown, string_param, withheld};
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
/// beside a source in a folder the session may not write reads a copy in the app's staged folder; a script
/// that door cannot hand its copies is an error, and runs nothing, and a line that would convert a source
/// no line names, which that door cannot see, is such a step as a refused line, bar a batch that brings the
/// source in itself: it runs, and the images it may not write there are left out, which the report, holding no
/// command's answer, cannot say.
pub(crate) fn replay(backend: &mut Backend, kept: &Kept, params: &Value) -> Result<Value> {
    let obj = object_params(params, "replay")?;
    reject_unknown(&obj, "replay", &names(&REPLAY))?;
    let script = string_param(&obj, SCRIPT, "replay")?.ok_or_else(|| CraftError::invalid_params("`replay`: needs a `script`"))?;
    let options = replay::Options { keep_going: bool_param(&obj, "keepGoing", "replay")?.unwrap_or(false), base_dir: None };
    let mut found = commands_of(script);
    // Every line the replay could run goes to the door, the `start` project's `file.open` among them:
    // it is a command the call reaches, and a conversion later in the script cannot be handed a copy of
    // what that project shows. What the door changes of a line whose parameters it builds itself is not
    // written back, and nothing needs it to be: a project is read from where it lies, so that its own
    // media resolve beside it, and a script that converts a file its project shows where it must be
    // read from a copy is refused before a copy of anything is made.
    let mut calls: Vec<(&str, &mut Value)> = found.iter_mut().map(|(_, command, step_params, _)| (command.as_str(), step_params)).collect();
    let staged = imports::staged(backend, Some(&kept.staged), &mut calls)?;
    let script = if staged.rewritten() { Cow::Owned(rewritten(script, &found)) } else { Cow::Borrowed(script) };
    let gate = checks(backend.confinement().cloned());
    let session = backend.session().ok_or_else(|| CraftError::internal("`replay`: the backend holds no session"))?;
    let report = run_gated(session, gate, &script, &options);
    staged.finish(backend);
    let (succeeded, commands) = ran(&report, &script, &found);
    crate::open_check::after_call(backend, Some(&kept.former), succeeded, &commands);
    serde_json::to_value(&report).map_err(|error| CraftError::internal(format!("`replay`: the report cannot be written: {error}")))
}

/// What the session asks of each line before it runs it, in the words `exec` refuses a command in: the
/// door's refusal ([`withheld`]), which every path asks first, then the confinement's own gate, which
/// looks up on the session what the parameters do not say, such as the file a Save writes, and last whether
/// a conversion would write beside footage the lines before it brought in from where the session may not
/// write ([`imports::left_without_a_copy`]), which only the project they made can tell.
fn checks(confinement: Option<Confinement>) -> CommandGate {
    let confined = confinement.map(|confinement| (confinement.clone().gate(), confinement));
    Arc::new(move |session: &mut Session, command: &str, params: &Value| {
        if let Some(words) = withheld(command, params) {
            return Err(words);
        }
        let Some((gate, confinement)) = &confined else { return Ok(()) };
        gate(session, command, params)?;
        imports::left_without_a_copy(session, confinement, command, params).map_or(Ok(()), Err)
    })
}

/// The engine's replay of `script`, each command it runs on the session checked by `gate` first. The
/// session asks the gate of the commands a line names, not of those a command runs in turn, which are
/// part of the command checked.
fn run_gated(session: &mut Session, gate: CommandGate, script: &str, options: &replay::Options) -> replay::Report {
    let gated = Gated::set(session, gate);
    replay::run(gated.session, script, options)
}

/// A session whose commands a gate checks for as long as this lives, and which is given back the gate
/// it had when this goes. The gate goes back on the drop, not after the call, so a panic that ends the
/// call leaves the session, which the engine thread keeps, with the gate it came with.
struct Gated<'a> {
    session: &'a mut Session,
    before: Option<CommandGate>,
}

impl<'a> Gated<'a> {
    /// Set `gate` in the place of the session's own, which is not asked while this lives. A panic inside
    /// `gate` is answered as a refusal: the session holds its gate out while it asks it, and a panic that
    /// went through would leave the lines after it, which a replay that keeps going runs, checked by none.
    /// It is caught by the engine's own guard, which logs it and counts it, so the report still marks the
    /// line as one that panicked: a fault of ours never reads as a plain refusal.
    fn set(session: &'a mut Session, gate: CommandGate) -> Self {
        let closed: CommandGate = Arc::new(move |session: &mut Session, command: &str, params: &Value| {
            let check = || gate(session, command, params).map_err(EngineError::Other);
            guarded(&format!("the check of `{command}`"), check).map_err(|refused| refused.to_string())
        });
        let before = session.command_gate.replace(closed);
        Self { session, before }
    }
}

impl Drop for Gated<'_> {
    fn drop(&mut self) {
        self.session.command_gate = self.before.take();
    }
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

/// The commands a replay ran, in order, each with the parameters its line gave it ([`commands_of`]),
/// and whether the call succeeded: every line it read ran, and none failed. A command line that expects
/// an error reads as a failure whatever its report says: once its expectation is met the report answers
/// it as it answers a command that succeeded (`crates/engine/src/replay.rs`:471), so it never says how
/// the command ended, and a batch whose later step failed, rolled back, may have left the session at the
/// file of an opening it ran ([`crate::open_check`]).
fn ran(report: &replay::Report, script: &str, found: &[Found]) -> (bool, Vec<(String, Value)>) {
    let lines: Vec<&str> = lines_of(script).collect();
    let expects_an_error = |number: usize| {
        let line = number.checked_sub(1).and_then(|index| lines.get(index)).and_then(|text| serde_json::from_str::<Value>(text.trim()).ok());
        line.and_then(|line| line.get("expect_error").cloned()).is_some_and(|expected| !matches!(expected, Value::Null | Value::Bool(false)))
    };
    let succeeded = report.ok && report.steps.iter().all(|step| step.error.is_none() && !(step.kind == "command" && expects_an_error(step.line)));
    let commands = report.steps.iter().filter_map(|step| {
        let command = step.command.as_ref()?;
        // `found` is in the order of its lines, so a line's commands are looked up, not searched for.
        let from = found.partition_point(|(line, ..)| *line < step.line);
        let mut on_the_line = found.get(from..).into_iter().flatten().take_while(|(line, ..)| *line == step.line);
        let given = on_the_line.find(|(_, named, ..)| named == command);
        Some((command.clone(), given.map_or_else(empty_params, |(_, _, params, _)| params.clone())))
    });
    (succeeded, commands.collect())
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
/// the script reads, where a command too many costs a copy no line reads, or a refusal of what the script
/// would do in two calls, and one missed goes without its copy. Blank lines, `//` and `#` comments, a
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
    use crate::services::{StandIn, Writes};
    use effectcraft_engine::Services;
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
                let report = run_gated(&mut session, checks(None), script, &options);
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
                let gated = Gated::set(&mut session, checks(None));
                assert!(gated.session.command_gate.is_some(), "the replay's gate is set");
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
