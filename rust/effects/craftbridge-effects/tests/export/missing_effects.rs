//! Which exports are refused over an effect nothing provides: the ones the command line refuses, case by
//! case, since an export is held to the effects its render would run and to no other. An effect that is off,
//! or on a layer the render does not draw, costs the export nothing, and an app must be able to export a
//! project that has one.

use super::super::common::Scratch;
use super::super::corpus;
use super::super::{cli, cli_run, steps_document};
use super::{cli_flags, request_of, same_files};
use craftbridge_core::{CancelToken, CraftError, Engine, GpuChoice};
use serde_json::{Value, json};
use std::path::Path;

/// What is exported, and how each side is asked for it.
#[derive(Clone, Copy, PartialEq)]
enum Asked {
    /// The composition of that name.
    Comp(&'static str),
    /// That composition's frames from 0.2 s on.
    From(&'static str),
    /// That composition's work area.
    WorkArea(&'static str),
    /// The project's own queue.
    Queue,
    /// A template of the composition `Card`, beside whatever the project holds.
    Template,
}

/// A case: what it is, the edits made to the corpus's project, whose one composition `Card` has one layer,
/// `Back`, with an effect nothing provides, what is exported, and whether that is refused.
type Case = (&'static str, Vec<(&'static str, Value)>, Asked, bool);

/// The edit that turns a switch of the layer `Back`.
fn switch(name: &str, value: bool) -> (&'static str, Value) {
    ("layer.setSwitch", json!({"comp": 1, "layers": ["Back"], "switch": name, "value": value}))
}

/// The edits that make a second composition of one plain solid, `Whole`.
fn whole() -> Vec<(&'static str, Value)> {
    vec![
        ("comp.new", json!({"name": "Whole", "width": 64, "height": 48, "duration": 0.4, "frameRate": 10})),
        ("layer.newSolid", json!({"comp": "Whole", "name": "Plain", "color": "#884422"})),
    ]
}

/// [`whole`], and `more` after it.
fn whole_and(more: Vec<(&'static str, Value)>) -> Vec<(&'static str, Value)> {
    whole().into_iter().chain(more).collect()
}

/// `Card`, nested in `Whole`.
fn nested() -> (&'static str, Value) {
    ("layer.addItem", json!({"comp": "Whole", "item": "Card"}))
}

/// The edit that queues `comp` as `<comp>.png`; the queue's items are written into the side's own folder.
fn queued(comp: &str) -> (&'static str, Value) {
    ("renderQueue.add", json!({"comp": comp, "format": "png", "output": format!("<OUT>/{comp}.png")}))
}

fn cases() -> Vec<Case> {
    let card = Asked::Comp("Card");
    let plain = |name: &str| ("layer.newSolid", json!({"comp": 1, "name": name, "color": "#884422"}));
    let effects = |mode: &str| ("renderQueue.setRenderSettings", json!({"index": 1, "effects": mode}));
    let ends_early = || ("layer.timing", json!({"comp": 1, "layers": ["Back"], "out": 0.1}));
    let off = || ("effect.toggle", json!({"comp": 1, "layer": "Back", "effect": 1, "value": false}));
    vec![
        ("an effect its render runs", vec![], card, true),
        ("an effect that is off", vec![off()], card, false),
        ("a hidden layer", vec![switch("video", false)], card, false),
        ("a layer whose effects are off", vec![switch("fx", false)], card, false),
        (
            "a layer another one's solo hides",
            vec![plain("Solo"), ("layer.setSwitch", json!({"comp": 1, "layers": ["Solo"], "switch": "solo", "value": true}))],
            card,
            false,
        ),
        ("a guide layer", vec![plain("Seen"), switch("guide", true)], card, false),
        (
            "a hidden layer another one takes its matte from",
            vec![switch("video", false), plain("Matted"), ("layer.setTrackMatte", json!({"comp": 1, "layer": "Matted", "matte": "Back"}))],
            card,
            true,
        ),
        ("a layer that ends before the frames exported", vec![plain("Long"), ends_early()], Asked::From("Card"), false),
        ("the same layer where the frames exported reach it", vec![plain("Long"), ends_early()], card, true),
        (
            "a layer that ends before the work area",
            vec![plain("Long"), ends_early(), ("comp.workArea", json!({"comp": 1, "start": 0.2, "end": 0.4}))],
            Asked::WorkArea("Card"),
            false,
        ),
        ("a nested composition", whole_and(vec![nested()]), Asked::Comp("Whole"), true),
        ("a nested composition whose layer is hidden", whole_and(vec![nested(), switch("video", false)]), Asked::Comp("Whole"), false),
        ("another composition", whole(), Asked::Comp("Whole"), false),
        ("another item waiting in the queue", whole_and(vec![queued("Card")]), Asked::Comp("Whole"), false),
        ("the queue", whole_and(vec![queued("Whole"), queued("Card")]), Asked::Queue, true),
        (
            "an item of the queue that is not to render",
            whole_and(vec![queued("Whole"), queued("Card"), ("renderQueue.setRender", json!({"index": 2, "render": false}))]),
            Asked::Queue,
            false,
        ),
        ("an item of the queue that renders without effects", vec![queued("Card"), effects("allOff")], Asked::Queue, false),
        ("an item of the queue that renders with every effect", vec![switch("fx", false), queued("Card"), effects("allOn")], Asked::Queue, true),
        ("a template", vec![], Asked::Template, true),
        ("a template whose effect is off", vec![off()], Asked::Template, false),
    ]
}

/// The edits as one side runs them, after the project is opened: the output folder `out` of the side in
/// place of its marker.
fn steps(edits: &[(&str, Value)], out: &Path) -> Vec<(String, Value)> {
    let put = |value: &Value| match value {
        Value::String(text) => json!(text.replace("<OUT>", &out.display().to_string())),
        other => other.clone(),
    };
    edits
        .iter()
        .map(|(command, params)| {
            let params = params.as_object().into_iter().flatten().map(|(key, value)| (key.clone(), put(value)));
            ((*command).to_string(), Value::Object(params.collect()))
        })
        .collect()
}

/// The words of a refusal up to the end of the effects it names: after them the command line names its own
/// flag, and the plugin the request's field.
fn named(words: &str) -> String {
    words.split(". ").next().unwrap_or_default().to_string()
}

/// The command line's side of a case: nothing when it rendered, or the words it refused in.
fn command_line(scratch: &Scratch, fixture: &str, (_, edits, asked, _): &Case, allow: bool, out: &Path) -> Result<Option<String>, String> {
    let (project, template) = (scratch.root().join("case.ecproj").display().to_string(), scratch.root().join("case.ectemplate").display().to_string());
    let mut made = vec![("file.open".to_string(), json!({"path": fixture}))];
    made.extend(steps(edits, out));
    made.push(("essential.addProperty".to_string(), json!({"comp": 1, "layer": "Back", "path": "transform/opacity", "name": "Opacity"})));
    made.push(("essential.exportTemplate".to_string(), json!({"comp": 1, "path": template})));
    made.push(("file.saveAs".to_string(), json!({"path": project})));
    cli_run(scratch.root(), &made)?.doc()?;
    let file = out.join("frame.png").display().to_string();
    let mut args: Vec<String> = ["render", "--json"].map(String::from).to_vec();
    match asked {
        Asked::Queue => args.extend(["--project".to_string(), project, "--queue".to_string()]),
        Asked::Template => args.extend(["--template".to_string(), template, "--out".to_string(), file]),
        Asked::Comp(_) | Asked::From(_) | Asked::WorkArea(_) => {
            args.extend(["--project".to_string(), project, "--out".to_string(), file]);
            args.extend(cli_flags(&flags(*asked)));
        }
    }
    if allow {
        args.push("--allow-missing-effects".to_string());
    }
    let answer = cli(scratch.root(), &args.iter().map(String::as_str).collect::<Vec<_>>())?;
    match answer.doc()?.get("error") {
        None => Ok(None),
        Some(words) => Ok(Some(named(words.as_str().unwrap_or_default().trim_start_matches("render: ")))),
    }
}

/// The flags of the command line, and the fields of the request, that ask for one composition.
fn flags(asked: Asked) -> Vec<super::Flag> {
    match asked {
        Asked::Comp(comp) => vec![("--comp", "comp", json!(comp))],
        Asked::From(comp) => vec![("--comp", "comp", json!(comp)), ("--start", "start", json!(0.2))],
        Asked::WorkArea(comp) => vec![("--comp", "comp", json!(comp)), ("--work-area", "workArea", json!(true))],
        Asked::Queue | Asked::Template => vec![],
    }
}

/// The plugin's side of the same case.
fn plugin(scratch: &Scratch, fixture: &str, (_, edits, asked, _): &Case, allow: bool, out: &Path) -> Result<Option<String>, String> {
    let engine = Engine::start(scratch.app().map_err(|e| e.to_string())?, GpuChoice::CpuOnly).map_err(|e| e.to_string())?;
    let run = |method: &str, params: Value| engine.request(method, params).map_err(|e| format!("`{method}`: {e}"));
    run("open", json!({"path": fixture}))?;
    if !edits.is_empty() {
        run("run", json!({"steps": steps_document(&steps(edits, out))}))?;
    }
    let mut request = if *asked == Asked::Queue { json!({"queue": true}) } else { request_of(&flags(*asked), &out.join("frame.png")) };
    if let (true, Some(fields)) = (allow, request.as_object_mut()) {
        fields.insert("allowMissingEffects".to_string(), json!(true));
    }
    let (method, params) = if *asked == Asked::Template {
        ("template.render", json!({"template": scratch.path().join("case.ectemplate").display().to_string(), "output": request}))
    } else {
        ("export", request)
    };
    let answer = engine.request_with_progress(method, params, |_, _, _| {}, &CancelToken::new());
    engine.close().map_err(|e| e.to_string())?;
    match answer {
        Ok(_) => Ok(None),
        Err(CraftError::CommandFailed { command, message, step: None }) if command == "renderQueue.render" => Ok(Some(named(&message))),
        Err(other) => Err(format!("refused as another failure: {other:?}")),
    }
}

/// One case on both sides: whether they agree with each other and with the case, and, where they rendered,
/// whether they wrote the same files.
fn compared(case: &Case, allow: bool) -> Result<(), String> {
    let scratch = Scratch::new().map_err(|e| e.to_string())?;
    let fixture = scratch.path().join("missing-effect.ecproj");
    std::fs::write(&fixture, corpus::fixture("missing-effect.ecproj")?).map_err(|e| format!("the fixture is written: {e}"))?;
    let fixture = fixture.display().to_string();
    let (cli_out, plugin_out) = (scratch.root().join("cli-out"), scratch.path().join("plugin-out"));
    for dir in [&cli_out, &plugin_out] {
        std::fs::create_dir(dir).map_err(|e| e.to_string())?;
    }
    let theirs = command_line(&scratch, &fixture, case, allow, &cli_out)?;
    std::fs::copy(scratch.root().join("case.ectemplate"), scratch.path().join("case.ectemplate")).map_err(|e| format!("the template is copied: {e}"))?;
    let ours = plugin(&scratch, &fixture, case, allow, &plugin_out)?;
    if ours != theirs {
        return Err(format!("the plugin answered {ours:?}, the command line {theirs:?}"));
    }
    if ours.is_some() != (case.3 && !allow) {
        return Err(format!("both sides answered {ours:?}"));
    }
    if ours.is_none() { same_files(&plugin_out, &cli_out).map(drop) } else { Ok(()) }
}

/// Every case is refused by both sides or by neither, in the same words up to the list of the effects, and
/// one that is not refused writes the command line's files. A refused one renders on both sides once the
/// request allows it.
#[test]
fn an_export_is_refused_over_a_missing_effect_where_the_command_line_refuses_it() {
    let mut failures = Vec::new();
    for case in cases() {
        for allow in [false, true] {
            if allow && !case.3 {
                continue;
            }
            if let Err(why) = compared(&case, allow) {
                failures.push(format!("{}, allowed {allow}: {why}", case.0));
            }
        }
    }
    assert!(failures.is_empty(), "{failures:#?}");
}
