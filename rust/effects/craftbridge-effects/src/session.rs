//! The construction of CraftBridge's own EffectCraft session (AD1).
//!
//! EffectCraft's own host builder takes its folders from `EFFECTCRAFT_CONFIG_DIR` or the desktop
//! conventions and starts external helper processes; a phone has neither. This builds the same
//! session through the engine's public fields alone: the app's [`Folders`] supply what the desktop
//! host derives, the media importer is EffectCraft's own probe, reading a 3D model's files through the
//! session's file services (AD26), and the exporter is CraftBridge's (AD7), and the
//! one thing deliberately missing is the helper hooks, so a command that wants a helper finds none
//! and answers that helpers are not available, and nothing here can start a process.

use std::cell::RefCell;
use std::collections::HashMap;
use std::ffi::OsStr;
use std::fs::File;
use std::path::Path;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use craftbridge_core::folders::Folders;
use craftbridge_core::{Platform, TotalMemory, available_memory, total_memory};
use effectcraft_automation::Backend;
use effectcraft_automation::confine::{Access, Confinement};
use effectcraft_engine::prefs::{HEADLESS_MEDIA_CACHE, Prefs};
use effectcraft_engine::project::{Footage, Project};
use effectcraft_engine::sysinfo::SysMemory;
use effectcraft_engine::{Importer, PCRAFT_MAX_INPUT, PictureInput, Services, Session, doc_path};
use serde_json::Value;
use sha2::{Digest, Sha256};

use crate::hardware::{HardwareChoice, HardwareExporter};
use crate::services::{StandIn, Writes};
use crate::{fonts, plugins};

/// The most bytes one read of a model's files asks for, a PhotoCraft document's apart ([`read_limit`]):
/// of the model's own file, or of one file it names. EffectCraft's model loader takes at most this much
/// data into one import, its buffers, arrays and embedded images together (`crates/model/src/scene.rs`,
/// `limits`), so a buffer or a material library longer than this is one the loader refuses whole anyway.
const MODEL_READ_MAX_BYTES: u64 = 2 << 30;

/// The extension of the file `path` names, in lower case, as EffectCraft's media crate reads one to tell
/// a file's kind (`crates/media/src/lib.rs`, `ext_of`).
fn extension(path: &str) -> String {
    Path::new(path).extension().and_then(OsStr::to_str).unwrap_or("").to_ascii_lowercase()
}

/// The most bytes a read of `path`, one of a model's files, asks for: a PhotoCraft document (`.pcraft`)
/// at the PhotoCraft input limit, which EffectCraft's own reader of a model's files weighs a file of that
/// kind against before it reads it (`crates/media/src/lib.rs`, `read_regular_file_stamped` and
/// `input_limit`), and every other file at [`MODEL_READ_MAX_BYTES`].
fn read_limit(path: &str) -> u64 {
    if extension(path) == "pcraft" { PCRAFT_MAX_INPUT } else { MODEL_READ_MAX_BYTES }
}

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
pub(crate) struct MediaImporter {
    /// The file services every file of a model is read through: the session's own, from before any
    /// confinement. The confined services EffectCraft puts in their place override no bounded read, so
    /// the trait's default would read a file whole before weighing it against its bound
    /// (`crates/automation/src/confine.rs`, `ConfinedServices`; `crates/engine/src/services.rs`,
    /// `Services::read_file_bounded`).
    services: Arc<dyn Services>,
    /// A confined session's confinement, which decides before each read whether the file may be read.
    confinement: Option<Confinement>,
}

impl MediaImporter {
    /// The importer of a session that is not confined, over the file services `session` holds.
    pub(crate) fn over(session: &Session) -> Arc<dyn Importer> {
        Arc::new(MediaImporter { services: session.services.clone(), confinement: None })
    }

    /// Whether EffectCraft's probe reads `path` as a model: its [`extension`] is one of the media crate's
    /// public `MODEL_EXTENSIONS`, as the probe tells one (`crates/media/src/probe.rs`, `probe`).
    fn is_model(path: &str) -> bool {
        effectcraft_media::MODEL_EXTENSIONS.contains(&extension(path).as_str())
    }

    /// One read of a file of a model. The confinement refuses a file outside its roots ([`permit`]), before
    /// anything of it is read; the services' own bounded read then takes the file only within [`read_limit`], and the native services weigh the opened
    /// file before reading a byte of it (`crates/engine/src/services.rs`, `FsServices::read_file_bounded`).
    fn read(&self, path: &str) -> std::io::Result<Vec<u8>> {
        if let Some(confinement) = &self.confinement {
            permit(confinement, path, Access::Read)?;
        }
        self.services.read_file_bounded(path, read_limit(path))
    }

    /// The reader of the files the model at `model` names, which every load of one probe reads through.
    fn beside<'a>(&'a self, model: &'a str) -> Beside<'a> {
        Beside { importer: self, model, seen: RefCell::default(), changed: RefCell::default() }
    }

    /// The bytes of the model file at `path`, read as [`Self::read`] reads; a model file the services do
    /// not read fails as EffectCraft's probe fails one it cannot read. The bytes serve every load of the
    /// probe, so no later read of them is compared.
    fn read_model(&self, path: &str) -> std::result::Result<Vec<u8>, String> {
        self.read(path).map_err(|error| effectcraft_media::MediaError::Io(format!("{path}: {error}")).to_string())
    }

    /// EffectCraft's probe of the model at `path`, whose file holds `bytes`, over the reader `beside`.
    fn probe_over(path: &str, bytes: &[u8], beside: &Beside) -> std::result::Result<Footage, String> {
        beside.load(|reader| effectcraft_media::probe_model(path, bytes, reader).map_err(|error| error.to_string()))
    }
}

/// What the first read of one of a model's files saw, which every later read of the file must see again.
#[derive(Clone, Copy, PartialEq)]
enum Seen {
    /// No bytes: the read was refused, by the confinement, the bound or the disk.
    Nothing,
    /// The file's bytes, as the SHA-256 of them. The file's stamp (`Services::stamp`) would not tell two
    /// reads apart: it answers nothing for a file it cannot date (one dated before 1970 among them), two
    /// answers of nothing are equal, and one size and modification time can hold other bytes.
    Read([u8; 32]),
}

/// The reader of the files a model names. Each name is resolved against the model's folder by the
/// engine's rule for a path a document stores (`crates/engine/src/footage/doc_path.rs`, `resolve`), which
/// is the resolution EffectCraft's own reader makes, and read as [`MediaImporter::read`] reads; a name the
/// rule does not follow and a refused read both answer nothing.
///
/// An import loads a model twice over one reader ([`MediaImporter::probe_noting`]), and the note it gives
/// must tell of the same files as the item. Keeping each file's bytes for the second load would hold
/// every file a model names at once, where EffectCraft's own reader keeps none of a file once it has
/// handed it on. So the reader keeps only what the first read of each file saw ([`Seen`]), and hands
/// the bytes on, hashing them as they pass. A later read of a file answers as the first did: nothing
/// again, unread, after a refusal; otherwise the file read again, while its bytes hash as the first
/// read's did. A file whose bytes differ, between two reads of it, answers nothing and fails the load
/// ([`Self::load`]).
struct Beside<'a> {
    importer: &'a MediaImporter,
    model: &'a str,
    /// What the first read of each file saw, by its resolved path.
    seen: RefCell<HashMap<String, Seen>>,
    /// The first file found changed since the first read of it.
    changed: RefCell<Option<String>>,
}

impl Beside<'_> {
    /// The bytes of the file `name` names, answered as the reader's own doc says.
    fn read(&self, name: &str) -> Option<Vec<u8>> {
        let path = doc_path::resolve(name, Some(self.model)).ok()?.to_string_lossy().into_owned();
        if self.seen.borrow().get(&path) == Some(&Seen::Nothing) {
            return None;
        }
        let (bytes, now) = match self.importer.read(&path) {
            Err(_) => (None, Seen::Nothing),
            Ok(bytes) => {
                let digest = Sha256::digest(&bytes).into();
                (Some(bytes), Seen::Read(digest))
            }
        };
        let first = *self.seen.borrow_mut().entry(path.clone()).or_insert(now);
        if first != now {
            return self.change(path);
        }
        bytes
    }

    /// Note that the file at `path` changed since the first read of it, which answers nothing.
    fn change(&self, path: String) -> Option<Vec<u8>> {
        self.changed.borrow_mut().get_or_insert(path);
        None
    }

    /// What `load` answers over this reader, unless a file it read changed since the first read of it:
    /// then the load fails, whatever it made of the file it was not given, in words that name the file
    /// and ask for another try, the words EffectCraft's own `file.open` gives a project that changed
    /// while it read it (`crates/engine/src/cmd/file.rs`, `open`).
    fn load<T>(&self, load: impl FnOnce(&dyn Fn(&str) -> Option<Vec<u8>>) -> std::result::Result<T, String>) -> std::result::Result<T, String> {
        let loaded = load(&|name| self.read(name));
        match self.changed.borrow().as_deref() {
            Some(file) => Err(effectcraft_media::MediaError::Io(format!("{file} changed while being read; try again")).to_string()),
            None => loaded,
        }
    }
}

/// The file EffectCraft opened for a probe of `input`, in the words its host's importer refuses anything else
/// with: bytes are handed only by a host whose files are in memory.
fn opened(input: PictureInput) -> std::result::Result<File, String> {
    match input {
        PictureInput::File(file) => Ok(file),
        PictureInput::Bytes { .. } => Err("expected a native media file".into()),
    }
}

/// What a media probe answers, its refusal in EffectCraft's words.
fn said<T>(probed: std::result::Result<T, effectcraft_media::MediaError>) -> std::result::Result<T, String> {
    probed.map_err(|error| error.to_string())
}

/// Every probe EffectCraft asks for is answered as its own host's importer answers it
/// (`crates/host/src/lib.rs`, `MediaImporter`), but for the reads of a model by its path, which go through
/// the session's services ([`MediaImporter`]). A probe handed an opened file reads that file alone, a
/// model's too, so it needs no reader of the files a model names: a model that needs one is refused
/// (`crates/media/src/probe.rs`, `probe_relink_file`). The host's importer leaves the methods last below to
/// the trait; each is written out here with the trait's answer and why it is the right one.
impl Importer for MediaImporter {
    fn probe(&self, path: &str) -> std::result::Result<Footage, String> {
        if !Self::is_model(path) {
            return said(effectcraft_media::probe(path));
        }
        Self::probe_over(path, &self.read_model(path)?, &self.beside(path))
    }

    /// For a model, EffectCraft's `probe_model` keeps what it left out to itself: only its own
    /// `probe_noting`, which reads the model's files off the disk, hands the note on
    /// (`crates/media/src/probe.rs`, `note_left_out` and `collect_left_out`). The note is the model
    /// loader's own warnings, so the model is loaded through the same reader as the probe's load to read
    /// them, and they are said in the probe's words: the model's path, then each warning, `; ` between
    /// (`crates/media/src/probe.rs`, `probe_model`). The reader answers both loads alike, or fails the
    /// import ([`Beside`]), so the note tells of the files the footage was made from. A model the loader
    /// refuses fails in the probe's words for that, before the probe loads it again.
    fn probe_noting(&self, path: &str) -> std::result::Result<(Footage, Option<String>), String> {
        if !Self::is_model(path) {
            return said(effectcraft_media::probe_noting(path));
        }
        let (bytes, beside) = (self.read_model(path)?, self.beside(path));
        let warnings = beside.load(|reader| {
            effectcraft_model::load(path, &bytes, reader)
                .map(|model| model.warnings)
                .map_err(|error| effectcraft_media::MediaError::Decode(format!("{path}: {error}")).to_string())
        })?;
        let footage = Self::probe_over(path, &bytes, &beside)?;
        Ok((footage, (!warnings.is_empty()).then(|| format!("{path}: {}", warnings.join("; ")))))
    }

    /// A model has no clock, so one put in a movie's place is probed as any model is.
    fn probe_with_origin(&self, path: &str, mpeg_picture_clock: bool) -> std::result::Result<Footage, String> {
        if Self::is_model(path) { self.probe(path) } else { said(effectcraft_media::probe_with_origin(path, mpeg_picture_clock)) }
    }

    /// As [`Self::probe_with_origin`], of a model too.
    fn probe_reload(&self, path: &str, picture: bool) -> std::result::Result<(Footage, Option<String>), String> {
        if Self::is_model(path) { self.probe_noting(path) } else { said(effectcraft_media::probe_noting_with_origin(path, picture)) }
    }

    /// The files the host's importer measures from the opened file: a movie by its extension, and the
    /// extensions of an MPEG stream, which EffectCraft's list of movies leaves out.
    fn probe_native_indexed_video(&self, path: &str, file: File) -> Option<std::result::Result<Footage, String>> {
        let extension = extension(path);
        let movie = effectcraft_media::VIDEO_EXTENSIONS.contains(&extension.as_str()) || matches!(extension.as_str(), "mpg" | "mpeg" | "ts" | "m2ts");
        movie.then(|| said(effectcraft_media::probe_relink_file(path, file)))
    }

    fn probe_relink(&self, path: &str, input: PictureInput) -> std::result::Result<Footage, String> {
        said(effectcraft_media::probe_relink_file(path, opened(input)?))
    }

    fn probe_relink_noting(&self, path: &str, input: PictureInput, picture: bool) -> std::result::Result<(Footage, Option<String>), String> {
        said(effectcraft_media::probe_relink_file_noting(path, opened(input)?, picture))
    }

    /// A movie that opens and cannot keep the clock answers footage without it, and only one that cannot be
    /// read is refused, so a search for moved media goes on past the first and stops at the second.
    fn probe_picture_clock(&self, path: &str, input: PictureInput) -> std::result::Result<Footage, String> {
        said(effectcraft_media::probe_picture_clock_outcome(path, opened(input)?))
    }

    /// The edit replaced matters only to an importer that shares one file's bytes between edits.
    fn probe_replacing(&self, path: &str, mpeg_picture_clock: bool, _: &str) -> std::result::Result<Footage, String> {
        self.probe_with_origin(path, mpeg_picture_clock)
    }

    /// A file on the disk is replaced before EffectCraft looks, so there is nothing to hold back.
    fn can_refresh_picture_source(&self, _: &str) -> bool {
        true
    }

    // The rest tell an importer that keeps media in memory what became of a file: that a reload begins, that
    // a candidate was taken, that a file was written, that a sequence has more frames. This one keeps none
    // and reads each file where it lies.
    fn reload_begins(&self, _: &Project) {}
    fn candidate_committed(&self, _: &str, _: u64) {}
    fn register(&self, _: &str, _: &[u8]) {}
    fn add_frames(&self, _: &[String]) {}
}

/// The confinement's check of a file a service is asked for, refused with the error EffectCraft's confined
/// services give a read they refuse (`crates/automation/src/confine.rs`, `ConfinedServices::read_file`).
fn permit(confinement: &Confinement, path: &str, access: Access) -> std::io::Result<()> {
    confinement.check(path, access).map(drop).map_err(|error| std::io::Error::new(std::io::ErrorKind::PermissionDenied, error.to_string()))
}

/// How a confined session's file service writes: only where the confinement lets a file be written.
/// EffectCraft's confined services pass each write on unchecked and leave it to the check of the command's
/// parameters (`crates/automation/src/confine.rs`, `ConfinedServices`), which name no file a command
/// writes beside one the project shows, such as each image of a vector file it converts.
struct WritesInside(Confinement);

impl Writes for WritesInside {
    fn write_file(&self, own: &dyn Services, path: &str, data: &[u8]) -> std::io::Result<()> {
        permit(&self.0, path, Access::Write)?;
        own.write_file(path, data)
    }
    // Checked before `own` is asked, which makes the file's folder first.
    fn store_file(&self, own: &dyn Services, path: &str, data: &[u8]) -> std::io::Result<()> {
        permit(&self.0, path, Access::Write)?;
        own.store_file(path, data)
    }
}

/// Confine the session `backend` runs, as [`Backend::confine`] does, with two things of our own. Its file
/// service refuses a write outside the write roots too ([`WritesInside`]), whichever command makes it and
/// however the command was reached (AD9). And its importer is made again over the file services from before
/// the confinement, with the confinement (AD26): an importer over those services alone would read a
/// model's files past the confinement, and one over the confined services that take their place would read
/// a file whole before weighing it against its bound. The one place the app confines its session.
pub(crate) fn confine(backend: &mut Backend, confinement: Confinement) {
    let services = backend.session().map(|session| session.services.clone());
    backend.confine(confinement.clone());
    if let (Some(session), Some(services)) = (backend.session(), services) {
        session.importer = Some(Arc::new(MediaImporter { services, confinement: Some(confinement.clone()) }));
        session.services = Arc::new(StandIn { own: session.services.clone(), writes: WritesInside(confinement) });
    }
}

/// A session of its own beside `session`, with nothing open, that finds and tells a file as `session` does: it
/// has its settings and its importer, and stands at the same file. It reads through `services`.
pub(crate) fn beside(session: &Session, services: Arc<dyn Services>) -> Session {
    Session { services, path: session.path.clone(), prefs: session.prefs.clone(), importer: session.importer.clone(), ..Session::new() }
}

/// Put `project`, the one `session` holds with another path here and there, in its place, as EffectCraft's
/// own edits outside the undo history are made (`Session::edit_without_undo`,
/// `crates/engine/src/session/edit.rs`, which it keeps to its crate): no undo step, and the steps
/// undone from this state stay on their branches ([`keep_branches`]).
pub(crate) fn restate(session: &mut Session, project: Arc<Project>) {
    let before = std::mem::replace(&mut session.project, project);
    keep_branches(session, &before);
    session.bump();
}

/// Have the branches of undone steps that grew from `before` grow from the project `session` holds now, which
/// is the same state of its history. A branch is attached to the state it grew from by that state's allocation,
/// so one left on the project replaced would be dropped with the next edit.
pub(crate) fn keep_branches(session: &mut Session, before: &Arc<Project>) {
    for branch in session.history.branches.iter_mut().filter(|branch| Arc::ptr_eq(&branch.parent, before)) {
        branch.parent = Arc::clone(&session.project);
    }
}

/// The exporter seam: the one place the session's exporter is chosen. It is CraftBridge's own (AD7):
/// EffectCraft's file exporter, the one the command line exports through, run on a pool the phone's
/// memory can feed, with the device's hardware encoder for the H.264 and HEVC movies `choice` says a request
/// chose it for.
fn exporter(choice: HardwareChoice) -> Arc<HardwareExporter> {
    Arc::new(HardwareExporter::new(choice))
}

/// 2.5 GiB: the most of a machine's memory [`kept_back_gb`] leaves where it keeps back less than the engine's
/// default. The caches take four fifths of it, 2 GiB, which is what a preview's two caches hold by the limits
/// each has of its own in EffectCraft: 1 GiB of processed layers (`LayerCache::default`) and 1 GiB of footage
/// frames (`DEFAULT_BUDGET`). A third, of decoded planes, fills from OpenEXR footage alone. So keeping back less
/// than the default never lets a preview's caches hold more together than those two limits let them. One of them
/// may hold more than its own: a composition without footage may fill the whole budget with layers.
const MACHINE_CACHES_FROM: u64 = 5 << 29;

/// The memory the session keeps out of its caches' reach, in the whole gigabytes of EffectCraft's setting for
/// it, "RAM Reserved for Other Applications", whose default is `default_gb`. The engine gives the caches four
/// fifths of the rest, and never less than 192 MiB, with which a preview computes the layers that do not fit
/// again on each frame.
///
/// - Of a machine's memory, all but [`MACHINE_CACHES_FROM`]; at least 3 GB, which leaves the system and the
///   other apps of a small phone most of its memory; and never more than the default, which is a computer's
///   and would leave a phone of 6 GB or less the least budget.
/// - Of an app's own limit, 1 GB. No other app takes from it, and an iPhone's is commonly less than the
///   default keeps back. Nothing kept back is too little: the fifth the engine leaves beside its budget is some
///   400 MB of a limit of 2 GB, less than an export needs for one 4K frame. One gigabyte leaves room for that
///   frame beside caches that are full, and for what the app itself holds.
fn kept_back_gb(total: TotalMemory, default_gb: u32) -> u32 {
    match total {
        TotalMemory::Machine(bytes) => {
            let past = bytes.saturating_sub(MACHINE_CACHES_FROM).div_ceil(1 << 30);
            u32::try_from(past).unwrap_or(u32::MAX).max(3).min(default_gb)
        }
        TotalMemory::AppLimit(_) => 1,
    }
}

/// The memory the platform states: its total, and how much of it is available. Nothing where it states no
/// total. A platform that states its total and not what is available is taken to have none to spare, for
/// which the engine halves the budget.
fn stated_memory() -> Option<(TotalMemory, u64)> {
    let total = total_memory().ok()?;
    Some((total, available_memory().unwrap_or(0)))
}

/// Give the session's caches the one budget they share, as EffectCraft's host gives a headless session's
/// (`crates/host/src/lib.rs`, `headless_session`): the footage frames capped, since a render reads each about
/// once; the layer cache put in the memory accountant with the others; and one reading of the memory
/// `stated`, a share of which the budget then is. With none stated the reading is of a single byte, which has the
/// least budget: without a reading, and for a total of 0, the engine takes the memory for unknown, whose budget is a
/// desktop's and more than an iPhone lets an app hold.
///
/// The accountant is one for the process, so the sessions of two engines share one budget rather than take
/// one each: together their caches are kept within the budget of the one that was called last ([`Sharer`]).
fn share_memory(session: &mut Session, stated: Option<(TotalMemory, u64)>) {
    session.footage_cap = Some(usize::try_from(HEADLESS_MEDIA_CACHE).unwrap_or(usize::MAX));
    let (total, available) = stated.unwrap_or((TotalMemory::Machine(0), 0));
    // Held until the session's settings are in the accountant, so no call begins between them and the word that they are.
    let mut standing = standing();
    // The session is new, so its settings are EffectCraft's own defaults.
    session.prefs.memory.ram_reserved_gb = kept_back_gb(total, session.prefs.memory.ram_reserved_gb);
    session.take_memory_reading(Some(SysMemory { total: total.bytes().max(1), available }));
    // After the reading, which applies a budget only where it changes one: another engine may be rendering
    // within the accountant's budget, and the one for unknown memory must not stand even for that moment.
    session.apply_cache_budgets();
    standing.of = None;
}

/// Whose settings of memory stand in the process's accountant.
struct Standing {
    /// The engine whose they are, where the calls leave no doubt of it.
    of: Option<u64>,
    /// How many calls the engines are answering.
    calls: usize,
}

impl Standing {
    /// Whether the settings of `engine`, a call of which begins, have to be put in the accountant for it. While another
    /// call is under way they have to be, whoever's stood last, since that call may change its own at any moment.
    fn begins(&mut self, engine: u64) -> bool {
        let stand = self.of == Some(engine) && self.calls == 0;
        self.of = Some(engine);
        self.calls += 1;
        !stand
    }

    /// A call of `engine` ends. If another's began during it, either may have been the last to put its settings there.
    fn ends(&mut self, engine: u64) {
        self.calls = self.calls.saturating_sub(1);
        self.of = self.of.filter(|of| *of == engine);
    }
}

static STANDING: Mutex<Standing> = Mutex::new(Standing { of: None, calls: 0 });

fn standing() -> MutexGuard<'static, Standing> {
    STANDING.lock().unwrap_or_else(PoisonError::into_inner)
}

/// An engine, as one of those of the process that share its accountant. Each has settings of its own for that: a budget
/// for what the caches hold, and limits on the memory of the whole process, past which they give way. An engine that
/// started since this one's last call, whether it still runs, has been closed or failed half way through its start, has
/// left its own there: a budget halved, it may be, because this engine's caches were full as it started, and in any case
/// settings that know nothing of what the app told this one to keep back. The accountant answers its budget and not its
/// limits, and engines whose budgets are equal may differ in those, so what stands there is told by the engines' calls.
pub(crate) struct Sharer(u64);

impl Sharer {
    pub(crate) fn new() -> Self {
        static ENGINES: AtomicU64 = AtomicU64::new(0);
        Self(ENGINES.fetch_add(1, Ordering::Relaxed))
    }

    /// Have the settings of this engine's session, which `backend` runs, stand while it answers a call, which lasts as
    /// long as what this answers.
    ///
    /// Of two engines rendering at once, the one whose call began last has its settings stand, until the other's next
    /// call. They bound only what the caches keep, so no render fails for it.
    pub(crate) fn call_begins(&self, backend: &mut Backend) -> Option<Call> {
        let session = backend.session()?;
        // Held while they are put there, so that of two calls that begin at once the last has its own stand.
        let mut standing = standing();
        if standing.begins(self.0) {
            session.apply_cache_budgets();
        }
        Some(Call(self.0))
    }
}

/// A call of the engine it names, under way until this is dropped.
#[must_use]
pub(crate) struct Call(u64);

impl Drop for Call {
    fn drop(&mut self) {
        standing().ends(self.0);
    }
}

/// Have the session keep back its own share of the memory, `kept_back_gb`, wherever the setting stands at EffectCraft's
/// own default. That is a computer's, which would hold most phones' caches to the least budget, and it is what every
/// reset of the settings leaves. Only the setting is asked, never which command left it so: the default stands for the
/// session's own share, whoever set it.
pub(crate) fn keep_back_own_share(session: &mut Session, kept_back_gb: u32) {
    let reserved = session.prefs.memory.ram_reserved_gb;
    if reserved != kept_back_gb && reserved == Prefs::default().memory.ram_reserved_gb {
        session.prefs.memory.ram_reserved_gb = kept_back_gb;
        session.prefs_changed();
    }
}

/// Build the session (plan §19, steps 1 and 2): every field from public inputs, the plug-in hooks from the
/// PD13 switch for `platform`, no helper hooks, and then EffectCraft's own script-runner install, with its
/// caches held to one budget of the memory the platform states. The platform is a parameter so a test can
/// build the iOS session's shape on the host and pin its policy there, while the gate's phone builds prove
/// the code compiles for the phones. The exporter encodes in hardware while `choice` says the request being
/// answered chose it.
pub(crate) fn build(platform: Platform, folders: &Folders, choice: &HardwareChoice) -> Session {
    build_with_memory(platform, folders, choice, stated_memory())
}

/// [`build`] with the memory `stated`, so a test builds the session of a phone of any size, and of a platform
/// that states none.
fn build_with_memory(platform: Platform, folders: &Folders, choice: &HardwareChoice, stated: Option<(TotalMemory, u64)>) -> Session {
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
    share_memory(&mut session, stated);
    // AD2 (plan §19, step 1): then the phone's fonts. The platform's font folders are registered
    // through EffectCraft's one registration entry, and the font-list filter is set from the same
    // answer, before the session serves its first command.
    fonts::register(folders);
    session
}

/// The key every read of the document's state answers the project's identity under: `projectEpoch`,
/// the engine's own word for it — its `timeline.revealMask` event carries the same value under
/// this key (`crates/engine/src/cmd/mask.rs`, `new_mask`), and the one counter it reads from is
/// `script_ui.project_epoch` (`crates/engine/src/scriptui.rs`, `ScriptUi`). One key serves every read, so a caller
/// that holds state by id compares one value and needs no inference.
pub const PROJECT_EPOCH_KEY: &str = "projectEpoch";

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

    /// The session `build` makes where the platform states `stated`.
    fn built_with(stated: Option<(TotalMemory, u64)>) -> Session {
        build_with_memory(Platform::current(), &folders(None), &HardwareChoice::default(), stated)
    }

    /// The most the footage frames of a session with no window keep, 1 GiB.
    const FOOTAGE_CAP: usize = 1 << 30;

    #[test]
    fn the_footage_frames_keep_at_most_a_headless_sessions_cap() {
        let session = build(Platform::current(), &folders(None), &HardwareChoice::default());
        assert_eq!(session.footage_cap, Some(FOOTAGE_CAP));
        assert!(session.footage.cache_budget().is_some_and(|budget| budget <= FOOTAGE_CAP), "{:?}", session.footage.cache_budget());
    }

    #[test]
    fn the_layer_cache_holds_the_shared_budget_and_is_in_the_memory_accountant() {
        // The accountant keeps each cache registered with it by a weak reference, and nothing else keeps one
        // of a session's layer cache: a session nobody gave a budget has none.
        assert_eq!(Arc::weak_count(&Session::default().layer_cache), 0);
        for stated in [stated_memory(), Some((TotalMemory::AppLimit(3 << 30), 2 << 30)), None] {
            let session = built_with(stated);
            assert_eq!(session.layer_cache.budget(), session.memory_budget().bytes, "{stated:?}");
            assert_eq!(Arc::weak_count(&session.layer_cache), 1, "{stated:?}");
        }
    }

    /// What the engine keeps back for other applications unless it is told otherwise.
    fn default_reserve_gb() -> u32 {
        Prefs::default().memory.ram_reserved_gb
    }

    /// The budget of each phone is the engine's share of the memory stated for it, and every cache follows it:
    /// four fifths of what is left past what is kept back, never less than 192 MiB, and half where the memory
    /// is low.
    #[test]
    fn the_budget_is_a_share_of_the_memory_the_platform_states() {
        const GIB: u64 = 1 << 30;
        const MIB: u64 = 1 << 20;
        const LEAST: u64 = 192 * MIB;
        use TotalMemory::{AppLimit, Machine};
        for (total, available, kept_back, budget) in [
            // The memory a machine states: phones of 2.5, 4, 6, 8, 10 and 12 GB, the kernel's own part left out.
            (Machine(2478 * MIB), 1197 * MIB, 3, LEAST),
            (Machine(3770 * MIB), 1844 * MIB, 3, 698 * MIB * 4 / 5),
            (Machine(5600 * MIB), 3000 * MIB, 3, 2528 * MIB * 4 / 5),
            (Machine(7500 * MIB), 4000 * MIB, 5, 2380 * MIB * 4 / 5),
            (Machine(7500 * MIB), 500 * MIB, 5, 2380 * MIB * 4 / 5 / 2),
            (Machine(9600 * MIB), 5000 * MIB, 6, 3456 * MIB * 4 / 5),
            (Machine(11_400 * MIB), 6000 * MIB, 6, 5256 * MIB * 4 / 5),
            // The app's own limit, which no other app takes from.
            (AppLimit(2 * GIB), 2 * GIB - LEAST, 1, GIB * 4 / 5),
            (AppLimit(3 * GIB), 3 * GIB - LEAST, 1, 2 * GIB * 4 / 5),
            (AppLimit(GIB), GIB - LEAST, 1, LEAST),
        ] {
            let session = built_with(Some((total, available)));
            let taken = session.memory_budget();
            assert_eq!(session.prefs.memory.ram_reserved_gb, kept_back, "{total:?}");
            assert_eq!((taken.installed, taken.bytes as u64), (Some(total.bytes()), budget), "{total:?} with {available} available");
            assert_eq!(session.layer_cache.budget(), taken.bytes, "{total:?}");
            assert_eq!(session.footage.cache_budget(), Some(taken.bytes.min(FOOTAGE_CAP)), "{total:?}");
            assert_eq!(session.export_cache_budget(), taken.bytes, "{total:?}");
        }
    }

    /// Every total of a machine up to 16 GiB, a MiB at a time (none at all is unknown memory): at least 3 GB is
    /// kept back and never more than the engine's default, and where it is less, the budget is at most what the
    /// layer cache and the footage frames hold by their own limits, which the largest such budget reaches.
    #[test]
    fn a_machine_that_keeps_back_less_than_the_default_holds_no_more_than_the_caches_own_limits() {
        let own_limits = Session::default().layer_cache.budget() + effectcraft_media::DEFAULT_BUDGET;
        let mut prefs = Prefs::default();
        let mut most = 0;
        for total in (1..=16_u64 << 10).map(|mib| mib << 20) {
            let kept_back = kept_back_gb(TotalMemory::Machine(total), default_reserve_gb());
            assert!((3..=default_reserve_gb()).contains(&kept_back), "{kept_back} GB of {total} bytes");
            if kept_back < default_reserve_gb() {
                prefs.memory.ram_reserved_gb = kept_back;
                let budget = prefs.memory_budget(Some(SysMemory { total, available: total }), false).bytes;
                assert!(budget <= own_limits, "{budget} bytes of caches with {kept_back} GB of {total} bytes kept back");
                most = most.max(budget);
            }
        }
        assert_eq!(most, own_limits);
    }

    /// What is kept back at each edge of the rule for a machine, a byte to either side of it, and for an app's
    /// limit of any size.
    #[test]
    fn what_is_kept_back_turns_at_the_byte_past_each_gigabyte() {
        const HALF: u64 = 1 << 29;
        for (total, kept_back) in
            [(0, 3), (1, 3), (5 * HALF + 1, 3), (11 * HALF, 3), (11 * HALF + 1, 4), (15 * HALF, 5), (15 * HALF + 1, 6), (17 * HALF, 6), (u64::MAX, 6)]
        {
            assert_eq!(kept_back_gb(TotalMemory::Machine(total), 6), kept_back, "a machine of {total} bytes");
            assert_eq!(kept_back_gb(TotalMemory::AppLimit(total), 6), 1, "an app's limit of {total} bytes");
        }
    }

    /// The engine takes unknown memory for a desktop's, and gives its caches more than an iPhone lets an app hold.
    #[test]
    fn a_platform_that_states_no_memory_gives_the_caches_the_least_budget() {
        const LEAST: usize = 192 << 20;
        assert_eq!(Prefs::default().memory_budget(None, false).bytes, 5 << 30);
        for stated in [None, Some((TotalMemory::Machine(0), 0)), Some((TotalMemory::AppLimit(0), 0))] {
            let session = built_with(stated);
            let budget = session.memory_budget();
            assert_eq!((budget.installed, budget.bytes), (Some(1), LEAST), "{stated:?}: the engine is told a total, so it takes the memory for known");
            assert_eq!(session.layer_cache.budget(), LEAST, "{stated:?}");
            assert_eq!(session.footage.cache_budget(), Some(LEAST), "{stated:?}");
            assert_eq!(session.export_cache_budget(), LEAST, "{stated:?}");
            assert!(session.prefs.process_limits(session.sys_memory).is_some(), "{stated:?}: the caches give way as the app grows");
        }
    }

    /// Every command an app runs asks, so a session whose own share is the default itself, a larger machine's, is not
    /// put through a change of its settings by each.
    #[test]
    fn a_session_whose_own_share_is_the_default_goes_through_no_change() {
        let mut session = built_with(None);
        session.prefs.memory.ram_reserved_gb = default_reserve_gb();
        let before = session.prefs_revision;
        for (share, changes) in [(default_reserve_gb(), 0), (1, 1), (1, 1)] {
            keep_back_own_share(&mut session, share);
            assert_eq!((session.prefs.memory.ram_reserved_gb, session.prefs_revision - before), (share, changes));
        }
    }

    /// The memory `build` states is the platform's own total: the machine's to the byte, and on an iPhone,
    /// whose two figures are read again here, one of the app's limit.
    #[test]
    fn the_session_reads_the_platforms_own_total() {
        let session = build(Platform::current(), &folders(None), &HardwareChoice::default());
        let (budget, reserve) = (session.memory_budget(), session.prefs.memory.ram_reserved_gb);
        eprintln!("total_memory() = {:?}, the caches' budget {budget:?} with {reserve} GB kept back", total_memory());
        let total = total_memory().expect("every platform these tests run on states its total");
        assert_eq!(reserve, kept_back_gb(total, default_reserve_gb()));
        assert!(budget.installed.is_some_and(|stated| matches!(total, TotalMemory::AppLimit(_)) || stated == total.bytes()), "{budget:?}");
    }

    /// EffectCraft reads the process's memory up to four times a second while an engine works, and again as one starts.
    /// What the thread has read of the system meanwhile says which of its two ways that was: the one line, or the
    /// account of every mapping, megabytes of text in an app (AD29).
    #[cfg(target_os = "android")]
    #[test]
    fn the_processs_memory_is_read_from_one_line() {
        let read = || -> u64 {
            let counts = std::fs::read_to_string("/proc/thread-self/io").expect("the system counts what a thread reads");
            counts.lines().find_map(|line| line.strip_prefix("rchar: ")).expect("the count of bytes read").parse().expect("a number")
        };
        let before = read();
        let memory = effectcraft_engine::sysinfo::process_memory().expect("Android states the process's memory");
        let taken = read() - before;
        assert!(memory > 1 << 20, "{memory} bytes are no process's");
        assert!(taken < 4096, "the reading took {taken} bytes of the system's text");
    }

    /// An engine's settings are taken to stand only where no other engine's can have come after them. Each case is calls
    /// that begin and end, and the last of them whether its engine's have to be put there.
    #[test]
    fn an_engines_settings_stand_only_where_no_others_can_have_come_after_them() {
        enum Step {
            Begins(u64),
            Ends(u64),
            Starts,
        }
        use Step::{Begins, Ends, Starts};
        for (what, steps, to_put) in [
            ("the first call", vec![Begins(1)], true),
            ("a call after its own", vec![Begins(1), Ends(1), Begins(1)], false),
            ("a call after another's", vec![Begins(1), Ends(1), Begins(2), Ends(2), Begins(1)], true),
            ("a call after a session started", vec![Begins(1), Ends(1), Starts, Begins(1)], true),
            ("a call after one a session started in", vec![Begins(1), Starts, Ends(1), Begins(1)], true),
            ("a call inside another's that has put its own there first", vec![Begins(1), Begins(2), Ends(2), Begins(2)], true),
            ("a call after another's that went on past its last", vec![Begins(1), Begins(2), Ends(2), Ends(1), Begins(2)], true),
            ("a call after one that another's began in", vec![Begins(1), Begins(2), Ends(1), Ends(2), Begins(1)], true),
            ("the same for the other", vec![Begins(1), Begins(2), Ends(1), Ends(2), Begins(2)], true),
        ] {
            let mut standing = Standing { of: None, calls: 0 };
            let mut last = None;
            for step in steps {
                match step {
                    Begins(engine) => last = Some(standing.begins(engine)),
                    Ends(engine) => standing.ends(engine),
                    Starts => standing.of = None,
                }
            }
            assert_eq!(last, Some(to_put), "{what}");
        }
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

    /// The importer EffectCraft's command line imports through, its own host's, which reads a model's files
    /// straight off the disk: what a model whose files lie inside the roots imports as.
    pub(crate) fn hosts_importer() -> Arc<dyn Importer> {
        effectcraft_host::session().importer.expect("EffectCraft's host has an importer")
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
        own.importer = Some(hosts_importer());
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
            assert_eq!(Err(failed), hosts_importer().probe(&path), "{path}");
        }
    }

    /// A read [`Noted`] was asked: the file, the bound it was asked with (none for a read asked for
    /// whole) and how many bytes it handed out.
    type Read = (String, Option<u64>, usize);

    /// File services over the disk that note every read asked of them. A read is EffectCraft's native
    /// one, but for a file over a mebibyte that the read would take whole: a test's large files are
    /// sparse, and such a read would fill memory with zeros, so it is refused unread. A test may have
    /// a file written once a read of one file is answered ([`Noted::write_after`]).
    #[derive(Default)]
    struct Noted {
        reads: std::sync::Mutex<Vec<Read>>,
        /// The read that writes, the file it writes and what it writes there.
        writing: std::sync::Mutex<Option<(String, String, String)>>,
        /// The stamp every file answers with, in place of the disk's own, where a test sets one.
        stamp: Option<Option<(u64, u128)>>,
    }

    impl Noted {
        /// These services, but for the stamp they answer for every file: `stamp`, whatever the file holds.
        fn stamped(stamp: Option<(u64, u128)>) -> Arc<Self> {
            Arc::new(Noted { stamp: Some(stamp), ..Noted::default() })
        }

        /// A session whose file services are these.
        fn session(self: &Arc<Self>) -> Session {
            Session { services: self.clone(), ..Session::new() }
        }

        /// The reads asked of these services so far, in order.
        fn reads(&self) -> Vec<Read> {
            self.reads.lock().unwrap().clone()
        }

        /// Once the first read of `read` is answered, and before the reader has its answer, write
        /// `contents` at `file`: the file `read` itself, which changes it while it is read, or another.
        fn write_after(&self, read: &Path, file: &Path, contents: &str) {
            let [read, file] = [read, file].map(|path| path.to_string_lossy().into_owned());
            *self.writing.lock().unwrap() = Some((read, file, contents.to_string()));
        }

        /// The answer to a read of `path` asked with `bound`, which `read` makes, noted.
        fn answer(&self, path: &str, bound: Option<u64>, read: impl FnOnce() -> std::io::Result<Vec<u8>>) -> std::io::Result<Vec<u8>> {
            let large = std::fs::metadata(path).is_ok_and(|meta| meta.len() > 1 << 20 && bound.is_none_or(|max| meta.len() <= max));
            let answer = if large { Err(std::io::Error::other(format!("{path}: a large file is not read whole"))) } else { read() };
            if let Some((_, file, contents)) = self.writing.lock().unwrap().take_if(|(reading, ..)| reading.as_str() == path) {
                std::fs::write(file, contents).unwrap();
            }
            self.reads.lock().unwrap().push((path.to_string(), bound, answer.as_ref().map_or(0, Vec::len)));
            answer
        }
    }

    impl Services for Noted {
        fn read_file(&self, path: &str) -> std::io::Result<Vec<u8>> {
            self.answer(path, None, || effectcraft_engine::FsServices.read_file(path))
        }

        fn read_file_bounded(&self, path: &str, max: u64) -> std::io::Result<Vec<u8>> {
            self.answer(path, Some(max), || effectcraft_engine::FsServices.read_file_bounded(path, max))
        }

        fn write_file(&self, path: &str, _: &[u8]) -> std::io::Result<()> {
            Err(std::io::Error::other(format!("{path}: nothing is written")))
        }

        fn stamp(&self, path: &str) -> Option<(u64, u128)> {
            self.stamp.unwrap_or_else(|| effectcraft_engine::FsServices.stamp(path))
        }
    }

    /// Write at `model` an OBJ whose material library `card.mtl` names `count` textures, and write the
    /// library and each texture beside it, a texture's bytes of a length of its own and no image. Answers
    /// the files the model names in the order a load reads them: the library, then each texture.
    fn write_many(model: &Path, count: u8) -> Vec<std::path::PathBuf> {
        let folder = model.parent().unwrap();
        let (library, textures) = (folder.join("card.mtl"), (0..count).map(|at| format!("t{at}.png")).collect::<Vec<_>>());
        write_card(model, "card.mtl", &library, &textures.iter().map(String::as_str).collect::<Vec<_>>());
        let textures = textures.iter().zip(0..count).map(|(texture, at)| {
            let file = folder.join(texture);
            std::fs::write(&file, vec![at; 1024 * (usize::from(at) + 1)]).unwrap();
            file
        });
        std::iter::once(library).chain(textures).collect()
    }

    /// Every file a probe of a model reads, the model's own and each of the many it names, is read through
    /// the session's services, asked for bounded, and each file the model names is read once by each load:
    /// once by a probe without a note, as a footage check makes, or a model put in a movie's place, and twice
    /// by an import's or a reload's, whose second load is answered by reads of its own, not by the bytes the
    /// first was handed.
    #[test]
    fn every_file_of_a_model_is_read_through_the_services_bounded_once_by_each_load() {
        let dir = tempfile::tempdir().unwrap();
        let model = dir.path().join("card.obj");
        let named = write_many(&model, 8);
        let path = model.to_string_lossy();
        let read = |file: &Path| (file.to_string_lossy().into_owned(), Some(MODEL_READ_MAX_BYTES), std::fs::read(file).unwrap().len());
        let load: Vec<Read> = named.iter().map(|file| read(file)).collect();
        let probes: [(fn(&dyn Importer, &str) -> std::result::Result<(), String>, usize); 5] = [
            (|importer, path| importer.probe(path).map(drop), 1),
            (|importer, path| importer.probe_noting(path).map(drop), 2),
            (|importer, path| importer.probe_with_origin(path, true).map(drop), 1),
            (|importer, path| importer.probe_replacing(path, false, "before.mpg").map(drop), 1),
            (|importer, path| importer.probe_reload(path, false).map(drop), 2),
        ];
        for (probe, loads) in probes {
            let noted = Arc::new(Noted::default());
            probe(MediaImporter::over(&noted.session()).as_ref(), &path).expect("the model is probed");
            let reads: Vec<Read> = std::iter::once(read(&model)).chain(load.iter().cycle().take(load.len() * loads).cloned()).collect();
            assert_eq!(noted.reads(), reads, "{loads} loads");
        }
    }

    /// The reader of a model's files keeps none of the bytes it hands on: once each of the many files a
    /// model names has been handed on, whole, and is gone from the disk, the reader has no byte of any of
    /// them to answer with.
    #[test]
    fn the_reader_of_a_models_files_keeps_none_of_the_bytes_it_hands_on() {
        let dir = tempfile::tempdir().unwrap();
        let model = dir.path().join("card.obj");
        let named = write_many(&model, 16);
        let names: Vec<String> = named.iter().map(|file| file.file_name().unwrap().to_string_lossy().into_owned()).collect();
        let importer = MediaImporter { services: Arc::new(effectcraft_engine::FsServices), confinement: None };
        let path = model.to_string_lossy();
        let beside = importer.beside(&path);
        let handed: Vec<Option<Vec<u8>>> = names.iter().map(|name| beside.read(name)).collect();
        assert_eq!(handed, named.iter().map(|file| std::fs::read(file).ok()).collect::<Vec<_>>());
        for file in &named {
            std::fs::remove_file(file).unwrap();
        }
        let kept: usize = names.iter().filter_map(|name| beside.read(name)).map(|bytes| bytes.len()).sum();
        assert_eq!(kept, 0, "bytes the reader answers with once every file it read is gone");
    }

    /// A file of a model that changes once a probe has read it fails the probe, in words that name it,
    /// so no probe tells of two readings of one file: in an import, a file changed while it is read, and
    /// one changed after it was read, before the import's second load reads it again; in a footage
    /// check's one load, a file the model names twice, by two names, changed between the two reads.
    #[test]
    fn a_file_of_a_model_that_changes_once_read_fails_the_probe_by_name() {
        let dir = tempfile::tempdir().unwrap();
        let model = dir.path().join("card.obj");
        let named = write_many(&model, 2);
        let (library, first, second) = (&named[0], &named[1], &named[2]);
        let path = model.to_string_lossy();
        let failed = |file: &Path| Err(format!("I/O error: {} changed while being read; try again", file.display()));
        let written = std::fs::read_to_string(library).unwrap();
        for read in [library, first] {
            let noted = Arc::new(Noted::default());
            noted.write_after(read, library, &format!("{written}# changed\n"));
            assert_eq!(MediaImporter::over(&noted.session()).probe_noting(&path).map(|_| ()), failed(library), "written once {} is read", read.display());
            std::fs::write(library, &written).unwrap();
        }
        write_card(&model, "card.mtl", library, &["t0.png", "t1.png", "./t0.png"]);
        let noted = Arc::new(Noted::default());
        noted.write_after(second, first, "changed");
        assert_eq!(MediaImporter::over(&noted.session()).probe(&path).map(|_| ()), failed(first), "the texture under its second name");
    }

    /// Two readings of a file are one only when they hold the same bytes, whatever its stamp says: a file
    /// whose bytes change between an import's two loads fails the import naming it, where the stamp the
    /// services give the file is the same both times, and where they give none (`None` is no stamp, and
    /// two of it tell nothing). A file that does not change imports.
    #[test]
    fn a_file_of_a_model_is_the_same_file_in_both_loads_only_if_its_bytes_are() {
        let dir = tempfile::tempdir().unwrap();
        let model = dir.path().join("card.obj");
        let named = write_many(&model, 2);
        let (library, first) = (&named[0], &named[1]);
        let path = model.to_string_lossy();
        let (library_bytes, first_bytes) = (std::fs::read(library).unwrap(), std::fs::read(first).unwrap());
        for stamp in [Some((1, 1)), None] {
            let unchanged = MediaImporter::over(&Noted::stamped(stamp).session()).probe_noting(&path);
            assert!(unchanged.is_ok(), "a file that does not change, stamp {stamp:?}: {unchanged:?}");
            for (read, file) in [(library, library), (first, library), (first, first)] {
                let noted = Noted::stamped(stamp);
                noted.write_after(read, file, "# changed\n");
                let failed = Err(format!("I/O error: {} changed while being read; try again", file.display()));
                assert_eq!(
                    MediaImporter::over(&noted.session()).probe_noting(&path).map(|_| ()),
                    failed,
                    "stamp {stamp:?}, {} written once {} is read",
                    file.display(),
                    read.display()
                );
                std::fs::write(library, &library_bytes).unwrap();
                std::fs::write(first, &first_bytes).unwrap();
            }
        }
    }

    /// A confined session refuses a file of a model past the bound of its kind before reading a byte of
    /// it: the read reaches the session's services as the bounded read EffectCraft's native services
    /// weigh the opened file in before reading, never as a whole read the bound is weighed after. A
    /// buffer has the model loader's bound; a material library named as a PhotoCraft document, its
    /// extension in capitals, has the input limit EffectCraft's own reader of a model's files gives that
    /// kind. Each is a sparse file one byte past its bound, and each is a file the probe does not have.
    #[test]
    fn a_confined_session_refuses_a_file_of_a_model_past_its_bound_before_reading_it() {
        let dir = tempfile::tempdir().unwrap();
        let (gltf, buffer) = (dir.path().join("model.gltf"), dir.path().join("big.bin"));
        let (card, library) = (dir.path().join("card.obj"), dir.path().join("card.PCraft"));
        write_triangle(&gltf, "big.bin", &buffer);
        write_card(&card, "card.PCraft", &library, &["missing.png"]);
        for (file, bound) in [(&buffer, MODEL_READ_MAX_BYTES), (&library, PCRAFT_MAX_INPUT)] {
            std::fs::OpenOptions::new().write(true).open(file).unwrap().set_len(bound + 1).unwrap();
        }
        let noted = Arc::new(Noted::default());
        let mut backend = Backend::headless(noted.session());
        confine(&mut backend, Confinement::new(&[dir.path().to_path_buf()], &[]).unwrap());
        let mut import = |model: &Path| backend.exec("file.import", serde_json::json!({"paths": [model]})).unwrap();
        let (gltf_path, card_path) = (gltf.to_string_lossy(), card.to_string_lossy());
        let errors = serde_json::json!([format!("{gltf_path}: decode error: {gltf_path}: missing resource `big.bin`")]);
        assert_eq!(import(&gltf).get("errors"), Some(&errors));
        let warnings = serde_json::json!([format!("{card_path}: material library `card.PCraft` was not supplied")]);
        assert_eq!(import(&card).get("warnings"), Some(&warnings));
        let large = [buffer.to_string_lossy().into_owned(), library.to_string_lossy().into_owned()];
        let reads: Vec<Read> = noted.reads().into_iter().filter(|(file, ..)| large.contains(file)).collect();
        assert_eq!(reads, [(large[0].clone(), Some(MODEL_READ_MAX_BYTES), 0), (large[1].clone(), Some(PCRAFT_MAX_INPUT), 0)]);
    }

    /// A confined session's file service writes in the container alone, by each way it has to write: a new file,
    /// one over a file that is there, one a link inside the container leads to and, for a store, one whose
    /// folder it makes. A write into the bundle, which the session only reads, or outside both, by a link, a
    /// `..` or a relative path among them, is refused in the confinement's words and leaves nothing, not even a
    /// folder; and the bundle still reads.
    #[test]
    fn a_confined_sessions_file_service_writes_in_the_container_alone() {
        type Write = fn(&dyn Services, &str, &[u8]) -> std::io::Result<()>;
        let ways: [(&str, Write); 2] =
            [("write_file", |services, path, data| services.write_file(path, data)), ("store_file", |services, path, data| services.store_file(path, data))];
        for (way, write) in ways {
            let (_dir, [container, bundle, outside], confinement) = crate::imports::tests::roots();
            let there = [container.join("there.txt"), bundle.join("there.txt"), outside.join("there.txt")];
            for file in &there {
                std::fs::write(file, "as it was").unwrap();
            }
            std::fs::create_dir(container.join("kept")).unwrap();
            for (link, to) in [("within", container.join("kept")), ("without", outside.clone()), ("file", there[2].clone())] {
                std::os::unix::fs::symlink(to, container.join(link)).unwrap();
            }
            let mut backend = Backend::headless(Session::new());
            confine(&mut backend, confinement.clone());
            let services = backend.session().unwrap().services.clone();
            let mut lands = vec![(container.join("new.txt"), container.join("new.txt")), (there[0].clone(), there[0].clone())];
            lands.push((container.join("within/new.txt"), container.join("kept/new.txt")));
            if way == "store_file" {
                lands.push((container.join("made/for it/new.txt"), container.join("made/for it/new.txt")));
            }
            for (path, file) in lands {
                write(&*services, &path.to_string_lossy(), b"written").unwrap_or_else(|error| panic!("{way} {}: {error}", path.display()));
                assert_eq!(std::fs::read(&file).unwrap(), b"written", "{way} {}", path.display());
            }
            let elsewhere = [&bundle, &outside, &container.join("without"), &container.join("../outside")].map(|folder| folder.join("new.txt"));
            let made = [&bundle, &outside, &container.join("without")].map(|folder| folder.join("made/for it/new.txt"));
            let over = [there[1].clone(), there[2].clone(), container.join("file"), std::path::PathBuf::from("new.txt")];
            for path in elsewhere.iter().chain(&made).chain(&over) {
                let path = path.to_string_lossy();
                let refused = write(&*services, &path, b"written").err().map(|error| (error.kind(), error.to_string()));
                let words = confinement.check(&path, Access::Write).unwrap_err().to_string();
                assert_eq!(refused, Some((std::io::ErrorKind::PermissionDenied, words)), "{way} {path}");
            }
            for (folder, file) in [(&bundle, &there[1]), (&outside, &there[2])] {
                let found: Vec<std::path::PathBuf> = std::fs::read_dir(folder).unwrap().map(|entry| entry.unwrap().path()).collect();
                assert_eq!(found, std::slice::from_ref(file), "{way}: something was left in {}", folder.display());
                assert_eq!(std::fs::read(file).unwrap(), b"as it was", "{way} {}", file.display());
            }
            assert_eq!(services.read_file(&there[1].to_string_lossy()).unwrap(), b"as it was", "{way}: the bundle reads");
        }
    }

    /// A root of the confinement given in another spelling is the folder it points at: a root with a
    /// trailing slash, a link to it, and, where the disk does not tell cases apart, its folder's name
    /// spelt in another case are the container, so writes land in it and a folder outside it is still
    /// refused in the confinement's words. Where the disk does tell cases apart, a root spelt in
    /// another case names no folder and is not asked: it is no spelling of this one.
    #[test]
    fn a_root_of_the_confinement_spelt_another_way_is_the_folder_it_points_at() {
        let dir = tempfile::tempdir().unwrap();
        let (container, outside) = (dir.path().join("container"), dir.path().join("outside"));
        std::fs::create_dir_all(&container).unwrap();
        std::fs::create_dir_all(&outside).unwrap();
        std::fs::write(container.join("probe.txt"), b"as it was").unwrap();
        let case_blind = container.join("PROBE.TXT").try_exists().unwrap_or(false);
        let link = dir.path().join("link");
        std::os::unix::fs::symlink(&container, &link).unwrap();
        let mut roots: Vec<(&str, std::path::PathBuf)> =
            vec![("itself", container.clone()), ("a trailing slash", std::path::PathBuf::from(format!("{}/", container.display()))), ("a link to it", link)];
        if case_blind {
            roots.push(("another case", std::path::PathBuf::from(container.to_string_lossy().to_uppercase())));
        }
        for (way, root) in roots {
            let confinement = Confinement::new(std::slice::from_ref(&root), std::slice::from_ref(&root)).unwrap();
            let mut backend = Backend::headless(Session::new());
            confine(&mut backend, confinement.clone());
            let services = backend.session().unwrap().services.clone();
            let there = container.join("there.txt");
            services.write_file(&there.to_string_lossy(), b"written").unwrap_or_else(|error| panic!("a root given as {way}: {error}"));
            assert_eq!(std::fs::read(&there).unwrap(), b"written", "a root given as {way}");
            let elsewhere = outside.join("there.txt");
            let refused = services.write_file(&elsewhere.to_string_lossy(), b"written").err().map(|error| error.kind());
            assert_eq!(refused, Some(std::io::ErrorKind::PermissionDenied), "a root given as {way}: {elsewhere:?}");
        }
    }

    /// An import's note tells of the same reading of a model's files as the item it makes: a material
    /// library that is not there when the import first reads it, and is there just after, is left out
    /// of both, read once, so the import answers as EffectCraft's own importer answers the model with
    /// no library beside it.
    #[test]
    fn an_imports_note_tells_of_the_same_reading_of_a_models_files_as_its_item() {
        let dir = tempfile::tempdir().unwrap();
        let (model, library) = (dir.path().join("card.obj"), dir.path().join("card.mtl"));
        write_card(&model, "card.mtl", &library, &["missing.png"]);
        let written = std::fs::read_to_string(&library).unwrap();
        std::fs::remove_file(&library).unwrap();
        let noted = Arc::new(Noted::default());
        noted.write_after(&library, &library, &written);
        let path = model.to_string_lossy();
        let probed = MediaImporter::over(&noted.session()).probe_noting(&path);
        assert!(library.exists(), "the library appears once it is first read");
        assert_eq!(noted.reads().iter().filter(|(file, ..)| Path::new(file) == library).count(), 1, "{:?}", noted.reads());
        std::fs::remove_file(&library).unwrap();
        let note = format!("{path}: material library `card.mtl` was not supplied");
        assert_eq!(probed.as_ref().map(|(_, noted)| noted.clone()), Ok(Some(note)));
        assert_eq!(probed, hosts_importer().probe_noting(&path));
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
