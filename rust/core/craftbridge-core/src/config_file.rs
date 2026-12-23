//! A file the core keeps for itself in the app's config folder: read no further than its bound, and
//! written whole or not at all, so a kill mid-write leaves the old file or the new one, never half of
//! either.

use std::io::{self, Read, Write};
use std::path::Path;
use tempfile::NamedTempFile;

/// What the temporary file of a write starts with, whichever file it is for, as does the name the journal
/// puts up to probe the volume's rules: each start's journal step sweeps what a killed write or probe left
/// under it (`crate::journal`), and nothing else.
pub(crate) const TEMP_PREFIX: &str = ".pending-exports-";

/// What `reader` holds, read no further than one byte past `most`: enough to tell a file that is too
/// long, without reading into memory a damaged one the size of the disk.
pub(crate) fn bounded(reader: impl Read, most: u64) -> io::Result<Vec<u8>> {
    let mut bytes = Vec::new();
    reader.take(most.saturating_add(1)).read_to_end(&mut bytes)?;
    Ok(bytes)
}

/// The first half of an atomic write: the new content, complete on disk in a temporary file of
/// `folder`, the file's own (so the rename is within one filesystem), with the file itself untouched.
pub(crate) fn stage(folder: &Path, bytes: &[u8]) -> io::Result<NamedTempFile> {
    let mut staged = tempfile::Builder::new().prefix(TEMP_PREFIX).suffix(".tmp").tempfile_in(folder)?;
    staged.write_all(bytes)?;
    staged.as_file().sync_all()?;
    Ok(staged)
}

/// The second half: the rename that makes the staged content `file` in one step. A failed rename
/// leaves the old file whole, and the staged one is removed as it drops.
pub(crate) fn publish(staged: NamedTempFile, file: &Path) -> io::Result<()> {
    staged.persist(file).map(drop).map_err(|failure| failure.error)
}
