//! The behaviours of the `replay`, `mcp` and `timings` rows: the door that withholds the model
//! downloads (AD11) and the renders no one has listed the files of (AD3), and the confinement (L5) held on every path that hands a command to the engine,
//! the shapes of the answers, and the commands that run a script, which no path reaches (PD13).

mod scratch;
mod withheld;

use craftbridge_core::{CraftApp, CraftError};
use craftbridge_effects::EffectCraftApp;
use effectcraft_automation::confine::Confinement;
use effectcraft_engine::commands::scripts::RUNS_SCRIPTS;
use scratch::Scratch;
use serde_json::{Value, json};
use withheld::assert_withheld_every_way;

const DOWNLOAD_WORDS: &str = "is not available in this build: it downloads by starting the system `curl`, and this build starts no process";

const RENDER_WORDS: &str = "is not available in this build: it starts a render whose files the pending-export journal cannot list, and `export` lists them";

/// The two commands that start a process, which the door withholds on every path.
const DOWNLOADS: [&str; 2] = ["roto.model.download", "face.model.download"];

/// The five commands that have the exporter write a render nothing has listed, which the door
/// withholds on every path.
const RENDERS: [&str; 5] = ["renderQueue.render", "file.watchFolder", "file.watchFolder.poll", "render.saveCurrentPreview", "file.exportTimeline"];

/// The two commands that can have a fill's frames written, which the door withholds on every path.
const FILLS: [&str; 2] = ["contentFill.generate", "layer.newContentAwareFill"];

const FILL_WORDS: &str = "is not available in this build: it generates the frames of a Content-Aware Fill, whose files the pending-export journal cannot list, and `contentFill.generate` called with progress lists them";

/// A file outside the container, which the confinement refuses to read.
const OUTSIDE: &str = "/etc/hosts";

/// A script that leaves a comp named `Ran` behind, so a script that ran shows in the project.
const SCRIPT_THAT_LEAVES_A_COMP: &str = "app.run('comp.new', {name: 'Ran'})";

/// The door's refusal of `id`, in the words every path refuses it in.
fn withheld(id: &str) -> String {
    let words = if DOWNLOADS.contains(&id) {
        DOWNLOAD_WORDS
    } else if FILLS.contains(&id) {
        FILL_WORDS
    } else {
        RENDER_WORDS
    };
    format!("`{id}` {words}")
}

/// What the confinement itself answers `command` with, built over the scratch app's own roots: the
/// words every path must refuse it in.
fn confinement_says(scratch: &Scratch, command: &str, params: &Value) -> Result<String, String> {
    let roots = [scratch.path().to_path_buf()];
    let confinement = Confinement::new(&roots, &roots).map_err(|e| format!("the confinement builds: {e}"))?;
    match confinement.check_command(command, params) {
        Err(refused) => Ok(refused.to_string()),
        Ok(_) => Err(format!("the confinement lets `{command}` {params} through")),
    }
}

fn reply(app: &mut EffectCraftApp, message: &Value) -> Result<Value, String> {
    let line = app.mcp(&message.to_string()).ok_or("the line is answered")?;
    serde_json::from_str(&line).map_err(|e| format!("the answer is JSON: {e}"))
}

fn tool_call(id: u64, tool: &str, arguments: Value) -> Value {
    json!({"jsonrpc": "2.0", "id": id, "method": "tools/call", "params": {"name": tool, "arguments": arguments}})
}

fn text_of(answer: &Value) -> Result<String, String> {
    answer.pointer("/result/content/0/text").and_then(Value::as_str).map(str::to_string).ok_or_else(|| format!("a text result: {answer}"))
}

fn comp_count(app: &mut EffectCraftApp) -> Result<usize, String> {
    let info = app.request("info", json!({})).map_err(|e| e.to_string())?;
    Ok(info.pointer("/project/items").and_then(Value::as_array).map_or(0, Vec::len))
}

/// Whether the project holds the comp [`SCRIPT_THAT_LEAVES_A_COMP`] leaves.
fn script_left_its_comp(app: &mut EffectCraftApp) -> Result<bool, String> {
    let info = app.request("info", json!({})).map_err(|e| e.to_string())?;
    let items = info.pointer("/project/items").and_then(Value::as_array).ok_or("the project lists its items")?;
    Ok(items.iter().any(|item| item.get("name").and_then(Value::as_str) == Some("Ran")))
}

#[test]
fn a_replay_runs_its_lines_and_reports_as_the_command_line_does() {
    let scratch = Scratch::new().expect("a scratch folder");
    let mut app = scratch.app().expect("the app starts");
    let script = [
        r#"{"start": "new"}"#,
        r##"# a comment"##,
        r#"{"command": "comp.new", "params": {"name": "R", "width": 64, "height": 64}}"#,
        r#"{"expect": {"query": "comp.info", "params": {"comp": 1}, "pointer": "/name", "equals": "R"}}"#,
        r#"{"command": "comp.info", "params": {"comp": "nope"}, "expect_error": "nope"}"#,
    ]
    .join("\n");
    let report = app.request("replay", json!({"script": script})).expect("the replay answers");
    assert_eq!(report["ok"], json!(true), "{report}");
    assert_eq!(report["steps"].as_array().map(Vec::len), Some(4), "{report}");
    // A failing step is an answer, named by line, not an error of the call.
    let report = app.request("replay", json!({"script": "{\"command\": \"comp.info\", \"params\": {\"comp\": \"nope\"}}"})).expect("answers");
    assert_eq!(report["ok"], json!(false));
    assert_eq!(report["first_failure"]["line"], json!(1));
}

/// A line of a script that a check refuses: the line, the command and parameters it hands the engine,
/// and words its refusal must hold, those of the check that is there to refuse it.
struct Refused {
    line: Value,
    command: String,
    params: Value,
    words: String,
}

impl Refused {
    /// The line that gives `command` as its own.
    fn line(command: &str, params: Value, words: &str) -> Self {
        Self { line: json!({"command": command, "params": params}), command: command.to_string(), params, words: words.to_string() }
    }

    /// Every spelling a line gives `command`: as its own, as an `expect` query, and as a step of an
    /// `engine.batch` by `command` and by `id`, after a step that would leave a comp behind if it ran.
    fn every_spelling(command: &str, params: &Value, words: &str) -> [Self; 4] {
        let batched = |key: &str| Self::line("engine.batch", json!({"steps": [{"command": "comp.new"}, {key: command, "params": params}]}), words);
        let query = json!({"expect": {"query": command, "params": params}});
        let line = Self::line(command, params.clone(), words);
        [Self { line: query, ..Self::line(command, params.clone(), words) }, line, batched("command"), batched("id")]
    }

    /// The line runs nothing and fails in the very words `exec` refuses its command in, on a new project
    /// as the replay's is; the line before it has run and stays, the replay stops there, and with
    /// `keepGoing` the line after it runs too. A `start` line has no line before it.
    fn fails_where_it_stands(&self, app: &mut EffectCraftApp) -> Result<(), String> {
        let Self { line, command, params, words } = self;
        app.request("exec", json!({"command": "file.newProject"})).map_err(|e| e.to_string())?;
        app.request("exec", json!({"command": "comp.new"})).map_err(|e| e.to_string())?;
        let refusal = match app.request("exec", json!({"command": command, "params": params})) {
            Ok(answer) => return Err(format!("{line}: `exec` runs it: {answer}")),
            Err(error) => error.to_string(),
        };
        if !refusal.contains(words) {
            return Err(format!("{line}: `exec` does not refuse it in `{words}`: {refusal}"));
        }
        let made = |name: &str| json!({"command": "comp.new", "params": {"name": name}});
        let starts = line.get("start").is_some();
        let (script, before) = if starts { (vec![line.clone(), made("After")], 0) } else { (vec![made("Before"), line.clone(), made("After")], 1) };
        let script = script.iter().map(Value::to_string).collect::<Vec<_>>().join("\n");
        for keep_going in [false, true] {
            app.request("exec", json!({"command": "file.newProject"})).map_err(|e| e.to_string())?;
            let report = app.request("replay", json!({"script": script, "keepGoing": keep_going})).map_err(|e| format!("{line}: an error of the call: {e}"))?;
            let told = ["/ok", "/panicked", "/skipped", "/first_failure/line", "/first_failure/error"].map(|at| report.pointer(at).cloned());
            let wanted = [json!(false), json!(false), json!(usize::from(!keep_going)), json!(before + 1), json!(refusal)].map(Some);
            let kept = before + usize::from(keep_going);
            let comps = comp_count(app)?;
            if told != wanted || comps != kept {
                return Err(format!("{line} (keepGoing {keep_going}): wanted `{refusal}` on line {} and {kept} comps, got {comps}: {report}", before + 1));
            }
        }
        Ok(())
    }
}

/// Every spelling a replay line gives a command the door or the confinement refuses — its `command`, an
/// `expect` query, a step of an `engine.batch` by `command` or by `id`, one inside a batch inside a batch,
/// and the `start` line's project — is refused as the line is reached, in the words `exec` refuses it in:
/// each model download, each render and fill nothing has listed, a read outside the container by its path
/// or by a `$` reference that would lead there, a write outside it, each command that runs a script, and a
/// command whose destination only a live lookup can tell inside a batch or with nowhere to go. The line
/// before the refused one stays, the lines after it run only with `keepGoing`, and nothing is written
/// outside the container.
#[test]
fn a_line_the_door_or_the_confinement_refuses_fails_where_it_stands_in_the_words_of_exec() {
    let scratch = Scratch::new().expect("a scratch folder");
    let mut app = scratch.app().expect("the app starts");
    let outside = scratch::temporary("a folder outside the container").expect("a folder");
    let escape = outside.path().join("escape.ecproj").display().to_string();
    // A model the engine knows none of, so a download that got past the door would fail before it starts
    // anything, in words that are not the door's.
    let unknown = json!({"id": "no-such-model"});
    let mut refused: Vec<Refused> = Vec::new();
    // Export Timeline that renders nothing, which the door reads past, ahead of a withheld step.
    let quiet = json!({"command": "file.exportTimeline", "params": {"path": "quiet.xml", "prerender": "none"}});
    for id in DOWNLOADS.into_iter().chain(RENDERS).chain(FILLS) {
        let words = withheld(id);
        refused.extend(Refused::every_spelling(id, &unknown, &words));
        refused.push(Refused::line("engine.batch", json!({"steps": [quiet, {"command": id, "params": unknown}]}), &words));
    }
    let nested =
        |key: &str, inner: Value| json!({"steps": [{"command": "comp.new"}, {key: "engine.batch", "params": {"steps": [{"command": "comp.new"}, inner]}}]});
    for (command, params) in [("file.open", json!({"path": OUTSIDE})), ("file.saveAs", json!({"path": escape})), ("file.save", json!({"path": escape}))] {
        let words = confinement_says(&scratch, command, &params).expect("the confinement's words");
        refused.extend(Refused::every_spelling(command, &params, &words));
        for (outer, inner) in [("command", "id"), ("id", "command")] {
            refused.push(Refused::line("engine.batch", nested(outer, json!({inner: command, "params": params})), &words));
        }
    }
    let opened = Refused::line("file.open", json!({"path": OUTSIDE}), "outside the automation roots");
    refused.push(Refused { line: json!({"start": {"project": OUTSIDE}}), ..opened });
    // A comp named as a file outside the container, by a path the check reads as a name since it is not
    // absolute, which a later step of the batch gives as the file to open: no step holds the path it
    // opens, and the check of a batch's steps refuses the reference that would.
    let referring = json!({"steps": [
        {"command": "comp.new", "params": {"name": "../outside.ecproj"}},
        {"command": "comp.info", "params": {"comp": 1}},
        {"command": "file.open", "params": {"path": "$1.name"}},
    ]});
    refused.push(Refused::line("engine.batch", referring, "file paths can't be `$N` references while file access is confined"));
    refused.push(Refused::line(
        "engine.batch",
        json!({"steps": [{"command": "file.open", "params": OUTSIDE}]}),
        "`params` must be an object while file access is confined",
    ));
    for command in RUNS_SCRIPTS {
        let words = confinement_says(&scratch, command, &json!({})).expect("the confinement's words");
        refused.extend(Refused::every_spelling(command, &json!({"code": "1"}), &words));
    }
    for command in ["file.save", "file.incrementAndSave"] {
        let alone = format!("`{command}` writes to its project's or queue's files: run it on its own while file access is confined");
        refused.push(Refused::line("engine.batch", json!({"steps": [{"command": "comp.new"}, {"command": command}]}), &alone));
        refused.push(Refused::line(command, json!({}), "the project has no file yet"));
    }
    for line in refused {
        line.fails_where_it_stands(&mut app).unwrap_or_else(|e| panic!("{e}"));
    }
    assert_eq!(std::fs::read_dir(outside.path()).expect("the folder reads").count(), 0, "nothing was written outside the container");
}

/// A line the replay or the engine refuses itself, the gate asked or not, runs nothing either: parameters
/// that are no object, which the replay reads as no step at all; a download two batches deep, which the
/// engine stops at the batch inside a batch; and a save onto the container's own folder, which the
/// confinement lets a session write in and no file can take the place of.
#[test]
fn a_line_that_passes_the_gate_or_never_reaches_it_leads_nowhere_either() {
    let scratch = Scratch::new().expect("a scratch folder");
    let mut app = scratch.app().expect("the app starts");
    let download = json!({"command": "roto.model.download", "params": {"id": "no-such-model"}});
    let deep = json!({"command": "engine.batch", "params": {"steps": [{"command": "comp.new"}, {"id": "engine.batch", "params": {"steps": [download]}}]}});
    let folder = json!({"command": "file.saveAs", "params": {"path": scratch.path()}});
    let unread = "`params` must be an object";
    for (line, kind, words) in [
        (json!({"command": "file.open", "params": OUTSIDE}), "invalid", unread),
        (json!({"command": "file.open", "params": [{"path": OUTSIDE}]}), "invalid", unread),
        (json!({"expect": {"query": "file.open", "params": OUTSIDE}}), "invalid", unread),
        (deep, "command", "`engine.batch` can't run inside a batch"),
        (folder, "command", "directory"),
    ] {
        // A script whose first line is no step the replay can read runs on the project that is open.
        app.request("exec", json!({"command": "file.newProject"})).expect("a new project");
        let script = format!("{line}\n{}", json!({"command": "comp.new", "params": {"name": "After"}}));
        let report = app.request("replay", json!({"script": script, "keepGoing": true})).expect("the replay answers");
        let failed = &report["first_failure"];
        assert!(failed["line"] == json!(1) && failed["kind"] == json!(kind) && report["panicked"] == json!(false), "{line}: {report}");
        assert!(failed["error"].as_str().is_some_and(|error| error.to_lowercase().contains(words)), "{line}: not in the words `{words}`: {report}");
        assert_eq!(comp_count(&mut app).expect("a count"), 1, "{line}: the line after it alone ran: {report}");
    }
    assert!(scratch.path().is_dir(), "the container is the folder it was");
}

/// A refused line is a failed step like any other: of nine lines whose fifth is refused, the four before
/// it stay, each its own step to undo, and the four after it do not run, exactly as when the fifth is a
/// command that fails.
#[test]
fn the_lines_before_a_refused_one_stay_as_they_do_before_a_command_that_fails() {
    let scratch = Scratch::new().expect("a scratch folder");
    let mut app = scratch.app().expect("the app starts");
    for fifth in [json!({"command": "file.open", "params": {"path": OUTSIDE}}), json!({"command": "comp.info", "params": {"comp": "nope"}})] {
        let made = |number: usize| json!({"command": "comp.new", "params": {"name": format!("Line {number}")}});
        let script: Vec<String> = (1..=9).map(|number| if number == 5 { fifth.to_string() } else { made(number).to_string() }).collect();
        let report = app.request("replay", json!({"script": script.join("\n")})).expect("the replay answers");
        assert_eq!((&report["first_failure"]["line"], &report["skipped"]), (&json!(5), &json!(4)), "{report}");
        assert_eq!(comp_count(&mut app).expect("a count"), 4, "the four lines before it stay: {report}");
        for left in [3, 2, 1, 0] {
            app.request("exec", json!({"command": "edit.undo"})).expect("a line is undone");
            assert_eq!(comp_count(&mut app).expect("a count"), left, "each line is undone by itself");
        }
        app.request("exec", json!({"command": "edit.undo"})).expect_err("the fifth line left nothing to undo");
    }
}

/// What a script says of the errors it meets holds for a refusal too, since it is the line's own: a line
/// that expects it passes, and a script that allows errors reports it and goes on. Neither runs the command.
#[test]
fn a_script_that_expects_or_allows_errors_takes_a_refusal_for_one() {
    let scratch = Scratch::new().expect("a scratch folder");
    let mut app = scratch.app().expect("the app starts");
    let download = |expected: Option<&str>| json!({"command": "roto.model.download", "params": {"id": "no-such-model"}, "expect_error": expected});
    let after = json!({"command": "comp.new", "params": {"name": "After"}});
    let expecting = format!("{}\n{after}", download(Some("this build starts no process")));
    let allowing = format!("{}\n{}\n{after}", json!({"start": "new", "allow_errors": true}), download(None));
    for (script, told) in [(expecting, Value::Null), (allowing, json!(withheld("roto.model.download")))] {
        let report = app.request("replay", json!({"script": script})).expect("the replay answers");
        assert_eq!((&report["ok"], &report["steps"][1]["error"]), (&json!(true), &told), "{report}");
        assert_eq!(comp_count(&mut app).expect("a count"), 1, "the line after it ran: {report}");
    }
}

/// A save of the open project, which only the session can say the file of, runs in a replay as it runs
/// through `exec`: into the file an earlier line named, and beside it by Increment and Save, each file
/// holding what the lines before the save had made.
#[test]
fn a_replay_saves_inside_the_container_as_exec_does() {
    let files = |scratch: &Scratch| -> Result<Vec<(String, usize)>, String> {
        let mut found = Vec::new();
        for entry in std::fs::read_dir(scratch.path()).map_err(|e| e.to_string())? {
            let path = entry.map_err(|e| e.to_string())?.path();
            if path.extension().is_some_and(|extension| extension == "ecproj") {
                let mut app = scratch.app().map_err(|e| e.to_string())?;
                app.request("open", json!({"path": path})).map_err(|e| e.to_string())?;
                found.push((path.file_name().map(|name| name.to_string_lossy().into_owned()).unwrap_or_default(), comp_count(&mut app)?));
            }
        }
        found.sort();
        Ok(found)
    };
    let steps = |scratch: &Scratch| {
        let comp = json!({"command": "comp.new"});
        let named = json!({"command": "file.save", "params": {"path": scratch.path().join("card.ecproj")}});
        [comp.clone(), named, comp.clone(), json!({"command": "file.save"}), comp, json!({"command": "file.incrementAndSave"})]
    };
    let (by_replay, by_exec) = (Scratch::new().expect("a scratch folder"), Scratch::new().expect("a scratch folder"));
    let script = steps(&by_replay).iter().map(Value::to_string).collect::<Vec<_>>().join("\n");
    let report = by_replay.app().expect("the app starts").request("replay", json!({"script": script})).expect("the replay answers");
    assert_eq!(report["ok"], json!(true), "{report}");
    let mut app = by_exec.app().expect("the app starts");
    for step in steps(&by_exec) {
        app.request("exec", step.clone()).unwrap_or_else(|e| panic!("{step}: {e}"));
    }
    drop(app);
    let saved = files(&by_replay).expect("the saved projects open");
    assert_eq!(saved.iter().map(|(_, comps)| *comps).collect::<Vec<_>>(), [3, 2], "one file for the saves and one for the increment: {saved:?}");
    assert_eq!(saved, files(&by_exec).expect("the saved projects open"), "the same files as through `exec`");
}

#[test]
fn replay_checks_its_parameters() {
    let scratch = Scratch::new().expect("a scratch folder");
    assert!(scratch.root().exists() && scratch.path().exists());
    let mut app = scratch.app().expect("the app starts");
    for params in [json!({}), json!({"script": 1}), json!({"script": "", "keepGoing": "yes"}), json!({"script": "", "x": 1})] {
        let error = app.request("replay", params).expect_err("bad parameters");
        assert!(matches!(error, CraftError::InvalidParams { .. }), "{error:?}");
    }
}

#[test]
fn mcp_answers_on_the_session_the_methods_act_on() {
    let scratch = Scratch::new().expect("a scratch folder");
    let mut app = scratch.app().expect("the app starts");
    let made = reply(&mut app, &tool_call(1, "execute_command", json!({"command": "comp.new", "params": {"name": "Via MCP"}}))).expect("answered");
    assert_eq!(made["result"]["isError"], json!(false), "{made}");
    let info = app.request("info", json!({})).expect("info");
    assert_eq!(info["activeComp"]["name"], json!("Via MCP"), "the line and the method share one session");
    assert!(app.mcp("").is_none(), "an empty line needs no reply");
    assert!(app.mcp(&json!({"jsonrpc": "2.0", "method": "notifications/initialized"}).to_string()).is_none());
    // `mcp` is a call of its own, never a method of `request`.
    assert!(matches!(app.request("mcp", json!({})).expect_err("refused"), CraftError::Unsupported { .. }));
}

/// Each model download and each render nothing has listed, by every tool that runs a command and every way the server reads one —
/// `command` or `id`, parameters as JSON or as text, a step of `command_batch`, of `batch` (steps as
/// JSON or as text) and of an `engine.batch` run as one command — refused in the door's words, alone
/// and inside a JSON-RPC batch, where the other messages are answered as the server answers them.
#[test]
fn mcp_withholds_the_model_downloads_and_unlisted_renders_on_every_tool_that_runs_a_command() {
    let scratch = Scratch::new().expect("a scratch folder");
    let mut app = scratch.app().expect("the app starts");
    let weights = json!({"id": "classical"});
    for id in DOWNLOADS.into_iter().chain(RENDERS).chain(FILLS) {
        let step = json!({"command": id, "params": weights});
        let id_step = json!({"id": id, "params": weights});
        let in_a_batch = json!({"command": "engine.batch", "params": {"steps": [{"command": "comp.new"}, id_step]}});
        let calls = [
            tool_call(1, "execute_command", step.clone()),
            tool_call(2, "execute_command", id_step.clone()),
            tool_call(3, "command_run", id_step.clone()),
            tool_call(4, "execute_command", json!({"command": id, "params": weights.to_string()})),
            tool_call(5, "execute_command", in_a_batch),
            tool_call(6, "command_batch", json!({"steps": [{"id": "comp.new"}, id_step]})),
            tool_call(7, "command_batch", json!({"steps": [{"command": "comp.new"}, step]})),
            tool_call(8, "batch", json!({"steps": [{"command": "comp.new"}, step]})),
            tool_call(9, "batch", json!({"steps": json!([id_step]).to_string()})),
        ];
        for call in &calls {
            let answer = reply(&mut app, call).expect("answered");
            assert_eq!(answer["id"], call["id"]);
            assert_eq!(answer["result"]["isError"], json!(true), "{call}: {answer}");
            assert!(text_of(&answer).expect("text").contains(&withheld(id)), "{call}: {answer}");
            // The same call as one message of a JSON-RPC batch, beside a call the server answers
            // and a notification, which it never answers.
            let line = json!([call, tool_call(99, "get_project", json!({})), {"jsonrpc": "2.0", "method": "notifications/initialized"}]).to_string();
            let answers: Vec<Value> = serde_json::from_str(&app.mcp(&line).expect("answered")).expect("a batch of answers");
            assert_eq!(answers.len(), 2, "{line}");
            assert!(answers[0]["id"] == call["id"] && text_of(&answers[0]).expect("text").contains(&withheld(id)), "{line}: {answers:?}");
            assert_eq!((answers[1]["id"].clone(), answers[1]["result"]["isError"].clone()), (json!(99), json!(false)), "{line}");
        }
        // A notification is never run, so it is never answered, refused or not.
        let mut notification = calls[0].clone();
        notification.as_object_mut().expect("an object").remove("id");
        assert!(app.mcp(&notification.to_string()).is_none());
    }
    assert_eq!(comp_count(&mut app).expect("a count"), 0, "a refused call ran nothing, the batch's earlier steps included");
}

/// The door's one exception holds on the paths that read it: an Export Timeline that renders nothing
/// is answered by `mcp` and run by `replay`, and does not let a withheld step after it through.
#[test]
fn a_timeline_export_that_renders_nothing_passes_the_door_on_mcp_and_replay() {
    let scratch = Scratch::new().expect("a scratch folder");
    let mut app = scratch.app().expect("the app starts");
    let at = |name: &str| scratch.path().join(name).display().to_string();
    let quiet = |name: &str| json!({"command": "file.exportTimeline", "params": {"comp": 1, "path": at(name), "prerender": "none"}});
    let made = reply(&mut app, &tool_call(1, "execute_command", json!({"command": "comp.new", "params": {"name": "Card"}}))).expect("answered");
    assert_eq!(made["result"]["isError"], json!(false), "{made}");
    let answered = reply(&mut app, &tool_call(2, "execute_command", quiet("mcp.xml"))).expect("answered");
    assert_eq!(answered["result"]["isError"], json!(false), "{answered}");
    let batched = reply(&mut app, &tool_call(3, "command_batch", json!({"steps": [quiet("batch.xml"), {"command": "renderQueue.render"}]}))).expect("answered");
    assert_eq!(batched["result"]["isError"], json!(true), "{batched}");
    assert!(text_of(&batched).expect("text").contains(&withheld("renderQueue.render")), "{batched}");
    let script = format!("{}\n{}\n", json!({"command": "comp.new", "params": {"name": "Card"}}), quiet("replay.xml"));
    let report = app.request("replay", json!({"script": script})).expect("a replay of a quiet export runs");
    assert_eq!(report["ok"], json!(true), "{report}");
    for name in ["mcp.xml", "replay.xml"] {
        assert!(std::path::Path::new(&at(name)).exists(), "{name} was written");
    }
}

/// A call whose arguments the server refuses before it runs the tool runs nothing, so the door leaves
/// it to the server, which answers it as the command line does, download or not.
#[test]
fn mcp_leaves_a_call_the_server_refuses_unrun_to_the_server() {
    let scratch = Scratch::new().expect("a scratch folder");
    let mut app = scratch.app().expect("the app starts");
    for arguments in [json!({"command": "roto.model.download", "params": {"id": "classical"}, "extra": 1}), json!("roto.model.download")] {
        let answer = reply(&mut app, &tool_call(1, "execute_command", arguments.clone())).expect("answered");
        assert!(answer["error"]["code"] == json!(-32602) && answer.get("result").is_none(), "{arguments}: {answer}");
    }
}

#[test]
fn a_refused_call_is_marked_as_the_server_marks_its_own_for_a_client_that_negotiates_per_request() {
    let scratch = Scratch::new().expect("a scratch folder");
    let mut app = scratch.app().expect("the app starts");
    let meta = json!({"io.modelcontextprotocol/protocolVersion": "2026-07-28"});
    let mut refused = tool_call(1, "execute_command", json!({"command": "roto.model.download", "params": {"id": "classical"}}));
    refused["params"]["_meta"] = meta.clone();
    let mut server_refused = tool_call(2, "execute_command", json!({"command": "script.run", "params": {"code": "1"}}));
    server_refused["params"]["_meta"] = meta;
    let (ours, theirs) = (reply(&mut app, &refused).expect("answered"), reply(&mut app, &server_refused).expect("answered"));
    let keys = |answer: &Value| answer["result"].as_object().map(|result| result.keys().cloned().collect::<Vec<_>>());
    assert!(text_of(&ours).expect("text").contains(&withheld("roto.model.download")), "the door answered: {ours}");
    assert_eq!(keys(&ours), keys(&theirs), "the refusal carries the fields the server's own failed call carries");
    assert_eq!(ours["result"]["resultType"], json!("complete"));
}

/// A read outside the container and a script, by each tool that runs a command and as a step of
/// each batch, answered in the confinement's own words: the server runs every tool's command through
/// the confined backend.
#[test]
fn mcp_keeps_the_confinement_and_withholds_scripts() {
    let scratch = Scratch::new().expect("a scratch folder");
    let mut app = scratch.app().expect("the app starts");
    let read = json!({"path": OUTSIDE});
    let code = json!({"code": "1 + 1"});
    let scripts = RUNS_SCRIPTS.iter().map(|command| (*command, code.clone()));
    for (command, params) in std::iter::once(("file.open", read)).chain(scripts) {
        let words = confinement_says(&scratch, command, &params).expect("the confinement's words");
        let step = json!({"command": command, "params": params});
        for call in [
            tool_call(1, "execute_command", step.clone()),
            tool_call(2, "command_run", json!({"id": command, "params": params})),
            tool_call(3, "command_batch", json!({"steps": [step]})),
            tool_call(4, "batch", json!({"steps": [step]})),
        ] {
            let answer = reply(&mut app, &call).expect("answered");
            assert_eq!(answer["result"]["isError"], json!(true), "{call}: {answer}");
            assert!(text_of(&answer).expect("text").contains(&words), "{call}: not in the confinement's words `{words}`: {answer}");
        }
    }
    let script = reply(&mut app, &tool_call(5, "run_script", code)).expect("answered");
    assert_eq!(script["result"]["isError"], json!(true));
    let words = confinement_says(&scratch, "script.run", &json!({})).expect("the confinement's words");
    assert!(text_of(&script).expect("text").contains(&words), "{script}");
}

/// Every line that names `id` to a tool the server offers: each argument the tool takes given `id`
/// in the shape that argument takes, one at a time and all at once, alone and inside a JSON-RPC
/// batch. A pin that adds a tool which runs a command, under any argument name, adds lines here.
fn lines_naming(id: &str, params: &Value) -> Vec<String> {
    let mut lines = Vec::new();
    for tool in effectcraft_automation::tools::available(false) {
        let schema = tool.input_schema();
        let keys: Vec<String> = schema.get("properties").and_then(Value::as_object).map(|p| p.keys().cloned().collect()).unwrap_or_default();
        let given = |key: &str| match key {
            "params" => params.clone(),
            "steps" => json!([{"command": id, "params": params}, {"id": id, "params": params}]),
            _ => json!(id),
        };
        let mut argument_sets: Vec<Value> = keys.iter().map(|key| json!({key.as_str(): given(key)})).collect();
        argument_sets.push(Value::Object(keys.iter().map(|key| (key.clone(), given(key))).collect()));
        for arguments in argument_sets {
            let call = tool_call(1, tool.name, arguments);
            lines.extend([call.to_string(), json!([call]).to_string()]);
        }
    }
    lines
}

/// Every tool the server offers, given a model download in every shape its arguments take, reaches
/// no download: the engine's own refusal of a model id it does not know, which it makes before it
/// starts anything, is how a call that got past the door shows itself.
#[test]
fn no_tool_reaches_a_model_download_past_the_door() {
    let scratch = Scratch::new().expect("a scratch folder");
    let mut app = scratch.app().expect("the app starts");
    let unknown = json!({"id": "no-such-model"});
    for id in DOWNLOADS {
        for line in lines_naming(id, &unknown) {
            let answer = app.mcp(&line).unwrap_or_default();
            for reached in [format!("invalid parameters for `{id}`: unknown model"), format!("invalid parameters for `{id}`: missing `id`")] {
                assert!(!answer.contains(&reached), "{line} reached the download: {answer}");
            }
        }
    }
}

/// Every tool the server offers, given each render nothing has listed in every shape its arguments
/// take, starts no render: with an item queued before each call, nothing renders and nothing is
/// written, which is how a call that got past the door shows itself. Some tools change the project
/// (the undo among them), so the item is queued again whenever a call has taken it out.
#[test]
fn no_tool_starts_an_unlisted_render_past_the_door() {
    let scratch = Scratch::new().expect("a scratch folder");
    let mut app = scratch.app().expect("the app starts");
    let output = scratch.path().join("queued.mp4");
    let exec = |app: &mut EffectCraftApp, command: &str, params: Value| app.request("exec", json!({"command": command, "params": params}));
    for (command, params) in [
        ("comp.new", json!({"name": "Card", "width": 32, "height": 24, "duration": 0.5, "frameRate": 10})),
        ("layer.newSolid", json!({"comp": 1, "name": "Bg"})),
    ] {
        exec(&mut app, command, params).expect("the project builds");
    }
    let before = std::fs::read_dir(scratch.path()).expect("the container reads").count();
    for id in RENDERS {
        for line in lines_naming(id, &json!({"comp": 1, "path": scratch.path().join("cut.xml")})) {
            let queue = exec(&mut app, "renderQueue.list", json!({})).expect("the queue lists");
            if queue["items"].as_array().is_none_or(Vec::is_empty) {
                exec(&mut app, "renderQueue.add", json!({"comp": 1, "format": "h264", "output": output})).expect("an item queues");
            }
            app.mcp(&line);
            let queue = exec(&mut app, "renderQueue.list", json!({})).expect("the queue lists");
            assert!(queue["rendering"] == json!(false) && !output.exists(), "{line} started a render: {queue}");
        }
    }
    assert_eq!(std::fs::read_dir(scratch.path()).expect("the container reads").count(), before, "a refused call wrote nothing");
}

/// Every tool the server offers, given each command that generates a fill in every shape its arguments
/// take, starts no fill: with a layer holding a hole to fill, nothing is written and no task is left
/// running or finished once the session has waited for its jobs, which is how a call that got past the
/// door shows itself. Some tools change the project (the undo among them), so it is built again before
/// each call.
#[test]
fn no_tool_generates_a_fill_nothing_has_listed_past_the_door() {
    let scratch = Scratch::new().expect("a scratch folder");
    let mut app = scratch.app().expect("the app starts");
    let exec = |app: &mut EffectCraftApp, command: &str, params: Value| app.request("exec", json!({"command": command, "params": params}));
    let out = scratch.path().join("fill");
    let before = std::fs::read_dir(scratch.path()).expect("the container reads").count();
    for id in FILLS {
        for line in lines_naming(id, &json!({"layer": 1, "outputDir": out})) {
            for (command, params) in [
                ("file.newProject", json!({})),
                ("comp.new", json!({"name": "Hole", "width": 40, "height": 30, "duration": 0.2, "frameRate": 10})),
                ("layer.newSolid", json!({"comp": 1, "name": "Wall"})),
                ("layer.addMask", json!({"rect": [12.0, 9.0, 8.0, 8.0], "mode": "subtract"})),
            ] {
                exec(&mut app, command, params).expect("the project builds");
            }
            app.mcp(&line);
            exec(&mut app, "jobs.wait", json!({})).expect("the jobs are waited for");
            assert!(!out.exists(), "{line} generated a fill");
            let jobs = exec(&mut app, "jobs.list", json!({})).expect("the jobs list");
            assert_eq!((&jobs["running"], &jobs["finished"]), (&json!([]), &json!([])), "{line} started a task: {jobs}");
        }
    }
    assert_eq!(std::fs::read_dir(scratch.path()).expect("the container reads").count(), before, "a refused call wrote nothing");
}

/// `script` is no method of the phone build (PD13), so every command that runs a script, which the
/// engine lists itself, is a command the confinement refuses by its id, whatever it is given: on its
/// own, as a step of `run`, and as a step of an `engine.batch`, in both the spellings of a batch
/// step. The forms of `file.runScript` (a `.jsx` file, an installed script by name, a recent one) and
/// of `script.run` are each given to every one of them, so none is let through for its parameters.
#[test]
fn every_command_that_runs_a_script_is_refused_on_every_path() {
    let scratch = Scratch::new().expect("a scratch folder");
    let mut app = scratch.app().expect("the app starts");
    let file = scratch.path().join("make.jsx");
    std::fs::write(&file, SCRIPT_THAT_LEAVES_A_COMP).expect("a script file to name");
    let forms = [json!({}), json!({"code": SCRIPT_THAT_LEAVES_A_COMP}), json!({"path": file}), json!({"name": "make.jsx"}), json!({"recent": 0})];
    for command in RUNS_SCRIPTS {
        for params in &forms {
            let words = confinement_says(&scratch, command, params).expect("the confinement's words");
            assert_withheld_every_way(&mut app, command, params, &words).unwrap_or_else(|why| panic!("{command} {params}: {why}"));
        }
    }
    assert!(!script_left_its_comp(&mut app).expect("the project lists its items"), "a script ran");
}

/// Every tool the server offers, given each command that runs a script in every shape its arguments
/// take, runs no script past the confinement: a script that leaves a comp behind leaves none.
#[test]
fn no_tool_runs_a_script_past_the_confinement() {
    let scratch = Scratch::new().expect("a scratch folder");
    let mut app = scratch.app().expect("the app starts");
    let file = scratch.path().join("make.jsx");
    std::fs::write(&file, SCRIPT_THAT_LEAVES_A_COMP).expect("a script file to name");
    let params = json!({"code": SCRIPT_THAT_LEAVES_A_COMP, "path": file, "name": "make.jsx"});
    for command in RUNS_SCRIPTS {
        for line in lines_naming(command, &params) {
            app.mcp(&line);
        }
    }
    let code = json!({"code": SCRIPT_THAT_LEAVES_A_COMP});
    app.mcp(&tool_call(1, "run_script", code).to_string());
    assert!(!script_left_its_comp(&mut app).expect("the project lists its items"), "a script ran");
}

#[test]
fn timings_have_the_structure_of_the_benchmark() {
    let scratch = Scratch::new().expect("a scratch folder");
    let mut app = scratch.app().expect("the app starts");
    app.request("run", json!({"steps": [{"command": "file.openDemoProject"}]})).expect("the demo opens");
    let t = app.request("timings", json!({"time": 1, "scale": 0.25, "runs": 2, "play": 2})).expect("timings answer");
    assert_eq!(t["runs"], json!(2));
    let frame = &t["frame"];
    for key in ["wallMinMs", "wallMedianMs", "cpuMinMs"] {
        assert!(frame[key].as_f64().is_some_and(|ms| ms >= 0.0), "{key}: {frame}");
    }
    let layers = frame["layers"].as_array().expect("layers");
    assert!(!layers.is_empty());
    for layer in layers {
        assert!(layer["layer"].is_string() && layer["depth"].is_u64() && layer["processMs"].is_f64() && layer["compositeMs"].is_f64(), "{layer}");
        for effect in layer["effects"].as_array().expect("effects") {
            assert!(effect["id"].is_string() && effect["ms"].is_f64() && effect.get("gpuSupported").is_none(), "{effect}");
        }
    }
    for pass in ["noCache", "layerCache"] {
        assert_eq!(t["play"][pass]["frames"], json!(2));
        assert!(t["play"][pass]["wallMeanMs"].is_f64());
    }
    assert!(t["play"]["cache"]["hits"].is_u64());
    assert!(t.get("gpu").is_none());
}

#[test]
fn timings_refuse_what_they_cannot_time() {
    let scratch = Scratch::new().expect("a scratch folder");
    let mut app = scratch.app().expect("the app starts");
    assert!(matches!(app.request("timings", json!({})).expect_err("no comp"), CraftError::NotFound { .. }));
    app.request("run", json!({"steps": [{"command": "comp.new", "params": {"name": "T"}}]})).expect("a comp");
    for params in [
        json!({"runs": 0}),
        json!({"runs": 1001}),
        json!({"runs": 1.5}),
        json!({"play": 0}),
        json!({"scale": 0}),
        json!({"scale": 2, "runs": 1}),
        json!({"scale": "x"}),
        json!({"gpu": 1}),
        json!({"x": 1}),
    ] {
        let error = app.request("timings", params.clone()).expect_err("bad parameters");
        assert!(matches!(error, CraftError::InvalidParams { .. }), "{params}: {error:?}");
    }
    // A count that is no whole number from 1 to 1000 is refused naming its key, in the one sentence every
    // whole-number parameter of the plugin is refused in.
    for (params, key) in [(json!({"runs": 0}), "runs"), (json!({"runs": 1001}), "runs"), (json!({"runs": 1.5}), "runs"), (json!({"play": -2}), "play")] {
        match app.request("timings", params.clone()).expect_err("bad parameters") {
            CraftError::InvalidParams { message } => assert_eq!(message, format!("`timings`: `{key}` must be a whole number from 1 to 1000"), "{params}"),
            other => panic!("{params} is `InvalidParams`, got {other:?}"),
        }
    }
    assert!(matches!(app.request("timings", json!({"comp": "nope"})).expect_err("no such comp"), CraftError::NotFound { .. }));
    let error = app.request("timings", json!({"gpu": true, "runs": 1})).expect_err("no GPU attached");
    assert!(matches!(&error, CraftError::Unsupported { message } if message.contains("headless: renders on the CPU")), "{error:?}");
}
