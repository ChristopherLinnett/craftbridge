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
//! * **The record is not trusted.** It is a file on the disk, so whatever it says, a place answered lies
//!   below the root the app names now and resolves inside it ([`Moved::place`]).
//! * **It never fails a start.** A record the disk will not read or write, one too long, and one whose
//!   content is no record are left as they are, and the next start tries again.
//! * **It is bounded** by [`PLACES_KEPT`] and [`MAX_RECORD_BYTES`], so a start reads no more after a
//!   thousand updates than after the first few hundred. A start whose roots stand where the last one's did
//!   writes nothing.
//!
//! The record begins at the first start that keeps it: where the roots stood before that, nothing says.

use serde_json::{Map, Value};
use std::collections::HashSet;
use std::fs::File;
use std::io;
use std::path::{Path, PathBuf};

use crate::config_file::{bounded, publish, stage};
use crate::folders::{Folders, resolved};

/// The record's file name, in the app's config folder.
pub const FORMER_ROOTS_FILE: &str = "former-roots.json";

/// How many places the record keeps, the newest: five years of an update a week. A project last saved
/// before the oldest of them, and not since, names roots the record no longer holds, so its media are
/// left where it names them.
pub const PLACES_KEPT: usize = 256;

/// The most bytes a record holds, read whole at start: several times [`PLACES_KEPT`] places of a phone's
/// paths. One that would grow past it starts again from where the roots stand now.
pub const MAX_RECORD_BYTES: u64 = 1 << 20;

/// The key of the record's list: one object for each place the two roots stood at together, the latest
/// last, holding each root's spellings under the root's own name.
const PLACES: &str = "places";

/// The roots an app's container and bundle have had, each with the one in its place now.
#[derive(Debug, Clone, Default)]
pub struct FormerRoots {
    roots: Vec<Root>,
}

/// One of the app's two roots: where it is now, as the app names it and as the system resolves it, and
/// every other path it is recorded at.
#[derive(Debug, Clone)]
struct Root {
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
    /// Record where the container and the bundle of `folders` stand now, and answer every place they are
    /// recorded at: the call an app plugin makes at each start, once its folders are prepared. It never
    /// fails: a record that cannot be read answers no former root, and one that cannot be written still
    /// answers those it holds.
    #[must_use]
    pub fn remember(folders: &Folders) -> Self {
        let named = [("container", Some(&folders.container)), ("bundle", folders.bundle.as_ref())];
        let roots: Vec<(&str, &PathBuf, PathBuf)> = named.into_iter().filter_map(|(what, root)| Some((what, root?, resolved(what, root?).ok()?))).collect();
        let now = roots.iter().map(|(what, named, resolved)| ((*what).to_string(), Value::from(vec![named.to_str(), resolved.to_str()])));
        let now = Value::Object(now.collect::<Map<_, _>>());
        let Ok(mut places) = recorded(&folders.config) else { return Self::default() };
        if places.last() != Some(&now) {
            places.retain(|place| *place != now);
            places.push(now);
            places.drain(..places.len().saturating_sub(PLACES_KEPT));
            // The next start finds the roots unrecorded, and tries again.
            let _ = record(&folders.config, &places);
        }
        let root = |(what, named, resolved): (&str, &PathBuf, PathBuf)| {
            let spelt = places.iter().filter_map(|place| place.get(what)?.as_array()).flatten().filter_map(Value::as_str).map(PathBuf::from);
            // A relative path is no root of an app's, and nor is `/`, which every path lies below.
            let former = spelt.filter(|path| path.is_absolute() && path.parent().is_some() && path != named && *path != resolved).collect();
            Root { named: named.clone(), resolved, former }
        };
        Self { roots: roots.into_iter().map(root).collect() }
    }

    /// Each former root `file` lies below, the deepest first, so a bundle kept inside the container is
    /// followed to where the bundle is now before the container is.
    pub fn moves<'a>(&'a self, file: &'a Path) -> impl Iterator<Item = Moved<'a>> {
        file.ancestors().skip(1).flat_map(|at| self.roots.iter().filter_map(move |root| Some(Moved { from: root.former.get(at)?, root })))
    }
}

impl Moved<'_> {
    /// Where `file` is now when it moved with this root: at the same place below the root the app names
    /// now, whether or not a file is there. `None` for a path that is not below the former root, and for a
    /// place that, as the disk stands, a `..` or a link takes out of the root.
    #[must_use]
    pub fn place(&self, file: &Path) -> Option<PathBuf> {
        let place = self.root.named.join(file.strip_prefix(self.from).ok()?);
        resolved("moved file", &place).ok()?.starts_with(&self.root.resolved).then_some(place)
    }
}

/// The places the record in `config` holds, the latest last: none when there is no record yet.
fn recorded(config: &Path) -> io::Result<Vec<Value>> {
    let bytes = match File::open(config.join(FORMER_ROOTS_FILE)) {
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(Vec::new()),
        file => bounded(file?, MAX_RECORD_BYTES)?,
    };
    let unread = |why: &str| io::Error::new(io::ErrorKind::InvalidData, why);
    if too_long(&bytes) {
        return Err(unread("the record is too long"));
    }
    match serde_json::from_slice::<Value>(&bytes)?.get_mut(PLACES).map(Value::take) {
        Some(Value::Array(places)) => Ok(places),
        _ => Err(unread("it is no record")),
    }
}

/// Write `places` as the record in `config`, or the latest alone when all of them are too long for one.
fn record(config: &Path, places: &[Value]) -> io::Result<()> {
    let written = |places: &[Value]| serde_json::to_vec(&Map::from_iter([(PLACES.to_string(), Value::from(places))]));
    let mut bytes = written(places)?;
    if too_long(&bytes) {
        bytes = written(places.last().map(std::slice::from_ref).unwrap_or_default())?;
    }
    publish(stage(config, &bytes)?, &config.join(FORMER_ROOTS_FILE))
}

fn too_long(bytes: &[u8]) -> bool {
    u64::try_from(bytes.len()).map_or(true, |length| length > MAX_RECORD_BYTES)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use std::fs;
    use std::os::unix::fs::{MetadataExt, PermissionsExt, symlink};
    use tempfile::TempDir;

    type Test = Result<(), Box<dyn std::error::Error>>;

    /// An app's container and bundle under a scratch folder that deletes itself, moved as an update moves
    /// them: each renamed, with all it holds.
    struct App {
        root: TempDir,
        folders: Folders,
    }

    impl App {
        fn new() -> io::Result<Self> {
            let root = TempDir::new()?;
            let mut app = Self { folders: Folders::inside(root.path().join("container-0"), ""), root };
            app.folders.bundle = Some(app.root.path().join("bundle-0"));
            fs::create_dir_all(&app.folders.config)?;
            fs::create_dir_all(app.root.path().join("bundle-0"))?;
            Ok(app)
        }

        /// The app's folders once an update has given both roots the names ending in `to`.
        fn moved(&mut self, to: usize) -> io::Result<()> {
            let (container, bundle) = (self.root.path().join(format!("container-{to}")), self.root.path().join(format!("bundle-{to}")));
            fs::rename(&self.folders.container, &container)?;
            if let Some(old) = self.folders.bundle.replace(bundle.clone()) {
                fs::rename(old, &bundle)?;
            }
            self.folders = Folders { bundle: self.folders.bundle.take(), ..Folders::inside(container, "") };
            Ok(())
        }

        fn record(&self) -> PathBuf {
            self.folders.config.join(FORMER_ROOTS_FILE)
        }
    }

    /// Where `former` says `file` is now, by each former root it lies below.
    fn places(former: &FormerRoots, file: &Path) -> Vec<PathBuf> {
        former.moves(file).filter_map(|root| root.place(file)).collect()
    }

    /// A path below either root, as an earlier start named it or as the system resolved it, is answered
    /// its place below the root as it is named now; a sibling of the container, one whose name only begins
    /// as a former root's does, and the root itself are answered none.
    #[test]
    fn a_path_below_a_former_root_is_answered_its_place_now() -> Test {
        let mut app = App::new()?;
        let real = app.root.path().canonicalize()?;
        assert!(places(&FormerRoots::remember(&app.folders), &app.folders.container.join("a.png")).is_empty(), "nothing has moved yet");
        app.moved(1)?;
        app.moved(2)?;
        assert!(places(&FormerRoots::remember(&app.folders), &app.root.path().join("container-1/a.png")).is_empty(), "no start saw the first move");
        app.moved(3)?;
        let former = FormerRoots::remember(&app.folders);
        for (root, now) in [("container", "container-3"), ("bundle", "bundle-3")] {
            for from in ["0", "2"] {
                for spelt in [app.root.path(), &real] {
                    let file = spelt.join(format!("{root}-{from}/media/a.png"));
                    assert_eq!(places(&former, &file), [app.root.path().join(now).join("media/a.png")], "{}", file.display());
                }
            }
        }
        for other in ["container-9/media/a.png", "container-01/media/a.png", "container-0", "container-3/media/a.png"] {
            assert!(places(&former, &app.root.path().join(other)).is_empty(), "{other}");
        }
        Ok(())
    }

    /// A bundle kept inside the container is followed to where the bundle is now, before the container is.
    #[test]
    fn the_deepest_former_root_is_followed_first() -> Test {
        let mut app = App::new()?;
        app.folders.bundle = Some(app.folders.container.join("assets-1"));
        fs::create_dir(app.folders.container.join("assets-1"))?;
        let _ = FormerRoots::remember(&app.folders);
        let old = app.folders.container.join("assets-1/a.png");
        let moved = app.root.path().join("moved");
        fs::rename(&app.folders.container, &moved)?;
        fs::rename(moved.join("assets-1"), moved.join("assets-2"))?;
        app.folders = Folders { bundle: Some(moved.join("assets-2")), ..Folders::inside(moved.clone(), "") };
        assert_eq!(places(&FormerRoots::remember(&app.folders), &old), [moved.join("assets-2/a.png"), moved.join("assets-1/a.png")]);
        Ok(())
    }

    /// Whatever the record says, a place answered resolves inside the root the app names now: a path that
    /// steps out of the root, one a link takes out of it, and a record naming `/`, a relative path or no
    /// path at all, are answered nothing.
    #[test]
    fn no_record_answers_a_place_outside_the_root() -> Test {
        let app = App::new()?;
        let outside = app.root.path().join("outside");
        fs::create_dir(&outside)?;
        fs::write(outside.join("a.png"), b"not the app's")?;
        symlink(&outside, app.folders.container.join("link"))?;
        let altered = json!({ PLACES: [{"container": ["/", "relative", "", 7, "/altered"], "bundle": 7}, 7] });
        fs::write(app.record(), altered.to_string())?;
        let former = FormerRoots::remember(&app.folders);
        assert_eq!(places(&former, Path::new("/altered/a.png")), [app.folders.container.join("a.png")], "the record is read");
        for file in ["/altered/link/a.png", "/altered/../outside/a.png", "/altered/x/../../../outside/a.png", "/elsewhere/a.png", "relative/a.png"] {
            assert!(places(&former, Path::new(file)).is_empty(), "{file}");
        }
        Ok(())
    }

    /// The record keeps the newest places, each once, and a start whose roots stand where the last one's
    /// did leaves it as it is.
    #[test]
    fn the_record_is_bounded_and_written_only_when_a_root_moved() -> Test {
        let mut app = App::new()?;
        for update in 1..=PLACES_KEPT + 1 {
            let _ = FormerRoots::remember(&app.folders);
            app.moved(update)?;
        }
        let former = FormerRoots::remember(&app.folders);
        assert_eq!(recorded(&app.folders.config)?.len(), PLACES_KEPT);
        let known = |place: usize| !places(&former, &app.root.path().join(format!("container-{place}/a.png"))).is_empty();
        assert_eq!([0, 1, 2, PLACES_KEPT].map(known), [false, false, true, true], "the oldest places went first");
        // A write makes a new file and renames it over the old one.
        let file = fs::metadata(app.record())?.ino();
        let _ = FormerRoots::remember(&app.folders);
        assert_eq!(fs::metadata(app.record())?.ino(), file, "a start that found nothing moved wrote the record");
        app.moved(5)?;
        let former = FormerRoots::remember(&app.folders);
        assert!(!places(&former, &app.root.path().join("container-2/a.png")).is_empty(), "a place come back to is kept once, and costs no other");
        let long = json!({ PLACES: [{"container": ["/".repeat(usize::try_from(MAX_RECORD_BYTES)? - 40)]}] });
        fs::write(app.record(), long.to_string())?;
        let _ = FormerRoots::remember(&app.folders);
        assert_eq!(recorded(&app.folders.config)?.len(), 1, "one that would grow past its bound starts again");
        Ok(())
    }

    /// A record that cannot be read is left as it is and answers no former root, and one that cannot be
    /// written still answers those it holds; the next start tries again.
    #[test]
    fn a_record_the_start_cannot_read_or_write_is_left_as_it_was() -> Test {
        let mut app = App::new()?;
        let _ = FormerRoots::remember(&app.folders);
        let old = app.folders.container.join("a.png");
        let whole = fs::read(app.record())?;
        app.moved(1)?;
        let too_long = [whole.as_slice(), &vec![b' '; usize::try_from(MAX_RECORD_BYTES)?]].concat();
        for unread in [b"".as_slice(), b"{", b"[]", br#"{"places": {}}"#, &too_long] {
            fs::write(app.record(), unread)?;
            assert!(places(&FormerRoots::remember(&app.folders), &old).is_empty());
            assert!(fs::read(app.record())? == unread, "a record that was not read was written over");
        }
        fs::write(app.record(), &whole)?;
        fs::set_permissions(&app.folders.config, fs::Permissions::from_mode(0o555))?;
        // A process the mode does not bind, the super-user's, writes the record all the same.
        let bound = File::create(app.folders.config.join("probe")).is_err();
        let unwritten = FormerRoots::remember(&app.folders);
        fs::set_permissions(&app.folders.config, fs::Permissions::from_mode(0o755))?;
        assert_eq!(places(&unwritten, &old), [app.folders.container.join("a.png")]);
        assert!(!bound || fs::read(app.record())? == whole, "the record was written in a folder that takes no file");
        let _ = FormerRoots::remember(&app.folders);
        assert_eq!(recorded(&app.folders.config)?.len(), 2, "the next start recorded the move");
        Ok(())
    }
}
