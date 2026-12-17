//! The construction of CraftBridge's own EffectCraft session (AD1).
//!
//! EffectCraft's own host builder takes its folders from `EFFECTCRAFT_CONFIG_DIR` or the desktop
//! conventions and starts external helper processes; a phone has neither. This builds the same
//! session through the engine's public fields alone: the app's [`Folders`] supply what the desktop
//! host derives, the media importer is EffectCraft's own probe, reading a 3D model's files through the
//! session's file services (AD26), and the exporter is CraftBridge's (AD7), and the
//! one thing deliberately missing is the helper hooks, so a command that wants a helper finds none
//! and answers that helpers are not available, and nothing here can start a process.

use std::ffi::OsStr;
use std::path::Path;
use std::sync::Arc;

use craftbridge_core::Platform;
use craftbridge_core::folders::Folders;
use effectcraft_automation::Backend;
use effectcraft_automation::confine::Confinement;
use effectcraft_engine::project::Footage;
use effectcraft_engine::{Importer, Services, Session, doc_path};
use serde_json::Value;

use crate::hardware::{HardwareChoice, HardwareExporter};
use crate::{fonts, plugins};

/// The most bytes one read of a model's files asks for: of the model's own file, or of one file it
/// names. EffectCraft's model loader takes at most this much data into one import, its buffers,
/// arrays and embedded images together (`crates/model/src/scene.rs`, `limits`), so a buffer or a
/// material library longer than this is one the loader refuses whole anyway. How early a read stops
/// at the bound is the file services' own answer (`Services::read_file_bounded`).
const MODEL_READ_MAX_BYTES: u64 = 2 << 30;

/// The importer EffectCraft's host uses, but for a 3D model: a probe is EffectCraft's own media probe,
/// so a phone reads footage exactly as the command line does (AD1), and an import says what it left
/// out of a file (a 3D model's texture it could not take) as the command line's does, which the
/// trait's own default would leave unsaid. EffectCraft's probe of a model reads the buffers, textures
/// and material libraries the model names straight off the disk, past the session's file services
/// and the confinement they carry (`crates/media/src/probe.rs`, `probe` and `side_file_reader`). So
/// this importer reads the model and every file it names through the session's services instead and
/// hands them to EffectCraft's public model probe, `probe_model` (AD26). A file the services refuse
/// is a file the probe does not have, and EffectCraft's own handling of a missing resource decides
/// what the model comes to.
struct MediaImporter {
    /// The session's file services, which every file of a model is read through.
    services: Arc<dyn Services>,
}

impl MediaImporter {
    /// The importer over the file services `session` holds now.
    fn over(session: &Session) -> Arc<dyn Importer> {
        Arc::new(MediaImporter { services: session.services.clone() })
    }

    /// Whether EffectCraft's probe reads `path` as a model: the last dotted part of its name, in lower
    /// case, is one of the media crate's public `MODEL_EXTENSIONS`, as the probe tells one
    /// (`crates/media/src/probe.rs`, `probe`; `crates/media/src/lib.rs`, `ext_of`).
    fn is_model(path: &str) -> bool {
        let extension = Path::new(path).extension().and_then(OsStr::to_str).unwrap_or("").to_ascii_lowercase();
        effectcraft_media::MODEL_EXTENSIONS.contains(&extension.as_str())
    }

    /// One file of a model, read through the session's services and bounded as they bound a read.
    fn read(&self, path: &str) -> std::io::Result<Vec<u8>> {
        self.services.read_file_bounded(path, MODEL_READ_MAX_BYTES)
    }

    /// The reader of the files the model at `model` names. Each name is resolved against the model's
    /// folder by the engine's rule for a path a document stores (`crates/engine/src/footage/doc_path.rs`,
    /// `resolve`), which is the resolution EffectCraft's own reader makes, and read as [`Self::read`]
    /// reads. A name the rule does not follow and a read the services refuse both answer nothing.
    fn beside(&self, model: &str) -> impl Fn(&str) -> Option<Vec<u8>> {
        move |name| {
            let file = doc_path::resolve(name, Some(model)).ok()?;
            self.read(&file.to_string_lossy()).ok()
        }
    }

    /// The model at `path`, probed by EffectCraft's model probe over what [`Self::read`] reads, and the
    /// model file's bytes. A model file the services do not read fails as EffectCraft's probe fails one
    /// it cannot read.
    fn probe_model(&self, path: &str) -> std::result::Result<(Footage, Vec<u8>), String> {
        let bytes = self.read(path).map_err(|error| effectcraft_media::MediaError::Io(format!("{path}: {error}")).to_string())?;
        let footage = effectcraft_media::probe_model(path, &bytes, &self.beside(path)).map_err(|error| error.to_string())?;
        Ok((footage, bytes))
    }
}

impl Importer for MediaImporter {
    fn probe(&self, path: &str) -> std::result::Result<Footage, String> {
        if !Self::is_model(path) {
            return effectcraft_media::probe(path).map_err(|error| error.to_string());
        }
        self.probe_model(path).map(|(footage, _)| footage)
    }

    /// For a model, EffectCraft's `probe_model` keeps what it left out to itself: only its own
    /// `probe_noting`, which reads the model's files off the disk, hands the note on
    /// (`crates/media/src/probe.rs`, `note_left_out` and `collect_left_out`). The note is the model
    /// loader's own warnings, so the model is loaded once more through the same reader to read them,
    /// and they are said in the probe's words: the model's path, then each warning, `; ` between
    /// (`crates/media/src/probe.rs`, `probe_model`). The footage is the first load's: a file that changes
    /// between the two can leave the note telling of the second, or none when the second fails.
    fn probe_noting(&self, path: &str) -> std::result::Result<(Footage, Option<String>), String> {
        if !Self::is_model(path) {
            return effectcraft_media::probe_noting(path).map_err(|error| error.to_string());
        }
        let (footage, bytes) = self.probe_model(path)?;
        let warnings = effectcraft_model::load(path, &bytes, &self.beside(path)).map(|model| model.warnings).unwrap_or_default();
        Ok((footage, (!warnings.is_empty()).then(|| format!("{path}: {}", warnings.join("; ")))))
    }
}

/// Confine the session `backend` runs, as [`Backend::confine`] does, and make its importer again over
/// the file services the confinement puts in place of the session's: an importer over the services
/// from before would read a model's files past the confinement (AD26). The one place the app confines
/// its session.
pub(crate) fn confine(backend: &mut Backend, confinement: Confinement) {
    backend.confine(confinement);
    if let Some(session) = backend.session() {
        session.importer = Some(MediaImporter::over(session));
    }
}

/// The exporter seam: the one place the session's exporter is chosen. It is CraftBridge's own (AD7):
/// EffectCraft's file exporter, the one the command line exports through, run on a pool the phone's
/// memory can feed, with the device's hardware encoder for the H.264 and HEVC movies `choice` says a request
/// chose it for.
fn exporter(choice: HardwareChoice) -> Arc<HardwareExporter> {
    Arc::new(HardwareExporter::new(choice))
}

/// Build the session (plan §19, steps 1 and 2): every field from public inputs, the plug-in hooks from the
/// PD13 switch for `platform`, no helper hooks, and then EffectCraft's own script-runner install. The
/// platform is a parameter so a test can build the iOS session's shape on the host and pin its
/// policy there, while the gate's phone builds prove the code compiles for the phones. The exporter
/// encodes in hardware while `choice` says the request being answered chose it.
pub(crate) fn build(platform: Platform, folders: &Folders, choice: &HardwareChoice) -> Session {
    let hooks = plugins::hooks_for(platform, folders);
    let mut session = Session {
        models_dir: Some(folders.models.clone()),
        exporter: Some(exporter(choice.clone())),
        footage: Arc::new(effectcraft_media::MediaPool::new()),
        expr: Some(Arc::new(effectcraft_expr::Expressions)),
        expr_check: Some(effectcraft_expr::check_syntax),
        plugin_loader: hooks.loader,
        plugin_previewer: hooks.previewer,
        plugins_dir: folders.plugins.clone(),
        // The session says how it renders, as EffectCraft's headless front ends have it say. The
        // command line's note ends "unless started with --gpu"; this session has no start flags and
        // no GPU attached, so the note says the plain truth.
        accel_note: Some("headless: renders on the CPU".into()),
        // The desktop host fills `helpers` with hooks that start helper processes; a phone starts
        // none, so the field keeps its default and every command that needs a helper finds none.
        ..Default::default()
    };
    // The importer reads a model's files through the session's services, so it is made over the ones the
    // session holds; the app's confinement, put on later, makes it again over the confined ones ([`confine`]).
    session.importer = Some(MediaImporter::over(&session));
    // The one call EffectCraft's own host makes after filling the fields: it installs the script
    // runner and ScriptUI dispatches over the commands, leaving every switch at its default. No
    // call of the phone's reaches the runner: the confinement refuses every command that runs a
    // script, and a script would reach the engine past it (PD13).
    effectcraft_script::install(&mut session);
    // AD2 (plan §19, step 1): then the phone's fonts. The platform's font folders are registered
    // through EffectCraft's one registration entry, and the font-list filter is set from the same
    // answer, before the session serves its first command.
    fonts::register(folders);
    session
}

/// The key every read of the document's state answers the project's identity under: `projectEpoch`,
/// the engine's own word for it — its `timeline.revealMask` event carries the same value under
/// this key (`cmd/mask.rs:179` at the pin), and the one counter it reads from is
/// `script_ui.project_epoch` (`scriptui.rs:486`). One key serves every read, so a caller
/// that holds state by id compares one value and needs no inference.
pub(crate) const PROJECT_EPOCH_KEY: &str = "projectEpoch";

/// Answer a reply that reads the document's state with the identity of the project it describes:
/// EffectCraft's own count of this session's project replacements, `script_ui.project_epoch`, which
/// the one function every replacement goes through moves. It holds one value for the life of a
/// project — across saves and saves-as, undos, redos and history jumps — and takes a new value at
/// every replacement, including one that came through another holder of the engine or an MCP line,
/// where ids start again from the first composition. A session this app did not build answers
/// nothing, and neither does a reply that is no object to put the key on; the read itself carries
/// the state as it was answered either way.
pub(crate) fn with_project_identity(backend: &mut Backend, mut reply: Value) -> Value {
    let Some(epoch) = backend.session().map(|session| session.script_ui.project_epoch) else {
        return reply;
    };
    if let Some(fields) = reply.as_object_mut() {
        fields.insert(PROJECT_EPOCH_KEY.to_string(), Value::from(epoch));
    }
    reply
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    /// The folders as a value: building the session reads only the names it is given, never the
    /// disk, so these need not exist (the tests that drive a session prepare real ones). Shared with the
    /// tests of other modules that build a session the same way.
    pub(crate) fn folders(plugins: Option<std::path::PathBuf>) -> Folders {
        Folders { plugins, ..Folders::inside("/app".into(), "") }
    }

    /// A headless session built as the app builds it, with `commands` run on it, which a test of a
    /// runner or a listing fills its project with.
    pub(crate) fn backend_running(commands: impl IntoIterator<Item = (&'static str, serde_json::Value)>) -> effectcraft_automation::Backend {
        let mut backend = effectcraft_automation::Backend::headless(build(Platform::current(), &folders(None), &HardwareChoice::default()));
        for (command, params) in commands {
            backend.exec(command, params).unwrap_or_else(|error| panic!("{command}: {error}"));
        }
        backend
    }

    /// An app's folders on disk, in a scratch folder of their own: the container with its working
    /// folders, a bundle beside it when asked for, and the plug-in folder the app names, given
    /// relative to the scratch folder, made. Each test makes its own, so nothing one test puts in
    /// a folder sits in another test's.
    pub(crate) struct Scratch {
        dir: tempfile::TempDir,
        pub(crate) folders: Folders,
    }

    impl Scratch {
        pub(crate) fn new(bundle: bool, plugins: Option<&std::path::Path>) -> Self {
            let dir = tempfile::tempdir().expect("a scratch folder");
            let folders = Folders {
                bundle: bundle.then(|| dir.path().join("App.app")),
                plugins: plugins.map(|named| dir.path().join(named)),
                ..Folders::inside(dir.path().join("container"), ".")
            };
            for folder in folders.bundle.iter().chain(&folders.plugins) {
                std::fs::create_dir_all(folder).expect("the read-only folder appears");
            }
            Self { dir, folders }
        }

        /// The folder the scratch sits in, where each test puts what it names.
        pub(crate) fn root(&self) -> &std::path::Path {
            self.dir.path()
        }

        /// The app as it is built for `platform`, through the one construction
        /// `EffectCraftApp::new` makes for its own: so every call goes through the app's own door,
        /// its own confinement and its own admission of the plug-in folder.
        pub(crate) fn app(&self, platform: Platform) -> crate::EffectCraftApp {
            crate::EffectCraftApp::for_platform(platform, &self.folders).expect("the app starts from prepared folders")
        }
    }

    #[test]
    fn the_session_exports_through_craftbridges_exporter() {
        // The seam hands out one exporter type everywhere; what a platform changes is only what that
        // exporter can reach at runtime — a pool the memory sizes, a hardware encoder the device has —
        // so this test pins the type, and the export tests pin what an export of each kind comes to.
        let _: Arc<HardwareExporter> = exporter(HardwareChoice::default());
        assert!(build(Platform::current(), &folders(None), &HardwareChoice::default()).exporter.is_some());
    }

    #[test]
    fn an_import_says_what_it_left_out_of_a_file_as_the_command_line_does() {
        // A model whose material names a texture that is not beside it: the import takes the model and
        // says the texture is not there, which the command line's importer reports as the import's warning.
        let dir = tempfile::tempdir().expect("a scratch folder");
        let model = dir.path().join("card.obj");
        write_card(&model, "card.mtl", &dir.path().join("card.mtl"), &["missing.png"]);
        let mut backend = backend_running([]);
        let imported = backend.exec("file.import", serde_json::json!({ "paths": [model.to_string_lossy()] })).unwrap();
        let path = model.to_string_lossy().into_owned();
        assert_eq!(
            imported.get("warnings"),
            Some(&serde_json::json!([format!("{path}: texture `missing.png` was not found next to the model")])),
            "{imported}"
        );
    }

    /// Write at `model` a glTF of one triangle whose one buffer, the triangle's three corners, is the file
    /// `uri` names, and write that buffer at `buffer`.
    fn write_triangle(model: &Path, uri: &str, buffer: &Path) {
        let corners: Vec<u8> = [0.0f32, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 1.0, 0.0].iter().flat_map(|corner| corner.to_le_bytes()).collect();
        std::fs::write(buffer, &corners).unwrap();
        let gltf = serde_json::json!({
            "asset": {"version": "2.0"},
            "scene": 0,
            "scenes": [{"nodes": [0]}],
            "nodes": [{"mesh": 0}],
            "meshes": [{"primitives": [{"attributes": {"POSITION": 0}}]}],
            "accessors": [{"bufferView": 0, "componentType": 5126, "count": 3, "type": "VEC3", "min": [0, 0, 0], "max": [1, 1, 0]}],
            "bufferViews": [{"buffer": 0, "byteLength": corners.len()}],
            "buffers": [{"uri": uri, "byteLength": corners.len()}],
        });
        std::fs::write(model, gltf.to_string()).unwrap();
    }

    /// Write at `model` an OBJ whose material library is the file `library` names, with one triangle for
    /// each of `textures`, and write at `written` that library, with one material for each triangle, which
    /// names its texture. No test writes a texture.
    fn write_card(model: &Path, library: &str, written: &Path, textures: &[&str]) {
        let materials: String = textures.iter().enumerate().map(|(at, texture)| format!("newmtl m{at}\nmap_Kd {texture}\n")).collect();
        let faces: String = (0..textures.len()).map(|at| format!("usemtl m{at}\nf 1/1 2/2 3/3\n")).collect();
        std::fs::write(written, materials).unwrap();
        std::fs::write(model, format!("mtllib {library}\nv 0 0 0\nv 1 0 0\nv 0 1 0\nvt 0 0\nvt 1 0\nvt 0 1\n{faces}")).unwrap();
    }

    /// The import of the one file `model` through the app's own door, as an app calls it.
    fn import(app: &mut crate::EffectCraftApp, model: &Path) -> std::result::Result<Value, String> {
        use craftbridge_core::CraftApp;
        app.request("exec", serde_json::json!({"command": "file.import", "params": {"paths": [model]}})).map_err(|error| error.to_string())
    }

    /// The acceptance: a confined session reads a model's files only through its file services. A model
    /// inside the roots that names a file outside them is imported as though that file were not there, by
    /// EffectCraft's own handling of a missing resource: a glTF's buffer fails the import, an OBJ's
    /// material library is left out and the import says so. The import answers alike whether the file
    /// outside is there or not, so nothing of it was read. An extension in capitals is a model's too, as
    /// EffectCraft's probe reads one.
    #[test]
    fn a_confined_import_reads_no_file_a_model_names_outside_the_roots() {
        let scratch = Scratch::new(false, None);
        let mut app = scratch.app(Platform::current());
        let (inside, outside) = (scratch.folders.container.clone(), scratch.root().join("outside"));
        std::fs::create_dir_all(&outside).unwrap();
        let (gltf, card) = (inside.join("model.gltf"), inside.join("card.OBJ"));
        let (buffer, library) = (outside.join("tri.bin"), outside.join("card.mtl"));
        write_triangle(&gltf, "../outside/tri.bin", &buffer);
        write_card(&card, "../outside/card.mtl", &library, &["missing.png"]);
        // The files the models name lie outside the roots: the confinement refuses either, named itself.
        for named in [&buffer, &library] {
            let refused = import(&mut app, named).expect_err("a file outside the roots is refused");
            assert!(refused.contains("outside the automation roots"), "{refused}");
        }
        let (gltf_with, card_with) = (import(&mut app, &gltf), import(&mut app, &card));
        std::fs::remove_file(&buffer).unwrap();
        std::fs::remove_file(&library).unwrap();
        assert_eq!(gltf_with, import(&mut app, &gltf), "the glTF's import answers alike whether its buffer outside the roots is there or not");
        // A second import of one file makes a second item; everything else it answers is the same.
        let card_without = import(&mut app, &card);
        let without_items = |answer: &std::result::Result<Value, String>| {
            let mut answer = answer.clone();
            if let Ok(Value::Object(fields)) = &mut answer {
                fields.remove("items");
            }
            answer
        };
        assert_eq!(
            without_items(&card_with),
            without_items(&card_without),
            "the OBJ's import answers alike whether its library outside the roots is there or not"
        );
        let (gltf_path, card_path) = (gltf.to_string_lossy(), card.to_string_lossy());
        let refused = gltf_with.expect("the import answers what it could not take");
        assert_eq!(refused.get("items"), Some(&serde_json::json!([])), "a glTF without its buffer is not imported: {refused}");
        assert_eq!(refused.get("errors"), Some(&serde_json::json!([format!("{gltf_path}: decode error: {gltf_path}: missing resource `../outside/tri.bin`")])));
        let left_out = card_with.expect("an OBJ without its material library is imported");
        assert_eq!(left_out.get("warnings"), Some(&serde_json::json!([format!("{card_path}: material library `../outside/card.mtl` was not supplied")])));
    }

    /// The importer EffectCraft's command line imports through, which reads a model's files straight off
    /// the disk: what a model whose files lie inside the roots imports as.
    struct EffectCraftsOwn;

    impl Importer for EffectCraftsOwn {
        fn probe(&self, path: &str) -> std::result::Result<Footage, String> {
            effectcraft_media::probe(path).map_err(|error| error.to_string())
        }

        fn probe_noting(&self, path: &str) -> std::result::Result<(Footage, Option<String>), String> {
            effectcraft_media::probe_noting(path).map_err(|error| error.to_string())
        }
    }

    /// The acceptance: a model whose files lie inside the roots imports through the confined app as
    /// EffectCraft's own importer imports it, with the same answer, warnings included, and the same item,
    /// its size among it: a glTF whose buffer is beside it, one that names the same buffer by a `file:` URL,
    /// which EffectCraft resolves by its own rule, and two OBJs whose material libraries are beside them
    /// and name textures that are not, one and two, so the import says what it left out in EffectCraft's
    /// words however many things it left out.
    #[test]
    fn a_model_whose_files_lie_inside_the_roots_imports_as_effectcrafts_own_importer_imports_it() {
        use craftbridge_core::CraftApp;
        let scratch = Scratch::new(false, None);
        let mut app = scratch.app(Platform::current());
        let inside = scratch.folders.container.clone();
        let (gltf, linked, card, pair) = (inside.join("model.gltf"), inside.join("linked.gltf"), inside.join("card.obj"), inside.join("pair.obj"));
        let buffer = inside.join("tri.bin");
        write_triangle(&gltf, "tri.bin", &buffer);
        write_triangle(&linked, &format!("file://{}", buffer.display()), &buffer);
        write_card(&card, "card.mtl", &inside.join("card.mtl"), &["missing.png"]);
        write_card(&pair, "pair.mtl", &inside.join("pair.mtl"), &["one.png", "two.png"]);
        let mut own = Session::new();
        own.importer = Some(Arc::new(EffectCraftsOwn));
        let mut own = Backend::headless(own);
        let not_found = |texture: &str| format!("texture `{texture}` was not found next to the model");
        let models = [
            (gltf, "glTF (1 meshes, 1 triangles)", serde_json::json!([])),
            (linked, "glTF (1 meshes, 1 triangles)", serde_json::json!([])),
            (card.clone(), "OBJ (1 meshes, 1 triangles)", serde_json::json!([format!("{}: {}", card.display(), not_found("missing.png"))])),
            (
                pair.clone(),
                "OBJ (1 meshes, 2 triangles)",
                serde_json::json!([format!("{}: {}; {}", pair.display(), not_found("one.png"), not_found("two.png"))]),
            ),
        ];
        for (model, codec, warnings) in models {
            let imported = import(&mut app, &model).expect("the model imports");
            let params = serde_json::json!({"paths": [model]});
            assert_eq!(imported, own.exec("file.import", params).expect("EffectCraft's own importer imports it"), "{}", model.display());
            assert_eq!(imported.get("warnings"), Some(&warnings), "{}", model.display());
            let made = imported.get("items").and_then(Value::as_array).filter(|items| items.len() == 1).and_then(|items| items.first()).cloned();
            let item = serde_json::json!({"item": made.expect("one item")});
            let metadata = app.request("exec", serde_json::json!({"command": "item.metadata", "params": item})).expect("the item's metadata");
            assert_eq!(metadata, own.exec("item.metadata", item).expect("the item's metadata"), "{}", model.display());
            let footage = metadata.get("item").expect("the item");
            assert_eq!((footage.get("type"), footage.get("codec")), (Some(&Value::from("3D Model")), Some(&Value::from(codec))), "{}", model.display());
        }
    }

    /// A model file the session's services cannot read fails the probe as it fails EffectCraft's own:
    /// one that is not there, and a folder named as a model.
    #[test]
    fn a_model_file_the_services_cannot_read_fails_as_effectcrafts_probe_fails() {
        let dir = tempfile::tempdir().unwrap();
        let folder = dir.path().join("folder.gltf");
        std::fs::create_dir(&folder).unwrap();
        let importer = MediaImporter::over(&Session::new());
        for model in [dir.path().join("absent.gltf"), folder] {
            let path = model.to_string_lossy();
            let failed = importer.probe(&path).expect_err("the probe fails");
            assert_eq!(Err(failed), EffectCraftsOwn.probe(&path), "{path}");
        }
    }

    /// File services over the disk that note every read asked of them, with the bound it was asked with:
    /// none for a read asked for whole.
    #[derive(Default)]
    struct Noted(std::sync::Mutex<Vec<(String, Option<u64>)>>);

    impl Services for Noted {
        fn read_file(&self, path: &str) -> std::io::Result<Vec<u8>> {
            self.0.lock().unwrap().push((path.to_string(), None));
            std::fs::read(path)
        }

        fn read_file_bounded(&self, path: &str, max: u64) -> std::io::Result<Vec<u8>> {
            self.0.lock().unwrap().push((path.to_string(), Some(max)));
            std::fs::read(path)
        }

        fn write_file(&self, path: &str, _: &[u8]) -> std::io::Result<()> {
            Err(std::io::Error::other(format!("{path}: nothing is written")))
        }
    }

    /// Every file a probe of a model reads, the model's own and each it names, is read through the
    /// session's services and asked for bounded at the one bound: by a probe without a note, as a footage
    /// check makes, and by an import's.
    #[test]
    fn every_file_of_a_model_is_read_through_the_services_bounded() {
        let dir = tempfile::tempdir().unwrap();
        let (model, buffer) = (dir.path().join("model.gltf"), dir.path().join("tri.bin"));
        write_triangle(&model, "tri.bin", &buffer);
        let path = model.to_string_lossy();
        for probe in [
            |importer: &MediaImporter, path: &str| importer.probe(path).map(|_| ()),
            |importer: &MediaImporter, path: &str| importer.probe_noting(path).map(|_| ()),
        ] {
            let noted = Arc::new(Noted::default());
            probe(&MediaImporter { services: noted.clone() }, &path).expect("the model is probed");
            let reads = noted.0.lock().unwrap().clone();
            let files: std::collections::BTreeSet<String> = reads.iter().map(|(file, _)| file.clone()).collect();
            assert_eq!(files, [path.to_string(), buffer.to_string_lossy().into_owned()].into(), "{reads:?}");
            assert!(reads.iter().all(|(_, bound)| *bound == Some(MODEL_READ_MAX_BYTES)), "{reads:?}");
        }
    }

    #[test]
    fn the_session_carries_no_helper_hooks() {
        // The acceptance: no helper process can start, because the hooks that start one are not there.
        let session = build(Platform::current(), &folders(None), &HardwareChoice::default());
        assert!(session.helpers.is_none(), "a phone's session must hold no helper hooks at all");
    }

    #[test]
    fn the_session_is_built_as_effectcrafts_own_host_builds_it() {
        let session = build(Platform::current(), &folders(None), &HardwareChoice::default());
        assert!(session.script.is_some(), "EffectCraft's own install is made, though the confinement refuses every command that reaches it");
    }

    #[test]
    fn the_session_keeps_its_models_in_the_apps_folder() {
        let session = build(Platform::current(), &folders(None), &HardwareChoice::default());
        assert_eq!(session.models_dir.as_deref(), Some(std::path::Path::new("/app/models")));
    }

    #[test]
    fn plug_ins_are_off_without_a_folder() {
        let session = build(Platform::current(), &folders(None), &HardwareChoice::default());
        assert!(session.plugin_loader.is_none());
        assert!(session.plugin_previewer.is_none());
        assert!(session.plugins_dir.is_none());
    }

    #[test]
    fn plug_ins_are_on_with_a_folder() {
        let plugins = std::path::PathBuf::from("/app/plug-ins");
        let session = build(Platform::current(), &folders(Some(plugins.clone())), &HardwareChoice::default());
        // The engine answers with EffectCraft's own runtime gate on top of the app's switch.
        assert_eq!(session.plugin_loader.is_some(), effectcraft_plugin::wasm_available());
        assert_eq!(session.plugin_previewer.is_some(), effectcraft_plugin::wasm_available());
        assert_eq!(session.plugins_dir.as_deref(), Some(plugins.as_path()));
    }
}
