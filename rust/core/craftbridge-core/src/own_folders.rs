//! The folders an export has for itself while it runs ([`crate::export::own_folders`]): what they are
//! called, where each lies, how one is made and removed on the disk, and how a file finished in one takes
//! its output's place ([`Place`]). The journal lists them and says when each goes ([`crate::journal`]).
//!
//! [`remove`] is the core's one removal of a folder with all it holds, so whatever its caller looked at, it
//! asks for itself that the folder has a name an export draws and lies below the root it is given, and it
//! reaches the folder, and everything in it, by one name at a time from the folder above, which it holds
//! open. No name on that way is followed as a link, so nothing put in a folder's place meanwhile leads it
//! anywhere else.

use crate::Result;
use crate::error::CraftError;
use crate::folders::Confined;
use crate::journal::{Listing, Move, Refusal, Settled, Stamp};
use rustix::fd::{AsFd, OwnedFd};
use rustix::fs::{Access, AtFlags, CWD, Dir, Mode, OFlags, accessat, mkdirat, openat, unlinkat};
use rustix::io::Errno;
use std::collections::BTreeMap;
use std::ffi::OsStr;
use std::fmt::Display;
use std::fs;
use std::hash::{BuildHasher, RandomState};
use std::io;
use std::os::unix::fs::MetadataExt;
use std::path::{Component, Path, PathBuf};

/// What the name of an export's own folder starts with, hidden from a plain listing; [`DRAWN`] letters
/// follow it.
const PREFIX: &str = ".craftbridge-export-";

/// How many letters are drawn for a name, each a lower-case hexadecimal digit: 64 bits, so no two draws meet.
const DRAWN: usize = 16;

/// The folders one ask of an export made it ([`crate::export::own_folders`], which says when they go).
#[derive(Debug)]
pub struct OwnFolders {
    /// Each folder an output was handed over in, with the own folder its outputs have; and each output that
    /// is a link itself, which lands elsewhere than beside its name. Each as its caller spelt it and as where
    /// it lands.
    beside: BTreeMap<PathBuf, PathBuf>,
    /// Each output handed over that is a link itself, with the file it leads to.
    links: BTreeMap<PathBuf, PathBuf>,
    /// The folders no journal lists, each the folder it lies in and its name: they go with this handle.
    unlisted: Vec<(PathBuf, PathBuf)>,
    /// The listing of the export they are for, where a journal lists them.
    listing: Option<Listing>,
}

impl OwnFolders {
    /// The own folder of `output`, one of the outputs handed over or a name beside one, as it was spelt or
    /// as where it lands: it is there, empty until the export writes in it, and on the volume `output` lands
    /// on, so one rename takes a file from it to where `output` lands ([`Place::put`]). `None` for a path in
    /// none of their folders.
    #[must_use]
    pub fn of(&self, output: &Path) -> Option<&Path> {
        self.beside.get(output).or_else(|| self.beside.get(output.parent()?)).map(PathBuf::as_path)
    }

    /// The file `output` leads to: the one the link there reaches when it is one of the outputs handed over and a
    /// link was there then, and otherwise, or where that link reaches nothing, `output` itself. A writer that
    /// writes through a link asks [`OwnFolders::replaceable`] of this file, which leaves the link in its place.
    #[must_use]
    pub fn leads_to<'a>(&'a self, output: &'a Path) -> &'a Path {
        self.links.get(output).map_or(output, PathBuf::as_path)
    }

    /// Whether a finished file may take the place of `output`, one these folders are for: where nothing
    /// stands, and where a regular file does that the app may write. Asked as a job of the export begins,
    /// before it renders, so an output that cannot be replaced costs no render, and answered with the place as
    /// it is then, which [`Place::put`] looks for again.
    ///
    /// `output` is looked at as itself, so a link there is refused: to replace the file it leads to, ask of
    /// that file ([`OwnFolders::leads_to`]), and to replace the link, [`OwnFolders::replaceable_or_link`].
    ///
    /// # Errors
    ///
    /// [`CraftError::Io`], in the words EffectCraft's exporter refuses such an output in, for a folder, a link
    /// or anything else that is no regular file, a file the app may not write, and a path the disk will not
    /// look at, and for one that lands outside the app's container by now; [`CraftError::InvalidParams`] for an
    /// output none of these folders is for.
    pub fn replaceable(&self, output: &Path) -> Result<Place> {
        self.place(output, false)
    }

    /// [`OwnFolders::replaceable`] for a file whose writer puts it in the place of a link rather than of what the
    /// link leads to, as EffectCraft's exporter puts its render log: a link at `output` may be replaced too, and
    /// what it leads to stays as it is.
    ///
    /// # Errors
    ///
    /// Those of [`OwnFolders::replaceable`], for a link only where it leads out of the app's container.
    pub fn replaceable_or_link(&self, output: &Path) -> Result<Place> {
        self.place(output, true)
    }

    fn place(&self, output: &Path, or_link: bool) -> Result<Place> {
        if self.of(output).is_none() {
            return Err(CraftError::invalid_params(format!("the export asked for no folder of its own for the output {}", output.display())));
        }
        self.listing.as_ref().map_or(Ok(()), |listing| listing.confines(output))?;
        Ok(Place { output: output.to_path_buf(), or_link, stood: standing(output, or_link)?.as_ref().map(told), listing: self.listing.clone() })
    }

    /// The paths below `root`, as entries of the journal spell them, whose files these folders are for: each
    /// folder the outputs land in, and where each that is a link itself lands.
    pub(crate) fn covered<'a>(&'a self, root: &'a Path) -> impl Iterator<Item = &'a Path> {
        self.beside.keys().filter_map(move |covered| covered.strip_prefix(root).ok())
    }

    /// Choose a folder for each of `outputs`, one for each folder that is there now and that they land in or
    /// below, and answer them with their paths below `root`, none made yet. An output that lands outside
    /// `root` is refused. `listing` is that of the export they are for, where a journal lists them.
    pub(crate) fn chosen(root: &Path, outputs: &[PathBuf], listing: Option<Listing>) -> Result<(Self, Vec<PathBuf>)> {
        let confined = Confined::default();
        let (mut beside, mut leading, mut chosen) = (BTreeMap::new(), BTreeMap::new(), BTreeMap::new());
        for output in outputs {
            let links = fs::symlink_metadata(output).is_ok_and(|found| found.file_type().is_symlink());
            let landing = if links { None } else { confined.landing(root, output)? };
            let lands = landing.map_or_else(|| confined.written(root, output), Ok)?;
            let asked = if links { output } else { output.parent().unwrap_or(output) };
            if beside.contains_key(asked) {
                continue;
            }
            let there = lands.ancestors().skip(1).find(|folder| root.join(folder).is_dir()).unwrap_or(Path::new(""));
            let folder = root.join(chosen.entry(there.to_path_buf()).or_insert_with(|| there.join(drawn())));
            // A link to nothing resolves to a link, its own place in another spelling than its caller's.
            let reached = root.join(&lands);
            if links && !reached.is_symlink() {
                leading.insert(output.clone(), reached);
            }
            let landed = if links { Some(lands.as_path()) } else { lands.parent() };
            beside.extend(landed.map(|landed| (root.join(landed), folder.clone())));
            beside.insert(asked.to_path_buf(), folder);
        }
        Ok((Self { beside, links: leading, unlisted: Vec::new(), listing }, chosen.into_values().collect()))
    }

    /// The folders of an export no journal lists, which knows no root to keep them in.
    pub(crate) fn unlisted(outputs: &[PathBuf]) -> Result<Self> {
        let root = Path::new("/");
        let (mut folders, chosen) = Self::chosen(root, outputs, None)?;
        for folder in chosen {
            let (Some(above), Some(name)) = (folder.parent(), folder.file_name()) else { continue };
            // Reached from the folder it lies in, since a phone's app may not open the ones above its own.
            let (above, name) = (root.join(above), PathBuf::from(name));
            make(&above, &name)?;
            folders.unlisted.push((above, name));
        }
        Ok(folders)
    }
}

impl Drop for OwnFolders {
    fn drop(&mut self) {
        for (above, name) in &self.unlisted {
            // Nobody waits for the answer.
            let _ = remove(above, name);
        }
    }
}

/// The place of an output as a job of the export began ([`OwnFolders::replaceable`]): nothing stood there, or
/// a file or a link that may be replaced.
#[derive(Debug)]
pub struct Place {
    output: PathBuf,
    /// Whether a link there may be replaced ([`OwnFolders::replaceable_or_link`]).
    or_link: bool,
    /// The file that stood there, or the link, as [`told`].
    stood: Option<(u64, Stamp)>,
    /// As [`OwnFolders`] has it.
    listing: Option<Listing>,
}

impl Place {
    /// Move the files a job of the export has finished to their outputs: each a place and the whole file for it, in
    /// the output's own folder. The folders of an output are made where they are missing. Each move is one rename,
    /// so whoever opens the path meanwhile has the earlier file or the new one, each whole, and whoever has the
    /// earlier one open goes on reading it. The new file has the earlier one's permissions, and nothing else of
    /// it; from a link it takes nothing.
    ///
    /// The journal is told of all of them in one write before the first moves, so hand over together what a job
    /// finishes together: each call writes the whole journal once.
    ///
    /// Every place is looked at again before that, and once more just before its own move, and left as it is when
    /// it is no longer what it was. The system has no call for the look and the rename at once, so a file another
    /// writer puts there between the two is replaced. The move does not wait until the disk holds the new file, so a
    /// power cut just after may leave neither whole.
    ///
    /// # Errors
    ///
    /// [`CraftError::InvalidParams`], with nothing moved, for the files of two exports.
    ///
    /// [`CraftError::Io`] where another file stands at an output by now, or none does any more, where one may no
    /// longer be replaced or lands outside the app's container, where what is to be moved is no regular file, where
    /// the journal cannot be written, and for a disk that refuses. Nothing has moved then, unless what is wrong
    /// came up between the moves: the files before that one have gone to their outputs, and it and the rest are
    /// where they were, as their outputs are.
    pub fn put(moves: impl IntoIterator<Item = (Self, PathBuf)>) -> Result<()> {
        let moves: Vec<(Self, PathBuf)> = moves.into_iter().collect();
        let listing = moves.first().and_then(|(place, _)| place.listing.as_ref());
        // The names go to one export's entries, so another's file would stay however that one ends.
        if moves.iter().any(|(place, _)| place.listing.as_ref() != listing) {
            return Err(CraftError::invalid_params("the finished files of two exports cannot be moved together"));
        }
        let named = moves.iter().map(|(place, finished)| place.named(finished)).collect::<Result<Vec<_>>>()?;
        if let Some(listing) = listing {
            listing.names(&named)?;
        }
        for (place, finished) in &moves {
            place.stands()?;
            let folders = place.output.parent().map_or(Ok(()), fs::create_dir_all);
            folders.and_then(|()| fs::rename(finished, &place.output)).map_err(|error| place.unmoved(&error))?;
        }
        Ok(())
    }

    /// `finished`, about to be moved here, for the journal, with the permissions of the file it replaces: a change
    /// that leaves its size and time as they are, as the move does.
    fn named(&self, finished: &Path) -> Result<Move<'_>> {
        let earlier = self.stands()?;
        let whole = fs::symlink_metadata(finished).map_err(|error| self.unmoved(&error))?;
        // A link's permissions are those of the file it leads to, and neither it nor a folder ever goes from an output.
        if !whole.is_file() {
            return Err(self.unmoved(&"it is no regular file"));
        }
        if let Some(earlier) = earlier.as_ref().filter(|earlier| earlier.is_file()) {
            fs::set_permissions(finished, earlier.permissions()).map_err(|error| self.unmoved(&error))?;
        }
        Ok((&self.output, earlier, whole))
    }

    /// The file or the link here, or none, refused where that is no longer what it was as the job began.
    fn stands(&self) -> Result<Option<fs::Metadata>> {
        let standing = standing(&self.output, self.or_link)?;
        if standing.as_ref().map(told) != self.stood {
            return Err(CraftError::io(format!("cannot replace {}: it has changed since the export began, so it is left as it is", self.output.display())));
        }
        Ok(standing)
    }

    fn unmoved(&self, why: &dyn Display) -> CraftError {
        CraftError::io(format!("cannot move the finished file to {}: {why}", self.output.display()))
    }
}

/// The file at `output`, or the link where one may be replaced (`or_link`), or none where nothing is, refused
/// where it may not be replaced ([`OwnFolders::replaceable`]).
fn standing(output: &Path, or_link: bool) -> Result<Option<fs::Metadata>> {
    let refused = |why: &dyn Display| CraftError::io(format!("{0}: {why}", output.display()));
    let found = match fs::symlink_metadata(output) {
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
        looked => looked.map_err(|error| refused(&error))?,
    };
    // A rename asks nothing of the link it replaces, and the look below would ask of the file it leads to.
    if or_link && found.is_symlink() {
        return Ok(Some(found));
    }
    if !found.is_file() {
        return Err(refused(&format_args!("cannot replace a non-regular file: {}", output.display())));
    }
    accessat(CWD, output, Access::WRITE_OK, AtFlags::empty()).map_err(|error| refused(&io::Error::from(error)))?;
    Ok(Some(found))
}

/// What tells a file that stands at an output from another put there since, and from itself once written to:
/// its number, size and modification time. A change of its attributes alone changes nothing the export would
/// destroy, and is no reason to lose a render.
fn told(file: &fs::Metadata) -> (u64, Stamp) {
    (file.ino(), Stamp::of(file))
}

/// A name nothing has: std keys each hasher apart from the others, from the system's random numbers.
fn drawn() -> String {
    format!("{PREFIX}{:0DRAWN$x}", RandomState::new().hash_one(()))
}

/// Whether `name` is one [`drawn`] answers.
pub(crate) fn is_drawn(name: &OsStr) -> bool {
    let letters = name.to_str().and_then(|name| name.strip_prefix(PREFIX));
    letters.is_some_and(|letters| letters.len() == DRAWN && letters.bytes().all(|letter| matches!(letter, b'0'..=b'9' | b'a'..=b'f')))
}

/// Make the folder at `below` under `root`, for the app's user alone. Whatever stands at the name already is
/// refused, a link that leads nowhere among it.
pub(crate) fn make(root: &Path, below: &Path) -> Result<()> {
    way(root, below)
        .and_then(|(above, name)| mkdirat(above, name, Mode::RWXU))
        .map_err(|error| CraftError::io(format!("cannot make the export's own folder {}: {error}", root.join(below).display())))
}

/// Remove the folder at `below` under `root` with all it holds, as the module says. A link in it goes as the
/// link it is.
pub(crate) fn remove(root: &Path, below: &Path) -> std::result::Result<Settled, Refusal> {
    if !below.file_name().is_some_and(is_drawn) {
        return Err(Refusal::NotAFolder("something whose name no export draws"));
    }
    let disk = |error: Errno| Refusal::Disk(error.to_string());
    let (folder, above, name) = match way(root, below).and_then(|(above, name)| Ok((opened(&above, name)?, above, name))) {
        Ok(reached) => reached,
        Err(Errno::NOENT) => return Ok(Settled::Absent),
        Err(Errno::LOOP | Errno::NOTDIR) => return Err(Refusal::NotAFolder("a link, a file or past a link")),
        Err(error) => return Err(disk(error)),
    };
    emptied(folder).and_then(|()| unlinked(above, name, AtFlags::REMOVEDIR)).map(|()| Settled::Removed).map_err(disk)
}

/// The folder that `below` names a place in, opened from `root` down by plain names alone, and the name there.
fn way<'a>(root: &Path, below: &'a Path) -> rustix::io::Result<(OwnedFd, &'a OsStr)> {
    let (folders, name) = below.parent().zip(below.file_name()).ok_or(Errno::INVAL)?;
    let mut above = opened(CWD, root)?;
    for folder in folders.components() {
        let Component::Normal(folder) = folder else { return Err(Errno::INVAL) };
        above = opened(&above, folder)?;
    }
    Ok((above, name))
}

/// The folder `name` in `above`, opened: a link or a file there is refused as what it is, unopened.
fn opened(above: impl AsFd, name: impl rustix::path::Arg) -> rustix::io::Result<OwnedFd> {
    openat(above, name, OFlags::RDONLY | OFlags::DIRECTORY | OFlags::NOFOLLOW | OFlags::CLOEXEC, Mode::empty())
}

/// Remove everything `folder` holds that the disk will let go of, and answer why it kept the first of the
/// rest: a half-written movie does not stay for something beside it that will not go. The folders being
/// emptied are a list and no recursion, so one nested past what a process may hold open is the disk's error,
/// and never the end of the stack.
fn emptied(folder: OwnedFd) -> rustix::io::Result<()> {
    let (mut within, mut kept) = (vec![(None, Dir::new(folder)?)], Ok(()));
    while let Some((_, folder)) = within.last_mut() {
        let Some(entry) = folder.read().transpose()? else {
            let done = within.pop().and_then(|(name, _)| name);
            if let (Some(name), Some((_, above))) = (done, within.last()) {
                kept = kept.and(unlinked(above.fd()?, name, AtFlags::REMOVEDIR));
            }
            continue;
        };
        let name = entry.file_name();
        if matches!(name.to_bytes(), b"." | b"..") {
            continue;
        }
        match opened(folder.fd()?, name) {
            Ok(deeper) => within.push((Some(name.to_owned()), Dir::new(deeper)?)),
            // What opens as no folder goes by its name, which removes no folder: one the disk will not open
            // stays, for the reason it did not open.
            Err(unopened) => {
                let gone = unlinked(folder.fd()?, name, AtFlags::empty());
                kept = kept.and(gone.map_err(|refused| if entry.file_type().is_dir() { unopened } else { refused }));
            }
        }
    }
    kept
}

/// Take `name` out of `above`. One that has gone meanwhile is as good: something else may clear up there too.
fn unlinked(above: impl AsFd, name: impl rustix::path::Arg, flags: AtFlags) -> rustix::io::Result<()> {
    match unlinkat(above, name, flags) {
        Err(Errno::NOENT) => Ok(()),
        answered => answered,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::{PermissionsExt, symlink};

    type Test = std::result::Result<(), Box<dyn std::error::Error>>;

    /// A root, and beside it, in `beside`, a folder of the drawn name with a file in it, which nothing asked
    /// below the root may reach.
    fn scratch() -> std::io::Result<(tempfile::TempDir, PathBuf, String)> {
        let (folder, name) = (tempfile::tempdir()?, drawn());
        let root = fs::canonicalize(folder.path())?.join("root");
        fs::create_dir(&root)?;
        fs::create_dir_all(root.join("../beside").join(&name))?;
        fs::write(root.join("../beside").join(&name).join("kept"), b"theirs")?;
        Ok((folder, root, name))
    }

    /// The removal follows no link, whatever its caller saw before one was put there: not on the way to the
    /// folder, not at its name, and not in it, where a link goes and what it reaches stays. Nor does it take a
    /// path that steps out of the root.
    #[test]
    fn a_removal_follows_no_link_and_leaves_its_root_by_none() -> Test {
        let (_folder, root, name) = scratch()?;
        let (beside, own) = (root.join("../beside"), drawn());
        symlink(&beside, root.join("way"))?;
        symlink(beside.join(&name), root.join(&name))?;
        for below in [Path::new("way").join(&name), PathBuf::from(&name)] {
            assert!(matches!(remove(&root, &below), Err(Refusal::NotAFolder(_))), "{}", below.display());
        }
        for below in [Path::new("../beside").join(&name), beside.join(&name)] {
            assert!(matches!(remove(&root, &below), Err(Refusal::Disk(_))), "{}", below.display());
        }
        make(&root, Path::new(&own))?;
        fs::create_dir(root.join(&own).join("deeper"))?;
        symlink(beside.join(&name), root.join(&own).join("deeper/folder"))?;
        symlink(beside.join(&name).join("kept"), root.join(&own).join("file"))?;
        assert!(matches!(remove(&root, Path::new(&own)), Ok(Settled::Removed)) && !root.join(&own).exists());
        assert!(beside.join(&name).join("kept").is_file(), "a removal reached past its root");
        Ok(())
    }

    /// What something else takes out of the folder while it is emptied is gone all the same, and is no reason
    /// to leave the folder.
    #[test]
    fn a_removal_is_not_stopped_by_another_that_clears_the_same_folder() -> Test {
        let (_folder, root, name) = scratch()?;
        make(&root, Path::new(&name))?;
        let files: Vec<PathBuf> = (0..3000).map(|file| root.join(&name).join(format!("part_{file}"))).collect();
        files.iter().try_for_each(|file| fs::write(file, b"half"))?;
        let removed = std::thread::scope(|scope| {
            scope.spawn(|| files.iter().rev().for_each(|file| drop(fs::remove_file(file))));
            remove(&root, Path::new(&name))
        });
        assert!(matches!(removed, Ok(Settled::Removed)) && !root.join(&name).exists());
        Ok(())
    }

    /// A folder is made new, for the app's user alone, and what has its name already is refused and left: a
    /// folder with something in it, a file, and a link to nothing. Nor is one made past a link.
    #[test]
    fn a_folder_is_made_new_and_never_taken_over() -> Test {
        let (_folder, root, name) = scratch()?;
        make(&root, Path::new(&name))?;
        assert_eq!(fs::metadata(root.join(&name))?.permissions().mode() & 0o777, 0o700);
        fs::write(root.join(&name).join("kept"), b"theirs")?;
        fs::write(root.join("file"), b"theirs")?;
        symlink(root.join("nowhere"), root.join("link"))?;
        symlink(root.join("../beside"), root.join("way"))?;
        for taken in [&name, "file", "link", "way/new"] {
            assert!(make(&root, Path::new(taken)).is_err(), "{taken}");
        }
        assert!(root.join(&name).join("kept").is_file() && !root.join("nowhere").exists() && !root.join("../beside/new").exists());
        Ok(())
    }
}
