//! What an export may go on without, on every route that renders one: a request of its own, the project's
//! queue, a template's instance (AD5) and the device's hardware encoder (plan §18). Each is held to the
//! effects nothing provides before anything is written, and each hands its job the request's word on footage.

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, PoisonError};

use craftbridge_core::{CraftApp, CraftError, Result};
use effectcraft_engine::project::render_queue::{OutputFormat, RenderSettings};
use effectcraft_engine::render_queue::{ExportJob, ExportResult, Exporter};
use serde_json::{Value, json};

use crate::EffectCraftApp;
use crate::runner::tests::refused_without;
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
