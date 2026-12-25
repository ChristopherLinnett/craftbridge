//! The pending-export journal: what lets the next start delete the half-written files of an export
//! the system killed (plan §16, D-17).
//!
//! EffectCraft's exporter removes the files of an export only when it is cancelled cleanly; an app
//! the system kills mid-export leaves the partial output behind, and an export that fails part way
//! leaves what it wrote. So while an export runs, the app lists in `pending-exports.json`, in the
//! config folder, every file it is about to write, before it writes the first
//! (`CraftApp::request_with_progress`), and the engine clears them when the export ends, whatever its
//! outcome; an export that does not succeed, whether it is answered `Cancelled` or a failure, has its
//! files deleted first, by the rules below, since a file at an output path must mean a finished
//! render, all but those the app listed again as finished; one whose work may still write once it has
//! ended deletes nothing and keeps those entries claimed until that work ends
//! ([`crate::export::work_outlives_the_call`]). At the next start each file the
//! journal still lists is dealt with as the clean cancel the kill prevented would have dealt with it,
//! and the journal is cleared.
//!
//! A writer makes the folders a file's path needs, so the journal also keeps, apart from the files,
//! each folder of a listed file's path that was not there when the file was listed. The next start
//! deals with those after the files, the deepest first, and removes each one that is then an empty
//! folder, so a killed export leaves the container as it found it: a folder that holds anything the
//! export did not write stays, as does every folder that was there before the export.
//!
//! Beyond the journal's own files, a start touches nothing the journal does not list. A writer that
//! keeps a file or folder of its own beside its outputs, under a name it draws as it makes it, leaves
//! it after a kill, and the start leaves it too: no listing can name it, and nothing at the start
//! tells it from one another writer, or the app, made under a name of the same form. An export that has
//! such things made asks for folders of its own to keep them in ([`crate::export::own_folders`]), each
//! listed before it is made and removed with all it holds. That takes seconds for a folder of many files, so
//! it waits until the journal says what has become of the export's files, and which entries of a journal set
//! aside have been dealt with: after a kill in those seconds, no start takes what another writer has put at a
//! file's path since for the export's. While that cannot be written, the folder stays listed for the next
//! start. An earlier build reads past their key and leaves it out as it next writes the journal, so one it
//! finds listed is left, like any the journal does not list.
//!
//! These rules keep this from doing harm:
//!
//! * **Every write is atomic.** The journal is written to a temporary file in its own folder and
//!   renamed over the old one, so a kill mid-write leaves the old journal or the new one, never half
//!   of either.
//! * **Only what the export wrote is deleted, and an earlier file's place is never left empty.** Each
//!   entry keeps the size and modification time of the file that was at its path when it was listed, if
//!   one was (*before*), and which file there is the export's own, as soon as that can be told (*left*).
//!   By these a start deals with every listed file, and so does the end of an export that did not succeed
//!   or is taken back, with each file it did not list again as finished. The first row that fits says what
//!   becomes of what is there:
//!
//!   | At the path now | By the entry | What becomes of it |
//!   |---|---|---|
//!   | nothing | | the entry goes |
//!   | no regular file, or its path can never lead to one in the container | | it is refused and left, and the entry goes |
//!   | the file from *before* | | it stays: the export never reached it (a later item of a queue, the rest of an older sequence, a kill between listing and writing) |
//!   | any other file | nothing said yet of what was *left* | it is deleted: it may be half-written, and nobody was told of it |
//!   | the very file *left* | | it is deleted: nobody has been told of it, or its caller takes it back |
//!   | any other file, or one the disk will not tell of | the disk would not say what was *left* | it stays, and nobody can ever say whose it is: an end keeps it listed for the next start, which names it, refused, and the entry goes |
//!   | any other file | | it stays: it is another writer's, or has taken an earlier file's place whole |
//!   | one the disk will not tell of | | it stays, listed for the next start |
//!
//!   An export that writes its files in place says what it *left* as it finishes: whatever is there then.
//!   One with a folder of its own for a file ([`crate::export::own_folders`]) says from its ask on that
//!   it *left* nothing there, so whatever stands or comes there is another writer's, but for the half
//!   file of an older export whose entry it has taken over. A rename changes neither a file's number nor
//!   its size and time, so one write of the journal just before a job's first move then names the very
//!   files that are about to be moved ([`Listing::names`]), but for those that go where an earlier file
//!   stands: nothing keeps that one, so the new file has its place for good. A job that stops
//!   between that write and a move, by a kill or because it is refused, leaves nothing there, or a file that
//!   is not the one named, which stays, one an earlier job had put there included.
//!
//!   A file the disk will not delete stays listed for the next start too, until an export lists its path
//!   again and takes the entry over, *before* and all: a finished file it writes there is never deleted for
//!   the older entry, and where it fails, what either wrote there is. An entry whose *left* is there no more
//!   has nothing to hand over.
//! * **Each listing belongs to one export.** Every entry keeps the identity of the export that made
//!   it, unique among the exports of the process that wrote it, so an export's end takes apart exactly
//!   its own listings, never another export's. An entry a build without identities wrote keeps none,
//!   nor does one of what an export could not remove as it ended, and neither belongs to an export
//!   running now. A path a running export of the process has listed belongs to that export alone until
//!   it ends, and a second listing of it is refused, as a path outside the container is: two exports
//!   writing one path at once leave no defined file there, and once two exports had listed one path and
//!   the one that finished cleared its entry, no rule could tell whose file the one at the path was, and
//!   the other's cancel, kill or failure could delete a file it never wrote, at the time or after a
//!   restart. An export may list its own path again, and two exports whose files need one new folder
//!   each keep that folder's entry apart, as each export makes the folder its own files need.
//! * **A finished export stays listed until its caller has the answer,** where the caller says so
//!   ([`crate::export::FinishedFiles`]): a kill before that leaves its files to the next start, since
//!   nobody was told of them, and a caller cancelled before that has them deleted. It refuses no later
//!   export its paths, and the later one owns what it finishes there.
//! * **Two paths are one file when the volume holding them says so, never by their spelling.** Every
//!   comparison in the journal asks one question through [`PathId`]: a path that is there is the
//!   volume's own identity for it — its device and file number, with where its name lies beside them,
//!   which is what one that is not there yet is told by: each folder above it that is there, with the
//!   names below that folder folded under the volume's own rules for case and Unicode form, read from
//!   the volume by asking it and never assumed from the platform. Two paths name one file when they
//!   share the numbers or one of those dwellings, so a file a running export puts up between one
//!   operation's looks at it, or under a folder it makes between them, is still the file it was
//!   before its writer wrote it. That is no equivalence, so the journal gathers paths by each of
//!   those keys apart and never sorts them by one order. A volume
//!   whose rules cannot be read is treated as the one that loses no work, which compares as if it
//!   ignored both. One file spelt two ways is then refused a second export exactly as one path listed
//!   twice is, so a finished export's file survives another export's cancel, kill or failure however
//!   the second export spelt the path; and two files a volume keeps apart stay two exports.
//! * **Only regular files, empty folders an export made and its own folders, inside the container, are
//!   touched.**
//!   Entries are stored relative to the container, because the absolute path of an iOS app's
//!   container can change between one launch and the next (an update moves it). A start joins each
//!   entry to the container it has now, resolves the entry's folder and refuses one outside the
//!   container, and looks at what is there without following a link: a listed file is deleted only
//!   when it is a regular file, and a listed folder only when it is a folder that holds nothing,
//!   which the system's own removal of a folder checks as it removes it, so a link, a folder that
//!   holds anything and everything outside the container are left alone and reported. An export's own
//!   folder alone goes with what it holds, since the core drew its name, listed it and made it new: it
//!   goes only when a real folder is there under a name of that form, and no link at its name, on the way
//!   to it or in it is followed. Apple's File
//!   System Programming Guide calls a path-based URL "potentially fragile between launches"
//!   (*Accessing Files and Directories*), and an Apple engineer answers on the developer forums
//!   (thread 92693) that the path to an app's container, "and hence everything inside" it, "can
//!   change", with the system making sure the app is not running when it does, and tells apps to
//!   store paths relative to the container's root.
//! * **A journal that cannot be read is an answer, not a crash.** One whose content is no journal
//!   names no file, so nothing is deleted, and the start replaces it and says so. One the disk will
//!   not read when a process first starts on it is a killed run's, so it is renamed, unread, to a
//!   file of its own beside it (the start says so and why): its entries are not lost and no export is
//!   refused for it. Every later start tries each such file again, deals with what they list once it
//!   reads every one, removes them and says so. At most [`MAX_SET_ASIDE`] wait at once; past that
//!   the unread journal stays where it is, and each start deals with nothing and each listing is
//!   refused, naming it, until one can read it.
//! * **A set-aside entry yields to every later export that wrote its file.** A listing never reads
//!   the journals set aside, which the disk may still refuse to read, so an export that lists one
//!   of their files cannot take its entry over as it lists. Instead, while one waits, the journal
//!   also keeps (`taken`) the files each export has written, from when it finishes or ends, whether
//!   it leaves them or deletes them then, and those it listed where nothing is at that time; where
//!   an export has a folder of its own, those it found nothing at as it listed them and those a job
//!   of it is about to move a file to, since no file a set-aside journal lists is there once it
//!   has; and those a start has dealt with for a set-aside journal. A start hands each set-aside
//!   entry to the same take-over rule, with those exports as the later listing: the entry of such a
//!   file is the set-aside journal's no more, and the file is never deleted for it. While the
//!   journal lists the file itself, its own entry says whose it is, and after that it is a finished
//!   export's or another writer's. A file an export left as it found it is not kept there, since it
//!   may be the partial file the set-aside entry stands for, which that entry then deals with, as
//!   it does with what an export a kill stopped has left where it wrote in place. Nor is one kept
//!   there that an export wrote in place and the disk will not show as it fails, which stays listed
//!   beside that entry. The start names the files whose entries yielded. Any journal may record
//!   such an export, so a start deals with what the set-aside journals list only once it reads
//!   every one and the journal: while one cannot be read, or their folder cannot be listed, they
//!   all wait. Nothing expires: one never read may have recorded an export of any file, so while
//!   one never reads again the others wait with it for as long, with the partial files they list
//!   and the record, and each start says so. One that reads as no journal may have recorded an
//!   export of any file they list, so the journal records instead that every set-aside entry of a
//!   file yields, and none of those is deleted; it names no file itself, so it is replaced, or
//!   removed once that record is written, and never waits or takes a place of the
//!   [`MAX_SET_ASIDE`], past which listings would be refused while it lasts. The journal's own
//!   entries are later than every set-aside one, and a later listing takes them over as it lists,
//!   so a start deals with them by their own record whatever the set-aside journals hold. The
//!   record says nothing of when an export ended, so an entry the journal lists after one, and
//!   keeps once the journal is set aside in its turn, yields to it as well, and a partial file its
//!   killed run wrote there is left: a partial file left costs no work, while a finished one
//!   deleted would. An entry that says what its export left yields to other journals' records
//!   alone: the one in its own may be that export's, and the entry deletes only the very file the
//!   export left. The record goes once no journal waits set aside, and only then: a folder the disk
//!   will not list may hold some. It names at most [`MAX_TAKEN`] files, and none while the journal
//!   has no room for their names; every set-aside entry of a file yields then, and goes on to once
//!   the process that knew the names lets go of the journal, as a killed one does. So a journal set
//!   aside that never reads again cannot grow the journal without end, and no listing and no job is
//!   refused for the record. All it can cost is a partial file that stays for good. An export with a
//!   folder of its own leaves one so where a job stops before its move, and where the disk will not
//!   show the file as the export fails, since what a start finds there later may be the export's
//!   whole file or another writer's.
//! * **The journal is bounded** by [`MAX_JOURNAL_BYTES`], so a damaged or hostile file cannot run the
//!   phone out of memory at start; an export whose list would grow past it is refused, before it renders:
//!   the names its files get as they are moved count from the first.
//!
//! Engines of one process share the journal, under one process-wide lock, and a start never deletes a
//! file another engine of the process is writing now.
//!
//! Nothing but this would keep a second process out of the journal (an app extension sharing the
//! app's container, a launch while the last one is still being torn down), and a start cannot tell
//! another process's running export from a killed one's. So a process holds an exclusive lock on
//! [`LOCK_FILE`], beside the journal, while a start of its own deals with the journal and while
//! exports of its own run with it: from the first listing until the last of them clears, an export
//! whose work outlives its call counting as running until that work ends, and a finished one until its
//! files are kept or taken back. The system
//! releases the lock when a process ends, however it ends. A process lets go of it by unlocking it
//! before it closes its handle, never by the close alone: the lock belongs to the open file, and a
//! process the app starts from any thread keeps a copy of every handle the app has open until it
//! runs its program, so a close would leave the lock with that copy, and the app's next start or
//! listing would be refused as if another process ran exports with the journal. A start that finds
//! another process holding it deals with nothing and says so; a listing that does is refused, so
//! its export does not run; each later start and listing tries again. A start whose lock cannot be
//! opened or taken, rather than find another process holding it, deals with nothing too: with no
//! lock the journal has no owner across processes, and an entry kept for another process's live
//! writer reads exactly like a killed run's left one, so the journal, and every file it lists, wait
//! for a start that can lock it, while the start itself goes on as the one process it is used by. A
//! listing whose lock fails the same way is refused too, so nothing it would have listed is left for
//! another process to deal with: what a listing claims runs on past its answer, and it is the lock
//! alone that keeps other processes from that work's files until it ends — work whose files outlive
//! a call is not taken on with a journal that cannot be locked. The lock is never held
//! longer, because iOS terminates a suspended app that holds a file lock outside its own data
//! container, as in an App Group container a host may share with an extension (Apple's developer
//! forums, thread 655225: "You must release file locks before coming eligible for suspension"), and
//! an app keeps a running export from suspension with a background task.
//!
//! While it holds the lock, a process knows what the journal holds, the entries it keeps for a start
//! and those of its running exports, and every listing and clear writes that without reading the file.
//! A journal the disk stops reading mid-run is therefore replaced whole, and never set aside with a
//! running export's entries that its clear could not reach. When the process takes the lock it reads
//! the journal, which then holds no running export's entries, since a process that runs one holds the
//! lock: so a journal the disk will not read can be set aside then, and what it lists dealt with by a
//! later start, without touching a file a running export writes.

use crate::Result;
use crate::config_file::{self, Hold, bounded, open_lock};
use crate::engine::lock;
use crate::error::CraftError;
use crate::folders::{Confined, Confinement, Folders, NoPlace, resolved};
use crate::own_folders::{self, OwnFolders};
use serde_json::{Map, Value};
use std::cell::RefCell;
use std::cmp::Reverse;
use std::collections::btree_map::Entry as Slot;
use std::collections::{BTreeMap, BTreeSet};
use std::ffi::OsStr;
use std::fs::{self, TryLockError};
use std::io;
use std::iter;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::slice::from_ref;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{SystemTime, UNIX_EPOCH};
use tempfile::NamedTempFile;
use unicase::UniCase;
use unicode_normalization::UnicodeNormalization;

/// The journal's file name, in the app's config folder.
pub const JOURNAL_FILE: &str = "pending-exports.json";

/// The most bytes the journal holds, read whole at start: hundreds of thousands of entries, since an
/// entry is a short path below the container, or a hundred thousand of files that are named as they are
/// moved ([`Listing::names`]).
pub const MAX_JOURNAL_BYTES: u64 = 16 << 20;

/// The key of the list of entries in the journal's JSON object.
const OUTPUTS: &str = "outputs";
/// The key of the list of folders the listed files' writers make, kept apart from the files, since a
/// start deals with them only once the files are dealt with; absent when there are none.
const FOLDERS: &str = "folders";
/// The key of the list of the exports' own folders ([`Kind::OwnFolder`]), kept apart from both, since a
/// start removes each with all it holds; absent when there are none.
const OWN_FOLDERS: &str = "ownFolders";
/// The key of the list of files whose set-aside entries yield: each one an export has written, from when
/// it finishes or ends, or whose place it took or found empty with a folder of its own, while a journal
/// waits set aside, and each of theirs that a start has dealt with; or [`EVERY`], past [`MAX_TAKEN`] of
/// them, while the journal has no room for their names, or once a journal that is no journal may have
/// recorded such an export of any file. Kept while a journal waits set aside; absent when there are none.
const TAKEN: &str = "taken";
/// What [`TAKEN`] holds in place of its list when every set-aside entry of a file yields.
const EVERY: &str = "every";
/// The most files [`TAKEN`] names one by one. Every listing and clear writes the whole journal, and a
/// journal set aside that never reads again would have the list, and what each of those writes costs,
/// grow with each file exported until the journal were full. Past this many it records that every
/// set-aside entry of a file yields instead, which may leave a partial file a set-aside journal lists,
/// but never deletes a file an export left.
const MAX_TAKEN: usize = 4096;
/// An entry's path below the container.
const PATH: &str = "path";
/// The size of the file at the entry's path when it was listed; absent when there was none.
const BYTES: &str = "bytes";
/// That file's modification time, in nanoseconds since the Unix epoch, when the disk gives one.
const MODIFIED: &str = "modified";
/// Which export listed the entry, as [`NEXT_EXPORT`] numbers it; absent from an entry written before
/// identities.
const EXPORT: &str = "export";
/// What the entry's export left at its path ([`Left`]): [`NOTHING`], [`UNREAD`], or the file's [`FILE`],
/// [`BYTES`], [`MODIFIED`] and [`CHANGED`]; absent from the entry of an export that writes in place and has not
/// finished, and from one an earlier build wrote.
const LEFT: &str = "left";
/// What [`LEFT`] holds when nothing was there.
const NOTHING: &str = "nothing";
/// What [`LEFT`] holds when the disk would not say what was there.
const UNREAD: &str = "unread";
/// The number the volume gives the file an export left.
const FILE: &str = "file";
/// When that file last changed in any way, in nanoseconds since the Unix epoch, or [`UNMOVED`].
const CHANGED: &str = "changed";
/// What [`CHANGED`] holds where the file was named before its move to the path, which is such a change. A number,
/// so that an earlier build, which takes no entry without one, reads the journal and leaves the file.
const UNMOVED: i64 = 0;

/// What a temporary file of the journal's atomic write starts with, and the name a probe of the
/// volume's rules puts up beside it ([`probe_name`]), so a start can sweep what a killed write or
/// probe left behind and nothing else.
const TEMP_PREFIX: &str = ".pending-exports-";

/// The file, beside the journal, whose exclusive lock a process holds while it deals with the journal
/// or runs exports with it. It is never deleted, and holds nothing: the lock is the content.
pub const LOCK_FILE: &str = "pending-exports.lock";

/// What the name of a journal the disk would not read starts with once it is set aside, so a later
/// start finds it. It must not start with [`TEMP_PREFIX`], whose files a start deletes.
const SHELF_PREFIX: &str = "pending-exports-unread-";

/// The most journals set aside at once: each later start reads every one, and a disk that keeps
/// refusing to read new journals would otherwise fill the config folder with them.
pub const MAX_SET_ASIDE: usize = 8;

/// Tells the names of two journals set aside in one instant apart.
static SHELVED: AtomicU64 = AtomicU64::new(0);

/// Numbers the exports of this process, so each one's listings can be told from every other's: the
/// next [`Journal::pending`] takes one, and every entry that export lists carries it. Exports of
/// other processes may hold the same numbers, which is harmless: entries read from another process's
/// journal are no export running here's, and are dealt with as a start deals with them.
static NEXT_EXPORT: AtomicU64 = AtomicU64::new(1);

/// What this process knows each journal holds, by journal file, while exports of its own run with it.
/// The lock serialises every change of every journal in the process.
static KNOWN: Mutex<BTreeMap<PathBuf, Known>> = Mutex::new(BTreeMap::new());

/// What one journal holds, as this process wrote it while holding it.
#[derive(Debug)]
struct Known {
    /// Entries no export runs for now (files a start or a cancelled export could not delete, and what
    /// a killed run left), kept for a start to deal with, or for an export that lists the same file
    /// to take over.
    held: Vec<Entry>,
    /// The entries of the exports running in this process now.
    running: Vec<Entry>,
    /// The entries of the exports that finished and whose callers have not said yet that they have the
    /// answer ([`Pending::await_delivery`]): listed, so a kill meanwhile leaves them to the next start,
    /// but refusing no later export their paths.
    undelivered: Vec<Entry>,
    /// The files whose set-aside entries yield ([`TAKEN`]).
    taken: Taken,
    /// The lock on [`LOCK_FILE`], which keeps every other process from the journal while this one
    /// holds it. It is here because a start took it or a listing was refused its absence: this type
    /// has no lockless form, because a journal on which this process runs exports is a journal it has
    /// locked, and whatever an export leaves claimed to outlive its call is kept from other
    /// processes by nothing else. It is held for its drop alone.
    _lock: Hold,
}

impl Known {
    /// What a process that has just taken the journal under `lock` knows of it.
    fn new(held: Vec<Entry>, taken: Taken, lock: Hold) -> Self {
        Self { held, running: Vec::new(), undelivered: Vec::new(), taken, _lock: lock }
    }

    /// Every entry the journal holds.
    fn entries(&self) -> Vec<Entry> {
        self.held.iter().cloned().chain(self.exports()).collect()
    }

    /// The entries of this process's exports: those running, and those finished whose answer is not
    /// delivered.
    fn exports(&self) -> impl Iterator<Item = Entry> {
        self.running.iter().chain(&self.undelivered).cloned()
    }

    /// Whether no export of this process needs the journal any more, so its lock goes and another
    /// process may take it.
    fn idle(&self) -> bool {
        self.running.is_empty() && self.undelivered.is_empty()
    }

    /// Take out of the running and the undelivered entries those of `export` that `which` picks: an export's
    /// end takes apart its own listing alone, never another's. Two exports may each have entered one
    /// folder their files need, and only the entry of the export that ends goes, so the folder stays
    /// listed while the other still writes into it.
    fn taken_out(&mut self, export: u64, which: impl Fn(&Entry) -> bool) -> Vec<Entry> {
        let mine = |entry: &mut Entry| entry.export == Some(export) && which(entry);
        self.running.extract_if(.., mine).chain(self.undelivered.extract_if(.., mine)).collect()
    }

    /// While a journal waits set aside, have its entries of an export's files yield from the next write on
    /// ([`TAKEN`]): of each file the export has `kept`, and of each of the `others`, which it has finished or is about
    /// to delete, but for a file still as the export found it. That may be the half file the set-aside entry stands
    /// for, which nothing else would delete. Of any other, and of a path where nothing is, the journal's own entry
    /// says whose it is, and once that has gone, what is there is another writer's.
    fn outdate_set_aside(&mut self, kept: &[&Entry], others: &[Entry], journal: &Journal) {
        if journal.none_waits() {
            return;
        }
        let as_found = |entry: &Entry| match (entry.kind, Left::at(&journal.root.join(&entry.path))) {
            (Kind::File(found), Left::File(now)) => found == Some(now.stamp),
            // The disk will not show it, so an export that fails leaves its entry listed, which is dealt with
            // together with the set-aside one. One that says what its export left has no word for any other file
            // there, which may be another writer's, so the set-aside entry yields.
            (Kind::File(_), Left::Unread) => entry.left.is_none(),
            _ => false,
        };
        let others = others.iter().filter(|entry| matches!(entry.kind, Kind::File(_)) && !as_found(entry));
        self.taken.extend(kept.iter().copied().chain(others).map(|entry| entry.path.clone()));
    }

    /// Give up what earlier finished exports still hold of the files `ended` names, whose own export has
    /// now finished there: each is that export's file, whatever becomes of the earlier ones, by the rule
    /// a later listing takes an entry over by ([`taken_over`]). One taken back while nobody could say whose
    /// the file was is among those held ([`handed_over`]).
    fn yield_finished(&mut self, ended: &[Entry], journal: &Journal) {
        for earlier in [&mut self.undelivered, &mut self.held] {
            if !earlier.is_empty() {
                *earlier = taken_over(earlier, &mut ended.to_vec(), &journal.paths());
            }
        }
    }
}

// ——— Whether two paths name one file: the one definition every comparison in the journal uses ———

/// What the volume holding `found` says that file is, where the system numbers files at all: the
/// volume's and the file's own numbers, which one file carries under every name and spelling of it.
#[cfg(unix)]
fn identity_of(found: &fs::Metadata) -> Option<(u64, u64)> {
    use std::os::unix::fs::MetadataExt;
    Some((found.dev(), found.ino()))
}

/// This system gives no file numbers to tell a path by, so no path can be told by one: every
/// spelling of a path is then folded before it is compared, which is the reading that loses no work
/// ([`VolumeRules::default`]).
#[cfg(not(unix))]
fn identity_of(_found: &fs::Metadata) -> Option<(u64, u64)> {
    None
}

/// Which volume `found` sits on, where the system names volumes at all: [`VOLUMES`] keys each read
/// volume's rules by that number.
#[cfg(unix)]
fn volume_of(found: &fs::Metadata) -> Option<u64> {
    use std::os::unix::fs::MetadataExt;
    Some(found.dev())
}

/// No volume to name, so none to read rules from or key them under: every volume is then one whose
/// rules could not be read, and keeps [`VolumeRules::default`].
#[cfg(not(unix))]
fn volume_of(_found: &fs::Metadata) -> Option<u64> {
    None
}

/// How the volume holding the journal compares the names under it, read from the volume itself by
/// [`VolumeRules::read`] and never assumed from the platform: a Mac's internal disk folds case and
/// Unicode form, an external volume formatted another way on the same Mac may fold neither, and a
/// Linux volume may keep even case apart, so only the volume can say what the volume does.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct VolumeRules {
    /// Whether two names differing only in case are kept and compared apart.
    case_sensitive: bool,
    /// Whether two names differing only in Unicode form are kept and compared apart.
    form_sensitive: bool,
}

impl Default for VolumeRules {
    /// The reading of a volume whose rules cannot be read: the one that loses no work. Reading a
    /// volume as folding more than it does can only refuse a listing two files could have run, since
    /// two files that are there are told apart by their own numbers whatever the fold; reading it as
    /// stricter than it folds lets two spellings of one file pass as two exports, which is how a
    /// cancel deletes a file another export finished. Lost work outranks a needless refusal, so an
    /// unread volume folds both.
    fn default() -> Self {
        Self { case_sensitive: false, form_sensitive: false }
    }
}

/// The rules read from each volume this process has asked, keyed by the volume's number: the asking
/// writes a probe file, so no volume is asked twice in one process.
static VOLUMES: Mutex<BTreeMap<u64, VolumeRules>> = Mutex::new(BTreeMap::new());

/// Names each probe of [`VolumeRules::ask`] apart from every other's, in this process and after it.
static PROBED: AtomicU64 = AtomicU64::new(1);

impl VolumeRules {
    /// The rules of the volume holding `folder` — the journal's own folder — with that volume's
    /// number, asked once per volume in a process and remembered; none when `folder` names no
    /// volume, whose names then fold by [`VolumeRules::default`]. The rules hold for that volume
    /// alone: the number goes with them, so they fold no name on another.
    ///
    /// The volume is asked by what it does with names, because no call could be read instead: POSIX
    /// `pathconf` names no rule for case, Apple's volumes carry a flag for that but none for form,
    /// and nothing anywhere answers Unicode form at all — which is exactly what a Mac's disks fold.
    /// So the volume is shown a name and asked what answers a spelling of it, and it answers both
    /// rules at once in its own behaviour rather than a platform's reputation.
    fn read(folder: &Path) -> Option<(u64, Self)> {
        let volume = fs::metadata(folder).ok().as_ref().and_then(volume_of)?;
        let rules = *lock(&VOLUMES).entry(volume).or_insert_with(|| Self::ask(folder));
        Some((volume, rules))
    }

    /// Ask the volume holding `folder` its rules, by a probe put up in `folder` and taken back
    /// ([`names_apart`]): a rule the volume could not be asked about folds, the reading that loses no
    /// work.
    fn ask(folder: &Path) -> Self {
        let probe = probe_name();
        Self {
            case_sensitive: names_apart(folder, &probe, &probe.to_uppercase()).unwrap_or(false),
            form_sensitive: names_apart(folder, &format!("{probe}\u{fc}"), &format!("{probe}u\u{308}")).unwrap_or(false),
        }
    }
}

/// The name a probe of [`VolumeRules::ask`] puts up, which no other probe of this process or of any
/// other running process puts up. It starts with [`TEMP_PREFIX`], so a start's sweep removes what a
/// process killed mid-probe left in the journal's folder.
fn probe_name() -> String {
    format!("{TEMP_PREFIX}volume-rules-{:x}-{:x}", std::process::id(), PROBED.fetch_add(1, Ordering::Relaxed))
}

/// Ask the volume holding `folder` whether it keeps the name `name` and the name `spelling` — the
/// same name spelt another way, differing in the one rule being asked about — apart: `Some(true)`
/// for two files, `Some(false)` for one file answering both names, `None` when the volume could not
/// be asked, whose reader folds instead ([`VolumeRules::default`]), the answer that loses no work.
/// The spelling is looked at before the name, and that order is what makes two names a proof: a
/// sweep of a process that runs without the journal's lock may take the probe away at any moment,
/// and nothing but this ask puts its name up, so a name still there after the spelling found nothing
/// was there when the spelling was looked at, while the other order would read a probe swept between
/// the two looks as two names on a volume that folds them.
fn names_apart(folder: &Path, name: &str, spelling: &str) -> Option<bool> {
    let put_up = folder.join(name);
    let spelled = folder.join(spelling);
    match fs::OpenOptions::new().write(true).create_new(true).open(&put_up) {
        // The probe is opened and dropped at once: its presence under a name is the whole answer,
        // and nothing of the ask may hold a file in the journal's folder afterwards.
        Ok(probe) => drop(probe),
        // A file already answers the name: the same question asked twice at once has one answer
        // either way, so asking against what is already there is enough.
        Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {}
        // The folder takes no probe: the volume cannot be asked.
        Err(_) => return None,
    }
    let answer = match (fs::symlink_metadata(&spelled), fs::symlink_metadata(&put_up)) {
        // The other name answers too: one file, if the numbers say it is the same file.
        (Ok(other), Ok(one)) => (identity_of(&one) == identity_of(&other)).then_some(false),
        // Nothing answers the other name while the name itself is there to say the volume kept the
        // two apart: two names.
        (Err(error), Ok(_)) if error.kind() == io::ErrorKind::NotFound => Some(true),
        _ => None,
    };
    // Take the probe back however it is spelt: on a folding volume both names are the one file,
    // and the name that finds nothing has taken it back already.
    let _gone = fs::remove_file(&spelled);
    let _gone = fs::remove_file(&put_up);
    answer
}

/// No folder to stand at the head of a folded path: the container itself could not be looked at.
const NO_FOLDER: (u64, u64) = (0, 0);

/// Where a name lies, as one folder above it that is there tells it: that folder's numbers, and the
/// names from it down to the name, each folded as the volume holding it folds names. A folder is
/// looked at through its links, as the writer's open and a start's removal reach what lies in it, so
/// two paths that reach one folder by different ways lie in one dwelling of it. A path is told from
/// every folder above it that is there, the container first, and a dwelling stays one across a file
/// or a folder below it being put up, which numbers cannot: they exist only once a file is there.
#[derive(Clone, Debug)]
struct Dwelling {
    /// The folder's numbers ([`NO_FOLDER`] for a container that cannot be looked at).
    folder: (u64, u64),
    /// The names from the container down to the folder the path's own name lies in, of which those
    /// below `folder` begin at `below`: shared by every dwelling of every path in that folder.
    folders: Rc<[String]>,
    below: usize,
    /// The path's own name.
    name: Option<Rc<str>>,
}

impl Dwelling {
    /// What a dwelling is: the folder, and the names below it with the path's own after them.
    fn parts(&self) -> ((u64, u64), &[String], Option<&str>) {
        (self.folder, self.folders.get(self.below..).unwrap_or_default(), self.name.as_deref())
    }
}

impl PartialEq for Dwelling {
    fn eq(&self, other: &Self) -> bool {
        self.parts() == other.parts()
    }
}

impl Eq for Dwelling {}

impl Ord for Dwelling {
    fn cmp(&self, other: &Self) -> std::cmp::Ordering {
        self.parts().cmp(&other.parts())
    }
}

impl PartialOrd for Dwelling {
    fn partial_cmp(&self, other: &Self) -> Option<std::cmp::Ordering> {
        Some(self.cmp(other))
    }
}

/// Where a path below the container lies, told the way the volume holding it tells one file from
/// another: the journal's one answer to whether two paths name one file, which no comparison in it
/// asks any other way. A path that is there carries the volume's own numbers for it, and every path
/// carries its dwellings, one from each folder above it that is there: an export lists the file it is
/// about to write before it writes it, and the listing holds or refuses it by what the volume would
/// make of the spelling, never by the spelling. Two paths name one file when they share a key — the
/// numbers, when both looks found the file, or a dwelling, whenever one of them came before a writer
/// put the file, or a folder of it, up — so one file is one file however its paths were looked at,
/// before or after it came to be. That relation is no equivalence (a file put at a path in place of
/// another shares the path's dwellings with the file before it, a second name of the first file in
/// another folder shares its numbers, and those two share nothing), so no order can stand for it and
/// none is given: the journal gathers tellings in [`Tellings`], which looks one up by every key.
#[derive(Clone, Debug)]
struct PathId {
    /// The volume's and the file's numbers, when a file is there.
    numbers: Option<(u64, u64)>,
    /// The names from the container down to the folder the path lies in, folded.
    folders: Rc<[String]>,
    /// Each folder of the path that is there, from the container down: how many of `folders` lie
    /// above it, and its numbers, none for a container that cannot be looked at.
    there: Rc<[(usize, Option<(u64, u64)>)]>,
    /// The path's own name, folded as its folder's volume folds names.
    name: Option<Rc<str>>,
}

impl PathId {
    /// Where this path lies, as each folder above it that is there tells it.
    fn dwellings(&self) -> impl Iterator<Item = Dwelling> + '_ {
        self.there.iter().map(|&(below, folder)| Dwelling {
            folder: folder.unwrap_or(NO_FOLDER),
            folders: Rc::clone(&self.folders),
            below,
            name: self.name.clone(),
        })
    }
}

/// Tellings gathered so that another finds every one it names one file with ([`PathId`]): each is kept
/// under its numbers, when its file is there, and under each of its dwellings, each key in an order
/// of its own, and a telling is looked up under every key it has. One map ordered by whole tellings
/// would lose them: a telling sorts by its first parts, and a lookup that sorts past the one it shares
/// a key with never reaches it.
struct Tellings<V> {
    by_numbers: BTreeMap<(u64, u64), V>,
    by_dwelling: BTreeMap<Dwelling, V>,
}

impl<V> Default for Tellings<V> {
    fn default() -> Self {
        Self { by_numbers: BTreeMap::new(), by_dwelling: BTreeMap::new() }
    }
}

impl<V: Clone> Tellings<V> {
    /// Gather `id` with `value`, which `join` adds to what each key of it holds already.
    fn add(&mut self, id: &PathId, value: V, join: impl Fn(&mut V, &V)) {
        if let Some(numbers) = id.numbers {
            gather(self.by_numbers.entry(numbers), &value, &join);
        }
        for dwelling in id.dwellings() {
            gather(self.by_dwelling.entry(dwelling), &value, &join);
        }
    }

    /// What the tellings that name one file with `id` were gathered with, under each key it shares
    /// with them.
    fn of<'a>(&'a self, id: &'a PathId) -> impl Iterator<Item = &'a V> + 'a {
        let numbers = id.numbers.and_then(|numbers| self.by_numbers.get(&numbers));
        numbers.into_iter().chain(id.dwellings().filter_map(|dwelling| self.by_dwelling.get(&dwelling)))
    }

    /// Whether a telling gathered names one file with `id`.
    fn holds(&self, id: &PathId) -> bool {
        self.of(id).next().is_some()
    }

    /// Whether nothing is gathered.
    fn is_empty(&self) -> bool {
        self.by_dwelling.is_empty() && self.by_numbers.is_empty()
    }
}

/// Put `value` under the key `slot` stands for, or `join` it to what is there.
fn gather<K: Ord, V: Clone>(slot: Slot<'_, K, V>, value: &V, join: &impl Fn(&mut V, &V)) {
    match slot {
        Slot::Vacant(free) => {
            free.insert(value.clone());
        }
        Slot::Occupied(mut held) => join(held.get_mut(), value),
    }
}

/// The identities of the paths below one container, gathered for one operation — one listing, one
/// start, one export's end — and kept for it: telling a missing path asks what the disk says of each
/// name of it from the container down, and a listing of a long sequence would ask it of every path
/// once per rule that asks, so each path gets one answer per operation instead.
///
/// The answers are kept *per folder*, not per path, because what the disk says of a folder is one
/// answer however many paths lie in it: one export of thousands of frames asks the same of the
/// thousandth as of the first, and an export whose every file is asked for at length spends so long
/// in its start that no cancel can reach it. So a folder is looked at once — its own numbers, and,
/// when the disk will list it, the names it holds — and a name a listed folder does not hold needs no
/// look of its own: it is nowhere for the operation. Every operation that tells paths holds the
/// journal's lock throughout, which no export of the process lists or ends without, so what an export
/// put up and ended with is in the listing; what a running export's writer puts up after it, taking
/// no lock, is claimed by that export's own entries.
struct Paths {
    root: PathBuf,
    /// The container's own numbers, which head every folded path below it; none for a container
    /// that cannot be looked at.
    anchor: Option<(u64, u64)>,
    /// The volume whose rules were read, with those rules ([`VolumeRules::read`]); the names on any
    /// other volume fold by [`VolumeRules::default`].
    read: Option<(u64, VolumeRules)>,
    asked: RefCell<BTreeMap<String, Told>>,
    /// Each folder of or below the container this operation has looked at, by the path it was asked
    /// under ([`Paths::folder`]). Shared, never copied, with every path told from it: a folder's
    /// listing holds a name for every file in it, so a copy for each path told would cost each file
    /// of a sequence the whole sequence again.
    folders: RefCell<BTreeMap<PathBuf, Rc<Folder>>>,
    /// Where each folder of them lands, so the files beside it are confined by the same look and not
    /// by one of their own ([`Confined`]).
    confined: Confined,
}

/// One folder of or below the container, told once for the operation.
struct Folder {
    /// The names from the container down to it, each folded as the volume of the folder above it
    /// folds names, or, below a folder that is not there, as the deepest that is folds them.
    names: Rc<[String]>,
    /// Each folder from the container down to it that is there: how many of `names` lie above it,
    /// and its numbers, none for a container that cannot be looked at, whose names then fold by
    /// [`VolumeRules::default`], the reading that loses no work. The last is the deepest that is
    /// there, this folder itself when it is.
    there: Rc<[(usize, Option<(u64, u64)>)]>,
    /// The names it holds, folded as its volume folds them, when it is there and its listing tells
    /// every name from every other; none when it is not, or when the listing says nothing of them,
    /// which leaves each name below to be looked at on its own.
    held: Option<BTreeSet<String>>,
}

impl Folder {
    /// The deepest folder of it that is there: its depth below the container, and its numbers.
    fn deepest(&self) -> (usize, Option<(u64, u64)>) {
        self.there.last().copied().unwrap_or((0, None))
    }

    /// The volume whose rules fold the names in it: the deepest folder's of it that is there.
    fn device(&self) -> Option<u64> {
        self.deepest().1.map(|(device, _)| device)
    }

    /// Whether the folder itself is there.
    fn is_there(&self) -> bool {
        self.deepest().0 == self.names.len()
    }
}

/// What one path of the container was told: where it lies, and whether nothing can be at it.
#[derive(Clone)]
struct Told {
    id: PathId,
    absent: bool,
}

impl Paths {
    /// The identities below `root`, with the rules read from `folder`, the journal's own folder.
    fn new(root: &Path, folder: &Path) -> Self {
        Self::with(root, VolumeRules::read(folder))
    }

    /// The identities below `root`, folding the names on the volume `read` names by the rules it
    /// carries. Those rules are never taken for another volume's, however near: the container may sit
    /// on another volume than the journal's folder, and a volume may be mounted under the container,
    /// so a folder of a path on any other volume, or below a container that cannot be looked at at
    /// all, folds by [`VolumeRules::default`], the reading that loses no work.
    fn with(root: &Path, read: Option<(u64, VolumeRules)>) -> Self {
        let anchor = fs::symlink_metadata(root).ok().as_ref().and_then(identity_of);
        Self {
            root: root.to_path_buf(),
            anchor,
            read,
            asked: RefCell::new(BTreeMap::new()),
            folders: RefCell::new(BTreeMap::new()),
            confined: Confined::default(),
        }
    }

    /// Where `output`, a file an export is about to write, lands below the container, resolved name
    /// and all, as a link at its own name must be ([`Confined::written`]).
    fn written(&self, output: &Path) -> Result<PathBuf, CraftError> {
        self.confined.written(&self.root, output)
    }

    /// Where the file `output` lands below the container when no link stands at its own name, its
    /// folder looked at once for every file beside it, without the disk being asked of the name at
    /// all ([`Confined::landing`]).
    fn landing(&self, output: &Path) -> Result<Option<PathBuf>, CraftError> {
        self.confined.landing(&self.root, output)
    }

    /// Where the entry `entry` lies, to be dealt with, each folder of it looked at once for every
    /// entry beside it ([`Confined::entry`]).
    fn target(&self, entry: &Path) -> Result<PathBuf, NoPlace> {
        self.confined.entry(&self.root, entry)
    }

    /// Whether `one` and `other` spell one place, name for name, so one that has come to lead there by a link does not.
    fn one_place(&self, one: &str, other: &str) -> bool {
        let [one, other] = [one, other].map(|path| self.id(path));
        (one.folders, one.there, one.name) == (other.folders, other.there, other.name)
    }

    /// Whether nothing can be at the entry path `path`, told by the folder it lies in ([`Paths::tell`]).
    fn absent(&self, path: &str) -> bool {
        self.tell(path).absent
    }

    /// The folder `at`, at or below the container, looked at once however many paths lie in it: every
    /// folder above it that nothing has looked at yet is looked at on the way, from the container down,
    /// because a folder that is not there is folded under the deepest folder of it that is, exactly
    /// as a name below it is. `None` when `at` is below nothing the container can be walked down to,
    /// which leaves each path of it to the disk itself.
    fn folder(&self, at: &Path) -> Option<Rc<Folder>> {
        let names: Vec<&OsStr> = at.strip_prefix(&self.root).ok()?.iter().collect();
        let mut known = self.folders.borrow_mut();
        // The container stands where its own numbers do, read as itself, so a container reached
        // through a link is folded under the link's numbers, as every path below it is told. It is
        // listed once for the operation, since every folder below it is reached through it and it
        // holds the names of everything beside them.
        let mut current = match known.get(&self.root) {
            Some(container) => Rc::clone(container),
            None => {
                let container = Rc::new(self.container(self.held_of(self.root.as_path(), self.anchor)));
                known.insert(self.root.clone(), Rc::clone(&container));
                container
            }
        };
        let mut here = self.root.clone();
        for name in names {
            here.push(name);
            if let Some(hit) = known.get(&here) {
                current = Rc::clone(hit);
                continue;
            }
            // A folder is looked at through a link, as the writer's open and a start's removal reach
            // what lies in it; one the disk shows but will not list holds its names to themselves.
            // Its name is kept whether it is there or not, so a path below it is told from every
            // folder above it that is there, and from the same ones once it is made.
            let names: Rc<[String]> = current.names.iter().cloned().chain(iter::once(self.fold(name, current.device()))).collect();
            current = Rc::new(match fs::metadata(&here).ok().as_ref().and_then(identity_of) {
                Some(numbers) => Folder {
                    there: current.there.iter().copied().chain(iter::once((names.len(), Some(numbers)))).collect(),
                    names,
                    held: self.held_of(&here, Some(numbers)),
                },
                None => Folder { names, there: Rc::clone(&current.there), held: None },
            });
            known.insert(here.clone(), Rc::clone(&current));
        }
        Some(current)
    }

    /// The container as a folder: no names above it, and its own numbers, holding `held`.
    fn container(&self, held: Option<BTreeSet<String>>) -> Folder {
        Folder { names: Rc::from([]), there: Rc::from([(0, self.anchor)]), held }
    }

    /// The names of the folder whose numbers are `numbers`, folded as that volume folds them, or none
    /// when there is no folder to list, none to be read, or two names that fold alike: a listing that
    /// cannot tell one name from another says nothing of any of them.
    fn held_of(&self, at: &Path, numbers: Option<(u64, u64)>) -> Option<BTreeSet<String>> {
        let (device, _) = numbers?;
        let mut held = BTreeSet::new();
        for entry in fs::read_dir(at).ok()? {
            if !held.insert(self.fold(&entry.ok()?.file_name(), Some(device))) {
                return None;
            }
        }
        Some(held)
    }

    /// Where the path `path` — an entry's, below the container — lies, told by the volume: [`PathId`].
    fn id(&self, path: &str) -> PathId {
        self.tell(path).id
    }

    /// Where each of `listed`, paths below the container, lies, gathered to ask of others whether they name
    /// one of them.
    fn gathered(&self, listed: &BTreeSet<String>) -> Tellings<()> {
        let mut gathered = Tellings::default();
        for path in listed {
            gathered.add(&self.id(path), (), |_, _| {});
        }
        gathered
    }

    /// What the volume says of the entry path `path`: where it lies, and whether nothing can be at it.
    /// One answer per path per operation, however many rules ask it, because each answer is told from
    /// the folder the path lies in, and the folder has been looked at once for the operation
    /// ([`Paths::folder`]).
    fn tell(&self, path: &str) -> Told {
        if let Some(told) = self.asked.borrow().get(path) {
            return told.clone();
        }
        let (parent, name) = (Path::new(path).parent().unwrap_or(Path::new("")), Path::new(path).file_name());
        let folder = self.folder(&self.root.join(parent)).unwrap_or_else(|| Rc::new(self.container(None)));
        // The name as its volume tells it, which is what both questions below read. A name a folder
        // the disk listed holds nothing of is not there, and nothing lies below a folder that is not
        // there at all, so the disk is not asked of the name. Every other name is asked of itself —
        // the folder was reached through its links, as the writer's open and a start's removal reach
        // what lies in it, while the path's own name is looked at as itself, as a start deals with a
        // link there.
        let folded = name.map(|name| self.fold(name, folder.device()));
        let absent = !folder.is_there()
            || match (&folder.held, &folded) {
                (Some(held), Some(folded)) => !held.contains(folded),
                _ => false,
            };
        let found = match absent {
            true => None,
            false => fs::symlink_metadata(self.root.join(path)).ok().as_ref().and_then(identity_of),
        };
        // The name's dwellings are told whichever way the disk answered, and a file there carries
        // them beside its numbers: a path of a file looked at before its writer put it, or a folder
        // of it, up, and one looked at after, are then told one dwelling, and one file, whoever
        // compares them.
        let id = PathId { numbers: found, folders: Rc::clone(&folder.names), there: Rc::clone(&folder.there), name: folded.map(Rc::from) };
        let told = Told { id, absent };
        self.asked.borrow_mut().insert(path.to_string(), told.clone());
        told
    }

    /// A name as the volume of the number `device` sees it when it asks whether two names are one:
    /// folded as that volume's own answer said it folds names ([`VolumeRules::read`]) — for case by
    /// Unicode's full case folding, which holds `straße` and `STRASSE`, `ſ` and `s`, as one name as a
    /// Mac's disk does, and for form to the decomposed form — and folded for both where the folder
    /// is on no volume whose rules were read. Full folding is the fold a Mac's disk makes, and a
    /// volume that folds case by a simpler table folds no more than it does, so the most that table
    /// can cost is a refusal, never a file. Case and form feed each other — a folded case can expose
    /// a form to fold, a folding can expose a case to fold — so folding runs on until it stops
    /// changing, bounded so no name costs more than a fixed few rounds however it is spelt.
    fn fold(&self, name: &OsStr, device: Option<u64>) -> String {
        let VolumeRules { case_sensitive, form_sensitive } = match (self.read, device) {
            (Some((volume, rules)), Some(device)) if volume == device => rules,
            _ => VolumeRules::default(),
        };
        let mut folded = name.to_string_lossy().into_owned();
        for _ in 0..4 {
            let mut next = if case_sensitive { folded.clone() } else { UniCase::new(folded.as_str()).to_folded_case() };
            if !form_sensitive {
                next = next.nfd().collect();
            }
            if next == folded {
                break;
            }
            folded = next;
        }
        folded
    }
}

/// What some entries claim, told as the volumes holding them tell files ([`PathId`]): the file or
/// folder each names, and every folder each lies in. A start and a cancel ask of every stale entry
/// whether a running export claims it, and of every folder whether an entry left listed lies in it,
/// so what those entries claim is gathered once, and each stale entry asks a lookup rather than
/// walking them all.
#[derive(Default)]
struct Claims {
    /// What each entry names.
    named: Tellings<()>,
    /// Each folder an entry lies in, and what the entry names.
    within: Tellings<()>,
}

impl Claims {
    /// What `entries` claim.
    fn of(paths: &Paths, entries: &[Entry]) -> Self {
        let mut claims = Self::default();
        for listed in entries {
            claims.add(paths, listed);
        }
        claims
    }

    /// Claim what `listed` names, and every folder it lies in, as well.
    fn add(&mut self, paths: &Paths, listed: &Entry) {
        self.named.add(&paths.id(&listed.path), (), |_, _| {});
        for folder in 1..=depth(&listed.path) {
            self.within.add(&paths.id(&under(&listed.path, folder)), (), |_, _| {});
        }
    }

    /// Whether `entry` claims one of the entries gathered: a file entry claims the one that names
    /// its file, and a folder entry, of either kind, each one that names the folder or lies in it.
    fn by(&self, paths: &Paths, entry: &Entry) -> bool {
        let id = paths.id(&entry.path);
        match entry.kind {
            Kind::File(_) => self.named.holds(&id),
            Kind::Folder | Kind::OwnFolder => self.within.holds(&id),
        }
    }
}

/// `path` (below the container) cut back to its first `depth` names: the folder as deep as `depth`
/// that the path lies in — the path to tell when a folder entry is asked whether `listed` lies in
/// it. Cut the way a folder entry's own path reads, so the two tellings of one folder come out one.
fn under(path: &str, depth: usize) -> String {
    Path::new(path)
        .components()
        .take(depth)
        .map(|part| {
            let name: &OsStr = part.as_ref();
            name.to_string_lossy().into_owned()
        })
        .collect::<Vec<_>>()
        .join("/")
}

/// The files whose set-aside entries yield, to an export that wrote them or a start that dealt with them
/// ([`TAKEN`]).
#[derive(Clone, Debug, Default)]
struct Taken {
    /// Those files, by path below the container, while there are no more than [`MAX_TAKEN`].
    files: BTreeSet<String>,
    /// Every set-aside entry of a file yields, since more than [`MAX_TAKEN`] files were taken, or a
    /// journal that is no journal may have recorded an export of any file.
    every: bool,
}

impl Taken {
    /// What is taken once every set-aside entry of a file yields.
    fn every() -> Self {
        Self { files: BTreeSet::new(), every: true }
    }

    /// Take `files` too, or every file once there would be more than [`MAX_TAKEN`].
    fn extend(&mut self, files: impl IntoIterator<Item = String>) {
        for file in files {
            if self.every {
                break;
            }
            self.files.insert(file);
            self.every = self.files.len() > MAX_TAKEN;
        }
        if self.every {
            self.files.clear();
        }
    }

    /// Take what `other` takes too.
    fn merge(&mut self, other: Self) {
        self.every |= other.every;
        self.extend(other.files);
    }

    /// Whether a set-aside entry of the file at a path yields: whether that path names one file with
    /// a recorded one, as the volumes holding them decide ([`PathId`]) — never by the spelling the
    /// record happens to carry. The record is told once, so each entry a start hands over asks one
    /// lookup however many files the record names.
    fn yields<'p>(&self, paths: &'p Paths) -> impl Fn(&str) -> bool + use<'p> {
        let (every, files) = (self.every, paths.gathered(&self.files));
        move |path| every || files.holds(&paths.id(path))
    }

    fn is_empty(&self) -> bool {
        !self.every && self.files.is_empty()
    }

    fn clear(&mut self) {
        *self = Self::default();
    }

    /// The JSON [`TAKEN`] holds, or none when nothing is taken.
    fn to_value(&self) -> Option<Value> {
        if self.every {
            Some(Value::from(EVERY))
        } else if self.files.is_empty() {
            None
        } else {
            Some(Value::Array(self.files.iter().map(|path| Value::Object(named(path))).collect()))
        }
    }
}

/// What a journal lists: its entries, and the files whose set-aside entries yield ([`TAKEN`]).
#[derive(Debug, Default)]
struct Contents {
    entries: Vec<Entry>,
    taken: Taken,
}

/// The journals earlier takes set aside, as a start reads them.
#[derive(Debug, Default)]
struct SetAside {
    /// What each that reads as a journal lists.
    contents: Vec<Contents>,
    /// Each one read, with why it is no journal when it is not.
    read: Vec<(PathBuf, Option<String>)>,
    /// How many the disk would not read now, their folder counted as one when the disk will not list
    /// it, since any journal there may be set aside.
    unread: usize,
}

impl SetAside {
    /// Say of each one read as a journal that it waits with the rest, unremoved, for a start that reads
    /// them all, and answer those that are no journal, with why: they name no file to delete, and the
    /// journal's record that every set-aside entry of a file yields stands for what they may have held,
    /// so they need not wait.
    fn wait(self, recovery: &mut Recovery) -> Vec<(PathBuf, Option<String>)> {
        let (journals, damaged): (Vec<_>, Vec<_>) = self.read.into_iter().partition(|(_, damaged)| damaged.is_none());
        for (shelf, _) in journals {
            recovery.journal.push(format!(
                "the set-aside journal {} waits for those that cannot be read now, which may hold a later export of a file it lists",
                shelf.display()
            ));
        }
        damaged
    }
}

/// Say of each of `shelves`, set-aside journals a start read, that is no journal that it stays until
/// a start can write the journal, which must first record what its going costs.
fn kept_until_written(shelves: Vec<(PathBuf, Option<String>)>, recovery: &mut Recovery) {
    for (_, damaged) in shelves {
        if let Some(reason) = damaged {
            recovery.journal.push(format!("{reason}; it names no file to delete, and goes when a start can write the journal"));
        }
    }
}

/// What a process that has just taken the journal found it to be.
enum Found {
    /// A journal, or nothing: what it lists.
    Read(Contents),
    /// No journal, which names nothing and is replaced: what the start says of it, and what the journal
    /// that replaces it records set-aside entries yield to.
    Replaced(String, Taken),
    /// A journal the disk would not read, set aside unread for a later start: what the start says of it.
    SetAside(String),
}

/// What a start did about the journal it found: the answer to each way it can disagree with the
/// disk. The files are named where they are now, inside the container.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Recovery {
    /// Listed files the killed exports wrote, now deleted, then the exports' own folders, with all they
    /// held, then the folders made for the files, each removed once it held nothing.
    pub removed: Vec<PathBuf>,
    /// Listed files that stay: one still as it was when listed, since the export never reached it, and
    /// where an earlier file stood and the export had a folder of its own for it
    /// ([`crate::export::own_folders`]), whatever file is there, which may be the finished new one. And
    /// folders an export made that hold something it did not write, which are left too.
    pub untouched: Vec<PathBuf>,
    /// Listed paths the start refused to touch, with why: one outside the container, a folder where
    /// a file was listed, anything but a folder where a folder was, a link, or a file that may be another
    /// writer's, since the disk would not say what the export left there as it finished. They are dropped
    /// from the journal, since no later start would act on them.
    pub refused: Vec<(PathBuf, String)>,
    /// Listed files and folders that could not be deleted, with why. They stay listed, so the next
    /// start tries again, unless an export lists one of those files first and takes its entry over.
    pub failed: Vec<(PathBuf, String)>,
    /// What the start found about the journal files themselves: one it could not read, set aside or
    /// clear, each journal set aside earlier that is still unread, each it read that waits for those,
    /// and each it read now, dealt with and removed; which files the set-aside journals list it left
    /// because an export wrote them or a start dealt with them while the journals waited, or might
    /// have; and each own folder it removed of an export that had ended.
    pub journal: Vec<String>,
}

/// The journal of one app: where it is, and the container its entries lie in.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Journal {
    file: PathBuf,
    /// The container as the operating system resolves it: every entry is a path below it.
    root: PathBuf,
}

/// The entries one export has listed, cleared with [`Pending::clear`] when the export succeeds, or with
/// [`Pending::remove`], which first deletes what they name, when it does not: cancelled, failed or
/// panicked. One whose work may still write once it has ended is settled with [`Pending::leave`].
#[derive(Debug)]
pub(crate) struct Pending {
    journal: Journal,
    listed: Vec<Entry>,
    /// The folders of its own among them, apart, so a file that lies in one asks these alone and not every
    /// file of a sequence.
    own: Vec<Entry>,
    /// Every folder of a listed file's path this export has looked at, there or not, so each is looked
    /// at once however many files of a sequence it holds.
    looked: BTreeSet<PathBuf>,
    /// The identity every entry of this listing carries ([`Entry::export`]), so its end clears exactly
    /// its own entries and no other export can list what it holds.
    export: u64,
    /// The files it has listed, by path below the container, which its [`Listing`] knows as well.
    files: Files,
    /// The files this export listed again once it had written them, which it thereby says are finished:
    /// its end keeps them however the export ends.
    finished: BTreeSet<String>,
    /// Its entries as the journal still has them, where it could not be written as this export finished, so that
    /// what they have since come to say ([`Entry::left`]) is known to this process alone.
    unheard: Vec<Entry>,
    /// What its own folders are for, below the container ([`OwnFolders::covered`]).
    covered: BTreeSet<String>,
}

/// How an export's end settles its entries ([`Pending::clear`], [`Pending::remove`],
/// [`Pending::leave`]).
#[derive(Clone, Copy, PartialEq, Eq)]
enum Ending {
    /// It succeeded: every file it wrote is kept.
    Succeeded,
    /// It did not: what it did not finish is deleted now.
    Removed,
    /// It did not, and its work may still write: what it did not finish stays claimed ([`Claim`]).
    Left,
}

/// One export's listing, for what runs beside its [`Pending`] or outlives it: which journal lists its entries,
/// and which export of this process made them.
#[derive(Debug, Clone)]
pub(crate) struct Listing {
    journal: Journal,
    export: u64,
    files: Files,
}

/// The number is one export's alone in this process.
impl PartialEq for Listing {
    fn eq(&self, other: &Self) -> bool {
        self.export == other.export
    }
}

/// What each file was when its export first listed it, so a later listing of it can tell a file the export has
/// since written from one it never reached.
type Files = Arc<Mutex<BTreeMap<String, Kind>>>;

/// A file about to be moved: where, below the container, the file that stands there, and itself.
pub(crate) type Move<'a> = (&'a str, Option<fs::Metadata>, fs::Metadata);

impl Listing {
    /// The container the entries lie in.
    pub(crate) fn container(&self) -> &Path {
        &self.journal.root
    }

    /// Where `output` lies in it now, as an entry spells it ([`Confined::lies`]).
    pub(crate) fn lies(&self, output: &Path) -> Result<String> {
        self.lies_by(&Confined::default(), output)
    }

    fn lies_by(&self, confined: &Confined, output: &Path) -> Result<String> {
        listable("output file", output, &confined.lies(self.container(), output)?)
    }

    /// Refuse the first of `places`, each an output and where the export lists it, that no longer lies there.
    pub(crate) fn still_hold<'a>(&self, mut places: impl Iterator<Item = (&'a Path, &'a str)>) -> Result<()> {
        let paths = self.journal.paths();
        places.try_for_each(|(output, at)| self.still_holds(&paths, output, &self.lies_by(&paths.confined, output)?, at))
    }

    /// Refuse `output`, which lies at `now`, where that is no longer `at`: a file moved to `at` would not be at the
    /// output.
    fn still_holds(&self, paths: &Paths, output: &Path, now: &str, at: &str) -> Result<()> {
        if now == at || paths.one_place(now, at) {
            return Ok(());
        }
        let [now, at] = [now, at].map(|path| self.container().join(path));
        Err(CraftError::io(format!("cannot replace {}: it leads to {} by now, and no longer to {}", output.display(), now.display(), at.display())))
    }

    /// The path the export has listed `output` by, which lies at `now` and landed at `landed` as the export asked for
    /// its folder. Refused where the two are not one place, or it has listed none.
    pub(crate) fn entry_at(&self, output: &Path, now: &str, landed: &Path) -> Result<String> {
        let (landed, paths) = (listable("output file", output, landed)?, self.journal.paths());
        self.still_holds(&paths, output, now, &landed)?;
        let files = lock(&self.files);
        if files.contains_key(&landed) {
            return Ok(landed);
        }
        // Mostly a folder is what is spelt another way. A job asks of each frame of a sequence, and to have the volume
        // tell each apart from every other would take minutes.
        let name = landed.rsplit('/').next();
        let alike = files.keys().filter(|listed| listed.rsplit('/').next() == name);
        alike.chain(files.keys()).find(|listed| paths.one_place(listed, &landed)).cloned().ok_or_else(|| self.lists_none(now))
    }

    /// Why no file moves to `at`: no entry would have an end of the export find it there.
    fn lists_none(&self, at: &str) -> CraftError {
        CraftError::io(format!("cannot replace {}: the export has listed no file to be moved there", self.container().join(at).display()))
    }

    /// Say in the journal, in one write, which files are the export's own once `moves` are made
    /// ([`Entry::left`]): each where nothing stands, or a file that is the export's own itself, and none where an
    /// earlier file stands, whose place the new one takes for good. Refused, so that none is moved, where the export
    /// has no entry for one of them, and where the journal cannot be written.
    pub(crate) fn names(&self, moves: &[Move<'_>]) -> Result<()> {
        let mut known = lock(&KNOWN);
        let runs = |state: &&mut Known| state.running.iter().any(|entry| entry.export == Some(self.export));
        let Some(state) = known.get_mut(&self.journal.file).filter(runs) else {
            return Err(CraftError::io("the export has ended, so none of its files is moved to its output"));
        };
        let paths = self.journal.paths();
        let mut moving = Tellings::default();
        let mut unlisted: BTreeSet<&str> = moves.iter().map(|(at, ..)| *at).collect();
        for (at, stood, whole) in moves {
            moving.add(&paths.id(at), (stood.as_ref().map(Written::of), Written { changed: UNMOVED, ..Written::of(whole) }), |_, _| {});
        }
        let mut running = state.running.clone();
        for entry in running.iter_mut().filter(|entry| entry.export == Some(self.export)) {
            if let (Kind::File(found), Some(left)) = (entry.kind, entry.left)
                && let Some((stood, whole)) = moving.of(&paths.id(&entry.path)).next()
            {
                unlisted.remove(entry.path.as_str());
                let own = stood.is_none_or(|stood| wrote(found, Some(left), stood));
                entry.left = Some(if own { Left::File(*whole) } else { Left::Nothing });
            }
        }
        if let Some(at) = unlisted.first() {
            return Err(self.lists_none(at));
        }
        // What a journal set aside lists there goes with the move. Said after it, a kill between the two would have a
        // start delete the whole file for that entry. Said before, one leaves half a file at most.
        let taken = self.journal.with_taken(&state.taken, moves.iter().map(|(at, ..)| (*at).to_string()).collect());
        let listed = [&state.held[..], &running, &state.undelivered].concat();
        self.journal.write(&listed, &taken).map_err(|error| self.journal.unlisted(&error))?;
        (state.running, state.taken) = (running, taken);
        Ok(())
    }
}

/// The core's half of the handles a call's words that its work outlives it answer
/// ([`crate::export::work_outlives_the_call`], which spells out the contract): every handle of one call
/// holds this one claim, and the drop of the last hands the export's claimed entries to the next start.
#[derive(Debug, Default)]
pub(crate) struct Claim {
    /// Where the handover waits once the export that claimed has ended: filled by that end while it holds
    /// the journal's state, and taken by the last handle's drop, on whichever thread that is.
    settling: Mutex<Option<Listing>>,
}

impl Drop for Claim {
    fn drop(&mut self) {
        if let Some(settling) = self.settling.get_mut().unwrap_or_else(PoisonError::into_inner).take() {
            settle_claimed(&settling);
        }
    }
}

/// Hand a claimed export's entries to the next start: its writer has ended, so what it left at the
/// entries is now what a killed export leaves, and the lock the claim held goes with it once no other
/// export of this process runs.
fn settle_claimed(settling: &Listing) {
    let Listing { journal, export, .. } = settling;
    let mut known = lock(&KNOWN);
    // The claim holds the journal's lock, and a claim outlives the state that holds it only when the
    // process let go of the whole thing, which its next start treats as a kill: nothing is left to hand.
    let Some(state) = known.get_mut(&journal.file) else { return };
    let handed = state.taken_out(*export, |_| true);
    if handed.is_empty() {
        return;
    }
    // A held entry and a running one are the same bytes in the journal: the handover changes what a
    // start treats as killed, not what the file lists, so nothing is rewritten here.
    state.held.extend(handed);
    if state.idle() {
        known.remove(&journal.file);
    }
}

/// One listed path.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Entry {
    /// Where it is below the container, as the export's writer opens it.
    path: String,
    /// What the export's writer puts there.
    kind: Kind,
    /// Which export listed it, as [`NEXT_EXPORT`] numbers it: an export's end takes apart exactly
    /// the entries of its own listing, and a running entry of one export is no other's to take.
    /// None for an entry a journal written without identities left, for what an export that has ended
    /// could not remove, and for the entries a start invents for a set-aside journal's files: none of
    /// them is any export running now's.
    export: Option<u64>,
    /// What its export left there, which tells that export's file from another writer's for as long as the entry
    /// is listed, in this process and the next: said as an export with a folder of its own for the file asks for
    /// it ([`Pending::leave_nothing`]) and moves the file there ([`Listing::names`]), and as any other finishes
    /// ([`Pending::await_delivery`]). None for a folder, and until it is said: what is there is then told by
    /// [`Kind::File`] alone.
    left: Option<Left>,
}

/// What an export left at a listed path.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Left {
    /// Nothing, so whatever is there since is another writer's.
    Nothing,
    /// This file.
    File(Written),
    /// The disk would not say, so nobody can tell whose the file there is.
    Unread,
}

/// Which file an export left at a path and what it held. A writer can put a file's size and modification time
/// back as they were, and no writer can set when it last changed in any way, so that tells a file edited so
/// from what it was. It cannot where the file was named before its move, which is such a change
/// ([`UNMOVED`]). The number of its volume is no part of it: the system numbers a volume anew as it mounts
/// it, so after a restart of the phone the very file would read as another. A folder above the file that is
/// renamed, as an update of the app may move its container, changes none of them.
///
/// Two mistakes are left, and the likely one loses no work. The export's own file reads as another writer's, and
/// stays, once anything has changed its name, its permissions or its attributes, a backup has put a copy in
/// its place, or its volume numbers its files anew, as a memory card's may at any time. A file another writer has
/// put there since this was read reads as the export's, and goes, only when it is as long to the byte and was
/// written within one tick of the volume's clock after the export's last change, or, where that one was named
/// before its move, was given its modification time: over the export's file, or in its place on a volume that
/// gives a number out again.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Written {
    number: u64,
    stamp: Stamp,
    changed: i64,
}

/// What a listed path is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Kind {
    /// A file the export is about to write, with the file that was there when it was listed, or none.
    File(Option<Stamp>),
    /// A folder of a listed file's path that was not there when the file was listed, which the
    /// export's writer makes as it writes the file.
    Folder,
    /// A folder of the export's own, which the core named and made and which goes with all it holds
    /// ([`crate::export::own_folders`]).
    OwnFolder,
}

/// What tells the file that was at a path when it was listed from one written there since: writing
/// a file, or replacing it, changes its modification time.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Stamp {
    bytes: u64,
    modified: Option<u64>,
}

/// Why the journal was not read.
enum Unread {
    /// What is there is no journal: it names nothing a start can act on.
    Damaged(String),
    /// The disk would not give it up now; a later start may read it.
    Disk(String),
}

/// What taking the journal's lock came to.
enum Locked {
    /// This process holds it now.
    Taken(Hold),
    /// Another live process holds it: why.
    Elsewhere(String),
    /// The disk gave no answer: why.
    Unsupported(String),
}

/// What a start did with one listed file.
pub(crate) enum Settled {
    /// Nothing of its export's is at its path.
    Absent,
    /// It is the file that was there when it was listed, one that stands in that one's place and is not the
    /// export's to delete, or a folder that holds something the export did not write, so it is left.
    Untouched,
    /// The export wrote it, or made it and it holds nothing or is the export's own, and it is deleted.
    Removed,
}

/// Why a listed path was not dealt with.
pub(crate) enum Refusal {
    /// It is not a regular file, which is all an export writes: what it is instead.
    NotAFile(&'static str),
    /// It is not a folder, which is all a writer makes for a file: what it is instead.
    NotAFolder(&'static str),
    /// The disk refused.
    Disk(String),
}

/// Why a finished export's file stays when nobody can say whether it is that export's still.
const UNTOLD: &str = "it cannot be told from a file another writer has put there";

impl Journal {
    /// The journal of `folders`, whose config folder `confinement` (from [`Folders::prepare`]) has
    /// been made. The file's folder and the container are resolved once, so every engine of the app
    /// names the one file and the same entries however its folders were spelt.
    pub(crate) fn new(folders: &Folders, confinement: &Confinement) -> Result<Self> {
        let file = resolved("config folder", &folders.config)?.join(JOURNAL_FILE);
        Ok(Self { file, root: confinement.resolved_write_root()? })
    }

    /// The start's step: deal with every file the journal and the journals set aside still list, then
    /// clear them. Never fails: a problem is a line of the answer, and the start goes on.
    pub(crate) fn recover(&self) -> Recovery {
        let mut known = lock(&KNOWN);
        let mut recovery = Recovery::default();
        // While exports of this process run with the journal it holds it already, and knows what it
        // holds; otherwise the start takes it now and reads it.
        let (mut state, taken_now) = match known.remove(&self.file) {
            Some(ours) => (ours, false),
            None => match self.take_lock() {
                Locked::Taken(hold) => (Known::new(Vec::new(), Taken::default(), hold), true),
                // With no lock the journal has no owner across processes: this start cannot tell an
                // entry another process's live writer is keeping from a killed run's left one, so it
                // deals with nothing at all — neither an entry nor a file it lists. What the writer
                // finishes later stays listed, and the first start that can lock the journal again
                // deals with it as a killed run's. The start itself goes on as the one process there is.
                Locked::Unsupported(why) => {
                    recovery.journal.push(format!("{why}; so nothing is dealt with now, and the next start that can lock the journal deals with it all"));
                    return recovery;
                }
                // The process that holds it may be running an export, which a start cannot tell from a
                // killed one's, so nothing is touched.
                Locked::Elsewhere(why) => {
                    recovery.journal.push(format!("{why}; nothing is dealt with now, and the next start tries again"));
                    return recovery;
                }
            },
        };
        self.sweep_temporaries(&mut recovery);
        let set_aside = self.read_set_aside(&mut recovery);
        // Whether a journal this start cannot read now may hold a later export of a file a set-aside
        // journal lists.
        let mut waits = set_aside.unread > 0;
        let mut found = Contents::default();
        if taken_now {
            match self.take_entries() {
                Ok(Found::Read(contents)) => found = contents,
                Ok(Found::Replaced(note, taken)) => {
                    found.taken = taken;
                    recovery.journal.push(note);
                }
                Ok(Found::SetAside(note)) => {
                    waits = true;
                    recovery.journal.push(note);
                }
                // Writing the journal now would replace what nobody has read, so nothing is dealt with
                // or written; the lock goes as the start returns.
                Err(why) => {
                    recovery.journal.push(format!("{why}, so nothing is dealt with now, and each later start and listing tries again"));
                    kept_until_written(set_aside.wait(&mut recovery), &mut recovery);
                    return recovery;
                }
            }
        }
        let (mut stale, mut taken) = (std::mem::take(&mut state.held), std::mem::take(&mut state.taken));
        taken.merge(found.taken);
        // A set-aside journal that is no journal may have recorded a later export of any file the others
        // list, so from now on every set-aside entry of a file yields, which the journal records before
        // it goes.
        if set_aside.read.iter().any(|(_, damaged)| damaged.is_some()) {
            taken.merge(Taken::every());
        }
        // The set-aside journals removed once what they list has been dealt with and the journal is
        // written, each with why it is no journal when it is not: every one read, unless one waits,
        // and then those that are no journal.
        let paths = self.paths();
        let read_now = if waits {
            set_aside.wait(&mut recovery)
        } else {
            let theirs = still_set_aside(set_aside.contents, &mut taken, &self.root, &paths, &mut recovery);
            // Dealt with below, so theirs no more: a kill or a disk that keeps those journals has no later start
            // deal with the files a second time.
            taken.extend(theirs.iter().filter(|entry| matches!(entry.kind, Kind::File(_))).map(|entry| entry.path.clone()));
            stale.extend(theirs);
            set_aside.read
        };
        stale.extend(found.entries);
        // Nobody can ever say whose the file of an entry marked [`UNREAD`] is, so no start will delete it: its
        // entry goes with this start's word of the file, a refusal, since nothing is left to try again.
        let untold: Vec<Entry> = stale.extract_if(.., |entry| entry.left == Some(Left::Unread)).collect();
        // A finished export's files are its own until its caller has said what becomes of them.
        let exports: Vec<Entry> = state.exports().collect();
        // One that cannot be written now is said below, where it is written once more.
        let dealt = |still: Vec<Entry>| self.write(&[&exports[..], &untold, &still].concat(), &taken).is_ok();
        state.held = self.deal_with_all(&paths, stale, &exports, &mut recovery, dealt);
        let mut last = Recovery::default();
        self.deal_with_all(&paths, untold, &exports, &mut last, |_| true);
        recovery.untouched.extend(last.untouched);
        recovery.refused.extend(last.refused.into_iter().chain(last.failed.into_iter().map(|(path, _)| (path, UNTOLD.to_string()))));
        state.taken = taken;
        // Two entries of one file are each dealt with, and the start has one answer about the file.
        let mut said: BTreeSet<PathBuf> = recovery.removed.iter().cloned().collect();
        recovery.untouched.retain(|path| said.insert(path.clone()));
        let uncleared = |error: io::Error| format!("cannot clear the pending-export journal {}: {error}", self.file.display());
        match self.write(&state.entries(), &state.taken) {
            // The set-aside journals stay for a start that can write the journal, since what they
            // list, or what their going costs, is held nowhere else.
            Err(error) => {
                recovery.journal.push(uncleared(error));
                kept_until_written(read_now, &mut recovery);
            }
            // What the set-aside journals listed is dealt with now, or held in the journal, and the
            // record of what their entries yield to is written with it, for one the disk keeps.
            Ok(()) => {
                for (shelf, damaged) in read_now {
                    match (fs::remove_file(&shelf), damaged) {
                        (Ok(()), None) => {
                            recovery.journal.push(format!("read the set-aside journal {}, dealt with what it listed and removed it", shelf.display()))
                        }
                        (Ok(()), Some(reason)) => recovery.journal.push(format!("{reason}; it names no file to delete, so it is removed")),
                        (Err(error), _) => recovery.journal.push(format!("cannot remove the set-aside journal {}: {error}", shelf.display())),
                    }
                }
                // With no journal set aside, no entry is left to yield, and the record goes.
                if !state.taken.is_empty() && self.none_waits() {
                    state.taken.clear();
                    if let Err(error) = self.write(&state.entries(), &state.taken) {
                        recovery.journal.push(uncleared(error));
                    }
                }
            }
        }
        // With no export of this process needing it, the lock goes, and with it what the process knows:
        // another process may take the journal now, and this one reads it again when it next does.
        if !state.idle() {
            known.insert(self.file.clone(), state);
        }
        recovery
    }

    /// Deal with every entry of `stale` as a start does, into `recovery`, and answer those the disk would not
    /// let it delete, which stay listed for the next start. The files go first, in the order they were listed,
    /// then the exports' own folders, then the folders their writers made, the deepest first, so each folder is
    /// looked at once what the export put in it has gone. An entry that a running export of this process
    /// (`running`) lists belongs to that export, whatever an older entry says, so it is left. Paths are told by
    /// `paths`, the operation's own ([`Paths`]).
    ///
    /// Before the first own folder goes, `dealt` is handed what of `stale` is listed still, the files the disk
    /// kept and the folders, for the journal to be written without the files that are dealt with. It answers
    /// whether the journal was, and where not, no own folder goes this time.
    fn deal_with_all(
        &self,
        paths: &Paths,
        stale: Vec<Entry>,
        running: &[Entry],
        recovery: &mut Recovery,
        dealt: impl FnOnce(Vec<Entry>) -> bool,
    ) -> Vec<Entry> {
        if stale.is_empty() {
            return stale;
        }
        let (files, mut folders): (Vec<Entry>, Vec<Entry>) = stale.into_iter().partition(|entry| matches!(entry.kind, Kind::File(_)));
        let order = |entry: &Entry| (entry.kind != Kind::OwnFolder, Reverse(depth(&entry.path)));
        folders.sort_by(|a, b| order(a).cmp(&order(b)).then_with(|| b.path.cmp(&a.path)));
        // A folder one file is, however many exports made an entry for a spelling of its path, each
        // of their files needing it: the entries differ only in the export that made each, and one
        // of them stands for the folder. Spellings one volume folds can sort apart from each other,
        // so what stands is the first entry of each folder seen, not the one that sorted beside it.
        let mut one_folder = Tellings::default();
        folders.retain(|entry| {
            let id = paths.id(&entry.path);
            let first = !one_folder.holds(&id);
            if first {
                one_folder.add(&id, (), |_, _| {});
            }
            first
        });
        let running = Claims::of(paths, running);
        // What stays listed, and what it claims, which grows with it.
        let (mut held, mut kept) = (Vec::new(), Claims::default());
        let (mut dealt, mut written) = (Some(dealt), false);
        let mut left = [files, folders].concat().into_iter();
        while let Some(entry) = left.next() {
            // What a finished export left is that export's until it is handed over, which it is not while
            // nobody can say whose it is ([`handed_over`]), so it stays listed beside the running one's entry.
            let claimed = running.by(paths, &entry);
            if claimed && matches!(entry.left, None | Some(Left::Nothing)) {
                continue;
            }
            // A folder that holds a file this start could not delete stays listed with it, for the
            // start that deletes the file.
            if entry.kind == Kind::Folder && kept.by(paths, &entry) {
                kept.add(paths, &entry);
                held.push(entry);
                continue;
            }
            if entry.kind == Kind::OwnFolder
                && let Some(dealt) = dealt.take()
            {
                written = dealt([&held[..], from_ref(&entry), left.as_slice()].concat());
            }
            let (target, settled) = match paths.target(Path::new(&entry.path)) {
                Ok(target) => {
                    // The folder the entry lies in has been told for this operation, and a name its listing
                    // holds nothing of is nowhere and left alone: a file put up after the listing, by a writer
                    // that takes no journal lock, is never deleted for an entry, the side that loses no work.
                    let absent = paths.absent(&entry.path);
                    let settled = match entry.kind {
                        // That export may be writing the file at this moment.
                        _ if claimed => Err(Refusal::Disk(UNTOLD.to_string())),
                        Kind::File(found) => settle(&target, found, entry.left, absent),
                        Kind::Folder => settle_folder(&target, absent),
                        Kind::OwnFolder if !written => Err(Refusal::Disk("the pending-export journal could not be written first".to_string())),
                        // By the entry's own path, so one that a link leads to now is refused though it lies in the container.
                        Kind::OwnFolder => own_folders::remove(&self.root, Path::new(&entry.path)),
                    };
                    (target, settled)
                }
                Err(NoPlace::Unread(error)) => (self.root.join(&entry.path), Err(Refusal::Disk(error.to_string()))),
                Err(NoPlace::Refused(refusal)) => {
                    recovery.refused.push((PathBuf::from(entry.path), refusal.to_string()));
                    continue;
                }
            };
            match settled {
                Ok(Settled::Absent) => {}
                Ok(Settled::Untouched) => recovery.untouched.push(target),
                Ok(Settled::Removed) if entry.kind == Kind::OwnFolder && entry.export.is_none() => {
                    recovery.journal.push(format!("removed {}, the own folder of an export that had ended", target.display()));
                }
                Ok(Settled::Removed) => recovery.removed.push(target),
                Err(Refusal::NotAFile(what)) => recovery.refused.push((target, format!("it is {what}, not a file an export writes"))),
                Err(Refusal::NotAFolder(what)) => recovery.refused.push((target, format!("it is {what}, not a folder a writer makes"))),
                Err(Refusal::Disk(reason)) => {
                    recovery.failed.push((target, reason));
                    kept.add(paths, &entry);
                    held.push(entry);
                }
            }
        }
        held
    }

    /// What the journal holds, read by a process that has just taken it, when no export of any process
    /// runs with it: what it lists, or else a line saying what became of it. One that is no journal
    /// names no file and is replaced; while a journal may wait set aside, it may have recorded a later
    /// export of a file one of those lists, so the journal that replaces it records that every
    /// set-aside entry of a file yields, and a damaged journal never waits or takes a place of the
    /// [`MAX_SET_ASIDE`]. One the disk will not read is set aside, which is safe now, since no running
    /// export's entries are in it; past [`MAX_SET_ASIDE`], or when the disk will not list the journals
    /// set aside to count them, it stays, and the answer is why nothing may be written over it.
    fn take_entries(&self) -> std::result::Result<Found, String> {
        let none_waits = self.none_waits();
        match self.read_at(&self.file) {
            Ok(mut contents) => {
                // What exports ended at while a journal waited set aside matters to a set-aside entry
                // alone, so with none waiting the record goes.
                if none_waits {
                    contents.taken.clear();
                }
                Ok(Found::Read(contents))
            }
            Err(Unread::Damaged(reason)) if none_waits => {
                Ok(Found::Replaced(format!("{reason}; it names no file to delete, so it is replaced"), Taken::default()))
            }
            Err(Unread::Damaged(reason)) => Ok(Found::Replaced(
                format!(
                    "{reason}; it names no file to delete, so it is replaced, and since it may have held a later export of a file a set-aside journal lists, none of those is deleted"
                ),
                Taken::every(),
            )),
            Err(Unread::Disk(reason)) => {
                let shelved = match self.shelves() {
                    Err(why) => Err(why),
                    Ok(shelves) if shelves.len() >= MAX_SET_ASIDE => Err(format!("{} journals already wait set aside, the most kept", shelves.len())),
                    Ok(_) => self.shelve().map_err(|error| error.to_string()),
                };
                match shelved {
                    Ok(shelf) => Ok(Found::SetAside(format!("{reason}; it is set aside as {} for a later start", shelf.display()))),
                    Err(why) => Err(format!("{reason}; and it cannot be set aside ({why})")),
                }
            }
        }
    }

    /// This process's hold on the journal, for a listing or a clear: what it knows the journal holds
    /// while exports of its own run with it, or else the journal taken now, its lock and what it holds,
    /// kept for a start to deal with. The set-aside journals are left to a start.
    fn hold<'k>(&self, known: &'k mut BTreeMap<PathBuf, Known>) -> Result<&'k mut Known> {
        match known.entry(self.file.clone()) {
            Slot::Occupied(ours) => Ok(ours.into_mut()),
            Slot::Vacant(slot) => {
                let lock = match self.take_lock() {
                    Locked::Taken(hold) => hold,
                    // With no lock the journal has no owner across processes, and this process cannot
                    // tell a later start which entries its own live writers are keeping: they read
                    // exactly as a killed run's to any process that can lock the journal later, and
                    // that start deals with the live writer's files as left behind — and a write that
                    // lands after is nothing's. So a listing is refused here, as one is when another
                    // process holds the lock: a process the lock will not serve runs no export.
                    Locked::Unsupported(why) => {
                        return Err(CraftError::io(format!(
                            "{why}; so nothing can be listed now, and a later export lists once the journal can be locked again"
                        )));
                    }
                    Locked::Elsewhere(why) => return Err(CraftError::io(format!("{why}; nothing can be listed while it does"))),
                };
                let found = self.take_entries().map_err(|why| CraftError::io(format!("{why}, so nothing can be listed until a start reads it")))?;
                let Contents { entries, taken } = match found {
                    Found::Read(contents) => contents,
                    Found::Replaced(_, taken) => Contents { entries: Vec::new(), taken },
                    Found::SetAside(_) => Contents::default(),
                };
                Ok(slot.insert(Known::new(entries, taken, lock)))
            }
        }
    }

    /// The refusal of a listing the disk would not write.
    fn unlisted(&self, error: &io::Error) -> CraftError {
        CraftError::io(format!("cannot list the export's files in the pending-export journal {}: {error}", self.file.display()))
    }

    /// Take the exclusive lock that keeps every other process from the journal while this one deals with
    /// it or runs exports with it.
    fn take_lock(&self) -> Locked {
        let path = self.file.with_file_name(LOCK_FILE);
        let unsupported = |error: &dyn std::fmt::Display| {
            Locked::Unsupported(format!("cannot lock {}, so no other process is kept from the journal: {error}", path.display()))
        };
        let file = match open_lock(&path) {
            Ok(file) => file,
            Err(error) => return unsupported(&error),
        };
        match file.try_lock() {
            Ok(()) => Locked::Taken(Hold(file)),
            Err(TryLockError::WouldBlock) => {
                Locked::Elsewhere(format!("another process holds the lock on {}, so it may be running exports of its own", path.display()))
            }
            Err(TryLockError::Error(error)) => unsupported(&error),
        }
    }

    /// An export's entry, empty until the export lists the files it is about to write. It is one
    /// export's, numbered from [`NEXT_EXPORT`]: every entry it lists carries its number.
    pub(crate) fn pending(&self) -> Pending {
        Pending {
            journal: self.clone(),
            listed: Vec::new(),
            own: Vec::new(),
            looked: BTreeSet::new(),
            export: NEXT_EXPORT.fetch_add(1, Ordering::Relaxed),
            files: Files::default(),
            finished: BTreeSet::new(),
            unheard: Vec::new(),
            covered: BTreeSet::new(),
        }
    }

    /// The entry of `output`, a file the export numbered `export` is about to write: where its
    /// writer's open lands, below the container, and the file that is there now, if any. Refused when
    /// that is outside the container, or is anything but a file or nothing: a start would refuse to
    /// touch it. `paths` is the operation's own, so the folders of `output` are looked at once for
    /// every file beside them, and a file none of them holds a name of is not looked at at all.
    fn entry_of(&self, paths: &Paths, output: &Path, export: u64) -> Result<Entry> {
        // Where the name lands is told by its folder, which is looked at once for the operation however
        // many files lie in it: a name lands where its folder lands with the name below it, which is
        // where its writer puts it once it has made the folder, unless a link stands at the name, and
        // only the name can say where a link points. So a name a listed folder holds nothing of is
        // nowhere and is not looked at; one that may be there is looked at once, as itself, which both
        // tells whether a link stands there and gives the file's stamp; and only a link, or a name whose
        // folder cannot answer for it, is resolved on its own.
        let landing = paths.landing(output)?;
        let (below, found) = match landing {
            Some(below) if below.to_str().is_some_and(|spelled| paths.absent(spelled)) => (below, None),
            Some(below) => {
                let looked = fs::symlink_metadata(self.root.join(&below));
                match looked {
                    Ok(found) if found.file_type().is_symlink() => self.resolved_entry(paths, output)?,
                    looked => {
                        let found = self.stamp_at(&below, looked)?;
                        (below, found)
                    }
                }
            }
            None => self.resolved_entry(paths, output)?,
        };
        Ok(Entry { path: listable("output file", output, &below)?, kind: Kind::File(found), export: Some(export), left: None })
    }

    /// Where `output` lands below the container with its own name resolved as well, a link at it
    /// followed as its writer's open follows it, and the file that is there now, if any.
    fn resolved_entry(&self, paths: &Paths, output: &Path) -> Result<(PathBuf, Option<Stamp>)> {
        let below = paths.written(output)?;
        let found = self.stamp_at(&below, fs::symlink_metadata(self.root.join(&below)))?;
        Ok((below, found))
    }

    /// The stamp of the file `looked` found at `below`, a path inside the container looked at without
    /// following its name: none when nothing is there, and refused when what is there is no file.
    fn stamp_at(&self, below: &Path, looked: io::Result<fs::Metadata>) -> Result<Option<Stamp>> {
        let target = self.root.join(below);
        match looked {
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
            Err(error) => Err(CraftError::io(format!("cannot look at the output file {}: {error}", target.display()))),
            Ok(found) if found.is_file() => Ok(Some(Stamp::of(&found))),
            // A link the resolution could not follow points at nothing yet: the writer would create
            // its target wherever it points.
            Ok(_) => Err(CraftError::io(format!("the output file {} is a folder or a link, not a file an export writes", target.display()))),
        }
    }

    /// The folders of the path `file` (an entry's, below the container) that are not there now, the
    /// deepest first: the ones its writer makes, each entered for the export numbered `export`. A
    /// folder this export has looked at already (in `looked`, or in `seen` during this listing) is not
    /// looked at again, and nor is any folder above it, which was looked at with it; one that is there
    /// holds only folders that are.
    fn made_folders(&self, file: &str, looked: &BTreeSet<PathBuf>, seen: &mut BTreeSet<PathBuf>, export: u64) -> Vec<Entry> {
        let mut made = Vec::new();
        for folder in Path::new(file).ancestors().skip(1).take_while(|folder| !folder.as_os_str().is_empty()) {
            if looked.contains(folder) || !seen.insert(folder.to_path_buf()) {
                break;
            }
            match fs::symlink_metadata(self.root.join(folder)) {
                Err(error) if error.kind() == io::ErrorKind::NotFound => {
                    made.push(Entry { path: folder.to_string_lossy().into_owned(), kind: Kind::Folder, export: Some(export), left: None });
                }
                // Whatever is there was there before the export, so it is not the export's to remove;
                // one the disk will not show is not counted as the export's either.
                _ => break,
            }
        }
        made
    }

    /// Rename the journal, unread, to a file of its own beside it, so a start that can read it deals
    /// with what it lists and no export waits on it. Answers where it went.
    fn shelve(&self) -> io::Result<PathBuf> {
        let folder = self.folder()?;
        let nanos = SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |since| since.as_nanos());
        // A rename replaces what it lands on, so the name is one nothing holds; the counter gives each
        // try a new one, and the tries are bounded so a disk that answers oddly cannot hold the start.
        for _ in 0..MAX_SET_ASIDE.saturating_mul(16) {
            let shelf = folder.join(format!("{SHELF_PREFIX}{nanos}-{}.json", SHELVED.fetch_add(1, Ordering::Relaxed)));
            if fs::symlink_metadata(&shelf).is_err() {
                fs::rename(&self.file, &shelf)?;
                return Ok(shelf);
            }
        }
        Err(io::Error::new(io::ErrorKind::AlreadyExists, "every name tried for it is taken"))
    }

    /// The journal's folder, which holds its temporary files and the journals set aside.
    fn folder(&self) -> io::Result<&Path> {
        self.file.parent().ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "the journal has no folder"))
    }

    /// The journal's answer to whether two paths below the container name one file, asked of the
    /// volume its own folder lies on — the volume an app's entries live on too ([`PathId`]).
    fn paths(&self) -> Paths {
        Paths::new(&self.root, self.folder().unwrap_or(self.root.as_path()))
    }

    /// The journals earlier takes set aside, in name order, or why the disk will not list them.
    fn shelves(&self) -> std::result::Result<Vec<PathBuf>, String> {
        let folder = self.folder().map_err(|error| error.to_string())?;
        let names = fs::read_dir(folder)
            .and_then(Iterator::collect::<io::Result<Vec<_>>>)
            .map_err(|error| format!("cannot list the journals set aside in {}: {error}", folder.display()))?;
        let mut shelves: Vec<PathBuf> =
            names.into_iter().filter(|entry| entry.file_name().to_string_lossy().starts_with(SHELF_PREFIX)).map(|entry| entry.path()).collect();
        shelves.sort();
        Ok(shelves)
    }

    /// Whether no journal waits set aside. A folder the disk will not list may hold some, whose
    /// entries yield to what exports end at meanwhile, so it never counts as holding none.
    fn none_waits(&self) -> bool {
        self.shelves().is_ok_and(|shelves| shelves.is_empty())
    }

    /// `taken`, and `files` with it while a journal waits set aside, whose entries of them then yield.
    fn with_taken(&self, taken: &Taken, files: Vec<String>) -> Taken {
        let mut taken = taken.clone();
        if !files.is_empty() && !self.none_waits() {
            taken.extend(files);
        }
        taken
    }

    /// Read every journal earlier takes set aside, for a start, each one the disk will not read now
    /// answered in `recovery`.
    fn read_set_aside(&self, recovery: &mut Recovery) -> SetAside {
        let mut set_aside = SetAside::default();
        let shelves = match self.shelves() {
            Ok(shelves) => shelves,
            Err(why) => {
                recovery.journal.push(format!("{why}; they stay set aside for a later start"));
                set_aside.unread = 1;
                return set_aside;
            }
        };
        for shelf in shelves {
            match self.read_at(&shelf) {
                Ok(contents) => {
                    set_aside.contents.push(contents);
                    set_aside.read.push((shelf, None));
                }
                Err(Unread::Damaged(reason)) => set_aside.read.push((shelf, Some(reason))),
                Err(Unread::Disk(reason)) => {
                    recovery.journal.push(format!("{reason}; it stays set aside for a later start"));
                    set_aside.unread = set_aside.unread.saturating_add(1);
                }
            }
        }
        set_aside
    }

    /// What the journal at `file` lists. A missing file lists nothing.
    fn read_at(&self, file: &Path) -> std::result::Result<Contents, Unread> {
        let disk = |error: io::Error| Unread::Disk(format!("cannot read the pending-export journal {}: {error}", file.display()));
        let bytes = match fs::File::open(file) {
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(Contents::default()),
            Err(error) => return Err(disk(error)),
            Ok(file) => bounded(file, MAX_JOURNAL_BYTES).map_err(disk)?,
        };
        let damaged = |what: &str| Unread::Damaged(format!("the pending-export journal {} {what}", file.display()));
        if u64::try_from(bytes.len()).map_or(true, |length| length > MAX_JOURNAL_BYTES) {
            return Err(damaged(&format!("is longer than the {MAX_JOURNAL_BYTES} bytes a journal holds")));
        }
        let document: Value = serde_json::from_slice(&bytes).map_err(|error| damaged(&format!("is not JSON: {error}")))?;
        let outputs = document.get(OUTPUTS).and_then(Value::as_array).ok_or_else(|| damaged(&format!("has no `{OUTPUTS}` list")))?;
        // The lists a journal holds only when it has something in them.
        let optional = |key: &str| match document.get(key) {
            None => Ok(&[][..]),
            Some(list) => list.as_array().map(Vec::as_slice).ok_or_else(|| damaged(&format!("has a `{key}` that is not a list"))),
        };
        let folders = optional(FOLDERS)?.iter().map(|folder| (folder, Kind::Folder));
        let folders = folders.chain(optional(OWN_FOLDERS)?.iter().map(|folder| (folder, Kind::OwnFolder)));
        let files = outputs
            .iter()
            .map(|output| Entry::file_from(output).ok_or_else(|| damaged(&format!("lists an entry that is not a `{PATH}` with what was there: {output}"))));
        let made =
            folders.map(|(folder, kind)| Entry::folder_from(folder, kind).ok_or_else(|| damaged(&format!("lists a folder that is not a `{PATH}`: {folder}"))));
        let entries = files.chain(made).collect::<std::result::Result<_, _>>()?;
        let mut taken = Taken { every: document.get(TAKEN).and_then(Value::as_str) == Some(EVERY), ..Taken::default() };
        if !taken.every {
            let files =
                optional(TAKEN)?.iter().map(|file| path_from(file).ok_or_else(|| damaged(&format!("lists a taken file that is not a `{PATH}`: {file}"))));
            taken.extend(files.collect::<std::result::Result<Vec<_>, _>>()?);
        }
        Ok(Contents { entries, taken })
    }

    /// [`Journal::write`] for a listing or an ask, refused as well where the journal could not hold what its `running`
    /// exports have yet to say in it ([`Journal::yet_to_say`]).
    fn list<'a>(&self, entries: &[Entry], running: impl Iterator<Item = &'a Entry>, taken: &Taken) -> Result<()> {
        self.write_leaving(Self::yet_to_say(running, taken), entries, taken).map_err(|error| self.unlisted(&error))
    }

    /// How many bytes the `running` exports may yet add to the journal once one of them has a folder of its own: the
    /// names of its files ([`Listing::names`]), what the others that write in place have left as they finish, and the
    /// shortest word of what is `taken` meanwhile, which gives way to them ([`Journal::write_leaving`]). Without that
    /// room a job would hear only once it has rendered its files that none can be named.
    fn yet_to_say<'a>(running: impl Iterator<Item = &'a Entry>, taken: &Taken) -> usize {
        let files: Vec<&Entry> = running.filter(|entry| matches!(entry.kind, Kind::File(_))).collect();
        if files.iter().all(|entry| entry.left.is_none()) {
            return 0;
        }
        let length = |value: Value| value.to_string().len();
        let longest =
            |changed| length(Left::File(Written { number: u64::MAX, stamp: Stamp { bytes: u64::MAX, modified: Some(u64::MAX) }, changed }).to_value());
        let (name, in_place) = (longest(UNMOVED), longest(i64::MAX).saturating_add(format!(",\"{LEFT}\":").len()));
        let left = files.iter().map(|entry| entry.left.map_or(in_place, |left| name.saturating_sub(length(left.to_value())))).sum::<usize>();
        left.saturating_add(if taken.is_empty() { format!(",\"{TAKEN}\":\"{EVERY}\"").len() } else { 0 })
    }

    /// Replace the journal with one listing `entries` and `taken`, atomically; with nothing to list
    /// the file is removed, which reads as an empty journal.
    fn write(&self, entries: &[Entry], taken: &Taken) -> io::Result<()> {
        self.write_leaving(0, entries, taken)
    }

    /// [`Journal::write`], refused where the journal could not grow by `room` bytes more. No write is refused for what
    /// is `taken`: a start and the end of any export add paths to it that no listing could count, so where they have no
    /// room the journal says that every set-aside entry yields, until this process writes it with room for them again.
    /// The next one to take the journal knows that word alone.
    fn write_leaving(&self, room: usize, entries: &[Entry], taken: &Taken) -> io::Result<()> {
        if entries.is_empty() && taken.is_empty() {
            return match fs::remove_file(&self.file) {
                Err(error) if error.kind() != io::ErrorKind::NotFound => Err(error),
                _ => Ok(()),
            };
        }
        let (files, folders): (Vec<&Entry>, Vec<&Entry>) = entries.iter().partition(|entry| matches!(entry.kind, Kind::File(_)));
        let (own, made): (Vec<&Entry>, Vec<&Entry>) = folders.into_iter().partition(|entry| entry.kind == Kind::OwnFolder);
        let listed = |entries: Vec<&Entry>| Value::Array(entries.into_iter().map(Entry::to_value).collect());
        let mut document = Map::from_iter([(OUTPUTS.to_string(), listed(files))]);
        for (key, folders) in [(FOLDERS, made), (OWN_FOLDERS, own)] {
            if !folders.is_empty() {
                document.insert(key.to_string(), listed(folders));
            }
        }
        // The journal with what is `taken`, or none where it is too long.
        let mut with = |taken: &Taken| -> io::Result<Option<Vec<u8>>> {
            if let Some(taken) = taken.to_value() {
                document.insert(TAKEN.to_string(), taken);
            }
            let bytes = serde_json::to_vec(&document)?;
            Ok(u64::try_from(bytes.len().saturating_add(room)).is_ok_and(|length| length <= MAX_JOURNAL_BYTES).then_some(bytes))
        };
        let fits = match with(taken)? {
            None if !taken.is_empty() => with(&Taken::every())?,
            fits => fits,
        };
        let too_long = || io::Error::new(io::ErrorKind::InvalidInput, format!("the journal would grow past the {MAX_JOURNAL_BYTES} bytes it holds"));
        self.publish(self.stage(&fits.ok_or_else(too_long)?)?)
    }

    /// The first half of an atomic write ([`config_file::stage`]), with the journal itself untouched.
    fn stage(&self, bytes: &[u8]) -> io::Result<NamedTempFile> {
        config_file::stage(self.folder()?, TEMP_PREFIX, bytes)
    }

    /// The second half: the rename that makes the staged content the journal ([`config_file::publish`]).
    fn publish(&self, staged: NamedTempFile) -> io::Result<()> {
        config_file::publish(staged, &self.file)
    }

    /// Delete the temporary files a write killed before its rename left in the journal's folder, and
    /// those of a killed probe of the volume's rules ([`probe_name`]).
    fn sweep_temporaries(&self, recovery: &mut Recovery) {
        let Ok(folder) = self.folder() else { return };
        for (leftover, error) in config_file::sweep(folder, TEMP_PREFIX) {
            recovery.journal.push(format!("cannot remove the leftover {}: {error}", leftover.display()));
        }
    }
}

impl Pending {
    /// List `outputs`, files the export is about to write, before it writes them. Refused, so the
    /// export must not write them, when one lies outside the container, or is a path a running export
    /// of this process has listed and not ended, or the journal cannot be written: an export that
    /// could be killed unlisted would leave partial files nothing deletes. The refused path holds
    /// whatever entry of the listing ran into it, a path the second export derives as much as one it
    /// was given: an exporter that writes its log beside the output, named from the output's stem,
    /// gives two formats of one name one shared log, and the second export is refused there, for two
    /// writers on one log at once leave it no more defined a file than two writers on one output. The
    /// app waits for the export that holds the log, or writes its outputs under names whose logs
    /// differ; a refused listing wrote nothing, so waiting for the holder costs nothing.
    ///
    /// A file this export has listed already and has written since is finished: its end keeps it,
    /// however the export ends but by a panic. A kill still leaves it to the next start, which deletes it, since the
    /// app was told nothing of it.
    pub(crate) fn list(&mut self, outputs: &[PathBuf]) -> Result<()> {
        if outputs.is_empty() {
            return Ok(());
        }
        // Every look this listing takes at the disk is taken under the journal's lock, which no export
        // of this process can end or list without, so a file another export put up and finished before
        // the record is seen as there, and kept by this export's cancel, kill or failure. Looked at
        // before the lock, it could be nothing yet, and that export could finish it and end, its entry
        // gone, before this one is recorded: nothing would refuse this listing, and its cancel would
        // delete the finished file as its own. A folder's listing answers for every name in it for the
        // whole operation, so a look before the lock would hold that window open for every file of a
        // sequence at once.
        self.holding(|export, state| export.list_held(state, &export.journal.paths(), outputs))
    }

    /// [`Journal::entry_of`] for a file this export lists, or asks for a folder for. Refused as well where it lands
    /// in an own folder of another export, which goes with all it holds. Such a folder is told by its name, which
    /// nothing else draws, as the volume holding it folds names, so one that a journal set aside unread lists is
    /// told too.
    fn entry_of(&self, paths: &Paths, output: &Path) -> Result<Entry> {
        let file = self.journal.entry_of(paths, output, self.export)?;
        let Some(above) = paths.id(&file.path).folders.iter().rposition(|name| own_folders::is_drawn(OsStr::new(name))) else { return Ok(file) };
        let within = Claims::of(paths, from_ref(&file));
        if self.own.iter().any(|folder| within.by(paths, folder)) {
            return Ok(file);
        }
        Err(CraftError::io(format!(
            "the output file {} lies in {}, another export's own folder, which goes with all it holds",
            self.journal.root.join(&file.path).display(),
            self.journal.root.join(under(&file.path, above.saturating_add(1))).display()
        )))
    }

    /// Do `work`, which lists for this export, with the journal held.
    fn holding(&mut self, work: impl FnOnce(&mut Self, &mut Known) -> Result<()>) -> Result<()> {
        let mut known = lock(&KNOWN);
        let state = self.journal.hold(&mut known)?;
        let listed = work(self, state);
        // A process with no export that needs the journal holds no lock.
        if state.idle() {
            known.remove(&self.journal.file);
        }
        listed
    }

    /// Make the export folders of its own beside where `outputs` land ([`crate::export::own_folders`]),
    /// listed in one write of the journal before the first is made, so no kill leaves one unlisted. The same write
    /// says of each file listed already that they are for that the export has left nothing there.
    pub(crate) fn own_folders(&mut self, outputs: &[PathBuf]) -> Result<OwnFolders> {
        let paths = self.journal.paths();
        outputs.iter().try_for_each(|output| self.entry_of(&paths, output).map(drop))?;
        let (folders, chosen) = OwnFolders::chosen(&self.journal.root, outputs, Some(self.listing()))?;
        self.with_own(folders, &chosen)
    }

    /// `folders`, with those `chosen` for them listed and made.
    fn with_own(&mut self, folders: OwnFolders, chosen: &[PathBuf]) -> Result<OwnFolders> {
        let path = |folder: &Path| listable("folder", folder, folder);
        let entry = |folder: &PathBuf| Ok(Entry { path: path(folder)?, kind: Kind::OwnFolder, export: Some(self.export), left: None });
        let entries = chosen.iter().map(entry).collect::<Result<Vec<_>>>()?;
        let covered = folders.covered(&self.journal.root).map(path).collect::<Result<_>>()?;
        self.holding(|export, state| export.make_held(state, entries, covered))?;
        Ok(folders)
    }

    /// The second half of [`Pending::own_folders`], with the journal held: list `folders`, which are for what is
    /// `covered`, then make each.
    fn make_held(&mut self, state: &mut Known, folders: Vec<Entry>, covered: BTreeSet<String>) -> Result<()> {
        let mut running = state.running.clone();
        let taken = self.leave_nothing(state, &self.journal.paths(), &covered, &mut running);
        let listed = [&state.held[..], &running, &state.undelivered, &folders].concat();
        self.journal.list(&listed, running.iter(), &taken)?;
        for folder in folders {
            if let Err(error) = own_folders::make(&self.journal.root, Path::new(&folder.path)) {
                // What stands at a name this export did not make is not its own to remove, so the journal is
                // written without it. Should the disk refuse that too, every later write leaves it out.
                let _ = self.journal.write(&state.entries(), &state.taken);
                return Err(error);
            }
            state.running.push(folder.clone());
            running.push(folder.clone());
            self.own.push(folder.clone());
            self.listed.push(folder);
        }
        (state.running, state.taken) = (running, taken);
        self.covered.extend(covered);
        Ok(())
    }

    /// Say of each file of `entries` that this export lists and that is `covered` by a folder of its own that it has
    /// left nothing there ([`Entry::left`]), but for what an older export left, whose record the entry has taken over
    /// since. Answers what is `taken` with it: where nothing stood as the file was listed, a journal set aside lists
    /// nothing that is there either, so whatever comes is another writer's to it as well.
    fn leave_nothing(&self, state: &Known, paths: &Paths, covered: &BTreeSet<String>, entries: &mut [Entry]) -> Taken {
        let (places, mut empty) = (paths.gathered(covered), Vec::new());
        let has_own = |path: &str| places.holds(&paths.id(path)) || places.holds(&paths.id(&under(path, depth(path).saturating_sub(1))));
        let unsaid = |entry: &&mut Entry| entry.export == Some(self.export) && entry.left.is_none() && matches!(entry.kind, Kind::File(_));
        let files = lock(&self.files);
        for entry in entries.iter_mut().filter(unsaid).filter(|entry| has_own(&entry.path)) {
            let found = files.get(&entry.path).unwrap_or(&entry.kind);
            if *found == Kind::File(None) {
                empty.push(entry.path.clone());
            }
            entry.left = Some(Left::by_an_older(&self.journal.root.join(&entry.path), entry.kind, *found));
        }
        self.journal.with_taken(&state.taken, empty)
    }

    fn listing(&self) -> Listing {
        Listing { journal: self.journal.clone(), export: self.export, files: Arc::clone(&self.files) }
    }

    /// [`Pending::list`] with the journal held, as `state`, its paths told by `paths`, the listing's own.
    fn list_held(&mut self, state: &mut Known, paths: &Paths, outputs: &[PathBuf]) -> Result<()> {
        // A path a running export of this process has listed belongs to that export alone until it
        // ends. Two exports writing one path at once leave no defined file there, and once two exports
        // had listed one path and the one that finished cleared its entry, nothing in the journal could
        // tell whose file the one at the path was: the other's cancel, kill or failure could then
        // delete a file it never wrote, at the time or after a restart. So the second listing is
        // refused here, before any of it is written. An export may list its own path again, and a
        // folder two exports' files each need is listed by both; refused is only a path this listing
        // would put a file, or a folder of its own making, where a running export of another listing
        // has one of its own — one file told as the volume holding them decides ([`PathId`]), so a
        // second export of one file spelt another way is refused exactly as one spelt the same way
        // is. What the others hold is gathered once, each file with whether one of them puts a file
        // there, so a listing of a long sequence looks each of its paths up instead of walking every
        // running entry for each.
        //
        // A running export's writer puts files up as it renders, taking no journal lock, and this
        // call cannot wait the creation out: it holds this journal's lock from its first look to its
        // record while the write lands between the looks. Each listing records its files at their
        // landings, their folders resolved, so two exports' paths of one file in a folder that is
        // there are one spelling, told once, wherever the volume's resolution answers one spelling
        // for each folder. Where it does not — a volume that folds names its resolution keeps as
        // given — the identity waits the creation out: a file carries where its name lies, as each
        // folder above it that is there tells it, beside its numbers, and a path looked at before the
        // file, or a folder of it, was put up shares a dwelling with one looked at after, so a second
        // export of a file that appears between the looks is refused like any other ([`PathId`]).
        // What stays open is a path through a link that is itself made between the looks: before, the
        // link is nowhere and its name lies under the container as spelt; after, it is the folder it
        // reaches, and no folder above both tells the two alike. What is put up after a folder was
        // listed is none the less never deleted for a stale entry, whoever wrote it: the start and
        // the cancel weigh deletions only against the answer their listing gave them, and a name
        // absent from it is nowhere ([`settle`]).
        let mut others = Tellings::default();
        for listed in state.running.iter().filter(|listed| listed.export != Some(self.export)) {
            others.add(&paths.id(&listed.path), matches!(listed.kind, Kind::File(_)), |file, also| *file |= *also);
        }
        let (mut entries, mut seen, mut finished) = (Vec::with_capacity(outputs.len()), BTreeSet::new(), Vec::new());
        for output in outputs {
            let file = self.entry_of(paths, output)?;
            // A file this export has listed already is in the journal, so a kill still deletes what the
            // export wrote there, and listing it again writes nothing: a queue says so of its finished
            // items after a later one failed, often because the disk is full, when the journal could
            // not be rewritten. One that is no longer what it was when first listed is finished.
            if let Some(&first) = lock(&self.files).get(&file.path) {
                if file.kind != first && matches!(file.kind, Kind::File(Some(_))) {
                    finished.push(file.path);
                }
                continue;
            }
            let made = self.journal.made_folders(&file.path, &self.looked, &mut seen, self.export);
            entries.push(file);
            entries.extend(made);
        }
        if entries.is_empty() {
            self.finished.extend(finished);
            return Ok(());
        }
        let clash = entries.iter().find(|entry| others.of(&paths.id(&entry.path)).any(|&file| file || matches!(entry.kind, Kind::File(_))));
        if let Some(entry) = clash {
            return Err(CraftError::io(format!(
                "the output file {} is listed by an export that has not ended, so two exports cannot write it at once",
                self.journal.root.join(&entry.path).display()
            )));
        }
        // What this export found at each file, before a take-over gives the entry an earlier run's
        // record: a partial file that run left is not one this export wrote, so listing it again must
        // not make it a finished one.
        let found: Vec<(String, Kind)> =
            entries.iter().filter(|entry| matches!(entry.kind, Kind::File(_))).map(|entry| (entry.path.clone(), entry.kind)).collect();
        let taken = self.leave_nothing(state, paths, &self.covered, &mut entries);
        let held = handed_over(&state.held, &mut entries, paths);
        let listed: Vec<Entry> = held.iter().cloned().chain(state.exports()).chain(entries.iter().cloned()).collect();
        self.journal.list(&listed, state.running.iter().chain(&entries), &taken)?;
        (state.held, state.taken) = (held, taken);
        state.running.extend(entries.iter().cloned());
        let mut files = lock(&self.files);
        for (path, kind) in found {
            files.entry(path).or_insert(kind);
        }
        drop(files);
        self.finished.extend(finished);
        self.listed.extend(entries);
        self.looked.extend(seen);
        Ok(())
    }

    /// Take back what the export said was finished: after a panic nothing the app held is trusted, so
    /// its end deals with every file it listed as one it did not finish.
    pub(crate) fn distrust_finished(&mut self) {
        self.finished.clear();
    }

    /// The export has finished, and its caller may still be told that it was cancelled: its entries stay
    /// listed, so a kill before the caller has the answer leaves the files to the next start, and they
    /// refuse no later export the paths. [`Pending::clear`] then keeps what it wrote and
    /// [`Pending::remove`] takes it back.
    ///
    /// Each entry says from here on what the export left ([`Entry::left`]), in the journal too, so a start
    /// after a kill tells the export's file from another writer's as a take-back does. Where the export has no folder
    /// of its own that is whatever is at the path now: its work says where it wrote and nothing that tells its file,
    /// so one another writer has put there since the work's last write counts as the export's. A journal that cannot be
    /// written now fails nothing, since the export has finished and its files are whole: this process knows
    /// what they are, and the next write of the journal says it. Until then a kill has the next start take
    /// what is at the paths for the export's, as after a kill while it ran; and [`Pending::clear`], which writes
    /// the journal before the caller hears of the files, fails should it still refuse.
    pub(crate) fn await_delivery(&mut self) {
        let mut known = lock(&KNOWN);
        let Some(state) = known.get_mut(&self.journal.file) else { return };
        let mut ended = state.taken_out(self.export, |_| true);
        let unheard = ended.clone();
        for entry in ended.iter_mut().filter(|entry| matches!(entry.kind, Kind::File(_)) && entry.left.is_none()) {
            entry.left = Some(Left::at(&self.journal.root.join(&entry.path)));
        }
        state.yield_finished(&ended, &self.journal);
        state.outdate_set_aside(&[], &ended, &self.journal);
        state.undelivered.extend(ended);
        if self.journal.write(&state.entries(), &state.taken).is_err() {
            self.unheard = unheard;
        }
        // Last, since removing a folder of many files takes seconds, and what another writer puts at an output
        // meanwhile is to be told from the export's, by a start after a kill too. The journal names one that has
        // gone until it is next written, which a start passes over. One that stays is this export's still: taken back,
        // it may have to keep the folder it lies in listed.
        let own = state.taken_out(self.export, |entry| entry.kind == Kind::OwnFolder);
        let kept = self.journal.deal_with_all(&self.journal.paths(), own, &[], &mut Recovery::default(), |_| self.unheard.is_empty());
        state.undelivered.extend(kept);
    }

    /// Remove the export's entries, because it has ended. When they cannot be cleared they stay
    /// listed until the journal is next written, and a start before that deletes what the export
    /// wrote, finished or not, by the module's table: where that is a file at risk the error says so and the
    /// caller must pass it on rather than answer success.
    pub(crate) fn clear(self) -> Result<()> {
        self.end(Ending::Succeeded, None)
    }

    /// End an export that did not succeed, cancelled or failed: delete what it wrote by the rules a start
    /// deletes by (a file it wrote, its own folders with all they hold, a folder it made that holds nothing
    /// now; a file the module's table lets stay, and a folder it made that holds anything else, stay),
    /// then clear its entries. A file the export listed again once it was finished is its own and stays.
    /// A file the disk will not let go of stays listed for the next start, and the error names it, since the
    /// caller must not hear the export's end alone while a file of the export is still there. A folder the disk
    /// will not remove, which then holds no file the export listed, stays listed for the next start too, and like
    /// entries that cannot be cleared once every file has gone, it is no error.
    ///
    /// One that had finished ([`Pending::await_delivery`]) is taken back by the same rules, but for what
    /// may have come after it. A file a later export has finished is that export's. One another writer has
    /// put in its place stays, and one nobody can tell from such a file stays listed, as one the disk will not
    /// let go of does. One that is still this export's and that a running export lists goes over to that export
    /// with this one's record of what was there before, so it stays if that export finishes it and goes if it
    /// does not.
    pub(crate) fn remove(self) -> Result<()> {
        self.end(Ending::Removed, None)
    }

    /// End an export that did not succeed while work it started may still write: delete nothing now,
    /// since a file deleted under that work could be written again once the export has ended. What it
    /// did not list again as finished stays claimed by `claim`, as running, with the lock, and goes over
    /// to the next start as a killed export's once the claim's last handle drops
    /// ([`crate::export::work_outlives_the_call`]). The files it listed again as finished are its own
    /// and stay, and their entries are cleared as [`Pending::remove`] clears them.
    pub(crate) fn leave(self, claim: &Claim) -> Result<()> {
        self.end(Ending::Left, Some(claim))
    }

    fn end(self, ending: Ending, claim: Option<&Claim>) -> Result<()> {
        let listing = self.listing();
        let Self { journal, listed, finished, export, unheard, .. } = self;
        if listed.is_empty() {
            return Ok(());
        }
        let mut known = lock(&KNOWN);
        let uncleared = |named: &[&Entry], error: String| {
            // A start removes a folder only once it holds nothing, so only the files are named.
            let first = named.first().map_or_else(PathBuf::new, |entry| journal.root.join(&entry.path));
            let more = named.len().saturating_sub(1);
            CraftError::io(format!(
                "the export ended but its entries in the pending-export journal {} could not be cleared, so the next start may delete {}{}: copy what it wrote elsewhere first ({error})",
                journal.file.display(),
                first.display(),
                if more == 0 { String::new() } else { format!(" and {more} more") }
            ))
        };
        let is_file = |entry: &&Entry| matches!(entry.kind, Kind::File(_));
        let state = journal.hold(&mut known).map_err(|error| uncleared(&listed.iter().filter(is_file).collect::<Vec<_>>(), error.to_string()))?;
        // While the claim's handles live their writer has not said it ended: the entries it did not list
        // again as finished stay in the running list, holding their paths and the lock on as the export's
        // own listing held them, until the claim's last handle drops ([`Claim`]).
        let claimed = ending == Ending::Left;
        // Whether it had finished, so another export may have listed or finished what it made since.
        let awaited = state.undelivered.iter().any(|entry| entry.export == Some(export));
        // As the journal holds them now, and not as they were listed: an earlier export taken back since
        // hands a running one its record of a file, and a later one that finished has its files.
        let mine = state.taken_out(export, |entry| !claimed || finished.contains(&entry.path));
        // What the export leaves at its paths as its own: all it wrote but its own folders when it succeeded, and
        // otherwise the files it said were finished.
        let (kept, mut unfinished): (Vec<Entry>, Vec<Entry>) =
            mine.into_iter().partition(|entry| entry.kind != Kind::OwnFolder && (ending == Ending::Succeeded || finished.contains(&entry.path)));
        state.yield_finished(&kept, &journal);
        let kept: Vec<&Entry> = kept.iter().filter(is_file).collect();
        let paths = journal.paths();
        if awaited && !unfinished.is_empty() {
            let needed = Claims::of(&paths, &state.exports().collect::<Vec<_>>());
            unfinished = handed_over(&unfinished, &mut state.running, &paths);
            // A folder the files of another export lie in was there when that export listed them, so
            // no end of it removes the folder: it waits for a start.
            state.held.extend(unfinished.extract_if(.., |entry| entry.kind == Kind::Folder && needed.by(&paths, entry)));
        }
        // The entry of one of its files in a journal set aside unread could not be taken over as the export
        // listed it: the record has the start that reads that journal hand it over now.
        state.outdate_set_aside(&kept, &unfinished, &journal);
        let mut removal = Recovery::default();
        // Whether the journal lists the files dealt with here no more.
        let mut dealt = false;
        let mut held = journal.deal_with_all(&paths, unfinished, &state.running, &mut removal, |still| {
            dealt = journal.write(&[state.entries(), still].concat(), &state.taken).is_ok();
            dealt
        });
        // Whether the disk would not let go of a file the export wrote and did not finish.
        let file_held = held.iter().any(|entry| is_file(&entry));
        // What stays is no export's any more, which tells the start that removes an own folder that none was stopped.
        held.iter_mut().for_each(|entry| entry.export = None);
        state.held.extend(held);
        if let Some(claim) = claim {
            *lock(&claim.settling) = Some(listing);
        }
        let written = journal.write(&state.entries(), &state.taken);
        // The process's last export with the journal has ended: the lock goes, and another process may
        // take the journal.
        if state.idle() {
            known.remove(&journal.file);
        }
        // The files are dealt with before the folders, so a file the disk kept is the first failure. A
        // folder the disk would not remove holds no file the export listed by then, since one that holds
        // a file the disk kept is held with it unremoved, so it stays listed for the next start and
        // is no reason on its own to answer anything but the export's end.
        let refused = removal.failed.first().filter(|_| file_held).map(|(path, why)| {
            CraftError::io(format!(
                "{} could not be removed ({why}){}, so they stay listed in the pending-export journal and the next start tries again",
                path.display(),
                match removal.failed.len().saturating_sub(1) {
                    0 => String::new(),
                    more => format!(", nor {more} more"),
                }
            ))
        });
        // Entries left in the journal matter only for a file that is to stay: the next start would
        // delete it. That is each file the export keeps that is its own by the entry, and where the journal never
        // heard what the finished export left ([`Pending::await_delivery`]), any other writer's file too that the
        // entry's record of what was there before does not describe. With none of those they name paths that are
        // empty now, which a later export that lists them takes over, what the export leaves for the next
        // start to delete, or files a later export finished, whose caller hears of them, and the export's
        // own end is the answer. So it is where the journal was written without them before the own folders went.
        let doomed = |entry: &&Entry| match (entry.kind, Left::at(&journal.root.join(&entry.path))) {
            (Kind::File(found), Left::File(now)) => wrote(found, entry.left, now),
            // No word that the file has gone, and the next start may well find it. One it would leave there is
            // named too, since a warning too many costs nobody a file.
            (Kind::File(_), Left::Unread) => true,
            _ => false,
        };
        let unclearable = written.err().filter(|_| !dealt).and_then(|error| {
            let named: Vec<&Entry> = if unheard.is_empty() { kept } else { unheard.iter().collect() }.into_iter().filter(doomed).collect();
            (!named.is_empty()).then(|| uncleared(&named, error.to_string()))
        });
        match (refused, unclearable) {
            (Some(refused), Some(unclearable)) => Err(refused.and_left(&unclearable)),
            (Some(only), None) | (None, Some(only)) => Err(only),
            (None, None) => Ok(()),
        }
    }
}

/// `below`, the path the `subject` `named` is listed by, as the journal's JSON holds it.
fn listable(subject: &str, named: &Path, below: &Path) -> Result<String> {
    let refused = || CraftError::io(format!("the {subject} {} cannot be listed in the pending-export journal: its path is not UTF-8", named.display()));
    below.to_str().map(str::to_string).ok_or_else(refused)
}

impl Entry {
    /// The file entry a journal's JSON holds, or none for one that is not an entry.
    fn file_from(value: &Value) -> Option<Self> {
        let left = match value.get(LEFT) {
            None => None,
            Some(left) => Some(Left::from_value(left)?),
        };
        Some(Self { path: path_from(value)?, kind: Kind::File(Stamp::from_fields(value)?), export: listed_by(value)?, left })
    }

    /// The folder entry a journal's JSON holds, of the kind its list has, or none for one that is not an
    /// entry.
    fn folder_from(value: &Value, kind: Kind) -> Option<Self> {
        Some(Self { path: path_from(value)?, kind, export: listed_by(value)?, left: None })
    }

    fn to_value(&self) -> Value {
        let mut fields = named(&self.path);
        if let Some(export) = self.export {
            fields.insert(EXPORT.to_string(), Value::from(export));
        }
        if let Kind::File(Some(found)) = self.kind {
            fields.extend(found.fields());
        }
        if let Some(left) = self.left {
            fields.insert(LEFT.to_string(), left.to_value());
        }
        Value::Object(fields)
    }
}

impl Left {
    /// What is at `path` now, for the export that has just finished there.
    fn at(path: &Path) -> Self {
        match found_at(path, false) {
            Ok(None) => Self::Nothing,
            Ok(Some(now)) => Self::File(Written::of(&now)),
            Err(_) => Self::Unread,
        }
    }

    /// What an older export left at `path`, for an export with a folder of its own that takes over its entry, which
    /// says `before`, and `found` that there as it listed the path. It may be half a file, which the older one would
    /// have deleted, so it is this one's to delete now; another writer's file that has come since is not.
    fn by_an_older(path: &Path, before: Kind, found: Kind) -> Self {
        if found == before {
            return Self::Nothing;
        }
        match Self::at(path) {
            Self::File(now) if found != Kind::File(Some(now.stamp)) => Self::Nothing,
            left => left,
        }
    }

    /// Whether what it says was left is `now`, what is there.
    fn is(self, now: Self) -> bool {
        match (self, now) {
            (Self::File(left), Self::File(now)) if left.changed == UNMOVED => left == Written { changed: UNMOVED, ..now },
            (left, now) => left == now,
        }
    }

    /// What an entry's JSON holds under [`LEFT`], or none for what is no such thing.
    fn from_value(value: &Value) -> Option<Self> {
        match value.as_str() {
            Some(NOTHING) => Some(Self::Nothing),
            Some(UNREAD) => Some(Self::Unread),
            Some(_) => None,
            None => {
                Some(Self::File(Written { number: value.get(FILE)?.as_u64()?, stamp: Stamp::from_fields(value)??, changed: value.get(CHANGED)?.as_i64()? }))
            }
        }
    }

    fn to_value(self) -> Value {
        match self {
            Self::Nothing => Value::from(NOTHING),
            Self::Unread => Value::from(UNREAD),
            Self::File(Written { number, stamp, changed }) => {
                let file = [(FILE.to_string(), Value::from(number)), (CHANGED.to_string(), Value::from(changed))];
                Value::Object(file.into_iter().chain(stamp.fields()).collect())
            }
        }
    }
}

impl Written {
    fn of(file: &fs::Metadata) -> Self {
        use std::os::unix::fs::MetadataExt;
        Self { number: file.ino(), stamp: Stamp::of(file), changed: file.ctime().saturating_mul(1_000_000_000).saturating_add(file.ctime_nsec()) }
    }
}

/// Which export an entry's JSON names as having listed it: none when it names no [`EXPORT`], as an
/// entry a journal written before identities left, and no entry at all when it names something that
/// is no export's number.
fn listed_by(value: &Value) -> Option<Option<u64>> {
    match value.get(EXPORT) {
        None => Some(None),
        Some(export) => export.as_u64().map(Some),
    }
}

/// The path an entry's JSON names, or none for one that names none.
fn path_from(value: &Value) -> Option<String> {
    Some(value.get(PATH)?.as_str()?.to_string())
}

/// The JSON of an entry that names `path` and nothing more.
fn named(path: &str) -> Map<String, Value> {
    Map::from_iter([(PATH.to_string(), Value::from(path))])
}

impl Stamp {
    pub(crate) fn of(file: &fs::Metadata) -> Self {
        let modified = file.modified().ok().and_then(|time| time.duration_since(UNIX_EPOCH).ok()).and_then(|since| u64::try_from(since.as_nanos()).ok());
        Self { bytes: file.len(), modified }
    }

    /// The stamp the JSON `value` holds, `Some(None)` when it holds none, or none for what is no stamp.
    fn from_fields(value: &Value) -> Option<Option<Self>> {
        match (value.get(BYTES), value.get(MODIFIED)) {
            (None, None) => Some(None),
            (Some(bytes), modified) => {
                let modified = match modified {
                    None => None,
                    Some(modified) => Some(modified.as_u64()?),
                };
                Some(Some(Self { bytes: bytes.as_u64()?, modified }))
            }
            (None, Some(_)) => None,
        }
    }

    /// The JSON fields that hold it.
    fn fields(self) -> impl Iterator<Item = (String, Value)> {
        let bytes = (BYTES.to_string(), Value::from(self.bytes));
        iter::once(bytes).chain(self.modified.map(|modified| (MODIFIED.to_string(), Value::from(modified))))
    }
}

/// Deal with the listed file at `target`, a path inside the container whose own name is not
/// followed: leave it when it is missing or is still the file `found` describes, delete it when
/// the export wrote it, and refuse anything that is not a regular file. `absent` says the folder it
/// lies in has been listed for this operation and holds nothing of the name, which is the same answer
/// as looking at the name and finding nothing.
///
/// Where `left` says what the export left there, that very file alone is the export's to delete: another one is a
/// file nobody listed, or stands for good where an earlier one did. The look and the removal are two calls of the
/// system, since it has none that removes a name only while it is a given file: a file another writer puts there
/// in the moment between the two goes. Moved aside first and looked at there, it would be gone from its path for
/// a moment in every case, and for good after a kill.
fn settle(target: &Path, found: Option<Stamp>, left: Option<Left>, absent: bool) -> std::result::Result<Settled, Refusal> {
    let Some(now) = found_at(target, absent)? else { return Ok(Settled::Absent) };
    let kind = now.file_type();
    if !kind.is_file() {
        return Err(Refusal::NotAFile(what_is(kind)));
    }
    let now = Written::of(&now);
    if wrote(found, left, now) {
        return fs::remove_file(target).map(|()| Settled::Removed).map_err(|error| Refusal::Disk(error.to_string()));
    }
    match left {
        _ if found == Some(now.stamp) => Ok(Settled::Untouched),
        Some(Left::Unread) => Err(Refusal::Disk(UNTOLD.to_string())),
        Some(Left::Nothing) if found.is_some() => Ok(Settled::Untouched),
        _ => Ok(Settled::Absent),
    }
}

/// Whether `now`, the file at the path of an entry that says `found` and `left`, is one its export wrote there,
/// which goes unless that export succeeds.
fn wrote(found: Option<Stamp>, left: Option<Left>, now: Written) -> bool {
    found != Some(now.stamp) && left.is_none_or(|left| left.is(Left::File(now)))
}

/// Deal with the listed folder at `target`, a path inside the container whose own name is not
/// followed: remove it when it is a folder that holds nothing, leave it when it holds anything, and
/// refuse anything that is not a folder. The system's removal of a folder removes only an empty one
/// and never follows a link at its name, so nothing a folder holds, or a link reaches, is touched
/// even if the folder changed since it was looked at. `absent` is as in [`settle`].
fn settle_folder(target: &Path, absent: bool) -> std::result::Result<Settled, Refusal> {
    let Some(now) = found_at(target, absent)? else { return Ok(Settled::Absent) };
    let kind = now.file_type();
    if !kind.is_dir() {
        return Err(Refusal::NotAFolder(what_is(kind)));
    }
    match fs::remove_dir(target) {
        Ok(()) => Ok(Settled::Removed),
        // POSIX lets `rmdir` answer a folder that holds anything with either error.
        Err(error) if matches!(error.kind(), io::ErrorKind::DirectoryNotEmpty | io::ErrorKind::AlreadyExists) => Ok(Settled::Untouched),
        Err(error) => Err(Refusal::Disk(error.to_string())),
    }
}

/// What is at `target` now, its own name not followed, or `None` when nothing is: a folder of its
/// path that is now a file holds nothing either. When the folder of the name has been listed for this
/// operation and holds nothing of it (`absent`), the disk is not asked again.
fn found_at(target: &Path, absent: bool) -> std::result::Result<Option<fs::Metadata>, Refusal> {
    if absent {
        return Ok(None);
    }
    match fs::symlink_metadata(target) {
        Err(error) if matches!(error.kind(), io::ErrorKind::NotFound | io::ErrorKind::NotADirectory) => Ok(None),
        Err(error) => Err(Refusal::Disk(error.to_string())),
        Ok(now) => Ok(Some(now)),
    }
}

/// What a start found at a listed path, as its refusal names it.
fn what_is(kind: fs::FileType) -> &'static str {
    if kind.is_symlink() {
        "a symbolic link"
    } else if kind.is_dir() {
        "a folder"
    } else if kind.is_file() {
        "a file"
    } else {
        "neither a file nor a folder"
    }
}

/// How many names deep `path` (an entry's, below the container) lies.
fn depth(path: &str) -> usize {
    Path::new(path).components().count()
}

/// Hand `listing` the held entries of the files it lists again, and answer the entries still held:
/// the one rule by which a later listing of a file takes an earlier entry of it over, whether that
/// entry is held or set aside ([`still_set_aside`]). A file a start or a cancelled export could not
/// delete stays listed for the next start, which deletes whatever is at its path then unless it is
/// still the file that was there before that export; an export that lists the path again would
/// otherwise have the finished file it writes there deleted. So the new entry takes the held one's
/// place, with the file that was there before the export that left it, and where it says that its own
/// export left nothing, with what that one did ([`Left::by_an_older`]): what is at the path is deleted
/// only if this export does not succeed, and the file it finishes is kept. The file a listing lists
/// again is told as the volume holding it says, not by the spelling either entry carries
/// ([`PathId`]), so one file left by an earlier export is taken over however the new export spells
/// its path.
fn taken_over(held: &[Entry], listing: &mut [Entry], paths: &Paths) -> Vec<Entry> {
    let is_file = |entry: &Entry| matches!(entry.kind, Kind::File(_));
    // Each file's held entries are told once, and each entry of the listing looks its file up, so a
    // long listing over a long held list costs no more than the two of them. The first held entry of
    // a file is the oldest, the nearest to what was there before any export wrote it.
    let mut oldest = Tellings::default();
    for (at, entry) in held.iter().enumerate().filter(|(_, entry)| is_file(entry)) {
        oldest.add(&paths.id(&entry.path), (at, entry.kind), |_, _| {});
    }
    if oldest.is_empty() {
        return held.to_vec();
    }
    let mut listed_again = Tellings::default();
    for listed in listing.iter_mut().filter(|listed| is_file(listed)) {
        let id = paths.id(&listed.path);
        // A file may be one with held entries that are not one with each other — told by its numbers
        // with one, by where its name lies with another — and the oldest of them is what was there
        // before any export wrote it.
        if let Some(&(_, older)) = oldest.of(&id).min_by_key(|(at, _)| *at) {
            // Anything else it says stays true: the half file of one older still, or the export's own file, named and
            // about to be moved here.
            if listed.left == Some(Left::Nothing) {
                listed.left = Some(Left::by_an_older(&paths.root.join(&listed.path), older, listed.kind));
            }
            listed.kind = older;
            listed_again.add(&id, (), |_, _| {});
        }
    }
    held.iter().filter(|entry| !(is_file(entry) && listed_again.holds(&paths.id(&entry.path)))).cloned().collect()
}

/// [`taken_over`] by exports that have not ended, whose end may yet delete what is at the path by the record
/// it is handed. So the entry of an export that finished ([`Entry::left`]) hands its record over only while
/// the file is still the one that export left. For another writer's file the listing's own record stands and
/// the entry goes, and an entry whose file nobody can tell from such a one stays: beside the listing's own it
/// deletes only that export's file, or none.
fn handed_over(held: &[Entry], listing: &mut [Entry], paths: &Paths) -> Vec<Entry> {
    if held.iter().all(|entry| entry.left.is_none()) {
        return taken_over(held, listing, paths);
    }
    let listed = Claims::of(paths, listing);
    let (mut yielding, mut untold) = (Vec::new(), Vec::new());
    for entry in held {
        let left = entry.left.filter(|_| listed.by(paths, entry)).map(|left| (left, Left::at(&paths.root.join(&entry.path))));
        match left {
            Some((Left::Unread, _) | (_, Left::Unread)) => untold.push(entry.clone()),
            Some((left, now)) if !left.is(now) => {}
            _ => yielding.push(entry.clone()),
        }
    }
    let mut still = taken_over(&yielding, listing, paths);
    still.extend(untold);
    still
}

/// What the journals set aside list (`set_aside`) that is still theirs to deal with. Each entry of a
/// file `taken` names, which an export has written or a start has dealt with while a journal waited set
/// aside, is handed to that export by the rule a later listing takes an entry over by, and is theirs
/// no more: what was there before that export is gone, so the older record says nothing of what is
/// there now. The record says nothing of when, so an entry listed after such an export, in a journal
/// set aside in its turn, yields too, and a partial file its killed run wrote there is left: a file
/// left costs no work, while one deleted may be a finished one. An entry that says what its export left
/// ([`Entry::left`]) deletes that very file and no other, and the record beside it may be the
/// export's own, so it yields to what the other journals record alone. Once those hold every file,
/// for want of room to name them or after a journal that is no journal, none of these files is deleted; their
/// folders are still removed once they hold nothing, which costs no file. The start says which files
/// yielded and why, naming them below `root`. `taken` gains what the set-aside journals recorded too,
/// kept for a start that reads one of them again because the disk would not remove it.
fn still_set_aside(set_aside: Vec<Contents>, taken: &mut Taken, root: &Path, paths: &Paths, recovery: &mut Recovery) -> Vec<Entry> {
    // The entries that say what their export left and that no other journal's record outdates, and the rest.
    let (mut told, mut entries) = (Vec::new(), Vec::new());
    for (at, journal) in set_aside.iter().enumerate() {
        let mut elsewhere = taken.clone();
        set_aside.iter().enumerate().filter(|(other, _)| *other != at).for_each(|(_, other)| elsewhere.merge(other.taken.clone()));
        let yields = elsewhere.yields(paths);
        let (stands, rest): (Vec<Entry>, Vec<Entry>) = journal.entries.iter().cloned().partition(|entry| entry.left.is_some() && !yields(&entry.path));
        told.extend(stands);
        entries.extend(rest);
    }
    set_aside.into_iter().for_each(|journal| taken.merge(journal.taken));
    let yields = taken.yields(paths);
    let yielding: BTreeSet<String> =
        entries.iter().filter(|entry| matches!(entry.kind, Kind::File(_)) && yields(&entry.path)).map(|entry| entry.path.clone()).collect();
    if let Some(first) = yielding.first() {
        let files = format!(
            "{}{}",
            root.join(first).display(),
            match yielding.len().saturating_sub(1) {
                0 => String::new(),
                more => format!(" and {more} more files"),
            }
        );
        recovery.journal.push(if taken.every {
            format!(
                "an export may have ended at any file the set-aside journals list while they waited, since more than {MAX_TAKEN} files were exported or dealt with meanwhile, the journal had no room for their names or a journal was no journal, so none of them is deleted: {files}"
            )
        } else {
            format!("the set-aside journals' entries of {files} yield to the exports that wrote them or the start that dealt with them while they waited, so none is deleted for those entries")
        });
    }
    // Those that wrote or dealt with those files, as the later listing.
    let mut ended: Vec<Entry> = yielding.into_iter().map(|path| Entry { path, kind: Kind::File(None), export: None, left: None }).collect();
    let mut still = taken_over(&entries, &mut ended, paths);
    still.extend(told);
    still
}

#[cfg(test)]
pub(crate) mod tests {
    mod earlier_files;
    mod own_folders;

    use super::*;
    use crate::app::CraftApp;
    use crate::cancel::CancelToken;
    use crate::engine::{Engine, Message, PreviewTurn};
    use crate::gpu::{GpuChoice, Platform};
    use crate::testing::{Arrives, DEADLINE, Gate, Scripted as ScriptedSurface, eventually};
    use serde_json::json;
    use std::fs::File;
    use std::io::{Read, Write};
    use std::sync::Arc;
    use std::sync::mpsc;
    use std::thread;
    use tempfile::TempDir;

    type Test = std::result::Result<(), Box<dyn std::error::Error>>;

    /// Whether two tellings name one file, asked as every comparison in the journal asks it: of the
    /// tellings gathered, here the one ([`Tellings`]).
    fn one_file(one: &PathId, other: &PathId) -> bool {
        let mut gathered = Tellings::default();
        gathered.add(one, (), |_, _| {});
        gathered.holds(other)
    }

    /// The disk is asked of a sequence's folder once and of no file the folder does not hold, and a file it does
    /// hold is looked at as itself, never resolved through every folder above it again: so the listing of a
    /// sequence costs its files and not the folders above them, which is what lets an export of thousands of files
    /// start, and be cancelled, in the time its files take. The answers tell it, and no clock: once the first file
    /// is listed, a link stands in the folder's place, to one outside the container that holds a file of every
    /// name. A file whose folder is asked again is refused there, and one that is looked at is found.
    #[cfg(unix)]
    #[test]
    fn the_listing_of_a_sequence_asks_its_folder_once_not_of_every_file() -> Test {
        let names: Vec<String> = (0..100).map(|frame| format!("frame_{frame:05}.png")).collect();
        for there in ["nothing", "the folder", "its files"] {
            let sand = Sandbox::new()?;
            let folder = sand.folders.container.join("seq");
            for name in &names {
                fs::write(sand.outside.join(name), b"a file out of the container")?;
                if there == "its files" {
                    sand.put(&format!("seq/{name}"), b"an earlier frame");
                }
            }
            if there == "the folder" {
                fs::create_dir(&folder)?;
            }
            let files: Vec<PathBuf> = names.iter().map(|name| folder.join(name)).collect();
            let mut export = sand.journal().pending();
            export.holding(|export, state| {
                let paths = export.journal.paths();
                export.list_held(state, &paths, &files[..1])?;
                fs::rename(&folder, sand.outside.join("before")).ok();
                std::os::unix::fs::symlink(&sand.outside, &folder).unwrap();
                export.list_held(state, &paths, &files[1..])
            })?;
            let found: Vec<bool> = export.listed.iter().filter(|entry| entry.kind != Kind::Folder).map(|entry| entry.kind != Kind::File(None)).collect();
            assert_eq!(found, vec![there == "its files"; names.len()], "{there} was there");
        }
        Ok(())
    }

    /// A listing of many files in a folder of the export's own, which its writer fills once a long sequence is listed,
    /// takes about as long as one beside it: a file there does not ask every file of the sequence whether that one is
    /// the folder. Both are measured here, one after the other, since two tests would slow each other.
    #[test]
    fn a_listing_in_an_own_folder_asks_no_file_of_a_sequence_whether_it_is_the_folder() -> Test {
        // The faster of two, so a pause of the machine's own does not count against it.
        let (inside, beside) = (listing_after_a_sequence(true)?.min(listing_after_a_sequence(true)?), listing_after_a_sequence(false)?);
        assert!(inside <= beside * 4, "after a sequence, as many files again cost {inside:?} in the export's own folder and {beside:?} in any other");
        Ok(())
    }

    /// The time a listing takes that follows one of a long sequence and has as many files, `inside` the export's own
    /// folder or in one that is no export's.
    fn listing_after_a_sequence(inside: bool) -> std::result::Result<std::time::Duration, Box<dyn std::error::Error>> {
        /// Enough that asking each file for each other outweighs what else a listing does many times over.
        const FILES: usize = 40_000;
        let sand = Sandbox::new()?;
        let frames = |folder: &Path| (0..FILES).map(|frame| folder.join(format!("frame_{frame:05}.png"))).collect::<Vec<_>>();
        let sequence = frames(&sand.folders.container.join("sequence"));
        let mut export = sand.journal().pending();
        export.list(&sequence)?;
        let own = export.own_folders(&sequence)?.of(&sequence[0]).ok_or("the export has no folder of its own")?.to_path_buf();
        let more = frames(&if inside { own } else { sand.folders.container.join("beside") });
        let then = std::time::Instant::now();
        export.list(&more)?;
        let took = then.elapsed();
        export.clear()?;
        println!("{FILES} files after as many, in the export's own folder: {inside}: {took:?}");
        Ok(took)
    }

    /// A folder's listing, taken once for an operation, answers for every name it lacks for the whole
    /// of it: such a name is told absent without a look of its own, so a sequence of thousands of names
    /// in one folder costs the disk one listing. A name it holds, folded as the folder's volume folds
    /// names, is looked at as itself, so another spelling of a file the volume holds as one is that
    /// file; and a listing in which two names fold alike, as they do under the reading a volume whose
    /// rules were never read is given, says nothing of any name, each of which is then looked at.
    #[test]
    fn a_folders_listing_answers_for_the_names_it_lacks_and_folds_the_names_it_holds() -> Test {
        let sand = Sandbox::new()?;
        sand.put("out/there.png", b"a file");
        let paths = sand.journal().paths();
        assert!(!paths.absent("out/there.png"), "a name the folder holds was told absent");
        assert!(paths.absent("out/missing.png"), "a name the folder's listing lacks was not told absent by it");
        sand.put("out/later.png", b"put up after the folder was listed");
        assert!(paths.absent("out/later.png"), "one operation listed the folder again, or asked the disk of a name its listing lacks");
        assert!(!sand.journal().paths().absent("out/later.png"), "the next operation did not list the folder for itself");
        for (spelt, other) in spellings_folding_to_one(&sand) {
            let (spelt, other) = (format!("out/{spelt}"), format!("out/{other}"));
            sand.put(&spelt, b"one file, two spellings");
            let paths = sand.journal().paths();
            assert!(!paths.absent(&other) && one_file(&paths.id(&other), &paths.id(&spelt)), "{other} was not told as the file {spelt} its volume holds it as");
        }
        // Under the reading that folds case, these two are one name; only a volume that keeps them
        // apart holds both, and there no name is told by a listing that cannot tell them apart.
        sand.put("apart/Apart.png", b"one");
        sand.put("apart/APART.png", b"two");
        if fs::read_dir(sand.folders.container.join("apart"))?.count() == 2 {
            let unread = Paths::with(&sand.journal().root, None);
            assert!(!unread.absent("apart/missing.png"), "a listing whose names fold alike answered for a name it lacks");
            for folder in ["apart/one", "apart/ONE"] {
                fs::create_dir(sand.folders.container.join(folder))?;
            }
            let unread = Paths::with(&sand.journal().root, None);
            assert!(!unread.one_place("apart/one/card.mp4", "apart/ONE/card.mp4"), "two folders were told as one place");
        }
        Ok(())
    }

    /// An output whose folder the volume will not resolve refuses the listing in words that name the
    /// folder as the folder it is, since it is the folder that was asked of the disk.
    #[cfg(unix)]
    #[test]
    fn an_output_whose_folder_cannot_be_resolved_is_refused_naming_its_folder() -> Test {
        let sand = Sandbox::new()?;
        if !permissions_hold(&sand)? {
            return Ok(());
        }
        let locked = sand.folders.container.join("locked");
        fs::create_dir_all(locked.join("sub"))?;
        set_mode(&locked, 0o000)?;
        let refused = sand.journal().pending().list(&[locked.join("sub/frame.png")]);
        set_mode(&locked, 0o700)?;
        let folder = locked.join("sub");
        assert_eq!(refused, Err(CraftError::io(format!("cannot resolve the output file's folder {}: Permission denied (os error 13)", folder.display()))));
        Ok(())
    }

    /// A file another export finishes while a listing waits for the journal is seen by that listing as
    /// the file it is: every look the listing takes is taken under the journal's lock, so the export
    /// that finished it could not end between the listing's look and its record, and the listing's
    /// cancel, or the start after its kill, keeps the file as a finished file it never reached. Looked
    /// at before the lock, the name was nothing yet, and the cancel or the start deleted the finished
    /// file as one the listing's export had written.
    #[test]
    fn a_file_finished_while_a_listing_waits_for_the_journal_outlives_the_listings_end() -> Test {
        for cancelled in [true, false] {
            let sand = Sandbox::new()?;
            // The folder holds something already, so its listing is what tells the name.
            sand.put("out/earlier.png", b"an earlier file");
            let journal = sand.journal();
            let late = sand.folders.container.join("out/late.png");
            let held = lock(&KNOWN);
            let listing = {
                let (late, mut export) = (late.clone(), journal.pending());
                thread::spawn(move || export.list(&[late]).map(|()| export))
            };
            // Time for a listing that looks before it takes the lock to have looked.
            thread::sleep(std::time::Duration::from_millis(300));
            fs::write(&late, b"finished by another export")?;
            drop(held);
            let export = listing.join().map_err(|_| "the listing panicked")??;
            match cancelled {
                true => export.remove()?,
                false => {
                    export.killed();
                    sand.start()?;
                }
            }
            assert_eq!(
                fs::read(&late).ok().as_deref(),
                Some(&b"finished by another export"[..]),
                "the file finished while the listing waited was deleted by the listing's {}",
                if cancelled { "cancel" } else { "kill" }
            );
        }
        Ok(())
    }

    /// One export's listing holds the journal only while it lists, so the rest of the app is answered
    /// between two of its listings: while the first export is held by the test, part of its sequence
    /// listed and the rest still to come, another export's own listing is answered, its progress reports
    /// are answered, its cancel is answered, and its end takes back what it listed; the first then lists
    /// the rest and ends as it would have. Each is proven by arriving while the first export is held,
    /// never by how long it took, so a slow machine slows the test without failing it, while a listing
    /// that waits for the other export's run never arrives while it is held.
    #[test]
    fn another_export_while_another_lists_its_files() -> Test {
        let sand = Sandbox::new()?;
        let sequence: Vec<PathBuf> = (0..4).map(|frame| sand.folders.container.join(format!("seq/frame_{frame:05}.png"))).collect();
        let (first, rest) = sequence.split_at(2);
        let (first, rest) = (first.to_vec(), rest.to_vec());
        let held = Arc::new(Gate::default());
        let holding = held.clone();
        let (let_go, released) = mpsc::channel::<()>();
        // Both engines start before either export runs: a start, and a start while another export
        // holds the journal's file lock, are questions of their own.
        let long_engine = sand.start_running(Box::new(move |_, list_outputs| {
            list_outputs(&first)?;
            holding.open();
            // Held until the test lets it go on, with no timer of its own: the test lets it go before it
            // judges anything, and a test that ended first has dropped the sender, which lets it go too.
            assert!(released.recv().is_ok(), "the test ended without letting the first export list the rest of its sequence");
            list_outputs(&rest)?;
            Ok(Value::Null)
        }))?;
        let mine = sand.folders.container.join("other/frame.png");
        let own_listing = Arc::new(Gate::default());
        let listed_mine = own_listing.clone();
        let reports = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let told = reports.clone();
        let short_engine = sand.start_running(Box::new(move |on_progress, list_outputs| {
            list_outputs(std::slice::from_ref(&mine))?;
            listed_mine.open();
            while on_progress(1, 10, None) {
                told.fetch_add(1, Ordering::SeqCst);
                thread::sleep(std::time::Duration::from_millis(20));
            }
            Err(CraftError::Cancelled)
        }))?;
        let long_thread = thread::spawn(move || long_engine.request_with_progress("export", Value::Null, |_, _, _| {}, &CancelToken::new()));
        assert!(held.wait(), "the first export never listed the first part of its sequence");
        let short_cancel = CancelToken::new();
        let ask_short = short_cancel.clone();
        let (answered, answer) = mpsc::channel();
        let short_thread = thread::spawn(move || {
            let _ = answered.send(short_engine.request_with_progress("export", Value::Null, |_, _, _| {}, &short_cancel));
        });
        // While the first export is held, each of these is awaited once the one before it has arrived;
        // the first is let go before anything is judged, so every thread ends whatever came.
        let own_listed = own_listing.wait();
        let reported = own_listed && eventually(|| reports.load(Ordering::SeqCst) >= 1);
        ask_short.cancel();
        let ended = if reported { answer.within(DEADLINE) } else { None };
        let listed_while_held = fs::read_to_string(sand.file()).unwrap_or_default();
        // An export that has ended already has nothing left to let go of.
        let _ = let_go.send(());
        let long_answer = long_thread.join().map_err(|_| "the first export panicked")?;
        assert!(own_listed, "the other export's own listing was not answered while the first export was held between two listings of its sequence");
        assert!(reported, "the other export heard no progress report of its own while the first export was held");
        assert_eq!(ended, Some(Err(CraftError::Cancelled)), "the other export's cancel was not answered while the first export was held");
        assert!(
            !listed_while_held.contains("other/frame.png") && listed_while_held.contains("seq/frame_00001.png"),
            "the other export's end did not take back what it listed, or took the first export's entries with it, while the first was held: {listed_while_held}"
        );
        assert!(long_answer.is_ok(), "the listing export failed: {long_answer:?}");
        short_thread.join().map_err(|_| "the other export panicked")?;
        assert!(!sand.file().exists(), "an export that ended while another listed left its entries in the journal");
        Ok(())
    }

    /// An export the test writes: it gets the progress callback and the lister an app's export gets.
    type Script = Box<dyn FnMut(&mut dyn FnMut(u64, u64, Option<f64>) -> bool, &mut dyn FnMut(&[PathBuf]) -> Result<()>) -> Result<Value> + Send>;

    /// An app whose export is the test's script.
    struct Scripted(Script);

    impl Scripted {
        /// An app whose start is all a test looks at.
        fn idle() -> Self {
            Self(Box::new(|_, _| Ok(Value::Null)))
        }
    }

    impl CraftApp for Scripted {
        fn request(&mut self, _method: &str, _params: Value) -> Result<Value> {
            Ok(Value::Null)
        }

        fn request_with_progress(
            &mut self,
            _method: &str,
            _params: Value,
            on_progress: &mut dyn FnMut(u64, u64, Option<f64>) -> bool,
            list_outputs: &mut dyn FnMut(&[PathBuf]) -> Result<()>,
        ) -> Result<Value> {
            (self.0)(on_progress, list_outputs)
        }
    }

    /// An app's folders under a scratch root, with `outside` a folder beside the container.
    struct Sandbox {
        root: TempDir,
        folders: Folders,
        outside: PathBuf,
    }

    impl Sandbox {
        fn new() -> std::result::Result<Self, io::Error> {
            let root = TempDir::new()?;
            let sand = Self::at(root, "container")?;
            Ok(sand)
        }

        fn at(root: TempDir, container: &str) -> std::result::Result<Self, io::Error> {
            let outside = root.path().join("outside");
            fs::create_dir_all(&outside)?;
            let folders = Folders::inside(root.path().join(container), "");
            folders.prepare().map_err(|error| io::Error::other(error.to_string()))?;
            Ok(Self { root, folders, outside })
        }

        fn journal(&self) -> Journal {
            Journal::new(&self.folders, &self.folders.prepare().unwrap()).unwrap()
        }

        fn file(&self) -> PathBuf {
            self.folders.config.join(JOURNAL_FILE)
        }

        /// A folder `folder` in the container, and a link `link` beside it that reaches it.
        #[cfg(unix)]
        fn linked(&self, folder: &str, link: &str) -> std::result::Result<(), io::Error> {
            fs::create_dir_all(self.folders.container.join(folder))?;
            std::os::unix::fs::symlink(self.folders.container.join(folder), self.folders.container.join(link))
        }

        /// A file in the container, with `bytes` in it.
        fn put(&self, name: &str, bytes: &[u8]) -> PathBuf {
            let path = self.folders.container.join(name);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(&path, bytes).unwrap();
            path
        }

        /// Where one journal the disk would not read waits, set aside.
        fn shelf(&self) -> PathBuf {
            self.folders.config.join(format!("{SHELF_PREFIX}1.json"))
        }

        /// The journal a killed run left, with these entries as written.
        fn write_journal(&self, entries: &[Value]) {
            fs::write(self.file(), json!({ OUTPUTS: entries }).to_string()).unwrap();
        }

        /// The journal a killed run left, with these entries and folders as written.
        fn write_journal_with(&self, entries: &[Value], folders: &[Value]) {
            fs::write(self.file(), json!({ OUTPUTS: entries, FOLDERS: folders }).to_string()).unwrap();
        }

        fn start(&self) -> std::result::Result<Engine, CraftError> {
            Engine::start_in(&self.folders, Scripted::idle(), GpuChoice::CpuOnly)
        }

        /// An engine on these folders whose export runs `script`.
        fn start_running(&self, script: Script) -> std::result::Result<Engine, CraftError> {
            Engine::start_in(&self.folders, Scripted(script), GpuChoice::CpuOnly)
        }

        /// The resolved place of `name` in the container, as a recovery reports it.
        fn real(&self, name: &str) -> PathBuf {
            fs::canonicalize(&self.folders.container).unwrap().join(name)
        }

        /// The refusal of a listing that would write `name`, which a running export of another listing
        /// holds, in its exact words.
        fn held_by_another(&self, name: &str) -> CraftError {
            CraftError::io(format!(
                "the output file {} is listed by an export that has not ended, so two exports cannot write it at once",
                self.real(name).display()
            ))
        }
    }

    /// Run `program` with `args` to its end. Other tests hold journals' locks meanwhile, and the process
    /// keeps a copy of each lock's handle until it runs its program; this process lets go of a lock by
    /// unlocking it ([`Hold`]), so that copy keeps none.
    #[cfg(all(unix, not(target_os = "android")))]
    fn run_program(program: &str, args: &[&std::ffi::OsStr]) -> io::Result<()> {
        let status = std::process::Command::new(program).args(args).status()?;
        if status.success() { Ok(()) } else { Err(io::Error::other(format!("{program} answered {status}"))) }
    }

    /// Whether a refusal of a special file is what this platform's security policy is known to give:
    /// Android's, which denies a shell run (`adb shell`, as the device runs are) a fifo, which an app
    /// may make in its own data folder, and denies the shell and every app a hard link (AOSP
    /// `system/sepolicy`: `untrusted_app_all.te` allows an app's fifo, `app_neverallows.te` forbids
    /// its hard links). Everywhere else a refusal is a real failure, so a test never goes unrun on a
    /// machine that allows what it needs.
    fn refusal_is_expected(platform: Platform, error: &io::Error) -> bool {
        platform == Platform::Android && error.kind() == io::ErrorKind::PermissionDenied
    }

    /// Say on `said` that the running test is skipped, and why. The harness names each test's thread
    /// after the test, so the line names it without the test spelling its own name. The line goes in
    /// one write: `adb shell` carries it and the harness's own output on two streams, and a line
    /// written in pieces reaches the reader split by the harness's words.
    fn say_skipped(said: &mut dyn Write, why: &str) -> io::Result<()> {
        said.write_all(format!("SKIPPED {}: {why}\n", thread::current().name().unwrap_or("a test")).as_bytes())
    }

    /// [`say_skipped`] on stderr, straight through the handle the harness does not capture, so a
    /// run's output shows every skipped test and its reason.
    fn skipped(why: &str) -> io::Result<()> {
        say_skipped(&mut io::stderr(), why)
    }

    /// What making a special file gave the running test: the file's maker, or `None` once the test
    /// has said on `said` that it is skipped and why. Any other error is the test's own.
    fn unless_refused<T>(platform: Platform, made: io::Result<T>, said: &mut dyn Write) -> io::Result<Option<T>> {
        match made {
            Ok(made) => Ok(Some(made)),
            Err(error) if refusal_is_expected(platform, &error) => {
                say_skipped(said, &format!("the platform's security policy refused the special file it needs ({error})"))?;
                Ok(None)
            }
            Err(error) => Err(error),
        }
    }

    /// [`unless_refused`] for this platform, saying a skip on stderr.
    pub(crate) fn skipped_if_refused<T>(made: io::Result<T>) -> io::Result<Option<T>> {
        unless_refused(Platform::current(), made, &mut io::stderr())
    }

    /// Make a fifo at `path`. On Android, where a refusal skips, by the system call, whose error number
    /// tells the policy's refusal from a fault of the test's own (a folder that is not there, a name
    /// already taken): the `mkfifo` program ends in the same failure for each.
    #[cfg(target_os = "android")]
    pub(crate) fn make_fifo(path: &Path) -> io::Result<()> {
        use rustix::fs::{CWD, Mode, mkfifoat};
        mkfifoat(CWD, path, Mode::RUSR | Mode::WUSR).map_err(io::Error::from)
    }

    /// Make a fifo at `path` with the `mkfifo` program, where a refusal is always the test's failure.
    #[cfg(all(unix, not(target_os = "android")))]
    pub(crate) fn make_fifo(path: &Path) -> io::Result<()> {
        run_program("mkfifo", &[path.as_os_str()])
    }

    /// What was written, each write apart, so a test sees a line handed over in pieces.
    #[derive(Default)]
    struct Writes(Vec<Vec<u8>>);

    impl Write for Writes {
        fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
            self.0.push(bytes.to_vec());
            Ok(bytes.len())
        }

        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }

    /// Only Android's refusal of a special file skips a test, and it says why, in one write; the same
    /// refusal anywhere else, and any other error on Android, is the test's failure, and a file that
    /// was made is never skipped.
    #[test]
    fn a_special_file_is_skipped_only_where_the_platform_refuses_it() -> Test {
        for platform in [Platform::Ios, Platform::Android, Platform::Host] {
            let mut said = Writes::default();
            assert_eq!(unless_refused(platform, Ok(7), &mut said)?, Some(7), "{platform:?} skipped a file that was made");
            assert!(said.0.is_empty(), "{platform:?} said something of a file that was made");
            for kind in [io::ErrorKind::PermissionDenied, io::ErrorKind::NotFound, io::ErrorKind::Other] {
                let outcome = unless_refused::<()>(platform, Err(io::Error::from(kind)), &mut said);
                let skipped = platform == Platform::Android && kind == io::ErrorKind::PermissionDenied;
                assert_eq!(matches!(outcome, Ok(None)), skipped, "{platform:?} {kind:?}: {outcome:?}");
                assert_eq!(outcome.is_err(), !skipped, "{platform:?} {kind:?} neither skipped nor failed");
            }
            let said = said.0.into_iter().map(String::from_utf8).collect::<std::result::Result<Vec<_>, _>>()?;
            let reason = format!(
                "SKIPPED {}: the platform's security policy refused the special file it needs (permission denied)\n",
                thread::current().name().unwrap_or("a test")
            );
            assert_eq!(said, if platform == Platform::Android { vec![reason] } else { Vec::new() }, "{platform:?}");
        }
        Ok(())
    }

    /// A skip reaches the run's own stderr, past the harness's capture of a test's output, which no
    /// test sees from inside. So a child of this binary says one, as the harness runs it by default
    /// (captured), and the parent reads the child's two streams. (An iPhone starts no process.)
    #[cfg(not(target_os = "ios"))]
    #[test]
    fn a_skip_is_said_on_stderr_past_the_harnesss_capture() -> Test {
        let mut child = std::process::Command::new(std::env::current_exe()?);
        child.args(["--exact", CHILD_THAT_SKIPS, "--ignored", "--test-threads=1"]);
        let output = craftbridge_process::output_of(&mut child)?;
        let (said, out) = (String::from_utf8_lossy(&output.stderr), String::from_utf8_lossy(&output.stdout));
        assert!(output.status.success(), "the child failed:\n{out}\n{said}");
        assert!(out.contains("running 1 test"), "the name {CHILD_THAT_SKIPS} ran no test:\n{out}");
        assert_eq!(said.lines().collect::<Vec<_>>(), [format!("SKIPPED {CHILD_THAT_SKIPS}: a reason said to be read")], "stderr");
        assert!(!out.contains("SKIPPED"), "the skip went to stdout:\n{out}");
        Ok(())
    }

    #[cfg(not(target_os = "ios"))]
    const CHILD_THAT_SKIPS: &str = "journal::tests::child_that_skips";

    #[cfg(not(target_os = "ios"))]
    #[test]
    #[ignore = "run by a_skip_is_said_on_stderr_past_the_harnesss_capture, which reads what it says"]
    fn child_that_skips() -> Test {
        Ok(skipped("a reason said to be read")?)
    }

    /// On a desktop the fifo and the hard link the skipping tests need are made, so none of those
    /// tests is skipped there. (An iPhone starts no `mkfifo`, so its run leaves out the tests that do.)
    #[cfg(not(any(target_os = "ios", target_os = "android")))]
    #[test]
    fn a_desktop_makes_the_special_files_the_skipping_tests_need() -> Test {
        let sand = Sandbox::new()?;
        sand.write_journal(&[]);
        make_fifo(&sand.folders.config.join("fifo"))?;
        fs::hard_link(sand.file(), sand.folders.config.join("link"))?;
        Ok(())
    }

    /// A fifo that cannot be made for a fault of the test's own, a folder that is not there or a name
    /// already taken, is never an error Android's refusal is told by, so it fails the test there too.
    /// (An iPhone starts no `mkfifo`.)
    #[cfg(all(unix, not(target_os = "ios")))]
    #[test]
    fn a_fifo_the_test_itself_cannot_make_is_never_taken_for_a_refusal() -> Test {
        let sand = Sandbox::new()?;
        let taken = sand.put("taken", b"a file");
        for path in [sand.folders.container.join("missing/fifo"), taken] {
            let error = make_fifo(&path).err().ok_or("the fifo was made")?;
            assert!(!refusal_is_expected(Platform::Android, &error), "{}: {error}", path.display());
        }
        Ok(())
    }

    /// An entry as a run that listed `path` (below the container) with nothing there leaves it.
    fn entry(path: &str) -> Value {
        json!({ PATH: path })
    }

    impl Journal {
        /// What the end of the process leaves: the journal on disk, and nothing that remembers what
        /// it holds, so the next start reads it as a new process's first start does.
        fn process_ended(&self) {
            lock(&KNOWN).remove(&self.file);
        }
    }

    impl Pending {
        /// What a kill leaves of a listing: the journal as it was written, and no process that
        /// remembers the export, so the next start meets the entries as a killed run's.
        fn killed(self) {
            self.journal.process_ended();
        }
    }

    /// Whether the permissions hold this user back: they do not hold back root, which reads and
    /// writes whatever its mode, so a test of a disk that refuses cannot be made that way for it, and
    /// the test that asked is said to be skipped.
    #[cfg(unix)]
    fn permissions_hold(sand: &Sandbox) -> std::result::Result<bool, io::Error> {
        use std::os::unix::fs::PermissionsExt;
        let probe = sand.folders.cache.join("permission-probe");
        fs::write(&probe, b"x")?;
        fs::set_permissions(&probe, fs::Permissions::from_mode(0o000))?;
        let held = fs::read(&probe).is_err();
        fs::remove_file(&probe)?;
        if !held {
            skipped("the permissions do not hold this user back (root)")?;
        }
        Ok(held)
    }

    /// The acceptance: the app was killed mid-export, so the journal still lists what it was writing
    /// and the partial files are on disk; a new engine's start removes them and clears the journal.
    /// No process is killed: the killed run is the journal and the files it left. An image sequence
    /// is many files, and the ones the export never reached are not there to delete.
    #[test]
    fn a_restart_after_a_killed_export_removes_the_partial_files() -> Test {
        let sand = Sandbox::new()?;
        let unlisted = sand.put("earlier.mp4", b"a finished movie");
        let mut export = sand.journal().pending();
        let movie = sand.folders.container.join("card.mp4");
        let frames: Vec<PathBuf> = (0..3).map(|frame| sand.folders.container.join(format!("card_{frame:05}.png"))).collect();
        export.list(std::slice::from_ref(&movie))?;
        export.list(&frames)?;
        sand.put("card.mp4", b"half a movie");
        sand.put("card_00000.png", b"a frame");
        sand.put("card_00001.png", b"half a fr");
        export.killed();

        let engine = sand.start()?;
        assert!(!movie.exists() && !frames.iter().any(|frame| frame.exists()), "a partial file survived the restart");
        assert!(unlisted.exists(), "a file the journal never listed was deleted");
        assert!(!sand.file().exists(), "the journal was not cleared");
        let recovery = engine.recovery();
        assert_eq!(recovery.removed, [sand.real("card.mp4"), sand.real("card_00000.png"), sand.real("card_00001.png")]);
        assert!(recovery.journal.is_empty() && recovery.refused.is_empty() && recovery.failed.is_empty() && recovery.untouched.is_empty(), "{recovery:?}");
        Ok(())
    }

    /// A finished file the export was about to replace but never reached is still the file that was
    /// there when it was listed, and a start leaves it, as a clean cancel would; one the export did
    /// write over is deleted.
    #[test]
    fn a_start_leaves_a_finished_file_the_export_never_reached() -> Test {
        let sand = Sandbox::new()?;
        let reached = sand.put("first.mp4", b"last week's movie");
        let never_reached = sand.put("second.mp4", b"last week's other movie");
        let mut export = sand.journal().pending();
        export.list(&[reached.clone(), never_reached.clone()])?;
        // The writer replaces the first item's file; the kill comes before it opens the second's.
        fs::remove_file(&reached)?;
        fs::write(&reached, b"half")?;
        export.killed();

        let engine = sand.start()?;
        assert!(!reached.exists(), "the file the export wrote survived");
        assert_eq!(fs::read(&never_reached)?, b"last week's other movie", "a finished file the export never touched was deleted");
        assert_eq!(engine.recovery().untouched, [sand.real("second.mp4")]);
        assert!(!sand.file().exists());
        Ok(())
    }

    /// The file that was at a listed path is told from one written there since by its size and by its
    /// modification time, each alone: a rewrite of as many bytes by its later time, and one within the
    /// grain of the disk's clock, which on a phone gives two writes in a row one time, by its size; the
    /// same bytes at the same time are the listed file, which stays. The times are set rather than
    /// waited for, so no clock's grain decides the test.
    #[test]
    fn a_rewrite_of_a_listed_file_is_told_by_its_size_or_its_modification_time_alone() -> Test {
        let listed = b"last week's movie";
        let at = UNIX_EPOCH + std::time::Duration::from_secs(1_800_000_000);
        let later = at + std::time::Duration::from_secs(1);
        let same_size = listed.to_ascii_uppercase();
        for (written, when, deleted) in [(&listed[..], at, false), (&same_size[..], later, true), (&listed[..4], at, true)] {
            let sand = Sandbox::new()?;
            let card = sand.put("card.mp4", listed);
            File::options().write(true).open(&card)?.set_modified(at)?;
            let mut export = sand.journal().pending();
            export.list(std::slice::from_ref(&card))?;
            fs::write(&card, written)?;
            File::options().write(true).open(&card)?.set_modified(when)?;
            export.killed();
            let engine = sand.start()?;
            assert_eq!(card.exists(), !deleted, "{} bytes at {when:?}: {:?}", written.len(), engine.recovery());
        }
        Ok(())
    }

    /// The journal names files below the container, not by its absolute path, which on iOS can
    /// change from one launch to the next: a start in the container's new place still finds them.
    #[test]
    fn a_start_finds_the_files_of_a_container_that_moved() -> Test {
        let root = TempDir::new()?;
        let before = Sandbox::at(root, "Application-1")?;
        let mut export = before.journal().pending();
        export.list(&[before.folders.container.join("exports/card.mp4")])?;
        before.put("exports/card.mp4", b"half");
        export.killed();
        let Sandbox { root, folders, .. } = before;
        fs::rename(&folders.container, root.path().join("Application-2"))?;

        let after = Sandbox::at(root, "Application-2")?;
        let engine = after.start()?;
        assert_eq!(engine.recovery().removed, [after.real("exports/card.mp4"), after.real("exports")], "{:?}", engine.recovery());
        assert!(!after.folders.container.join("exports").exists());
        Ok(())
    }

    /// How a script ends, by the name tests give: it answers `finished`, fails as a disk that is full does, is
    /// cancelled, or panics.
    fn ends_as(how: &str, finished: Value) -> Result<Value> {
        match how {
            "finishes" => Ok(finished),
            "fails" => Err(CraftError::command_failed("export", "disk full", None)),
            "cancels" => Err(CraftError::Cancelled),
            _ => panic!("boom mid-export"),
        }
    }

    /// An export's list is in the journal while it runs, and gone once it ends: whether it finished,
    /// failed or panicked.
    #[test]
    fn an_export_is_listed_while_it_runs_and_cleared_when_it_ends_whatever_the_outcome() -> Test {
        for how in ["finishes", "fails", "panics"] {
            let sand = Sandbox::new()?;
            let (output, journal) = (sand.folders.container.join("card.mp4"), sand.file());
            let (seen, heard) = mpsc::channel();
            let script: Script = Box::new(move |_, list_outputs| {
                list_outputs(std::slice::from_ref(&output))?;
                let _ = seen.send(fs::read_to_string(&journal).unwrap_or_default());
                fs::write(&output, b"half a movie").unwrap();
                ends_as(how, json!({"done": true}))
            });
            let engine = sand.start_running(script)?;
            let answered = engine.request_with_progress("export", Value::Null, |_, _, _| {}, &CancelToken::new());
            match how {
                "finishes" => assert_eq!(answered, Ok(json!({"done": true}))),
                "fails" => assert_eq!(answered, Err(CraftError::command_failed("export", "disk full", None))),
                _ => assert!(matches!(answered, Err(CraftError::Internal { .. })), "{answered:?}"),
            }
            assert!(heard.recv()?.contains("card.mp4"), "the output was not listed while the export that {how} ran");
            assert!(!sand.file().exists(), "the entry outlived an export that {how}");
        }
        Ok(())
    }

    /// An export asked to stop before its turn came never runs, so it lists nothing.
    #[test]
    fn an_export_cancelled_before_its_turn_lists_nothing() -> Test {
        let sand = Sandbox::new()?;
        let output = sand.folders.container.join("card.mp4");
        let script: Script = Box::new(move |_, list_outputs| {
            list_outputs(std::slice::from_ref(&output))?;
            Ok(Value::Null)
        });
        let engine = sand.start_running(script)?;
        let cancel = CancelToken::new();
        cancel.cancel();
        assert_eq!(engine.request_with_progress("export", Value::Null, |_, _, _| {}, &cancel), Err(CraftError::Cancelled));
        assert!(!sand.file().exists());
        Ok(())
    }

    /// An engine started without folders keeps no journal: its lister takes the list and writes
    /// nothing.
    #[test]
    fn an_engine_without_folders_lists_nothing() -> Test {
        let sand = Sandbox::new()?;
        let output = sand.folders.container.join("card.mp4");
        let script: Script = Box::new(move |_, list_outputs| {
            list_outputs(std::slice::from_ref(&output))?;
            Ok(json!("ran"))
        });
        let engine = Engine::start(Scripted(script), GpuChoice::CpuOnly)?;
        assert_eq!(engine.request_with_progress("export", Value::Null, |_, _, _| {}, &CancelToken::new()), Ok(json!("ran")));
        assert!(!sand.file().exists());
        Ok(())
    }

    /// An export stopped mid-run clears its list too.
    #[test]
    fn an_export_stopped_mid_run_clears_its_list() -> Test {
        let sand = Sandbox::new()?;
        let output = sand.folders.container.join("card.mp4");
        let (listed, at_listed) = (Arc::new(Gate::default()), Arc::new(Gate::default()));
        let (opened, wait) = (listed.clone(), at_listed.clone());
        let script: Script = Box::new(move |on_progress, list_outputs| {
            list_outputs(std::slice::from_ref(&output))?;
            opened.open();
            assert!(wait.wait(), "the test never let the export go on");
            on_progress(1, 2, None);
            Err(CraftError::command_failed("export", "stopped by its caller", None))
        });
        let engine = Arc::new(sand.start_running(script)?);
        let cancel = CancelToken::new();
        let exporting = (engine.clone(), cancel.clone());
        let export = thread::spawn(move || exporting.0.request_with_progress("export", Value::Null, |_, _, _| {}, &exporting.1));
        assert!(listed.wait(), "the export never listed its output");
        assert!(fs::read_to_string(sand.file())?.contains("card.mp4"));
        cancel.cancel();
        at_listed.open();
        assert_eq!(export.join().unwrap(), Err(CraftError::Cancelled));
        assert!(!sand.file().exists(), "a stopped export left its entry");
        Ok(())
    }

    /// Where an export that listed `exports/card.mp4` (its folder not there yet) is when it learns it is
    /// stopped. The script's own steps fix the order, so no test depends on how long anything took.
    #[derive(Clone, Copy, Debug)]
    enum Reached {
        /// Before it wrote anything.
        BeforeTheFirstFrame,
        /// With a partial file written.
        HalfWay,
        /// With the whole file written and every frame done, so the stop lands once the job has
        /// finished but before the call ends, and the app answers success.
        AfterTheLastFrame,
        /// With the whole file written and its last report made, so no report is left to read the stop
        /// and the app answers success.
        AfterTheLastReport,
        /// With the whole file written, the app stops of its own accord and answers `Cancelled`,
        /// though nothing asked it to stop: the engine answers that, so it deletes as it does for a
        /// stop it asked for.
        ByItself,
        /// Never stopped.
        NotStopped,
    }

    /// The export of `exports/card.mp4`, which the writer makes the folder for, stopped at `reached`.
    /// An app that left its file where it stopped is the case the engine must clean up after: the
    /// real exporter removes its file at a stop only if it sees the stop before it finishes.
    fn stopped_at(reached: Reached, container: PathBuf, cancel: CancelToken) -> Script {
        Box::new(move |on_progress, list_outputs| {
            let (folder, file) = (container.join("exports"), container.join("exports/card.mp4"));
            list_outputs(std::slice::from_ref(&file))?;
            fs::create_dir_all(&folder).unwrap();
            let finishes = matches!(reached, Reached::AfterTheLastFrame | Reached::AfterTheLastReport | Reached::ByItself | Reached::NotStopped);
            let unstopped = matches!(reached, Reached::AfterTheLastReport | Reached::ByItself | Reached::NotStopped);
            if finishes || matches!(reached, Reached::HalfWay) {
                fs::write(&file, b"half a movie").unwrap();
            }
            if finishes {
                assert!(on_progress(1, 2, None), "nothing has stopped it yet");
                fs::write(&file, b"the whole movie").unwrap();
            }
            if !unstopped {
                cancel.cancel();
            }
            assert_eq!(on_progress(2, 2, None), unstopped, "the last report of a stop at {reached:?}");
            if matches!(reached, Reached::AfterTheLastReport) {
                cancel.cancel();
            }
            match reached {
                Reached::AfterTheLastFrame | Reached::AfterTheLastReport | Reached::NotStopped => Ok(json!({"rendered": 1})),
                Reached::ByItself => Err(CraftError::Cancelled),
                _ => Err(CraftError::command_failed("export", "stopped by its caller", None)),
            }
        })
    }

    /// An export answered `Cancelled` has removed every file it listed and the folder it made, whether
    /// it was stopped before its first frame, half way, after its last or after its last report, or
    /// stopped itself, and what is not its own is left; one that finishes answers success with its file
    /// whole.
    #[test]
    fn an_export_answered_cancelled_leaves_none_of_its_listed_files_and_one_that_finishes_keeps_them() -> Test {
        // Every case is run and the faults listed together, so a fault in one never hides another.
        let mut faults = Vec::new();
        for reached in
            [Reached::BeforeTheFirstFrame, Reached::HalfWay, Reached::AfterTheLastFrame, Reached::AfterTheLastReport, Reached::ByItself, Reached::NotStopped]
        {
            let sand = Sandbox::new()?;
            let earlier = sand.put("earlier.mp4", b"a finished movie");
            let cancel = CancelToken::new();
            let engine = sand.start_running(stopped_at(reached, sand.folders.container.clone(), cancel.clone()))?;
            let answered = engine.request_with_progress("export", Value::Null, |_, _, _| {}, &cancel);
            let (folder, file) = (sand.folders.container.join("exports"), sand.folders.container.join("exports/card.mp4"));
            let mut fault = |what: &str| faults.push(format!("{reached:?}: {what}"));
            match reached {
                Reached::NotStopped => {
                    if answered != Ok(json!({"rendered": 1})) {
                        fault(&format!("answered {answered:?}"));
                    }
                    if fs::read(&file).ok().as_deref() != Some(b"the whole movie".as_slice()) {
                        fault("a finished export lost its file");
                    }
                }
                _ => {
                    if answered != Err(CraftError::Cancelled) {
                        fault(&format!("answered {answered:?}"));
                    }
                    if file.exists() || folder.exists() {
                        fault("left its file or its folder");
                    }
                }
            }
            if fs::read(&earlier).ok().as_deref() != Some(b"a finished movie".as_slice()) {
                fault("a file that is not the export's was touched");
            }
            if sand.file().exists() {
                fault("its entries outlived the export");
            }
        }
        assert!(faults.is_empty(), "{faults:#?}");
        Ok(())
    }

    /// The deletion is the journal's own: a listed file that was there as it is now, and a folder that
    /// holds a file the export did not write, are left, as a restart leaves them.
    #[test]
    fn a_cancelled_export_deletes_by_the_journals_rules() -> Test {
        let sand = Sandbox::new()?;
        let kept = sand.put("old/card_00000.png", b"an earlier frame");
        let (written, foreign) = (sand.folders.container.join("old/card_00001.png"), sand.folders.container.join("made/notes.txt"));
        let made = sand.folders.container.join("made/deep/card_00002.png");
        let outputs = [kept.clone(), written.clone(), made.clone()];
        let cancel = CancelToken::new();
        let stop = cancel.clone();
        let script: Script = Box::new(move |on_progress, list_outputs| {
            list_outputs(&outputs)?;
            fs::write(&outputs[1], b"a frame").unwrap();
            fs::create_dir_all(outputs[2].parent().unwrap()).unwrap();
            fs::write(&outputs[2], b"a frame").unwrap();
            fs::write(outputs[2].parent().unwrap().parent().unwrap().join("notes.txt"), b"not the export's").unwrap();
            stop.cancel();
            assert!(!on_progress(1, 3, None));
            Ok(Value::Null)
        });
        let engine = sand.start_running(script)?;
        assert_eq!(engine.request_with_progress("export", Value::Null, |_, _, _| {}, &cancel), Err(CraftError::Cancelled));
        assert_eq!(fs::read(&kept)?, b"an earlier frame", "a file that was there as it is now stays");
        assert!(!written.exists() && !made.exists(), "what the export wrote goes");
        assert!(foreign.is_file(), "a folder that holds what the export did not write stays with it");
        assert!(!sand.folders.container.join("made/deep").exists(), "the empty folder the export made goes");
        assert!(!sand.file().exists());
        Ok(())
    }

    /// How an export that does not succeed ends.
    #[cfg(unix)]
    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    enum Ends {
        Cancelled,
        /// The app answers a failure of its own.
        Fails,
        /// The app panics.
        Panics,
    }

    /// Run, on an engine started in `sand`, an export of `files` that writes each whole in the folders
    /// it makes, after which `locked` takes no more changes, and that ends then as `ends` says: an
    /// export that does not succeed while the disk refuses the engine what it does at the end.
    /// Answers the engine and what the export answered.
    #[cfg(unix)]
    fn ended_while_refused(sand: &Sandbox, files: &[PathBuf], locked: &Path, ends: Ends) -> std::result::Result<(Engine, Result<Value>), CraftError> {
        use std::os::unix::fs::PermissionsExt;
        let cancel = CancelToken::new();
        let (stop, listed, locked) = (cancel.clone(), files.to_vec(), locked.to_path_buf());
        let engine = sand.start_running(Box::new(move |on_progress, list_outputs| {
            list_outputs(&listed)?;
            for file in &listed {
                fs::create_dir_all(file.parent().unwrap()).unwrap();
                fs::write(file, b"a whole movie").unwrap();
            }
            fs::set_permissions(&locked, fs::Permissions::from_mode(0o500)).unwrap();
            match ends {
                Ends::Cancelled => {
                    stop.cancel();
                    assert!(!on_progress(1, 1, None));
                    Ok(Value::Null)
                }
                Ends::Fails => Err(CraftError::command_failed("export", "disk full", None)),
                Ends::Panics => panic!("boom mid-export"),
            }
        }))?;
        let answered = engine.request_with_progress("export", Value::Null, |_, _, _| {}, &cancel);
        Ok((engine, answered))
    }

    /// An export that fails part way, or panics, leaves none of its listed files and none of the
    /// folder it made: the caller hears its own error unchanged, what is not the export's is left,
    /// the entries are gone, and the next start has nothing to remove. An export that finishes keeps
    /// its file. One that fails after an earlier item of its queue finished, and does not list that
    /// item's file again, loses it as well. A stop asked after the last report caused neither the
    /// failure nor the panic, so each is answered as it would have been.
    #[test]
    fn an_export_that_fails_or_panics_leaves_none_of_its_listed_files() -> Test {
        for (how, stopped_late) in [("fails", false), ("fails", true), ("panics", false), ("panics", true), ("finishes", false)] {
            let sand = Sandbox::new()?;
            let earlier = sand.put("earlier.mp4", b"a finished movie");
            let exports = sand.folders.container.join("exports");
            let (first, second) = (exports.join("first.mp4"), exports.join("second.mp4"));
            let (listed, made, cancel) = ([first.clone(), second.clone()], exports.clone(), CancelToken::new());
            let stop = cancel.clone();
            let script: Script = Box::new(move |on_progress, list_outputs| {
                list_outputs(&listed)?;
                fs::create_dir_all(&made).unwrap();
                fs::write(&listed[0], b"the whole first movie").unwrap();
                assert!(on_progress(1, 2, None));
                fs::write(&listed[1], b"half the second").unwrap();
                if stopped_late {
                    stop.cancel();
                }
                ends_as(how, json!({"rendered": 2}))
            });
            let engine = sand.start_running(script)?;
            let answered = engine.request_with_progress("export", Value::Null, |_, _, _| {}, &cancel);
            match how {
                "finishes" => {
                    assert_eq!(answered, Ok(json!({"rendered": 2})));
                    assert!(first.is_file() && second.is_file(), "a finished export lost a file");
                }
                "fails" => {
                    assert_eq!(answered, Err(CraftError::command_failed("export", "disk full", None)), "the export's own error was changed");
                    assert!(!first.exists() && !second.exists() && !exports.exists(), "a failed export left a file or its folder");
                }
                _ => {
                    assert_eq!(answered, Err(CraftError::Internal { message: "boom mid-export".to_string() }), "the panic's own answer was changed");
                    assert!(!first.exists() && !second.exists() && !exports.exists(), "a panicking export left a file or its folder");
                }
            }
            assert_eq!(fs::read(&earlier)?, b"a finished movie", "{how}: a file that is not the export's was touched");
            assert!(!sand.file().exists(), "{how}: the entries outlived the export");
            engine.close()?;
            sand.journal().process_ended();
            let restarted = sand.start()?;
            assert!(restarted.recovery().removed.is_empty() && restarted.recovery().failed.is_empty(), "{how}: {:?}", restarted.recovery());
        }
        Ok(())
    }

    /// A queue that fails or is cancelled after an item finished lists that item's files again, and they
    /// stay: the queue's status tells the caller which items finished. Everything else the export wrote
    /// goes, and a file listed again that it never wrote is no finished file of its own but stays as what
    /// was there. One that finishes behind a stop asked after its last report is cancelled too, and the
    /// same files stay.
    #[test]
    fn a_failed_or_cancelled_export_keeps_the_files_it_listed_again_as_finished() -> Test {
        for how in ["fails", "cancels", "finishes"] {
            let sand = Sandbox::new()?;
            let earlier = sand.put("exports/earlier.mp4", b"a movie from last week");
            let exports = sand.folders.container.join("exports");
            let (done, cut) = (exports.join("done.mp4"), exports.join("cut.mp4"));
            let (first, second, unreached, cancel) = (done.clone(), cut.clone(), earlier.clone(), CancelToken::new());
            let stop = cancel.clone();
            let script: Script = Box::new(move |_, list_outputs| {
                list_outputs(&[first.clone(), second.clone(), unreached.clone()])?;
                fs::write(&first, b"the whole first movie").unwrap();
                fs::write(&second, b"half the second").unwrap();
                list_outputs(&[first.clone(), unreached.clone()])?;
                if how == "finishes" {
                    stop.cancel();
                }
                ends_as(how, Value::Null)
            });
            let engine = sand.start_running(script)?;
            let answered = engine.request_with_progress("export", Value::Null, |_, _, _| {}, &cancel);
            assert!(answered.is_err(), "{how}: {answered:?}");
            assert_eq!(fs::read(&done)?, b"the whole first movie", "{how}: a finished item's file was deleted");
            assert!(!cut.exists(), "{how}: the unfinished file was left");
            assert_eq!(fs::read(&earlier)?, b"a movie from last week", "{how}: a file the export never wrote changed");
            assert!(!sand.file().exists(), "{how}: the entries outlived the export");
            engine.close()?;
            sand.journal().process_ended();
            let restarted = sand.start()?;
            assert_eq!(restarted.recovery(), &Recovery::default(), "{how}: the next start had something to do");
            assert_eq!(fs::read(&done)?, b"the whole first movie", "{how}: the next start deleted the finished file");
        }
        Ok(())
    }

    /// After a panic nothing the app said is trusted: a file it listed again as finished goes with the
    /// rest, and the caller hears the panic.
    #[test]
    fn a_panicking_export_deletes_the_files_it_listed_again_as_finished() -> Test {
        let sand = Sandbox::new()?;
        let done = sand.folders.container.join("done.mp4");
        let first = done.clone();
        let script: Script = Box::new(move |_, list_outputs| {
            list_outputs(std::slice::from_ref(&first))?;
            fs::write(&first, b"the whole first movie").unwrap();
            list_outputs(std::slice::from_ref(&first))?;
            ends_as("panics", Value::Null)
        });
        let engine = sand.start_running(script)?;
        let answered = engine.request_with_progress("export", Value::Null, |_, _, _| {}, &CancelToken::new());
        assert!(matches!(answered, Err(CraftError::Internal { .. })), "{answered:?}");
        assert!(!done.exists(), "a panic left a file it listed as finished");
        engine.close()?;
        Ok(())
    }

    /// A preview attach that asked not to wait, refused as busy at an export's beat, lets go of its maker
    /// behind its own guard: a maker that panics as it is dropped is the attach's own answer, and the
    /// export the beat ran inside ends with its own answer and keeps the file it finished.
    #[test]
    fn a_refused_attach_whose_maker_panics_as_it_goes_leaves_the_export_and_its_file_alone() -> Test {
        let sand = Sandbox::new()?;
        let done = sand.folders.container.join("done.mp4");
        let written = done.clone();
        let (finished, reported) = (Arc::new(Gate::default()), Arc::new(Gate::default()));
        let (at_end, go_on) = (finished.clone(), reported.clone());
        let script: Script = Box::new(move |on_progress, list_outputs| {
            list_outputs(std::slice::from_ref(&written))?;
            fs::write(&written, b"the whole movie").unwrap();
            at_end.open();
            // The test hands the engine its attach before this report, whose beat takes it out of the inbox.
            if !go_on.wait() {
                return Err(CraftError::internal("the test never let the export report"));
            }
            on_progress(1, 1, Some(0.0));
            Ok(json!({ "done": 1 }))
        });
        let engine = Arc::new(sand.start_running(script)?);
        let exporting = engine.clone();
        let export = thread::spawn(move || exporting.request_with_progress("export", Value::Null, |_, _, _| {}, &CancelToken::new()));
        assert!(finished.wait(), "the export never wrote its file");
        let surface = ScriptedSurface::new((8, 8), []);
        surface.panic_when_dropped();
        let attach = engine.submit(Message::preview_attach(surface.maker(), PreviewTurn::UnlessBusy))?;
        reported.open();
        let panicked = CraftError::internal("the scripted surface panicked as it was dropped");
        assert_eq!(attach.within(DEADLINE), Some(Err(panicked)), "the refused attach was not answered with its own maker's panic");
        assert_eq!(export.join().map_err(|_| "the export's caller panicked")?, Ok(json!({ "done": 1 })), "the export lost its own answer");
        assert_eq!(fs::read(&done)?, b"the whole movie", "the export's finished file went");
        engine.close()?;
        Ok(())
    }

    /// An export whose work the app says may still write once the call has answered
    /// ([`crate::export::work_outlives_the_call`]) deletes nothing as it ends without a success: the
    /// caller hears its own end unchanged, and while the writer holds the word's handle, the entries of
    /// what the call did not list again as finished stay listed with the journal's lock held, as a running
    /// export's do. Once the work has finished its file and its handle drops, the lock goes, and the next
    /// start deletes the file, as it does a killed export's. A file it listed again as finished is its
    /// own and stays, except after a panic, after which nothing the app said is trusted. A success is the
    /// app's word that its work ended, and is settled as one, whatever handle still lives.
    #[test]
    fn an_export_whose_work_outlives_the_call_leaves_what_it_did_not_finish_to_the_next_start() -> Test {
        for how in ["fails", "cancels", "panics", "finishes"] {
            let sand = Sandbox::new()?;
            let (done, cut) = (sand.folders.container.join("done.mp4"), sand.folders.container.join("cut.mp4"));
            let (first, second) = (done.clone(), cut.clone());
            let (keep, kept) = mpsc::channel();
            let script: Script = Box::new(move |_, list_outputs| {
                list_outputs(&[first.clone(), second.clone()])?;
                fs::write(&first, b"the whole first movie").unwrap();
                list_outputs(std::slice::from_ref(&first))?;
                fs::write(&second, b"half the second").unwrap();
                keep.send(crate::export::work_outlives_the_call()).unwrap();
                ends_as(how, Value::Null)
            });
            let engine = sand.start_running(script)?;
            let answered = engine.request_with_progress("export", Value::Null, |_, _, _| {}, &CancelToken::new());
            let writer = kept.recv()?;
            let succeeded = how == "finishes";
            match how {
                "finishes" => assert_eq!(answered, Ok(Value::Null)),
                "fails" => assert_eq!(answered, Err(CraftError::command_failed("export", "disk full", None))),
                "cancels" => assert_eq!(answered, Err(CraftError::Cancelled)),
                _ => assert_eq!(answered, Err(CraftError::Internal { message: "boom mid-export".to_string() })),
            }
            let listed = fs::read_to_string(sand.file()).unwrap_or_default();
            assert_eq!(
                (listed.contains("done.mp4"), listed.contains("cut.mp4")),
                (how == "panics", !succeeded),
                "{how}: what stays listed once the call has answered: {listed}"
            );
            assert!(done.is_file() && cut.is_file(), "{how}: a file was deleted as the call answered");
            assert_eq!(lock_is_free(&sand)?, succeeded, "{how}: whether another process may take the journal while the writer runs");
            if !succeeded {
                // The work the call left running finishes the second movie once the call has answered.
                fs::write(&cut, b"the whole second movie, finished after the answer")?;
            }
            // The writer ends, and its handle drops with it.
            drop(writer);
            assert!(lock_is_free(&sand)?, "{how}: the journal's lock outlived the writer's end");
            engine.close()?;
            let restarted = sand.start()?;
            let due: Vec<PathBuf> = match how {
                "finishes" => Vec::new(),
                "panics" => vec![sand.real("done.mp4"), sand.real("cut.mp4")],
                _ => vec![sand.real("cut.mp4")],
            };
            assert_eq!(restarted.recovery().removed, due, "{how}: {:?}", restarted.recovery());
            assert!(!sand.file().exists(), "{how}: the next start left entries in the journal");
        }
        Ok(())
    }

    /// A word whose handle dropped before the call returned has said, during the call, that its writer
    /// ended: nothing is claimed, and the call is settled as any call that does not succeed, its
    /// unfinished file deleted, its entries cleared and the journal's lock let go of by the time the
    /// caller hears the answer.
    #[test]
    fn a_word_whose_handle_dropped_during_the_call_claims_nothing() -> Test {
        let sand = Sandbox::new()?;
        let cut = sand.folders.container.join("cut.mp4");
        let written = cut.clone();
        let script: Script = Box::new(move |_, list_outputs| {
            list_outputs(std::slice::from_ref(&written))?;
            fs::write(&written, b"half a movie").unwrap();
            drop(crate::export::work_outlives_the_call());
            ends_as("fails", Value::Null)
        });
        let engine = sand.start_running(script)?;
        let answered = engine.request_with_progress("export", Value::Null, |_, _, _| {}, &CancelToken::new());
        assert_eq!(answered, Err(CraftError::command_failed("export", "disk full", None)));
        assert!(lock_is_free(&sand)?, "the journal's lock outlived the answer of a call whose writer had ended");
        assert!(!cut.exists() && !sand.file().exists(), "a writer that ended during the call left its file or its entry");
        engine.close()?;
        Ok(())
    }

    /// Every word said in one call shares the call's one claim, which lasts until the last of their
    /// handles drops: of two writers that each said the word, whichever ends first leaves the path
    /// claimed while the other runs, so a new export of it is refused; once both have ended, the same
    /// export takes the path over.
    #[test]
    fn every_word_said_in_one_call_keeps_its_entries_claimed_until_the_last_handle_drops() -> Test {
        for later_ends_first in [true, false] {
            let sand = Sandbox::new()?;
            let cut = sand.folders.container.join("cut.mp4");
            let listed = cut.clone();
            let (keep, kept) = mpsc::channel();
            let mut calls = 0;
            let script: Script = Box::new(move |_, list_outputs| {
                calls += 1;
                list_outputs(std::slice::from_ref(&listed))?;
                if calls > 1 {
                    return Ok(Value::Null);
                }
                fs::write(&listed, b"half a movie").unwrap();
                keep.send([crate::export::work_outlives_the_call(), crate::export::work_outlives_the_call()]).unwrap();
                ends_as("fails", Value::Null)
            });
            let engine = sand.start_running(script)?;
            let export = || engine.request_with_progress("export", Value::Null, |_, _, _| {}, &CancelToken::new());
            assert_eq!(export(), Err(CraftError::command_failed("export", "disk full", None)));
            let [earlier, later] = kept.recv()?;
            let (ends_first, ends_last) = if later_ends_first { (later, earlier) } else { (earlier, later) };
            drop(ends_first);
            assert_eq!(export(), Err(sand.held_by_another("cut.mp4")), "later ends first: {later_ends_first}");
            assert!(cut.is_file(), "later ends first: {later_ends_first}: the writer still running lost its file");
            drop(ends_last);
            assert_eq!(export(), Ok(Value::Null), "later ends first: {later_ends_first}: the end of the last writer left the path claimed");
            engine.close()?;
        }
        Ok(())
    }

    /// The word that work outlives the call is its own export's: the next export on the engine's thread,
    /// which says nothing of the kind, has its file deleted and its entry cleared as it fails, while the
    /// first export's writer still runs.
    #[test]
    fn the_word_that_work_outlives_the_call_holds_for_its_own_export_alone() -> Test {
        let sand = Sandbox::new()?;
        let (first, second) = (sand.folders.container.join("first.mp4"), sand.folders.container.join("second.mp4"));
        let (outlived, ended) = (first.clone(), second.clone());
        let (keep, kept) = mpsc::channel();
        let mut calls = 0;
        let script: Script = Box::new(move |_, list_outputs| {
            calls += 1;
            let output = if calls == 1 { &outlived } else { &ended };
            list_outputs(std::slice::from_ref(output))?;
            fs::write(output, b"half a movie").unwrap();
            if calls == 1 {
                keep.send(crate::export::work_outlives_the_call()).unwrap();
            }
            ends_as("fails", Value::Null)
        });
        let engine = sand.start_running(script)?;
        for _ in 0..2 {
            let answered = engine.request_with_progress("export", Value::Null, |_, _, _| {}, &CancelToken::new());
            assert_eq!(answered, Err(CraftError::command_failed("export", "disk full", None)));
        }
        let _writer = kept.recv()?;
        let listed = fs::read_to_string(sand.file()).unwrap_or_default();
        assert!(first.exists() && listed.contains("first.mp4"), "the export whose work outlived it was settled: {listed}");
        assert!(!second.exists() && !listed.contains("second.mp4"), "the next export was left as if its work outlived it too: {listed}");
        engine.close()?;
        Ok(())
    }

    /// An export that said its work outlived the call and then finished that work before a stop asked
    /// after it answers `Cancelled` is settled as its answer, not as work still running, though the
    /// word's handle still lives: the work has ended by the time the call is, so its finished file is
    /// deleted now and its entry cleared, as any cancelled export's is, rather than kept claimed for a
    /// writer that is done. What is read is what the call returned before a late stop rewrites it: an
    /// error or a panic keeps the claim, a returned answer does not.
    #[test]
    fn an_export_whose_work_finishes_before_a_late_stop_is_settled_as_it_answers() -> Test {
        let sand = Sandbox::new()?;
        let cut = sand.folders.container.join("cut.mp4");
        let stop = CancelToken::new();
        let asked = stop.clone();
        let late = cut.clone();
        let (keep, kept) = mpsc::channel();
        let script: Script = Box::new(move |_, list_outputs| {
            list_outputs(std::slice::from_ref(&late))?;
            fs::write(&late, b"the whole movie, finished before the stop was asked").unwrap();
            keep.send(crate::export::work_outlives_the_call()).unwrap();
            asked.cancel();
            Ok(Value::Null)
        });
        let engine = sand.start_running(script)?;
        let answered = engine.request_with_progress("export", Value::Null, |_, _, _| {}, &stop);
        let _writer = kept.recv()?;
        assert_eq!(answered, Err(CraftError::Cancelled), "the stop asked inside the call was not answered");
        assert!(!cut.exists(), "a finished file was left listed instead of deleted as the call answered");
        assert!(!sand.file().exists(), "the entry of a finished export stayed in the journal: {}", fs::read_to_string(sand.file()).unwrap_or_default());
        assert!(lock_is_free(&sand)?, "a call that answered its work ended kept the journal's lock");
        engine.close()?;
        Ok(())
    }

    /// A cancelled queue whose unfinished file the disk refuses keeps the file it finished, through the
    /// cancel and through the next start, which deletes only the refused one.
    #[cfg(unix)]
    #[test]
    fn a_cancelled_queue_the_disk_refuses_keeps_its_finished_file_through_the_next_start() -> Test {
        use std::os::unix::fs::PermissionsExt;
        let sand = Sandbox::new()?;
        if !permissions_hold(&sand)? {
            return Ok(());
        }
        let folder = sand.folders.container.join("exports");
        fs::create_dir_all(&folder)?;
        let (done, cut) = (folder.join("done.mp4"), folder.join("cut.mp4"));
        let engine = sand.start_running(one_of_two_finished(&done, &cut, &folder, CraftError::Cancelled))?;
        let answered = engine.request_with_progress("export", Value::Null, |_, _, _| {}, &CancelToken::new());
        fs::set_permissions(&folder, fs::Permissions::from_mode(0o700))?;
        assert!(matches!(&answered, Err(CraftError::Io { message }) if message.contains("cut.mp4")), "{answered:?}");
        assert_eq!(fs::read(&done)?, b"the whole first movie", "the cancel deleted the finished file");
        assert!(cut.exists(), "the file the disk refused is gone");
        engine.close()?;
        sand.journal().process_ended();
        let restarted = sand.start()?;
        assert_eq!(restarted.recovery().removed, [sand.real("exports/cut.mp4")]);
        assert!(!cut.exists(), "the next start left the refused file");
        assert_eq!(fs::read(&done)?, b"the whole first movie", "the next start deleted the finished file");
        Ok(())
    }

    /// Listing a file again changes nothing a kill leaves to the next start: the app heard no answer,
    /// so what the export wrote is deleted, finished or not.
    #[test]
    fn a_kill_after_a_file_was_listed_again_still_deletes_it() -> Test {
        let sand = Sandbox::new()?;
        let card = sand.folders.container.join("card.mp4");
        let mut export = sand.journal().pending();
        export.list(std::slice::from_ref(&card))?;
        fs::write(&card, b"the whole movie")?;
        export.list(std::slice::from_ref(&card))?;
        export.killed();
        let engine = sand.start()?;
        assert!(!card.exists(), "{:?}", engine.recovery());
        assert_eq!(engine.recovery().removed, [sand.real("card.mp4")]);
        Ok(())
    }

    /// The export of a queue that lists `done` and `cut`, writes the whole first and half the second, finds
    /// `locked` taking no more changes, lists `done` again as finished and ends as `ended`.
    #[cfg(unix)]
    fn one_of_two_finished(done: &Path, cut: &Path, locked: &Path, ended: CraftError) -> Script {
        use std::os::unix::fs::PermissionsExt;
        let (first, second, locked) = (done.to_path_buf(), cut.to_path_buf(), locked.to_path_buf());
        let mut ended = Some(ended);
        Box::new(move |_, list_outputs| {
            list_outputs(&[first.clone(), second.clone()])?;
            fs::write(&first, b"the whole first movie").unwrap();
            fs::write(&second, b"half the second").unwrap();
            fs::set_permissions(&locked, fs::Permissions::from_mode(0o500)).unwrap();
            list_outputs(std::slice::from_ref(&first))?;
            Err(ended.take().unwrap())
        })
    }

    /// A disk too full to rewrite the journal is the likeliest reason a queue fails, so saying an item
    /// is finished writes nothing and works there too. The entries then cannot be cleared, and the next
    /// start would delete the finished file, so the caller hears that, after the export's own error.
    #[cfg(unix)]
    #[test]
    fn a_failed_export_whose_entries_cannot_be_cleared_names_the_file_it_finished() -> Test {
        use std::os::unix::fs::PermissionsExt;
        let sand = Sandbox::new()?;
        if !permissions_hold(&sand)? {
            return Ok(());
        }
        let (done, cut) = (sand.folders.container.join("done.mp4"), sand.folders.container.join("cut.mp4"));
        let script = one_of_two_finished(&done, &cut, &sand.folders.config, CraftError::command_failed("export", "disk full", None));
        let engine = sand.start_running(script)?;
        let answered = engine.request_with_progress("export", Value::Null, |_, _, _| {}, &CancelToken::new());
        fs::set_permissions(&sand.folders.config, fs::Permissions::from_mode(0o700))?;
        let said = format!(
            "disk full; and the export ended but its entries in the pending-export journal {} could not be cleared, so the next start may delete {}: copy what it wrote elsewhere first (",
            fs::canonicalize(&sand.folders.config)?.join(JOURNAL_FILE).display(),
            sand.real("done.mp4").display()
        );
        assert!(matches!(&answered, Err(CraftError::CommandFailed { message, .. }) if message.starts_with(&said)), "{answered:?}");
        assert_eq!(fs::read(&done)?, b"the whole first movie", "the finished file was deleted");
        assert!(!cut.exists(), "the unfinished file was left");
        engine.close()?;
        Ok(())
    }

    /// A failed or panicking export the disk will not let go of the files of is answered with its own
    /// error, its message first and unchanged, and then the file it could not delete, naming it; the
    /// file stays listed, and the next start deletes it.
    #[cfg(unix)]
    #[test]
    fn a_failed_export_the_disk_refuses_to_clean_up_keeps_its_error_names_the_file_and_leaves_it_listed() -> Test {
        use std::os::unix::fs::PermissionsExt;
        for ends in [Ends::Fails, Ends::Panics] {
            let sand = Sandbox::new()?;
            if !permissions_hold(&sand)? {
                return Ok(());
            }
            let folder = sand.folders.container.join("exports");
            let file = folder.join("card.mp4");
            let (engine, answered) = ended_while_refused(&sand, std::slice::from_ref(&file), &folder, ends)?;
            fs::set_permissions(&folder, fs::Permissions::from_mode(0o700))?;
            let why = io::Error::from_raw_os_error(13);
            let left = format!(
                "{} could not be removed ({why}), so they stay listed in the pending-export journal and the next start tries again",
                sand.real("exports/card.mp4").display()
            );
            let expected = match ends {
                Ends::Fails => CraftError::command_failed("export", format!("disk full; and {left}"), None),
                _ => CraftError::Internal { message: format!("boom mid-export; and {left}") },
            };
            assert_eq!(answered, Err(expected), "{ends:?}");
            assert!(file.exists(), "{ends:?}: a file the disk would not let go of is gone");
            assert!(fs::read_to_string(sand.file())?.contains("card.mp4"), "{ends:?}: the file is no longer listed");
            engine.close()?;
            sand.journal().process_ended();
            let restarted = sand.start()?;
            assert!(!file.exists() && !folder.exists(), "{ends:?}: the next start left the file: {:?}", restarted.recovery());
            assert_eq!(restarted.recovery().removed, [sand.real("exports/card.mp4"), sand.real("exports")], "{ends:?}");
        }
        Ok(())
    }

    /// What the disk refuses a cancelled export at its end.
    #[cfg(unix)]
    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    enum Refused {
        /// Its files: their folder takes no changes, so they stay.
        Files,
        /// The folder it made: the folder above takes no changes, so the files go and the folder stays.
        Folder,
        /// The clear: the journal's folder takes no changes.
        Journal,
    }

    /// A cancelled export the disk refuses something at its end. A file it will not let go of is not
    /// answered as a plain cancel: the error names it, and it stays listed, so the next start removes
    /// it. A folder it made that will not go once its files have gone holds nothing of the export, so
    /// the plain cancel is answered, and it stays listed for the next start to remove. Entries the
    /// journal will not clear once every file has gone leave the plain cancel too, since nothing of
    /// the export is left to copy: they name a path that is empty now, and a later export that lists
    /// it takes the entry over, so the file that export finishes there survives the next start.
    #[cfg(unix)]
    #[test]
    fn a_cancelled_export_the_disk_refuses_at_its_end_says_so_only_while_a_file_of_it_is_left() -> Test {
        use std::os::unix::fs::PermissionsExt;
        for refused in [Refused::Files, Refused::Folder, Refused::Journal] {
            let sand = Sandbox::new()?;
            if !permissions_hold(&sand)? {
                return Ok(());
            }
            let (folder, file, sound) =
                (sand.folders.container.join("exports"), sand.folders.container.join("exports/card.mp4"), sand.folders.container.join("exports/card.wav"));
            let locked = match refused {
                Refused::Files => folder.clone(),
                Refused::Folder => sand.folders.container.clone(),
                Refused::Journal => sand.folders.config.clone(),
            };
            let (engine, answered) = ended_while_refused(&sand, &[file.clone(), sound.clone()], &locked, Ends::Cancelled)?;
            fs::set_permissions(&locked, fs::Permissions::from_mode(0o700))?;
            let still = if refused == Refused::Folder { r#""path":"exports"}"# } else { "card.mp4" };
            assert!(fs::read_to_string(sand.file())?.contains(still), "{refused:?}: what the disk kept is no longer listed");
            match refused {
                Refused::Files => {
                    let why = io::Error::from_raw_os_error(13);
                    let named = format!(
                        "the export was cancelled but {} could not be removed ({why}), nor 1 more, so they stay listed in the pending-export journal and the next start tries again",
                        sand.real("exports/card.mp4").display()
                    );
                    assert_eq!(answered, Err(CraftError::io(named)));
                    assert!(file.exists() && sound.exists(), "a file the disk would not let go of is gone");
                }
                Refused::Folder => {
                    assert_eq!(answered, Err(CraftError::Cancelled), "a folder that holds nothing of the export was answered");
                    assert!(!file.exists() && !sound.exists() && folder.is_dir(), "the files went, or the folder the disk kept");
                }
                Refused::Journal => {
                    assert_eq!(answered, Err(CraftError::Cancelled));
                    assert!(!file.exists() && !sound.exists() && !folder.exists(), "the cancelled export left a file or its folder");
                    let mut later = sand.journal().pending();
                    later.list(std::slice::from_ref(&file))?;
                    sand.put("exports/card.mp4", b"the finished movie");
                    later.clear()?;
                }
            }
            engine.close()?;
            sand.journal().process_ended();
            let restarted = sand.start()?;
            if refused == Refused::Journal {
                assert_eq!(fs::read(&file)?, b"the finished movie", "the next start deleted a finished file: {:?}", restarted.recovery());
            } else {
                assert!(!file.exists() && !sound.exists() && !folder.exists(), "{refused:?}: {:?}", restarted.recovery());
            }
        }
        Ok(())
    }

    /// What left the entry of a path that a later export lists again.
    #[cfg(unix)]
    #[derive(Clone, Copy, Debug)]
    enum LeftBy {
        /// A start that could not delete the partial file a killed run wrote.
        Start,
        /// A cancelled export that could not delete its partial file.
        Cancel,
        /// A failed export that could not delete its partial file.
        Failure,
        /// A run killed before it wrote over the finished file at the path, whose entry no start has
        /// dealt with yet, since the start found another process holding the journal.
        KilledRunThatNeverWrote,
        /// An export that panicked while work it started went on to finish the file once the call
        /// had answered.
        PanicTheWorkOutlived,
    }

    /// What an export that finishes writes at the path it lists.
    #[cfg(unix)]
    const FINISHED: &[u8] = b"the finished movie";

    /// What a later run that is killed writes over [`FINISHED`]. A file is told from the one that was
    /// listed by its size and modification time, and a phone's clock ticks too coarsely to tell two
    /// writes a test makes in a row apart, so the size must differ.
    #[cfg(unix)]
    const PARTIAL_OVER_FINISHED: &[u8] = b"half a newer movie, cut short";
    #[cfg(unix)]
    const _: () = assert!(PARTIAL_OVER_FINISHED.len() != FINISHED.len());

    /// How the export that lists the path again ends.
    #[cfg(unix)]
    #[derive(Clone, Copy, Debug)]
    enum Then {
        /// It writes the file whole and finishes.
        Finishes,
        /// It writes the file whole, lists it again as finished, and fails at another of its items.
        FinishesItInAFailedQueue,
        /// It lists the file again without having written it, and fails: what is there is not its own.
        ListsItAgainUnwrittenAndFails,
        /// It is cancelled before it writes.
        IsCancelled,
        /// It is killed before it writes.
        IsKilled,
    }

    #[cfg(unix)]
    impl Then {
        /// An export in `sand` that lists `path`, about to write it, and then ends so.
        fn end_an_export_of(self, sand: &Sandbox, path: &Path) -> Test {
            let mut export = sand.journal().pending();
            export.list(&[path.to_path_buf()])?;
            match self {
                Then::Finishes => {
                    fs::write(path, FINISHED)?;
                    export.clear()?;
                }
                Then::FinishesItInAFailedQueue => {
                    fs::write(path, FINISHED)?;
                    export.list(&[path.to_path_buf()])?;
                    export.remove()?;
                }
                Then::ListsItAgainUnwrittenAndFails => {
                    export.list(&[path.to_path_buf()])?;
                    export.remove()?;
                }
                Then::IsCancelled => export.remove()?,
                Then::IsKilled => export.killed(),
            }
            Ok(())
        }
    }

    /// An entry a start, a cancel or a failure could not deal with stays listed, as does one a panic
    /// whose work outlived the call leaves, and an export that lists its path again takes the entry
    /// over with what was there before the run that left it. The file that export finishes there
    /// survives the next start. One stopped before it writes, by a cancel or a
    /// kill, has the partial file the earlier run left deleted, and a finished file that was there
    /// before that run kept, as the earlier entry would have had them.
    #[cfg(unix)]
    #[test]
    fn an_export_that_lists_a_path_still_listed_takes_its_entry_over() -> Test {
        use std::os::unix::fs::PermissionsExt;
        // Every case is run and the faults listed together, so a fault in one never hides another.
        let mut faults = Vec::new();
        for left in [LeftBy::Start, LeftBy::Cancel, LeftBy::Failure, LeftBy::KilledRunThatNeverWrote, LeftBy::PanicTheWorkOutlived] {
            for then in [Then::Finishes, Then::FinishesItInAFailedQueue, Then::ListsItAgainUnwrittenAndFails, Then::IsCancelled, Then::IsKilled] {
                let sand = Sandbox::new()?;
                if !permissions_hold(&sand)? {
                    return Ok(());
                }
                let (locked, path) = (sand.folders.container.join("locked"), sand.folders.container.join("locked/card.mp4"));
                let lock_up = |mode| fs::set_permissions(&locked, fs::Permissions::from_mode(mode));
                let engine = match left {
                    LeftBy::Start => {
                        sand.put("locked/card.mp4", b"half");
                        sand.write_journal_with(&[entry("locked/card.mp4")], &[entry("locked")]);
                        lock_up(0o500)?;
                        sand.start()?
                    }
                    LeftBy::Cancel | LeftBy::Failure => {
                        let ends = if matches!(left, LeftBy::Cancel) { Ends::Cancelled } else { Ends::Fails };
                        let (engine, answered) = ended_while_refused(&sand, std::slice::from_ref(&path), &locked, ends)?;
                        assert!(answered.is_err(), "{left:?}: the export removed a file it could not");
                        engine
                    }
                    LeftBy::KilledRunThatNeverWrote => {
                        sand.put("locked/card.mp4", b"a finished movie");
                        let mut killed = sand.journal().pending();
                        killed.list(std::slice::from_ref(&path))?;
                        killed.killed();
                        let _other = held_elsewhere(&sand)?;
                        sand.start()?
                    }
                    LeftBy::PanicTheWorkOutlived => {
                        let listed = path.clone();
                        let (keep, kept) = mpsc::channel();
                        let script: Script = Box::new(move |_, list_outputs| {
                            list_outputs(std::slice::from_ref(&listed))?;
                            fs::create_dir_all(listed.parent().unwrap()).unwrap();
                            fs::write(&listed, b"half").unwrap();
                            keep.send(crate::export::work_outlives_the_call()).unwrap();
                            ends_as("panics", Value::Null)
                        });
                        let engine = sand.start_running(script)?;
                        let answered = engine.request_with_progress("export", Value::Null, |_, _, _| {}, &CancelToken::new());
                        assert_eq!(answered, Err(CraftError::Internal { message: "boom mid-export".to_string() }), "{left:?}");
                        fs::write(&path, b"what the work finished once the call had answered")?;
                        // The work has ended: its handle drops, and its entry goes over to be taken.
                        drop(kept.recv()?);
                        engine
                    }
                };
                lock_up(0o700)?;
                assert!(fs::read_to_string(sand.file())?.contains("card.mp4"), "{left:?}: the path is not listed");
                then.end_an_export_of(&sand, &path)?;
                engine.close()?;
                sand.journal().process_ended();
                let restarted = sand.start()?;
                let due: Option<&[u8]> = match (then, left) {
                    (Then::Finishes | Then::FinishesItInAFailedQueue, _) => Some(FINISHED),
                    (_, LeftBy::KilledRunThatNeverWrote) => Some(b"a finished movie"),
                    _ => None,
                };
                let now = fs::read(&path).ok();
                if now.as_deref() != due {
                    let (now, due) = (now.as_deref().map(String::from_utf8_lossy), due.map(String::from_utf8_lossy));
                    faults.push(format!("{left:?}, then {then:?}: the next start left {now:?} where {due:?} was due ({:?})", restarted.recovery()));
                }
            }
        }
        assert!(faults.is_empty(), "{faults:#?}");
        Ok(())
    }

    /// Every path a listing is refused for: one outside the container however it is spelt, a link
    /// out of it, the container itself, a folder, a dangling link and a relative path. The listing
    /// fails, nothing is listed, and an export that passes the refusal on never writes.
    #[cfg(unix)]
    #[test]
    fn a_listing_of_a_path_outside_the_container_is_refused() -> Test {
        let sand = Sandbox::new()?;
        let container = &sand.folders.container;
        std::os::unix::fs::symlink(sand.outside.join("photo.jpg"), container.join("dangling.mp4"))?;
        std::os::unix::fs::symlink(&sand.outside, container.join("out"))?;
        fs::write(sand.outside.join("there.mp4"), b"not ours")?;
        std::os::unix::fs::symlink(sand.outside.join("there.mp4"), container.join("link.mp4"))?;
        let refused = [
            (sand.outside.join("card.mp4"), "outside the container"),
            (container.join("..").join("outside").join("card.mp4"), "outside the container"),
            (container.join("out").join("card.mp4"), "outside the container"),
            (container.join("link.mp4"), "outside the container"),
            (container.clone(), "outside the container"),
            (container.join("dangling.mp4"), "a folder or a link"),
            (container.join("cache"), "a folder or a link"),
            (PathBuf::from("card.mp4"), "must be absolute"),
        ];
        for (path, why) in refused {
            let mut export = sand.journal().pending();
            let listed = export.list(&[container.join("fine.mp4"), path.clone()]);
            assert!(matches!(&listed, Err(error) if error.to_string().contains(why)), "{}: {listed:?}", path.display());
            assert!(!sand.file().exists(), "a refused listing of {} wrote the journal", path.display());
        }
        let output = sand.outside.join("card.mp4");
        let written = output.clone();
        let script: Script = Box::new(move |_, list_outputs| {
            list_outputs(std::slice::from_ref(&written))?;
            fs::write(&written, b"never").unwrap();
            Ok(Value::Null)
        });
        let engine = sand.start_running(script)?;
        let answered = engine.request_with_progress("export", Value::Null, |_, _, _| {}, &CancelToken::new());
        assert!(matches!(answered, Err(CraftError::Io { .. })), "{answered:?}");
        assert!(!output.exists() && !sand.file().exists());
        Ok(())
    }

    /// A journal edited or damaged to name what no export writes deletes none of it, and says why:
    /// an absolute path, a climb out with `..`, the container itself, a folder, a link out, a folder
    /// that is a link out, and a listed file someone replaced with a link to a file of the app's.
    /// Only the one listed file inside the container is deleted.
    #[cfg(unix)]
    #[test]
    fn a_start_never_deletes_what_it_must_not() -> Test {
        let sand = Sandbox::new()?;
        let stranger = sand.outside.join("photo.jpg");
        fs::write(&stranger, b"not ours")?;
        let precious = sand.put("precious.mov", b"the user's own");
        let container = &sand.folders.container;
        std::os::unix::fs::symlink(&stranger, container.join("link-out.mp4"))?;
        std::os::unix::fs::symlink(&sand.outside, container.join("out"))?;
        std::os::unix::fs::symlink(&precious, container.join("swapped.mp4"))?;
        let partial = sand.put("card.mp4", b"half");
        sand.write_journal(&[
            entry(&stranger.display().to_string()),
            entry(&precious.display().to_string()),
            entry("../outside/photo.jpg"),
            entry("exports/../../outside/photo.jpg"),
            entry(""),
            entry("."),
            entry("cache"),
            entry("link-out.mp4"),
            entry("out/photo.jpg"),
            entry("swapped.mp4"),
            entry("card.mp4"),
        ]);

        let engine = sand.start()?;
        assert_eq!(fs::read(&stranger)?, b"not ours", "a file outside the container was deleted");
        assert_eq!(fs::read(&precious)?, b"the user's own", "a file behind a link was deleted");
        for kept in ["link-out.mp4", "out", "swapped.mp4"] {
            assert!(fs::symlink_metadata(container.join(kept)).is_ok(), "the link {kept} was deleted");
        }
        assert!(container.join("cache").is_dir() && container.is_dir());
        assert!(!partial.exists(), "the listed file inside the container was kept");
        let recovery = engine.recovery();
        assert_eq!(recovery.removed, [sand.real("card.mp4")]);
        assert_eq!(recovery.refused.len(), 10, "{recovery:?}");
        assert!(!sand.file().exists(), "refused entries stayed listed");
        Ok(())
    }

    /// A journal whose content is no journal names no file: the start deletes nothing, goes on,
    /// replaces it, and says what it found. A listing that takes it, with no journal set aside,
    /// replaces it too.
    #[test]
    fn a_damaged_journal_is_answered_replaced_and_the_engine_starts() -> Test {
        let too_long = format!("{{\"outputs\": [{{\"path\": \"card.mp4\"}}]}}{}", " ".repeat(usize::try_from(MAX_JOURNAL_BYTES)?));
        let damaged = [
            "{\"outputs\": [{\"path\": \"card",
            "",
            r#"{"outputs": ["card.mp4"]}"#,
            r#"{"outputs": [{"path": 1}]}"#,
            r#"{"outputs": [{"path": "card.mp4", "bytes": "four"}]}"#,
            r#"{"outputs": [{"path": "card.mp4", "modified": 1}]}"#,
            r#"{"outputs": [{"path": "card.mp4", "export": "one"}]}"#,
            r#"{"outputs": [{"path": "card.mp4", "left": "gone"}]}"#,
            r#"{"outputs": [{"path": "card.mp4", "left": {"file": 1, "bytes": 4}}]}"#,
            r#"{"outputs": [{"path": "card.mp4", "left": {"file": 1, "changed": 2}}]}"#,
            r#"{"outputs": [{"path": "card.mp4", "left": {"bytes": 4, "changed": 2}}]}"#,
            r#"{"files": []}"#,
            r#"{"outputs": [{"path": "card.mp4"}], "folders": "exports"}"#,
            r#"{"outputs": [{"path": "card.mp4"}], "folders": [{"path": 1}]}"#,
            r#"{"outputs": [{"path": "card.mp4"}], "folders": ["exports"]}"#,
            r#"{"outputs": [{"path": "card.mp4"}], "folders": [{"path": "exports", "export": [1]}]}"#,
            r#"{"outputs": [{"path": "card.mp4"}], "ownFolders": "exports"}"#,
            r#"{"outputs": [{"path": "card.mp4"}], "ownFolders": [{"path": 1}]}"#,
            "\u{0}\u{1}",
            too_long.as_str(),
        ];
        for content in damaged {
            let sand = Sandbox::new()?;
            let kept = sand.put("card.mp4", b"half");
            fs::write(sand.file(), content)?;
            let engine = sand.start()?;
            let shown = content.get(..40).unwrap_or(content);
            assert!(kept.exists(), "{shown:?}: a file was deleted on the word of a damaged journal");
            assert_eq!(engine.recovery().journal.len(), 1, "{shown:?}: {:?}", engine.recovery());
            assert!(!sand.file().exists(), "{shown:?}: the damaged journal was kept");
        }
        let sand = Sandbox::new()?;
        fs::write(sand.file(), "\u{0}\u{1}")?;
        let mut export = sand.journal().pending();
        export.list(&[sand.folders.container.join("card.mp4")])?;
        assert!(shelved(&sand)?.is_empty(), "a listing set aside a damaged journal with none waiting");
        let now = fs::read_to_string(sand.file())?;
        assert!(now.contains("card.mp4") && !now.contains(TAKEN), "the listing did not replace the damaged journal with its own: {now}");
        export.clear()?;
        Ok(())
    }

    /// A listing in `sand`'s journal is refused with an `Io` error whose message holds `why`.
    fn assert_listing_refused(sand: &Sandbox, why: &str) {
        let refused = sand.journal().pending().list(&[sand.folders.container.join("other.mp4")]);
        assert!(matches!(&refused, Err(CraftError::Io { message }) if message.contains(why)), "{refused:?}");
    }

    /// A start now removes `card.mp4`, the one file the journal listed, and listings work again.
    fn assert_start_frees_the_journal(sand: &Sandbox) -> Test {
        let later = sand.start()?;
        assert_eq!(later.recovery().removed, [sand.real("card.mp4")], "{:?}", later.recovery());
        sand.journal().pending().list(&[sand.folders.container.join("other.mp4")])?;
        Ok(())
    }

    /// A handle on the journal's lock file, as another process would open it.
    fn lock_handle(sand: &Sandbox) -> io::Result<File> {
        open_lock(&sand.folders.config.join(LOCK_FILE))
    }

    /// The journal's lock, taken as another process takes it, through a handle of its own, until the
    /// hold drops.
    fn held_elsewhere(sand: &Sandbox) -> io::Result<Hold> {
        let handle = lock_handle(sand)?;
        handle.lock()?;
        Ok(Hold(handle))
    }

    /// Whether another process could take the journal's lock now: a handle of its own on the lock file,
    /// as another process has, takes it, and lets it go as a hold does, whether it took it or not, since
    /// unlocking a handle that holds nothing changes nothing.
    fn lock_is_free(sand: &Sandbox) -> io::Result<bool> {
        let probe = lock_handle(sand)?;
        let free = probe.try_lock().is_ok();
        drop(Hold(probe));
        Ok(free)
    }

    /// The journals set aside in the config folder, with what each holds.
    fn shelved(sand: &Sandbox) -> std::result::Result<Vec<PathBuf>, io::Error> {
        let mut found = Vec::new();
        for entry in fs::read_dir(&sand.folders.config)? {
            let path = entry?.path();
            if path.file_name().is_some_and(|name| name.to_string_lossy().starts_with(SHELF_PREFIX)) {
                found.push(path);
            }
        }
        Ok(found)
    }

    /// The folders of an output may not exist yet when it is listed (a segment's numbered folder):
    /// the file is still found at the next start, and the folder its writer made goes after it.
    #[test]
    fn a_file_in_a_folder_made_after_it_was_listed_is_found_at_the_next_start() -> Test {
        let sand = Sandbox::new()?;
        let mut export = sand.journal().pending();
        export.list(&[sand.folders.container.join("card_001/card_00000.png")])?;
        sand.put("card_001/card_00000.png", b"half");
        export.killed();
        let engine = sand.start()?;
        assert_eq!(engine.recovery().removed, [sand.real("card_001/card_00000.png"), sand.real("card_001")], "{:?}", engine.recovery());
        Ok(())
    }

    /// The folders a listed file's path needs that are not there when it is listed are kept apart from
    /// the files, each once however many files of a sequence and however many listings name it, and a
    /// folder that is there is never kept: it is not the export's.
    #[test]
    fn the_folders_a_listing_needs_are_kept_apart_once_each() -> Test {
        let sand = Sandbox::new()?;
        let container = &sand.folders.container;
        sand.put("kept/old.png", b"there before");
        let mut export = sand.journal().pending();
        export.list(&[container.join("seq/a/f_00000.png"), container.join("seq/a/f_00001.png"), container.join("kept/f_00000.png")])?;
        export.list(&[container.join("seq/a/f_00002.png"), container.join("seq/b/f_00000.png"), container.join("top.png")])?;
        let journal: Value = serde_json::from_slice(&fs::read(sand.file())?)?;
        // Every entry of one listing names the same export, by [`EXPORT`].
        let by = export.export;
        assert_eq!(journal[FOLDERS], json!([{ PATH: "seq/a", EXPORT: by }, { PATH: "seq", EXPORT: by }, { PATH: "seq/b", EXPORT: by }]), "{journal}");
        assert_eq!(journal[OUTPUTS].as_array().map(Vec::len), Some(6), "{journal}");
        export.clear()?;
        assert!(!sand.file().exists());
        // A listing of files whose folders are all there keeps no folder list at all.
        let mut plain = sand.journal().pending();
        plain.list(&[container.join("kept/f_00001.png"), container.join("top.png")])?;
        let journal: Value = serde_json::from_slice(&fs::read(sand.file())?)?;
        assert_eq!(journal.get(FOLDERS), None, "{journal}");
        plain.clear()?;
        Ok(())
    }

    /// The acceptance for folders: a killed export leaves the container as it found it. Its files go
    /// first, then each folder it made, the deepest first, once it holds nothing; a folder it made
    /// that holds a file it did not write stays, and so does a folder that was there before it.
    #[test]
    fn a_restart_removes_the_folders_a_killed_export_made_once_they_hold_nothing() -> Test {
        let sand = Sandbox::new()?;
        let container = &sand.folders.container;
        sand.put("kept/old.png", b"there before");
        let listed = ["a/b/one.png", "a/b/two.png", "a/three.png", "kept/four.png", "shared/five.png"];
        let mut export = sand.journal().pending();
        export.list(&listed.map(|name| container.join(name)))?;
        // The writer reached all but `two.png`, and someone put a file of their own beside `five.png`.
        for name in ["a/b/one.png", "a/three.png", "kept/four.png", "shared/five.png"] {
            sand.put(name, b"half");
        }
        let theirs = sand.put("shared/notes.txt", b"not the export's");
        export.killed();

        let engine = sand.start()?;
        let recovery = engine.recovery();
        let real = |names: &[&str]| names.iter().map(|name| sand.real(name)).collect::<Vec<_>>();
        assert_eq!(recovery.removed, real(&["a/b/one.png", "a/three.png", "kept/four.png", "shared/five.png", "a/b", "a"]), "{recovery:?}");
        assert_eq!(recovery.untouched, real(&["shared"]), "{recovery:?}");
        assert!(recovery.refused.is_empty() && recovery.failed.is_empty() && recovery.journal.is_empty(), "{recovery:?}");
        assert!(!container.join("a").exists(), "a folder the export made was left");
        assert_eq!(fs::read(container.join("kept/old.png"))?, b"there before", "a folder that was there lost what it held");
        assert_eq!(fs::read(&theirs)?, b"not the export's", "a file the export did not write was deleted");
        assert!(!sand.file().exists(), "the journal was not cleared");
        Ok(())
    }

    /// Two exports that each listed a file below a folder neither found there leave it listed twice;
    /// a start deals with it once, and reports a folder it leaves once.
    #[test]
    fn a_folder_two_killed_exports_listed_is_dealt_with_and_reported_once() -> Test {
        let sand = Sandbox::new()?;
        let container = &sand.folders.container;
        let (mut one, mut two) = (sand.journal().pending(), sand.journal().pending());
        one.list(&[container.join("shared/one.png")])?;
        two.list(&[container.join("shared/two.png")])?;
        sand.put("shared/one.png", b"half");
        sand.put("shared/notes.txt", b"not the export's");
        one.killed();
        two.killed();

        let engine = sand.start()?;
        assert_eq!(engine.recovery().removed, [sand.real("shared/one.png")], "{:?}", engine.recovery());
        assert_eq!(engine.recovery().untouched, [sand.real("shared")], "{:?}", engine.recovery());
        assert!(!sand.file().exists());
        Ok(())
    }

    /// A folder entry is removed only as the empty folder it names: one that is now a link, out of the
    /// container or not, or a file, is refused and nothing it reaches is touched, and one that is not
    /// there is no answer at all.
    #[cfg(unix)]
    #[test]
    fn a_listed_folder_is_never_removed_through_a_link_or_as_a_file() -> Test {
        let sand = Sandbox::new()?;
        let container = &sand.folders.container;
        fs::write(sand.outside.join("photo.jpg"), b"not ours")?;
        std::os::unix::fs::symlink(&sand.outside, container.join("out"))?;
        fs::create_dir(container.join("inner"))?;
        std::os::unix::fs::symlink(container.join("inner"), container.join("linked"))?;
        sand.put("plain", b"a file where a folder was listed");
        sand.write_journal_with(&[], &[entry("out"), entry("linked"), entry("plain"), entry("gone"), entry("../outside")]);

        let engine = sand.start()?;
        let recovery = engine.recovery();
        assert!(recovery.removed.is_empty() && recovery.untouched.is_empty() && recovery.failed.is_empty(), "{recovery:?}");
        let why = |name: &str| recovery.refused.iter().find(|(path, _)| path.ends_with(name)).map(|(_, why)| why.as_str());
        assert_eq!(recovery.refused.len(), 4, "{recovery:?}");
        assert_eq!(why("out"), Some("it is a symbolic link, not a folder a writer makes"));
        assert_eq!(why("linked"), Some("it is a symbolic link, not a folder a writer makes"));
        assert_eq!(why("plain"), Some("it is a file, not a folder a writer makes"));
        assert!(why("../outside").is_some_and(|why| why.contains("it must be a plain name below it")), "{recovery:?}");
        assert_eq!(fs::read(sand.outside.join("photo.jpg"))?, b"not ours");
        assert!(fs::symlink_metadata(container.join("out"))?.file_type().is_symlink() && container.join("inner").is_dir());
        assert!(container.join("plain").is_file() && sand.outside.is_dir());
        assert!(!sand.file().exists(), "refused folders stayed listed");
        Ok(())
    }

    /// A journal the disk will not read is set aside whole, so no export is refused for it and a later
    /// start that can read it deals with what it lists, then removes it.
    #[cfg(unix)]
    #[test]
    fn a_journal_the_disk_will_not_read_is_set_aside_for_a_later_start() -> Test {
        use std::os::unix::fs::PermissionsExt;
        let sand = Sandbox::new()?;
        let partial = sand.put("card.mp4", b"half");
        sand.write_journal(&[entry("card.mp4")]);
        let before = fs::read(sand.file())?;
        fs::set_permissions(sand.file(), fs::Permissions::from_mode(0o000))?;
        if fs::read(sand.file()).is_ok() {
            // A user the permissions do not hold back (root) cannot make the disk refuse this way.
            return Ok(());
        }

        let engine = sand.start()?;
        assert!(partial.exists(), "a file was deleted on the word of a journal nobody read");
        assert_eq!(engine.recovery().journal.len(), 1, "{:?}", engine.recovery());
        let shelf = shelved(&sand)?;
        assert_eq!(shelf.len(), 1, "the unread journal was not set aside");
        assert!(engine.recovery().journal.iter().any(|line| line.contains("cannot read") && line.contains("set aside")), "{:?}", engine.recovery());
        assert!(!sand.file().exists());
        sand.journal().pending().list(&[sand.folders.container.join("other.mp4")])?;

        // The disk will not read it at the next start either: the answer names it again.
        let again = sand.start()?;
        assert!(partial.exists() && again.recovery().journal.iter().any(|line| line.contains("stays set aside")), "{:?}", again.recovery());
        let one = shelf.first().ok_or("no shelf")?;
        fs::set_permissions(one, fs::Permissions::from_mode(0o600))?;
        assert_eq!(fs::read(one)?, before, "the unread journal was changed");

        let engine = sand.start()?;
        assert!(!partial.exists(), "a later start that can read the journal kept the partial file");
        assert_eq!(engine.recovery().removed, [sand.real("card.mp4")]);
        assert!(shelved(&sand)?.is_empty(), "a journal that was read was kept");
        assert!(engine.recovery().journal.iter().any(|line| line.contains("read the set-aside journal")), "{:?}", engine.recovery());
        Ok(())
    }

    /// A journal the disk stops reading mid-run is replaced whole from what the process knows it
    /// holds, the held entries and every running export's: nothing is refused and nothing set aside.
    #[cfg(unix)]
    #[test]
    fn a_listing_after_the_disk_stops_reading_the_journal_replaces_it() -> Test {
        use std::os::unix::fs::PermissionsExt;
        let sand = Sandbox::new()?;
        if !permissions_hold(&sand)? {
            return Ok(());
        }
        sand.start()?;
        let mut first = sand.journal().pending();
        first.list(&[sand.folders.container.join("first.mp4")])?;
        fs::set_permissions(sand.file(), fs::Permissions::from_mode(0o000))?;
        let mut second = sand.journal().pending();
        second.list(&[sand.folders.container.join("second.mp4")])?;
        let now = fs::read_to_string(sand.file())?;
        assert!(now.contains("first.mp4") && now.contains("second.mp4"), "{now}");
        assert!(shelved(&sand)?.is_empty(), "a journal was set aside mid-run");
        first.clear()?;
        second.clear()?;
        assert!(!sand.file().exists());
        Ok(())
    }

    /// The folders an export made are kept through every way the journal stops being read: one the
    /// disk will not read at a start is set aside whole and a later start removes the folders it lists
    /// after its files; one it stops reading mid-run is replaced with the folders the process knows;
    /// and a journal of an older build, which has no folder list, or of a newer one, which has keys
    /// this one does not know, is read for what it lists.
    #[cfg(unix)]
    #[test]
    fn the_folders_an_export_made_survive_an_unreadable_journal_and_an_older_or_newer_one() -> Test {
        use std::os::unix::fs::PermissionsExt;
        let sand = Sandbox::new()?;
        if !permissions_hold(&sand)? {
            return Ok(());
        }
        let container = &sand.folders.container;
        let mut export = sand.journal().pending();
        export.list(&[container.join("seq/take/f_00000.png")])?;
        let (frame, folder) = (sand.put("seq/take/f_00000.png", b"half"), container.join("seq"));
        export.killed();
        fs::set_permissions(sand.file(), fs::Permissions::from_mode(0o000))?;
        let engine = sand.start()?;
        assert!(frame.exists(), "a file was deleted on the word of a journal nobody read: {:?}", engine.recovery());
        let shelf = shelved(&sand)?;
        assert_eq!(shelf.len(), 1, "the unread journal was not set aside");
        for one in &shelf {
            fs::set_permissions(one, fs::Permissions::from_mode(0o600))?;
        }
        let later = sand.start()?;
        assert_eq!(later.recovery().removed, [sand.real("seq/take/f_00000.png"), sand.real("seq/take"), sand.real("seq")], "{:?}", later.recovery());
        assert!(!folder.exists() && shelved(&sand)?.is_empty() && !sand.file().exists());

        // The disk stops reading the journal while two exports run: the second's listing writes the
        // first's folders with its own.
        let (mut first, mut second) = (sand.journal().pending(), sand.journal().pending());
        first.list(&[container.join("made/f_00000.png")])?;
        fs::set_permissions(sand.file(), fs::Permissions::from_mode(0o000))?;
        second.list(&[container.join("other.png")])?;
        let now: Value = serde_json::from_slice(&fs::read(sand.file())?)?;
        assert_eq!(now[FOLDERS], json!([{ PATH: "made", EXPORT: first.export }]), "{now}");
        first.clear()?;
        second.clear()?;
        assert!(!sand.file().exists());

        // A newer build writes keys this build does not read, and an older one wrote no folder list.
        let old = sand.put("old.mp4", b"half");
        let made = sand.put("new/f.png", b"half");
        fs::write(sand.file(), json!({ OUTPUTS: [entry("new/f.png")], FOLDERS: [entry("new")], "version": 9 }).to_string())?;
        let engine = sand.start()?;
        assert!(!made.exists() && !container.join("new").exists() && old.exists(), "{:?}", engine.recovery());
        assert_eq!(engine.recovery().removed, [sand.real("new/f.png"), sand.real("new")]);
        sand.write_journal(&[entry("old.mp4")]);
        let engine = sand.start()?;
        assert!(!old.exists() && engine.recovery().removed == [sand.real("old.mp4")], "{:?}", engine.recovery());
        Ok(())
    }

    /// A start that cannot lock the journal, because the lock cannot be opened or taken for a reason
    /// other than another process holding it, has no cross-process owner of the journal and cannot
    /// tell an entry another process's live writer is keeping from a killed run's left one: it deals
    /// with nothing, neither an entry nor a file one lists. Here the lock's name holds a folder,
    /// which no opening for writing can open. The entry of the writer's file, still absent as it was
    /// listed, stays listed, so the write that ends the writer's work is not left untracked; the
    /// first start that can lock the journal again deletes it, as a killed run's.
    #[test]
    fn a_start_that_cannot_lock_the_journal_deals_with_nothing_a_live_writer_may_own() -> Test {
        let sand = Sandbox::new()?;
        fs::create_dir(sand.folders.config.join(LOCK_FILE))?;
        sand.write_journal(&[entry("card.mp4")]);
        let start = sand.start()?;
        assert!(start.recovery().removed.is_empty(), "{:?}", start.recovery());
        assert!(start.recovery().journal.iter().any(|line| line.contains("cannot lock") && line.contains("nothing is dealt with")), "{:?}", start.recovery());
        assert!(fs::read_to_string(sand.file())?.contains("card.mp4"), "a start with no usable lock cleared an entry a live writer may still own");
        // The writer ends: the file its entry waited on is there now, and stayed listed until the
        // start that can lock the journal again deleted it.
        sand.put("card.mp4", b"finished after the writer ended");
        fs::remove_dir(sand.folders.config.join(LOCK_FILE))?;
        let later = sand.start()?;
        assert_eq!(later.recovery().removed, [sand.real("card.mp4")], "{:?}", later.recovery());
        Ok(())
    }

    /// An export that finished while the disk would not read the journal keeps its files, even when
    /// another engine started meanwhile: no copy of the journal holding its entries was set aside
    /// where its clear could not reach, so no later start, once the disk reads again, deletes what it
    /// wrote.
    #[cfg(unix)]
    #[test]
    fn a_finished_export_keeps_its_files_when_the_disk_stopped_reading_the_journal() -> Test {
        use std::os::unix::fs::PermissionsExt;
        for another_engine_starts in [false, true] {
            let sand = Sandbox::new()?;
            if !permissions_hold(&sand)? {
                return Ok(());
            }
            let (output, journal, folders) = (sand.folders.container.join("card.mp4"), sand.file(), sand.folders.clone());
            let script: Script = Box::new(move |_, list_outputs| {
                list_outputs(std::slice::from_ref(&output))?;
                fs::write(&output, b"a finished movie").unwrap();
                fs::set_permissions(&journal, fs::Permissions::from_mode(0o000)).unwrap();
                if another_engine_starts {
                    // Its start meets the unreadable journal before this export's clear does.
                    Engine::start_in(&folders, Scripted::idle(), GpuChoice::CpuOnly).unwrap();
                }
                Ok(json!({"done": true}))
            });
            let engine = sand.start_running(script)?;
            let answered = engine.request_with_progress("export", Value::Null, |_, _, _| {}, &CancelToken::new());
            assert_eq!(answered, Ok(json!({"done": true})));
            // The disk reads every file again, and the process ends.
            let shelves = shelved(&sand)?;
            for shelf in &shelves {
                fs::set_permissions(shelf, fs::Permissions::from_mode(0o600))?;
            }
            sand.journal().process_ended();
            let later = sand.start()?;
            let kept = fs::read(sand.folders.container.join("card.mp4"))?;
            assert_eq!(kept, b"a finished movie", "another engine started: {another_engine_starts}; a later start deleted what a finished export wrote");
            assert!(shelves.is_empty() && later.recovery().removed.is_empty(), "{shelves:?} {:?}", later.recovery());
        }
        Ok(())
    }

    /// Several journals set aside: while one cannot be read, a start deals with none of them and says
    /// so of each, removing none; once every one reads, it deals with what each lists, keeps in the
    /// journal what it could not delete so nothing listed is lost, removes them all, and says one line
    /// for each.
    #[cfg(unix)]
    #[test]
    fn several_set_aside_journals_are_each_dealt_with_and_answered() -> Test {
        let sand = Sandbox::new()?;
        if !permissions_hold(&sand)? {
            return Ok(());
        }
        let shelf = |n: u32| sand.folders.config.join(format!("{SHELF_PREFIX}0-{n}.json"));
        let partial = sand.put("card.mp4", b"half");
        let stuck = sand.put("locked/frame.png", b"half");
        fs::write(shelf(1), json!({ OUTPUTS: [entry("card.mp4")] }).to_string())?;
        fs::write(shelf(2), json!({ OUTPUTS: [entry("locked/frame.png")] }).to_string())?;
        fs::write(shelf(3), json!({ OUTPUTS: [entry("later.mp4")] }).to_string())?;
        set_mode(&shelf(3), 0o000)?;
        let real = |n: u32| real_shelf(&sand, &shelf(n));

        let first = sand.start()?;
        assert_eq!(first.recovery().journal, [stays_unread(&real(3)?), waits(&real(1)?), waits(&real(2)?)]);
        assert!(partial.exists() && stuck.exists() && first.recovery().removed.is_empty(), "{:?}", first.recovery());
        assert_eq!(shelved(&sand)?.len(), 3, "a set-aside journal that waits was removed");

        set_mode(&shelf(3), 0o600)?;
        let locked = sand.folders.container.join("locked");
        set_mode(&locked, 0o500)?;
        let engine = sand.start()?;
        set_mode(&locked, 0o700)?;
        let recovery = engine.recovery();
        assert!(!partial.exists() && stuck.exists(), "{recovery:?}");
        assert_eq!(recovery.removed, [sand.real("card.mp4")]);
        assert_eq!(recovery.failed.len(), 1, "{recovery:?}");
        assert!(fs::read_to_string(sand.file())?.contains("locked/frame.png"), "what a set-aside journal listed was lost");
        assert!(shelved(&sand)?.is_empty(), "a set-aside journal that was read was kept");
        assert_eq!(recovery.journal, [read_and_removed(&real(1)?), read_and_removed(&real(2)?), read_and_removed(&real(3)?)]);
        Ok(())
    }

    /// At most [`MAX_SET_ASIDE`] journals wait set aside: past that a start leaves the unread journal
    /// where it is and refuses listings, naming it, and a later start that reads it deals with it. One
    /// set aside that reads waits with the rest, and says so; one that is no journal stays too, since
    /// nothing records yet what its going costs.
    #[cfg(unix)]
    #[test]
    fn set_aside_journals_are_bounded() -> Test {
        use std::os::unix::fs::PermissionsExt;
        let sand = Sandbox::new()?;
        if !permissions_hold(&sand)? {
            return Ok(());
        }
        let shelf = |n: usize| sand.folders.config.join(format!("{SHELF_PREFIX}0-{n}.json"));
        for n in 0..MAX_SET_ASIDE {
            fs::write(shelf(n), if n == 1 { b"{".as_slice() } else { b"{\"outputs\": []}".as_slice() })?;
            fs::set_permissions(shelf(n), fs::Permissions::from_mode(if n < 2 { 0o600 } else { 0o000 }))?;
        }
        let partial = sand.put("card.mp4", b"half");
        sand.write_journal(&[entry("card.mp4")]);
        fs::set_permissions(sand.file(), fs::Permissions::from_mode(0o000))?;

        let engine = sand.start()?;
        assert_eq!(shelved(&sand)?.len(), MAX_SET_ASIDE, "a journal was set aside past the bound, or one went while nothing was written");
        assert!(sand.file().exists() && partial.exists());
        assert!(engine.recovery().journal.iter().any(|line| line.contains("cannot be set aside")), "{:?}", engine.recovery());
        let not_json = serde_json::from_slice::<Value>(b"{").err().ok_or("the damage reads as JSON")?;
        let kept = format!(
            "the pending-export journal {} is not JSON: {not_json}; it names no file to delete, and goes when a start can write the journal",
            real_shelf(&sand, &shelf(1))?.display()
        );
        assert!(engine.recovery().journal.ends_with(&[waits(&real_shelf(&sand, &shelf(0))?), kept]), "{:?}", engine.recovery());
        assert_listing_refused(&sand, "until a start reads it");

        fs::set_permissions(sand.file(), fs::Permissions::from_mode(0o600))?;
        assert_start_frees_the_journal(&sand)
    }

    /// A journal that is no journal never waits set aside, so it refuses nothing however many wait: with
    /// [`MAX_SET_ASIDE`] set aside and one of them unreadable, a listing and a start each replace it by
    /// one that records that every set-aside entry of a file yields, and once every one reads, none of
    /// the files they list is deleted.
    #[cfg(unix)]
    #[test]
    fn a_journal_that_is_no_journal_is_replaced_however_many_wait() -> Test {
        let sand = Sandbox::new()?;
        if !permissions_hold(&sand)? {
            return Ok(());
        }
        let shelf = |n: usize| sand.folders.config.join(format!("{SHELF_PREFIX}0-{n}.json"));
        for n in 0..MAX_SET_ASIDE {
            sand.put(&format!("p{n}.mp4"), b"half");
            fs::write(shelf(n), json!({ OUTPUTS: [entry(&format!("p{n}.mp4"))] }).to_string())?;
        }
        set_mode(&shelf(0), 0o000)?;
        let every = || -> std::result::Result<bool, Box<dyn std::error::Error>> {
            Ok(serde_json::from_slice::<Value>(&fs::read(sand.file())?)?.get(TAKEN) == Some(&json!(EVERY)))
        };
        fs::write(sand.file(), b"{")?;
        let mut export = sand.journal().pending();
        export.list(&[sand.folders.container.join("new.mp4")])?;
        export.clear()?;
        assert!(every()?, "the listing did not record that every set-aside entry yields");
        fs::write(sand.file(), b"{")?;
        let start = sand.start()?;
        assert!(!start.recovery().journal.iter().any(|line| line.contains("cannot be set aside")), "{:?}", start.recovery());
        assert!(every()? && shelved(&sand)?.len() == MAX_SET_ASIDE, "{:?}", start.recovery());

        set_mode(&shelf(0), 0o600)?;
        let later = sand.start()?;
        let recovery = later.recovery();
        assert!((0..MAX_SET_ASIDE).all(|n| sand.folders.container.join(format!("p{n}.mp4")).exists()), "{recovery:?}");
        assert_eq!(recovery.journal.first(), Some(&none_deleted(&sand.real("p0.mp4"), MAX_SET_ASIDE - 1)), "{recovery:?}");
        assert!(shelved(&sand)?.is_empty() && !sand.file().exists(), "a journal outlived the start that dealt with it");
        Ok(())
    }

    /// Give `path` the permissions `mode` spells.
    #[cfg(unix)]
    fn set_mode(path: &Path, mode: u32) -> io::Result<()> {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(path, fs::Permissions::from_mode(mode))
    }

    /// What a start says of `shelf`, a set-aside journal it read, while one cannot be read now.
    #[cfg(unix)]
    fn waits(shelf: &Path) -> String {
        format!("the set-aside journal {} waits for those that cannot be read now, which may hold a later export of a file it lists", shelf.display())
    }

    /// What a start says of `shelf`, a set-aside journal it read, dealt with and removed.
    #[cfg(unix)]
    fn read_and_removed(shelf: &Path) -> String {
        format!("read the set-aside journal {}, dealt with what it listed and removed it", shelf.display())
    }

    /// How a start names `first` and `more` other files set-aside journals list, as the recovery names
    /// files.
    #[cfg(unix)]
    fn named_files(first: &Path, more: usize) -> String {
        let more = if more == 0 { String::new() } else { format!(" and {more} more files") };
        format!("{}{more}", first.display())
    }

    /// What a start says of the entries of `first` and `more` other files that set-aside journals
    /// list and that yielded to the exports that ended there.
    #[cfg(unix)]
    fn yields_to_exports(first: &Path, more: usize) -> String {
        format!(
            "the set-aside journals' entries of {} yield to the exports that wrote them or the start that dealt with them while they waited, so none is deleted for those entries",
            named_files(first, more)
        )
    }

    /// What a start says of `first` and `more` other files set-aside journals list once every set-aside
    /// entry of a file yields, past the record's bound or after a journal that is no journal.
    #[cfg(unix)]
    fn none_deleted(first: &Path, more: usize) -> String {
        format!(
            "an export may have ended at any file the set-aside journals list while they waited, since more than {MAX_TAKEN} files were exported or dealt with meanwhile, the journal had no room for their names or a journal was no journal, so none of them is deleted: {}",
            named_files(first, more)
        )
    }

    /// What a start says of the journal it replaces, `reason` being why it is no journal, while
    /// journals may wait set aside.
    #[cfg(unix)]
    fn replaced_while_one_waits(reason: &str) -> String {
        format!(
            "{reason}; it names no file to delete, so it is replaced, and since it may have held a later export of a file a set-aside journal lists, none of those is deleted"
        )
    }

    /// What a start says of `shelf`, a set-aside journal its user may not read.
    #[cfg(unix)]
    fn stays_unread(shelf: &Path) -> String {
        format!("cannot read the pending-export journal {}: {}; it stays set aside for a later start", shelf.display(), io::Error::from_raw_os_error(13))
    }

    /// Where `shelf`, a journal set aside in `sand`, is as a recovery names it.
    #[cfg(unix)]
    fn real_shelf(sand: &Sandbox, shelf: &Path) -> std::result::Result<PathBuf, Box<dyn std::error::Error>> {
        Ok(fs::canonicalize(&sand.folders.config)?.join(shelf.file_name().ok_or("a set-aside journal has no name")?))
    }

    /// What a killed run left, its journal set aside unread by the start after it: partial files at
    /// `card`, `card.mp4`, and `frame`, `frames/f_00000.png`, which it listed with nothing there, in a
    /// folder it made.
    #[cfg(unix)]
    struct AfterAKill {
        sand: Sandbox,
        /// The set-aside journal, which the disk still will not read.
        shelf: PathBuf,
        card: PathBuf,
        frame: PathBuf,
    }

    #[cfg(unix)]
    impl AfterAKill {
        /// None for a user the permissions do not hold back (root), for whom the disk never refuses
        /// to read the journal.
        fn new() -> std::result::Result<Option<Self>, Box<dyn std::error::Error>> {
            let sand = Sandbox::new()?;
            if !permissions_hold(&sand)? {
                return Ok(None);
            }
            let (card, frame) = (sand.folders.container.join("card.mp4"), sand.folders.container.join("frames/f_00000.png"));
            let mut killed = sand.journal().pending();
            killed.list(&[card.clone(), frame.clone()])?;
            sand.put("card.mp4", b"half");
            sand.put("frames/f_00000.png", b"half");
            killed.killed();
            set_mode(&sand.file(), 0o000)?;
            sand.start()?;
            let shelf = match shelved(&sand)?.as_slice() {
                [shelf] => shelf.clone(),
                other => return Err(format!("the unread journal was not set aside: {other:?}").into()),
            };
            Ok(Some(Self { sand, shelf, card, frame }))
        }
    }

    /// While a journal waits set aside, what it lists of a file yields to every later export that has written it,
    /// however that export ends and whether it kept the file or deleted it, and to one that ended with nothing there:
    /// what another writer puts there afterwards stays. An export that finished keeps its own say over its file, also
    /// once its journal is set aside in its turn, so a movie nobody was told of still goes. One that never wrote over
    /// a partial file leaves it to the set-aside entry, which has it deleted.
    #[cfg(unix)]
    #[test]
    fn a_set_aside_entry_costs_no_file_put_there_once_a_later_export_has_written_it() -> Test {
        for how in ["succeeds", "is kept", "is taken back", "finishes and is killed", "fails"] {
            for case in 0..16 {
                let [older_left, writes, theirs, in_turn] = [1, 2, 4, 8].map(|part| case & part != 0);
                let Some(AfterAKill { sand, card, .. }) = AfterAKill::new()? else { return Ok(()) };
                if !older_left {
                    fs::remove_file(&card)?;
                }
                let mut export = sand.journal().pending();
                export.list(from_ref(&card))?;
                if writes {
                    fs::write(&card, FINISHED)?;
                }
                if !matches!(how, "succeeds" | "fails") {
                    export.await_delivery();
                }
                match how {
                    "succeeds" | "is kept" => export.clear()?,
                    "finishes and is killed" => export.killed(),
                    _ => export.remove()?,
                }
                if in_turn && sand.file().exists() {
                    set_mode(&sand.file(), 0o000)?;
                    sand.start()?;
                }
                if theirs {
                    fs::write(&card, PARTIAL_OVER_FINISHED)?;
                }
                for shelf in shelved(&sand)? {
                    set_mode(&shelf, 0o600)?;
                }
                let case = format!(
                    "the later export {how}, a partial file there: {older_left}, it writes: {writes}, another writer after it: {theirs}, its journal set aside too: {in_turn}"
                );
                // An export that succeeded says the file is its own, whoever wrote it.
                let goes = card.exists() && !matches!(how, "succeeds" | "is kept") && (!theirs || (older_left && !writes));
                let stays = card.exists() && !goes;
                let recovery = sand.start()?.recovery().clone();
                assert_eq!(card.exists(), stays, "{case}: {recovery:?}");
                assert_eq!(recovery.removed.contains(&sand.real("card.mp4")), goes, "{case}: {recovery:?}");
                assert!(shelved(&sand)?.is_empty() && !sand.file().exists(), "{case}: a journal outlived the start that dealt with it");
            }
        }
        Ok(())
    }

    /// A finished file nobody was told of, whose journal waits set aside, is a later export's once that one keeps it,
    /// written again or not: the older entry yields to it though the file is still the one the entry names, whether
    /// the later export's record is in the journal or was set aside in its turn.
    #[cfg(unix)]
    #[test]
    fn a_finished_exports_set_aside_entry_yields_to_a_later_export_that_kept_its_file() -> Test {
        for in_turn in [false, true] {
            let Some(AfterAKill { sand, card, .. }) = AfterAKill::new()? else { return Ok(()) };
            let mut first = sand.journal().pending();
            first.list(from_ref(&card))?;
            fs::write(&card, FINISHED)?;
            first.await_delivery();
            first.killed();
            set_mode(&sand.file(), 0o000)?;
            sand.start()?;
            let mut later = sand.journal().pending();
            later.list(from_ref(&card))?;
            later.clear()?;
            if in_turn {
                set_mode(&sand.file(), 0o000)?;
                sand.start()?;
            }
            let shelves = shelved(&sand)?;
            assert_eq!(shelves.len(), if in_turn { 3 } else { 2 }, "each journal waits set aside: {shelves:?}");
            for shelf in shelves {
                set_mode(&shelf, 0o600)?;
            }
            let recovery = sand.start()?.recovery().clone();
            assert!(card.exists() && !recovery.removed.contains(&sand.real("card.mp4")), "its journal set aside too: {in_turn}: {recovery:?}");
        }
        Ok(())
    }

    /// Nobody can say whether an export wrote a file the disk will not show as it ends. Where the export failed, the
    /// file's entry stays listed, so the start that reads the journal set aside still has the partial file of the
    /// older run deleted. Where it had finished, the file may be the finished one, and stays.
    #[cfg(unix)]
    #[test]
    fn a_file_the_disk_hides_as_a_later_export_ends_goes_only_if_that_export_failed() -> Test {
        for (finishes, writes) in [(false, false), (false, true), (true, false), (true, true)] {
            let Some(AfterAKill { sand, shelf, frame, .. }) = AfterAKill::new()? else { return Ok(()) };
            let folder = frame.parent().ok_or("the frame lies in no folder")?;
            let mut export = sand.journal().pending();
            export.list(from_ref(&frame))?;
            if writes {
                fs::write(&frame, FINISHED)?;
            }
            set_mode(folder, 0o000)?;
            if finishes {
                export.await_delivery();
            }
            let ended = export.remove();
            set_mode(folder, 0o700)?;
            let case = format!("it finishes: {finishes}, it writes: {writes}");
            assert!(ended.is_err() && frame.exists(), "{case}: {ended:?}");
            set_mode(&shelf, 0o600)?;
            let recovery = sand.start()?.recovery().clone();
            assert_eq!((frame.exists(), recovery.removed.contains(&sand.real("frames/f_00000.png"))), (finishes, !finishes), "{case}: {recovery:?}");
        }
        Ok(())
    }

    /// The journal set aside in `sand` beside `older`, the one a later start set aside.
    #[cfg(unix)]
    fn newer_than(sand: &Sandbox, older: &Path) -> std::result::Result<PathBuf, Box<dyn std::error::Error>> {
        Ok(shelved(sand)?.into_iter().find(|shelf| shelf != older).ok_or("the journal was not set aside")?)
    }

    /// The acceptance: a journal the disk would not read is set aside, so no export can take its
    /// entries over as it lists, and an export lists one of its files again. Once a start can read it,
    /// the file that export finished stays, and the start says so; one cancelled or killed before it
    /// wrote has the partial file the killed run left deleted, as the take-over would have; and every
    /// other entry the set-aside journal lists is dealt with as before, the journal cleared.
    #[cfg(unix)]
    #[test]
    fn a_set_aside_entry_yields_to_a_later_export_of_its_file() -> Test {
        // Every case is run and the faults listed together, so a fault in one never hides another.
        let mut faults = Vec::new();
        for then in [Then::Finishes, Then::FinishesItInAFailedQueue, Then::ListsItAgainUnwrittenAndFails, Then::IsCancelled, Then::IsKilled] {
            let Some(AfterAKill { sand, shelf, card, .. }) = AfterAKill::new()? else { return Ok(()) };
            then.end_an_export_of(&sand, &card)?;
            set_mode(&shelf, 0o600)?;
            let read = read_and_removed(&real_shelf(&sand, &shelf)?);
            sand.journal().process_ended();
            let restarted = sand.start()?;
            let recovery = restarted.recovery();
            let (due, removed, lines): (Option<&[u8]>, &[&str], Vec<String>) = match then {
                Then::Finishes | Then::FinishesItInAFailedQueue => {
                    (Some(FINISHED), &["frames/f_00000.png", "frames"], vec![yields_to_exports(&sand.real("card.mp4"), 0), read])
                }
                Then::ListsItAgainUnwrittenAndFails | Then::IsCancelled | Then::IsKilled => (None, &["card.mp4", "frames/f_00000.png", "frames"], vec![read]),
            };
            let now = fs::read(&card).ok();
            if now.as_deref() != due {
                let (now, due) = (now.as_deref().map(String::from_utf8_lossy), due.map(String::from_utf8_lossy));
                faults.push(format!("{then:?}: the start left {now:?} where {due:?} was due ({recovery:?})"));
            }
            if recovery.removed != removed.iter().map(|name| sand.real(name)).collect::<Vec<_>>() || recovery.journal != lines {
                faults.push(format!("{then:?}: the other set-aside entries were not dealt with as before: {recovery:?}"));
            }
            if !shelved(&sand)?.is_empty() || sand.file().exists() {
                faults.push(format!("{then:?}: a journal outlived the start that dealt with it"));
            }
        }
        assert!(faults.is_empty(), "{faults:#?}");
        Ok(())
    }

    /// A set-aside entry may yield to an export another journal records, so a start deals with what
    /// the set-aside journals list only once it reads every one and the journal: while one cannot be
    /// read they all wait, unremoved, and the file the export finished stays. Here the record is in
    /// the journal, which the disk then stops reading, so a start sets it aside in its turn.
    #[cfg(unix)]
    #[test]
    fn set_aside_journals_wait_while_one_cannot_be_read() -> Test {
        let Some(AfterAKill { sand, shelf: older, card, frame }) = AfterAKill::new()? else { return Ok(()) };
        Then::Finishes.end_an_export_of(&sand, &card)?;
        set_mode(&older, 0o600)?;
        set_mode(&sand.file(), 0o000)?;
        let waits = waits(&real_shelf(&sand, &older)?);
        let untouched = |when: &str, recovery: &Recovery| -> Test {
            assert_eq!(fs::read(&card)?, FINISHED, "{when}: the file a later export finished was deleted: {recovery:?}");
            assert_eq!(fs::read(&frame)?, b"half", "{when}: a set-aside entry was dealt with while a journal could not be read: {recovery:?}");
            assert_eq!(shelved(&sand)?.len(), 2, "{when}: a set-aside journal that waits was removed");
            Ok(())
        };

        let first = sand.start()?;
        untouched("the start that set the journal aside", first.recovery())?;
        let newer = real_shelf(&sand, &newer_than(&sand, &older)?)?;
        let set_aside = format!(
            "cannot read the pending-export journal {}: {}; it is set aside as {} for a later start",
            fs::canonicalize(&sand.folders.config)?.join(JOURNAL_FILE).display(),
            io::Error::from_raw_os_error(13),
            newer.display()
        );
        assert_eq!(first.recovery().journal, [set_aside, waits.clone()]);
        let second = sand.start()?;
        untouched("the start that could not read it", second.recovery())?;
        assert_eq!(second.recovery().journal, [stays_unread(&newer), waits]);

        set_mode(&newer, 0o600)?;
        let third = sand.start()?;
        assert_eq!(fs::read(&card)?, FINISHED, "the file a later export finished was deleted: {:?}", third.recovery());
        assert_eq!(third.recovery().removed, [sand.real("frames/f_00000.png"), sand.real("frames")], "{:?}", third.recovery());
        assert!(shelved(&sand)?.is_empty() && !sand.file().exists(), "a journal outlived the start that dealt with it");
        Ok(())
    }

    /// Where a journal that is no journal lies, which may have recorded the export a set-aside entry
    /// yields to.
    #[cfg(unix)]
    #[derive(Clone, Copy, Debug)]
    enum NoJournal {
        /// The journal, read by a start that reads every set-aside journal.
        TheJournal,
        /// A journal set aside unread, which the disk has damaged since, read by a start while
        /// another cannot be read.
        ASetAsideOne,
        /// The journal, read by a start that cannot read a set-aside journal.
        TheJournalWhileOneCannotBeRead,
        /// The journal, read by a listing, which never reads the set-aside journals.
        TheJournalAtAListing,
    }

    /// A journal that is no journal may have recorded an export a set-aside entry yields to, so it
    /// costs no file: the journal records that every set-aside entry of a file yields, the journal that
    /// is no journal is replaced or removed and never waits, and once every journal reads, none of the
    /// files the set-aside journals list is deleted.
    #[cfg(unix)]
    #[test]
    fn a_journal_that_is_no_journal_costs_no_file_a_set_aside_journal_lists() -> Test {
        let garbage = br#"{"outputs": [{"path": "card"#;
        let not_json = serde_json::from_slice::<Value>(garbage).err().ok_or("the damage reads as JSON")?;
        let mut faults = Vec::new();
        for no_journal in [NoJournal::TheJournal, NoJournal::ASetAsideOne, NoJournal::TheJournalWhileOneCannotBeRead, NoJournal::TheJournalAtAListing] {
            let Some(AfterAKill { sand, shelf: older, card, frame }) = AfterAKill::new()? else { return Ok(()) };
            Then::Finishes.end_an_export_of(&sand, &card)?;
            let damaged = |file: &Path| format!("the pending-export journal {} is not JSON: {not_json}", file.display());
            let journal = fs::canonicalize(&sand.folders.config)?.join(JOURNAL_FILE);
            let older_real = real_shelf(&sand, &older)?;
            let mut lines = Vec::new();
            // What a start said while the older set-aside journal could not be read, with what was due.
            let mut meanwhile = Vec::new();
            match no_journal {
                NoJournal::TheJournal => {
                    fs::write(sand.file(), garbage)?;
                    lines.push(replaced_while_one_waits(&damaged(&journal)));
                }
                NoJournal::ASetAsideOne => {
                    set_mode(&sand.file(), 0o000)?;
                    sand.start()?;
                    let shelf = newer_than(&sand, &older)?;
                    set_mode(&shelf, 0o600)?;
                    fs::write(&shelf, garbage)?;
                    let removed = format!("{}; it names no file to delete, so it is removed", damaged(&real_shelf(&sand, &shelf)?));
                    meanwhile.push((sand.start()?.recovery().journal.clone(), vec![stays_unread(&older_real), removed]));
                }
                NoJournal::TheJournalWhileOneCannotBeRead => {
                    fs::write(sand.file(), garbage)?;
                    meanwhile.push((sand.start()?.recovery().journal.clone(), vec![stays_unread(&older_real), replaced_while_one_waits(&damaged(&journal))]));
                    meanwhile.push((sand.start()?.recovery().journal.clone(), vec![stays_unread(&older_real)]));
                }
                NoJournal::TheJournalAtAListing => {
                    fs::write(sand.file(), garbage)?;
                    let mut other = sand.journal().pending();
                    other.list(&[sand.folders.container.join("other.mp4")])?;
                    other.clear()?;
                }
            }
            for (said, due) in meanwhile {
                if said != due {
                    faults.push(format!("{no_journal:?}: while one could not be read, the start said {said:?}"));
                }
            }
            if !matches!(no_journal, NoJournal::TheJournal) {
                let record = serde_json::from_slice::<Value>(&fs::read(sand.file())?).ok().and_then(|now| now.get(TAKEN).cloned());
                if shelved(&sand)? != [older.clone()] || record != Some(json!(EVERY)) {
                    faults.push(format!("{no_journal:?}: what is no journal waits, or the journal does not record that every entry yields: {record:?}"));
                }
            }
            set_mode(&older, 0o600)?;
            let last = sand.start()?;
            lines.extend([none_deleted(&sand.real("card.mp4"), 1), read_and_removed(&older_real)]);
            let recovery = last.recovery();
            if fs::read(&card).ok().as_deref() != Some(FINISHED) || fs::read(&frame).ok().as_deref() != Some(b"half".as_slice()) {
                faults.push(format!("{no_journal:?}: a file a set-aside journal lists was deleted on the word of what is no journal: {recovery:?}"));
            }
            if recovery.journal != lines || !recovery.removed.is_empty() || !shelved(&sand)?.is_empty() || sand.file().exists() {
                faults.push(format!("{no_journal:?}: the start did not answer and clear as due: {recovery:?}"));
            }
        }
        assert!(faults.is_empty(), "{faults:#?}");
        Ok(())
    }

    /// A start writes what the set-aside entries yield to with the journal before it removes the
    /// journals set aside, so one the disk will not remove, which the next start reads again, still
    /// yields. Here the record was in another set-aside journal, which went.
    #[cfg(target_os = "macos")]
    #[test]
    fn a_set_aside_journal_the_disk_keeps_yields_again_at_the_next_start() -> Test {
        let Some(AfterAKill { sand, shelf: older, card, .. }) = AfterAKill::new()? else { return Ok(()) };
        Then::Finishes.end_an_export_of(&sand, &card)?;
        set_mode(&older, 0o600)?;
        set_mode(&sand.file(), 0o000)?;
        sand.start()?;
        set_mode(&newer_than(&sand, &older)?, 0o600)?;
        // The system's flag that keeps a file from being removed, even by its owner, while it reads.
        run_program("chflags", &["uchg".as_ref(), older.as_os_str()])?;
        let first = sand.start();
        run_program("chflags", &["nouchg".as_ref(), older.as_os_str()])?;
        let first = first?;
        let kept = format!("cannot remove the set-aside journal {}: {}", real_shelf(&sand, &older)?.display(), io::Error::from_raw_os_error(1));
        assert!(first.recovery().journal.contains(&kept), "{:?}", first.recovery());
        assert_eq!(fs::read(&card)?, FINISHED, "the file a later export finished was deleted: {:?}", first.recovery());

        let second = sand.start()?;
        assert_eq!(fs::read(&card)?, FINISHED, "a set-aside journal read again deleted the file a later export finished: {:?}", second.recovery());
        assert!(second.recovery().removed.is_empty(), "{:?}", second.recovery());
        assert!(shelved(&sand)?.is_empty() && !sand.file().exists(), "a journal outlived the start that dealt with it");
        Ok(())
    }

    /// A set-aside journal that is no journal goes only once the journal records what its going costs,
    /// that every set-aside entry of a file yields: while the disk will not take the journal's write it
    /// stays, and the start says so, so the export it may have recorded keeps its file. Here it did
    /// record one, the export that finished at a file the older set-aside journal lists.
    #[cfg(target_os = "macos")]
    #[test]
    fn a_set_aside_journal_that_is_no_journal_goes_only_once_the_journal_is_written() -> Test {
        let Some(AfterAKill { sand, shelf: older, card, frame }) = AfterAKill::new()? else { return Ok(()) };
        Then::Finishes.end_an_export_of(&sand, &card)?;
        set_mode(&sand.file(), 0o000)?;
        sand.start()?;
        let newer = newer_than(&sand, &older)?;
        set_mode(&newer, 0o600)?;
        fs::write(&newer, b"{")?;
        let not_json = serde_json::from_slice::<Value>(b"{").err().ok_or("the damage reads as JSON")?;
        let damaged = format!("the pending-export journal {} is not JSON: {not_json}", real_shelf(&sand, &newer)?.display());
        let unread = stays_unread(&real_shelf(&sand, &older)?);
        // A journal the disk reads, but will not let a start replace or remove.
        let journal = sand.file();
        fs::write(&journal, json!({ OUTPUTS: [] }).to_string())?;
        run_program("chflags", &["uchg".as_ref(), journal.as_os_str()])?;
        let first = sand.start();
        run_program("chflags", &["nouchg".as_ref(), journal.as_os_str()])?;
        let first = first?;
        let uncleared = format!(
            "cannot clear the pending-export journal {}: {}",
            fs::canonicalize(&sand.folders.config)?.join(JOURNAL_FILE).display(),
            io::Error::from_raw_os_error(1)
        );
        let kept = format!("{damaged}; it names no file to delete, and goes when a start can write the journal");
        assert_eq!(first.recovery().journal, [unread.clone(), uncleared, kept]);
        assert_eq!(shelved(&sand)?.len(), 2, "a journal that is no journal went before the journal recorded what that costs");

        let second = sand.start()?;
        assert_eq!(second.recovery().journal, [unread, format!("{damaged}; it names no file to delete, so it is removed")]);
        set_mode(&older, 0o600)?;
        let third = sand.start()?;
        assert_eq!(fs::read(&card)?, FINISHED, "the file a later export finished was deleted: {:?}", third.recovery());
        assert_eq!(fs::read(&frame)?, b"half", "{:?}", third.recovery());
        assert!(shelved(&sand)?.is_empty() && !sand.file().exists(), "a journal outlived the start that dealt with it");
        Ok(())
    }

    /// What set-aside entries yield to is kept only while a journal waits set aside: a journal that
    /// holds it with none waiting, as a start killed before it dropped it leaves one, is read for its
    /// entries alone, and the next change of it, a listing's or a start's, drops it.
    #[test]
    fn what_set_aside_entries_yield_to_goes_with_the_last_of_them() -> Test {
        let stale = json!([entry("card.mp4"), entry("frames/f_00000.png")]);
        let sand = Sandbox::new()?;
        fs::write(sand.file(), json!({ OUTPUTS: [], TAKEN: stale }).to_string())?;
        let mut export = sand.journal().pending();
        export.list(&[sand.folders.container.join("other.mp4")])?;
        assert!(!fs::read_to_string(sand.file())?.contains(TAKEN), "a listing kept what set-aside entries yield to with none waiting");
        export.clear()?;
        assert!(!sand.file().exists(), "what set-aside entries yield to outlived the last of them");

        let partial = sand.put("card.mp4", b"half");
        fs::write(sand.file(), json!({ OUTPUTS: [entry("card.mp4")], TAKEN: stale }).to_string())?;
        let engine = sand.start()?;
        assert!(!partial.exists(), "an entry of the journal yielded: {:?}", engine.recovery());
        assert!(!sand.file().exists(), "what set-aside entries yield to outlived the last of them");
        Ok(())
    }

    /// The journal's own entries are later than every set-aside one, so each is dealt with by its own
    /// record, never a set-aside one's: an export killed after another finished at a file a set-aside
    /// journal lists has its partial file deleted when it wrote one, and when it never did, the
    /// finished file is kept, which the older record would delete.
    #[cfg(unix)]
    #[test]
    fn an_export_killed_after_one_a_set_aside_entry_yields_to_is_dealt_with_by_its_own_record() -> Test {
        let mut faults = Vec::new();
        for wrote in [true, false] {
            let Some(AfterAKill { sand, shelf, card, .. }) = AfterAKill::new()? else { return Ok(()) };
            Then::Finishes.end_an_export_of(&sand, &card)?;
            let mut killed = sand.journal().pending();
            killed.list(std::slice::from_ref(&card))?;
            if wrote {
                fs::write(&card, PARTIAL_OVER_FINISHED)?;
            }
            killed.killed();
            set_mode(&shelf, 0o600)?;
            let restarted = sand.start()?;
            let due = if wrote { None } else { Some(FINISHED) };
            let now = fs::read(&card).ok();
            if now.as_deref() != due {
                let (now, due) = (now.as_deref().map(String::from_utf8_lossy), due.map(String::from_utf8_lossy));
                faults.push(format!("wrote: {wrote}: the start left {now:?} where {due:?} was due ({:?})", restarted.recovery()));
            }
        }
        assert!(faults.is_empty(), "{faults:#?}");
        Ok(())
    }

    /// The record says nothing of when an export ended, so an entry listed after one, in a journal set
    /// aside in its turn, yields to it too: the partial file its killed run wrote there is left, never
    /// a finished file deleted, and the start names the files that yielded.
    #[cfg(unix)]
    #[test]
    fn an_entry_set_aside_after_an_export_it_yields_to_leaves_its_partial_file_and_says_so() -> Test {
        let Some(AfterAKill { sand, card, frame, .. }) = AfterAKill::new()? else { return Ok(()) };
        for file in [&card, &frame] {
            Then::Finishes.end_an_export_of(&sand, file)?;
        }
        let mut killed = sand.journal().pending();
        killed.list(std::slice::from_ref(&card))?;
        fs::write(&card, PARTIAL_OVER_FINISHED)?;
        killed.killed();
        set_mode(&sand.file(), 0o000)?;
        sand.start()?;
        for shelf in shelved(&sand)? {
            set_mode(&shelf, 0o600)?;
        }
        let later = sand.start()?;
        let recovery = later.recovery();
        assert_eq!(fs::read(&card)?, PARTIAL_OVER_FINISHED, "{recovery:?}");
        assert_eq!(fs::read(&frame)?, FINISHED, "a finished file was deleted: {recovery:?}");
        assert!(recovery.removed.is_empty(), "{recovery:?}");
        assert_eq!(recovery.journal.first(), Some(&yields_to_exports(&sand.real("card.mp4"), 1)), "{recovery:?}");
        assert!(shelved(&sand)?.is_empty() && !sand.file().exists(), "a journal outlived the start that dealt with it");
        Ok(())
    }

    /// The record names at most [`MAX_TAKEN`] files, and past that records that every set-aside entry
    /// of a file yields, so a journal set aside that never reads again cannot grow the journal without
    /// end. Once it reads, none of the files it lists is deleted, the start says which and why, and the
    /// record goes.
    #[cfg(unix)]
    #[test]
    fn what_set_aside_entries_yield_to_is_bounded() -> Test {
        let Some(AfterAKill { sand, shelf, card, frame }) = AfterAKill::new()? else { return Ok(()) };
        let taken: Vec<Value> = (1..MAX_TAKEN).map(|n| entry(&format!("other-{n}.mp4"))).collect();
        fs::write(sand.file(), json!({ OUTPUTS: [], TAKEN: taken }).to_string())?;
        let recorded =
            || -> std::result::Result<Value, Box<dyn std::error::Error>> { Ok(serde_json::from_slice::<Value>(&fs::read(sand.file())?)?[TAKEN].clone()) };
        Then::Finishes.end_an_export_of(&sand, &sand.folders.container.join("other-0.mp4"))?;
        assert_eq!(recorded()?.as_array().map(Vec::len), Some(MAX_TAKEN), "the record stopped naming files before its bound");
        Then::Finishes.end_an_export_of(&sand, &sand.folders.container.join("one-more.mp4"))?;
        assert_eq!(recorded()?, json!(EVERY), "the record grew past its bound");

        set_mode(&shelf, 0o600)?;
        let later = sand.start()?;
        let recovery = later.recovery();
        let half = Some(b"half".to_vec());
        assert_eq!((fs::read(&card).ok(), fs::read(&frame).ok()), (half.clone(), half), "a file a set-aside journal lists was deleted: {recovery:?}");
        assert_eq!(recovery.journal, [none_deleted(&sand.real("card.mp4"), 1), read_and_removed(&real_shelf(&sand, &shelf)?)]);
        assert!(recovery.removed.is_empty(), "{recovery:?}");
        assert!(shelved(&sand)?.is_empty() && !sand.file().exists(), "the record outlived the last journal set aside");
        Ok(())
    }

    /// What runs while the disk will not list the journal's folder.
    #[cfg(unix)]
    #[derive(Clone, Copy, Debug)]
    enum UnlistedDuring {
        /// The end of an export of a file a set-aside journal lists.
        ExportEnd,
        /// A later listing's take, with the record of that export in the journal.
        Listing,
        /// A later listing's take, with the record in a journal that is no journal now.
        ListingWithNoJournal,
        /// A start, with the record in the journal.
        Start,
        /// A start, with the record in a journal that is no journal now.
        StartWithNoJournal,
    }

    #[cfg(unix)]
    impl UnlistedDuring {
        fn meets_no_journal(self) -> bool {
            matches!(self, UnlistedDuring::ListingWithNoJournal | UnlistedDuring::StartWithNoJournal)
        }
    }

    /// A folder the disk will not list may hold journals set aside, so it never counts as holding
    /// none: an export that ends records its files, a take keeps the record, a start that cannot list
    /// them waits and says so, and a journal that is no journal is replaced by one that records that
    /// every set-aside entry of a file yields, refusing nothing. Once the disk lists the folder again
    /// the file the export finished stays.
    #[cfg(unix)]
    #[test]
    fn a_journal_folder_the_disk_will_not_list_may_hold_journals_set_aside() -> Test {
        let mut faults = Vec::new();
        for when in [
            UnlistedDuring::ExportEnd,
            UnlistedDuring::Listing,
            UnlistedDuring::ListingWithNoJournal,
            UnlistedDuring::Start,
            UnlistedDuring::StartWithNoJournal,
        ] {
            let Some(AfterAKill { sand, shelf, card, frame }) = AfterAKill::new()? else { return Ok(()) };
            // An engine's journal is made at its start, while the folder lists.
            let (journal, config) = (sand.journal(), sand.folders.config.clone());
            let real = fs::canonicalize(&config)?;
            let unlisted = format!(
                "cannot list the journals set aside in {}: {}; they stay set aside for a later start",
                real.display(),
                io::Error::from_raw_os_error(13)
            );
            let garbage = b"{";
            let not_json = serde_json::from_slice::<Value>(garbage).err().ok_or("the damage reads as JSON")?;
            let damaged = format!("the pending-export journal {} is not JSON: {not_json}", real.join(JOURNAL_FILE).display());
            let read = read_and_removed(&real_shelf(&sand, &shelf)?);
            if matches!(when, UnlistedDuring::ExportEnd) {
                let mut export = journal.pending();
                export.list(std::slice::from_ref(&card))?;
                fs::write(&card, FINISHED)?;
                set_mode(&config, 0o300)?;
                let cleared = export.clear();
                set_mode(&config, 0o700)?;
                cleared?;
            } else {
                Then::Finishes.end_an_export_of(&sand, &card)?;
            }
            let lines = if when.meets_no_journal() {
                fs::write(sand.file(), garbage)?;
                vec![none_deleted(&sand.real("card.mp4"), 1), read]
            } else {
                vec![yields_to_exports(&sand.real("card.mp4"), 0), read]
            };
            set_mode(&config, 0o300)?;
            let meanwhile = match when {
                UnlistedDuring::ExportEnd => None,
                UnlistedDuring::Listing | UnlistedDuring::ListingWithNoJournal => {
                    let mut other = journal.pending();
                    let listed = other.list(&[sand.folders.container.join("other.mp4")]);
                    Some(listed.and_then(|()| other.clear()).map(|()| Recovery::default()))
                }
                UnlistedDuring::Start | UnlistedDuring::StartWithNoJournal => Some(Ok(journal.recover())),
            };
            set_mode(&config, 0o700)?;
            let due = match when {
                UnlistedDuring::Start => Some(vec![unlisted]),
                UnlistedDuring::StartWithNoJournal => Some(vec![unlisted, replaced_while_one_waits(&damaged)]),
                UnlistedDuring::ExportEnd | UnlistedDuring::Listing | UnlistedDuring::ListingWithNoJournal => None,
            };
            match (meanwhile, due) {
                (Some(Ok(recovery)), Some(due)) if recovery.journal != due => faults.push(format!("{when:?}: the start said {:?}", recovery.journal)),
                (Some(Err(error)), _) => faults.push(format!("{when:?}: {error:?}")),
                _ => {}
            }
            let record = serde_json::from_slice::<Value>(&fs::read(sand.file())?).ok().and_then(|now| now.get(TAKEN).cloned());
            if when.meets_no_journal() && record != Some(json!(EVERY)) {
                faults.push(format!("{when:?}: the journal that is no journal was not replaced by one recording that every entry yields: {record:?}"));
            }
            set_mode(&shelf, 0o600)?;
            let later = sand.start()?;
            let recovery = later.recovery();
            let frame_due: Option<&[u8]> = if when.meets_no_journal() { Some(b"half") } else { None };
            if fs::read(&card).ok().as_deref() != Some(FINISHED) || fs::read(&frame).ok().as_deref() != frame_due || recovery.journal != lines {
                faults.push(format!("{when:?}: once the folder lists again, the start answered {recovery:?}"));
            }
        }
        assert!(faults.is_empty(), "{faults:#?}");
        Ok(())
    }

    /// What set-aside entries yield to is a list of paths, as the folders are: anything else makes the
    /// journal no journal, which names no file to delete, and the start says why.
    #[test]
    fn a_journal_whose_record_of_what_entries_yield_to_is_no_list_of_paths_is_no_journal() -> Test {
        for (taken, why) in [
            (json!("card.mp4"), "has a `taken` that is not a list".to_string()),
            (json!([{ PATH: 1 }]), format!("lists a taken file that is not a `path`: {}", json!({ PATH: 1 }))),
        ] {
            let sand = Sandbox::new()?;
            let kept = sand.put("card.mp4", b"half");
            fs::write(sand.file(), json!({ OUTPUTS: [entry("card.mp4")], TAKEN: taken }).to_string())?;
            let engine = sand.start()?;
            let journal = fs::canonicalize(&sand.folders.config)?.join(JOURNAL_FILE);
            assert_eq!(
                engine.recovery().journal,
                [format!("the pending-export journal {} {why}; it names no file to delete, so it is replaced", journal.display())]
            );
            assert!(kept.exists(), "a file was deleted on the word of a damaged journal");
        }
        Ok(())
    }

    /// Another live process holds the journal's lock, so what it lists may be that process's running
    /// export: a start deletes nothing, writes nothing and answers why, every listing is refused
    /// with the same reason, and the next start that finds the lock free deals with the journal.
    #[test]
    fn a_start_while_another_process_holds_the_journal_deletes_nothing() -> Test {
        let sand = Sandbox::new()?;
        let running = sand.put("card.mp4", b"another process is writing this");
        sand.write_journal(&[entry("card.mp4")]);
        let before = fs::read(sand.file())?;
        let other = held_elsewhere(&sand)?;

        let engine = sand.start()?;
        assert_eq!(fs::read(&running)?, b"another process is writing this", "a start deleted another process's running export");
        assert_eq!(fs::read(sand.file())?, before, "a start wrote a journal another process holds");
        let recovery = engine.recovery();
        assert!(recovery.removed.is_empty() && recovery.untouched.is_empty(), "{recovery:?}");
        assert!(recovery.journal.iter().any(|line| line.contains("another process holds the lock")), "{recovery:?}");
        assert_listing_refused(&sand, "another process holds the lock");
        let again = sand.start()?;
        assert!(running.exists() && again.recovery().journal.iter().any(|line| line.contains("another process holds the lock")), "{:?}", again.recovery());

        drop(other);
        assert_start_frees_the_journal(&sand)
    }

    /// A process holds the journal's lock while its exports run with it, from the first listing until
    /// the last of them clears, and no longer: a start that runs while they do keeps it, and an idle
    /// process holds none, since iOS terminates a suspended app that holds a file lock outside its own
    /// data container.
    #[test]
    fn a_process_holds_the_journals_lock_only_while_its_exports_run() -> Test {
        let sand = Sandbox::new()?;
        sand.start()?;
        assert!(lock_is_free(&sand)?, "an idle process held the journal's lock after its start");
        let (mut first, mut second) = (sand.journal().pending(), sand.journal().pending());
        first.list(&[sand.folders.container.join("first.mp4")])?;
        assert!(!lock_is_free(&sand)?, "another process could take a journal this one's export runs with");
        second.list(&[sand.folders.container.join("second.mp4")])?;
        sand.start()?;
        first.clear()?;
        assert!(!lock_is_free(&sand)?, "the lock went while an export still ran");
        second.clear()?;
        assert!(lock_is_free(&sand)?, "the lock outlived the process's last export");
        Ok(())
    }

    /// A sandbox, the writer that frees its start's read of the journal, and the start.
    #[cfg(unix)]
    type BlockedStart = (Sandbox, fs::File, thread::JoinHandle<std::result::Result<Recovery, CraftError>>);

    /// A fresh sandbox whose start is held mid-read, for a test that wants to run while a start of its
    /// own holds the journal's lock: the journal is a pipe the start waits to read, which slows the
    /// start itself and nothing else. Opening the returned writer returns once the start has opened
    /// the pipe to read, which it does after taking the lock; whatever the test does next runs while
    /// the start holds the lock and has dealt with nothing. Writing to the writer ends the read, and
    /// joining the start answers what it dealt with.
    /// `None` where the platform refuses the fifo, with the skip said ([`unless_refused`]).
    #[cfg(unix)]
    fn start_blocked_reading_the_journal() -> io::Result<Option<BlockedStart>> {
        let pipes = TempDir::new()?;
        let pipe = pipes.path().join("journal");
        if skipped_if_refused(make_fifo(&pipe))?.is_none() {
            return Ok(None);
        }
        let sand = Sandbox::new()?;
        std::os::unix::fs::symlink(&pipe, sand.file())?;
        let start = thread::spawn({
            let folders = sand.folders.clone();
            move || Engine::start_in(&folders, Scripted::idle(), GpuChoice::CpuOnly).map(|engine| engine.recovery().clone())
        });
        // Both ends of the pipe are open by the time this returns, so the pipe's own scratch folder
        // can go: the read carries on through the open handles.
        fs::OpenOptions::new().write(true).open(&pipe).map(|writer| Some((sand, writer, start)))
    }

    /// A start holds the journal's lock from before it reads the journal until it has dealt with it, so
    /// no other process sets the journal aside or deletes a listed file while it does. The journal is a
    /// pipe the start waits to read, which slows the start itself and nothing else.
    #[cfg(unix)]
    #[test]
    fn a_start_holds_the_journals_lock_while_it_deals_with_the_journal() -> Test {
        let Some((sand, mut writer, start)) = start_blocked_reading_the_journal()? else {
            return Ok(());
        };
        let free_while_reading = lock_is_free(&sand);
        writer.write_all(br#"{"outputs": []}"#)?;
        drop(writer);
        let recovery = start.join().map_err(|_| "the start panicked")??;
        assert!(!free_while_reading?, "another process could take the journal while a start dealt with it");
        assert!(recovery.journal.is_empty(), "{recovery:?}");
        assert!(lock_is_free(&sand)?, "the start kept the lock once it was done");
        Ok(())
    }

    /// A start deals with the journal in process: its listing and clearing wait for a start of this
    /// process that is reading it, rather than running through it or being refused by it. So an export
    /// never writes the journal under a start's nose, and no start deletes the finished file of an
    /// export that ended while it was still reading, which is what a listing kept for its own export
    /// and cleared when that export ended.
    #[cfg(unix)]
    #[test]
    fn an_export_lists_only_after_a_start_has_read_the_journal() -> Test {
        let Some((sand, mut writer, start)) = start_blocked_reading_the_journal()? else {
            return Ok(());
        };
        sand.put("stale.mp4", b"a killed run left this");
        let (sent, listed) = mpsc::channel();
        let export = thread::spawn({
            let folders = sand.folders.clone();
            move || -> Result<()> {
                let journal = Journal::new(&folders, &folders.prepare().unwrap()).unwrap();
                let movie = folders.container.join("movie.mp4");
                let mut export = journal.pending();
                let got = export.list(std::slice::from_ref(&movie));
                let _ = sent.send(got.is_ok());
                got?;
                fs::write(&movie, b"a finished movie").map_err(|error| CraftError::io(error.to_string()))?;
                export.clear()
            }
        });
        // The start is still reading the journal, so the export's listing waits: nothing came through.
        assert!(
            matches!(listed.recv_timeout(std::time::Duration::from_secs(2)), Err(mpsc::RecvTimeoutError::Timeout)),
            "the export's listing came through, or failed, while a start was still reading the journal"
        );
        // The start's read ends and it deals with the journal it read; the listing, which waited,
        // then writes its entry.
        writer.write_all(br#"{"outputs": [{"path": "stale.mp4"}]}"#)?;
        drop(writer);
        let recovery = start.join().map_err(|_| "the start panicked")??;
        assert_eq!(recovery.removed, [sand.real("stale.mp4")], "{recovery:?}");
        export.join().map_err(|_| "the export panicked")??;
        // The export wrote its file and finished; the start that was mid-read never saw its entry, so
        // the file stays through that start and the next.
        let movie = sand.folders.container.join("movie.mp4");
        assert_eq!(fs::read(&movie)?, b"a finished movie");
        let later = sand.start()?;
        assert!(later.recovery().removed.is_empty(), "{:?}", later.recovery());
        assert_eq!(fs::read(&movie)?, b"a finished movie", "a start deleted a file a finished export wrote");
        Ok(())
    }

    /// The race, made to happen every time: one engine, the handle of its lock work held open, then an
    /// export. A process the app starts from any thread keeps a copy of every handle the app has open
    /// until it runs its program, the one the journal's lock is held through among them, and the lock
    /// belongs to the open file those copies share. Here a copy of the handle the engine's export holds
    /// the lock through outlives the export. The process has let go of the lock, so its next export
    /// lists, its next start deals with the journal, and another process could take it: none of them
    /// hears of another process holding it.
    #[test]
    fn a_process_the_app_starts_keeps_no_lock_once_the_app_lets_go() -> Test {
        let sand = Sandbox::new()?;
        let journal = sand.journal().file;
        let card = sand.folders.container.join("card.mp4");
        let (sent, copies) = mpsc::channel();
        let engine = sand.start_running(Box::new(move |_, list_outputs| {
            list_outputs(std::slice::from_ref(&card))?;
            // What a process the app starts now keeps: a copy of the handle the export holds the lock through.
            let copy = lock(&KNOWN).get(&journal).map(|ours| ours._lock.0.try_clone());
            sent.send(copy).unwrap();
            Ok(Value::Null)
        }))?;
        let export = || engine.request_with_progress("export", Value::Null, |_, _, _| {}, &CancelToken::new());
        export()?;
        let copy = copies.recv()?.ok_or("the export held no lock")??;
        let again = export();
        assert!(again.is_ok(), "the engine's next export was refused for a lock its process had let go of: {again:?}");
        let started = sand.start()?;
        assert!(started.recovery().journal.is_empty(), "{:?}", started.recovery());
        assert!(lock_is_free(&sand)?, "a copy of the handle kept the lock after the process let go of it");
        drop(copy);
        Ok(())
    }

    /// A listing the disk refuses leaves the process idle, holding no lock: a process that took the
    /// lock to list and could not write would otherwise hold it with no export to keep it for.
    #[cfg(unix)]
    #[test]
    fn a_listing_the_disk_refuses_leaves_no_lock_held() -> Test {
        use std::os::unix::fs::PermissionsExt;
        let sand = Sandbox::new()?;
        // The start makes the lock file, which a folder that takes no changes could not.
        sand.start()?;
        let journal = sand.journal();
        fs::set_permissions(&sand.folders.config, fs::Permissions::from_mode(0o500))?;
        let refused = journal.pending().list(&[sand.folders.container.join("card.mp4")]);
        let held_back = fs::write(sand.folders.config.join("probe"), b"").is_err();
        let free = lock_is_free(&sand);
        fs::set_permissions(&sand.folders.config, fs::Permissions::from_mode(0o700))?;
        // A user the permissions do not hold back (root) can always write it.
        if !held_back {
            return Ok(());
        }
        assert!(matches!(&refused, Err(CraftError::Io { message }) if message.contains("cannot list")), "{refused:?}");
        assert!(free?, "a refused listing left the lock held by an idle process");
        sand.journal().pending().list(&[sand.folders.container.join("card.mp4")])?;
        Ok(())
    }

    /// A start that met another process holding the journal refuses nothing for good: once that
    /// process lets go, the next listing runs without a new start, and keeps what the journal held
    /// for a start to deal with.
    #[test]
    fn a_listing_after_another_process_lets_go_needs_no_new_start() -> Test {
        let sand = Sandbox::new()?;
        let partial = sand.put("card.mp4", b"half");
        sand.write_journal(&[entry("card.mp4")]);
        let other = held_elsewhere(&sand)?;
        let _engine = sand.start()?;
        assert_listing_refused(&sand, "another process holds the lock");
        drop(other);

        let mut export = sand.journal().pending();
        export.list(&[sand.folders.container.join("other.mp4")])?;
        let now = fs::read_to_string(sand.file())?;
        assert!(now.contains("other.mp4") && now.contains("card.mp4"), "{now}");
        assert!(partial.exists(), "a listing deleted a file: only a start deals with the journal");
        export.clear()?;
        assert_start_frees_the_journal(&sand)
    }

    /// Engines of one process start on the same journal at once: the first deals with what it lists,
    /// and no other starts as a first start of the process, so each file is dealt with once and none
    /// is reported failed or refused.
    #[test]
    fn engines_starting_at_once_deal_with_the_journal_once() -> Test {
        let sand = Sandbox::new()?;
        let names: Vec<String> = (0..8).map(|n| format!("frames/card_{n}.png")).collect();
        let entries: Vec<Value> = names.iter().map(|name| entry(name)).collect();
        for name in &names {
            sand.put(name, b"half");
        }
        sand.write_journal(&entries);
        let folders = sand.folders.clone();
        let starts: Vec<_> = (0..8)
            .map(|_| {
                thread::spawn({
                    let folders = folders.clone();
                    move || Engine::start_in(&folders, Scripted::idle(), GpuChoice::CpuOnly).map(|engine| engine.recovery().clone())
                })
            })
            .collect();
        let mut removed = 0;
        for start in starts {
            let recovery = start.join().map_err(|_| "a start panicked")??;
            assert!(recovery.failed.is_empty() && recovery.refused.is_empty() && recovery.journal.is_empty(), "{recovery:?}");
            removed += recovery.removed.len();
        }
        assert_eq!(removed, names.len(), "each listed file is deleted by exactly one start");
        assert!(!sand.file().exists());
        Ok(())
    }

    /// A journal that is a folder can never be read: it is set aside, the start answers, and exports
    /// still list.
    #[test]
    fn a_journal_that_is_a_folder_is_set_aside_and_blocks_nothing() -> Test {
        let sand = Sandbox::new()?;
        fs::create_dir_all(sand.file())?;
        let engine = sand.start()?;
        assert_eq!(engine.recovery().journal.len(), 1, "{:?}", engine.recovery());
        assert!(!sand.file().exists());
        sand.journal().pending().list(&[sand.folders.container.join("card.mp4")])?;
        assert!(sand.file().exists());
        let again = sand.start()?;
        assert!(again.recovery().journal.iter().any(|line| line.contains("stays set aside")), "{:?}", again.recovery());
        Ok(())
    }

    /// The atomic write: staging the new journal leaves the old one whole, the staged copy sits in
    /// the journal's own folder (a rename within one filesystem) and is complete, and publishing
    /// swaps it in with nothing left over.
    #[test]
    fn a_write_is_staged_whole_beside_the_journal_then_renamed_over_it() -> Test {
        let sand = Sandbox::new()?;
        let journal = sand.journal();
        sand.write_journal(&[entry("old.mp4")]);
        let before = fs::read(sand.file())?;

        let staged = journal.stage(b"{\"outputs\": [{\"path\": \"new.mp4\"}]}")?;
        assert_eq!(fs::read(sand.file())?, before, "staging changed the journal");
        assert_eq!(staged.path().parent(), journal.file.parent(), "the staged copy is not beside the journal");
        assert_eq!(fs::read(staged.path())?, b"{\"outputs\": [{\"path\": \"new.mp4\"}]}", "the staged copy is not complete");

        journal.publish(staged)?;
        assert_eq!(fs::read(sand.file())?, b"{\"outputs\": [{\"path\": \"new.mp4\"}]}");
        let names: Vec<_> = fs::read_dir(&sand.folders.config)?.map(|entry| entry.map(|e| e.file_name())).collect::<std::result::Result<_, _>>()?;
        assert_eq!(names, [std::ffi::OsString::from(JOURNAL_FILE)], "a staged copy was left behind");
        Ok(())
    }

    /// Every change of the journal is that rename: the file it replaces is never opened for
    /// writing, so a second name for the old file still reads the old journal whole, as a reader
    /// mid-way through it would.
    #[test]
    fn every_change_replaces_the_journal_and_never_writes_into_it() -> Test {
        let sand = Sandbox::new()?;
        sand.write_journal(&[entry("old.mp4")]);
        let before = fs::read(sand.file())?;
        let old = sand.folders.config.join("old-journal");
        if skipped_if_refused(fs::hard_link(sand.file(), &old))?.is_none() {
            return Ok(());
        }

        let (mut first, mut second) = (sand.journal().pending(), sand.journal().pending());
        first.list(&[sand.folders.container.join("new.mp4")])?;
        assert!(fs::read_to_string(sand.file())?.contains("new.mp4"), "the listing is not in the journal");
        assert_eq!(fs::read(&old)?, before, "the listing was written into the old journal");
        second.list(&[sand.folders.container.join("other.mp4")])?;
        let listed = fs::read(sand.file())?;
        fs::remove_file(&old)?;
        fs::hard_link(sand.file(), &old)?;
        first.clear()?;
        assert!(!fs::read_to_string(sand.file())?.contains("new.mp4"), "the clear is not in the journal");
        assert_eq!(fs::read(&old)?, listed, "the clear was written into the journal it replaced");
        second.clear()?;
        Ok(())
    }

    /// A journal is read no further than its bound, however long the file: one byte past it tells a
    /// journal that is too long.
    #[test]
    fn a_journal_is_never_read_past_its_bound() -> Test {
        struct Counted<R> {
            inner: R,
            read: u64,
        }
        impl<R: Read> Read for Counted<R> {
            fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
                let read = self.inner.read(buf)?;
                self.read += u64::try_from(read).unwrap();
                Ok(read)
            }
        }
        let mut file = Counted { inner: io::repeat(b' ').take(4 * MAX_JOURNAL_BYTES), read: 0 };
        let bytes = bounded(&mut file, MAX_JOURNAL_BYTES)?;
        assert_eq!(u64::try_from(bytes.len())?, MAX_JOURNAL_BYTES + 1);
        assert_eq!(file.read, MAX_JOURNAL_BYTES + 1, "the journal was read past its bound");
        Ok(())
    }

    /// A list longer than the journal holds is refused, and the journal as it was stays.
    #[test]
    fn a_list_past_the_journals_bound_is_refused() -> Test {
        let sand = Sandbox::new()?;
        let journal = sand.journal();
        sand.write_journal(&[entry("old.mp4")]);
        let before = fs::read(sand.file())?;
        let long = "x".repeat(1 << 20);
        let entries: Vec<Entry> = (0..17).map(|n| Entry { path: format!("{n}{long}"), kind: Kind::File(None), export: None, left: None }).collect();
        let refused = journal.write(&entries, &Taken::default());
        assert!(refused.is_err(), "a journal past its bound was written");
        assert_eq!(fs::read(sand.file())?, before);
        Ok(())
    }

    /// A write killed before its rename leaves a temporary file beside the journal; the next start
    /// removes it, and reads the journal the kill left whole.
    #[test]
    fn a_start_sweeps_what_a_killed_write_left_and_reads_the_old_journal() -> Test {
        let sand = Sandbox::new()?;
        let partial = sand.put("card.mp4", b"half");
        sand.write_journal(&[entry("card.mp4")]);
        let leftover = sand.folders.config.join(format!("{TEMP_PREFIX}abc.tmp"));
        fs::write(&leftover, b"{\"outputs\": [{\"path\": \"half writ")?;
        let mine = sand.folders.config.join("settings.json");
        fs::write(&mine, b"{}")?;

        sand.start()?;
        assert!(!leftover.exists() && !partial.exists());
        assert!(mine.exists(), "the sweep removed a file that is not the journal's");
        Ok(())
    }

    /// An export that lists `output` and is then held, with the gate it opens once it has listed and
    /// the gate that lets it end: it writes `output` before it is held when `early`, and once it is let
    /// go otherwise.
    fn held_export(output: &Path, early: bool) -> (Script, Arc<Gate>, Arc<Gate>) {
        let (listed, release) = (Arc::new(Gate::default()), Arc::new(Gate::default()));
        let (opened, wait, written) = (listed.clone(), release.clone(), output.to_path_buf());
        let script: Script = Box::new(move |_, list_outputs| {
            list_outputs(std::slice::from_ref(&written))?;
            let write = || fs::write(&written, b"being written").map_err(|error| CraftError::io(error.to_string()));
            if early {
                write()?;
            }
            opened.open();
            assert!(wait.wait(), "the test never let the export end");
            if !early {
                write()?;
            }
            Ok(Value::Null)
        });
        (script, listed, release)
    }

    /// The export of `engine`, run on a thread of its own as an app makes its call with progress.
    fn exporting(engine: &Arc<Engine>) -> thread::JoinHandle<Result<Value>> {
        let engine = engine.clone();
        thread::spawn(move || engine.request_with_progress("export", Value::Null, |_, _, _| {}, &CancelToken::new()))
    }

    /// Engines of one app share the journal: a second engine started while the first one's export
    /// runs does not delete what it is writing nor drop its entry, even where an entry the first
    /// start could not deal with names the same file, deals with what a killed run of another process
    /// left, and the first still clears its entry at its end.
    #[cfg(unix)]
    #[test]
    fn a_second_engines_start_leaves_a_running_exports_files_alone() -> Test {
        use std::os::unix::fs::PermissionsExt;
        let sand = Sandbox::new()?;
        // A killed run left a partial file the first start cannot delete, so it stays held.
        let output = sand.put("locked/running.mp4", b"half");
        sand.write_journal(&[entry("locked/running.mp4")]);
        let locked = sand.folders.container.join("locked");
        fs::set_permissions(&locked, fs::Permissions::from_mode(0o500))?;
        let (script, listed, release) = held_export(&output, true);
        let first = Arc::new(sand.start_running(script)?);
        fs::set_permissions(&locked, fs::Permissions::from_mode(0o700))?;
        if first.recovery().failed.is_empty() {
            // A user the permissions do not hold back (root) deleted it anyway.
            return Ok(());
        }
        // Another process ran an export with the journal meanwhile and was killed: the export's
        // listing reads that when it takes the journal, and keeps it for a start.
        let stale = sand.put("stale.mp4", b"half");
        let mut journal: Value = serde_json::from_slice(&fs::read(sand.file())?)?;
        journal[OUTPUTS].as_array_mut().ok_or("no list")?.push(entry("stale.mp4"));
        fs::write(sand.file(), journal.to_string())?;
        let export = exporting(&first);
        assert!(listed.wait(), "the export never listed its output");

        let second = sand.start()?;
        assert_eq!(fs::read(&output)?, b"being written", "the start deleted a running export's file");
        assert!(!stale.exists(), "a start kept what a killed run of another process left");
        assert_eq!(second.recovery().removed, [sand.real("stale.mp4")], "{:?}", second.recovery());
        assert!(second.recovery().failed.is_empty(), "{:?}", second.recovery());
        assert!(fs::read_to_string(sand.file())?.contains("locked/running.mp4"), "the running export's entry was dropped");

        release.open();
        assert_eq!(export.join().unwrap(), Ok(Value::Null));
        assert!(!sand.file().exists(), "the running export's entry outlived it");
        Ok(())
    }

    /// A second engine's start never removes a folder a running export of the process is about to
    /// write into, even one that is empty now and that a killed run listed as one it made.
    #[test]
    fn a_second_engines_start_leaves_the_folder_a_running_export_writes_into() -> Test {
        let sand = Sandbox::new()?;
        let output = sand.folders.container.join("busy/card.mp4");
        let (script, listed, release) = held_export(&output, false);
        let first = Arc::new(sand.start_running(script)?);
        // A killed run of another process made the folder, and the export's listing reads its entry
        // when it takes the journal.
        fs::create_dir(sand.folders.container.join("busy"))?;
        sand.write_journal_with(&[], &[entry("busy")]);
        let export = exporting(&first);
        assert!(listed.wait(), "the export never listed its output");

        let second = sand.start()?;
        assert!(sand.folders.container.join("busy").is_dir(), "the start removed the folder a running export writes into: {:?}", second.recovery());
        assert!(second.recovery().removed.is_empty(), "{:?}", second.recovery());
        release.open();
        assert_eq!(export.join().unwrap(), Ok(Value::Null));
        assert_eq!(fs::read(&output)?, b"being written");
        Ok(())
    }

    /// A second export of the process may not list a file a running export has listed and not ended:
    /// its listing is refused, before any of it is written, in exactly these words, and the export
    /// answers the refusal without touching the file the first export is writing. Once the first has
    /// ended, a later export may list the path after all.
    #[test]
    fn a_second_export_of_a_running_exports_file_is_refused_in_its_exact_words() -> Test {
        let sand = Sandbox::new()?;
        let output = sand.folders.container.join("card.mp4");
        let (script, listed, release) = held_export(&output, true);
        let first = Arc::new(sand.start_running(script)?);
        let export = exporting(&first);
        assert!(listed.wait(), "the export never listed its output");

        let held = output.clone();
        let second = sand.start_running(Box::new(move |_, list_outputs| list_outputs(std::slice::from_ref(&held)).map(|()| Value::Null)))?;
        let refused = second.request_with_progress("export", Value::Null, |_, _, _| {}, &CancelToken::new());
        assert_eq!(refused, Err(sand.held_by_another("card.mp4")), "the refusal, in its exact words: {refused:?}");
        assert_eq!(fs::read(&output)?, b"being written", "a refused second export touched the file the first export is writing");
        assert!(fs::read_to_string(sand.file())?.contains("card.mp4"), "the refused listing disturbed the running export's entry");

        release.open();
        assert_eq!(export.join().unwrap(), Ok(Value::Null));
        assert!(!sand.file().exists(), "an entry outlived the export");
        // The path belongs to no running export now: a later export may list it, and its own end
        // leaves the file the first export finished, having never written over it.
        let mut later = sand.journal().pending();
        later.list(std::slice::from_ref(&output))?;
        later.clear()?;
        assert_eq!(fs::read(&output)?, b"being written");
        Ok(())
    }

    /// Refusal is one export's path from another's, not a path from itself: an export may list its
    /// own path again, which adds no entry, and its end clears the one it has.
    #[test]
    fn an_export_may_list_its_own_path_again() -> Test {
        let sand = Sandbox::new()?;
        let output = sand.folders.container.join("card.mp4");
        let mut export = sand.journal().pending();
        export.list(std::slice::from_ref(&output))?;
        export.list(std::slice::from_ref(&output))?;
        let journal: Value = serde_json::from_slice(&fs::read(sand.file())?)?;
        assert_eq!(journal[OUTPUTS].as_array().map(Vec::len), Some(1), "{journal}");
        export.clear()?;
        assert!(!sand.file().exists());
        Ok(())
    }

    /// A second listing of the path a running export has listed is refused before any of it is
    /// written, so the refused export has nothing of its own to delete however it ends — and, on a
    /// volume that folds them, so is a second listing of the same file spelt another way, which is
    /// the same one file. The order is the one in which entries told apart by their value lost the
    /// file: the second export lists while nothing is at the path yet, the holder writes there and
    /// finishes, and the second ends after it, cancelled, killed or failed. The file the holder
    /// finished stays through each ending and the restart after it, the refused listing wrote
    /// nothing, and the refusal names the path as the second export spelt it.
    #[test]
    fn a_refused_export_deletes_nothing_of_the_export_that_holds_the_path() -> Test {
        // One path as one export lists it, and — where this volume folds them — that file spelt
        // another way: other case, another Unicode form, and both at once.
        let mut spellings = vec![("card.mp4".to_string(), "card.mp4".to_string())];
        spellings.extend(spellings_folding_to_one(&Sandbox::new()?));
        for (spelling, another) in &spellings {
            for (ending, end) in endings() {
                let sand = Sandbox::new()?;
                let output = sand.folders.container.join(spelling);
                let alt = sand.folders.container.join(another);
                let (mut holder, mut refused) = (sand.journal().pending(), sand.journal().pending());
                let held_by = holder.export;
                holder.list(std::slice::from_ref(&output))?;
                let listing = refused.list(std::slice::from_ref(&alt));
                let after_refusal: Value = serde_json::from_slice(&fs::read(sand.file())?)?;
                sand.put(spelling, b"the finished movie");
                holder.clear()?;
                end(refused)?;
                let engine = sand.start()?;
                let kept = fs::read(&output).ok();
                assert_eq!(kept.as_deref(), Some(&b"the finished movie"[..]), "{spelling} and {another}, {ending}: the holder's finished file was lost");
                assert_eq!(engine.recovery(), &Recovery::default(), "{spelling} and {another}, {ending}");
                assert!(!sand.file().exists(), "{spelling} and {another}, {ending}: the journal outlived both exports");
                assert_eq!(listing, Err(sand.held_by_another(another)), "{spelling} and {another}, {ending}");
                assert_eq!(
                    after_refusal[OUTPUTS],
                    json!([{ PATH: spelling, EXPORT: held_by }]),
                    "{spelling} and {another}, {ending}: the refused listing was written: {after_refusal}"
                );
            }
        }
        Ok(())
    }

    /// A path is one export's whatever the other would put there: a file where a running export's
    /// writer makes a folder for its own files is refused, and so is a file whose path needs a folder
    /// where a running export writes a file, each in the refusal's words naming that path.
    #[test]
    fn a_file_and_a_folder_at_one_path_are_two_exports_writing_it() -> Test {
        let sand = Sandbox::new()?;
        let container = &sand.folders.container;
        let (mut sequence, mut over_its_folder) = (sand.journal().pending(), sand.journal().pending());
        sequence.list(&[container.join("frames/f_00000.png")])?;
        assert_eq!(over_its_folder.list(&[container.join("frames")]), Err(sand.held_by_another("frames")));
        sequence.clear()?;
        let (mut movie, mut below_it) = (sand.journal().pending(), sand.journal().pending());
        movie.list(&[container.join("card")])?;
        assert_eq!(below_it.list(&[container.join("card/f_00000.png")]), Err(sand.held_by_another("card")));
        movie.clear()?;
        assert!(!sand.file().exists(), "a refused listing was written");
        Ok(())
    }

    /// A running export's path holds however its own entry names it, not only by the kind this
    /// listing would put there: an export that listed `card` as a file and `card/x.png` — whose
    /// writer can make only one of the two, but whose entries hold the name either way — holds
    /// `card` against a second export whose own new file would need the folder `card`, and the
    /// refusal names it. Every entry of a listing counts, so no entry's kind hides another's.
    #[test]
    fn a_path_held_as_a_file_and_as_a_folder_holds_by_both() -> Test {
        let sand = Sandbox::new()?;
        let container = &sand.folders.container;
        let mut both = sand.journal().pending();
        both.list(&[container.join("card"), container.join("card/x.png")])?;
        let mut other = sand.journal().pending();
        assert_eq!(other.list(std::slice::from_ref(&container.join("card/y.png"))), Err(sand.held_by_another("card")));
        both.clear()?;
        assert!(!sand.file().exists(), "a refused listing was written");
        Ok(())
    }

    /// A cancelled export removes no folder another running export of the process still needs: the
    /// new folder both exports' files need stays, though the cancel leaves it empty, listed by the
    /// other export alone, and goes once no running export needs it, with the other's own cancel.
    #[test]
    fn a_cancelled_export_leaves_a_folder_another_running_export_needs() -> Test {
        let sand = Sandbox::new()?;
        let container = &sand.folders.container;
        let (mut running, mut cancelled) = (sand.journal().pending(), sand.journal().pending());
        running.list(&[container.join("shared/one.png")])?;
        cancelled.list(&[container.join("shared/two.png")])?;
        let written = sand.put("shared/two.png", b"half");
        cancelled.remove()?;
        assert!(!written.exists(), "the cancel left the file it wrote");
        assert!(container.join("shared").is_dir(), "a cancel removed the folder another running export needs");
        let journal: Value = serde_json::from_slice(&fs::read(sand.file())?)?;
        assert_eq!(journal[FOLDERS], json!([{ PATH: "shared", EXPORT: running.export }]), "{journal}");
        sand.put("shared/one.png", b"half");
        running.remove()?;
        assert!(!container.join("shared").exists(), "the folder outlived every export that needed it");
        assert!(!sand.file().exists());
        Ok(())
    }

    /// A dead process's exports may carry the numbers this process's running exports carry, which is
    /// harmless: an entry read from a journal is no running export's, whatever number it names. An
    /// export's end takes nothing of it, and a start deals with it by its own record while an export
    /// of the same number runs.
    #[test]
    fn a_dead_processs_export_numbers_equal_to_live_ones_belong_to_no_live_export() -> Test {
        let sand = Sandbox::new()?;
        let container = &sand.folders.container;
        // What a killed process left: a partial file and the folder its writer made, listed by an
        // export of the number `live` carries.
        let left = |live: &Pending| {
            let partial = sand.put("dead/card.mp4", b"half");
            sand.write_journal_with(&[json!({ PATH: "dead/card.mp4", EXPORT: live.export })], &[json!({ PATH: "dead", EXPORT: live.export })]);
            partial
        };
        let mut ending = sand.journal().pending();
        let number = ending.export;
        let partial = left(&ending);
        ending.list(&[container.join("live/card.mp4")])?;
        sand.put("live/card.mp4", b"half of the live one");
        ending.remove()?;
        assert!(partial.exists(), "an export's end deleted what a dead export of its number left");
        let journal: Value = serde_json::from_slice(&fs::read(sand.file())?)?;
        assert_eq!(journal[OUTPUTS], json!([{ PATH: "dead/card.mp4", EXPORT: number }]), "an export's end took a dead export's entry: {journal}");
        assert_eq!(journal[FOLDERS], json!([{ PATH: "dead", EXPORT: number }]), "{journal}");

        let mut running = sand.journal().pending();
        let partial = left(&running);
        running.list(&[container.join("live/card.mp4")])?;
        let engine = sand.start()?;
        assert_eq!(engine.recovery().removed, [sand.real("dead/card.mp4"), sand.real("dead")], "{:?}", engine.recovery());
        assert!(!partial.exists());
        running.clear()?;
        assert!(!sand.file().exists());
        Ok(())
    }

    /// What a later export of a finished export's path does at its end.
    #[derive(Clone, Copy, Debug)]
    enum Ending {
        /// Cancelled before it reached the path: the finished file stays as it was.
        CancelledBeforeReaching,
        /// Cancelled after it wrote its own file there: what it wrote goes, since it wrote it.
        CancelledAfterReaching,
        /// Killed before it reached the path: the next start keeps the file it found when it listed.
        KilledBeforeReaching,
        /// Failed before it wrote there: it deletes only what it wrote, so the finished file stays.
        Failed,
        /// Killed after it wrote: the next start deletes exactly what that export wrote.
        KilledAfterReaching,
    }

    /// A finished export keeps its file whatever a later export of the same path does, before a
    /// restart and after one. The later export may only list the path once the first has ended, and
    /// its entry records the finished file as what was there before: a cancel or a failure before it
    /// reaches the path, and a kill that leaves an entry no write followed, all leave that file, and
    /// only a cancel, a failure or a kill after the export wrote there removes anything, and then exactly the
    /// bytes that export wrote, never the finished file it found.
    #[test]
    fn a_finished_export_keeps_its_file_through_every_ending_of_a_later_export_of_its_path() -> Test {
        let endings =
            [Ending::CancelledBeforeReaching, Ending::CancelledAfterReaching, Ending::KilledBeforeReaching, Ending::Failed, Ending::KilledAfterReaching];
        for ending in endings {
            let sand = Sandbox::new()?;
            let output = sand.folders.container.join("card.mp4");
            let (mut finished, mut later) = (sand.journal().pending(), sand.journal().pending());
            finished.list(std::slice::from_ref(&output))?;
            sand.put("card.mp4", b"the finished movie");
            finished.clear()?;
            later.list(std::slice::from_ref(&output))?;
            match ending {
                Ending::CancelledBeforeReaching => {
                    later.remove()?;
                    assert_eq!(fs::read(&output)?, b"the finished movie", "a cancel before reaching the path deleted a finished file");
                }
                Ending::CancelledAfterReaching => {
                    sand.put("card.mp4", b"half a newer movie, cut short");
                    later.remove()?;
                    assert!(!output.exists(), "a cancel after writing left the file this export wrote");
                }
                Ending::Failed => {
                    later.remove()?;
                    assert_eq!(fs::read(&output)?, b"the finished movie", "a failed export that never wrote the path deleted the finished file");
                }
                Ending::KilledBeforeReaching => {
                    later.killed();
                    let engine = sand.start()?;
                    assert_eq!(engine.recovery().untouched, [sand.real("card.mp4")], "{:?}", engine.recovery());
                    assert_eq!(fs::read(&output)?, b"the finished movie", "a restart deleted the file a killed run listed but never wrote");
                }
                Ending::KilledAfterReaching => {
                    sand.put("card.mp4", b"half a newer movie, cut short");
                    later.killed();
                    let engine = sand.start()?;
                    assert_eq!(engine.recovery().removed, [sand.real("card.mp4")], "{:?}", engine.recovery());
                    assert!(!output.exists(), "a restart kept the partial file a killed run wrote");
                }
            }
            assert!(!sand.file().exists(), "{ending:?}: the journal outlived the endings");
        }
        Ok(())
    }

    /// An export that finished is listed until its caller says what becomes of its files, and is refused
    /// to no later one: kept, they stay, and taken back, they go with the folder made for them, but for a
    /// file it listed again as finished, as a cancel's go. Either way nothing of it stays listed.
    #[test]
    fn a_finished_export_is_listed_until_its_files_are_kept_or_taken_back() -> Test {
        for kept in [true, false] {
            let sand = Sandbox::new()?;
            let (card, item) = (sand.folders.container.join("made/card.mp4"), sand.folders.container.join("item.mp4"));
            let mut finished = sand.journal().pending();
            finished.list(&[card.clone(), item.clone()])?;
            sand.put("made/card.mp4", b"the finished movie");
            sand.put("item.mp4", b"a queue's finished item");
            finished.list(std::slice::from_ref(&item))?;
            finished.await_delivery();
            let journal: Value = serde_json::from_slice(&fs::read(sand.file())?)?;
            assert_eq!(journal[OUTPUTS].as_array().map(Vec::len), Some(2), "a finished export whose caller has no answer is not listed: {journal}");
            if kept {
                finished.clear()?
            } else {
                finished.remove()?
            }
            assert_eq!((card.exists(), card.parent().is_some_and(Path::exists)), (kept, kept), "kept: {kept}");
            assert!(item.exists(), "a file the export listed again as finished went");
            assert!(!sand.file().exists(), "the journal outlived the export");
            assert!(!lock(&KNOWN).contains_key(&sand.journal().file), "the process holds the journal with no export of it left");
        }
        Ok(())
    }

    /// What became of a path once an export had finished there and before it is taken back, and what the
    /// path then holds in the end: nothing, or the bytes of whoever wrote there last.
    type Since = (&'static str, fn(&Sandbox, Pending, Pending) -> Result<()>, Option<&'static [u8]>);

    /// A finished export taken back removes its own file and never another's, both exports held in flight
    /// at one path: one a later export finished, whether its caller has it yet or not, is that export's;
    /// one a later export is still writing stays when it finishes and goes when it does not; and one any
    /// other writer put there is no export's to delete.
    #[test]
    fn a_finished_export_taken_back_never_removes_a_file_written_after_it() -> Test {
        const FIRST: &[u8] = b"the first export's movie";
        /// Of another size than the first, since a phone's clock ticks too coarsely to tell two writes in
        /// a row apart by their time.
        const LATER: &[u8] = b"the movie written later";
        const ALIKE: &[u8] = b"a movie of the same size";
        const _: () = assert!(LATER.len() != FIRST.len() && ALIKE.len() == FIRST.len());
        /// Writes over the first movie in the same file, with its size and time put back.
        fn write_alike(sand: &Sandbox) -> Result<()> {
            let card = sand.folders.container.join("card.mp4");
            let alike = || -> io::Result<()> {
                let when = fs::metadata(&card)?.modified()?;
                fs::write(&card, ALIKE)?;
                File::options().write(true).open(&card)?.set_modified(when)
            };
            alike().map_err(|error| CraftError::io(error.to_string()))
        }
        let cases: [Since; 11] = [
            (
                "a later export finished and was kept",
                |sand, first, later| {
                    write_alike(sand)?;
                    later.clear()?;
                    first.remove()
                },
                Some(ALIKE),
            ),
            (
                "a later export finished and is kept after",
                |sand, first, mut later| {
                    write_alike(sand)?;
                    later.await_delivery();
                    first.remove()?;
                    later.clear()
                },
                Some(ALIKE),
            ),
            (
                "a later export finished and is taken back too",
                |sand, first, mut later| {
                    sand.put("card.mp4", LATER);
                    later.await_delivery();
                    first.remove()?;
                    later.remove()
                },
                None,
            ),
            (
                "a later export is writing and finishes",
                |sand, first, later| {
                    sand.put("card.mp4", b"half");
                    first.remove()?;
                    assert!(sand.folders.container.join("card.mp4").exists(), "the file went from under the export writing it");
                    sand.put("card.mp4", LATER);
                    later.clear()
                },
                Some(LATER),
            ),
            (
                "a later export is running, and is cancelled before it writes",
                |_, first, later| {
                    first.remove()?;
                    later.remove()
                },
                None,
            ),
            (
                "a later export was cancelled before it wrote",
                |_, first, later| {
                    later.remove()?;
                    first.remove()
                },
                None,
            ),
            (
                "a later export is running, and is killed before it writes",
                |sand, first, later| {
                    first.remove()?;
                    later.killed();
                    sand.start().map(drop)
                },
                None,
            ),
            (
                "another writer replaced it",
                |sand, first, later| {
                    later.remove()?;
                    sand.put("card.mp4", LATER);
                    first.remove()
                },
                Some(LATER),
            ),
            (
                "another writer edited it, and put its size and time back",
                |sand, first, later| {
                    later.remove()?;
                    let card = sand.folders.container.join("card.mp4");
                    let finished = Left::at(&card);
                    // The time of a change cannot be set, so the edit is made until the disk's clock has moved.
                    assert!(eventually(|| write_alike(sand).is_ok() && Left::at(&card) != finished));
                    first.remove()
                },
                Some(ALIKE),
            ),
            (
                "another writer replaced it, and the process was killed before its caller had an answer",
                |sand, first, later| {
                    later.remove()?;
                    sand.put("card.mp4", LATER);
                    first.killed();
                    sand.start().map(drop)
                },
                Some(LATER),
            ),
            (
                "another writer replaced it before the export now running listed it, and that one is cancelled",
                |sand, first, later| {
                    later.remove()?;
                    let mut running = sand.journal().pending();
                    running.list(&[sand.put("card.mp4", LATER)])?;
                    first.remove()?;
                    running.remove()
                },
                Some(LATER),
            ),
        ];
        for (since, end, left) in cases {
            let sand = Sandbox::new()?;
            let output = sand.folders.container.join("card.mp4");
            let (mut first, mut later) = (sand.journal().pending(), sand.journal().pending());
            first.list(std::slice::from_ref(&output))?;
            sand.put("card.mp4", FIRST);
            first.await_delivery();
            later.list(std::slice::from_ref(&output)).map_err(|refused| format!("{since}: a finished export refused a later one its path: {refused}"))?;
            end(&sand, first, later).map_err(|error| format!("{since}: {error}"))?;
            assert_eq!(fs::read(&output).ok().as_deref(), left, "{since}");
        }
        Ok(())
    }

    /// The folder a finished export made outlives its take-back while another export's file lies in it,
    /// and goes at the next start once that file has gone too.
    #[test]
    fn a_finished_export_taken_back_leaves_a_folder_another_export_writes_in_to_the_next_start() -> Test {
        let sand = Sandbox::new()?;
        let container = &sand.folders.container;
        let (mut first, mut later) = (sand.journal().pending(), sand.journal().pending());
        first.list(&[container.join("made/one.png")])?;
        sand.put("made/one.png", b"one");
        first.await_delivery();
        later.list(&[container.join("made/two.png")])?;
        first.remove()?;
        assert!(!container.join("made/one.png").exists() && container.join("made").is_dir());
        sand.put("made/two.png", b"half");
        later.remove()?;
        sand.start()?;
        assert!(!container.join("made").exists(), "the folder outlived both exports and a start");
        Ok(())
    }

    /// A kill between an export's end and its caller's answer leaves its files listed, so the next start
    /// deletes them, while a start in the same process meanwhile leaves them to the caller. A file a later
    /// export finished there, whose caller has it, is no longer the earlier one's to lose.
    #[test]
    fn a_kill_before_a_finished_exports_caller_has_its_answer_leaves_its_files_to_the_next_start() -> Test {
        let sand = Sandbox::new()?;
        let mut finished = sand.journal().pending();
        finished.list(&[sand.folders.container.join("card.mp4")])?;
        let card = sand.put("card.mp4", b"the finished movie");
        finished.await_delivery();
        assert_eq!(sand.start()?.recovery(), &Recovery::default());
        assert!(card.exists(), "a start of the same process deleted a finished file its caller may still keep");
        finished.killed();
        assert_eq!(sand.start()?.recovery().removed, [sand.real("card.mp4")]);
        assert!(!card.exists() && !sand.file().exists());

        let (mut finished, mut later) = (sand.journal().pending(), sand.journal().pending());
        finished.list(std::slice::from_ref(&card))?;
        sand.put("card.mp4", b"the finished movie");
        finished.await_delivery();
        later.list(std::slice::from_ref(&card))?;
        sand.put("card.mp4", b"the later movie");
        later.clear()?;
        finished.killed();
        assert_eq!(sand.start()?.recovery(), &Recovery::default());
        assert_eq!(fs::read(&card)?, b"the later movie", "the kill of the earlier export took the later one's file");
        Ok(())
    }

    /// An export in `sand` that has finished the file `name`, and whose caller has no answer yet, with that file:
    /// longer than the one that stood there, since a phone's clock ticks too coarsely to tell the two by their times.
    fn undelivered(sand: &Sandbox, name: &str) -> std::result::Result<(Pending, PathBuf), CraftError> {
        let mut export = sand.journal().pending();
        let path = sand.folders.container.join(name);
        export.list(from_ref(&path))?;
        let file = sand.put(name, &[fs::read(&path).unwrap_or_default(), b"the finished movie".to_vec()].concat());
        export.await_delivery();
        Ok((export, file))
    }

    /// A folder an export made for its file waits for a start where a later export has finished in it, though the
    /// earlier one, taken back, has no file there any more: the later one found the folder there and lists none.
    #[test]
    fn a_folder_made_for_a_file_a_later_export_finished_goes_once_both_are_taken_back() -> Test {
        let sand = Sandbox::new()?;
        let (earlier, card) = undelivered(&sand, "new/card.mp4")?;
        let (later, _) = undelivered(&sand, "new/card.mp4")?;
        earlier.remove()?;
        assert!(card.exists(), "the later export's file went");
        later.remove()?;
        assert!(!card.exists());
        assert_eq!(sand.start()?.recovery().removed, [sand.real("new")]);
        Ok(())
    }

    /// The folder waits for a start whichever way the later of the two ends: killed before its caller has the
    /// answer, the start that takes the killed one's file back removes the folder after it, and leaves nothing.
    #[test]
    fn a_folder_a_finished_export_made_goes_when_a_start_finds_a_later_one_killed_at_it() -> Test {
        let sand = Sandbox::new()?;
        let (earlier, _) = undelivered(&sand, "new/card.mp4")?;
        let (later, card) = undelivered(&sand, "new/card.mp4")?;
        earlier.remove()?;
        later.killed();
        assert_eq!(sand.start()?.recovery().removed, [sand.real("new/card.mp4"), sand.real("new")], "the folder was left for good");
        assert!(!card.exists() && !sand.file().exists(), "a file or an entry outlived the start that cleared them");
        Ok(())
    }

    /// A finished export that wrote nothing at a path it listed takes nothing back there: an earlier file
    /// stays as it was found, and so does a file that came after it, at the time and after a kill.
    #[test]
    fn a_finished_export_takes_back_nothing_where_it_wrote_nothing() -> Test {
        for (killed, earlier) in [(false, true), (false, false), (true, true), (true, false)] {
            let sand = Sandbox::new()?;
            let card = sand.folders.container.join("card.mp4");
            if earlier {
                sand.put("card.mp4", b"an earlier movie");
            }
            let mut finished = sand.journal().pending();
            finished.list(std::slice::from_ref(&card))?;
            finished.await_delivery();
            if !earlier {
                sand.put("card.mp4", b"a movie of another writer");
            }
            if killed {
                finished.killed();
                sand.start()?;
            } else {
                finished.remove()?;
            }
            assert!(card.exists() && !sand.file().exists(), "killed: {killed}, a file was there before: {earlier}");
        }
        Ok(())
    }

    /// A disk that will not say what is at a finished export's path, as the export finishes or as it is taken
    /// back, gives no word on whose file is there: the take-back names the file and deletes nothing, and the
    /// file stays listed. The next start deletes it once the disk says it is still the one the export
    /// finished. Where nothing ever told what that one was, no start could, so it leaves the file and says so
    /// this once.
    #[cfg(unix)]
    #[test]
    fn a_finished_file_the_disk_will_not_tell_of_is_named_and_left() -> Test {
        let whens = [("finished", true, false), ("finished, and at the start", true, true), ("was taken back", false, false)];
        for (folder, (when, as_it_finished, at_the_start)) in ["made/deep", "made"].into_iter().flat_map(|folder| whens.map(|when| (folder, when))) {
            let case = format!("{folder} shut as the export {when}");
            let sand = Sandbox::new()?;
            if !permissions_hold(&sand)? {
                return Ok(());
            }
            let (shut, card) = (sand.folders.container.join(folder), sand.folders.container.join("made/deep/card.mp4"));
            let mut finished = sand.journal().pending();
            finished.list(std::slice::from_ref(&card))?;
            sand.put("made/deep/card.mp4", b"the finished movie");
            set_mode(&shut, if as_it_finished { 0o000 } else { 0o700 })?;
            finished.await_delivery();
            set_mode(&shut, if as_it_finished { 0o700 } else { 0o000 })?;
            let taken = finished.remove();
            set_mode(&shut, 0o700)?;
            let named = sand.real("made/deep/card.mp4").display().to_string();
            assert!(matches!(&taken, Err(CraftError::Io { message }) if message.contains(&named)), "{case}: {taken:?}");
            assert!(card.exists() && fs::read_to_string(sand.file())?.contains("card.mp4"), "{case}: the file went, or is no longer listed");
            if at_the_start {
                set_mode(&shut, 0o000)?;
            }
            let start = sand.start()?;
            if at_the_start {
                set_mode(&shut, 0o700)?;
            }
            let refused = if as_it_finished { vec![(sand.real("made/deep/card.mp4"), UNTOLD.to_string())] } else { Vec::new() };
            assert_eq!((card.exists(), &start.recovery().refused), (as_it_finished, &refused), "{case}: {:?}", start.recovery());
            let later = sand.start()?;
            assert!(!sand.file().exists() && later.recovery().refused.is_empty(), "{case}: it is named at every start: {:?}", later.recovery());
        }
        Ok(())
    }

    /// While the disk will not tell whose the file is, a running export that lists its path is handed no record
    /// of what was there before: its cancel leaves the file, which the next start deletes as the finished one's,
    /// and its finish makes the file its own, with nothing of the earlier one still listed.
    #[cfg(unix)]
    #[test]
    fn a_running_export_is_handed_no_file_the_disk_will_not_tell_of() -> Test {
        for finishes in [false, true] {
            let sand = Sandbox::new()?;
            if !permissions_hold(&sand)? {
                return Ok(());
            }
            let (finished, card) = undelivered(&sand, "made/card.mp4")?;
            let mut running = sand.journal().pending();
            running.list(std::slice::from_ref(&card))?;
            let shut = sand.folders.container.join("made");
            set_mode(&shut, 0o000)?;
            let taken = finished.remove();
            set_mode(&shut, 0o700)?;
            assert!(matches!(&taken, Err(CraftError::Io { message }) if message.contains("card.mp4")), "{taken:?}");
            assert_eq!(sand.start()?.recovery().removed, Vec::<PathBuf>::new(), "a start deleted a file under the export that lists it");
            if finishes {
                sand.put("made/card.mp4", b"the later export's movie");
                running.clear()?;
                assert!(!sand.file().exists(), "the earlier export's file stayed listed: {}", fs::read_to_string(sand.file())?);
            } else {
                running.remove()?;
                assert!(card.exists(), "the running export's cancel took a file nobody could tell was the earlier one's");
            }
            sand.start()?;
            assert_eq!(card.exists(), finishes, "the later export finishes: {finishes}");
        }
        Ok(())
    }

    /// A finished file the disk would not delete as it was taken back stays listed as that very file: a later
    /// export of its path takes the entry over only while it is still there, so its cancel deletes that file
    /// and never one another writer has put in its place.
    #[cfg(unix)]
    #[test]
    fn a_later_export_takes_over_a_finished_file_left_listed_only_while_it_is_that_file() -> Test {
        for replaced in [false, true] {
            let sand = Sandbox::new()?;
            if !permissions_hold(&sand)? {
                return Ok(());
            }
            let (finished, card) = undelivered(&sand, "made/card.mp4")?;
            let shut = sand.folders.container.join("made");
            set_mode(&shut, 0o500)?;
            let taken = finished.remove();
            set_mode(&shut, 0o700)?;
            assert!(matches!(&taken, Err(CraftError::Io { message }) if message.contains("card.mp4")), "{taken:?}");
            if replaced {
                sand.put("made/card.mp4", b"a movie of another writer");
            }
            let mut later = sand.journal().pending();
            later.list(std::slice::from_ref(&card))?;
            later.remove()?;
            // The folder the finished export made waits for the next start.
            let still = fs::read_to_string(sand.file())?;
            assert_eq!((card.exists(), still.contains("card.mp4")), (replaced, false), "another writer replaced the file: {replaced}, {still}");
        }
        Ok(())
    }

    /// A journal that cannot be written as an export finishes loses no file: the export has finished all the
    /// same, and the next write of the journal, the keep's or the take-back's own, makes good what this one
    /// lacked. One that still cannot be written then says so of each file the next start would delete, the
    /// one kept and the one another writer has put there, and of none that has gone.
    #[cfg(unix)]
    #[test]
    fn a_journal_that_cannot_be_written_as_an_export_finishes_loses_no_file() -> Test {
        for (written_later, replaced, kept) in
            [(true, false, true), (true, false, false), (true, true, false), (false, false, true), (false, false, false), (false, true, false)]
        {
            let case = format!("the journal is written later: {written_later}, another writer replaced the file: {replaced}, kept: {kept}");
            let sand = Sandbox::new()?;
            if !permissions_hold(&sand)? {
                return Ok(());
            }
            let config = &sand.folders.config;
            let mut finished = sand.journal().pending();
            finished.list(&[sand.folders.container.join("card.mp4")])?;
            let card = sand.put("card.mp4", b"the finished movie");
            set_mode(config, 0o500)?;
            finished.await_delivery();
            if written_later {
                set_mode(config, 0o700)?;
            }
            if replaced {
                sand.put("card.mp4", b"a movie of another writer");
            }
            let ended = if kept { finished.clear() } else { finished.remove() };
            set_mode(config, 0o700)?;
            let stays = kept || replaced;
            assert_eq!(card.exists(), stays, "{case}");
            if written_later || !stays {
                assert_eq!(ended, Ok(()), "{case}");
            } else {
                assert!(
                    matches!(&ended, Err(CraftError::Io { message }) if message.contains("the next start may delete") && message.contains("card.mp4")),
                    "{case}: {ended:?}"
                );
            }
            assert_eq!(sand.file().exists(), !written_later, "{case}");
        }
        // An earlier file the export never wrote is none the next start would delete, so nothing is said of it.
        let sand = Sandbox::new()?;
        let card = sand.put("card.mp4", b"an earlier movie");
        let mut finished = sand.journal().pending();
        finished.list(std::slice::from_ref(&card))?;
        set_mode(&sand.folders.config, 0o500)?;
        finished.await_delivery();
        let taken = finished.remove();
        set_mode(&sand.folders.config, 0o700)?;
        assert_eq!((taken, card.exists()), (Ok(()), true));
        Ok(())
    }

    /// A keep is never told as done while the next start may delete the file: where the journal could be written
    /// neither as the export finished nor now, a disk that will not tell of the file either is no word that the
    /// file has gone.
    #[cfg(unix)]
    #[test]
    fn a_keep_of_a_file_the_disk_will_not_tell_of_fails_while_the_journal_lists_it() -> Test {
        let sand = Sandbox::new()?;
        if !permissions_hold(&sand)? {
            return Ok(());
        }
        let (config, shut) = (&sand.folders.config, sand.folders.container.join("made"));
        let mut finished = sand.journal().pending();
        finished.list(&[shut.join("card.mp4")])?;
        sand.put("made/card.mp4", b"the finished movie");
        set_mode(config, 0o500)?;
        finished.await_delivery();
        set_mode(&shut, 0o000)?;
        let kept = finished.clear();
        set_mode(&shut, 0o700)?;
        set_mode(config, 0o700)?;
        assert!(matches!(&kept, Err(CraftError::Io { message }) if message.contains("the next start may delete") && message.contains("card.mp4")), "{kept:?}");
        Ok(())
    }

    /// An export whose file a later one has finished keeps nothing there, so a journal that cannot be written as
    /// its caller takes the answer puts no file of its own at risk, and is no failure.
    #[cfg(unix)]
    #[test]
    fn a_keep_of_a_file_a_later_export_has_finished_fails_for_no_journal() -> Test {
        let sand = Sandbox::new()?;
        if !permissions_hold(&sand)? {
            return Ok(());
        }
        let (earlier, card) = undelivered(&sand, "card.mp4")?;
        undelivered(&sand, "card.mp4")?.0.clear()?;
        // Another export still runs, so the journal has something to hold.
        let mut running = sand.journal().pending();
        running.list(&[sand.folders.container.join("other.mp4")])?;
        set_mode(&sand.folders.config, 0o500)?;
        let kept = earlier.clear();
        set_mode(&sand.folders.config, 0o700)?;
        assert_eq!((kept, card.exists()), (Ok(()), true));
        running.clear()?;
        Ok(())
    }

    /// A start deletes a finished export's file only while all its entry says of it holds: the number its volume
    /// gives it, its size and both its times.
    #[test]
    fn a_start_deletes_a_finished_file_only_as_its_entry_describes_it() -> Test {
        for amiss in [None, Some(FILE), Some(BYTES), Some(MODIFIED), Some(CHANGED)] {
            let sand = Sandbox::new()?;
            let card = sand.put("card.mp4", b"the finished movie");
            let mut listed = entry("card.mp4");
            listed[LEFT] = Left::at(&card).to_value();
            assert_eq!(listed[LEFT][FILE], json!(std::os::unix::fs::MetadataExt::ino(&fs::symlink_metadata(&card)?)));
            if let Some(key) = amiss {
                listed[LEFT][key] = json!(listed[LEFT][key].as_u64().unwrap() + 1);
            }
            sand.write_journal(&[listed]);
            sand.start()?;
            assert_eq!((card.exists(), sand.file().exists()), (amiss.is_some(), false), "amiss: {amiss:?}");
        }
        Ok(())
    }

    /// Taking a finished export back waits for no call of the engine: while the same engine runs a later
    /// export of the same path it answers at once, that export's file stays, and so it does after the
    /// engine has ended. Let go of unsaid, a finished export's files stay.
    #[test]
    fn a_finished_export_is_taken_back_while_the_engine_runs_a_later_one_of_its_path() -> Test {
        let sand = Sandbox::new()?;
        let output = sand.folders.container.join("card.mp4");
        let (writing, wrote) = mpsc::channel();
        let (let_go, released) = mpsc::channel::<()>();
        let (at, mut runs) = (output.clone(), 0);
        let engine = sand.start_running(Box::new(move |_, list_outputs| {
            runs += 1;
            list_outputs(std::slice::from_ref(&at))?;
            // Of a size of its own, since a phone's clock ticks too coarsely to tell two runs' files by their times.
            fs::write(&at, "run".repeat(runs)).map_err(|error| CraftError::io(error.to_string()))?;
            if runs == 2 {
                let _ = writing.send(());
                // Until the test lets it go on, or has ended and dropped the sender.
                let _ = released.recv();
            }
            Ok(Value::from(runs))
        }))?;
        let export = || engine.send_request_with_progress_holding_files("export", Value::Null, |_, _, _| {}, &CancelToken::new());
        let first = export()?.wait()?;
        assert_eq!(first.answer, 1);
        let second = export()?;
        assert!(wrote.within(DEADLINE).is_some(), "the later export of the path never ran");
        let (answered, answer) = mpsc::channel();
        let taking = thread::spawn(move || answered.send(first.files.take_back()));
        let taken = answer.within(DEADLINE);
        // Let go before anything is judged, so every thread ends whatever came.
        drop(let_go);
        let second = second.wait()?;
        let _ = taking.join();
        assert_eq!(taken, Some(Ok(())), "the taking back waited behind the running export");
        assert_eq!(fs::read(&output)?, b"runrun", "the later export's file went with the earlier one's");
        second.files.keep()?;
        let (third, fourth) = (export()?.wait()?, export()?.wait()?);
        engine.close()?;
        drop(third);
        assert_eq!(fs::read_to_string(&output)?, "run".repeat(4));
        fourth.files.take_back()?;
        assert!(!output.exists() && !sand.file().exists(), "an export taken back after the engine's end left its file");
        Ok(())
    }

    /// Every entry names the export that listed it, and an export's end takes apart exactly its own
    /// entries: two exports whose new files share one folder keep that folder's entry apart, and it
    /// stays listed as one export's while the other still writes into it, going only once the last
    /// of them has ended.
    #[test]
    fn the_journal_names_the_export_that_made_each_entry() -> Test {
        let sand = Sandbox::new()?;
        let container = &sand.folders.container;
        let (mut first, mut second) = (sand.journal().pending(), sand.journal().pending());
        assert_ne!(first.export, second.export, "two exports of one process share an identity");
        first.list(&[container.join("shared/one.png")])?;
        second.list(&[container.join("shared/two.png")])?;
        let journal: Value = serde_json::from_slice(&fs::read(sand.file())?)?;
        assert_eq!(journal[FOLDERS], json!([{ PATH: "shared", EXPORT: first.export }, { PATH: "shared", EXPORT: second.export }]), "{journal}");
        assert_eq!(journal[OUTPUTS], json!([{ PATH: "shared/one.png", EXPORT: first.export }, { PATH: "shared/two.png", EXPORT: second.export }]), "{journal}");
        // The later export's end takes its own entries only: the folder stays listed, as first's.
        second.clear()?;
        let journal: Value = serde_json::from_slice(&fs::read(sand.file())?)?;
        assert_eq!(journal[FOLDERS], json!([{ PATH: "shared", EXPORT: first.export }]), "one export's end cleared the other's folder entry: {journal}");
        assert_eq!(journal[OUTPUTS], json!([{ PATH: "shared/one.png", EXPORT: first.export }]), "{journal}");
        first.clear()?;
        assert!(!sand.file().exists());
        Ok(())
    }

    /// The export an entry names is part of the record: an entry a start could not delete keeps the
    /// number of the export that listed it through the rewrite that lists it again, and when a later
    /// export lists the path and takes the entry over, the record of what was there before comes
    /// along with it while the entry becomes the listing export's own. What a finished export left there
    /// lasts through the rewrite too, and goes with the take-over, since the listing export has not finished.
    #[cfg(unix)]
    #[test]
    fn a_journals_export_identity_survives_a_restart_and_a_take_over() -> Test {
        for finished in [false, true] {
            let sand = Sandbox::new()?;
            if !permissions_hold(&sand)? {
                return Ok(());
            }
            let file = sand.put("locked/card.mp4", b"the finished movie");
            let mut held = json!({ PATH: "locked/card.mp4", BYTES: 18, MODIFIED: 1234, EXPORT: 9 });
            if finished {
                held[LEFT] = Left::at(&file).to_value();
            }
            sand.write_journal(std::slice::from_ref(&held));
            let locked = sand.folders.container.join("locked");
            set_mode(&locked, 0o500)?;
            let engine = sand.start()?;
            set_mode(&locked, 0o700)?;
            assert_eq!(engine.recovery().failed.len(), 1, "{:?}", engine.recovery());
            let now: Value = serde_json::from_slice(&fs::read(sand.file())?)?;
            assert_eq!(now[OUTPUTS], json!([held]), "the rewrite lost the export that listed the entry it could not delete: {now}");
            // A later export listing the path takes the entry over: the record of what was there comes
            // along, and the identity becomes the listing export's.
            listed_as_one_entry(&sand, &file, "locked/card.mp4", 18, 1234)?;
        }
        Ok(())
    }

    /// A listed file whose folder, or a folder above that, is now a file is not there to delete: the entry
    /// is dropped, not tried again at every start.
    #[test]
    fn an_entry_whose_folder_is_now_a_file_is_absent() -> Test {
        let sand = Sandbox::new()?;
        let in_the_way = sand.put("exports", b"a file where the folder was");
        sand.write_journal(&[entry("exports/card.mp4"), entry("exports/deep/card.mp4")]);
        let engine = sand.start()?;
        let recovery = engine.recovery();
        assert!(recovery.failed.is_empty() && recovery.removed.is_empty(), "{recovery:?}");
        assert!(!sand.file().exists(), "an entry naming nothing stayed listed");
        assert_eq!(fs::read(&in_the_way)?, b"a file where the folder was");
        Ok(())
    }

    /// A listed file whose folder's path can lead nowhere, a link that leads round to itself or a name no disk
    /// takes, is dropped with one word of it too: the disk would refuse such a path at every start for good.
    #[cfg(unix)]
    #[test]
    fn an_entry_whose_folder_can_never_be_resolved_is_refused_once() -> Test {
        let sand = Sandbox::new()?;
        std::os::unix::fs::symlink("round", sand.folders.container.join("round"))?;
        let entries = ["round/card.mp4", "a\u{0}b/card.mp4", &format!("{}/card.mp4", "n".repeat(300))].map(entry);
        sand.write_journal(&entries);
        let engine = sand.start()?;
        let recovery = engine.recovery();
        assert_eq!((recovery.refused.len(), recovery.failed.len()), (entries.len(), 0), "{recovery:?}");
        assert!(!sand.file().exists(), "a path that can lead nowhere stayed listed");
        Ok(())
    }

    /// A listed file the disk will not let go stays listed, so the next start tries again, and so does
    /// a folder the export made that holds it, which that start removes after it.
    #[cfg(unix)]
    #[test]
    fn a_file_that_cannot_be_deleted_stays_listed() -> Test {
        use std::os::unix::fs::PermissionsExt;
        let sand = Sandbox::new()?;
        let partial = sand.put("made/locked/card.mp4", b"half");
        sand.write_journal_with(&[entry("made/locked/card.mp4")], &[entry("made/locked"), entry("made")]);
        let locked = partial.parent().unwrap().to_path_buf();
        fs::set_permissions(&locked, fs::Permissions::from_mode(0o500))?;

        let engine = sand.start()?;
        if !partial.exists() {
            // A user the permissions do not hold back (root) deletes it anyway, and the emptied
            // folder goes with it, so there is nothing left to open again.
            return Ok(());
        }
        fs::set_permissions(&locked, fs::Permissions::from_mode(0o700))?;
        assert_eq!(engine.recovery().failed.len(), 1, "{:?}", engine.recovery());
        assert!(engine.recovery().untouched.is_empty() && engine.recovery().removed.is_empty(), "{:?}", engine.recovery());
        let journal: Value = serde_json::from_slice(&fs::read(sand.file())?)?;
        assert_eq!(journal[OUTPUTS], json!([entry("made/locked/card.mp4")]), "an entry that could not be deleted was dropped");
        assert_eq!(journal[FOLDERS], json!([entry("made/locked"), entry("made")]), "the folders that hold it were dropped");
        // The next start of the same process tries it again, from the journal it reads again.
        let again = sand.start()?;
        assert_eq!(again.recovery().removed, [sand.real("made/locked/card.mp4"), sand.real("made/locked"), sand.real("made")], "{:?}", again.recovery());
        assert!(!sand.file().exists() && !sand.folders.container.join("made").exists());
        Ok(())
    }

    /// An export whose list cannot be cleared when it ends is answered as an error, never a success:
    /// the entry would make the next start delete the finished file.
    #[cfg(unix)]
    #[test]
    fn an_entry_that_cannot_be_cleared_is_reported_not_hidden() -> Test {
        use std::os::unix::fs::PermissionsExt;
        let sand = Sandbox::new()?;
        let (output, config) = (sand.folders.container.join("card.mp4"), sand.folders.config.clone());
        let script: Script = Box::new(move |_, list_outputs| {
            list_outputs(std::slice::from_ref(&output))?;
            fs::write(&output, b"a finished movie").unwrap();
            // The disk refuses the clear: the journal's folder no longer takes changes.
            fs::set_permissions(&config, fs::Permissions::from_mode(0o500)).unwrap();
            Ok(json!({"done": true}))
        });
        let engine = sand.start_running(script)?;
        let answered = engine.request_with_progress("export", Value::Null, |_, _, _| {}, &CancelToken::new());
        let held_back = fs::write(sand.folders.config.join("probe"), b"").is_err();
        fs::set_permissions(&sand.folders.config, fs::Permissions::from_mode(0o700))?;
        // A user the permissions do not hold back (root) can always clear it.
        if !held_back {
            return Ok(());
        }
        assert!(matches!(&answered, Err(CraftError::Io { message }) if message.contains("card.mp4")), "{answered:?}");
        Ok(())
    }

    // ——— One file spelt two ways: every comparison asks the volume that holds the paths ———

    /// The endings an export can have in these tests, and how to end one so: cancelled deletes what
    /// it wrote, killed leaves the journal and forgets the export, as a kill does, and failed deletes
    /// it as a cancel does. Where a start meets the killed export after the other export of the
    /// path has ended, the killed one is all that process was ever running.
    fn endings() -> [(&'static str, fn(Pending) -> Result<()>); 3] {
        [
            ("cancelled", Pending::remove),
            ("killed", |ended| {
                ended.killed();
                Ok(())
            }),
            ("failed", Pending::remove),
        ]
    }

    /// The rules this process read from the volume the sandbox's journal lies on.
    fn volume_rules(sand: &Sandbox) -> VolumeRules {
        VolumeRules::read(&sand.folders.config).map_or_else(VolumeRules::default, |(_, rules)| rules)
    }

    /// The spellings of one name this volume folds to one file: other case, if it folds case, both
    /// as lower-casing folds it and as only Unicode's full case folding does (`ß` against `SS`, which
    /// a Mac's disk holds as one name); another Unicode form, if it folds that; and one differing in
    /// both at once, if it folds both. A volume that keeps every spelling apart has none here, since
    /// a test that needs one file named two ways then has two files — the volume of two files has
    /// its own test next to these.
    fn spellings_folding_to_one(sand: &Sandbox) -> Vec<(String, String)> {
        let VolumeRules { case_sensitive, form_sensitive } = volume_rules(sand);
        let mut pairs = Vec::new();
        if !case_sensitive {
            pairs.push(("Card.MP4".to_string(), "CARD.MP4".to_string()));
            pairs.push(("Stra\u{df}e.mp4".to_string(), "STRASSE.MP4".to_string()));
        }
        if !form_sensitive {
            pairs.push(("\u{e1}lbum.mov".to_string(), "a\u{301}lbum.mov".to_string()));
        }
        if !case_sensitive && !form_sensitive {
            pairs.push(("\u{c1}lb\u{fa}m.MOV".to_string(), "a\u{301}lbu\u{301}m.mov".to_string()));
        }
        pairs
    }

    /// One name and another spelling of it that this volume folds to one file, if it folds any.
    /// Two spellings this volume folds to one name, or none after saying why, when the volume keeps
    /// every spelling apart and there is nothing for the journal to fold.
    fn folded_or_skip(sand: &Sandbox) -> std::result::Result<Option<(String, String)>, io::Error> {
        if let Some(pair) = one_spelling_folded(sand) {
            return Ok(Some(pair));
        }
        skipped("this volume keeps every spelling of a name apart")?;
        Ok(None)
    }

    /// A newer export lists `file` and the journal is read back showing one entry for it: the newer
    /// export's own, holding the stamp `bytes` and `modified` the other entry was holding — the take-
    /// over one path is, whatever spelling its listing came in under. That export is then cleared.
    fn listed_as_one_entry(sand: &Sandbox, file: &PathBuf, path: &str, bytes: u64, modified: u64) -> std::result::Result<(), Box<dyn std::error::Error>> {
        let mut later = sand.journal().pending();
        later.list(std::slice::from_ref(file))?;
        let now: Value = serde_json::from_slice(&fs::read(sand.file())?)?;
        assert_eq!(
            now[OUTPUTS],
            json!([{ PATH: path, EXPORT: later.export, BYTES: bytes, MODIFIED: modified }]),
            "a newer listing did not become one entry carrying the older record: {now}"
        );
        later.clear()?;
        Ok(())
    }

    fn one_spelling_folded(sand: &Sandbox) -> Option<(String, String)> {
        spellings_folding_to_one(sand).into_iter().next()
    }

    /// A pair of spellings of one name this volume keeps apart — the case pair where it reads case,
    /// the form pair where it reads form — and none where it folds both, since then no two spellings
    /// of one name anywhere under it are two files.
    fn one_spelling_kept_apart(sand: &Sandbox) -> Option<(String, String)> {
        let VolumeRules { case_sensitive, form_sensitive } = volume_rules(sand);
        if case_sensitive {
            Some(("Card.MP4".to_string(), "CARD.MP4".to_string()))
        } else if form_sensitive {
            Some(("\u{e1}lbum.mov".to_string(), "a\u{301}lbum.mov".to_string()))
        } else {
            None
        }
    }

    /// Whether a name and another spelling of it name one file on this volume: a file is put up
    /// under the first in the test's cache folder and the second is looked at for the same file.
    /// That is the volume's answer told another way than the probe asks it, and this test is where
    /// the two tellings must agree.
    fn answer_about(sand: &Sandbox, name: &str, spelling: &str) -> std::result::Result<bool, io::Error> {
        let put_up = sand.folders.cache.join(name);
        fs::write(&put_up, b"x")?;
        let folded = fs::symlink_metadata(sand.folders.cache.join(spelling)).is_ok();
        fs::remove_file(&put_up)?;
        Ok(folded)
    }

    /// The rules are read from the volume and not from the platform: what the volume does with a
    /// name and a spelling of it matches the rule read from it, on whatever machine runs the test —
    /// a Mac, whose internal disks fold case and form, or a Linux container that keeps both apart.
    #[test]
    fn the_volume_is_read_by_what_it_answers_and_not_by_its_platform() -> Test {
        let sand = Sandbox::new()?;
        let VolumeRules { case_sensitive, form_sensitive } = volume_rules(&sand);
        let folds_case = answer_about(&sand, "Probe.Case", "PROBE.CASE")?;
        assert_eq!(folds_case, !case_sensitive, "the case rule read is not what this volume does with names");
        let folds_form = answer_about(&sand, "\u{e1}lbum-probe", "a\u{301}lbum-probe")?;
        assert_eq!(folds_form, !form_sensitive, "the form rule read is not what this volume does with names");
        Ok(())
    }

    /// The take-over reaches across spellings: the journal holds an entry an earlier export left of
    /// a file, and a later export lists that same file spelt another way, with nothing there when it
    /// lists. The volume says one file, so the listing takes the left entry over — the record of
    /// what was there comes along, and the older entry is gone — and when the newer export writes
    /// and finishes, nothing of the older entry deletes its file, at the end or at a restart. A
    /// journal written before spellings were told apart may hold a later entry of the file too,
    /// spelt as the listing spells it: the listing takes every entry of the file over, and the
    /// record it keeps is the oldest's, the nearest to what was there before any export wrote it.
    #[test]
    fn a_later_export_of_one_file_spelt_another_way_takes_the_left_entry_over() -> Test {
        let sand = Sandbox::new()?;
        let Some((left, listing)) = folded_or_skip(&sand)? else {
            return Ok(());
        };
        sand.write_journal(&[json!({ PATH: left, BYTES: 18, MODIFIED: 1234, EXPORT: 9 }), json!({ PATH: listing, BYTES: 4, MODIFIED: 99, EXPORT: 10 })]);
        let file = sand.folders.container.join(&listing);
        listed_as_one_entry(&sand, &file, &listing, 18, 1234)?;
        sand.put(&listing, b"the finished movie");
        let engine = sand.start()?;
        assert_eq!(
            engine.recovery(),
            &Recovery::default(),
            "a restart deleted a finished export's file for an older entry of its other spelling: {:?}",
            engine.recovery()
        );
        assert_eq!(fs::read(&file)?, b"the finished movie", "the finished file did not survive the older entry");
        assert!(!sand.file().exists(), "the older entry outlived the export that took it over");
        Ok(())
    }

    /// Two killed exports whose files needed one folder, each spelt another way, leave that folder
    /// listed twice: a start deals with it once and reports it once, because the volume says one
    /// folder however the entries spelt it, whichever way the two spellings sorted.
    #[test]
    fn two_spellings_of_one_folder_a_killed_export_made_are_dealt_with_and_reported_once() -> Test {
        let sand = Sandbox::new()?;
        let Some((name, other)) = folded_or_skip(&sand)? else {
            return Ok(());
        };
        let container = &sand.folders.container;
        let (mut one, mut two) = (sand.journal().pending(), sand.journal().pending());
        one.list(&[container.join(format!("{name}/one.png"))])?;
        two.list(&[container.join(format!("{other}/two.png"))])?;
        sand.put(&format!("{name}/one.png"), b"half");
        sand.put(&format!("{name}/notes.txt"), b"not the export's");
        one.killed();
        two.killed();

        let engine = sand.start()?;
        let recovery = engine.recovery();
        assert_eq!(recovery.removed, [sand.real(&format!("{name}/one.png"))], "{recovery:?}");
        assert_eq!(recovery.untouched.len(), 1, "one folder spelt two ways was dealt with twice: {recovery:?}");
        if let Some(kept) = recovery.untouched.first() {
            assert_eq!(fs::canonicalize(kept)?, fs::canonicalize(sand.real(&name))?, "the entry left standing does not name the folder: {recovery:?}");
        }
        assert!(!sand.file().exists());
        Ok(())
    }

    /// A folder a running export writes into is left by a start however a killed export's entry
    /// spelt its path: the claim that a running export's file lies in a folder entry's folder is
    /// asked through the volume, not the spelling the older entry carries. The killed export listed
    /// its file and the folder it was to make, and the kill came before it wrote, so the running
    /// export lists with nothing there and keeps its own spelling, which a folder already there would
    /// have had the listing resolve to the folder's own.
    #[test]
    fn a_start_leaves_a_folder_a_running_export_needs_however_a_killed_export_spelt_it() -> Test {
        let sand = Sandbox::new()?;
        let Some((name, other)) = folded_or_skip(&sand)? else {
            return Ok(());
        };
        let container = &sand.folders.container;
        sand.write_journal_with(&[entry(&format!("{name}/one.png"))], &[entry(&name)]);
        let running_file = format!("{other}/two.png");
        let mut running = sand.journal().pending();
        running.list(&[container.join(&running_file)])?;
        sand.put(&running_file, b"half of a newer movie");

        let engine = sand.start()?;
        assert_eq!(
            engine.recovery(),
            &Recovery::default(),
            "a start dealt with the folder a running export writes into, spelt another way by the killed entry: {:?}",
            engine.recovery()
        );
        assert_eq!(fs::read(container.join(&running_file))?, b"half of a newer movie");
        running.remove()?;
        assert!(!container.join(&other).exists(), "the running export's own cancel did not remove its file and the folder it made");
        assert!(!sand.file().exists(), "the journal outlived the running export");
        Ok(())
    }

    /// A file a running export writes is left by a start however a journal set aside spelt it: the
    /// set-aside entry is the running export's file, which it claims as the volume tells files, so
    /// the start neither deletes the file nor keeps the entry.
    #[test]
    fn a_start_leaves_a_running_exports_file_however_a_set_aside_journal_spelt_it() -> Test {
        let sand = Sandbox::new()?;
        let Some((name, other)) = folded_or_skip(&sand)? else {
            return Ok(());
        };
        fs::write(sand.shelf(), json!({ OUTPUTS: [entry(&name)] }).to_string())?;
        let file = sand.folders.container.join(&other);
        let mut running = sand.journal().pending();
        running.list(std::slice::from_ref(&file))?;
        sand.put(&other, b"half of a newer movie");

        let engine = sand.start()?;
        let recovery = engine.recovery();
        assert!(recovery.removed.is_empty() && recovery.untouched.is_empty(), "a start dealt with a running export's file: {recovery:?}");
        assert_eq!(fs::read(&file)?, b"half of a newer movie", "a start deleted a running export's file for a set-aside entry of its other spelling");
        assert!(shelved(&sand)?.is_empty(), "the set-aside journal outlived the start that dealt with it");
        running.clear()?;
        assert_eq!(fs::read(&file)?, b"half of a newer movie");
        assert!(!sand.file().exists(), "the journal outlived the running export");
        Ok(())
    }

    /// A journal set aside lists a file that an export ended at while it waited — and the record
    /// that the export ended there spells the file another way. The volume says one file, so the
    /// set-aside entry yields to the record exactly as it would to a record spelt its own way, and
    /// the finished file the export left stands.
    #[test]
    fn a_set_aside_entry_of_a_file_taken_under_another_spelling_yields_too() -> Test {
        let sand = Sandbox::new()?;
        let Some((name, taken_as)) = folded_or_skip(&sand)? else {
            return Ok(());
        };
        sand.put(&name, b"the finished movie");
        fs::write(sand.shelf(), json!({ OUTPUTS: [entry(&name)], TAKEN: [{ PATH: taken_as }] }).to_string())?;

        let engine = sand.start()?;
        let recovery = engine.recovery();
        assert!(
            recovery.removed.is_empty() && recovery.untouched.is_empty(),
            "a set-aside entry of a file taken under another spelling was dealt with anyway: {recovery:?}"
        );
        assert!(recovery.journal.iter().any(|line| line.contains("yield")), "the start did not say the entry yielded: {recovery:?}");
        assert_eq!(
            fs::read(sand.folders.container.join(&name))?,
            b"the finished movie",
            "the file an export ended at was deleted by a set-aside entry of its other spelling"
        );
        assert!(!sand.file().exists(), "the journal outlived the entries that yielded: {:?}", engine.recovery());
        Ok(())
    }

    /// Where the volume keeps two spellings apart they are two files, and two exports have them:
    /// both listings run — no refusal — and every end removes its own file alone, a restart included.
    /// A volume that folds every spelling has nothing to tell apart here and says itself skipped;
    /// its proof is the tests above.
    #[test]
    fn two_spellings_a_volume_keeps_apart_are_two_files_in_the_journal_too() -> Test {
        let sand = Sandbox::new()?;
        let (one_name, other_name) = match one_spelling_kept_apart(&sand) {
            Some(pair) => pair,
            None => {
                skipped("this volume folds every spelling of a name together")?;
                return Ok(());
            }
        };
        let (mine, theirs) = (sand.folders.container.join(&one_name), sand.folders.container.join(&other_name));
        sand.put(&one_name, b"the one movie");
        sand.put(&other_name, b"the other movie");
        assert_ne!(fs::canonicalize(&mine)?, fs::canonicalize(&theirs)?, "the volume folded the spellings the read says it keeps apart");
        let (mut one, mut two) = (sand.journal().pending(), sand.journal().pending());
        one.list(std::slice::from_ref(&mine))?;
        two.list(std::slice::from_ref(&theirs))?;
        sand.put(&one_name, b"the newer movie");
        sand.put(&other_name, b"the newer other movie");
        one.remove()?;
        assert!(!mine.exists(), "a cancel did not remove its own file");
        assert_eq!(fs::read(&theirs)?, b"the newer other movie", "a cancel removed the other export's file");
        let engine = sand.start()?;
        assert_eq!(engine.recovery(), &Recovery::default(), "a start dealt with a running export's file: {:?}", engine.recovery());
        assert_eq!(fs::read(&theirs)?, b"the newer other movie", "a start removed the running export's file");
        two.remove()?;
        assert!(!theirs.exists(), "a cancel did not remove its own file after a start");
        assert!(!sand.file().exists(), "the journal outlived both exports");
        Ok(())
    }

    /// The volume is asked in the journal's folder and the asking leaves nothing there, and what an
    /// ask a kill stopped midway put up there goes at the next start, as a killed write's file does.
    #[test]
    fn asking_the_volume_leaves_nothing_in_the_journals_folder() -> Test {
        let sand = Sandbox::new()?;
        assert_eq!(VolumeRules::ask(&sand.folders.config), volume_rules(&sand), "asking again answered other than this volume's rules");
        let names: Vec<std::ffi::OsString> = fs::read_dir(&sand.folders.config)?.map(|entry| entry.map(|e| e.file_name())).collect::<io::Result<_>>()?;
        assert!(names.is_empty(), "the asking left {names:?} in the journal's folder");
        let left = sand.folders.config.join(probe_name());
        fs::write(&left, b"")?;
        sand.start()?;
        assert!(!left.exists(), "a start left what an ask stopped midway put up");
        Ok(())
    }

    /// A folder the volume cannot be asked in, one this user may only read, is read as a volume that
    /// folds both, the reading that loses no work.
    #[cfg(unix)]
    #[test]
    fn a_volume_that_cannot_be_asked_is_read_as_one_that_folds_both() -> Test {
        let sand = Sandbox::new()?;
        if !permissions_hold(&sand)? {
            return Ok(());
        }
        set_mode(&sand.folders.cache, 0o500)?;
        let unasked = VolumeRules::ask(&sand.folders.cache);
        set_mode(&sand.folders.cache, 0o700)?;
        assert_eq!(unasked, VolumeRules::default(), "a folder that takes no probe was read as a volume that keeps names apart");
        Ok(())
    }

    /// The rules read from a volume fold the names on that volume alone, which its number tells:
    /// the names below a container on another volume, or one that cannot be looked at, fold by the
    /// reading that loses no work however the volume read keeps names apart, and the names on the
    /// volume read fold by what it answered.
    #[cfg(unix)]
    #[test]
    fn the_rules_read_from_a_volume_fold_the_names_on_that_volume_alone() -> Test {
        use std::os::unix::fs::MetadataExt;
        let sand = Sandbox::new()?;
        let root = sand.journal().root;
        let device = fs::metadata(&root)?.dev();
        let keeps_apart = Some(VolumeRules { case_sensitive: true, form_sensitive: true });
        let one = |paths: Paths| one_file(&paths.id("Card.MP4"), &paths.id("CARD.MP4"));
        assert!(one(Paths::with(&root, keeps_apart.map(|rules| (device ^ 1, rules)))), "another volume's rules folded the container's names");
        assert!(
            one(Paths::with(&root.join("gone"), keeps_apart.map(|rules| (NO_FOLDER.0, rules)))),
            "the rules read folded the names below a container that could not be looked at"
        );
        assert!(!one(Paths::with(&root, keeps_apart.map(|rules| (device, rules)))), "the rules read did not fold the names of the volume they were read from");
        Ok(())
    }

    /// A path is told as the volume reaches it: a link that stands for a folder of the path is the
    /// folder it reaches, so a file in that folder is one file however the path reaches it, there or
    /// not yet; while a link at the path's own name is the link, never what it points at, as a start
    /// deals with a link there.
    #[cfg(unix)]
    #[test]
    fn a_path_through_a_linked_folder_is_told_as_the_folder_the_link_reaches() -> Test {
        let sand = Sandbox::new()?;
        let container = &sand.folders.container;
        fs::create_dir(container.join("real"))?;
        std::os::unix::fs::symlink(container.join("real"), container.join("linked"))?;
        sand.put("real/finished.mp4", b"finished");
        std::os::unix::fs::symlink(container.join("real/finished.mp4"), container.join("pointer.mp4"))?;
        let paths = sand.journal().paths();
        assert!(one_file(&paths.id("linked/new.mp4"), &paths.id("real/new.mp4")), "a file not there yet was told by the link its folder was reached through");
        assert!(one_file(&paths.id("linked/finished.mp4"), &paths.id("real/finished.mp4")), "a file there was told by the link its folder was reached through");
        assert!(!one_file(&paths.id("pointer.mp4"), &paths.id("real/finished.mp4")), "a link at a path's own name was told as what it points at");
        Ok(())
    }

    /// A writer puts a file up between one operation's look at a path in one folder and its look at
    /// the same path through another spelling of that folder: one file still, because the identity
    /// told to the second look — the file's numbers with the folder and folded name beside them —
    /// names one file with the dwelling the first look was told, whichever look came before the
    /// putting up. The Paths of one operation is that operation: its two tells are the two looks,
    /// and the write is what the writer does between them.
    #[test]
    fn a_file_put_up_between_one_operations_two_looks_is_one_file_through_a_folder_spelt_another_way() -> Test {
        let sand = Sandbox::new()?;
        if volume_rules(&sand).case_sensitive {
            skipped("this volume keeps folder names apart by case")?;
            return Ok(());
        }
        let container = &sand.folders.container;
        fs::create_dir(container.join("Movie"))?;
        let paths = sand.journal().paths();
        let before = paths.id("Movie/late.png");
        sand.put("MOVIE/late.png", b"half of the movie");
        assert!(one_file(&paths.id("MOVIE/late.png"), &before), "a file put up between one operation's two looks, its folder spelt apart, was told two files");
        Ok(())
    }

    /// The same between the looks of one operation as they reach the file one way before it is there
    /// and another after: the folder reached through a link and the folder itself are one folder, so
    /// the dwelling is one dwelling and the two tells one file, on a volume that keeps every
    /// spelling of a name apart as much as on one that folds them.
    #[cfg(unix)]
    #[test]
    fn a_file_put_up_between_one_operations_two_looks_is_one_file_reached_through_a_link() -> Test {
        let sand = Sandbox::new()?;
        sand.linked("real", "link")?;
        let paths = sand.journal().paths();
        let before = paths.id("link/movie.mp4");
        sand.put("real/movie.mp4", b"half of the movie");
        assert!(one_file(&paths.id("real/movie.mp4"), &before), "a file reached through a link, put up between one operation's two looks, was told two files");
        Ok(())
    }

    /// One file reached under two names, each in another folder, is one file while both names are
    /// there: the volume's numbers for it are one, and they name one file across dwellings that
    /// differ. A rule that told one file by where its name lies alone would tell the two names two
    /// files, run a second export beside the first, and leave one export's cancel to delete the
    /// other's file.
    #[test]
    fn a_file_under_two_names_in_two_folders_is_one_file_by_its_numbers() -> Test {
        let sand = Sandbox::new()?;
        if named_twice(&sand, "first/movie.mp4", "second/other.mp4")?.is_none() {
            return Ok(());
        }
        let paths = sand.journal().paths();
        assert!(
            one_file(&paths.id("first/movie.mp4"), &paths.id("second/other.mp4")),
            "one file under two names was told two files, though its numbers were one"
        );
        Ok(())
    }

    /// Places one file under two names in two folders, `name` and a hard link to it at `other`; `None` where the
    /// platform gives an app no hard link, once the test has said that it is skipped ([`skipped_if_refused`]).
    fn named_twice(sand: &Sandbox, name: &str, other: &str) -> io::Result<Option<()>> {
        let (first, second) = (sand.put(name, b"the movie"), sand.folders.container.join(other));
        fs::create_dir_all(second.parent().unwrap())?;
        skipped_if_refused(fs::hard_link(first, second))
    }

    /// One movie [`named_twice`], `first/movie.mp4` and `second/other.mp4`, and a running export listing it
    /// under the second name. Both tests beside it start from this one file named two ways.
    #[cfg(unix)]
    fn movie_under_two_names(sand: &Sandbox) -> std::result::Result<Option<Pending>, Box<dyn std::error::Error>> {
        if named_twice(sand, "first/movie.mp4", "second/other.mp4")?.is_none() {
            return Ok(None);
        }
        let mut holder = sand.journal().pending();
        holder.list(std::slice::from_ref(&sand.folders.container.join("second/other.mp4")))?;
        Ok(Some(holder))
    }

    /// The refusal, with a running export's file reached by another name in another folder: its
    /// numbers are told under both names, so the listing gathers the running entry whatever name
    /// an export reached the file by, and no second export of it gets in under another name. The
    /// refused listing enters nothing of its own.
    #[cfg(unix)]
    #[test]
    fn a_second_export_of_a_running_exports_file_is_refused_under_another_name_of_it() -> Test {
        let sand = Sandbox::new()?;
        let Some(holder) = movie_under_two_names(&sand)? else { return Ok(()) };
        let mut second = sand.journal().pending();
        assert_eq!(
            second.list(std::slice::from_ref(&sand.folders.container.join("first/movie.mp4"))),
            Err(sand.held_by_another("first/movie.mp4")),
            "a second export listed, under its other name, the file a running export holds"
        );
        let written = fs::read_to_string(sand.file())?;
        assert!(written.contains("second/other.mp4") && !written.contains("first/movie.mp4"), "the refused listing entered the journal: {written}");
        holder.clear()?;
        Ok(())
    }

    /// One file lies under two names in two folders; a running export lists it by one, and then
    /// another file is put at the other name in its place. The two names now tell two files, and
    /// a second export may list the replaced one: a comparison asks what the two tellings share
    /// now, and binds nothing through an older telling that matches neither — so two files are two
    /// exports, and neither listing reaches across to the other's file.
    #[cfg(unix)]
    #[test]
    fn the_file_put_in_the_place_of_a_running_exports_other_name_is_another_file() -> Test {
        let sand = Sandbox::new()?;
        let container = &sand.folders.container;
        let Some(holder) = movie_under_two_names(&sand)? else { return Ok(()) };
        fs::remove_file(container.join("first/movie.mp4"))?;
        let replaced = sand.put("first/movie.mp4", b"a movie that took its place");
        let mut second = sand.journal().pending();
        second.list(std::slice::from_ref(&container.join("first/movie.mp4")))?;
        assert_eq!(fs::read(&replaced)?, b"a movie that took its place", "the export of the replaced name lost the file there");
        assert_eq!(fs::read(container.join("second/other.mp4"))?, b"the movie", "a listing of one file reached across to the file of another");
        second.clear()?;
        holder.clear()?;
        assert!(!sand.file().exists(), "an export's end cleared more than it listed");
        Ok(())
    }

    /// Two files of one name under two folders are two files: the name folds to one, but each lies
    /// in another folder and carries its own numbers, so no comparison may take one for the other —
    /// neither a refusal of a second export of the one a running export holds, nor a claim,
    /// take-over or yielding across the two.
    #[test]
    fn two_files_of_one_name_under_two_folders_are_two_files() -> Test {
        let sand = Sandbox::new()?;
        sand.put("first/movie.mp4", b"the movie");
        sand.put("second/movie.mp4", b"the other movie");
        let paths = sand.journal().paths();
        assert!(!one_file(&paths.id("first/movie.mp4"), &paths.id("second/movie.mp4")), "two files of one name under two folders were told one file");
        Ok(())
    }

    /// A path is told once for an operation, however many of its rules ask: the file put at it in
    /// place of the one first told is the one that path stands for until the operation ends, so a
    /// path's two askings never tell two files.
    #[test]
    fn a_path_is_told_once_for_an_operation() -> Test {
        let sand = Sandbox::new()?;
        let path = sand.put("out/card.mp4", b"the first movie");
        let paths = sand.journal().paths();
        let first = paths.id("out/card.mp4");
        // It keeps its number where it goes, so the movie put in its place cannot be given it.
        fs::rename(&path, sand.real("out/kept.mp4"))?;
        sand.put("out/card.mp4", b"another movie in its place");
        assert_eq!(paths.id("out/card.mp4").numbers, first.numbers, "one path was asked of the disk twice in one operation");
        assert_ne!(sand.journal().paths().id("out/card.mp4").numbers, first.numbers, "the next operation did not ask for itself");
        Ok(())
    }

    /// The files of a running export of a sequence, below `folder`: `frames` frames and `late.png`,
    /// each listed by the export numbered 1 and none written yet.
    fn running_sequence(folder: &str, frames: usize) -> Vec<Entry> {
        (0..frames)
            .map(|frame| format!("{folder}/f_{frame:05}.png"))
            .chain(iter::once(format!("{folder}/late.png")))
            .map(|path| Entry { path, kind: Kind::File(None), export: Some(1), left: None })
            .collect()
    }

    /// Three tellings of the kind the journal's comparisons meet, built on the disk: A, a file by its
    /// path; B, another file put at that path in its place, told through another way to its folder;
    /// C, the first file by a second name in another folder. A is one file with B, by where they lie,
    /// and with C, by its numbers, while B and C are two, so no order can keep the three. Every way the
    /// journal gathers tellings — what entries claim, the take-over of held entries, the files a record
    /// yields to, and the gathering the refusal and the folders' one-of-each use — finds each telling it
    /// is one file with, among many others and in whatever order they came, and none of the rest.
    #[cfg(unix)]
    #[test]
    fn every_gathering_finds_each_telling_it_is_one_file_with_among_many_in_any_order() -> Test {
        let sand = Sandbox::new()?;
        if named_twice(&sand, "a/x.png", "b/q.png")?.is_none() {
            return Ok(());
        }
        sand.linked("a", "alias")?;
        let paths = sand.journal().paths();
        let (a, c) = (paths.id("a/x.png"), paths.id("b/q.png"));
        fs::remove_file(sand.folders.container.join("a/x.png"))?;
        sand.put("a/x.png", b"another file in its place");
        let b = paths.id("alias/x.png");
        assert!(a.numbers.is_some() && b.numbers.is_some() && a.numbers != b.numbers && a.numbers == c.numbers, "{a:?} {b:?} {c:?}");
        assert!(one_file(&a, &b) && one_file(&b, &a) && one_file(&a, &c) && one_file(&c, &a), "{a:?} {b:?} {c:?}");
        assert!(!one_file(&b, &c) && !one_file(&c, &b), "{b:?} {c:?}");
        // Many others, in both folders, around them in every order a gathering may meet them.
        let others: Vec<PathId> = running_sequence("a", 32).iter().chain(&running_sequence("b", 32)).map(|entry| paths.id(&entry.path)).collect();
        let named = [("A", &a), ("B", &b), ("C", &c)];
        for gathered in [vec![0], vec![1], vec![2], vec![1, 2], vec![2, 1], vec![0, 1, 2], vec![2, 1, 0]] {
            for others_first in [true, false] {
                let mut tellings = Tellings::default();
                let mut add = |id: &PathId| tellings.add(id, (), |_, _| {});
                if others_first {
                    others.iter().for_each(&mut add);
                }
                gathered.iter().filter_map(|&at| named.get(at)).for_each(|(_, id)| add(id));
                if !others_first {
                    others.iter().for_each(&mut add);
                }
                for (probe, id) in named {
                    let due = gathered.iter().filter_map(|&at| named.get(at)).any(|(_, held)| one_file(held, id));
                    assert_eq!(tellings.holds(id), due, "{probe} among {gathered:?}, the others {}", if others_first { "first" } else { "last" });
                }
            }
        }
        // The journal's own gatherings, over the paths the tellings were told by.
        let entry = |path: &str| Entry { path: path.to_string(), kind: Kind::File(None), export: None, left: None };
        let mut running = running_sequence("b", 32);
        running.push(entry("b/q.png"));
        let claims = Claims::of(&paths, &running);
        assert!(claims.by(&paths, &entry("a/x.png")) && !claims.by(&paths, &entry("alias/x.png")), "what entries claim");
        let taken = Taken { files: ["b/q.png".to_string()].into(), every: false };
        let yields = taken.yields(&paths);
        assert!(yields("a/x.png") && !yields("alias/x.png"), "the files a record yields to");
        let held =
            vec![entry("b/f_00000.png"), Entry { kind: Kind::File(Some(Stamp { bytes: 3, modified: Some(1) })), ..entry("b/q.png") }, entry("alias/x.png")];
        let mut listing = vec![entry("a/x.png")];
        let still = taken_over(&held, &mut listing, &paths);
        assert_eq!(listing.first().map(|listed| listed.kind), held.get(1).map(|older| older.kind), "the oldest held entry of the file listed again");
        assert_eq!(still, vec![entry("b/f_00000.png")], "the held entries the listing took over");
        Ok(())
    }

    /// A start, or a cancel, tells the paths a running export claims before it weighs the stale
    /// entries, and a running export's writer puts a file up between the two: the stale entry of
    /// that file, spelt through another way to its folder, is still the running export's, however
    /// many files that export lists, and the file it is writing is left. Told by one order of whole
    /// tellings, a gathering of more than one claim sorted the late telling past the one it is one
    /// file with, and the start deleted the file being written.
    #[cfg(unix)]
    #[test]
    fn a_file_put_up_while_a_start_tells_its_paths_is_left_to_the_export_writing_it() -> Test {
        for frames in [0, 1, 64] {
            let sand = Sandbox::new()?;
            sand.linked("real", "link")?;
            let running = running_sequence("real", frames);
            let paths = sand.journal().paths();
            // The start's first look: what the running export claims, before its writer has put a frame up.
            assert!(Claims::of(&paths, &running).by(&paths, &running[running.len() - 1]));
            let late = sand.put("real/late.png", b"half of the frame");
            let stale = vec![Entry { path: "link/late.png".to_string(), kind: Kind::File(None), export: None, left: None }];
            let mut recovery = Recovery::default();
            let left = sand.journal().deal_with_all(&paths, stale, &running, &mut recovery, |_| true);
            assert!(left.is_empty() && recovery.removed.is_empty(), "{frames} frames: {recovery:?}");
            assert_eq!(fs::read(&late)?, b"half of the frame", "{frames} frames: the start deleted the file a running export is writing");
        }
        Ok(())
    }

    /// The listing's refusal, with a running export's file put up between its look at the running
    /// export's entries and its look at its own: the second export of that file is refused, spelt
    /// through another way to its folder. Each listing records its files at their landings, their
    /// folders resolved, so the two paths are one spelling and one telling, which the putting up
    /// between the looks cannot split.
    #[cfg(unix)]
    #[test]
    fn a_file_put_up_between_the_listings_two_looks_is_refused_to_a_second_export() -> Test {
        let sand = Sandbox::new()?;
        let container = &sand.folders.container;
        sand.linked("real", "link")?;
        let journal = sand.journal();
        let mut holder = journal.pending();
        let frames: Vec<PathBuf> = running_sequence("real", 64).iter().map(|entry| container.join(&entry.path)).collect();
        holder.list(&frames)?;
        let paths = journal.paths();
        // The listing's look at the running export's entries, which its writer has not reached yet.
        for listed in &holder.listed {
            paths.id(&listed.path);
        }
        sand.put("real/late.png", b"half of the frame");
        let mut second = journal.pending();
        let refused = {
            let mut known = lock(&KNOWN);
            let state = journal.hold(&mut known)?;
            second.list_held(state, &paths, &[container.join("link/late.png")])
        };
        assert_eq!(refused, Err(sand.held_by_another("real/late.png")));
        holder.clear()?;
        Ok(())
    }

    /// A file under a folder that one look found nowhere, and the writer made before the next look,
    /// is one file for both looks, its folder spelt another way: the first look tells where the name
    /// lies from the container, the folder above it that is there, and the second from the container
    /// and from the folder made since, so the container's telling is the one they share.
    #[test]
    fn a_file_under_a_folder_made_between_one_operations_two_looks_is_one_file() -> Test {
        let sand = Sandbox::new()?;
        if volume_rules(&sand).case_sensitive {
            skipped("this volume keeps folder names apart by case")?;
            return Ok(());
        }
        let paths = sand.journal().paths();
        let before = paths.id("New/late.png");
        sand.put("NEW/late.png", b"half of the movie");
        let after = paths.id("NEW/late.png");
        assert!(before.numbers.is_none() && after.numbers.is_some(), "{before:?} {after:?}");
        assert!(one_file(&before, &after), "a file under a folder made between one operation's two looks was told two files: {before:?} {after:?}");
        Ok(())
    }

    /// A listing whose lock cannot be opened or taken, rather than find another process holding it,
    /// is refused, as one is when another process holds it: with no lock the journal has no owner
    /// across processes, and a start that can lock it later cannot tell this process's live writers
    /// from a killed run's — it would delete what a running writer has half written, clear its
    /// entries, and never learn of the write that lands after. A process the lock will not serve
    /// runs no export. Once the lock can be taken again, the listing lists as any other.
    #[cfg(unix)]
    #[test]
    fn a_listing_that_cannot_lock_the_journal_is_refused_a_live_writer_may_run() -> Test {
        let sand = Sandbox::new()?;
        let lock = sand.folders.config.join(LOCK_FILE);
        fs::create_dir(&lock)?;
        let refused = sand.journal().pending().list(&[sand.folders.container.join("movie.mp4")]);
        let why = refused.expect_err("a listing went ahead while the journal could not be locked").to_string();
        assert!(why.contains("cannot lock") && why.contains("nothing can be listed now"), "{why}");
        assert!(!sand.file().exists(), "a refused listing wrote the journal anyway");
        fs::remove_dir(&lock)?;
        let mut later = sand.journal().pending();
        later.list(&[sand.folders.container.join("movie.mp4")])?;
        later.clear()?;
        assert!(!sand.file().exists());
        Ok(())
    }
}
