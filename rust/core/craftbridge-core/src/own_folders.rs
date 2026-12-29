//! The folders an export has for itself while it runs ([`crate::export::own_folders`]): what they are
//! called, where each lies, how one is made and removed on the disk, and how a file finished in one takes
//! its output's place ([`Place`]). The journal lists them and says when each goes ([`crate::journal`]).
//!
//! [`remove`] is the core's one removal of a folder with all it holds, so whatever its caller looked at, it
//! asks for itself that the folder has a name an export draws and lies below the root it is given, and it
//! reaches the folder, and everything in it, by one name at a time from the folder above, which it holds
//! open. No name on that way is followed as a link, so nothing put in a folder's place meanwhile leads it
//! anywhere else. An own folder is looked for where it was made alone: moved away with the folder it lies in, it
//! stays there, hidden, with what the export had written.

use crate::Result;
use crate::error::CraftError;
use crate::folders::{Confined, resolved};
use crate::journal::{Listing, Move, Refusal, Settled, Stamp};
use rustix::fd::{AsFd, OwnedFd};
use rustix::fs::{Access, AtFlags, CWD, Dir, Mode, OFlags, accessat, mkdirat, openat, renameat, statat, unlinkat};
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

/// An own folder, or the system's word where it lets the app put nothing new in the folder it would lie in.
type Own = std::result::Result<PathBuf, Errno>;

/// The folders one ask of an export made it ([`crate::export::own_folders`], which says when they go).
#[derive(Debug)]
pub struct OwnFolders {
    /// Each folder an output was handed over in, and each output that is a link itself, which lands elsewhere
    /// than beside its name: each as its caller spelt it and as where it lands, with the own folder its outputs
    /// have, or why the system denies them one, and where below the root it landed as these folders were asked for.
    beside: BTreeMap<PathBuf, (Own, PathBuf)>,
    /// The folders no journal lists, each the folder it lies in and its name: they go with this handle.
    unlisted: Vec<(PathBuf, PathBuf)>,
    /// The listing of the export they are for, where a journal lists them.
    listing: Option<Listing>,
}

impl OwnFolders {
    /// The own folder of `output`, one of the outputs handed over or a name beside one, as it was spelt or
    /// as where it lands: it is there, empty until the export writes in it, and on the volume `output` lands
    /// on, so one rename takes a file from it to where `output` lands ([`Place::put`]). `None` for a path in
    /// none of their folders, and for one in a folder the app could put nothing new in as it asked, of which
    /// [`OwnFolders::replaceable`] says why. The export writes nothing for that one: what it put at the output itself
    /// would stay, half-written or not.
    #[must_use]
    pub fn of(&self, output: &Path) -> Option<&Path> {
        self.asked(output)?.0.as_deref().ok()
    }

    /// The own folder of `output`, and where below the root `output` landed as it was asked for.
    fn asked(&self, output: &Path) -> Option<(&Own, PathBuf)> {
        if let Some((own, landed)) = self.beside.get(output) {
            return Some((own, landed.clone()));
        }
        let (own, landed) = self.beside.get(output.parent()?)?;
        Some((own, landed.join(output.file_name()?)))
    }

    /// [`OwnFolders::replaceable`] for a writer that writes through a link: of a link among the outputs handed over, the
    /// place of the file it led to as these folders were asked for, which leaves the link where it is. The link must
    /// lead there still, now and as the file moves, since the file would not be at the output otherwise. Of any other
    /// output it is that output's own place.
    ///
    /// # Errors
    ///
    /// Those of [`OwnFolders::replaceable`], and [`CraftError::Io`] for a link that leads elsewhere by now, and for one to
    /// nothing or into a folder with no own folder, each by the name its caller knows.
    pub fn replaceable_through(&self, output: &Path) -> Result<Place> {
        let file = self.leads_to(output);
        let mut place = self.replaceable(&file)?;
        place.link = (file != output).then(|| output.to_path_buf());
        place.still_led_to()?;
        Ok(place)
    }

    /// The file `output` leads to: where the link there landed as these folders were asked for, when it is one of the
    /// outputs handed over, and otherwise `output` itself. A link that reaches nothing is told with itself, and so is one
    /// that has no own folder.
    fn leads_to(&self, output: &Path) -> PathBuf {
        let root = self.listing.as_ref().map_or(Path::new("/"), Listing::container);
        let landed = self.beside.get(output).filter(|(own, _)| own.is_ok()).map(|(_, landed)| root.join(landed));
        landed.filter(|file| !file.is_symlink()).unwrap_or_else(|| output.to_path_buf())
    }

    /// Whether a finished file may take the place of `output`, one these folders are for and the export has
    /// listed: where nothing stands, and where a regular file does that the app may write, in a folder it may put
    /// a new file in. Where folders are missing, the deepest one that is there is asked. Asked as a job of the
    /// export begins, before it renders, so an output that cannot be replaced costs no render, and answered with
    /// the place as it is then, which [`Place::put`] looks for again.
    ///
    /// `output` is looked at as itself, so a link there is refused: [`OwnFolders::replaceable_through`] answers the
    /// place of the file it leads to.
    ///
    /// # Errors
    ///
    /// [`CraftError::Io`], in the words EffectCraft's exporter refuses such an output in, for a folder, a link
    /// or anything else that is no regular file, a file the app may not write, a folder it may not read, write and
    /// search or could put nothing new in as the export asked, and a path the disk will not look at or takes no such
    /// name for; and for one that lands outside the app's container or elsewhere in it by now, or where the export has
    /// listed no file.
    /// [`CraftError::InvalidParams`] for an output none of these folders is for.
    pub fn replaceable(&self, output: &Path) -> Result<Place> {
        let Some((own, landed)) = self.asked(output) else {
            return Err(CraftError::invalid_params(format!("the export asked for no folder of its own for the output {}", output.display())));
        };
        // Nothing was rendered for it, even where the folder takes a file by now.
        own.as_ref().map_err(|denied| refused(output, &io::Error::from(*denied)))?;
        let listed = self.listing.as_ref().map(|listing| listing.lies(output).map(|at| (listing.clone(), at))).transpose()?;
        let mut place = Place { output: output.to_path_buf(), link: None, listed, stood: None };
        place.stood = place.standing()?.as_ref().map(told);
        if let Some((listing, at)) = &mut place.listed {
            *at = listing.entry_at(output, at, &landed)?;
        }
        Ok(place)
    }

    /// The paths below `root`, as entries of the journal spell them, where the export leaves nothing itself: each
    /// folder the outputs land in, and where each that is a link itself lands. Those that have no own folder are among
    /// them, since nothing is written for them either.
    pub(crate) fn covered<'a>(&'a self, root: &'a Path) -> impl Iterator<Item = &'a Path> {
        self.beside.keys().filter_map(move |covered| covered.strip_prefix(root).ok())
    }

    /// Choose a folder for each of `outputs`, one for each folder that is there now and that they land in or
    /// below, and answer them with their paths below `root`, none made yet. Where the app may put nothing new in that
    /// folder there is none, and the other outputs have theirs. An output that lands outside `root` is refused.
    /// `listing` is that of the export they are for, where a journal lists them.
    pub(crate) fn chosen(root: &Path, outputs: &[PathBuf], listing: Option<Listing>) -> Result<(Self, Vec<PathBuf>)> {
        let confined = Confined::default();
        let (mut beside, mut chosen) = (BTreeMap::new(), BTreeMap::new());
        for output in outputs {
            let links = fs::symlink_metadata(output).is_ok_and(|found| found.file_type().is_symlink());
            let lands = if links { confined.written(root, output) } else { confined.lies(root, output) }?;
            let asked = if links { output } else { output.parent().unwrap_or(output) };
            if beside.contains_key(asked) {
                continue;
            }
            let there = lands.ancestors().skip(1).find(|folder| root.join(folder).is_dir()).unwrap_or(Path::new(""));
            let own = chosen.entry(there.to_path_buf()).or_insert_with(|| {
                let name = PathBuf::from(drawn());
                // Reached as it is made: with no journal, from the folder it lies in ([`OwnFolders::unlisted`]).
                let takes = if listing.is_some() { takes_new(root, &there.join(&name)) } else { takes_new(&root.join(there), &name) };
                takes.map(|()| there.join(name))
            });
            let own = own.as_ref().map(|folder| root.join(folder)).map_err(|denied| *denied);
            let landed = if links { lands.as_path() } else { lands.parent().unwrap_or(Path::new("")) };
            beside.extend([root.join(landed), asked.to_path_buf()].map(|covered| (covered, (own.clone(), landed.to_path_buf()))));
        }
        Ok((Self { beside, unlisted: Vec::new(), listing }, chosen.into_values().flatten().collect()))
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
/// a file that may be replaced.
#[derive(Debug)]
pub struct Place {
    output: PathBuf,
    /// The link that led to `output`, which is the output its caller knows ([`OwnFolders::replaceable_through`]).
    link: Option<PathBuf>,
    /// The listing of the export, and where below the container it lists the output, which is where the file goes
    /// whatever the output's path leads to by then. None where no journal lists it.
    listed: Option<(Listing, String)>,
    /// The file that stood there, as [`told`].
    stood: Option<(u64, Stamp)>,
}

impl Place {
    /// Move the files a job of the export has finished to their outputs: each a place and the whole file for it, in
    /// the output's own folder. The folders of an output are made where they are missing. Each move is one rename,
    /// so whoever opens the path meanwhile has the earlier file or the new one, each whole, and whoever has the
    /// earlier one open goes on reading it. The new file has the earlier one's permissions, and nothing else of it.
    ///
    /// The journal is told of all of them in one write before the first moves, so hand over together what a job
    /// finishes together: each call writes the whole journal once.
    ///
    /// `last_look` is the caller's own, for what its files depend on and no place tells, such as a stop. It is asked
    /// once, with all the above done and nothing left before the first move, and nothing moves where it refuses. What it
    /// would refuse for in the instant after, or while the files move, holds none of them back.
    ///
    /// Every place is looked at again before that, and once more just before its own move, and left as it is when
    /// it is no longer what it was. The system has no call for the look and the rename at once, so a file another
    /// writer puts there between the two is replaced. A file goes only where the export has listed it: its folder is
    /// reached from the container down, no link on the way followed, and held open while the file moves into it, so
    /// that a folder moved away at that moment takes the file with it. The move does not wait until the disk holds the
    /// new file, so a power cut just after may leave neither whole.
    ///
    /// # Errors
    ///
    /// [`CraftError::InvalidParams`], with nothing moved, for the files of two exports.
    ///
    /// [`CraftError::Io`] where another file stands at an output by now, or none does any more, where one may no
    /// longer be replaced or leads elsewhere, where what is to be moved is no regular file, where the journal cannot
    /// be written, and for a disk that refuses. Nothing has moved then, unless what is wrong came up between the
    /// moves: the files before that one, in the order given, have gone to their outputs, and it and the rest are where
    /// they were, as their outputs are. The error names the output of that one.
    ///
    /// The error of `last_look`, with nothing moved.
    pub fn put(moves: impl IntoIterator<Item = (Self, PathBuf)>, last_look: impl FnOnce() -> Result<()>) -> Result<()> {
        let moves: Vec<(Self, PathBuf)> = moves.into_iter().collect();
        let listing = moves.first().and_then(|(place, _)| place.listing());
        // The names go to one export's entries, so another's file would stay however that one ends.
        if moves.iter().any(|(place, _)| place.listing() != listing) {
            return Err(CraftError::invalid_params("the finished files of two exports cannot be moved together"));
        }
        if let Some(listing) = listing {
            listing.still_hold(moves.iter().filter_map(|(place, _)| Some((place.output.as_path(), place.listed.as_ref()?.1.as_str()))))?;
        }
        let named = moves.iter().map(|(place, finished)| place.named(finished)).collect::<Result<Vec<_>>>()?;
        if let Some(listing) = listing {
            listing.names(&named)?;
        }
        last_look()?;
        for (place, finished) in &moves {
            place.stands()?;
            place.taken_by(finished).map_err(|error| place.unmoved(&error))?;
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
        if let Some(earlier) = &earlier {
            fs::set_permissions(finished, earlier.permissions()).map_err(|error| self.unmoved(&error))?;
        }
        Ok((self.listed.as_ref().map_or("", |(_, at)| at), earlier, whole))
    }

    fn listing(&self) -> Option<&Listing> {
        self.listed.as_ref().map(|(listing, _)| listing)
    }

    /// Move `finished` here, into the folder held open, with the folders on the way made where they are missing.
    pub(crate) fn taken_by(&self, finished: &Path) -> io::Result<()> {
        let (start, below) = self.start()?;
        let (mut folder, left) = reach(&start, &below)?;
        let (&name, missing) = left.split_last().ok_or(Errno::INVAL)?;
        for &name in missing {
            match mkdirat(&folder, name, Mode::RWXU | Mode::RWXG | Mode::RWXO) {
                Ok(()) | Err(Errno::EXIST) => folder = opened(&folder, name)?,
                refused => refused?,
            }
        }
        Ok(renameat(CWD, finished, folder, name)?)
    }

    /// The folder from which the place is reached, and the place below it.
    fn start(&self) -> io::Result<(PathBuf, PathBuf)> {
        if let Some((listing, at)) = &self.listed {
            return Ok((listing.container().to_path_buf(), PathBuf::from(at)));
        }
        // No container is known then, and a phone's app may not open the folders above its own.
        let there = self.output.ancestors().skip(1).find(|folder| folder.is_dir()).unwrap_or(Path::new("/"));
        Ok((fs::canonicalize(there)?, self.output.strip_prefix(there).map_err(io::Error::other)?.to_path_buf()))
    }

    /// The file here, or none where nothing is, refused where it may not be replaced or no new one be put here
    /// ([`OwnFolders::replaceable`]). The system is asked, since more than a mode's bits decides what it lets the app do.
    fn standing(&self) -> Result<Option<fs::Metadata>> {
        let refused = |why: &dyn Display| refused(&self.output, why);
        let disk = |error: Errno| refused(&io::Error::from(error));
        let (start, below) = self.start().map_err(|error| refused(&error))?;
        let (folder, left) = reach(&start, &below).map_err(disk)?;
        let name = left.last().copied().unwrap_or_default();
        let may = |at: &OsStr, what: Access| accessat(&folder, at, what, AtFlags::empty()).map_err(disk);
        let found = match fs::symlink_metadata(start.join(&below)) {
            Err(error) if error.kind() == io::ErrorKind::NotFound => None,
            looked => Some(looked.map_err(|error| refused(&error))?),
        };
        if let Some(found) = &found {
            if !found.is_file() {
                return Err(refused(&format_args!("cannot replace a non-regular file: {}", self.output.display())));
            }
            may(name, Access::WRITE_OK)?;
        } else {
            // The disk may take no such name. Of one in a missing folder it says only that nothing is there.
            for name in left {
                match statat(&folder, name, AtFlags::SYMLINK_NOFOLLOW) {
                    Ok(_) | Err(Errno::NOENT) => {}
                    Err(untaken) => return Err(disk(untaken)),
                }
            }
        }
        // To look up even this name takes the right to search the folder.
        may(OsStr::new("."), Access::WRITE_OK)?;
        Ok(found)
    }

    /// Refuse a link that led here and leads elsewhere by now, the file it leads to being no more the one here.
    fn still_led_to(&self) -> Result<()> {
        let Some(link) = &self.link else { return Ok(()) };
        let now = resolved("output file", link)?;
        if now == self.output { Ok(()) } else { Err(leads_elsewhere(link, &now, &self.output)) }
    }

    /// The file here, or none, refused where that is no longer what it was as the job began.
    fn stands(&self) -> Result<Option<fs::Metadata>> {
        self.still_led_to()?;
        let standing = self.standing()?;
        if standing.as_ref().map(told) != self.stood {
            return Err(CraftError::io(format!("cannot replace {}: it has changed since the export began, so it is left as it is", self.output.display())));
        }
        Ok(standing)
    }

    fn unmoved(&self, why: &dyn Display) -> CraftError {
        CraftError::io(format!("cannot move the finished file to {}: {why}", self.output.display()))
    }
}

/// Why no new file goes to `output`, in the form EffectCraft's exporter gives it.
fn refused(output: &Path, why: &dyn Display) -> CraftError {
    CraftError::io(format!("{}: {why}", output.display()))
}

/// Why no file goes to `output`, which led to `at` as the export asked for its folders and leads to `now` by now.
pub(crate) fn leads_elsewhere(output: &Path, now: &Path, at: &Path) -> CraftError {
    CraftError::io(format!("cannot replace {}: it leads to {} by now, and no longer to {}", output.display(), now.display(), at.display()))
}

/// What tells a file that stands at an output from another put there since, and from itself once written to:
/// its number, size and modification time. A change of its attributes alone changes nothing the export would
/// destroy, and is no reason to lose a render.
fn told(file: &fs::Metadata) -> (u64, Stamp) {
    (file.ino(), Stamp::of(file))
}

/// A name nothing has: std keys each hasher apart from the others, from the system's random numbers.
pub(crate) fn drawn() -> String {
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

/// Whether the app may put anything new where [`make`] would make the folder at `below` under `root`.
fn takes_new(root: &Path, below: &Path) -> rustix::io::Result<()> {
    way(root, below).and_then(|(above, _)| accessat(above, ".", Access::WRITE_OK, AtFlags::empty()))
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

/// The folder that `below` names a place in, reached as [`reach`] does, and the name there.
fn way<'a>(root: &Path, below: &'a Path) -> rustix::io::Result<(OwnedFd, &'a OsStr)> {
    let (above, left) = reach(root, below)?;
    let [name] = left[..] else { return Err(Errno::NOENT) };
    Ok((above, name))
}

/// The deepest folder on the way to `below` that is there, opened from `root` down by plain names alone, and the names
/// left: that of the place itself, after those of the folders that are missing.
fn reach<'a>(root: &Path, below: &'a Path) -> rustix::io::Result<(OwnedFd, Vec<&'a OsStr>)> {
    let plain = |part| if let Component::Normal(name) = part { Ok(name) } else { Err(Errno::INVAL) };
    let names = below.components().map(plain).collect::<rustix::io::Result<Vec<_>>>()?;
    let (mut above, mut left) = (opened(CWD, root)?, names.as_slice());
    while let &[folder, ref rest @ ..] = left
        && !rest.is_empty()
    {
        match opened(&above, folder) {
            Err(Errno::NOENT) => break,
            deeper => above = deeper?,
        }
        left = rest;
    }
    Ok((above, left.to_vec()))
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
