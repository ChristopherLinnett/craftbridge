//! The documents and the calls the tests of the method table run: a composition from the conformance
//! corpus with two layers added, a template and a project made inside the container from it, and for each
//! method a call that is valid by what the method does and not by what its description says, so a test
//! that holds the description to the call is held to something the description did not write.

use craftbridge_core::{CraftApp, CraftError, GpuChoice, GpuDevice, PixelFormat};
use craftbridge_effects::{Door, EffectCraftApp};
use serde_json::{Value, json};
use std::sync::atomic::Ordering;

use crate::corpus;
use crate::scratch::Scratch;
use crate::window;

/// The corpus's own script, which builds the composition `R` every call below names as comp 1.
pub fn corpus_script() -> Result<&'static str, String> {
    std::str::from_utf8(corpus::fixture("pass.jsonl")?).map_err(|error| format!("the corpus script: {error}"))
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
pub fn saved_document(scratch: &Scratch) -> Result<EffectCraftApp, String> {
    let mut app = document(scratch)?;
    exec(&mut app, "file.saveAs", json!({"path": file(scratch, "kept.ecproj")}))?;
    Ok(app)
}

/// The path of a file of the container.
pub fn file(scratch: &Scratch, name: &str) -> String {
    scratch.path().join(name).display().to_string()
}

/// A project file and the templates of the document, made by the app's own commands in the container.
pub struct Made {
    pub project: String,
    /// A template with a Colour control, which `template.open` and `template.render` take.
    pub template: String,
    /// A template with a Photo media control, and the picture to put in its place.
    pub media_template: String,
    pub replacement: String,
}

pub fn made(scratch: &Scratch) -> Result<Made, String> {
    let mut app = document(scratch)?;
    let project = file(scratch, "made.ecproj");
    exec(&mut app, "file.saveAs", json!({"path": project}))?;
    exec(&mut app, "effect.apply", json!({"comp": 1, "layers": ["Back"], "effect": "fill"}))?;
    exec(&mut app, "essential.addProperty", json!({"comp": 1, "layer": "Back", "path": "effects/#1/color", "name": "Colour"}))?;
    let template = file(scratch, "made.ectemplate");
    exec(&mut app, "essential.exportTemplate", json!({"comp": 1, "path": template}))?;
    let mut media_app = scratch.app().map_err(|error| error.to_string())?;
    let (media_template, replacement) = crate::media_template::make_over(&mut media_app, scratch.path(), (96, 64), 1.0, "Arial", [200, 30, 30], "Photo")?;
    Ok(Made { project, template, media_template: media_template.display().to_string(), replacement: replacement.display().to_string() })
}

/// A session and the calls that are valid on it for one method: the first gives the keys the call must give
/// and as many of the others as sit beside one another, and each one after it gives the keys the ones
/// before it could not, so that every key a method takes is given in some valid call.
pub struct Prepared {
    pub app: EffectCraftApp,
    pub calls: Vec<Value>,
}

/// Each of `method`'s valid calls made on a session prepared for it alone, `each` handed the session and the
/// call: a call is valid on the session prepared with it, as `template.setMedia`'s names the instance by the
/// identity that session's open was given, which no other session's instance has.
pub fn on_own_sessions(method: &str, scratch: &Scratch, made: &Made, mut each: impl FnMut(&mut EffectCraftApp, Value)) -> Result<(), String> {
    let count = prepared(method, scratch, made)?.calls.len();
    for at in 0..count {
        let mut session = prepared(method, scratch, made)?;
        let call = session.calls.get(at).cloned().ok_or_else(|| format!("`{method}`: a session prepared fewer calls than {count}"))?;
        each(&mut session.app, call);
    }
    Ok(())
}

/// How the call of `door` answers `params`: with nothing once the picture is made, or with its refusal. A
/// `present` draws into a window that is gone, so the loss that ends one that reached the surface refuses
/// nothing of the request.
pub fn through(app: &mut EffectCraftApp, door: &Door, params: Value) -> Result<(), CraftError> {
    match door.call {
        "frame" => app.frame(params, PixelFormat::Rgba8Straight).map(drop),
        "present" => {
            let (mut surface, acquired) = window::gone(&GpuDevice::request(GpuChoice::Preferred)).map_err(CraftError::gpu)?;
            app.present(params, &mut surface).or_else(|error| if acquired.load(Ordering::SeqCst) == 0 { Err(error) } else { Ok(()) })
        }
        other => Err(CraftError::unsupported(format!("the tests make no call `{other}`"))),
    }
}

/// The session `method`, a method or a door by its name, is called on, and its valid calls. A session holds
/// the document and the file it saves to; the session of `template.setMedia` holds the instance of a template
/// with a media control as well, which the call names as `template.open` answered it, so the call needs that
/// setup before anything is read of the document.
pub fn prepared(method: &str, scratch: &Scratch, made: &Made) -> Result<Prepared, String> {
    let out = |name: &str| file(scratch, name);
    let mut app = saved_document(scratch)?;
    let colour = json!({"Colour": "#aa3300"});
    let export = |output: &str, more: Value| {
        let mut call = json!({"comp": 1, "output": out(output), "start": 0, "end": 0.1});
        if let (Some(call), Some(more)) = (call.as_object_mut(), more.as_object()) {
            call.extend(more.clone());
        }
        call
    };
    let calls = match method {
        "info" | "new" => vec![json!({})],
        "commands" => vec![json!({"filter": "comp.new", "enabledOnly": true, "schemas": false})],
        "exec" => vec![json!({"command": "layer.newSolid", "params": {"name": "Extra"}})],
        "run" => vec![json!({"steps": [{"command": "layer.newSolid", "params": {"name": "Extra"}}]})],
        "props" => vec![json!({"comp": 1, "layer": 1, "flat": true, "time": 0, "depth": 1})],
        "get" => vec![json!({"comp": 1, "layer": 1, "path": "transform/position", "time": 0})],
        "set" => vec![json!({"comp": 1, "layer": 1, "path": "transform/position", "value": [5, 6], "time": 0, "expression": "[6, 7]"})],
        "open" => vec![json!({"path": made.project})],
        "save" => vec![json!({"path": out("again.ecproj")})],
        "saveAs" => vec![json!({"path": out("copy.ecproj")})],
        "replay" => vec![json!({"script": corpus_script()?, "keepGoing": true})],
        "timings" => vec![json!({"comp": 1, "time": 0, "scale": 0.5, "runs": 1, "play": 1, "gpu": false})],
        "previewRequest" => vec![json!({"comp": 1, "time": 0, "width": 32, "height": 32})],
        "template.open" => vec![json!({"template": made.template, "values": colour})],
        "template.render" => {
            vec![json!({"template": made.template, "values": colour, "output": {"output": out("t.png"), "format": "png", "start": 0, "end": 0.1}})]
        }
        "export" => {
            // The project's own queue is what `queue` renders: one item is waiting in it.
            exec(&mut app, "renderQueue.add", json!({"comp": 1, "output": out("queued.png"), "format": "png", "start": 0, "end": 0.1}))?;
            vec![
                export(
                    "e1.png",
                    json!({"format": "png", "resolution": 0.5, "quality": "best", "channels": "rgb", "workArea": true, "allowMissing": true, "allowMissingEffects": true}),
                ),
                export("e2.png", json!({"format": "png", "scale": "half", "fps": 10, "jpegQuality": 80})),
                export(
                    "e3.mp4",
                    json!({"format": "h264", "bitrate": 500, "profile": "main", "level": "4.0", "rateControl": "bitrate", "videoQuality": 60, "keyint": 5, "audio": "off", "hardware": true}),
                ),
                export("e4.webm", json!({"format": "webm", "webmCodec": "vp9", "audio": "off"})),
                export("e5.mov", json!({"format": "prores", "prores": "hq", "audio": "off"})),
                export("e6.exr", json!({"format": "exr", "exrCompression": "zip", "exrDepth": "half"})),
                export("e7.wav", json!({"format": "wav", "audioBitrate": 96, "opusApp": "audio"})),
                json!({"queue": true}),
            ]
        }
        "contentFill.generate" => vec![
            json!({"comp": "F", "layer": "Bg", "outputDir": out("fillout"), "method": "edgeBlend"}),
            json!({"comp": "F", "layer": "Bg", "outputDir": out("fillout2"), "method": "surface", "range": "workArea", "alphaExpansion": 2,
                   "lightingCorrection": "none", "referenceLayer": "Bg", "referenceTime": 0, "wait": true}),
        ],
        "frame" | "present" => vec![json!({"comp": 1, "time": 0, "maxSide": 16, "transparent": true}), json!({"comp": 1, "frame": 0, "scale": 0.25})],
        "template.frame" => vec![json!({"template": made.template, "values": colour, "frame": {"maxSide": 16}})],
        "template.setMedia" => {
            let opened =
                app.request("template.open", json!({"template": made.media_template})).map_err(|error| format!("the media template opens: {error}"))?;
            let named = |key: &str| opened.get(key).cloned().ok_or_else(|| format!("`template.open` answered no `{key}`: {opened}"));
            vec![json!({"instance": named("instance")?, "control": "Photo", "path": made.replacement})]
        }
        other => return Err(format!("`{other}` has no valid call: give it one, or the table holds a method these tests do not know")),
    };
    Ok(Prepared { app, calls })
}
