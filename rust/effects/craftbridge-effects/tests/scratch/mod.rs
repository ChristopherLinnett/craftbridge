//! The scratch folders every test of this crate that starts an app runs on: a container with the
//! working folders inside it, and nothing else. A test binary compiles only the helpers it declares,
//! and dead-code analysis is per binary, so this module holds what every one of them uses; what only
//! some use sits in their own modules (`common` for the confinement tests, `fontlisting` for the font
//! tests), built over [`Scratch::build`]. The helpers answer `Result` like every helper of a test in
//! this repository, so the unwraps sit in the `#[test]` functions, where the lint rules let them.

use std::path::{Path, PathBuf};

use serde_json::{Value, json};

use craftbridge_core::{CraftApp, CraftError, Result, folders::Folders};
use craftbridge_effects::EffectCraftApp;
use tempfile::TempDir;

pub struct Scratch {
    // Dead code is weighed one test binary at a time, while this module stands for all of them: a
    // binary that holds the folder without asking its temporary directory for anything still needs
    // the field, because that directory lives and goes with the value of the field.
    #[allow(dead_code)]
    pub dir: TempDir,
    pub folders: Folders,
}

impl Scratch {
    pub fn new() -> Result<Self> {
        Self::build(None, Vec::new())
    }

    /// The folders of an app that has the given bundle and font folders, set before the folders are
    /// prepared, as an app's are.
    pub fn build(bundle: Option<PathBuf>, fonts: Vec<PathBuf>) -> Result<Self> {
        let dir = temporary("a scratch folder")?;
        let folders = folders_in(&dir.path().join("container"), bundle, fonts);
        folders.prepare()?;
        Ok(Self { dir, folders })
    }

    pub fn path(&self) -> &Path {
        &self.folders.container
    }

    /// The scratch folder the container sits in; the command line runs in it.
    #[allow(dead_code)] // read by the binaries that run the command line; dead code sees one binary, this module serves all
    pub fn root(&self) -> &Path {
        self.dir.path()
    }

    pub fn app(&self) -> Result<EffectCraftApp> {
        EffectCraftApp::new(&self.folders)
    }
}

/// The folders an app keeps inside `container`, as every test of the crate lays them out, and so as a
/// second process started on the same container finds them.
pub fn folders_in(container: &Path, bundle: Option<PathBuf>, fonts: Vec<PathBuf>) -> Folders {
    Folders { bundle, fonts, ..Folders::inside(container.to_path_buf(), ".") }
}

pub fn temporary(what: &str) -> Result<TempDir> {
    tempfile::tempdir().map_err(|e| CraftError::io(format!("{what}: {e}")))
}

/// Answer one MCP line that calls `tool`, refusing as an error what the server answered as a
/// failed tool call.
#[allow(dead_code)] // read by the binaries that open MCP lines; dead code sees one binary, this module serves all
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
