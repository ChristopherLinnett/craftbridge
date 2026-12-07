//! One MCP line through an app, for the tests that reach the session through the `mcp` call as well as
//! through the method table.

use craftbridge_core::CraftApp;
use craftbridge_effects::EffectCraftApp;
use serde_json::{Value, json};

/// Answer one MCP line that calls `tool`, refusing as an error what the server answered as a failed
/// tool call.
pub fn mcp_line(app: &mut EffectCraftApp, tool: &str, arguments: &Value) -> Result<Value, String> {
    let message = json!({"jsonrpc": "2.0", "id": 1, "method": "tools/call", "params": {"name": tool, "arguments": arguments}});
    let line = app.mcp(&message.to_string()).ok_or_else(|| format!("`{tool}` through an MCP line is answered"))?;
    let answer: Value = serde_json::from_str(&line).map_err(|error| format!("the line answers JSON: {error}"))?;
    if answer.pointer("/result/isError").and_then(Value::as_bool) == Some(true) {
        let words = answer.pointer("/result/content/0/text").and_then(Value::as_str).unwrap_or("the call failed");
        return Err(format!("`{tool}` through an MCP line: {words}"));
    }
    Ok(answer)
}
