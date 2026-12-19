//! `template.setMedia` and `template.open`'s `instance`: a media control of an instance already open
//! is pointed at a file as a media value given to the open is applied, in one undo step, and a file
//! that does not import, a control the instance lacks or one the file cannot stand in for is refused
//! in the words the open refuses it in, with the project left as it was. A composition, a layer or a
//! control named so that it reads as a batch reference is set as well, by the numbers the rehearsal
//! resolved; every set that lands is checked against the replacement file's own name, so a set that
//! kept the template's footage could not pass.

use super::{REPLACEMENT, make, make_media, opened, sam, template_params};
use crate::common::Scratch;
use craftbridge_core::{CraftApp, CraftError, PixelFormat};
use craftbridge_effects::EffectCraftApp;
use serde_json::{Value, json};
use std::path::Path;

/// The method under test.
const SET_MEDIA: &str = "template.setMedia";
/// The name the wrapper composition takes in the test below: what a batch would read as a reference
/// to its second step, while every engine command reads it as a name.
const COMPOSITION: &str = "$2";
/// The name the instance's layer takes in that test, of the same reading as the first step.
const LAYER: &str = "$1";

/// One `exec` of `command`.
fn exec(app: &mut EffectCraftApp, command: &str, params: Value) -> Result<Value, CraftError> {
    app.request("exec", json!({"command": command, "params": params}))
}

/// `template.setMedia` of the control `control` of the instance `opened` names, to the file at `path`.
fn set_media(app: &mut EffectCraftApp, opened: &Value, control: &str, path: &Path) -> Result<Value, CraftError> {
    app.request(SET_MEDIA, json!({"comp": opened["comp"], "layer": opened["instance"], "control": control, "path": path.display().to_string()}))
}

/// The instance's controls, as `essential.instance` reads them back.
fn controls(app: &mut EffectCraftApp, opened: &Value) -> Result<Value, CraftError> {
    exec(app, "essential.instance", json!({"comp": opened["comp"], "layer": opened["instance"]}))
        .map(|answer| answer.get("controls").cloned().unwrap_or_default())
}

/// The item the instance's media control `name` shows, which `essential.instance` reads back as the number
/// the control holds.
fn shown(app: &mut EffectCraftApp, opened: &Value, name: &str) -> Result<Option<f64>, CraftError> {
    let controls = controls(app, opened)?;
    let control = controls.as_array().into_iter().flatten().find(|control| control["name"] == name);
    Ok(control.and_then(|control| control["value"].as_f64()))
}

/// The name of the item the instance's media control `name` shows: the number read from the controls
/// is resolved through `project.summary`, which is what tells the replacement's footage from the
/// footage the template was made with — both are items, and a number alone cannot tell them apart.
fn shown_name(app: &mut EffectCraftApp, opened: &Value, name: &str) -> Result<Option<String>, CraftError> {
    let Some(item) = shown(app, opened, name)? else {
        return Ok(None);
    };
    let summary = exec(app, "project.summary", json!({}))?;
    let listed = summary.get("items").and_then(Value::as_array).into_iter().flatten().find(|listed| listed.get("id").and_then(Value::as_f64) == Some(item));
    Ok(listed.and_then(|listed| listed["name"].as_str()).map(str::to_owned))
}

/// Check that the instance's control `name` shows the footage `answer` names: `answer` is an
/// `essential.set` answer, the item shown is the `item` it carries, and that item, resolved through
/// `project.summary`, is the replacement file's own footage — not the footage the template was made
/// with, which is an item too and would satisfy a number alone.
fn assert_shows_replacement(app: &mut EffectCraftApp, opened: &Value, name: &str, answer: &Value) -> Result<(), CraftError> {
    let item = answer.get("item").and_then(Value::as_f64);
    assert!(item.is_some(), "the answer is `essential.set`'s own, naming the imported item: {answer}");
    assert_eq!(shown(app, opened, name)?, item, "the control shows the imported footage");
    assert_eq!(shown_name(app, opened, name)?.as_deref(), Some(REPLACEMENT), "the shown item is the replacement footage, not the template's own");
    Ok(())
}

/// The states of the session's history, as `edit.history.list` lists them.
fn history(app: &mut EffectCraftApp) -> Result<Vec<Value>, CraftError> {
    exec(app, "edit.history.list", json!({})).map(|list| list.get("states").and_then(Value::as_array).cloned().unwrap_or_default())
}

/// What a refused call leaves as it was: the project, the instance's controls and the whole history.
fn state(app: &mut EffectCraftApp, opened: &Value) -> Result<Value, CraftError> {
    let project = app.request("info", json!({}))?.get("project").cloned().unwrap_or_default();
    Ok(json!([project, controls(app, opened)?, exec(app, "edit.history.list", json!({}))?]))
}

#[test]
fn a_media_control_of_an_open_instance_is_set_from_a_file_as_one_undo_step() {
    let scratch = Scratch::new().expect("a scratch folder");
    let (template, photo) = make(&scratch, (96, 64), 1.0, "Arial").expect("the template is made");
    let (mut app, opened) = opened(&scratch, &template).expect("the template opens");
    let own = shown(&mut app, &opened, "Photo").expect("the controls read");
    let (before, states) = (state(&mut app, &opened).expect("the state reads"), history(&mut app).expect("the history lists").len());
    let answer = set_media(&mut app, &opened, "Photo", &photo).expect("the media control is set");
    let item = answer["item"].as_f64();
    assert!(item.is_some() && item != own, "the answer is `essential.set`'s, naming the item imported: {answer}");
    assert_eq!(shown(&mut app, &opened, "Photo").expect("the controls read"), item, "the control shows the imported footage");
    assert_eq!(shown_name(&mut app, &opened, "Photo").expect("the shown item reads").as_deref(), Some(REPLACEMENT), "the item is the file's footage");
    let after = history(&mut app).expect("the history lists");
    assert_eq!(after.len(), states + 1, "the import and the set are one undo step");
    assert_eq!(after.last().map(|step| step["label"].clone()), Some(json!("Replace Media")), "named as the engine names a replacement");
    exec(&mut app, "edit.undo", json!({})).expect("the step is undone");
    let undone = state(&mut app, &opened).expect("the state reads");
    assert_eq!((&undone[0], &undone[1]), (&before[0], &before[1]), "one undo takes back the set and the import together");
}

/// `engine.batch` rewrites a string parameter that begins `$` and a step number as a reference to
/// that step (`batch.rs:17-53` at the pin), so a control named `$2` reads as a reference to the set,
/// which has not run. The batch names the control by its number instead, so the control's name never
/// reaches the batch: the open's media value and `template.setMedia` both set such a control. Each
/// check resolves the item shown through `project.summary` and names the replacement's file: the
/// template's own media is an item too, so a set that kept the original would show a number as well.
#[test]
fn a_media_control_whose_name_reads_as_a_batch_reference_is_set_by_the_open_and_by_set_media() {
    let scratch = Scratch::new().expect("a scratch folder");
    for name in ["$2", "$1", "$1.items.0"] {
        let (template, photo) = make_media(&scratch, (96, 64), 1.0, "Arial", name).expect("a template whose media control bears that name");
        let (mut app, opened) = opened(&scratch, &template).expect("the template opens");
        let answer = set_media(&mut app, &opened, name, &photo).expect("the control named like a batch reference is set");
        assert!(answer["control"].is_number(), "the set answers the control's number, which is what the batch sends: {answer}");
        assert_shows_replacement(&mut app, &opened, name, &answer).expect("the control reads");
        let mut fresh = scratch.app().expect("the app starts");
        let at_open = fresh
            .request("template.open", template_params(&template, Some(&json!({ name: photo.display().to_string() }))))
            .expect("the open sets the control named like a batch reference too");
        assert_eq!(
            shown_name(&mut fresh, &at_open, name).expect("the shown item reads").as_deref(),
            Some(REPLACEMENT),
            "the open's value reached the control: the item it shows is the replacement footage"
        );
    }
}

/// The rehearsal resolves the `comp` and `layer` selectors the same way every engine command does:
/// `comp_id` and `resolve_layer` at the pin take a name as readily as a number, so a wrapper or an
/// instance layer can be named `$2` — the very string `engine.batch` would read as a reference to
/// one of its own steps, rewriting it at commit into a step's answer: a set that fails after all, or
/// aims at a layer other than the one rehearsed. The batch names both selectors, as it names the
/// control, by the numbers the rehearsal resolved them to, so such names set the instance they name.
#[test]
fn an_instance_named_by_selectors_that_read_as_batch_references_is_set_by_the_numbers_rehearsal_resolved() {
    let scratch = Scratch::new().expect("a scratch folder");
    let (template, photo) = make(&scratch, (96, 64), 1.0, "Arial").expect("the template is made");
    let (mut app, opened) = opened(&scratch, &template).expect("the template opens");
    let (wrapper, instance) = (opened.get("comp").expect("the open named the wrapper"), opened.get("instance").expect("the open named the instance layer"));
    exec(&mut app, "project.rename", json!({"item": wrapper, "name": COMPOSITION})).expect("the wrapper is named like a batch reference");
    exec(&mut app, "layer.rename", json!({"comp": wrapper, "layer": instance, "name": LAYER})).expect("the instance layer is named like a batch reference");
    for (comp, layer) in [(json!(COMPOSITION), instance.clone()), (wrapper.clone(), json!(LAYER)), (json!(COMPOSITION), json!(LAYER))] {
        let answer = app
            .request(SET_MEDIA, json!({"comp": comp, "layer": layer, "control": "Photo", "path": photo.display().to_string()}))
            .expect("a call naming the instance by selectors that read as batch references is one undo step, not a refused commit");
        assert_shows_replacement(&mut app, &opened, "Photo", &answer).expect("the control of the instance named by name reads");
    }
}

#[test]
fn a_media_value_given_to_the_open_and_one_set_after_it_make_the_same_instance() {
    let scratch = Scratch::new().expect("a scratch folder");
    let (template, photo) = make(&scratch, (96, 64), 1.0, "Arial").expect("the template is made");
    let mut given = scratch.app().expect("the app starts");
    let at_open = given.request("template.open", template_params(&template, Some(&sam(&photo)))).expect("the template opens with its values");
    let (mut later, opened) = opened(&scratch, &template).expect("the template opens");
    let untouched = later.frame(json!({"comp": opened["comp"]}), PixelFormat::Png).expect("the instance renders").data;
    exec(&mut later, "essential.set", json!({"comp": opened["comp"], "layer": opened["instance"], "control": "Name", "value": "Sam"}))
        .expect("the name is set");
    set_media(&mut later, &opened, "Photo", &photo).expect("the media control is set");
    assert_eq!(opened["comp"], at_open["comp"]);
    // The undo steps' names too: the open's media value is one Replace Media step, as the set's is.
    let read = |app: &mut EffectCraftApp, answer: &Value| {
        let steps: Vec<Value> = history(app).expect("the history lists").iter().map(|step| step["label"].clone()).collect();
        (controls(app, answer).expect("the controls read"), app.request("info", json!({})).expect("info")["project"].clone(), steps)
    };
    assert_eq!(read(&mut later, &opened), read(&mut given, &at_open), "the same controls, items, layers and undo steps");
    let frame = |app: &mut EffectCraftApp| app.frame(json!({"comp": opened["comp"]}), PixelFormat::Png).expect("the instance renders").data;
    let set_later = frame(&mut later);
    assert!(set_later == frame(&mut given), "the same frame");
    assert!(set_later != untouched, "the comparison bites: the values change the frame");
}

#[test]
fn a_file_the_instance_cannot_show_is_refused_as_the_open_refuses_it_and_changes_nothing() {
    let scratch = Scratch::new().expect("a scratch folder");
    let (template, _) = make(&scratch, (96, 64), 1.0, "Arial").expect("the template is made");
    let at = |name: &str| scratch.path().join(name);
    std::fs::write(at("note.txt"), "no picture").expect("a text file");
    std::fs::create_dir(at("empty")).expect("an empty folder");
    let fixture = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../conformance/effects/fixtures/tone.wav");
    std::fs::copy(fixture, at("tone.wav")).expect("a sound with no picture");
    let mut saver = scratch.app().expect("the app starts");
    exec(&mut saver, "comp.new", json!({"name": "Other", "width": 8, "height": 8, "duration": 1, "frameRate": 10})).expect("a comp");
    saver.request("saveAs", json!({"path": at("other.ecproj").display().to_string()})).expect("a project file");
    let outside = scratch.outside_file().expect("a file outside the container");
    let not_footage = |path: &Path| format!("control `Photo`: {} did not import as footage", path.display());
    let cases: Vec<(&str, std::path::PathBuf, Option<String>)> = vec![
        ("Photo", at("none.png"), None),
        ("Photo", at("note.txt"), None),
        ("Photo", at("empty"), Some(not_footage(&at("empty")))),
        ("Photo", at("other.ecproj"), Some(not_footage(&at("other.ecproj")))),
        ("Photo", at("tone.wav"), None),
        ("Nope", at(super::REPLACEMENT), None),
        ("Photo", outside.clone(), None),
    ];
    for (control, path, words) in cases {
        let (mut app, opened) = opened(&scratch, &template).expect("the template opens");
        let before = state(&mut app, &opened).expect("the state reads");
        let refused = set_media(&mut app, &opened, control, &path).expect_err("refused");
        assert_eq!(state(&mut app, &opened).expect("the state reads"), before, "{}: a refused file changes nothing", path.display());
        let mut fresh = scratch.app().expect("the app starts");
        let at_open = fresh
            .request("template.open", template_params(&template, Some(&json!({control: path.display().to_string()}))))
            .expect_err("the open refuses it too");
        assert_eq!(refused, at_open, "{}: refused as the open refuses it", path.display());
        if let Some(words) = words {
            assert_eq!(refused, CraftError::command_failed("file.import", words, None), "in the runner's words");
        }
    }
    // The two refusals of a file that does not import, as the runner words them, and the two the
    // engine's own calls make: a missing control is not found, and a file outside the container is
    // the confinement's to refuse, in the words an import of it is refused in.
    let (mut app, opened) = opened(&scratch, &template).expect("the template opens");
    let missing = set_media(&mut app, &opened, "Photo", &at("none.png")).expect_err("refused");
    let missing_words = format!("control `Photo`: cannot import {}: ", at("none.png").display());
    assert!(
        matches!(&missing, CraftError::CommandFailed { command, message, step: None } if command == "file.import" && message.starts_with(&missing_words)),
        "{missing:?}"
    );
    let lacked = set_media(&mut app, &opened, "Nope", &at(super::REPLACEMENT)).expect_err("refused");
    assert!(matches!(lacked, CraftError::NotFound { .. }), "{lacked:?}");
    let confined = set_media(&mut app, &opened, "Photo", &outside).expect_err("refused");
    let imported = exec(&mut app, "file.import", json!({"paths": [outside.display().to_string()]})).expect_err("refused");
    assert!(matches!(confined, CraftError::Io { .. }) && confined == imported, "{confined:?} against {imported:?}");
}

#[test]
fn the_instance_is_the_layer_the_open_answered_whatever_else_the_wrapper_holds() {
    // An app may add layers to the wrapper: a new one goes on top, so the wrapper's first layer is no
    // longer the instance, and the instance the open answered still is.
    let scratch = Scratch::new().expect("a scratch folder");
    let (template, photo) = make(&scratch, (96, 64), 1.0, "Arial").expect("the template is made");
    let (mut app, opened) = opened(&scratch, &template).expect("the template opens");
    exec(&mut app, "layer.newSolid", json!({"comp": opened["comp"], "name": "Over", "color": "#000000"})).expect("a layer over the instance");
    let layers = exec(&mut app, "comp.info", json!({"comp": opened["comp"]})).expect("the wrapper reads")["layers"].clone();
    assert_eq!(layers.as_array().map(Vec::len), Some(2), "{layers}");
    assert_ne!(layers[0]["id"], opened["instance"], "the wrapper's first layer is the new one");
    let item = set_media(&mut app, &opened, "Photo", &photo).expect("the media control is set")["item"].as_f64();
    assert!(item.is_some(), "the answer names the item imported");
    assert_eq!(shown(&mut app, &opened, "Photo").expect("the controls read"), item);
}

#[test]
fn a_set_media_call_the_method_cannot_read_is_refused_before_anything_runs() {
    let scratch = Scratch::new().expect("a scratch folder");
    let (template, photo) = make(&scratch, (96, 64), 1.0, "Arial").expect("the template is made");
    let (mut app, opened) = opened(&scratch, &template).expect("the template opens");
    let before = state(&mut app, &opened).expect("the state reads");
    let path = photo.display().to_string();
    let whole = json!({"comp": opened["comp"], "layer": opened["instance"], "control": "Photo", "path": path});
    // The whole call with the parameter `key` left out, or given as `value`.
    let changed = |key: &str, value: Option<Value>| {
        let mut params = whole.clone();
        if let Some(fields) = params.as_object_mut() {
            match value {
                Some(value) => fields.insert(key.to_string(), value),
                None => fields.remove(key),
            };
        }
        params
    };
    let cases = [
        (json!(5), "`template.setMedia`: its parameters must be a JSON object"),
        (changed("nope", Some(json!(1))), "`template.setMedia`: unknown parameter(s) `nope`; it takes `comp`, `layer`, `control`, `path`"),
        (changed("comp", None), "`template.setMedia`: needs a `comp`"),
        (changed("layer", Some(Value::Null)), "`template.setMedia`: needs a `layer`"),
        (changed("control", None), "`template.setMedia`: needs a `control`"),
        (changed("path", None), "`template.setMedia`: needs a `path`"),
        (changed("control", Some(json!(5))), "`template.setMedia`: `control` must be a string"),
        (changed("path", Some(json!(["x"]))), "`template.setMedia`: `path` must be a string"),
    ];
    for (params, words) in cases {
        let refused = app.request(SET_MEDIA, params.clone()).expect_err("refused");
        assert_eq!(refused, CraftError::invalid_params(words), "{params}");
    }
    assert_eq!(state(&mut app, &opened).expect("the state reads"), before, "nothing ran");
}
