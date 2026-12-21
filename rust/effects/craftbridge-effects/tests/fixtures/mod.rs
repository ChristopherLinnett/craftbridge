//! The documents and the calls the tests of the method table run: a composition from the conformance
//! corpus with two layers added, a template and a project made inside the container from it, and for each
//! method a call that is valid by what the method does and not by what its description says, so a test
//! that holds the description to the call is held to something the description did not write.

use std::path::{Path, PathBuf};

use craftbridge_core::CraftApp;
use craftbridge_effects::EffectCraftApp;
use serde_json::{Value, json};

use crate::scratch::Scratch;

/// A file of the conformance corpus's fixtures, which every platform's runner reads.
pub fn corpus(name: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../conformance/effects/fixtures").join(name)
}

/// The corpus's own script, which builds the composition `R` every call below names as comp 1.
pub fn corpus_script() -> Result<String, String> {
    std::fs::read_to_string(corpus("pass.jsonl")).map_err(|error| format!("the corpus script: {error}"))
}

fn exec(app: &mut EffectCraftApp, command: &str, params: Value) -> Result<Value, String> {
    app.request("exec", json!({"command": command, "params": params})).map_err(|error| format!("`{command}`: {error}"))
}

/// A session holding the corpus's composition and, in it, a solid (layer 1) and a text (layer 2), and a
/// second small composition `F` whose only solid has a hole, which is what a fill fills. `F` is the comp
/// left active, so a call that names no comp still lands on a document the fill has something for.
pub fn document(scratch: &Scratch) -> Result<EffectCraftApp, String> {
    let mut app = scratch.app().map_err(|error| error.to_string())?;
    let report = app.request("replay", json!({"script": corpus_script()?})).map_err(|error| format!("the corpus script: {error}"))?;
    if report.get("ok") != Some(&json!(true)) {
        return Err(format!("the corpus script did not run clean: {report}"));
    }
    exec(&mut app, "layer.newSolid", json!({"name": "Back", "color": "#336699"}))?;
    exec(&mut app, "layer.newText", json!({"text": "Hi"}))?;
    // The hole the fill fills, cut as the fill's own test cuts it: a comp small enough to fill in a test.
    exec(&mut app, "comp.new", json!({"name": "F", "width": 48, "height": 32, "duration": 0.4, "frameRate": 10}))?;
    exec(&mut app, "layer.newSolid", json!({"name": "Bg"}))?;
    exec(&mut app, "layer.addMask", json!({"rect": [20.0, 10.0, 8.0, 8.0], "mode": "subtract"}))?;
    Ok(app)
}

/// The same session once it has a file it saves to, as `save` without a path needs.
#[allow(dead_code)] // read by the binary that leaves keys out; dead code sees one test binary, this module serves both
pub fn saved_document(scratch: &Scratch) -> Result<EffectCraftApp, String> {
    let mut app = document(scratch)?;
    exec(&mut app, "file.saveAs", json!({"path": file(scratch, "kept.ecproj")}))?;
    Ok(app)
}

/// The path of a file of the container.
pub fn file(scratch: &Scratch, name: &str) -> String {
    scratch.path().join(name).display().to_string()
}

/// A project file and a template of the document, made by the app's own commands in the container.
pub struct Made {
    pub project: String,
    pub template: String,
}

pub fn made(scratch: &Scratch) -> Result<Made, String> {
    let mut app = document(scratch)?;
    let project = file(scratch, "made.ecproj");
    exec(&mut app, "file.saveAs", json!({"path": project}))?;
    exec(&mut app, "effect.apply", json!({"comp": 1, "layers": ["Back"], "effect": "fill"}))?;
    exec(&mut app, "essential.addProperty", json!({"comp": 1, "layer": "Back", "path": "effects/#1/color", "name": "Colour"}))?;
    let template = file(scratch, "made.ectemplate");
    exec(&mut app, "essential.exportTemplate", json!({"comp": 1, "path": template}))?;
    Ok(Made { project, template })
}

/// A call of `method` that is valid, giving every key the call must give and, beside them, the optional
/// keys this document can answer for — or nothing where no valid call can be made without work the call's
/// own test does: `template.setMedia` needs a media control on the instance a template opened, which
/// only its own test builds, and opening that instance is itself a change the read-only calls cannot sit beside.
pub fn valid_call(method: &str, scratch: &Scratch, made: &Made) -> Result<Option<Value>, String> {
    let out = |name: &str| file(scratch, name);
    Ok(Some(match method {
        "info" | "new" => json!({}),
        "commands" => json!({"filter": "comp.new", "enabledOnly": true, "schemas": false}),
        "exec" => json!({"command": "layer.newSolid", "params": {"name": "Extra"}}),
        "run" => json!({"steps": [{"command": "layer.newSolid", "params": {"name": "Extra"}}]}),
        "props" => json!({"comp": 1, "layer": 1, "flat": true, "time": 0, "depth": 1}),
        "get" => json!({"comp": 1, "layer": 1, "path": "transform/position", "time": 0}),
        "set" => json!({"comp": 1, "layer": 1, "path": "transform/position", "value": [5, 6], "time": 0, "expression": "[6, 7]"}),
        "open" => json!({"path": made.project}),
        "save" => json!({"path": out("again.ecproj")}),
        "saveAs" => json!({"path": out("copy.ecproj")}),
        "replay" => json!({"script": corpus_script()?, "keepGoing": true}),
        "timings" => json!({"comp": 1, "time": 0, "scale": 0.5, "runs": 1, "play": 1, "gpu": false}),
        "previewRequest" => json!({"comp": 1, "time": 0, "width": 32, "height": 32}),
        "template.open" => json!({"template": made.template, "values": {"Colour": "#aa3300"}}),
        "template.render" => {
            json!({"template": made.template, "values": {"Colour": "#aa3300"}, "output": {"output": out("t.png"), "format": "png", "start": 0, "end": 0.1}})
        }
        "export" => json!({"comp": 1, "output": out("e.png"), "format": "png", "start": 0, "end": 0.1, "resolution": 0.5}),
        "contentFill.generate" => json!({"comp": "F", "layer": "Bg", "outputDir": out("fillout"), "method": "edgeBlend"}),
        _ => return Ok(None),
    }))
}

/// The methods no valid call is made for, and why: the list a test holds the table to, so a method added to
/// the table is given a call or named here.
#[allow(dead_code)] // read by the binary that holds the table to its calls; dead code sees one test binary, this module serves both
pub const NO_CALL: [&str; 1] = ["template.setMedia"];
