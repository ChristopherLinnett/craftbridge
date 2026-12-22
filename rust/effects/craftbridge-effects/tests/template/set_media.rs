//! `template.setMedia` and `template.open`'s `instance`, the identity the engine gives the instance: a
//! media control of an instance already open is pointed at a file as a media value given to the open is
//! applied, in one undo step, and a file that does not import, a control the instance lacks or one the
//! file cannot stand in for is refused in the words the open refuses it in, with the project left as it
//! was. An instance that has gone is refused as not found, in the engine's words, however it went and
//! whatever file the call names, while a `file.open` the engine refuses ends no instance. A control
//! named so that it reads as a batch reference is set as well, by the number the rehearsal resolved;
//! every set that lands is checked against the replacement file's own name, so a set that kept the
//! template's footage could not pass.

use super::{REPLACEMENT, make, make_media, opened, sam, template_params};
use crate::common::Scratch;
use craftbridge_core::{CraftApp, CraftError, PixelFormat};
use craftbridge_effects::EffectCraftApp;
use effectcraft_engine::EngineError;
use serde_json::{Value, json};
use std::path::{Path, PathBuf};

/// The method under test.
const SET_MEDIA: &str = "template.setMedia";

/// One `exec` of `command`.
fn exec(app: &mut EffectCraftApp, command: &str, params: Value) -> Result<Value, CraftError> {
    app.request("exec", json!({"command": command, "params": params}))
}

/// `template.setMedia` of the control `control` of the instance `opened` names, to the file at `path`.
fn set_media(app: &mut EffectCraftApp, opened: &Value, control: &str, path: &Path) -> Result<Value, CraftError> {
    app.request(SET_MEDIA, json!({"instance": opened["instance"], "control": control, "path": path.display().to_string()}))
}

/// The instance's controls, as `essential.instance` reads them back.
fn controls(app: &mut EffectCraftApp, opened: &Value) -> Result<Value, CraftError> {
    exec(app, "essential.instance", json!({"instance": opened["instance"]})).map(|answer| answer.get("controls").cloned().unwrap_or_default())
}

/// The value the instance's control `name` holds, as `essential.instance` reads it back.
fn value(app: &mut EffectCraftApp, opened: &Value, name: &str) -> Result<Option<Value>, CraftError> {
    let controls = controls(app, opened)?;
    Ok(controls.as_array().into_iter().flatten().find(|control| control["name"] == name).map(|control| control["value"].clone()))
}

/// The item the instance's media control `name` shows, which `essential.instance` reads back as the number
/// the control holds.
fn shown(app: &mut EffectCraftApp, opened: &Value, name: &str) -> Result<Option<f64>, CraftError> {
    Ok(value(app, opened, name)?.and_then(|value| value.as_f64()))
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

/// The project and the whole history, which a refused call leaves as they were.
fn project_and_history(app: &mut EffectCraftApp) -> Result<Value, CraftError> {
    let project = app.request("info", json!({}))?.get("project").cloned().unwrap_or_default();
    Ok(json!([project, exec(app, "edit.history.list", json!({}))?]))
}

/// What a refused call leaves as it was: the project, the whole history and the instance's controls.
fn state(app: &mut EffectCraftApp, opened: &Value) -> Result<Value, CraftError> {
    Ok(json!([project_and_history(app)?, controls(app, opened)?]))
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
    assert_eq!((&undone[0][0], &undone[1]), (&before[0][0], &before[1]), "one undo takes back the set and the import together");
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

#[test]
fn a_media_value_given_to_the_open_and_one_set_after_it_make_the_same_instance() {
    let scratch = Scratch::new().expect("a scratch folder");
    let (template, photo) = make(&scratch, (96, 64), 1.0, "Arial").expect("the template is made");
    let mut given = scratch.app().expect("the app starts");
    let at_open = given.request("template.open", template_params(&template, Some(&sam(&photo)))).expect("the template opens with its values");
    let (mut later, opened) = opened(&scratch, &template).expect("the template opens");
    let untouched = later.frame(json!({"comp": opened["comp"]}), PixelFormat::Png).expect("the instance renders").data;
    exec(&mut later, "essential.set", json!({"instance": opened["instance"], "control": "Name", "value": "Sam"})).expect("the name is set");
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

/// The files a media control cannot show, each refused its own way: one that is not there, one that does
/// not import, a folder and a project, which import as no footage, a sound, which has no picture, and a
/// file outside the container, which the confinement refuses.
struct Unshowable {
    missing: PathBuf,
    text: PathBuf,
    folder: PathBuf,
    project: PathBuf,
    sound: PathBuf,
    outside: PathBuf,
}

impl Unshowable {
    /// Writes the files into the scratch's container: the missing one is only a name, and the one outside the
    /// container is the scratch's own.
    fn make(scratch: &Scratch) -> Result<Self, String> {
        let at = |name: &str| scratch.path().join(name);
        std::fs::write(at("note.txt"), "no picture").map_err(|error| format!("a text file: {error}"))?;
        std::fs::create_dir(at("empty")).map_err(|error| format!("an empty folder: {error}"))?;
        let fixture = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../conformance/effects/fixtures/tone.wav");
        std::fs::copy(fixture, at("tone.wav")).map_err(|error| format!("a sound with no picture: {error}"))?;
        let mut saver = scratch.app().map_err(|error| format!("the app starts: {error}"))?;
        exec(&mut saver, "comp.new", json!({"name": "Other", "width": 8, "height": 8, "duration": 1, "frameRate": 10}))
            .map_err(|error| format!("a comp: {error}"))?;
        saver.request("saveAs", json!({"path": at("other.ecproj").display().to_string()})).map_err(|error| format!("a project file: {error}"))?;
        let outside = scratch.outside_file().map_err(|error| format!("a file outside the container: {error}"))?;
        Ok(Self { missing: at("none.png"), text: at("note.txt"), folder: at("empty"), project: at("other.ecproj"), sound: at("tone.wav"), outside })
    }

    /// Every one of them.
    fn all(&self) -> [&PathBuf; 6] {
        [&self.missing, &self.text, &self.folder, &self.project, &self.sound, &self.outside]
    }
}

#[test]
fn a_file_the_instance_cannot_show_is_refused_as_the_open_refuses_it_and_changes_nothing() {
    let scratch = Scratch::new().expect("a scratch folder");
    let (template, _) = make(&scratch, (96, 64), 1.0, "Arial").expect("the template is made");
    let at = |name: &str| scratch.path().join(name);
    let files = Unshowable::make(&scratch).expect("the files are made");
    let not_footage = |path: &Path| format!("control `Photo`: {} did not import as footage", path.display());
    let cases: Vec<(&str, PathBuf, Option<String>)> = vec![
        ("Photo", files.missing.clone(), None),
        ("Photo", files.text.clone(), None),
        ("Photo", files.folder.clone(), Some(not_footage(&files.folder))),
        ("Photo", files.project.clone(), Some(not_footage(&files.project))),
        ("Photo", files.sound.clone(), None),
        ("Nope", at(super::REPLACEMENT), None),
        ("Photo", files.outside.clone(), None),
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
    let missing = set_media(&mut app, &opened, "Photo", &files.missing).expect_err("refused");
    let missing_words = format!("control `Photo`: cannot import {}: ", files.missing.display());
    assert!(
        matches!(&missing, CraftError::CommandFailed { command, message, step: None } if command == "file.import" && message.starts_with(&missing_words)),
        "{missing:?}"
    );
    let lacked = set_media(&mut app, &opened, "Nope", &at(super::REPLACEMENT)).expect_err("refused");
    assert!(matches!(lacked, CraftError::NotFound { .. }), "{lacked:?}");
    let confined = set_media(&mut app, &opened, "Photo", &files.outside).expect_err("refused");
    let imported = exec(&mut app, "file.import", json!({"paths": [files.outside.display().to_string()]})).expect_err("refused");
    assert!(matches!(confined, CraftError::Io { .. }) && confined == imported, "{confined:?} against {imported:?}");
}

#[test]
fn the_instance_is_the_one_the_open_answered_whatever_else_the_wrapper_holds() {
    // An app may add layers to the wrapper: a new one goes on top, so the wrapper's first layer is no
    // longer the instance, and the identity the open answered still names it.
    let scratch = Scratch::new().expect("a scratch folder");
    let (template, photo) = make(&scratch, (96, 64), 1.0, "Arial").expect("the template is made");
    let (mut app, opened) = opened(&scratch, &template).expect("the template opens");
    exec(&mut app, "layer.newSolid", json!({"comp": opened["comp"], "name": "Over", "color": "#000000"})).expect("a layer over the instance");
    let layers = exec(&mut app, "comp.info", json!({"comp": opened["comp"]})).expect("the wrapper reads")["layers"].clone();
    let identities: Vec<&Value> = layers.as_array().into_iter().flatten().map(|layer| &layer["instance"]).collect();
    assert_eq!(identities, [&Value::Null, &opened["instance"]], "the new layer is first, and the instance second: {layers}");
    let item = set_media(&mut app, &opened, "Photo", &photo).expect("the media control is set")["item"].as_f64();
    assert!(item.is_some(), "the answer names the item imported");
    assert_eq!(shown(&mut app, &opened, "Photo").expect("the controls read"), item);
}

/// The three ways an instance goes, each after the card is opened on a fresh app: its open undone, step
/// by step until the wrapper holds no layer; its project replaced; and its layer deleted and the card
/// opened again, whose new instance is set where the old one is refused. Each refusal is not found, in
/// the engine's own words for an identity that names no instance, and changes nothing, whatever file the
/// call names: the instance is resolved before the file is imported, so a file that would be refused on
/// its own never hides that the instance has gone.
#[test]
fn a_set_media_of_an_instance_that_has_gone_is_not_found_in_the_engines_words() {
    let scratch = Scratch::new().expect("a scratch folder");
    let (template, photo) = make(&scratch, (96, 64), 1.0, "Arial").expect("the template is made");
    let unshowable = Unshowable::make(&scratch).expect("the files are made");
    let layers = |app: &mut EffectCraftApp, opened: &Value| -> Vec<Value> {
        let wrapper = exec(app, "comp.info", json!({"comp": opened["comp"]})).expect("the wrapper reads");
        wrapper["layers"].as_array().cloned().unwrap_or_default()
    };
    let undone = |app: &mut EffectCraftApp, opened: &Value| {
        for _ in 0..16 {
            if layers(app, opened).is_empty() {
                return;
            }
            exec(app, "edit.undo", json!({})).expect("a step of the open is undone");
        }
        panic!("the open's steps are undone within sixteen undos");
    };
    let replaced = |app: &mut EffectCraftApp, _: &Value| {
        app.request("new", json!({})).expect("the project is replaced");
    };
    let deleted = |app: &mut EffectCraftApp, opened: &Value| {
        let instance = layers(app, opened).first().map(|layer| layer["id"].clone()).expect("the wrapper holds the instance");
        exec(app, "edit.clear", json!({"comp": opened["comp"], "layers": [instance]})).expect("the instance's layer is deleted");
        let again = app.request("template.open", template_params(&template, None)).expect("the card opens again");
        assert_ne!(again["instance"], opened["instance"], "the new instance has an identity of its own");
        let answer = set_media(app, &again, "Photo", &photo).expect("the new instance is set");
        assert_shows_replacement(app, &again, "Photo", &answer).expect("the new instance reads");
    };
    let ways: [(&str, &dyn Fn(&mut EffectCraftApp, &Value)); 3] = [("undone", &undone), ("replaced", &replaced), ("deleted", &deleted)];
    // Every case is run and each one answered otherwise is listed, so a failure names them all.
    let mut otherwise = Vec::new();
    for (way, gone) in ways {
        for file in [&photo].into_iter().chain(unshowable.all()) {
            let (mut app, opened) = opened(&scratch, &template).expect("the template opens");
            gone(&mut app, &opened);
            let before = project_and_history(&mut app).expect("the state reads");
            let refused = set_media(&mut app, &opened, "Photo", file).expect_err("refused");
            let identity = opened["instance"].as_u64().expect("the open answered an identity");
            if refused != CraftError::not_found(EngineError::InstanceGone(identity.to_string()).to_string()) {
                otherwise.push(format!("{way}, {}: {refused:?}", file.display()));
            }
            assert_eq!(project_and_history(&mut app).expect("the state reads"), before, "{way}, {}: the refusal changes nothing", file.display());
        }
    }
    assert!(otherwise.is_empty(), "answered otherwise than as the gone instance:\n{}", otherwise.join("\n"));
}

/// A `file.open` the engine refuses replaces nothing, through the method table's `open` and through `exec`:
/// a file that is not there, one that holds no text, one whose text is no project, a folder and a file
/// outside the container. After each refusal the project, its history and the instance's controls are as
/// they were, and the identity the open answered still names the instance: `essential.set` sets its Name
/// and `template.setMedia` its Photo. An open the engine takes, of a project file, replaces the project,
/// and the same identity has then gone, so the checks tell a refused open from a replacement.
#[test]
fn a_refused_open_leaves_a_live_instance_live() {
    let scratch = Scratch::new().expect("a scratch folder");
    let (template, photo) = make(&scratch, (96, 64), 1.0, "Arial").expect("the template is made");
    let files = Unshowable::make(&scratch).expect("the files are made");
    let by_open = |app: &mut EffectCraftApp, path: &Path| app.request("open", json!({"path": path.display().to_string()}));
    let by_exec = |app: &mut EffectCraftApp, path: &Path| exec(app, "file.open", json!({"path": path.display().to_string()}));
    let doors: [(&str, &dyn Fn(&mut EffectCraftApp, &Path) -> Result<Value, CraftError>); 2] = [("open", &by_open), ("exec", &by_exec)];
    for (door, open) in doors {
        for file in [&files.missing, &files.sound, &files.text, &files.folder, &files.outside] {
            let case = format!("{door}, {}", file.display());
            let (mut app, opened) = opened(&scratch, &template).expect("the template opens");
            let before = state(&mut app, &opened).expect("the state reads");
            let refused = open(&mut app, file).expect_err(&case);
            let by_the_engine =
                matches!(&refused, CraftError::Io { .. }) || matches!(&refused, CraftError::CommandFailed { command, .. } if command == "file.open");
            assert!(by_the_engine, "{case}: refused as the engine refuses the file: {refused:?}");
            assert_eq!(state(&mut app, &opened).ok(), Some(before), "{case}: the refused open changed nothing");
            exec(&mut app, "essential.set", json!({"instance": opened["instance"], "control": "Name", "value": "Sam"})).expect(&case);
            assert_eq!(value(&mut app, &opened, "Name").expect("the controls read"), Some(json!("Sam")), "{case}: the Name control is set");
            let answer = set_media(&mut app, &opened, "Photo", &photo).expect(&case);
            assert_shows_replacement(&mut app, &opened, "Photo", &answer).expect("the controls read");
        }
        let (mut app, opened) = opened(&scratch, &template).expect("the template opens");
        open(&mut app, &files.project).expect("a project file opens");
        let identity = opened["instance"].as_u64().expect("the open answered an identity");
        let gone = CraftError::not_found(EngineError::InstanceGone(identity.to_string()).to_string());
        assert_eq!(set_media(&mut app, &opened, "Photo", &photo), Err(gone), "{door}: an open the engine takes ends the instance");
    }
}

/// A template none of whose controls an instance can set, its one control a comment, gets no identity
/// from the engine (`has_instance_controls` at the pin), so the open answers `instance` as null.
#[test]
fn a_template_with_no_control_an_instance_sets_opens_with_no_identity() {
    let scratch = Scratch::new().expect("a scratch folder");
    let template = scratch.path().join("note.ectemplate");
    let mut maker = scratch.app().expect("the app starts");
    exec(&mut maker, "comp.new", json!({"name": "Note", "width": 16, "height": 16, "duration": 1, "frameRate": 10})).expect("a comp");
    exec(&mut maker, "layer.newSolid", json!({"comp": 1, "name": "Bg", "color": "#223344"})).expect("a layer");
    exec(&mut maker, "essential.addComment", json!({"comp": 1, "text": "Only a note"})).expect("a comment control");
    exec(&mut maker, "essential.exportTemplate", json!({"comp": 1, "path": template.display().to_string()})).expect("the template is written");
    let (mut app, opened) = opened(&scratch, &template).expect("the template opens");
    assert_eq!(opened["instance"], Value::Null, "{opened}");
    let wrapper = exec(&mut app, "comp.info", json!({"comp": opened["comp"]})).expect("the wrapper reads");
    assert_eq!(wrapper.pointer("/layers/0/instance"), None, "the wrapper's layer is no instance: {wrapper}");
}

#[test]
fn a_set_media_call_the_method_cannot_read_is_refused_before_anything_runs() {
    let scratch = Scratch::new().expect("a scratch folder");
    let (template, photo) = make(&scratch, (96, 64), 1.0, "Arial").expect("the template is made");
    let (mut app, opened) = opened(&scratch, &template).expect("the template opens");
    let before = state(&mut app, &opened).expect("the state reads");
    let path = photo.display().to_string();
    let whole = json!({"instance": opened["instance"], "control": "Photo", "path": path});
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
        (changed("nope", Some(json!(1))), "`template.setMedia`: unknown parameter(s) `nope`; it takes `instance`, `control`, `path`"),
        (changed("comp", Some(opened["comp"].clone())), "`template.setMedia`: unknown parameter(s) `comp`; it takes `instance`, `control`, `path`"),
        (changed("layer", Some(json!(1))), "`template.setMedia`: unknown parameter(s) `layer`; it takes `instance`, `control`, `path`"),
        (changed("instance", None), "`template.setMedia`: needs an `instance`"),
        (changed("instance", Some(Value::Null)), "`template.setMedia`: needs an `instance`"),
        (changed("instance", Some(json!("7"))), "`template.setMedia`: `instance` must be a number"),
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
