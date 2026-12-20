//! The claim the API surface makes of every method and every MCP tool it marks as unable to change the
//! document: run on a document with a composition and two layers, the history and the state read
//! before and after are the same. A method or a tool the surface says can change it is run too, where
//! the test has arguments for it, and the comparison must see a change in the one that makes one, so
//! a comparison that reads nothing cannot pass.

mod scratch;

use craftbridge_core::CraftApp;
use craftbridge_effects::{Described, EffectCraftApp, methods, tool_changes_document};
use effectcraft_automation::tools;
use scratch::Scratch;
use serde_json::{Value, json};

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
    if answer.pointer("/result/isError") == Some(&json!(true)) || answer.get("error").is_some() {
        return Err(text);
    }
    Ok(serde_json::from_str(&text).unwrap_or(Value::String(text)))
}

/// A session holding the document every call below is made on: a composition with a solid and a text.
/// A session that does not come up comes back in words, for the `#[test]` function to show.
fn document(scratch: &Scratch) -> Result<EffectCraftApp, String> {
    let mut app = scratch.app().map_err(|error| format!("the app should start: {error}"))?;
    let steps = json!({"steps": [
        {"command": "comp.new", "params": {"name": "Main", "width": 64, "height": 64, "duration": 2}},
        {"command": "layer.newSolid", "params": {"name": "Back", "color": "#336699"}},
        {"command": "layer.newText", "params": {"text": "Hi"}},
    ]});
    app.request("run", steps).map_err(|error| format!("the document should be built: {error}"))?;
    Ok(app)
}

/// The arguments a method is run with, where the test has any: a method that cannot change the document
/// has them, so its claim is held, and one that can may have none.
fn arguments_of(method: &str, scratch: &Scratch) -> Option<Value> {
    let file = |name: &str| scratch.path().join(name).display().to_string();
    Some(match method {
        "info" | "commands" | "new" => json!({}),
        "props" => json!({"layer": 1}),
        "get" => json!({"layer": 1, "path": "transform/position"}),
        "timings" => json!({"time": 0, "runs": 1}),
        "previewRequest" => json!({"width": 32, "height": 32}),
        "set" => json!({"layer": 1, "path": "transform/position", "value": [5, 6]}),
        "exec" => json!({"command": "comp.new", "params": {"name": "Other"}}),
        "run" => json!({"steps": [{"command": "layer.newSolid", "params": {}}]}),
        "saveAs" => json!({"path": file("saved.craft")}),
        "export" => json!({"output": file("out.png"), "format": "png", "end": 0}),
        _ => return None,
    })
}

/// The arguments a tool is run with, where the test has any, on the same terms.
fn arguments_of_tool(name: &str) -> Option<Value> {
    Some(match name {
        "get_state" | "get_project" | "get_comp" | "command_list" | "list_commands" | "doc_inspect" | "list_effects" | "list_fonts" | "agent_folders" => {
            json!({})
        }
        "get_layer" => json!({"layer": 1}),
        "get_property" => json!({"layer": 1, "path": "transform/position"}),
        "describe_command" => json!({"command": "comp.new"}),
        "render_preview" => json!({"time": 0, "max_side": 16}),
        "command_run" => json!({"id": "comp.new", "params": {"name": "Other"}}),
        "set_property" => json!({"layer": 1, "path": "transform/position", "value": [5, 6]}),
        "undo" => json!({}),
        _ => return None,
    })
}

fn call_method(app: &mut EffectCraftApp, method: &Described, params: Value) -> Result<Value, craftbridge_core::CraftError> {
    if method.progress { app.request_with_progress(method.name, params, &mut |_, _, _| true, &mut |_| Ok(())) } else { app.request(method.name, params) }
}

#[test]
fn a_method_the_surface_says_cannot_change_the_document_does_not() {
    let scratch = Scratch::new().unwrap();
    let mut changed = Vec::new();
    for method in methods() {
        let mut app = document(&scratch).expect("the document is built to call on");
        let Some(params) = arguments_of(method.name, &scratch) else {
            assert!(method.changes_document, "`{}` is marked as leaving the document alone and the test has no arguments to run it with", method.name);
            continue;
        };
        let before = read(&mut app).expect("the document reads before the call");
        let answered = call_method(&mut app, &method, params);
        if !method.changes_document {
            answered.as_ref().unwrap_or_else(|error| panic!("`{}` was run to prove a claim and failed: {error}", method.name));
            assert_eq!(read(&mut app).expect("the document reads after the call"), before, "`{}` changed the document", method.name);
        } else if read(&mut app).expect("the document reads after the call") != before {
            changed.push(method.name);
        }
    }
    assert!(changed.contains(&"exec") && changed.contains(&"set"), "the comparison sees a change when one is made: {changed:?}");
}

#[test]
fn a_tool_the_surface_says_cannot_change_the_document_does_not() {
    let scratch = Scratch::new().unwrap();
    let mut changed = Vec::new();
    for def in tools::catalogue() {
        let mut app = document(&scratch).expect("the document is built to call on");
        if def.bridge_only {
            // A headless engine refuses it before it runs, so no session can show it change anything.
            assert!(tool(&mut app, def.name, json!({})).is_err(), "`{}` is bridge-only and ran", def.name);
            continue;
        }
        let Some(arguments) = arguments_of_tool(def.name) else {
            assert!(tool_changes_document(def), "`{}` is marked as leaving the document alone and the test has no arguments to run it with", def.name);
            continue;
        };
        let before = read(&mut app).expect("the document reads before the call");
        let answered = tool(&mut app, def.name, arguments);
        if !tool_changes_document(def) {
            answered.as_ref().unwrap_or_else(|error| panic!("`{}` was run to prove a claim and failed: {error}", def.name));
            assert_eq!(read(&mut app).expect("the document reads after the call"), before, "`{}` changed the document", def.name);
        } else if read(&mut app).expect("the document reads after the call") != before {
            changed.push(def.name);
        }
    }
    assert!(changed.contains(&"command_run") && changed.contains(&"set_property"), "the comparison sees a change when one is made: {changed:?}");
}
