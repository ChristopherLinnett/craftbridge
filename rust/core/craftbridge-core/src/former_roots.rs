//! The places an app's container and bundle have had, so a whole path an app plugin's project saved
//! before they moved is found at its place now.
//!
//! iOS gives both a new path when the app is updated, and Android documents the data path of an app moved
//! to adopted storage as one that may change. What a saved project names in them is all still there, below
//! a root that has another path. No path's shape tells which paths were the app's: every app's container
//! lies in one parent folder, so a rule that took a neighbour of the container for a former one would take
//! another app's for this one's. So each start records where the two roots stand, in
//! [`FORMER_ROOTS_FILE`] in the config folder, which moves with the container: each as the app named it and
//! as the system resolves it, since an app may name a folder through a link (`/var` is `/private/var` on
//! Apple's systems). Only a path below a recorded root is ever answered another place.
//!
//! **Who owns an entry.** Every start over one config folder shares the record: two engines of one app, or
//! an app and its extension. So an entry is one root's place alone and says whose it is, and a start follows
//! only the entries of its own:
//!
//! * a container's, by where the config folder lies below it, which moves with it;
//! * a bundle's, by its folder's name, which an update keeps (`Card.app`), so an app and its extension
//!   (`Share.appex`) each follow their own. An app that gives its bundle folder another name starts another
//!   history with it.
//!
//! **A name two folders have had at one time tells nothing.** A start that finds another folder of its
//! bundle's name standing, where the record has it or where the container took it, cannot say whether that is
//! another engine's bundle or its own app's old one, and once that folder is gone nothing ever will. A file
//! followed on a guess could be another engine's file at the same place, so the record keeps such a name with
//! no place at all, and while it does no start follows a bundle of it: its files are followed with the
//! container alone. The bounds below can cost the record that entry as any other. The name then begins a new
//! history, with none of the folders it had before. So engines that share a config folder and have a bundle each name the bundle folders apart, and an
//! app deletes its own old bundle folder before it starts an engine on the new one. One that did not gives
//! the folder a new name, and with it a new history.
//!
//! What no start can see is two engines of one name whose bundles never both stand when one of them starts:
//! each starts once the folder the record has for the other is gone. The record and the disk are then those of
//! one app that was updated, whose files are to be found, so an engine follows the other's former folder too.
//!
//! **Who may write it.** The start that holds [`LOCK_FILE`], a lock of the record's own, from before it
//! reads the record it changes until it has put the new one in its place, so no start loses another's
//! entry. The pending-export journal's lock would not do: a process holds that one for as long as it
//! exports, and a start then would record nothing. The holder also deletes what a killed write left, under a
//! name of the record's own that no other sweep reads.
//!
//! * **The record is not trusted.** It is a file on the disk, so whatever it says, a place answered lies
//!   below the root the app names now and resolves inside it ([`Moved::place`]).
//! * **It never fails a start, and never holds one up.** A record the disk will not read or write, one that
//!   is no plain file, one too long, one whose content is no record, and one whose lock another holder keeps
//!   longer than [`LOCK_WAIT`] are left as they are, and the next start tries again.
//! * **It is bounded** by [`PLACES_KEPT`] and [`MAX_RECORD_BYTES`], so a start reads no more after a
//!   thousand updates than after the first few hundred. A start whose roots stand where its last entries say
//!   writes nothing and takes no lock.
//!
//! The record begins at the first start that keeps it: where the roots stood before that, nothing says.

use serde_json::{Map, Value};
use std::collections::HashSet;
use std::os::unix::fs::MetadataExt;
use std::path::{Component, Path, PathBuf};
use std::time::Duration;
use std::{fs, io, iter};

use crate::config_file::{bounded, hold_within, open_plain, publish, stage, sweep};
use crate::folders::{Folders, resolved};

/// The record's file name, in the app's config folder.
pub const FORMER_ROOTS_FILE: &str = "former-roots.json";

/// The file, beside the record, whose exclusive lock a start holds while it changes the record. It is never
/// deleted, and holds nothing: the lock is the content.
const LOCK_FILE: &str = "former-roots.lock";

/// The longest a start waits for that lock. A holder reads and writes one small file, so a longer wait
/// means one that is stopped, and its start is not held up for it.
const LOCK_WAIT: Duration = Duration::from_millis(250);

/// What the temporary file of a write of the record starts with, which only the lock's holder makes or
/// sweeps.
const TEMP_PREFIX: &str = ".former-roots-";

/// How many places the record keeps, the newest: of an app with a bundle, whose update moves both roots,
/// 256 updates, five years of one a week. A project last saved before the oldest of them, and not since,
/// names roots the record no longer holds, so its media are left where it names them.
pub const PLACES_KEPT: usize = 512;

/// The most bytes a record holds, read whole at start: several times [`PLACES_KEPT`] places of a phone's
/// paths. One that would grow past it starts again with what that start adds to it.
pub const MAX_RECORD_BYTES: u64 = 1 << 20;

/// The longest path Android and Linux open, longer than any Apple's systems do, in bytes: a recorded path
/// past it names no folder.
const LONGEST_PATH: usize = 4096;

/// The key of the record's list of entries, the latest last.
const PLACES: &str = "places";
/// An entry's keys: which root it is, whose, and the root's spellings there, none for a bundle's name that
/// two folders have had at one time.
const ROOT: &str = "root";
const WHOSE: &str = "whose";
const AT: &str = "at";
/// The two roots an entry can be.
const CONTAINER: &str = "container";
const BUNDLE: &str = "bundle";

/// The roots an app's container and bundle have had, each with the one in its place now.
#[derive(Debug, Clone, Default)]
pub struct FormerRoots {
    roots: Vec<Root>,
    /// How many parts the longest former root has: no longer part of a file's path can be one.
    deepest: usize,
}

/// One of the app's two roots: which it is and whose, where it is now, as the app names it and as the
/// system resolves it, and every other path its own entries give it.
#[derive(Debug, Clone)]
struct Root {
    what: &'static str,
    whose: String,
    named: PathBuf,
    resolved: PathBuf,
    former: HashSet<PathBuf>,
}

/// One former root a path lies below, which says where the files below it are now.
#[derive(Debug, Clone, Copy)]
pub struct Moved<'a> {
    from: &'a Path,
    root: &'a Root,
}

impl FormerRoots {
    /// Record where the container and the bundle of `folders` stand now, and answer every place their own
    /// entries give them: the call an app plugin makes at each start, once its folders are prepared. It
    /// never fails: a record that cannot be read answers no former root, and one that cannot be written
    /// still answers those it holds.
    #[must_use]
    pub fn remember(folders: &Folders) -> Self {
        Self::remember_within(folders, LOCK_WAIT)
    }

    /// [`Self::remember`], waiting no longer than `most` for the record's lock.
    fn remember_within(folders: &Folders, most: Duration) -> Self {
        let roots = Root::of(folders);
        let Ok(places) = recorded(&folders.config) else { return Self::default() };
        let now = entered(places.clone(), &roots);
        // One that cannot be written is left to the next start, which finds the same to add.
        let now = if now == places { now } else { add(&folders.config, &roots, most).unwrap_or(now) };
        Self::of(roots, &now)
    }

    /// `roots`, each with every other place its own entries in `places` give it.
    fn of(mut roots: Vec<Root>, places: &[Value]) -> Self {
        for root in &mut roots {
            root.former = root.recorded_at(places).filter(|at| *at != root.named && *at != root.resolved).map(Path::to_path_buf).collect();
        }
        let deepest = roots.iter().flat_map(|root| &root.former).map(|former| former.components().count()).max().unwrap_or(0);
        Self { roots, deepest }
    }

    /// Each former root `file` lies below, the deepest first, so a file of a bundle kept inside the container
    /// is followed to where the bundle is now before it is to where the container is. A path of any number of
    /// parts is looked up by its first ones alone, as many as the longest former root has.
    pub fn moves<'a>(&'a self, file: &'a Path) -> impl Iterator<Item = Moved<'a>> {
        let below = file.components().count().saturating_sub(self.deepest).max(1);
        file.ancestors().skip(below).flat_map(|at| self.roots.iter().filter_map(move |root| Some(Moved { from: root.former.get(at)?, root })))
    }
}

impl Root {
    /// The roots of `folders`, each where it stands now, with nothing followed yet. One whose path is no
    /// text is left out: no project names a file below it.
    fn of(folders: &Folders) -> Vec<Self> {
        let root = |what, named: &PathBuf, whose: &dyn Fn(&Path) -> Option<PathBuf>| {
            let resolved = resolved(what, named).ok()?;
            let whose = whose(&resolved)?.into_os_string().into_string().ok()?;
            (named.to_str().is_some() && resolved.to_str().is_some()).then(|| Self { what, whose, named: named.clone(), resolved, former: HashSet::new() })
        };
        let config = |container: &Path| Some(resolved("config folder", &folders.config).ok()?.strip_prefix(container).ok()?.to_path_buf());
        let container = root(CONTAINER, &folders.container, &config);
        let bundle = folders.bundle.as_ref().and_then(|bundle| root(BUNDLE, bundle, &|_| bundle.file_name().map(PathBuf::from)));
        container.into_iter().chain(bundle).collect()
    }

    /// The root's own entry at the paths `at`.
    fn entry(&self, at: &[&Path]) -> Value {
        let at = Value::from(at.iter().map(|at| at.to_str()).collect::<Vec<_>>());
        let entry = [(ROOT, Value::from(self.what)), (WHOSE, Value::from(self.whose.as_str())), (AT, at)];
        Value::Object(entry.into_iter().map(|(key, value)| (key.to_string(), value)).collect::<Map<_, _>>())
    }

    /// The entry of where the root stands now.
    fn place(&self) -> Value {
        self.entry(&[&self.named, &self.resolved])
    }

    /// Whether `place` is an entry of this root's own.
    fn owns(&self, place: &Value) -> bool {
        let says = |key: &str| place.get(key).and_then(Value::as_str);
        says(ROOT) == Some(self.what) && says(WHOSE) == Some(self.whose.as_str())
    }

    /// Every path the root's own entries in `places` give it, the two spellings of each. A relative path is no
    /// root of an app's, nor is `/`, which every path lies below, nor one too long to name a folder.
    fn recorded_at<'a>(&self, places: &'a [Value]) -> impl Iterator<Item = &'a Path> {
        let spelt = places.iter().filter(|place| self.owns(place)).filter_map(|place| place.get(AT)?.as_array()).flat_map(|at| at.iter().take(2));
        let paths = spelt.filter_map(Value::as_str).filter(|path| path.len() <= LONGEST_PATH).map(Path::new);
        paths.filter(|path| path.is_absolute() && path.parent().is_some())
    }

    /// Whether this bundle's name tells nothing: `places` say so already, or they have a folder of the name
    /// that is another than this one and stands, there or where `container` took it.
    fn shares_its_name(&self, places: &[Value], container: &FormerRoots) -> bool {
        // One folder can have two real paths: Android has had `/data/user/0` as a link to `/data/data` and as a
        // mount of it. So a folder is told by what the disk keeps it as.
        let kept = |at: &Path| fs::metadata(at).ok().map(|folder| (folder.dev(), folder.ino()));
        let own = kept(&self.resolved);
        let another = |at: &Path| kept(at).is_some_and(|folder| Some(folder) != own);
        let taken = |at: &Path| container.moves(at).filter_map(|moved| moved.place(at)).any(|at| another(&at));
        places.contains(&self.entry(&[])) || self.recorded_at(places).any(|at| another(at) || taken(at))
    }
}

impl Moved<'_> {
    /// Where `file` is now when it moved with this root: at the same place below the root the app names
    /// now, whether or not a file is there. `None` for a path that is not below the former root, and for a
    /// place that, as the disk stands, a `..` or a link takes out of the root, a link to something that is
    /// not there among them, since what will be there is the link's to say.
    #[must_use]
    pub fn place(&self, file: &Path) -> Option<PathBuf> {
        let place = self.root.named.join(file.strip_prefix(self.from).ok()?);
        // A path the disk refuses, as one too long for it or one below a file, is no place for a file.
        if place.symlink_metadata().is_err_and(|error| error.kind() != io::ErrorKind::NotFound) {
            return None;
        }
        // The deepest name that stands on the way. A name stands only where each above it does, so halving the
        // way finds it in a few looks, where a look at each missing name takes the disk from the top again.
        let way: Vec<&Path> = place.ancestors().collect();
        let stands = way.get(way.partition_point(|at| at.symlink_metadata().is_err()))?;
        // A link that leads nowhere stands, and resolves to nothing. Below what stands, a `..` steps out of a
        // folder that is not there.
        let inside = stands.canonicalize().ok()?.starts_with(&self.root.resolved);
        let named = place.strip_prefix(stands).ok()?.components().all(|part| matches!(part, Component::Normal(_)));
        (inside && named).then_some(place)
    }
}

/// The entries the record in `config` holds, the latest last: none when there is no record yet.
fn recorded(config: &Path) -> io::Result<Vec<Value>> {
    let bytes = match open_plain(&config.join(FORMER_ROOTS_FILE)) {
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(Vec::new()),
        file => bounded(file?, MAX_RECORD_BYTES)?,
    };
    let unread = |why: &str| io::Error::new(io::ErrorKind::InvalidData, why);
    if too_long(&bytes) {
        return Err(unread("the record is too long"));
    }
    match serde_json::from_slice::<Value>(&bytes)?.get_mut(PLACES).map(Value::take) {
        Some(Value::Array(places)) => Ok(newest(places, PLACES_KEPT)),
        _ => Err(unread("it is no record")),
    }
}

/// The newest of `places`, `most` of them.
fn newest(mut places: Vec<Value>, most: usize) -> Vec<Value> {
    places.drain(..places.len().saturating_sub(most));
    places
}

/// What `places` are once a start that finds its app at `roots` has added to them: where each root stands
/// now, or, for a bundle whose name tells nothing ([`Root::shares_its_name`]), the name alone in place of
/// every folder that had it. They stay as they are when the latest entry of each root says so already,
/// whatever came after it.
fn entered(mut places: Vec<Value>, roots: &[Root]) -> Vec<Value> {
    let container = FormerRoots::of(roots.iter().filter(|root| root.what == CONTAINER).cloned().collect(), &places);
    let shared = |root: &Root| root.what == BUNDLE && root.shares_its_name(&places, &container);
    let now: Vec<_> = roots.iter().map(|root| if shared(root) { root.entry(&[]) } else { root.place() }).collect();
    if iter::zip(roots, &now).all(|(root, now)| places.iter().rfind(|place| root.owns(place)) == Some(now)) {
        return places;
    }
    for (root, now) in iter::zip(roots, now) {
        let shared = now == root.entry(&[]);
        places.retain(|place| *place != now && !(shared && root.owns(place)));
        places.push(now);
    }
    newest(places, PLACES_KEPT)
}

/// Add where `roots` stand now to the record in `config`, and answer the entries it then holds. The record
/// is read again under its lock, waited for no longer than `most`, since another start may have changed it
/// since it was last read.
fn add(config: &Path, roots: &[Root], most: Duration) -> io::Result<Vec<Value>> {
    let _held = hold_within(&config.join(LOCK_FILE), most)?;
    // What would not go is left to the next holder.
    let _left = sweep(config, TEMP_PREFIX);
    let mut places = entered(recorded(config)?, roots);
    let written = |places: &[Value]| serde_json::to_vec(&Map::from_iter([(PLACES.to_string(), Value::from(places))]));
    let mut bytes = written(&places)?;
    if too_long(&bytes) {
        // The latest are the ones of these roots, one each.
        places = newest(places, roots.len());
        bytes = written(&places)?;
    }
    publish(stage(config, TEMP_PREFIX, &bytes)?, &config.join(FORMER_ROOTS_FILE))?;
    Ok(places)
}

fn too_long(bytes: &[u8]) -> bool {
    u64::try_from(bytes.len()).map_or(true, |length| length > MAX_RECORD_BYTES)
}

#[cfg(test)]
mod histories;

#[cfg(test)]
mod tests {
    use super::*;
    use crate::journal::Journal;
    use crate::journal::tests::{make_fifo, skipped_if_refused};
    use crate::testing::DEADLINE;
    use serde_json::json;
    use std::fs::File;
    use std::os::unix::fs::{PermissionsExt, symlink};
    use std::sync::mpsc;
    use std::thread;
    use tempfile::TempDir;

    type Test = Result<(), Box<dyn std::error::Error>>;

    /// An app's container and bundle in one folder of a scratch folder that deletes itself, moved as an
    /// update moves them: each keeps its name and takes another folder, with all it holds.
    struct App {
        root: TempDir,
        at: usize,
        folders: Folders,
    }

    impl App {
        fn new() -> io::Result<Self> {
            let root = TempDir::new()?;
            let folders = Self::folders(root.path(), 0);
            fs::create_dir_all(&folders.config)?;
            fs::create_dir_all(root.path().join("0/Card.app"))?;
            Ok(Self { root, at: 0, folders })
        }

        fn folders(root: &Path, at: usize) -> Folders {
            let at = root.join(at.to_string());
            Folders { bundle: Some(at.join("Card.app")), ..Folders::inside(at.join("Data"), "") }
        }

        /// An update that puts both roots in the folder named `to`.
        fn moved(&mut self, to: usize) -> io::Result<()> {
            fs::rename(self.root.path().join(self.at.to_string()), self.root.path().join(to.to_string()))?;
            self.at = to;
            self.folders = Self::folders(self.root.path(), to);
            Ok(())
        }

        fn start(&self) -> FormerRoots {
            FormerRoots::remember(&self.folders)
        }

        /// The folders of another engine over the same config folder, with a bundle of its own at `bundle`.
        fn beside(&self, bundle: &str) -> io::Result<Folders> {
            let bundle = self.root.path().join(bundle);
            fs::create_dir_all(&bundle)?;
            Ok(Folders { bundle: Some(bundle), ..self.folders.clone() })
        }

        fn path(&self, below: &str) -> PathBuf {
            self.root.path().join(below)
        }

        fn record(&self) -> PathBuf {
            self.folders.config.join(FORMER_ROOTS_FILE)
        }

        /// The record's entries, however they came there.
        fn places(&self) -> io::Result<Vec<Value>> {
            recorded(&self.folders.config)
        }
    }

    /// What `run` answers, run apart so one that never does, or takes too long, fails its test with a
    /// message instead of hanging it.
    fn in_time<T: Send + 'static>(run: impl FnOnce() -> T + Send + 'static) -> Option<T> {
        let (done, answered) = mpsc::channel();
        thread::spawn(move || done.send(run()));
        answered.recv_timeout(DEADLINE).ok()
    }

    /// Where `former` says `file` is now, by each former root it lies below.
    pub(super) fn places(former: &FormerRoots, file: &Path) -> Vec<PathBuf> {
        former.moves(file).filter_map(|root| root.place(file)).collect()
    }

    /// A path below either root, as an earlier start named it or as the system resolved it, is answered
    /// its place below the root as it is named now; a sibling of the container, one whose name only begins
    /// as a former root's does, and the root itself are answered none.
    #[test]
    fn a_path_below_a_former_root_is_answered_its_place_now() -> Test {
        let mut app = App::new()?;
        let real = app.root.path().canonicalize()?;
        assert!(places(&app.start(), &app.path("0/Data/a.png")).is_empty(), "nothing has moved yet");
        app.moved(1)?;
        app.moved(2)?;
        assert!(places(&app.start(), &app.path("1/Data/a.png")).is_empty(), "no start saw the first move");
        app.moved(3)?;
        let former = app.start();
        for root in ["Data", "Card.app"] {
            for from in ["0", "2"] {
                for spelt in [app.root.path(), &real] {
                    let file = spelt.join(from).join(root).join("media/a.png");
                    assert_eq!(places(&former, &file), [app.path("3").join(root).join("media/a.png")], "{}", file.display());
                }
            }
        }
        for other in ["9/Data/media/a.png", "0/Data-2/media/a.png", "0/Data", "3/Data/media/a.png"] {
            assert!(places(&former, &app.path(other)).is_empty(), "{other}");
        }
        Ok(())
    }

    /// Two engines over one config folder, an app's and its extension's, each follow their own bundle and
    /// the container they share: while both bundles stand, and once an update has moved both.
    #[test]
    fn each_bundle_over_one_config_folder_follows_its_own() -> Test {
        let mut app = App::new()?;
        let extension = "Card.app/PlugIns/Share.appex";
        let share = |app: &App| app.beside(&format!("{}/{extension}", app.at));
        let _ = app.start();
        let theirs = FormerRoots::remember(&share(&app)?);
        assert!(places(&theirs, &app.path("0/Card.app/a.png")).is_empty(), "the app's own bundle still stands");
        assert!(places(&app.start(), &app.path(&format!("0/{extension}/a.png"))).is_empty(), "so does the extension's");
        app.moved(1)?;
        let (ours, theirs) = (app.start(), FormerRoots::remember(&share(&app)?));
        let (bundle, shared) = (app.path("0/Card.app/a.png"), app.path("0/Data/a.png"));
        let inner = app.path("0").join(extension).join("a.png");
        assert_eq!(places(&ours, &bundle), [app.path("1/Card.app/a.png")]);
        assert_eq!(places(&ours, &inner), [app.path("1").join(extension).join("a.png")], "below the app's bundle, where it lies now");
        assert_eq!(places(&theirs, &inner), [app.path("1").join(extension).join("a.png")]);
        assert!(places(&theirs, &bundle).is_empty(), "the app's bundle was never the extension's");
        for former in [&ours, &theirs] {
            assert_eq!(places(former, &shared), [app.path("1/Data/a.png")]);
        }
        Ok(())
    }

    /// Two containers over one config folder, one inside the other, each follow their own: where the config
    /// folder lies below each tells them apart.
    #[test]
    fn each_container_over_one_config_folder_follows_its_own() -> Test {
        let mut app = App::new()?;
        let both = |app: &App| {
            let inner = Folders { bundle: None, ..Folders::inside(app.folders.container.join("inner"), "") };
            (Folders { config: inner.config.clone(), bundle: None, ..app.folders.clone() }, inner)
        };
        fs::create_dir_all(both(&app).1.config)?;
        let _ = (FormerRoots::remember(&both(&app).0), FormerRoots::remember(&both(&app).1));
        app.moved(1)?;
        let (outer, inner) = both(&app);
        let (outer, inner) = (FormerRoots::remember(&outer), FormerRoots::remember(&inner));
        let file = app.path("0/Data/inner/a.png");
        assert_eq!(places(&outer, &file), [app.path("1/Data/inner/a.png")]);
        assert_eq!(places(&inner, &file), [app.path("1/Data/inner/a.png")]);
        assert!(places(&inner, &app.path("0/Data/a.png")).is_empty(), "the outer container was never the inner's");
        Ok(())
    }

    /// A name two bundle folders have had at one time is followed for neither, whichever of them goes, nor by
    /// a start that cannot record it: the record keeps the name alone, which each start then finds there, also
    /// once the container has moved, and a folder of a new name begins a history of its own.
    #[test]
    fn a_name_two_bundles_had_at_one_time_is_followed_no_more() -> Test {
        let mut app = App::new()?;
        let _ = app.start();
        let other = app.beside("elsewhere/Card.app")?;
        let file = app.path("0/Card.app/a.png");
        let held = hold_within(&app.folders.config.join(LOCK_FILE), Duration::ZERO)?;
        for held in [Some(held), None] {
            assert!(places(&FormerRoots::remember_within(&other, Duration::ZERO), &file).is_empty(), "the first bundle still stands, recorded or not");
            drop(held);
        }
        let bundles = |app: &App| app.places().map(|places| places.into_iter().filter(|place| place.get(ROOT) == Some(&json!(BUNDLE))).collect::<Vec<_>>());
        assert_eq!(bundles(&app)?, [json!({ROOT: BUNDLE, WHOSE: "Card.app", AT: []})]);
        let _ = FormerRoots::remember(&app.beside("other/Other.app")?);
        let written = fs::metadata(app.record())?.ino();
        fs::remove_dir(app.path("0/Card.app"))?;
        for folders in [&other, &app.beside("updated/Card.app")?] {
            for file in [&file, &app.path("elsewhere/Card.app/a.png")] {
                assert!(places(&FormerRoots::remember(folders), file).is_empty(), "nothing tells whose it was");
            }
        }
        assert_eq!(fs::metadata(app.record())?.ino(), written, "a start that finds the name recorded wrote the record, for another engine's entry after it");
        app.moved(1)?;
        let _ = FormerRoots::remember(&app.beside("elsewhere/Card.app")?);
        assert_eq!(app.places()?.len(), 4, "the container's move is recorded, and no place of the bundle's");
        fs::remove_dir(app.path("elsewhere/Card.app"))?;
        assert!(
            places(&FormerRoots::remember(&app.beside("updated/Card.app")?), &app.path("elsewhere/Card.app/a.png")).is_empty(),
            "a later move told whose it was"
        );
        let _ = FormerRoots::remember(&app.beside("v1/Named.app")?);
        fs::remove_dir(app.path("v1/Named.app"))?;
        let former = FormerRoots::remember(&app.beside("v2/Named.app")?);
        assert_eq!(places(&former, &app.path("v1/Named.app/a.png")), [app.path("v2/Named.app/a.png")]);
        // The name's entry goes with the oldest, once as many places as the record keeps have come after it.
        let others = (0..PLACES_KEPT).map(|other| json!({ROOT: BUNDLE, WHOSE: format!("{other}.app"), AT: ["/other"]}));
        let crowded = bundles(&app)?.into_iter().chain(others).collect::<Vec<_>>();
        fs::write(app.record(), json!({ PLACES: crowded }).to_string())?;
        let former = FormerRoots::remember(&app.beside("v3/Card.app")?);
        for file in [&file, &app.path("elsewhere/Card.app/a.png"), &app.path("updated/Card.app/a.png")] {
            assert!(places(&former, file).is_empty(), "a history begun again has a folder of the one before");
        }
        fs::remove_dir(app.path("v3/Card.app"))?;
        let former = FormerRoots::remember(&app.beside("v4/Card.app")?);
        assert_eq!(places(&former, &app.path("v3/Card.app/a.png")), [app.path("v4/Card.app/a.png")]);
        Ok(())
    }

    /// A bundle that stands where the last start found it, or where its container took it since, is no second
    /// folder of its name, so its next update is followed.
    #[test]
    fn a_bundle_whose_container_moved_is_followed_as_before() -> Test {
        let mut app = App::new()?;
        for (to, first, second, updated) in
            [(1, "v1/Named.app", "v1/Named.app", "v2/Named.app"), (2, "1/Data/v1/Held.app", "2/Data/v1/Held.app", "2/Data/v2/Held.app")]
        {
            let _ = FormerRoots::remember(&app.beside(first)?);
            app.moved(to)?;
            let _ = FormerRoots::remember(&app.beside(second)?);
            fs::remove_dir(app.path(second))?;
            let former = FormerRoots::remember(&app.beside(updated)?);
            assert_eq!(places(&former, &app.path(first).join("a.png")).first(), Some(&app.path(updated).join("a.png")), "{first}");
        }
        Ok(())
    }

    /// A bundle folder with two real paths is one folder, and no second one of its name, so its next update is
    /// followed from either. A Mac has a second real path for each folder of its data volume.
    #[cfg(target_os = "macos")]
    #[test]
    fn a_bundle_with_two_real_paths_is_one_folder() -> Test {
        let app = App::new()?;
        let first = app.path("0/Card.app").canonicalize()?;
        let second = Path::new("/System/Volumes/Data").join(first.strip_prefix("/")?);
        assert_eq!(second.canonicalize()?, second, "the second path is a real one");
        for bundle in [&first, &second] {
            let _ = FormerRoots::remember(&Folders { bundle: Some(bundle.clone()), ..app.folders.clone() });
        }
        fs::remove_dir(&first)?;
        let former = FormerRoots::remember(&app.beside("1/Card.app")?);
        for bundle in [first, second] {
            assert_eq!(places(&former, &bundle.join("a.png")), [app.path("1/Card.app/a.png")], "{}", bundle.display());
        }
        Ok(())
    }

    /// Whatever the record says, a place answered resolves inside the root the app names now: a path that
    /// steps out of the root, one a link takes out of it, whether or not the link's target is there, one
    /// below a file, one too long for the disk, and a record naming `/`, a relative path, one too long for a
    /// folder, one of the other root, one more than the two an entry has or no path at all, are answered nothing.
    #[test]
    fn no_record_answers_a_place_outside_the_root() -> Test {
        let app = App::new()?;
        fs::create_dir(app.path("outside"))?;
        fs::write(app.path("outside/a.png"), b"not the app's")?;
        symlink(app.path("outside"), app.folders.container.join("link"))?;
        symlink(app.path("absent"), app.folders.container.join("dangling"))?;
        fs::write(app.folders.container.join("plain"), b"a file")?;
        let long = format!("/{}", "n/".repeat(LONGEST_PATH));
        let entry = |at: Value| json!({ROOT: CONTAINER, WHOSE: "config", AT: at});
        let altered = json!({ PLACES: [entry(json!(["/", "relative"])), entry(json!(["", 7])), entry(json!(["/altered", "/altered/deep", "/third"])), entry(json!([long])), entry(json!(7)), {ROOT: BUNDLE, WHOSE: "config", AT: ["/bundled"]}, {ROOT: 7}, 7] });
        fs::write(app.record(), altered.to_string())?;
        let former = app.start();
        assert_eq!(places(&former, Path::new("/altered/not/there/a.png")), [app.folders.container.join("not/there/a.png")], "the record is read");
        let deep = ["a.png", "deep/a.png"].map(|below| app.folders.container.join(below));
        assert_eq!(places(&former, Path::new("/altered/deep/a.png")), deep, "the deepest former root is followed first");
        for file in [
            "/altered/link/a.png",
            "/altered/dangling",
            "/altered/dangling/a.png",
            "/altered/plain/a.png",
            &format!("/altered{long}/a.png"),
            "/altered/../outside/a.png",
            "/altered/x/../../../outside/a.png",
            "/elsewhere/a.png",
            "/bundled/a.png",
            "/third/a.png",
            "relative/a.png",
            &format!("{long}/a.png"),
        ] {
            assert!(places(&former, Path::new(file)).is_empty(), "{:.60}", file);
        }
        Ok(())
    }

    /// The record keeps the newest places, each once, and a start whose roots stand where its last entries
    /// say leaves it as it is, though another engine's came after them.
    #[test]
    fn the_record_is_bounded_and_written_only_when_a_root_moved() -> Test {
        let mut app = App::new()?;
        let updates = PLACES_KEPT / 2;
        for update in 1..=updates + 1 {
            let _ = app.start();
            app.moved(update)?;
        }
        let former = app.start();
        assert_eq!(app.places()?.len(), PLACES_KEPT);
        let known = |former: &FormerRoots, place: usize| !places(former, &app.root.path().join(format!("{place}/Data/a.png"))).is_empty();
        assert_eq!([0, 1, 2, updates].map(|place| known(&former, place)), [false, false, true, true], "the oldest places went first");
        let _ = FormerRoots::remember(&app.beside("other/Other.app")?);
        // A write makes a new file and renames it over the old one.
        let file = fs::metadata(app.record())?.ino();
        let _ = app.start();
        assert_eq!(fs::metadata(app.record())?.ino(), file, "a start that found nothing moved wrote the record");
        app.moved(5)?;
        let former = app.start();
        assert!(!places(&former, &app.path("3/Data/a.png")).is_empty(), "a place come back to is kept once, and costs no other");
        let shared = json!({ROOT: BUNDLE, WHOSE: "Card.app", AT: []});
        let long = json!({ PLACES: [{ROOT: "/".repeat(usize::try_from(MAX_RECORD_BYTES)? - 100)}, shared] });
        fs::write(app.record(), long.to_string())?;
        let _ = app.start();
        let kept = app.places()?;
        assert_eq!((kept.len(), kept.last()), (2, Some(&shared)), "one that would grow past its bound starts again, and still says which name tells nothing");
        for (others, read) in [(PLACES_KEPT - 1, true), (PLACES_KEPT, false)] {
            let oldest = json!({ROOT: CONTAINER, WHOSE: "config", AT: ["/altered"]});
            let all = iter::once(oldest).chain(kept.iter().cloned().cycle().take(others)).collect::<Vec<_>>();
            fs::write(app.record(), json!({ PLACES: all }).to_string())?;
            assert_eq!(!places(&app.start(), Path::new("/altered/a.png")).is_empty(), read, "no more of a record is read than it keeps");
        }
        Ok(())
    }

    /// A record that cannot be read is left as it is and answers no former root, and one that cannot be
    /// written still answers those it holds; the next start tries again.
    #[test]
    fn a_record_the_start_cannot_read_or_write_is_left_as_it_was() -> Test {
        let mut app = App::new()?;
        let _ = app.start();
        let old = app.path("0/Data/a.png");
        let whole = fs::read(app.record())?;
        app.moved(1)?;
        let too_long = [whole.as_slice(), &vec![b' '; usize::try_from(MAX_RECORD_BYTES)?]].concat();
        for unread in [b"".as_slice(), b"{", b"[]", br#"{"places": {}}"#, &too_long] {
            fs::write(app.record(), unread)?;
            assert!(places(&app.start(), &old).is_empty());
            assert!(fs::read(app.record())? == unread, "a record that was not read was written over");
        }
        fs::write(app.record(), &whole)?;
        fs::set_permissions(&app.folders.config, fs::Permissions::from_mode(0o555))?;
        // A process the mode does not bind, the super-user's, writes the record all the same.
        let bound = File::create(app.folders.config.join("probe")).is_err();
        let unwritten = app.start();
        fs::set_permissions(&app.folders.config, fs::Permissions::from_mode(0o755))?;
        assert_eq!(places(&unwritten, &old), [app.path("1/Data/a.png")]);
        assert!(!bound || fs::read(app.record())? == whole, "the record was written in a folder that takes no file");
        let _ = app.start();
        assert_eq!(app.places()?.len(), 4, "the next start recorded the move");
        Ok(())
    }

    /// Starts at once over one config folder, each with a bundle of its own, lose none of one another's
    /// places.
    #[test]
    fn starts_at_once_record_every_place() -> Test {
        let app = App::new()?;
        let starts = (0..8).map(|n| app.beside(&format!("{n}.app"))).collect::<io::Result<Vec<_>>>()?;
        thread::scope(|scope| starts.iter().for_each(|folders| drop(scope.spawn(|| FormerRoots::remember_within(folders, DEADLINE)))));
        let bundles = app.places()?.iter().filter(|place| place.get(ROOT) == Some(&json!(BUNDLE))).count();
        assert_eq!(bundles, starts.len(), "a start wrote over another's place");
        Ok(())
    }

    /// While another holder keeps the record's lock a start goes on without it: it follows what the record
    /// holds, leaves the record and what the holder has staged, and the next start records the move. The
    /// journal's step of a start, which sweeps the same folder, leaves what the holder has staged too. What
    /// a killed write left goes with the next write.
    #[test]
    fn the_holder_of_the_lock_alone_changes_the_record() -> Test {
        let mut app = App::new()?;
        let _ = app.start();
        app.moved(1)?;
        let whole = fs::read(app.record())?;
        let holder = hold_within(&app.folders.config.join(LOCK_FILE), Duration::ZERO)?;
        let staged = stage(&app.folders.config, TEMP_PREFIX, &whole)?;
        let folders = app.folders.clone();
        let former = in_time(move || FormerRoots::remember(&folders)).ok_or("the start waits for the lock without end")?;
        assert_eq!(places(&former, &app.path("0/Data/a.png")), [app.path("1/Data/a.png")]);
        let _ = Journal::new(&app.folders, &app.folders.prepare()?)?.recover();
        assert_eq!(fs::read(app.record())?, whole, "a start changed the record under its holder");
        assert!(staged.path().exists(), "a start took what the holder has staged");
        let (_, killed) = staged.keep()?;
        drop(holder);
        let _ = app.start();
        assert_eq!(app.places()?.len(), 4, "the next start recorded the move");
        assert!(!killed.exists(), "what a killed write left stays");
        Ok(())
    }

    /// A pipe at the record's name, or at its lock's, holds no start up: neither is a plain file.
    #[test]
    fn a_pipe_at_the_record_or_its_lock_holds_no_start_up() -> Test {
        for name in [FORMER_ROOTS_FILE, LOCK_FILE] {
            let app = App::new()?;
            if skipped_if_refused(make_fifo(&app.folders.config.join(name)))?.is_none() {
                return Ok(());
            }
            let folders = app.folders.clone();
            assert!(in_time(move || FormerRoots::remember(&folders)).is_some(), "the start waits on a pipe at {name}");
        }
        Ok(())
    }

    /// A path of any number of parts costs a look at its first ones alone, as many as the longest former
    /// root has.
    #[test]
    fn a_deep_path_is_looked_up_by_its_first_parts_alone() -> Test {
        let mut app = App::new()?;
        let _ = app.start();
        app.moved(1)?;
        let former = app.start();
        let deep = app.path("0/Data").join("d/".repeat(100_000)).join("a.png");
        assert_eq!(in_time(move || former.moves(&deep).count()), Some(1), "the root it lies below is found, and found at once");
        Ok(())
    }

    /// A place costs a few looks at the disk however many of its folders are missing, so a long sequence
    /// whose deep folders are gone holds no opening up.
    #[test]
    fn a_place_below_many_missing_folders_is_answered_at_once() -> Test {
        let mut app = App::new()?;
        let _ = app.start();
        app.moved(1)?;
        let former = app.start();
        let old = app.path("0/Data");
        // As many as a path of Apple's systems, the shortest of them, has room for.
        let missing = "d/".repeat(900_usize.saturating_sub(old.as_os_str().len()) / 2);
        let file = old.join(&missing).join("a.png");
        let answered = in_time(move || (0..5000).filter(|_| !places(&former, &file).is_empty()).count());
        assert_eq!(answered, Some(5000), "each place is answered, and all of them at once");
        Ok(())
    }
}
