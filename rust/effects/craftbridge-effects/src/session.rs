//! The construction of CraftBridge's own EffectCraft session (AD1).
//!
//! EffectCraft's own host builder takes its folders from `EFFECTCRAFT_CONFIG_DIR` or the desktop
//! conventions and starts external helper processes; a phone has neither. This builds the same
//! session through the engine's public fields alone: the app's [`Folders`] supply what the desktop
//! host derives, the media importer is EffectCraft's own probe reading through the session's file
//! services (AD25) and the exporter is CraftBridge's (AD7), and the one thing deliberately missing is
//! the helper hooks, so a command that wants a helper finds none and answers that helpers are not
//! available, and nothing here can start a process.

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

/// The importer EffectCraft's host uses, reading through the session's own file services. A probe is
/// EffectCraft's own media probe, so a phone reads footage exactly as the command line does (AD1),
/// but for the one kind EffectCraft's probe reads beyond the medium's own file: a 3D model, whose
/// probe reads the buffers, materials and textures the model names beside itself. At the pin the
/// media crate opens those straight off the disk, past the session's services and the confinement
/// they carry (`crates/media/src/probe.rs`:39-41,:46-53), so here the model and every file it names
/// are read through `services` instead, each name resolved against the model's own folder by the
/// engine's own rule for a stored path (`doc_path::resolve`, the `craft_docpath` resolution the media
/// crate's reader makes) and handed to the same public model probe (:70). A file the confinement
/// refuses answers nothing, as a file that is not there does: the model is then probed without it,
/// or, when it cannot be, fails to probe and is left as it was saved. Every probe of the session
/// passes here for its whole life — a footage check's, whichever call runs it, a relink's, the
/// replacement of footage, an After Effects import's — but an import's own probe of its file,
/// [`Importer::probe_noting`], which stays EffectCraft's (AD25 says why).
struct MediaImporter {
    /// The session's file services: the one way this importer reads a file a model names.
    services: Arc<dyn Services>,
}

impl MediaImporter {
    /// The importer over the file services `session` holds now.
    fn over(session: &Session) -> Arc<dyn Importer> {
        Arc::new(MediaImporter { services: session.services.clone() })
    }

    /// Whether EffectCraft's probe of `path` reads files beside it: the media crate routes exactly the
    /// extensions of its public `MODEL_EXTENSIONS` (`crates/media/src/lib.rs`:74) to the model probe,
    /// matched as the last dotted part of the name, lower-cased (:125-127).
    fn names_side_files(path: &str) -> bool {
        let named = std::path::Path::new(path).extension().and_then(std::ffi::OsStr::to_str).unwrap_or("").to_ascii_lowercase();
        effectcraft_media::MODEL_EXTENSIONS.contains(&named.as_str())
    }
}

impl Importer for MediaImporter {
    fn probe(&self, path: &str) -> std::result::Result<Footage, String> {
        if !Self::names_side_files(path) {
            return effectcraft_media::probe(path).map_err(|error| error.to_string());
        }
        let bytes = self.services.read_file(path).map_err(|error| effectcraft_media::MediaError::Io(format!("{path}: {error}")).to_string())?;
        let beside = |name: &str| doc_path::resolve(name, Some(path)).ok().and_then(|file| self.services.read_file(&file.to_string_lossy()).ok());
        effectcraft_media::probe_model(path, &bytes, &beside).map_err(|error| error.to_string())
    }

    /// An import's probe of the file it brings in says what the import left out of it (a 3D model's
    /// texture it could not take), as the command line's does, which the trait's own default would leave
    /// unsaid. EffectCraft hands that note only through its own `probe_noting`, whose model probe reads
    /// the model's side files off the disk itself; `probe_model`, the probe that takes a reader, keeps
    /// the note to itself (`crates/media/src/probe.rs`:55-73). So an import's own probe stays
    /// EffectCraft's, and reads what a model names wherever it lies (AD25).
    fn probe_noting(&self, path: &str) -> std::result::Result<(Footage, Option<String>), String> {
        effectcraft_media::probe_noting(path).map_err(|error| error.to_string())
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
    // The one call EffectCraft's own host makes after filling the fields: it installs the script
    // runner and ScriptUI dispatches over the commands, leaving every switch at its default. No
    // call of the phone's reaches the runner: the confinement refuses every command that runs a
    // script, and a script would reach the engine past it (PD13).
    effectcraft_script::install(&mut session);
    // AD2 (plan §19, step 1): then the phone's fonts. The platform's font folders are registered
    // through EffectCraft's one registration entry, and the font-list filter is set from the same
    // answer, before the session serves its first command.
    fonts::register(folders);
    session.importer = Some(MediaImporter::over(&session));
    session
}

/// The session run headless and confined to `confinement`, as an app runs it: the confinement wraps the
/// session's file services, so the session's importer is made again over the wrapped ones, in the same
/// step and before the session serves a command, and every probe it makes from then on reads through
/// the confinement ([`MediaImporter`]).
pub(crate) fn confined(session: Session, confinement: Confinement) -> Backend {
    let mut backend = Backend::headless(session);
    backend.confine(confinement);
    if let Some(session) = backend.session() {
        session.importer = Some(MediaImporter::over(session));
    }
    backend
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

/// The key a waited footage check answers the project file it searched from under:
/// `projectPath`, the engine's own word for a project file's path among its commands' parameters
/// (`templates.create`'s, `crates/engine/src/home/templates.rs`:820 at the pin).
pub(crate) const PROJECT_PATH_KEY: &str = "projectPath";

/// Answer a waited footage check with the project its counts describe: its identity, as every
/// read of the document's state is answered ([`with_project_identity`]), and the file the session
/// stands at, whose folder the check searched for media moved with the project
/// (`crates/engine/src/footage/footage_check.rs`:41 and :62-70 at the pin), or null for a project
/// never saved. The identity alone cannot name that folder: a save-as keeps it and moves the
/// session's file, so a check before and one after a save-as answer the same identity with
/// counts found from two folders. A session this app did not build answers neither, as
/// [`with_project_identity`] says.
pub(crate) fn with_searched_project(backend: &mut Backend, reply: Value) -> Value {
    let mut reply = with_project_identity(backend, reply);
    let Some(file) = backend.session().map(|session| session.path.clone()) else {
        return reply;
    };
    if let Some(fields) = reply.as_object_mut() {
        fields.insert(PROJECT_PATH_KEY.to_string(), file.map_or(Value::Null, Value::from));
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
        std::fs::write(dir.path().join("card.mtl"), "newmtl skin\nmap_Kd missing.png\n").unwrap();
        std::fs::write(&model, "mtllib card.mtl\nv 0 0 0\nv 1 0 0\nv 0 1 0\nvt 0 0\nvt 1 0\nvt 0 1\nusemtl skin\nf 1/1 2/2 3/3\n").unwrap();
        let mut backend = backend_running([]);
        let imported = backend.exec("file.import", serde_json::json!({ "paths": [model.to_string_lossy()] })).unwrap();
        let path = model.to_string_lossy().into_owned();
        assert_eq!(
            imported.get("warnings"),
            Some(&serde_json::json!([format!("{path}: texture `missing.png` was not found next to the model")])),
            "{imported}"
        );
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
