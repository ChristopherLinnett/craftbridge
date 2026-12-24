//! What an export may go on without, on every route that renders one: a request of its own, the project's
//! queue, a template's instance (AD5) and the device's hardware encoder (plan §18). Each is held to the
//! effects nothing provides before anything is written, and each hands its job the request's word on footage.
//! A template's export brings its template into the session before it can be refused, so what a refused one
//! leaves behind is held here too.

use std::cell::Cell;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, PoisonError};

use craftbridge_core::{CraftApp, CraftError, PixelFormat, Result};
use effectcraft_engine::project::render_queue::{OutputFormat, RenderSettings};
use effectcraft_engine::render_queue::{ExportJob, ExportResult, Exporter};
use serde_json::{Value, json};

use crate::EffectCraftApp;
use crate::runner::tests::{of_the_document, refused_without};
use crate::session::tests::Scratch;

/// The effect of the corpus's own project that nothing provides.
const UNAVAILABLE: &str = "io.github.christopherlinnett.craftbridge.unavailable";

/// Whether each job the session's exporter was handed is strict about its footage, in order.
type Strictness = Arc<Mutex<Vec<bool>>>;

/// The session's own exporter, noting each job it is handed.
struct Noted(Arc<dyn Exporter>, Strictness);

impl Exporter for Noted {
    fn formats(&self) -> Vec<OutputFormat> {
        self.0.formats()
    }
    fn supports_skip_existing(&self, settings: &RenderSettings) -> bool {
        self.0.supports_skip_existing(settings)
    }
    fn export(&self, job: &ExportJob, progress: &mut dyn FnMut(u64, u64) -> bool) -> std::result::Result<ExportResult, String> {
        self.1.lock().unwrap_or_else(PoisonError::into_inner).push(job.strict_footage);
        self.0.export(job, progress)
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Route {
    Single,
    Queue,
    Template,
    Hardware,
}

/// A session with a project of one small composition, its comp 1, and what its exports are made with.
struct Rig {
    app: EffectCraftApp,
    strictness: Strictness,
    scratch: Scratch,
}

impl Rig {
    /// The rig over the corpus's project whose one layer, `Back`, has the effect [`UNAVAILABLE`].
    fn missing_an_effect() -> Self {
        let mut rig = Self::new();
        let project = rig.fixture("missing-effect.ecproj");
        rig.app.request("open", json!({"path": project})).expect("the project opens");
        rig
    }

    fn new() -> Self {
        let scratch = Scratch::new(false, None);
        let strictness = Strictness::default();
        let noted = strictness.clone();
        let app = EffectCraftApp::wrapping(&scratch.folders, |exporter| Arc::new(Noted(exporter, noted)), |expressions| expressions).expect("the app starts");
        Self { app, strictness, scratch }
    }

    /// The corpus's fixture `name`, copied into the container.
    fn fixture(&self, name: &str) -> PathBuf {
        let copy = self.path(name);
        std::fs::copy(Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../conformance/effects/fixtures").join(name), &copy).expect("the fixture is copied");
        copy
    }

    fn exec(&mut self, command: &str, params: Value) -> Value {
        self.app.request("exec", json!({"command": command, "params": params})).unwrap_or_else(|error| panic!("`{command}`: {error}"))
    }

    fn path(&self, name: &str) -> PathBuf {
        self.scratch.folders.container.join(name)
    }

    /// The output of every route's export.
    fn output(&self) -> PathBuf {
        self.path("out.mp4")
    }

    fn template(&self) -> PathBuf {
        self.path("card.ectemplate")
    }

    /// Values for the template of [`Self::at_work`] whose media control's file is not there, which only the
    /// instance itself can find out, once its template is imported.
    fn values_without_a_file(&self) -> Value {
        json!({"Opacity": 50, "Photo": self.path("gone.png")})
    }

    /// Put what `route` renders in place: the project's own item, or a template of the composition.
    fn ready(&mut self, route: Route) {
        match route {
            Route::Queue => drop(self.exec("renderQueue.add", json!({"output": self.output(), "format": "h264"}))),
            Route::Template => {
                self.exec("essential.addProperty", json!({"comp": 1, "layer": "Back", "path": "transform/opacity", "name": "Opacity"}));
                self.exec("essential.exportTemplate", json!({"comp": 1, "path": self.template()}));
            }
            Route::Single | Route::Hardware => {}
        }
    }

    /// The corpus's project as its user left it, with everything an export could disturb: a photo behind a
    /// media control, an item waiting in the queue, a step to undo and one to redo, a text being edited, a layer
    /// selected and the time moved; `saved`, or with those edits still to save; and beside it a template of its
    /// composition, made before the text was.
    fn at_work(saved: bool) -> Self {
        let mut rig = Self::missing_an_effect();
        let photo = rig.fixture("photo.png");
        let item = rig.exec("file.import", json!({"paths": [photo]}))["items"][0].clone();
        let layer = rig.exec("layer.addItem", json!({"comp": 1, "item": item}))["layer"].clone();
        rig.exec("essential.addMedia", json!({"layer": layer, "name": "Photo"}));
        rig.ready(Route::Template);
        let waiting = rig.path("waiting.mp4");
        for (command, params) in [
            ("renderQueue.add", json!({"output": waiting, "format": "h264"})),
            ("layer.newText", json!({"comp": 1, "text": "Hello", "name": "Words"})),
            ("layer.newSolid", json!({"comp": 1, "name": "Undone"})),
            ("edit.undo", json!({})),
            ("time.go", json!({"to": "end"})),
            ("text.edit", json!({"layer": "Words"})),
            ("layer.select", json!({"layers": ["Back"]})),
        ] {
            rig.exec(command, params);
        }
        if saved {
            let project = rig.path("project.ecproj");
            rig.exec("file.saveAs", json!({"path": project}));
        }
        rig
    }

    /// What an app can read of its session: the project, its composition and whether it is saved, the editor's
    /// state, the undo history, the render queue, and the script of the commands the project was made with.
    fn read(&mut self) -> Value {
        let state = json!({"jsonrpc": "2.0", "id": 1, "method": "tools/call", "params": {"name": "get_state", "arguments": {}}});
        let commands = self.exec("journal.export", json!({}));
        // The script's first line says when it was exported.
        let commands: Vec<&str> = commands["script"].as_str().expect("the script").lines().skip(1).collect();
        json!({
            "info": of_the_document(&self.app.request("info", json!({})).expect("the info")),
            "state": self.app.mcp(&state.to_string()).expect("the state"),
            "history": self.exec("edit.history.list", json!({})),
            "queue": self.exec("renderQueue.list", json!({})),
            "commands": commands,
        })
    }

    /// The keys of `before`, a reading of the session ([`Self::read`]), that read otherwise now.
    fn changed_since(&mut self, before: &Value) -> Vec<String> {
        let now = self.read();
        let read = before.as_object().expect("a reading").iter();
        read.filter(|(key, was)| now[key.as_str()] != **was).map(|(key, _)| key.clone()).collect()
    }

    /// Export by `route` with each field of `allowed` true: what it answered, and how many files it listed.
    fn export(&mut self, route: Route, allowed: &[&str]) -> (Result<Value>, usize) {
        let mut request = match route {
            Route::Queue => json!({"queue": true}),
            Route::Hardware => json!({"output": self.output(), "format": "h264", "hardware": true}),
            Route::Single | Route::Template => json!({"output": self.output(), "format": "h264"}),
        };
        for field in allowed {
            request[*field] = json!(true);
        }
        let (method, params) =
            if route == Route::Template { ("template.render", json!({"template": self.template(), "output": request})) } else { ("export", request) };
        let mut listed = 0;
        let answer = self.app.request_with_progress(method, params, &mut |_, _, _| true, &mut |paths| {
            listed += paths.len();
            Ok(())
        });
        (answer, listed)
    }

    fn strictness(&self) -> Vec<bool> {
        self.strictness.lock().unwrap_or_else(PoisonError::into_inner).clone()
    }
}

/// Every route is refused in the same words while the request does not allow missing effects, whatever it
/// says of footage, with no file listed and no job started; and renders once it does, its one job strict
/// about footage unless `allowMissing` is true.
#[test]
fn every_route_refuses_to_leave_an_effect_out_and_hands_its_job_what_the_request_says_of_footage() {
    for route in [Route::Single, Route::Queue, Route::Template, Route::Hardware] {
        for (allowed, strictness) in
            [(&[][..], None), (&["allowMissing"], None), (&["allowMissingEffects"], Some(true)), (&["allowMissing", "allowMissingEffects"], Some(false))]
        {
            let mut rig = Rig::missing_an_effect();
            rig.ready(route);
            let (answer, listed) = rig.export(route, allowed);
            let output = rig.output();
            assert_eq!(rig.strictness(), Vec::from_iter(strictness), "{route:?} with {allowed:?}: the jobs started");
            if strictness.is_some() {
                let answer = answer.unwrap_or_else(|error| panic!("{route:?} with {allowed:?}: {error}"));
                assert_eq!(answer.pointer("/rendered/0/output"), Some(&json!(output)), "{route:?} with {allowed:?}");
                assert!(output.is_file(), "{route:?} with {allowed:?}: no movie");
            } else {
                assert_eq!(answer, Err(refused_without(UNAVAILABLE)), "{route:?} with {allowed:?}");
                assert_eq!((listed, output.exists()), (0, false), "{route:?} with {allowed:?}: a file was listed or written");
            }
        }
    }
}

/// A template's export that left effects out says so among its warnings, naming each layer that lost one as
/// `file.findMissing` names it. A layer whose same effect is off, or that is hidden, lost nothing, and the
/// project's own layer with the effect is not the template's to warn about.
#[test]
fn a_templates_export_warns_of_the_effects_it_left_out() {
    let mut rig = Rig::missing_an_effect();
    for (name, command, params) in [
        ("Off", "effect.toggle", json!({"comp": 1, "layer": "Off", "effect": 1, "value": false})),
        ("Hidden", "layer.setSwitch", json!({"comp": 1, "layers": ["Hidden"], "switch": "video", "value": false})),
    ] {
        let copy = rig.exec("edit.duplicate", json!({"comp": 1, "layers": ["Back"]}))[0].clone();
        rig.exec("layer.rename", json!({"comp": 1, "layer": copy, "name": name}));
        rig.exec(command, params);
    }
    rig.ready(Route::Template);
    let (answer, _) = rig.export(Route::Template, &["allowMissingEffects"]);
    let warnings = answer.expect("the template exports")["warnings"].clone();
    let found = rig.exec("file.findMissing", json!({"what": "effects"}));
    let rows = found["effects"].as_array().expect("the rows");
    assert_eq!(rows.len(), 6, "three layers of the project's and the template's three: {found}");
    let imported = rows.iter().map(|row| &row["comp"]).find(|comp| **comp != json!(1)).expect("the template's composition").clone();
    let back = rig.exec("comp.info", json!({"comp": imported}))["layers"]
        .as_array()
        .and_then(|layers| layers.iter().find(|layer| layer["name"] == "Back"))
        .map(|layer| layer["id"].clone())
        .expect("the template's own `Back`");
    assert_eq!(warnings, json!([{"comp": imported, "layer": back, "effect": UNAVAILABLE}]));
}

/// A project whose footage is gone is not exported, in the engine's own words, which name the file and the
/// request's field; with `allowMissing` it renders without it.
#[test]
fn an_export_whose_footage_is_missing_renders_once_it_is_allowed() {
    for route in [Route::Single, Route::Queue, Route::Hardware] {
        let mut rig = Rig::new();
        let photo = rig.fixture("photo.png");
        rig.exec("comp.new", json!({"name": "C", "width": 64, "height": 64, "duration": 0.2, "frameRate": 10}));
        rig.exec("file.import", json!({"paths": [photo]}));
        rig.exec("layer.addItem", json!({"comp": 1, "item": "photo.png"}));
        let project = rig.path("project.ecproj");
        rig.exec("file.saveAs", json!({"path": project}));
        std::fs::remove_file(&photo).expect("the photo goes");
        rig.app.request("open", json!({"path": project})).expect("the project opens without its photo");
        rig.ready(route);
        match rig.export(route, &[]).0 {
            Err(CraftError::CommandFailed { message, .. }) => {
                assert!(message.contains("photo.png") && message.contains("allowMissing"), "{route:?}: {message}");
            }
            other => panic!("{route:?}: an export without its footage is refused, got {other:?}"),
        }
        assert!(rig.strictness().is_empty() && !rig.output().exists(), "{route:?}: the refused export reached the exporter");
        if route == Route::Queue {
            // The engine keeps the refused item as failed; the app ticks it again to render it.
            rig.exec("renderQueue.setRender", json!({"index": 1, "render": true}));
        }
        rig.export(route, &["allowMissing"]).0.unwrap_or_else(|error| panic!("{route:?}: {error}"));
        assert_eq!(rig.strictness(), [false], "{route:?}");
        assert!(rig.output().is_file(), "{route:?}: no movie");
    }
}

/// What refuses a template's export before its render starts.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Refusal {
    MissingEffect,
    OutsideTheContainer,
    UnknownFormat,
    Listing,
    StoppedListing,
    /// The render's start: the template's own photo goes once its export is listed.
    Start,
    /// The media control's file ([`Rig::values_without_a_file`]).
    Media,
}

/// A template's export that is refused, whatever refuses it, before its render starts leaves the session as
/// it was: nothing of the template in the project or its queue, no step to undo, the composition that was
/// open still open, its selection and time where they were, and a saved project still saved.
#[test]
fn a_template_export_refused_before_its_render_starts_leaves_the_session_as_it_was() {
    let held = CraftError::io("the journal cannot be written");
    let mut left = Vec::new();
    for refusal in [
        Refusal::MissingEffect,
        Refusal::OutsideTheContainer,
        Refusal::UnknownFormat,
        Refusal::Listing,
        Refusal::StoppedListing,
        Refusal::Start,
        Refusal::Media,
    ] {
        for saved in [true, false] {
            let mut rig = Rig::at_work(saved);
            let mut request = json!({"output": rig.output(), "format": "h264", "allowMissingEffects": refusal != Refusal::MissingEffect});
            let mut values = json!({});
            match refusal {
                Refusal::OutsideTheContainer => request["output"] = json!(rig.scratch.root().join("outside.mp4")),
                Refusal::UnknownFormat => request["format"] = json!("nope"),
                Refusal::Media => values = rig.values_without_a_file(),
                Refusal::MissingEffect | Refusal::Listing | Refusal::StoppedListing | Refusal::Start => {}
            }
            let media = rig.path("card Media");
            let before = rig.read();
            let params = json!({"template": rig.template(), "values": values, "output": request});
            let refused = rig
                .app
                .request_with_progress("template.render", params, &mut |_, _, _| refusal != Refusal::StoppedListing, &mut |_| {
                    if refusal == Refusal::Start {
                        std::fs::remove_dir_all(&media).expect("the template's own media go");
                    }
                    if refusal == Refusal::Listing { Err(held.clone()) } else { Ok(()) }
                })
                .expect_err("the export is refused");
            match refusal {
                Refusal::MissingEffect => assert_eq!(refused, refused_without(UNAVAILABLE)),
                Refusal::Listing => assert_eq!(refused, held),
                Refusal::StoppedListing => assert_eq!(refused, CraftError::Cancelled),
                Refusal::OutsideTheContainer => assert!(matches!(refused, CraftError::Io { .. }), "{refused:?}"),
                Refusal::UnknownFormat => assert!(refused.to_string().contains("format: h264|hevc"), "{refused:?}"),
                Refusal::Start => assert!(refused.to_string().contains("photo.png") && refused.to_string().contains("allowMissing"), "{refused:?}"),
                Refusal::Media => assert!(refused.to_string().contains("control `Photo`: cannot import"), "{refused:?}"),
            }
            assert!(rig.strictness().is_empty(), "{refusal:?}: a job started");
            let changed = rig.changed_since(&before);
            if !changed.is_empty() {
                left.push(format!("{refusal:?}, saved {saved}: {changed:?}"));
            }
        }
    }
    assert!(left.is_empty(), "a refused export changed what the app reads: {left:#?}");
}

/// Opening a template, or asking for a frame of it, whose media control's file is not there leaves the session
/// as it was too: no half-made instance stays that no answer names.
#[test]
fn a_template_that_cannot_be_set_up_leaves_the_session_as_it_was() {
    let mut rig = Rig::at_work(true);
    let before = rig.read();
    let params = json!({"template": rig.template(), "values": rig.values_without_a_file()});
    for call in ["template.open", "frame"] {
        let answer = if call == "frame" { rig.app.frame(params.clone(), PixelFormat::Png).map(drop) } else { rig.app.request(call, params.clone()).map(drop) };
        let refused = answer.expect_err("the file is not there").to_string();
        assert!(refused.contains("control `Photo`: cannot import"), "{call}: {refused}");
        assert_eq!(rig.changed_since(&before), Vec::<String>::new(), "{call}");
    }
}

/// A template's export asked for again, once the request allows the effect to be missing, makes what a first
/// call would have made: one instance, in the project's items and in the steps that undo it alike.
#[test]
fn a_template_export_allowed_after_its_refusal_makes_one_instance() {
    let made = |refused_first: bool| {
        let mut rig = Rig::at_work(true);
        if refused_first {
            assert_eq!(rig.export(Route::Template, &[]).0, Err(refused_without(UNAVAILABLE)));
        }
        rig.export(Route::Template, &["allowMissingEffects"]).0.expect("the template exports");
        let read = rig.read();
        let of_each = |list: &Value, keys: &[&str]| -> Vec<Value> {
            list.as_array().expect("a list").iter().map(|one| keys.iter().map(|key| one[*key].clone()).collect()).collect()
        };
        (of_each(&read["info"]["project"]["items"], &["id", "name", "type"]), of_each(&read["history"]["states"], &["label", "line", "current"]))
    };
    let (items, steps) = made(true);
    let compositions = items.iter().filter(|item| item[2] == "Composition").count();
    assert_eq!(compositions, 3, "the project's own, the template's and its one instance's: {items:?}");
    assert_eq!((items, steps), made(false));
}

/// A template's export that is stopped once its render has started keeps its instance, open, and the instance's
/// item in the queue, as a finished one does.
#[test]
fn a_template_export_stopped_after_its_render_started_keeps_its_instance() {
    let mut rig = Rig::at_work(true);
    let params = json!({"template": rig.template(), "output": {"output": rig.output(), "format": "h264", "allowMissingEffects": true}});
    let listed = Cell::new(false);
    let answer = rig.app.request_with_progress("template.render", params, &mut |_, _, _| !listed.get(), &mut |_| {
        listed.set(true);
        Ok(())
    });
    assert_eq!(answer, Err(CraftError::Cancelled));
    let read = rig.read();
    let queue = read["queue"]["items"].as_array().expect("the queue's items");
    assert_eq!(queue.len(), 2, "{queue:?}");
    let open = &read["info"]["project"]["activeComp"];
    assert!(open.is_u64() && open != &json!(1), "the instance is not the open composition: {open}");
}
