//! A file the core keeps for itself in the app's config folder: read no further than its bound, written
//! whole or not at all, so a kill mid-write leaves the old file or the new one, never half of either, and
//! changed by one start at a time, under a lock of its own.

use std::fs::{self, File, OpenOptions, TryLockError};
use std::io::{self, Read, Write};
use std::os::unix::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};
use std::thread;
use std::time::{Duration, Instant};
use tempfile::NamedTempFile;

/// How long a wait for a lock sleeps between two tries.
const BETWEEN_TRIES: Duration = Duration::from_millis(1);

/// This process's hold on a lock file's exclusive lock, taken through the handle it keeps, and let go of
/// when it drops.
#[derive(Debug)]
pub(crate) struct Hold(pub(crate) File);

impl Drop for Hold {
    /// Unlock, then close. The lock belongs to the open file, which every copy of the handle shares,
    /// and a process the app starts while the hold lives keeps a copy until it runs its program, so
    /// the close alone would leave the lock held by that copy, and the app's next start or listing
    /// would be refused for it. An unlock lets go for every copy at once.
    fn drop(&mut self) {
        // A drop has nobody to answer, and an unlock that fails leaves only what the close leaves: a
        // lock that goes once the last copy of the handle closes.
        let _unlocked = self.0.unlock();
    }
}

/// The lock file at `path`, made if it is not there, whose content is never read or written. A pipe at
/// the name is refused, not waited on, and so is a link, through which the file would be made wherever the
/// link leads, outside the app's folders too.
pub(crate) fn open_lock(path: &Path) -> io::Result<File> {
    OpenOptions::new().write(true).create(true).truncate(false).custom_flags(libc::O_NONBLOCK | libc::O_NOFOLLOW).open(path)
}

/// Take the exclusive lock on the lock file at `path`, waiting no longer than `most` for another holder.
/// It is the open file's, so it keeps out another engine of this process as it does another process.
pub(crate) fn hold_within(path: &Path, most: Duration) -> io::Result<Hold> {
    let file = open_lock(path)?;
    let started = Instant::now();
    loop {
        match file.try_lock() {
            Ok(()) => return Ok(Hold(file)),
            Err(TryLockError::WouldBlock) if started.elapsed() < most => thread::sleep(BETWEEN_TRIES),
            Err(error) => return Err(error.into()),
        }
    }
}

/// The plain file at `path`, opened to read; anything else at the name is refused, and a pipe among them
/// is never waited on. What it is, is asked of the open file, so nothing put at the name meanwhile is
/// taken for what was looked at.
pub(crate) fn open_plain(path: &Path) -> io::Result<File> {
    let file = OpenOptions::new().read(true).custom_flags(libc::O_NONBLOCK).open(path)?;
    if file.metadata()?.is_file() { Ok(file) } else { Err(io::Error::new(io::ErrorKind::InvalidInput, "it is no plain file")) }
}

/// What `reader` holds, read no further than one byte past `most`: enough to tell a file that is too
/// long, without reading into memory a damaged one the size of the disk.
pub(crate) fn bounded(reader: impl Read, most: u64) -> io::Result<Vec<u8>> {
    let mut bytes = Vec::new();
    reader.take(most.saturating_add(1)).read_to_end(&mut bytes)?;
    Ok(bytes)
}

/// The first half of an atomic write: the new content, complete on disk in a temporary file of
/// `folder`, the file's own (so the rename is within one filesystem), with the file itself untouched.
/// The temporary file's name starts with `prefix`, the writer's own, by which its next holder of the
/// lock finds what a killed write left ([`sweep`]) and never meets another file's.
pub(crate) fn stage(folder: &Path, prefix: &str, bytes: &[u8]) -> io::Result<NamedTempFile> {
    let mut staged = tempfile::Builder::new().prefix(prefix).suffix(".tmp").tempfile_in(folder)?;
    staged.write_all(bytes)?;
    staged.as_file().sync_all()?;
    Ok(staged)
}

/// The second half: the rename that makes the staged content `file` in one step. A failed rename
/// leaves the old file whole, and the staged one is removed as it drops.
pub(crate) fn publish(staged: NamedTempFile, file: &Path) -> io::Result<()> {
    staged.persist(file).map(drop).map_err(|failure| failure.error)
}

/// Delete the files of `folder` whose names start with `prefix`, which the holder of the prefix's lock
/// calls, since then no live write has one; answer each that would not go, with why.
pub(crate) fn sweep(folder: &Path, prefix: &str) -> Vec<(PathBuf, io::Error)> {
    let Ok(names) = fs::read_dir(folder) else { return Vec::new() };
    let left = names.flatten().filter(|entry| entry.file_name().to_string_lossy().starts_with(prefix)).map(|entry| entry.path());
    left.filter_map(|path| fs::remove_file(&path).err().map(|error| (path, error))).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::folders::Folders;
    use crate::journal::{Journal, LOCK_FILE};

    /// Only a plain file is opened as one: a folder and a device are refused before a byte of them is read,
    /// as what the open file is, and a name nothing is at says so.
    #[test]
    fn only_a_plain_file_is_opened() -> io::Result<()> {
        let folder = tempfile::tempdir()?;
        let kind = |path: &Path| open_plain(path).map(drop).map_err(|error| error.kind());
        fs::write(folder.path().join("plain"), b"{}")?;
        assert_eq!(kind(&folder.path().join("plain")), Ok(()));
        assert_eq!(kind(&folder.path().join("absent")), Err(io::ErrorKind::NotFound));
        for other in [folder.path(), Path::new("/dev/null")] {
            assert_eq!(kind(other), Err(io::ErrorKind::InvalidInput), "{}", other.display());
        }
        Ok(())
    }

    /// A link at a lock file's name makes no file where it leads, which can be outside the app's folders: not
    /// when the lock is asked for, and not when a start deals with the journal, which goes on without its lock.
    #[test]
    fn a_lock_file_is_made_at_its_own_name_alone() -> Result<(), Box<dyn std::error::Error>> {
        let folder = tempfile::tempdir()?;
        let (lock, elsewhere) = (folder.path().join("lock"), folder.path().join("elsewhere"));
        std::os::unix::fs::symlink(&elsewhere, &lock)?;
        assert!(hold_within(&lock, Duration::ZERO).is_err(), "the link is followed");
        let folders = Folders::inside(folder.path().join("container"), "");
        let confinement = folders.prepare()?;
        std::os::unix::fs::symlink(&elsewhere, folders.config.join(LOCK_FILE))?;
        assert_eq!(Journal::new(&folders, &confinement)?.recover().journal.len(), 1, "the start says why it leaves the journal");
        assert!(!elsewhere.exists(), "a file is made where the link leads");
        fs::remove_file(&lock)?;
        let _held = hold_within(&lock, Duration::ZERO)?;
        assert!(lock.is_file(), "the lock file is made at its own name");
        Ok(())
    }
}
