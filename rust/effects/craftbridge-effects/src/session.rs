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
/// crate's reader makes) and handed to the same public model probe (:70). Every one of those reads
/// is bounded: the length a service reports for a file must fit the cap before any byte of it is
/// opened, a file no stamp can size is refused unread, and a model's side files share one budget
/// charged by the bytes each read actually brought back, so a small model that names a huge file
/// stops before it opens it ([`MediaImporter::read_bounded`],
/// [`MODEL_FILE_MAX_BYTES`], [`MODEL_SIDES_MAX_BYTES`]). A file the confinement
/// refuses answers nothing, as a file that is not there does: the model is then probed without it,
/// or, when it cannot be, fails to probe and is left as it was saved. Every probe of the session
/// passes here for its whole life — a footage check's, whichever call runs it, a relink's, the
/// replacement of footage, an After Effects import's — but an import's own probe of its file,
/// [`Importer::probe_noting`], which stays EffectCraft's (AD25 says why).
struct MediaImporter {
    /// The session's file services: the one way this importer reads a file a model names.
    services: Arc<dyn Services>,
    /// The byte limits this importer weighs every read against: production builds take
    /// [`MediaLimits::default`]; a unit test stands its own figures in over the same chain.
    limits: MediaLimits,
}

/// The most bytes this importer reads of one model's own file, or of one of the files that model
/// names beside itself: 256 MiB. EffectCraft publishes no byte budget a loader could copy at the
/// pin — the media crate reads every file whole (its reader is what AD25 routes past) — and what
/// `effectcraft_model` publishes is a texture-pixel budget, not a byte one: `MAX_TEXTURE_PIXELS`
/// is 1<<26 pixels (`crates/model/src/lib.rs`:71 at the pin). This figure is that budget read as
/// bytes: the largest texture the pin budgets, held one byte per channel. No phone's own model or
/// texture file comes near it, while a file that large is more than a phone means to hold open at
/// once, so a probe weighs a file at the length its service reports for it and refuses it whole
/// before a byte of it opens, rather than after some allocation has tried to hold it — and a file
/// its service cannot weigh at all is refused unread the same way, a bound being no thing to hold
/// a file that has no length to weigh against it. One number
/// stands here once; [`MODEL_SIDES_MAX_BYTES`] and every refusal quote this one.
pub(crate) const MODEL_FILE_MAX_BYTES: u64 = 1 << 28;

/// The budget across the one model's side files, charged by the bytes each read actually brought
/// back: as much as four files of [`MODEL_FILE_MAX_BYTES`] could charge. The
/// loader holds what every side file it reads brought, so a per-file cap alone lets a model that
/// names file after file pass whatever any single file stays under; a side file past what is
/// left of this budget is a refused file, answered by nothing — the model is probed without it,
/// exactly as it is for a file the confinement refuses, one no stamp sizes, or one that is not there.
const MODEL_SIDES_MAX_BYTES: u64 = 4 * MODEL_FILE_MAX_BYTES;

/// The importer's byte limits as one value: the per-file cap and the side budget, the two figures
/// the constants above state for production. Every production build of the importer takes the
/// value [`MediaLimits::default`] gives; the same value read at smaller figures lets one unit
/// test the same accepted, refused and remaining-budget cases for a stand-in file that costs the
/// run kilobytes instead of gigabytes, with no second path through the loader to keep in step.
#[derive(Clone, Copy)]
struct MediaLimits {
    /// The most read of one model's own file, or of one file it names: [`MODEL_FILE_MAX_BYTES`]
    /// in production, a stand-in for it where a test weighs a simulated file.
    per_file: u64,
    /// The budget across one model's side files: [`MODEL_SIDES_MAX_BYTES`] in production, a
    /// stand-in for it where a test spends a budget.
    sides: u64,
}

impl Default for MediaLimits {
    /// The production figures, the ones every guide and refusal quotes.
    fn default() -> Self {
        MediaLimits { per_file: MODEL_FILE_MAX_BYTES, sides: MODEL_SIDES_MAX_BYTES }
    }
}

impl MediaImporter {
    /// The importer over the file services `session` holds now, at the production limits.
    fn over(session: &Session) -> Arc<dyn Importer> {
        Arc::new(MediaImporter { services: session.services.clone(), limits: MediaLimits::default() })
    }

    /// Whether EffectCraft's probe of `path` reads files beside it: the media crate routes exactly the
    /// extensions of its public `MODEL_EXTENSIONS` (`crates/media/src/lib.rs`:74) to the model probe,
    /// matched as the last dotted part of the name, lower-cased (:125-127).
    fn names_side_files(path: &str) -> bool {
        let named = std::path::Path::new(path).extension().and_then(std::ffi::OsStr::to_str).unwrap_or("").to_ascii_lowercase();
        effectcraft_media::MODEL_EXTENSIONS.contains(&named.as_str())
    }

    /// The bytes of `path`, asked for as a read bounded by `max` and weighed before any of it is
    /// opened: the length the service reports for the file — `stamp`, metadata and no bytes, and
    /// one a confinement confines like every other path — must fit `max`, and one that does not is
    /// refused with an error naming the file and the bound in the trait's own words. The length
    /// must be weighed at this layer because no layer below can be held to it: the session's
    /// confined services override `read_file`, `stamp` and the rest at the pin but not
    /// `read_file_bounded`, whose trait default reads the file whole through `read_file` first and
    /// looks at the length only after it is in memory — the bound could not stop an allocation
    /// there, only report one that stood (`crates/engine/src/services.rs`:10-15 and
    /// `crates/automation/src/confine.rs`:571-597 at the pin; `FsServices::read_file_bounded`
    /// checks the length before reserving, `crates/engine/src/services.rs`:79-97, and gets the
    /// same read). Two rules stand on top of that weighing because a read cannot be trusted further
    /// than its bound: a file the service cannot size is refused unread — the bound has nothing to
    /// weigh it against, so none of its bytes opens — and what a bounded read answers over the
    /// bound it was asked with is refused whole, in the bounded read's own words, nothing of it
    /// kept. What grew between its weighing and its read is read once whole by the read below
    /// before this layer can refuse it: no layer of this SDK can stop a reader it does not write.
    fn read_bounded(&self, path: &str, max: u64) -> std::io::Result<Vec<u8>> {
        let Some((size, _)) = self.services.stamp(path) else {
            return Err(std::io::Error::new(std::io::ErrorKind::InvalidData, format!("{path} reports no length to weigh it at, and is not read")));
        };
        if size > max {
            return Err(std::io::Error::new(std::io::ErrorKind::InvalidData, format!("{path} is larger than the {max}-byte limit")));
        }
        let bytes = self.services.read_file_bounded(path, max)?;
        if bytes.len() as u64 > max {
            return Err(std::io::Error::new(std::io::ErrorKind::InvalidData, format!("{path} is larger than the {max}-byte limit")));
        }
        Ok(bytes)
    }
}

impl Importer for MediaImporter {
    fn probe(&self, path: &str) -> std::result::Result<Footage, String> {
        if !Self::names_side_files(path) {
            return effectcraft_media::probe(path).map_err(|error| error.to_string());
        }
        let bytes = self.read_bounded(path, self.limits.per_file).map_err(|error| effectcraft_media::MediaError::Io(format!("{path}: {error}")).to_string())?;
        let spent = std::cell::Cell::new(0u64);
        let beside = |name: &str| {
            let file = doc_path::resolve(name, Some(path)).ok()?;
            let file = file.to_string_lossy();
            // The side budget is spent by the bytes a read actually brought back, and every read
            // is asked for at the smaller of the one-file cap and what the budget has left: what
            // this layer keeps is what spends, and a read it refuses for answering over its bound
            // spends nothing. A side file that no longer fits what is left — like one too large
            // for a single file, or one no stamp will weigh — is answered by nothing: the
            // refused-file rule, probed without it, never opened.
            let bound = self.limits.per_file.min(self.limits.sides.saturating_sub(spent.get()));
            let bytes = self.read_bounded(&file, bound).ok()?;
            spent.set(spent.get().saturating_add(bytes.len() as u64));
            Some(bytes)
        };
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

    /// A model's side file: three positions, the mesh a probe of the model cannot know without
    /// reading the file the model names.
    fn mesh_bytes() -> Vec<u8> {
        [0.0f32, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 1.0, 0.0].iter().flat_map(|value| value.to_le_bytes()).collect()
    }

    /// A glTF naming `sides` as its buffers, one mesh per named file: a probe that reads a named
    /// file adds that file's mesh, and one that does not has nothing to add for it.
    fn model_naming(sides: &[&str]) -> String {
        fn list(sides: &[&str], make: impl Fn(usize, &str) -> String) -> String {
            sides.iter().enumerate().map(|(index, side)| make(index, side)).collect::<Vec<_>>().join(",")
        }
        format!(
            "{{\"asset\":{{\"version\":\"2.0\"}},\"buffers\":[{}],\"bufferViews\":[{}],\"accessors\":[{}],\"meshes\":[{{\"primitives\":[{}]}}],\"nodes\":[{{\"mesh\":0}}],\"scenes\":[{{\"nodes\":[0]}}],\"scene\":0}}",
            list(sides, |_, side| format!("{{\"uri\":\"{side}\",\"byteLength\":36}}")),
            list(sides, |index, _| format!("{{\"buffer\":{index},\"byteOffset\":0,\"byteLength\":36}}")),
            list(sides, |index, _| format!(
                "{{\"bufferView\":{index},\"componentType\":5126,\"count\":3,\"type\":\"VEC3\",\"min\":[0.0,0.0,0.0],\"max\":[1.0,1.0,0.0]}}"
            )),
            list(sides, |index, _| format!("{{\"attributes\":{{\"POSITION\":{index}}}}}")),
        )
    }

    /// Stand a model naming `sides`, each named file present with its mesh bytes, in a scratch
    /// folder of the test's own, and hand back the folder, the model and the named files' paths.
    /// The paths are the canonical ones, as a confinement reads them.
    fn a_model_naming(sides: &[&str]) -> (tempfile::TempDir, std::path::PathBuf, Vec<std::path::PathBuf>) {
        let scratch = tempfile::tempdir().expect("a scratch folder");
        let root = scratch.path().canonicalize().expect("the scratch folder as the disk names it");
        let model = root.join("scene.gltf");
        std::fs::write(&model, model_naming(sides)).expect("a model file");
        let named: Vec<std::path::PathBuf> = sides.iter().map(|side| root.join(side)).collect();
        for file in &named {
            std::fs::write(file, mesh_bytes()).expect("a side file");
        }
        (scratch, model, named)
    }

    /// The session's file services as a test sees what comes through them: every read noted with
    /// the bound it was asked with, if any bound it; per file a length the test claims, so a
    /// file can stand too large for a probe without a large file being written anywhere; and per
    /// file a length a read answers, so a service's read of a large file stands in without one
    /// either — the point is the refusing, not the disk. A file's length can also be hidden, so
    /// no stamp reports it, and the bounded reads can be let deaf to the bound they are asked
    /// with. Reads go on to the real disk beneath, small files only.
    #[derive(Default)]
    struct ReadRecorder {
        reads: std::sync::Mutex<Vec<(String, Option<u64>)>>,
        claimed: std::sync::Mutex<Vec<(String, u64)>>,
        answered: std::sync::Mutex<Vec<(String, u64)>>,
        hidden: std::sync::Mutex<Vec<String>>,
        deaf: std::sync::atomic::AtomicBool,
    }

    impl ReadRecorder {
        /// Tell the recorder `path` stands `size` bytes long, whatever the disk says of its real,
        /// small file.
        fn claim(&self, path: &std::path::Path, size: u64) {
            self.claimed.lock().expect("the claims").push((path.display().to_string(), size));
        }

        /// Tell the recorder a read of `path` answers `size` bytes, as a service's read of a file
        /// that large would, while the file on the disk stays the small one it was written as.
        fn answer_as(&self, path: &std::path::Path, size: u64) {
            self.answered.lock().expect("the answers").push((path.display().to_string(), size));
        }

        /// Tell the recorder no stamp reports a length for `path`, the disk's own metadata included.
        fn hide_length(&self, path: &std::path::Path) {
            self.hidden.lock().expect("the hidden").push(path.display().to_string());
        }

        /// Let the recorder's bounded reads hand back what they read however large it stands,
        /// over the bound they were asked with, as a bounded read cannot everywhere be held to.
        fn ignore_bounds(&self) {
            self.deaf.store(true, std::sync::atomic::Ordering::SeqCst);
        }

        /// The bytes a read of `path` answers: the file the disk holds, grown to the length the
        /// test stood it at by trailing spaces — which a JSON model file reads past without a
        /// second thought, so the stand-in probes as the large file it stands for.
        fn bytes_of(&self, path: &str) -> std::io::Result<Vec<u8>> {
            if let Some((_, size)) = self.answered.lock().expect("the answers").iter().find(|(named, _)| *named == path) {
                let mut bytes = std::fs::read(path)?;
                bytes.resize(usize::try_from(*size).expect("a stand-in length that fits this machine"), b' ');
                return Ok(bytes);
            }
            std::fs::read(path)
        }

        /// The reads asked of the recorder, each with its bound.
        fn reads(&self) -> Vec<(String, Option<u64>)> {
            self.reads.lock().expect("the log").clone()
        }

        /// Whether any read of `path` was asked, however it was bound.
        fn read(&self, path: &std::path::Path) -> bool {
            let named = path.display().to_string();
            self.reads.lock().expect("the log").iter().any(|(read, _)| *read == named)
        }

        /// The bound, if any, the recorder was asked for on `path`.
        fn bound_of(&self, path: &std::path::Path) -> Option<Option<u64>> {
            let named = path.display().to_string();
            self.reads.lock().expect("the log").iter().find(|(read, _)| *read == named).map(|(_, bound)| *bound)
        }
    }

    impl Services for ReadRecorder {
        fn read_file(&self, path: &str) -> std::io::Result<Vec<u8>> {
            self.reads.lock().expect("the log").push((path.to_string(), None));
            self.bytes_of(path)
        }

        fn read_file_bounded(&self, path: &str, max: u64) -> std::io::Result<Vec<u8>> {
            self.reads.lock().expect("the log").push((path.to_string(), Some(max)));
            let bytes = self.bytes_of(path)?;
            // As the trait's own default reads for a service that overrides no bounded read of
            // its own — the whole of it first, its length weighed only after it came back —
            // unless the recorder was told that not even that much holds here.
            if !self.deaf.load(std::sync::atomic::Ordering::SeqCst) && bytes.len() as u64 > max {
                return Err(std::io::Error::new(std::io::ErrorKind::InvalidData, format!("{path} is larger than the {max}-byte limit")));
            }
            Ok(bytes)
        }

        fn write_file(&self, _: &str, _: &[u8]) -> std::io::Result<()> {
            Err(std::io::Error::new(std::io::ErrorKind::PermissionDenied, "a recorder keeps nothing"))
        }

        fn stamp(&self, path: &str) -> Option<(u64, u128)> {
            if self.hidden.lock().expect("the hidden").iter().any(|named| *named == path) {
                return None;
            }
            if let Some((_, size)) = self.claimed.lock().expect("the claims").iter().find(|(named, _)| *named == path) {
                return Some((*size, 0));
            }
            std::fs::metadata(path).ok().map(|meta| (meta.len(), 0))
        }
    }

    /// The limits every bound case below runs the loader at: production's one-file-to-side-budget
    /// ratio of 1:4 at figures a unit run can afford, so a simulated file costs its test a few
    /// KiB, and not production's 256 MiB per file and 1 GiB of side budget. The fractions the
    /// tests weigh reads at — nine-tenths of a cap, four-fifths, the last of the budget — stand
    /// for the same cases at either scale.
    const TEST_LIMITS: MediaLimits = MediaLimits { per_file: 1 << 12, sides: 1 << 14 };

    /// The whole services chain a session's probe really reads through: the recorder as the
    /// session's own services, wrapped by `confined` the way the app confines a session, so the
    /// confined services over the recorder carry the model and its side files, and the importer
    /// installed over them is the production build at the test's limits — the same one path
    /// through the same chain, only the figures standing in for production's.
    fn confined_over(recorder: Arc<ReadRecorder>, root: &std::path::Path) -> Arc<dyn Importer> {
        let confinement = Confinement::new(&[root.to_path_buf()], &[]).expect("a confinement over the scratch folder");
        let mut session = build(Platform::current(), &folders(None), &HardwareChoice::default());
        session.services = recorder;
        let mut backend = confined(session, confinement);
        let session = backend.session().expect("the confined session");
        let importer = Arc::new(MediaImporter { services: session.services.clone(), limits: TEST_LIMITS });
        session.importer = Some(importer.clone());
        importer
    }

    #[test]
    fn a_model_probe_asks_every_read_bounded_to_the_model_cap() {
        let (_scratch, model, sides) = a_model_naming(&["buffer.bin"]);
        let recorder = Arc::new(ReadRecorder::default());
        MediaImporter { services: recorder.clone(), limits: TEST_LIMITS }.probe(&model.to_string_lossy()).expect("the model probes");
        assert_eq!(
            recorder.bound_of(&model),
            Some(Some(TEST_LIMITS.per_file)),
            "the model's own file is asked for as a bounded read at the cap, never whole: {:?}",
            recorder.reads()
        );
        assert_eq!(
            recorder.bound_of(&sides[0]),
            Some(Some(TEST_LIMITS.per_file)),
            "the file the model names is asked for as a bounded read at the cap, never whole: {:?}",
            recorder.reads()
        );
    }

    #[test]
    fn an_oversized_model_file_is_refused_before_a_byte_of_it_is_read() {
        let (scratch, model, _) = a_model_naming(&["buffer.bin"]);
        let recorder = Arc::new(ReadRecorder::default());
        recorder.claim(&model, TEST_LIMITS.per_file + 1);
        let importer = confined_over(recorder.clone(), &scratch.path().canonicalize().expect("the scratch folder as the disk names it"));
        let error = importer.probe(&model.to_string_lossy()).expect_err("a model whose length passes the cap does not probe");
        assert!(error.contains("scene.gltf") && error.contains(&TEST_LIMITS.per_file.to_string()), "the refusal names the file and the cap it passed: {error}");
        assert!(!recorder.read(&model), "the oversized model's bytes were never read: {:?}", recorder.reads());
    }

    #[test]
    fn an_oversized_side_file_is_left_out_of_its_models_probe_without_being_read() {
        let (scratch, model, sides) = a_model_naming(&["buffer.bin"]);
        let recorder = Arc::new(ReadRecorder::default());
        recorder.claim(&sides[0], TEST_LIMITS.per_file + 1);
        let importer = confined_over(recorder.clone(), &scratch.path().canonicalize().expect("the scratch folder as the disk names it"));
        // The refused side file is what a file that is not there is to this probe: the same
        // failure the loader makes of the model without it, its bytes never opened.
        let error =
            importer.probe(&model.to_string_lossy()).expect_err("a model whose only buffer is too large to read fails as one whose buffer is absent does");
        assert!(error.contains("buffer.bin"), "the refusal says which resource the model is missing: {error}");
        assert!(
            !recorder.read(&sides[0]),
            "the oversized side file was refused as a refused file answers nothing, its bytes never opened: {:?}",
            recorder.reads()
        );
    }

    #[test]
    fn a_model_stops_reading_side_files_when_the_side_budget_is_spent() {
        // Four side files whose reads answer nine-tenths of a single file's cap each, as a
        // service's reads of files that large would: what they answer is what spends the model's
        // side budget, and the fifth file — half a cap by its stamp, past the four-tenths of a
        // cap the four left — is refused whole, its bytes never opened. The files on the disk
        // stay the small ones they were written as: the point is the refusing, not the disk.
        let five = ["one.bin", "two.bin", "three.bin", "four.bin", "five.bin"];
        let (scratch, model, named) = a_model_naming(&five);
        let recorder = Arc::new(ReadRecorder::default());
        for file in named.iter().take(4) {
            recorder.answer_as(file, TEST_LIMITS.per_file * 9 / 10);
        }
        recorder.claim(&named[4], TEST_LIMITS.per_file / 2);
        let importer = confined_over(recorder.clone(), &scratch.path().canonicalize().expect("the scratch folder as the disk names it"));
        let error = importer
            .probe(&model.to_string_lossy())
            .expect_err("the model is missing the side file its budget would not hold, as it would be with that file absent");
        assert!(error.contains("missing resource"), "the refusal says which resource the model is missing: {error}");
        let reads = recorder.reads();
        let read_sides = named.iter().filter(|file| reads.iter().any(|(read, _)| *read == file.display().to_string())).count();
        assert_eq!(
            read_sides, 4,
            "four side files of what their reads answered fit the model's budget and were read; the fifth is past what they left of it, and was not opened: {reads:?}"
        );
    }

    #[test]
    fn a_side_file_whose_length_no_stamp_reports_is_refused_unread() {
        // A permitted file whose length no stamp reports cannot be weighed against any bound at
        // all, so it never reaches the read: it stands refused the way a refused file is,
        // answered by nothing, its bytes never opened.
        let (scratch, model, sides) = a_model_naming(&["buffer.bin"]);
        let recorder = Arc::new(ReadRecorder::default());
        recorder.hide_length(&sides[0]);
        let importer = confined_over(recorder.clone(), &scratch.path().canonicalize().expect("the scratch folder as the disk names it"));
        let error = importer.probe(&model.to_string_lossy()).expect_err("a model whose buffer cannot be weighed reads no buffer");
        assert!(error.contains("buffer.bin"), "the unweighable buffer answers nothing, as an absent one does: {error}");
        assert!(!recorder.read(&sides[0]), "the unsized side file was refused unread: no read of its bytes was ever asked: {:?}", recorder.reads());
    }

    #[test]
    fn a_model_file_whose_length_no_stamp_reports_fails_the_probe_unread() {
        // The same rule on the model's own file: what cannot be weighed cannot be read, and the
        // probe fails naming the file while none of its bytes is opened.
        let (scratch, model, _) = a_model_naming(&["buffer.bin"]);
        let recorder = Arc::new(ReadRecorder::default());
        recorder.hide_length(&model);
        let importer = confined_over(recorder.clone(), &scratch.path().canonicalize().expect("the scratch folder as the disk names it"));
        let error = importer.probe(&model.to_string_lossy()).expect_err("a model that cannot be weighed does not probe");
        assert!(error.contains("scene.gltf") && error.contains("not read"), "the refusal names the file and says it was not read: {error}");
        assert!(!recorder.read(&model), "the unsized model's bytes were never read: {:?}", recorder.reads());
    }

    #[test]
    fn a_side_file_is_asked_at_what_is_left_of_the_budget_and_a_read_over_it_is_refused() {
        // Four side files whose reads answer four-fifths of a single file's cap each leave a
        // fifth of it of the budget. The fifth file weighs, by its stamp, half of what is left —
        // so it fits, and is asked for; what its read answers is more than what was left. The
        // read is asked at what is left, not at the per-file cap, and an answer over what was
        // asked stands refused: the model is probed without that file, as without any refused
        // one. The importer stands straight over the recorder here: the bound is this layer's to
        // ask with, and the recorder keeps the bounded reads honest the way the trait's own
        // default keeps them — weighing what the whole read brought, after it.
        let (_scratch, model, named) = a_model_naming(&["one.bin", "two.bin", "three.bin", "four.bin", "five.bin"]);
        let recorder = Arc::new(ReadRecorder::default());
        let answered = TEST_LIMITS.per_file * 8 / 10;
        for file in named.iter().take(4) {
            recorder.answer_as(file, answered);
        }
        let left = TEST_LIMITS.sides - 4 * answered;
        recorder.claim(&named[4], left / 2);
        recorder.answer_as(&named[4], left + TEST_LIMITS.per_file / 16);
        let importer = MediaImporter { services: recorder.clone(), limits: TEST_LIMITS };
        let error = importer.probe(&model.to_string_lossy()).expect_err("a read over what was left of the budget answers nothing, as every refused read does");
        assert!(error.contains("five.bin"), "the model is probed without the refused side file: {error}");
        assert_eq!(
            recorder.bound_of(&named[4]),
            Some(Some(left)),
            "the fifth side file was asked for at the smaller of the cap and what the budget left, not at the cap: {:?}",
            recorder.reads()
        );
    }

    #[test]
    fn a_read_that_answers_more_than_the_bound_it_was_asked_is_refused_and_keeps_nothing() {
        // A bounded read that hands back more than the bound it was asked with cannot be kept:
        // what came back over the bound is refused whole, in the bounded read's own words, and
        // the probe never takes it for the file's bytes. A confined session's own chain cannot
        // answer like this — its default bounded read weighs what the whole read brought — but
        // an importer installed straight over a session's services takes those services as they
        // are, so here the recorder plays the unruly one, weighing nothing of its own.
        let (_scratch, model, _) = a_model_naming(&["buffer.bin"]);
        let recorder = Arc::new(ReadRecorder::default());
        recorder.ignore_bounds();
        recorder.answer_as(&model, TEST_LIMITS.per_file + 1);
        let importer = MediaImporter { services: recorder.clone(), limits: TEST_LIMITS };
        let error = importer.probe(&model.to_string_lossy()).expect_err("bytes over the cap cannot pass for the model's own");
        assert!(
            error.contains("scene.gltf") && error.contains(&TEST_LIMITS.per_file.to_string()),
            "the refusal names the file and the bound its read crossed: {error}"
        );
    }
}
