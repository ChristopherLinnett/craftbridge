//! The claim the API surface makes of every method, door and MCP tool it marks as unable to change the
//! document: run on the conformance corpus's composition with two layers added, the history and the
//! state read before and after are the same. Every method and every tool the headless engine can run is
//! run, the ones the surface says can change the document too, and each call must succeed: the set run is
//! asserted to be the set the method table and the tool catalogue hold, bar the tools the engine cannot run,
//! which one list names with their reasons and the test checks both ways. The comparison must see a change
//! in the calls that make one, so a comparison that reads nothing cannot pass.

mod corpus;
mod fixtures;
mod media_template;
mod scratch;
mod window;

use craftbridge_core::CraftApp;
use craftbridge_effects::{Described, EffectCraftApp, doors, methods, tool_changes_document};
use effectcraft_automation::backend::NEED_BRIDGE;
use effectcraft_automation::tools;
use scratch::Scratch;
use serde_json::{Value, json};
use std::collections::BTreeSet;

/// The history the engine records and the state the document is in, as the engine answers them. A read
/// that does not answer comes back in the caller's hands as words, for the `#[test]` function to show,
/// where the lint rules let stopping the run stand.
fn read(app: &mut EffectCraftApp) -> Result<(Value, Value), String> {
    let history = app.request("exec", json!({"command": "edit.history.list"})).map_err(|error| format!("the history should read: {error}"))?;
    let state = tool(app, "get_state", json!({})).map_err(|why| format!("the state should read: {why}"))?;
    Ok((history, state))
}

/// One MCP tool call, answered with its text parsed, or the words of its failure.
fn tool(app: &mut EffectCraftApp, name: &str, arguments: Value) -> Result<Value, String> {
    let line = json!({"jsonrpc": "2.0", "id": 1, "method": "tools/call", "params": {"name": name, "arguments": arguments}}).to_string();
    let answered = app.mcp(&line).ok_or_else(|| "a line should be answered".to_string())?;
    let answer: Value = serde_json::from_str(&answered).map_err(|error| format!("the answer should be JSON: {error}"))?;
    let text = answer.pointer("/result/content/0/text").and_then(Value::as_str).unwrap_or_default().to_string();
    if answer.pointer("/result/isError") == Some(&json!(true)) {
        return Err(text);
    }
    if answer.get("error").is_some() {
        // A line the server itself refuses (a tool it does not offer at all) answers in the error object,
        // and the refusal's words are what the caller weighs, so they are what this returns.
        let message = answer.get("error").and_then(|error| error.get("message")).and_then(Value::as_str).unwrap_or_default();
        return Err(message.to_string());
    }
    Ok(serde_json::from_str(&text).unwrap_or(Value::String(text)))
}

/// The session every tool call below is made on, which holds the corpus's composition with a solid and a
/// text, and the small composition with a hole the fill fills.
fn document(scratch: &Scratch) -> Result<EffectCraftApp, String> {
    fixtures::document(scratch)
}

/// A tool call and the call made before the state is read, which a tool needing something done first
/// (`redo` needs a step undone) names.
struct ToolCall {
    before: Option<(&'static str, Value)>,
    arguments: Value,
}

/// The tools the headless engine cannot run, each with the reason: the test calls each of them and holds
/// that the engine refuses it in the words of that reason — `NEED_BRIDGE`'s for the tools it is not
/// offered at all without a bridge, the confinement's for the two this session's confinement refuses —
/// and that every tool of the catalogue not named here has a call that is answered, so a tool is in this
/// list exactly when it is not run and no runnable tool sits here behind a refusal of its arguments.
const NOT_RUNNABLE: [(&str, &str); 11] = [
    ("control", "bridge-only: it drives the desktop app's control channel"),
    ("screenshot", "bridge-only: it captures the desktop app's window"),
    ("script_ui", "refused while file access is confined, which the plugin always is"),
    ("ui_click", "bridge-only: it clicks the desktop app's window"),
    ("ui_drag", "bridge-only: it drags in the desktop app's window"),
    ("ui_elements", "bridge-only: it lists the desktop app's widgets"),
    ("ui_inspect", "bridge-only: it inspects the desktop app's window"),
    ("ui_key", "bridge-only: it presses a key in the desktop app's window"),
    ("ui_set", "bridge-only: it sets the desktop app's panels"),
    ("ui_type", "bridge-only: it types in the desktop app's window"),
    ("run_script", "it runs `script.run`, which the confinement refuses and the plugin withholds"),
];

/// The engine's own words for refusing what file-access confinement refuses (crates/automation/src/
/// confine.rs): a refusal of the session, not of the call, so an argument complaint cannot stand for it.
const REFUSED_CONFINED: &str = "is not available while file access is confined (--automation-read-root/--automation-write-root)";

/// The call of a tool named in `NOT_RUNNABLE` that reaches its refusal: `{}` answers a tool the headless
/// engine is not offered at all in the refusal, and `run_script` reads its `code` before the backend
/// refuses, so its call names one and the refusal that answers is the session's, not the call's.
fn cannot_run_call(name: &str) -> Value {
    match name {
        "run_script" => json!({"code": "1"}),
        _ => json!({}),
    }
}

/// The call of a tool the headless engine can run.
fn tool_call(name: &str, scratch: &Scratch) -> Option<ToolCall> {
    let plain = |arguments: Value| Some(ToolCall { before: None, arguments });
    let solid = json!({"command": "layer.newSolid", "params": {"name": "Extra"}});
    match name {
        "get_state" | "get_project" | "get_comp" | "command_list" | "list_commands" | "doc_inspect" | "list_effects" | "list_fonts" | "agent_folders"
        | "undo" | "history" => plain(json!({})),
        "get_layer" => plain(json!({"layer": 1})),
        "get_property" => plain(json!({"layer": 1, "path": "transform/position"})),
        "describe_command" => plain(json!({"command": "comp.new"})),
        "render_preview" => plain(json!({"time": 0, "max_side": 16})),
        "render_frame" => plain(json!({"time": 0, "max_side": 16, "path": fixtures::file(scratch, "frame.png")})),
        "command_run" => plain(json!({"id": "comp.new", "params": {"name": "Other"}})),
        "execute_command" => plain(solid),
        "command_batch" => plain(json!({"steps": [{"id": "layer.newSolid", "params": {"name": "Extra"}}]})),
        "batch" => plain(json!({"steps": [solid]})),
        "set_property" => plain(json!({"layer": 1, "path": "transform/position", "value": [5, 6]})),
        "add_keyframe" => plain(json!({"layer": 1, "path": "transform/position", "time": 0, "value": [1, 2]})),
        "add_effect" => plain(json!({"layer": 1, "effect": "fill"})),
        "open_project" => plain(json!({"new": true})),
        "save_project" => plain(json!({"path": fixtures::file(scratch, "tool-saved.ecproj")})),
        "redo" => Some(ToolCall { before: Some(("undo", json!({}))), arguments: json!({}) }),
        _ => None,
    }
}

fn call_method(app: &mut EffectCraftApp, method: &Described, params: Value) -> Result<Value, craftbridge_core::CraftError> {
    if method.progress { app.request_with_progress(method.name, params, &mut |_, _, _| true, &mut |_| Ok(())) } else { app.request(method.name, params) }
}

/// Every method of the table is run, each call of each, on a session prepared as the method's fixtures say,
/// and every call is answered. A method the surface says cannot change the document leaves the history and
/// the state as they were; the others may change them, and the comparison must see that some do. The set
/// run is the table's own, not a list written beside it.
#[test]
fn a_method_the_surface_says_cannot_change_the_document_does_not() {
    let scratch = Scratch::new().unwrap();
    let made = fixtures::made(&scratch).unwrap();
    let (mut changed, mut ran) = (Vec::new(), BTreeSet::new());
    for method in methods() {
        fixtures::on_own_sessions(method.name, &scratch, &made, |app, params| {
            let before = read(app).expect("the document reads before the call");
            let answered = call_method(app, &method, params.clone());
            assert!(answered.is_ok(), "`{}` {params} must be answered: {answered:?}", method.name);
            let after = read(app).expect("the document reads after the call");
            if !method.changes_document {
                assert_eq!(after, before, "`{}` changed the document", method.name);
            } else if after != before {
                changed.push(method.name);
            }
        })
        .unwrap();
        ran.insert(method.name);
    }
    let table: BTreeSet<&str> = methods().iter().map(|method| method.name).collect();
    assert_eq!(ran, table, "the methods run are the methods of the table");
    assert!(
        changed.contains(&"exec") && changed.contains(&"set") && changed.contains(&"template.setMedia"),
        "the comparison sees a change when one is made: {changed:?}"
    );
}

/// Each valid call of a door is answered and leaves the history and the state as they were, unless the
/// surface says the door can change the document, when it changes them.
#[test]
fn a_door_changes_the_document_only_where_the_surface_says_so() {
    let scratch = Scratch::new().unwrap();
    let made = fixtures::made(&scratch).unwrap();
    for door in doors() {
        fixtures::on_own_sessions(door.name, &scratch, &made, |app, params| {
            let before = read(app).expect("the document reads before the call");
            let answered = fixtures::through(app, door, params.clone());
            assert!(answered.is_ok(), "`{}` {params} must be answered: {answered:?}", door.name);
            let after = read(app).expect("the document reads after the call");
            assert_eq!(after != before, door.changes_document, "`{}` {params} changed the document, or left it, against its mark", door.name);
        })
        .unwrap();
    }
}

/// Every tool of the catalogue is run but the ones `NOT_RUNNABLE` names, each call answered; the ones the
/// surface says cannot change the document leave the history and the state as they were. The list is held
/// both ways: each tool it names is refused when called, and each tool it does not name is run.
#[test]
fn a_tool_the_surface_says_cannot_change_the_document_does_not() {
    let scratch = Scratch::new().unwrap();
    let (mut changed, mut ran) = (Vec::new(), BTreeSet::new());
    for def in tools::catalogue() {
        let mut app = document(&scratch).expect("the document is built to call on");
        if let Some((_, reason)) = NOT_RUNNABLE.iter().find(|(name, _)| *name == def.name) {
            let words = match tool(&mut app, def.name, cannot_run_call(def.name)) {
                Ok(answered) => panic!("`{}` is named as one the engine cannot run ({reason}) and ran: {answered}", def.name),
                Err(words) => words,
            };
            let because = if def.bridge_only { NEED_BRIDGE } else { REFUSED_CONFINED };
            assert!(
                words.contains(because),
                "`{}` is named as one the engine cannot run ({reason}) but was refused for something else, so it may be runnable after all: {words}",
                def.name
            );
            continue;
        }
        let Some(call) = tool_call(def.name, &scratch) else {
            panic!("`{}` is run by this test and has no call: give it one, or name it in NOT_RUNNABLE with its reason", def.name)
        };
        if let Some((before, arguments)) = &call.before {
            tool(&mut app, before, arguments.clone()).unwrap_or_else(|why| panic!("`{before}`, before `{}`, failed: {why}", def.name));
        }
        let before = read(&mut app).expect("the document reads before the call");
        let answered = tool(&mut app, def.name, call.arguments);
        assert!(answered.is_ok(), "`{}` must be answered: {answered:?}", def.name);
        let after = read(&mut app).expect("the document reads after the call");
        if !tool_changes_document(def) {
            assert_eq!(after, before, "`{}` changed the document", def.name);
        } else if after != before {
            changed.push(def.name);
        }
        ran.insert(def.name);
    }
    let catalogue: BTreeSet<&str> = tools::catalogue().iter().map(|def| def.name).collect();
    let named: BTreeSet<&str> = NOT_RUNNABLE.iter().map(|(name, _)| *name).collect();
    assert!(named.is_subset(&catalogue), "NOT_RUNNABLE names a tool the catalogue lacks: {:?}", named.difference(&catalogue).collect::<Vec<_>>());
    let runnable: BTreeSet<&str> = catalogue.difference(&named).copied().collect();
    assert_eq!(ran, runnable, "the tools run are the catalogue's, bar the ones named as not runnable");
    assert!(changed.contains(&"command_run") && changed.contains(&"set_property"), "the comparison sees a change when one is made: {changed:?}");
}
