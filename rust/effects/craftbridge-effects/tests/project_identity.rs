//! The project identity every read of the document's state answers under `projectEpoch`, read from
//! EffectCraft's own `script_ui.project_epoch`. Ids start again from the first composition at every
//! replacement of the project, so a caller that holds state by id compares this one value instead of
//! inferring a replacement from a shrunken history or a changed path. These tests pin what the value
//! does: it takes a new value at every command that replaces the project, on every path a call can
//! reach the engine by — `exec`, `run`, the batch command, and an MCP line, where a replacement
//! shows in no door the plugin stands in — and holds one value for a project's life: across saves,
//! saves-as, undos, redos, history jumps and a purged history, and through a call a check refused
//! before the engine saw it.

mod scratch;

use craftbridge_core::CraftApp;
use craftbridge_effects::EffectCraftApp;
use scratch::Scratch;
use serde_json::{Value, json};

/// The commands that replace the project, each a replacement only because the engine reloads or
/// rebuilds the whole document: `file.open` and `file.openRecent` even of the file already open,
/// `file.revert` of the saved file, `file.newProject` and `file.closeProject`, a template made
/// new, and a tutorial step that opens a project as its own first move. The table's `open` and
/// `new` rows answer two of these and are pinned by their own test.
const REPLACING: [&str; 8] =
    ["file.open", "file.newProject", "file.openDemoProject", "file.closeProject", "templates.create", "file.revert", "file.openRecent", "learn.step"];

/// The parameters each replacing command needs: a file for the ones that read or reload a file —
/// built by [`prepare`] — a known template, and the tutorial step that shows its first move.
fn call_params(command: &str, scratch: &Scratch) -> Value {
    let path = scratch.path().join("p.ecproj").to_string_lossy().to_string();
    match command {
        "file.open" | "file.openRecent" => json!({"path": path}),
        "templates.create" => json!({"id": "title-card"}),
        "learn.step" => json!({"action": "showMe"}),
        _ => json!({}),
    }
}

/// What a replacing command needs standing before it runs: a saved project to open or revert,
/// whose save also stands it in the recents that `file.openRecent` reads, and a running tutorial
/// for the step that opens the demo project as its own Show me.
fn prepare(app: &mut EffectCraftApp, scratch: &Scratch, command: &str) -> Result<(), String> {
    match command {
        "file.open" | "file.openRecent" | "file.revert" => run_steps(
            app,
            &[
                ("comp.new", json!({"name": "P", "width": 320, "height": 180, "duration": 2, "frameRate": 30})),
                ("layer.newSolid", json!({"comp": 1, "name": "Plate"})),
                ("file.save", json!({"path": scratch.path().join("p.ecproj")})),
            ],
        ),
        "learn.step" => exec(app, "learn.start", &json!({"id": "track-attach"})),
        _ => Ok(()),
    }
}

/// The identity `info` answers.
fn identity(app: &mut EffectCraftApp) -> Result<u64, String> {
    epoch_of(&app.request("info", json!({})).map_err(|error| format!("`info` answers: {error}"))?)
}

/// The identity beside whatever else the read answered; every read of the state answers it, and a
/// reply that lost it answers nothing, which is what the identity stands against.
fn epoch_of(reply: &Value) -> Result<u64, String> {
    reply.get("projectEpoch").and_then(Value::as_u64).ok_or_else(|| format!("the reply carries no `projectEpoch`: {reply}"))
}

fn exec(app: &mut EffectCraftApp, command: &str, params: &Value) -> Result<(), String> {
    app.request("exec", json!({"command": command, "params": params})).map(|_| ()).map_err(|error| format!("`{command}` through `exec`: {error}"))
}

fn run_steps(app: &mut EffectCraftApp, steps: &[(&str, Value)]) -> Result<(), String> {
    let steps: Vec<Value> = steps.iter().map(|(command, params)| json!({"command": command, "params": params})).collect();
    app.request("run", json!({"steps": steps})).map(|_| ()).map_err(|error| format!("`run`: {error}"))
}

fn run_one(app: &mut EffectCraftApp, command: &str, params: &Value) -> Result<(), String> {
    run_steps(app, &[(command, params.clone())]).map_err(|error| format!("`{command}` through `run`: {error}"))
}

/// The command as one step of the batch command through `exec`: the engine runs the batch as one
/// undo step, which rolls back whole when a step fails, so a failed replacement says so as an error.
fn batch_one(app: &mut EffectCraftApp, command: &str, params: &Value) -> Result<(), String> {
    exec(app, "engine.batch", &json!({"steps": [{"command": command, "params": params}]})).map_err(|error| format!("`{command}` through the batch: {error}"))
}

/// Answer one MCP line, refusing as an error what the server answered as a failed tool call.
fn mcp_line(app: &mut EffectCraftApp, tool: &str, arguments: &Value) -> Result<Value, String> {
    let message = json!({"jsonrpc": "2.0", "id": 1, "method": "tools/call", "params": {"name": tool, "arguments": arguments}});
    let line = app.mcp(&message.to_string()).ok_or("the line is answered")?;
    let answer: Value = serde_json::from_str(&line).map_err(|error| format!("the answer is JSON: {error}"))?;
    if answer.pointer("/result/isError").and_then(Value::as_bool) == Some(true) {
        let words = answer.pointer("/result/content/0/text").and_then(Value::as_str).unwrap_or("the call failed");
        return Err(format!("`{tool}` through an MCP line: {words}"));
    }
    Ok(answer)
}

/// The command as one step of the `batch` tool over an MCP line.
fn mcp_batch_line(app: &mut EffectCraftApp, command: &str, params: &Value) -> Result<(), String> {
    mcp_line(app, "batch", &json!({"steps": [{"command": command, "params": params}]}))
        .map(|_| ())
        .map_err(|error| format!("`{command}` through an MCP batch line: {error}"))
}

/// A read of the document's state over an MCP line, its JSON answer parsed.
fn mcp_read(app: &mut EffectCraftApp, tool: &str) -> Result<Value, String> {
    let answer = mcp_line(app, tool, &json!({}))?;
    let text = answer.pointer("/result/content/0/text").and_then(Value::as_str).ok_or(format!("`{tool}` answers a text: {answer}"))?;
    serde_json::from_str(text).map_err(|error| format!("`{tool}` answers JSON text: {error}"))
}

/// The table's own `props` and `get` reads of the one layer the scratch's project holds.
fn read_props(app: &mut EffectCraftApp) -> Result<Value, String> {
    app.request("props", json!({"comp": 1, "layer": "Plate"})).map_err(|error| format!("`props` answers: {error}"))
}

fn read_get(app: &mut EffectCraftApp) -> Result<Value, String> {
    app.request("get", json!({"comp": 1, "layer": "Plate", "path": "transform/opacity"})).map_err(|error| format!("`get` answers: {error}"))
}

/// The identity of every read of the document's state at one time: the table's `info`, `props` and
/// `get`, and the MCP line's `get_state` and `get_project`.
fn every_identity(app: &mut EffectCraftApp) -> Result<Vec<u64>, String> {
    Ok(vec![
        identity(app)?,
        epoch_of(&read_props(app)?)?,
        epoch_of(&read_get(app)?)?,
        epoch_of(&mcp_read(app, "get_state")?)?,
        epoch_of(&mcp_read(app, "get_project")?)?,
    ])
}

/// One app, its project a composition with one solid in it, ready to read.
fn app_with_a_layer(scratch: &Scratch) -> Result<EffectCraftApp, String> {
    let mut app = scratch.app().map_err(|error| format!("the app starts: {error}"))?;
    run_steps(
        &mut app,
        &[
            ("comp.new", json!({"name": "I", "width": 320, "height": 180, "duration": 2, "frameRate": 30})),
            ("layer.newSolid", json!({"comp": 1, "name": "Plate"})),
        ],
    )?;
    Ok(app)
}

/// A project with a history, a saved path, and a second name to save under: what the calls that
/// must not move the identity need standing, and the identity right after them is the same value.
fn saveundo_project(scratch: &Scratch) -> Result<(EffectCraftApp, std::path::PathBuf, std::path::PathBuf), String> {
    let mut app = scratch.app().map_err(|error| format!("the app starts: {error}"))?;
    let path = scratch.path().join("p.ecproj");
    let other = scratch.path().join("q.ecproj");
    run_steps(
        &mut app,
        &[
            ("comp.new", json!({"name": "I", "width": 320, "height": 180, "duration": 2, "frameRate": 30})),
            ("layer.newSolid", json!({"comp": 1, "name": "Plate"})),
            ("file.save", json!({"path": &path})),
        ],
    )?;
    Ok((app, path, other))
}

/// Every replacing command through one route, each on an app of its own: the replacement the route
/// carried must move the identity, and a command that did not is named with what went wrong.
fn every_replacing_command_through(route: &dyn Fn(&mut EffectCraftApp, &str, &Value) -> Result<(), String>) -> Result<(), Vec<String>> {
    let mut failures = Vec::new();
    for command in REPLACING {
        let outcome = (|| -> Result<(), String> {
            let scratch = Scratch::new().map_err(|error| format!("a scratch folder: {error}"))?;
            let mut app = scratch.app().map_err(|error| format!("the app starts: {error}"))?;
            prepare(&mut app, &scratch, command)?;
            let before = identity(&mut app)?;
            route(&mut app, command, &call_params(command, &scratch))?;
            let after = identity(&mut app)?;
            (before != after).then_some(()).ok_or_else(|| format!("the identity was {before} before and after `{command}`"))
        })();
        if let Err(problem) = outcome {
            failures.push(format!("{command}: {problem}"));
        }
    }
    if failures.is_empty() { Ok(()) } else { Err(failures) }
}

#[test]
fn every_replacing_command_through_exec_moves_the_identity() {
    every_replacing_command_through(&|app, command, params| exec(app, command, params)).expect("each replacement through `exec`: see the report above");
}

#[test]
fn every_replacing_command_through_run_moves_the_identity() {
    every_replacing_command_through(&|app, command, params| run_one(app, command, params)).expect("each replacement through `run`: see the report above");
}

#[test]
fn every_replacing_command_through_the_batch_command_moves_the_identity() {
    every_replacing_command_through(&|app, command, params| batch_one(app, command, params))
        .expect("each replacement through the batch command: see the report above");
}

#[test]
fn every_replacing_command_through_an_mcp_line_moves_the_identity() {
    // The line hands the command to the server, which runs it past every door of the plugin: a
    // plugin that kept an identity of its own instead of reading the engine's would answer the
    // replacements of this line with a value that never moved.
    every_replacing_command_through(&|app, command, params| mcp_line(app, "execute_command", &json!({"command": command, "params": params})).map(|_| ()))
        .expect("each replacement through an MCP line: see the report above");
}

#[test]
fn every_replacing_command_through_an_mcp_batch_line_moves_the_identity() {
    every_replacing_command_through(&mcp_batch_line).expect("each replacement through an MCP batch line: see the report above");
}

#[test]
fn the_tables_open_and_new_replace_the_project_too() {
    // The table's own rows for opening and starting fresh, beside the commands they answer: the
    // replacement is the engine's either way, and the identity says so either way.
    let scratch = Scratch::new().expect("a scratch folder");
    let mut app = scratch.app().expect("the app starts");
    let path = scratch.path().join("p.ecproj");
    run_steps(
        &mut app,
        &[("comp.new", json!({"name": "P", "width": 320, "height": 180, "duration": 2, "frameRate": 30})), ("file.save", json!({"path": &path}))],
    )
    .expect("the project is saved");
    let before = identity(&mut app).expect("the identity reads");
    app.request("open", json!({"path": &path})).expect("the table opens the file");
    let opened = identity(&mut app).expect("the identity reads");
    assert_ne!(before, opened, "`open` is a replacement and says so");
    app.request("new", json!({})).expect("the table starts a new project");
    assert_ne!(opened, identity(&mut app).expect("the identity reads"), "`new` is a replacement and says so");
}

#[test]
fn every_read_of_the_state_answers_one_identity() {
    // The five reads answer the same value at one time, and move to the same new value together:
    // a caller may compare a read of one kind against a read of any other.
    let scratch = Scratch::new().expect("a scratch folder");
    let mut app = app_with_a_layer(&scratch).expect("the project stands ready");
    let reads = every_identity(&mut app).expect("every read answers");
    assert!(reads.iter().all(|one| *one == reads[0]), "the five reads answer one identity: {reads:?}");
    exec(&mut app, "file.newProject", &json!({})).expect("the project is replaced");
    // The replacement leaves an empty project; the same layer stands under the new identity, so the
    // same five reads can be asked again and compared against the first answers, ids and all.
    run_steps(
        &mut app,
        &[
            ("comp.new", json!({"name": "I", "width": 320, "height": 180, "duration": 2, "frameRate": 30})),
            ("layer.newSolid", json!({"comp": 1, "name": "Plate"})),
        ],
    )
    .expect("the layer stands again");
    let after = every_identity(&mut app).expect("every read answers again");
    assert!(after.iter().all(|one| *one == after[0]), "the five reads answer one identity again: {after:?}");
    assert_eq!(after[0], reads[0] + 1, "the replacement moved every read's identity to one new value");
}

#[test]
fn the_identity_is_one_value_for_a_projects_life() {
    // Saves, saves-as, undos, redos, a jump to another point in the history, and a purged history
    // all leave the same project standing, and its identity with it: only a replacement moves it.
    let scratch = Scratch::new().expect("a scratch folder");
    let (mut app, path, other) = saveundo_project(&scratch).expect("the project stands with a history and a path");
    let before = identity(&mut app).expect("the identity reads");
    let keeps = [
        ("`file.save` again", "file.save", json!({"path": &path})),
        ("`file.saveAs`", "file.saveAs", json!({"path": &other})),
        ("`edit.undo`", "edit.undo", json!({})),
        ("`edit.redo`", "edit.redo", json!({})),
        ("`edit.history.goto`", "edit.history.goto", json!({"index": 0})),
        ("`edit.purgeUndo`", "edit.purgeUndo", json!({})),
    ];
    for (name, command, params) in keeps {
        // Each call runs as its own step is checked, so a step that moved the identity is the one
        // named: no later command of the list has run yet when a step's answer is weighed.
        exec(&mut app, command, &params).unwrap_or_else(|error| panic!("{name} keeps its project: {error}"));
        assert_eq!(identity(&mut app).expect("the identity reads"), before, "after {name} the identity is still the project's own");
    }
}

#[test]
fn a_refused_replacement_leaves_the_identity_alone() {
    // A call a check refused before the engine saw it replaced nothing, and the identity says so:
    // a caller reading the identity off a failed call is not thrown good state away by a refusal
    // that changed nothing.
    let scratch = Scratch::new().expect("a scratch folder");
    let mut app = scratch.app().expect("the app starts");
    let missing = scratch.path().join("nope.ecproj");
    let before = identity(&mut app).expect("the identity reads");
    assert!(exec(&mut app, "file.open", &json!({"path": &missing})).is_err(), "the missing file refuses the opening");
    assert!(mcp_line(&mut app, "execute_command", &json!({"command": "file.open", "params": {"path": &missing}})).is_err(), "the line refuses it too");
    assert!(app.request("open", json!({"path": &missing})).is_err(), "and the table row refuses it too");
    assert!(exec(&mut app, "file.revert", &json!({})).is_err(), "a project never saved refuses the revert");
    assert!(run_one(&mut app, "file.openRecent", &json!({})).is_err(), "no recents stand for the recent opening");
    assert_eq!(identity(&mut app).expect("the identity reads"), before, "none of the refusals moved the identity");
}

#[test]
fn a_replacement_reached_through_an_mcp_line_shows_in_the_table_reads_too() {
    // The identity is the session's one value, not one per path: what a line replaced, the table's
    // reads see replaced, in the same step, and name the same new project.
    let scratch = Scratch::new().expect("a scratch folder");
    let mut app = app_with_a_layer(&scratch).expect("the project stands ready");
    let before = identity(&mut app).expect("the identity reads");
    mcp_line(&mut app, "execute_command", &json!({"command": "file.openDemoProject", "params": {}})).expect("the line opens the demo project");
    // The reads now describe the demo project — its own text layer answers, read through the active
    // composition as the corpus reads it — under one new identity, the table's reads and the line's alike.
    let props = app
        .request("props", json!({"layer": "EFFECTCRAFT"}))
        .map_err(|error| format!("the demo project answers for its text layer: {error}"))
        .expect("`props` answers");
    assert_eq!(epoch_of(&props).expect("props carries the identity"), before + 1);
    let property = app
        .request("get", json!({"layer": "EFFECTCRAFT", "path": "transform/rotation"}))
        .map_err(|error| format!("the demo project answers for its text layer: {error}"))
        .expect("`get` answers");
    assert_eq!(epoch_of(&property).expect("get carries the identity"), before + 1);
    assert_eq!(epoch_of(&mcp_read(&mut app, "get_state").expect("the line reads the state")).expect("the read carries the identity"), before + 1);
}
