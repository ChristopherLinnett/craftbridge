//! Putting an output `cargo xtask` writes in place: each generator's folder (`crate::generate`) and the
//! XCFramework the Swift package links (`crate::xcframework`) go in through this one swap. This is the
//! contract a stopped run leaves, in the order a run meets it.
//!
//! 1. [`Turn::take`] waits for the checkout's turn, under the checkout's one lock, the update's
//!    (`crate::update::lock_of`), so no two runs write one checkout at once, and an update owns it from its
//!    first write until its last stage has answered: a run the update started inherits that lock and takes it
//!    no more, and every other run waits for it ([`Turn::within`]). The run holds it until it drops the turn.
//!    Holding it, and before anything is staged, it puts back what a stopped run left there (below). It
//!    refuses instead while an update stopped in its steps 1 to 4 left its marker (`crate::update`), since the
//!    outputs then stand as that update left them, half regenerated, until `tools/update-put-back.sh` puts them
//!    back.
//! 2. [`Turn::stage`] makes a fresh entry in [`FOLDER`] for one output, and the writer writes the new output
//!    at [`Staged::tree`], a path no other run is given: a process a stopped run left behind, writing where
//!    that run told it to, never writes into a later run's entry or into an output.
//! 3. [`Turn::publish_all`] puts every staged output of a run in place, and [`Turn::publish`] one alone. It gives
//!    every staged file the present as its time where its caller asks ([`Times::Now`]), so no build made from an
//!    old output while the new one was staged reads as newer than the new one. Then, for one output after
//!    another, it moves the old one aside into an entry of its own and the staged tree into its place, and only
//!    once the last new one stands removes the old ones, or names each that will not go (below).
//!    - A publish that fails, since one output cannot go in, changes none: it takes the new ones out of their
//!      places again and moves the old ones back before it ends (a folder made to hold an output where none
//!      stood may stay, empty, which git does not hold). The error names each output that is not back: an old
//!      one that cannot go back stays whole in its entry for the next turn, which puts it back only where nothing
//!      stands at its path (below), and a new one that cannot be taken out stays whole in its place. An old one goes
//!      back over nothing: what another program wrote at its path meanwhile stays and stops it. Only an empty
//!      folder there, which holds nothing to lose, gives way to a folder going back.
//!    - Each move is one rename, so a publish stopped at any moment leaves every output whole, but perhaps some
//!      of them new and some old: the new one in place or the old one, which between its two moves stands in its
//!      entry while the output's own path is empty. The next turn puts that one back and leaves the others as
//!      they stand; the next `cargo xtask generate` that succeeds writes every generated one anew.
//!    - An output that others of the same run are made from goes in ahead of them: [`Turn::publishing`] keeps the
//!      publish open while they are made, and the publish then ends, or is undone, as one, by the rules above.
//!    - The lock keeps out no editor and no git: what one writes in an output while a publish runs is part of the
//!      tree it was written in, and goes with that tree where the publish removes it.
//! 4. [`Turn::write`] replaces a file whole: written in an entry of its own, as a staged output is, and renamed
//!    over the file in one step ([`replaced`]), so the file stands as it was or as written, never cut short.
//!
//! Everything a run keeps lies in [`FOLDER`], inside the checkout and outside Cargo's build folder
//! `rust/target`, which `cargo clean` empties and which may sit on another filesystem. The root `.gitignore`
//! ignores it, so a stopped run leaves nothing git would add and nothing the gate's rules read. Each move is
//! a rename, which holds only within one filesystem: the swap assumes that [`FOLDER`] and every output lie on
//! the checkout's own, as they do unless a folder inside the checkout is mounted from elsewhere. Where one
//! is, the first move across fails (`EXDEV`), naming both paths, before the output has moved.
//!
//! An entry's name says what it is, the `output` file in it names the output it belongs to, as a path from the
//! root, and a `kept` file beside that says its files keep their times ([`Times::Kept`]). Putting back reads only
//! those, every output moved aside first: it goes back to its path when nothing stands there, its files given the
//! present as their time unless they keep their own, and is removed otherwise; one where it cannot be read whether
//! something stands there, at its path or in its entry, or which output its mark names, is kept as it is. A file
//! whose time cannot be set keeps no output from going back. The turn goes through every entry before it fails naming
//! each of these; the next one tries again what was kept, and leaves an output that is back as it stands, whatever
//! time its files have.
//! Then a staged entry, and one a run was removing, is removed. Such an entry holds nothing live, so one that
//! will not go, as one holding a folder that takes no change, never stops a turn or a publish: it is named
//! each time and left for the next turn. Any other name is left as it is and named, and so is the entry of an
//! output moved aside whose mark is missing, no text or no path inside the repository. A `generate --check`
//! repairs nothing: after a stop among the moves it fails on every file that is missing or differs, which the
//! next `generate` writes.

use std::fs::{self, File};
use std::path::{Component, Path, PathBuf};

/// The folder the swap keeps everything in, as a path from the root, which the root `.gitignore` ignores.
pub(crate) const FOLDER: &str = "rust/.xtask-swap";

/// What a turn says before it waits for the lock another run holds, so the wait shows in the run's log.
pub(crate) const WAITING: &str = "another run that writes this checkout, an update or a process it started among them, is still running: waiting for it to end";

/// The file in an entry naming the output it belongs to.
const MARK: &str = "output";

/// The file in the entry of an output moved aside whose files keep their times wherever it goes back.
const KEPT: &str = "kept";

/// What a publish that failed says once every output it had begun to replace is back.
const AS_IT_WAS: &str = "every output stands as it was";

/// What a publish says that failed only in removing the old outputs.
const ALL_NEW: &str = "every new output stands in its place";

/// The folder in an entry holding its tree, under the output's own name, which a tool writing it may
/// need: `xcodebuild` names a framework after its folder.
const TREE: &str = "tree";

/// What an entry is, as the start of its name says it ([`crate::scratch::prefix`]).
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Kind {
    /// A new output being written, never yet in place.
    Staged,
    /// An output moved aside for a new one.
    Previous,
    /// An entry being made or being removed, which no run reads.
    Discarded,
}

impl Kind {
    const ALL: [Kind; 3] = [Kind::Staged, Kind::Previous, Kind::Discarded];

    fn tag(self) -> &'static str {
        match self {
            Kind::Staged => "staged",
            Kind::Previous => "previous",
            Kind::Discarded => "discarded",
        }
    }

    /// The kind a name says, when it is a name [`crate::scratch::name`] gives that kind: its prefix, then
    /// the numbers that make it unique.
    fn of(name: &str) -> Option<Kind> {
        Kind::ALL.into_iter().find(|kind| {
            name.strip_prefix(&crate::scratch::prefix(kind.tag()))
                .is_some_and(|rest| !rest.is_empty() && rest.bytes().all(|byte| byte.is_ascii_digit() || byte == b'-'))
        })
    }
}

/// What a publish does with the times of the files it puts in place, which its caller chooses for what reads
/// them next.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum Times {
    /// Every file takes the present ([`stamped_now`]): an output Cargo builds from, which judges a build fresh
    /// by the times of the sources it read.
    Now,
    /// Every file keeps the time its writer gave it: an output a later run recognises by its files' times, as
    /// the XCFramework's check recognises the copies of its libraries (`crate::xcframework`).
    Kept,
}

/// The checkout's turn to publish, held until it is dropped, and what it says its lines through.
pub(crate) struct Turn<'a> {
    root: PathBuf,
    folder: PathBuf,
    said: &'a dyn Fn(&str) -> Result<(), String>,
    /// The checkout's lock this turn took, none where the run inherited it from the update that holds it.
    _held: Option<File>,
}

/// A new output being written in an entry of its own. Dropped before it is published, its entry goes.
pub(crate) struct Staged {
    entry: PathBuf,
    output: PathBuf,
}

impl Staged {
    /// Where the writer writes the new output. Nothing stands there until it does.
    pub(crate) fn tree(&self) -> PathBuf {
        tree_of(&self.entry, &self.output)
    }
}

impl Drop for Staged {
    /// No run puts a staged entry in place, so one left here, by a removal that fails, goes with the next turn.
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.entry);
    }
}

/// An output a publish has begun to replace.
struct Begun {
    new: Staged,
    /// The entry its old output is kept in, none where nothing stood at its path.
    previous: Option<PathBuf>,
    /// Whether the new output went in.
    went_in: bool,
}

impl<'a> Turn<'a> {
    /// Take the checkout's turn as every writer of the checkout takes it, `cargo xtask generate` and the
    /// XCFramework's build among them: inside the update whose lock this process inherited, which
    /// `crate::update::HELD` names, and else by waiting for that lock ([`Turn::within`]).
    pub(crate) fn take(root: &Path, said: &'a dyn Fn(&str) -> Result<(), String>) -> Result<Self, String> {
        Self::within(root, std::env::var_os(crate::update::HELD).as_deref(), said)
    }

    /// Take the checkout's turn for a run handed `held`, the file of the update's lock it inherited, if any, and
    /// put back what a stopped run left. The turn's lock is the checkout's one lock (`crate::update::lock_of`),
    /// or, in a tree that is no checkout, where no update runs, this swap's folder. A run the update holding it
    /// started takes it no more, which would wait on its own update; every other run waits for it, so no run
    /// writes the checkout while an update owns it. `said` hears each line the turn has to say while it is held:
    /// that it waits for the lock, before it waits, each entry it puts back or leaves, and each it could not
    /// remove; a line it cannot say fails the turn. A running update holds the lock for as long as its marker
    /// stands, so one found once the turn is held is a stopped update's.
    pub(crate) fn within(root: &Path, held: Option<&std::ffi::OsStr>, said: &'a dyn Fn(&str) -> Result<(), String>) -> Result<Self, String> {
        let folder = root.join(FOLDER);
        fs::create_dir_all(&folder).map_err(|error| format!("could not create {}: {error}", folder.display()))?;
        let lock = crate::update::lock_of(root)?.unwrap_or_else(|| folder.clone());
        let taken = if crate::update::inherits(held, &lock) {
            None
        } else {
            if crate::filelock::held(&lock)? {
                said(WAITING)?;
            }
            Some(crate::filelock::hold(&lock)?)
        };
        let turn = Self { _held: taken, root: root.to_path_buf(), folder, said };
        crate::update::refuse_unfinished(root)?;
        turn.put_back()?;
        Ok(turn)
    }

    /// The checkout this turn is held in.
    pub(crate) fn root(&self) -> &Path {
        &self.root
    }

    /// Replace the file `output`, a path from the root, whole with `bytes`: written in an entry of its own, as
    /// a staged output is, and renamed over the file in one step ([`replaced`]). A staged entry a stopped run
    /// left goes with the next turn.
    pub(crate) fn write(&self, output: &Path, bytes: &[u8]) -> Result<(), String> {
        let staged = self.stage(output)?;
        replaced(&staged.tree(), &self.root.join(output), bytes)
    }

    /// A fresh entry for `output`, a path from the root.
    pub(crate) fn stage(&self, output: &Path) -> Result<Staged, String> {
        Ok(Staged { entry: self.entry(Kind::Staged, output)?, output: output.to_path_buf() })
    }

    /// Put `staged`'s tree in place of its output, as [`Turn::publish_all`] puts several.
    pub(crate) fn publish(&self, staged: Staged, times: Times) -> Result<(), String> {
        self.publish_all(vec![staged], times)
    }

    /// Put the tree of each of `staged` in place of its output, its files' times as `times` says: every one of
    /// them or, where one cannot go in, none, as the module's contract says.
    pub(crate) fn publish_all(&self, staged: Vec<Staged>, times: Times) -> Result<(), String> {
        self.publishing(times).end(staged)
    }

    /// A publish that has put nothing in place yet, for a run that makes some outputs from others it has put in.
    pub(crate) fn publishing(&self, times: Times) -> Publish<'_, 'a> {
        Publish { turn: self, times, begun: Vec::new() }
    }

    /// Put the output of `begun` back as it was. A new one that went in goes back to its staged entry, which goes as
    /// it is dropped, and an old one from its entry ([`Self::restored`]).
    fn back(&self, begun: &Begun) -> Result<(), String> {
        let at = self.root.join(&begun.new.output);
        if begun.went_in {
            let out = stands(&at).and_then(|there| if there { moved(&at, &begun.new.tree()) } else { Ok(()) });
            out.map_err(|stuck| format!("the new {} could not be taken out again: {stuck}", begun.new.output.display()))?;
        }
        let Some(previous) = &begun.previous else { return Ok(()) };
        self.restored(previous, &begun.new.output, begun.went_in)?;
        self.discard(previous)
    }

    /// Put the old `output` back from `entry`. Where a new one may have stood in its place since (`replaced`), its
    /// files take the present as their time, unless they keep their own: a build made from the new one would read
    /// as newer than them. They take it in the entry, so where a run stops before the output is back, the next one
    /// gives it anew. A time that cannot be set there keeps no output from going back: it is asked for again at the
    /// output's own path, and the failure says that the output is back and names each file where it then stands.
    fn restored(&self, entry: &Path, output: &Path, replaced: bool) -> Result<(), String> {
        let (tree, at) = (tree_of(entry, output), self.root.join(output));
        let timed = !replaced || stands(&entry.join(KEPT))? || stamped_now(&tree).is_ok();
        returned(&tree, &at).map_err(|stuck| {
            format!("the old output stays in {} for the next run, which puts it back only where nothing stands at its path: {stuck}", entry.display())
        })?;
        if timed { Ok(()) } else { stamped_now(&at).map_err(|unset| format!("{} is back, but {unset}", output.display())) }
    }

    /// Move whatever stands at `output` into a new entry marked as its previous one, and as one whose files keep
    /// their times where `times` says so.
    fn aside(&self, output: &Path, times: Times) -> Result<Option<PathBuf>, String> {
        let at = self.root.join(output);
        if !stands(&at)? {
            return Ok(None);
        }
        let entry = self.entry(Kind::Previous, output)?;
        if times == Times::Kept {
            fs::write(entry.join(KEPT), "").map_err(|error| format!("could not write {}: {error}", entry.join(KEPT).display()))?;
        }
        moved(&at, &tree_of(&entry, output))?;
        Ok(Some(entry))
    }

    /// A new entry of `kind` for `output`, holding its mark and an empty folder for its tree. It is made
    /// under a name no run reads and renamed to its kind's whole, so no entry is ever seen half made.
    fn entry(&self, kind: Kind, output: &Path) -> Result<PathBuf, String> {
        let mark = output.to_str().filter(|_| from_root(output)).ok_or_else(|| format!("{} is no path inside the repository", output.display()))?;
        let made = crate::scratch::create_in(&self.folder, Kind::Discarded.tag())?;
        fs::create_dir(made.join(TREE)).map_err(|error| format!("could not create {}: {error}", made.join(TREE).display()))?;
        fs::write(made.join(MARK), mark).map_err(|error| format!("could not write {}: {error}", made.join(MARK).display()))?;
        self.renamed(&made, kind)
    }

    /// `entry` renamed to a fresh name of `kind`, in one step.
    fn renamed(&self, entry: &Path, kind: Kind) -> Result<PathBuf, String> {
        let named = self.folder.join(crate::scratch::name(kind.tag()));
        moved(entry, &named)?;
        Ok(named)
    }

    /// Remove `entry`, first renamed so no run reads what is left of it should the removal stop ([`Turn::removed`]).
    fn discard(&self, entry: &Path) -> Result<(), String> {
        let doomed = self.renamed(entry, Kind::Discarded)?;
        self.removed(&doomed)
    }

    /// Remove `entry`, which holds nothing live; one that will not go is named, as the module's contract says.
    fn removed(&self, entry: &Path) -> Result<(), String> {
        fs::remove_dir_all(entry).or_else(|error| (self.said)(&format!("could not remove {}: {error}, left for the next turn", entry.display())))
    }

    /// Put back what a stopped run left, as the module's contract says, whatever stops one entry of it.
    fn put_back(&self) -> Result<(), String> {
        let read = |error: std::io::Error| format!("could not read {}: {error}", self.folder.display());
        let mut entries = fs::read_dir(&self.folder)
            .map_err(read)?
            .map(|entry| entry.map(|entry| (entry.file_name().to_str().and_then(Kind::of), entry.path())))
            .collect::<Result<Vec<_>, _>>()
            .map_err(read)?;
        entries.sort_by_key(|(kind, entry)| (*kind != Some(Kind::Previous), entry.clone()));
        each_done(entries.iter().map(|(kind, entry)| self.settled(*kind, entry)))
    }

    /// Put back, remove or leave the one `entry`, whose name says it is of `kind`, as the module's contract says.
    fn settled(&self, kind: Option<Kind>, entry: &Path) -> Result<(), String> {
        let left = || (self.said)(&format!("left {} as it is: no run of this swap made it", entry.display()));
        match kind {
            Some(Kind::Previous) => {
                let Some(output) = marked(entry)? else { return left() };
                if !stands(&self.root.join(&output))? && stands(&tree_of(entry, &output))? {
                    // Nothing says whether the new output went in before the run stopped.
                    self.restored(entry, &output, true)?;
                    (self.said)(&format!("put back {}, which a stopped run had moved aside", output.display()))?;
                }
                self.discard(entry)
            }
            Some(Kind::Staged | Kind::Discarded) => self.removed(entry),
            None => left(),
        }
    }
}

/// Do each of `steps`, whatever stops another, and name every failure.
fn each_done(steps: impl Iterator<Item = Result<(), String>>) -> Result<(), String> {
    let stuck: Vec<String> = steps.filter_map(Result::err).collect();
    if stuck.is_empty() { Ok(()) } else { Err(stuck.join("; ")) }
}

/// A publish under way ([`Turn::publishing`]), which keeps the old output of each new one it has put in place until
/// it ends: with every new one standing ([`Publish::end`]), or with every old one back ([`Publish::undo`]).
pub(crate) struct Publish<'t, 'a> {
    turn: &'t Turn<'a>,
    times: Times,
    begun: Vec<Begun>,
}

impl Publish<'_, '_> {
    /// Put the tree of each of `staged` in place of its output, its files' times as the publish's caller asked. One
    /// that cannot go in stops it there, and its caller then undoes the publish.
    pub(crate) fn put(&mut self, staged: Vec<Staged>) -> Result<(), String> {
        if self.times == Times::Now {
            staged.iter().try_for_each(|new| stamped_now(&new.tree()))?;
        }
        for new in staged {
            let previous = self.turn.aside(&new.output, self.times)?;
            let put = moved(&new.tree(), &self.turn.root.join(&new.output));
            self.begun.push(Begun { new, previous, went_in: put.is_ok() });
            put?;
        }
        Ok(())
    }

    /// Put `staged` in place too and remove every old output or, where one of `staged` cannot go in, undo the publish.
    pub(crate) fn end(mut self, staged: Vec<Staged>) -> Result<(), String> {
        if let Err(failed) = self.put(staged) {
            return Err(format!("{failed}; {}", self.undo().err().unwrap_or_else(|| AS_IT_WAS.to_string())));
        }
        let mut kept = self.begun.iter().filter_map(|output| output.previous.as_deref());
        kept.try_for_each(|previous| self.turn.discard(previous)).map_err(|left| format!("{left}; {ALL_NEW}"))
    }

    /// Put every output back that can go back, whatever stops another: the error names each that is not back.
    pub(crate) fn undo(self) -> Result<(), String> {
        each_done(self.begun.iter().rev().map(|output| self.turn.back(output)))
    }
}

/// Whether anything stands at `path`, a link included. A path that is not there is no failure, but one
/// whose state cannot be read is: nothing is moved or removed on a guess, so what it would decide stays as
/// it is.
fn stands(path: &Path) -> Result<bool, String> {
    match fs::symlink_metadata(path) {
        Ok(_) => Ok(true),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(false),
        Err(error) => Err(format!("could not read {}: {error}", path.display())),
    }
}

/// Give every file of `tree`, a folder or one file, the present as its time. Cargo judges a build fresh while no
/// source it read is newer than it, and a staged file keeps the time it was written at, so a build made from the
/// files `tree` replaces while it was staged would read as newer than the new files, and Cargo would go on using
/// it once they are in place. A tree the writer never wrote holds nothing to stamp, and its move then fails in its
/// own words. A link, `tree` itself or one inside it, leads to what is no part of the output, which keeps its time.
/// A file whose time cannot be set keeps no other from taking its own, and each is named.
fn stamped_now(tree: &Path) -> Result<(), String> {
    if !stands(tree)? {
        return Ok(());
    }
    let now = std::time::SystemTime::now();
    let folder = tree.is_dir() && !tree.is_symlink();
    let files = if folder { crate::bindings::files_under(tree)?.iter().map(|file| tree.join(file)).collect() } else { vec![tree.to_path_buf()] };
    let set = |path: &PathBuf| {
        File::open(path).and_then(|opened| opened.set_modified(now)).map_err(|error| format!("could not set the time of {}: {error}", path.display()))
    };
    each_done(files.iter().filter(|file| !file.is_symlink()).map(set))
}

/// Leave `output` as a publish stopped between its two moves leaves it: whole in an entry of its own, its path
/// empty, for the next turn to put back.
#[cfg(test)]
pub(crate) fn left_aside(turn: &Turn, output: &Path) {
    turn.aside(output, Times::Now).unwrap();
}

/// Whether `path` names a place inside the repository: a path from the root that never climbs out of it.
fn from_root(path: &Path) -> bool {
    path.file_name().is_some() && path.components().all(|part| matches!(part, Component::Normal(_)))
}

/// The output `entry`'s mark names, when it names one inside the repository. An entry with no mark, or one
/// that is no text or no path inside the repository, is none the swap made; a mark that is there but cannot
/// be read fails, so an old output is never left aside on a guess.
fn marked(entry: &Path) -> Result<Option<PathBuf>, String> {
    let mark = entry.join(MARK);
    match fs::read_to_string(&mark) {
        Ok(text) => Ok(Some(PathBuf::from(text)).filter(|output| from_root(output))),
        Err(error) if matches!(error.kind(), std::io::ErrorKind::NotFound | std::io::ErrorKind::InvalidData | std::io::ErrorKind::IsADirectory) => Ok(None),
        Err(error) => Err(format!("could not read {}: {error}", mark.display())),
    }
}

/// Where `entry` holds the tree of `output`.
fn tree_of(entry: &Path, output: &Path) -> PathBuf {
    entry.join(TREE).join(output.file_name().unwrap_or(output.as_os_str()))
}

/// Write `bytes` whole at `beside`, a path on `path`'s filesystem that no other run writes, then rename it over
/// `path` in one step: the one way a file is replaced, so `path` holds what it held or `bytes`, never a file cut
/// short, and a reader that opened it before reads the old file whole.
pub(crate) fn replaced(beside: &Path, path: &Path, bytes: &[u8]) -> Result<(), String> {
    fs::write(beside, bytes).map_err(|error| format!("could not write {}: {error}", beside.display()))?;
    moved(beside, path)
}

/// Rename `from` to `to`, making `to`'s folder when it is missing: one step, so `to` then holds all of
/// `from` and `from` is gone, or nothing changed.
fn moved(from: &Path, to: &Path) -> Result<(), String> {
    placed(from, to, |from, to| fs::rename(from, to))
}

/// Put an old output back from its entry, which its caller removes next, over nothing: an editor may have written at
/// `to` since it was last seen empty, and what it wrote stays. A rename puts a folder over nothing but an empty
/// folder, which holds nothing to lose. It puts a file or a link over another without a word, so one of those is
/// given `to` as a second name instead, which fails where anything stands.
fn returned(from: &Path, to: &Path) -> Result<(), String> {
    if fs::symlink_metadata(from).is_ok_and(|old| old.is_dir()) { moved(from, to) } else { placed(from, to, |from, to| fs::hard_link(from, to)) }
}

/// Have `place` put `from` at `to`, whose folder is made when it is missing.
fn placed(from: &Path, to: &Path, place: impl FnOnce(&Path, &Path) -> std::io::Result<()>) -> Result<(), String> {
    if let Some(parent) = to.parent() {
        fs::create_dir_all(parent).map_err(|error| format!("could not create {}: {error}", parent.display()))?;
    }
    place(from, to).map_err(|error| format!("could not move {} to {}: {error}", from.display(), to.display()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::scratch::{Scratch, Withheld};
    use std::sync::{Mutex, mpsc};
    use std::time::Duration;

    /// The output every test publishes, a generated folder as a generator's is.
    const OUTPUT: &str = "gen/generated";

    /// A root whose output holds the old files, one of them in a folder of its own.
    fn with_old_output(tag: &str) -> Scratch {
        let root = Scratch::new(tag);
        root.write("gen/generated/a.txt", "old a\n");
        root.write("gen/generated/nested/b.txt", "old b\n");
        root
    }

    /// Every file under `root`'s output, by path and text; nothing for an output that is not there.
    fn output_files(root: &Path) -> Vec<(String, String)> {
        let output = root.join(OUTPUT);
        let files = crate::bindings::files_under(&output).unwrap_or_default();
        files.iter().map(|file| (file.to_string_lossy().into_owned(), fs::read_to_string(output.join(file)).unwrap())).collect()
    }

    fn old_files() -> Vec<(String, String)> {
        vec![("a.txt".to_string(), "old a\n".to_string()), ("nested/b.txt".to_string(), "old b\n".to_string())]
    }

    fn new_files() -> Vec<(String, String)> {
        vec![("c.txt".to_string(), "new c\n".to_string())]
    }

    /// The names left in the swap's folder.
    fn entries(root: &Path) -> Vec<String> {
        let mut names: Vec<String> = fs::read_dir(root.join(FOLDER)).unwrap().map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned()).collect();
        names.sort();
        names
    }

    /// A turn, or why it could not be taken, and every line it said as it was taken but that it waits: a child
    /// another test starts in the instant a turn is let go holds a copy of its lock until the child's own program
    /// replaces this one, so a later turn may truly find it held for that instant.
    fn asked_turn(root: &Path) -> (Result<Turn<'static>, String>, Vec<String>) {
        // Leaked, as the turn the test goes on with says its later lines through it too.
        let lines: &'static Mutex<Vec<String>> = Box::leak(Box::default());
        let said: &'static dyn Fn(&str) -> Result<(), String> = Box::leak(Box::new(move |line: &str| {
            lines.lock().unwrap().push(line.to_string());
            Ok(())
        }));
        let turn = Turn::take(root, said);
        let taken = std::mem::take(&mut *lines.lock().unwrap());
        (turn, taken.into_iter().filter(|line| line != WAITING).collect())
    }

    /// A turn that is taken, and what [`asked_turn`] heard it say.
    fn turn_saying(root: &Path) -> (Turn<'static>, Vec<String>) {
        let (turn, lines) = asked_turn(root);
        (turn.unwrap(), lines)
    }

    /// The new output, written where the writer is told to write it.
    fn staged_new(turn: &Turn) -> Staged {
        let staged = turn.stage(Path::new(OUTPUT)).unwrap();
        fs::create_dir_all(staged.tree()).unwrap();
        fs::write(staged.tree().join("c.txt"), "new c\n").unwrap();
        staged
    }

    /// Everything a run keeps lies in the one folder, each entry marked with the output it belongs to, and
    /// none of it is anything git would add under this repository's own ignore rules, which is the tree the
    /// rules read (AGENTS.md §10); two runs are never told to write at one path, and neither path lies in
    /// the output; and a run that publishes leaves no entry behind.
    #[test]
    fn everything_a_run_keeps_lies_in_the_one_folder_git_ignores_marked_with_its_output() {
        let root = with_old_output("swap-folder");
        crate::git::output(&root.0, &["init", "-q"]).unwrap();
        root.write(".gitignore", fs::read(crate::repo_root().join(".gitignore")).unwrap());
        let (turn, _) = turn_saying(&root.0);
        let (first, second) = (staged_new(&turn), turn.stage(Path::new(OUTPUT)).unwrap());
        assert_eq!(
            crate::git::tracked_or_addable(&root.0).unwrap(),
            [".gitignore", "gen/generated/a.txt", "gen/generated/nested/b.txt"],
            "git would add what a run keeps"
        );
        for staged in [&first, &second] {
            let entry = staged.tree().parent().and_then(Path::parent).unwrap().to_path_buf();
            assert_eq!(entry.parent(), Some(root.0.join(FOLDER).as_path()), "{}", staged.tree().display());
            assert_eq!(fs::read_to_string(entry.join(MARK)).unwrap(), OUTPUT);
            assert_eq!(entry.file_name().and_then(|name| name.to_str()).and_then(Kind::of), Some(Kind::Staged));
            assert!(!staged.tree().starts_with(root.0.join(OUTPUT)));
        }
        assert_ne!(first.tree(), second.tree(), "two runs told to write at one path");
        drop(second);
        turn.publish(first, Times::Now).unwrap();
        assert_eq!(output_files(&root.0), new_files());
        assert_eq!(entries(&root.0), Vec::<String>::new());
    }

    /// A published file is newer than any build made while its tree was staged, where its caller asks for the
    /// present: every file, at any depth, goes in with the time of the publish, however long before it was
    /// written, so Cargo builds again from it rather than reuse a build made from the file it replaced. Where
    /// its caller keeps the times, every file goes in with the time it was written with.
    #[test]
    fn a_published_file_is_newer_than_a_build_made_while_it_was_staged() {
        for times in [Times::Now, Times::Kept] {
            let root = with_old_output("swap-stamped");
            let (turn, _) = turn_saying(&root.0);
            let staged = staged_new(&turn);
            fs::create_dir(staged.tree().join("nested")).unwrap();
            fs::write(staged.tree().join("nested/d.txt"), "new d\n").unwrap();
            for file in crate::bindings::files_under(&staged.tree()).unwrap() {
                File::open(staged.tree().join(file)).unwrap().set_modified(std::time::SystemTime::UNIX_EPOCH).unwrap();
            }
            let built = std::time::SystemTime::now();
            turn.publish(staged, times).unwrap();
            let output = root.0.join(OUTPUT);
            for file in crate::bindings::files_under(&output).unwrap() {
                let published = fs::metadata(output.join(&file)).unwrap().modified().unwrap();
                match times {
                    Times::Now => {
                        assert!(published >= built, "{} went in with the time it was staged at, {published:?}, before the build at {built:?}", file.display())
                    }
                    Times::Kept => {
                        assert_eq!(published, std::time::SystemTime::UNIX_EPOCH, "{} went in with another time than it was written with", file.display())
                    }
                }
            }
            assert_eq!(output_files(&root.0), [new_files(), vec![("nested/d.txt".to_string(), "new d\n".to_string())]].concat(), "{times:?}");
        }
    }

    /// Where a publish can be stopped: while the new output is written, once its files are stamped, once the
    /// old one is moved aside, and once the new one is in place, where it may be removed before the next turn.
    #[derive(Clone, Copy, Debug)]
    enum Stop {
        Writing,
        Stamped,
        Aside,
        InPlace,
        InPlaceAndGone,
    }

    /// A publish stopped at each of its moments leaves the old output or the new one: the next turn puts an
    /// old one moved aside back where it was, byte for byte, keeps a new one in place, and leaves no entry. What it
    /// puts back is newer than any build made from the new one, or has the times it had where its files keep them.
    /// A stop is a run that ends there: no drop of its own runs, and its lock goes as a process's does.
    #[test]
    fn a_publish_stopped_at_any_moment_leaves_the_old_output_or_the_new_one() {
        let put_back = vec!["put back gen/generated, which a stopped run had moved aside".to_string()];
        for (stop, kept, said) in [
            (Stop::Writing, old_files(), vec![]),
            (Stop::Stamped, old_files(), vec![]),
            (Stop::Aside, old_files(), put_back.clone()),
            (Stop::InPlace, new_files(), vec![]),
            (Stop::InPlaceAndGone, old_files(), put_back),
        ] {
            for times in [Times::Now, Times::Kept] {
                let root = with_old_output("swap-stopped");
                let old = root.0.join(OUTPUT).join("a.txt");
                File::open(&old).unwrap().set_modified(std::time::SystemTime::UNIX_EPOCH).unwrap();
                let (turn, _) = turn_saying(&root.0);
                let staged = staged_new(&turn);
                match stop {
                    Stop::Writing => {}
                    Stop::Stamped => stamped_now(&staged.tree()).unwrap(),
                    Stop::Aside => {
                        turn.aside(Path::new(OUTPUT), times).unwrap();
                        assert_eq!(output_files(&root.0), vec![], "{stop:?}: the output's path is empty between the two moves");
                    }
                    Stop::InPlace | Stop::InPlaceAndGone => {
                        turn.aside(Path::new(OUTPUT), times).unwrap();
                        moved(&staged.tree(), &root.0.join(OUTPUT)).unwrap();
                    }
                }
                if matches!(stop, Stop::InPlaceAndGone) {
                    fs::remove_dir_all(root.0.join(OUTPUT)).unwrap();
                }
                let built = std::time::SystemTime::now();
                std::mem::forget(staged);
                drop(turn);
                let (_next, lines) = turn_saying(&root.0);
                assert_eq!(output_files(&root.0), kept, "{stop:?}, {times:?}");
                assert_eq!(lines, said, "{stop:?}, {times:?}");
                assert_eq!(entries(&root.0), Vec::<String>::new(), "{stop:?}, {times:?}: the next turn leaves no entry");
                if !said.is_empty() {
                    let back = fs::metadata(&old).unwrap().modified().unwrap();
                    match times {
                        Times::Now => assert!(back >= built, "{stop:?}: a build made meanwhile reads as newer than what is back"),
                        Times::Kept => assert_eq!(back, std::time::SystemTime::UNIX_EPOCH, "{stop:?}: what is back lost its time"),
                    }
                }
            }
        }
    }

    /// The next turn reads only what a run of the swap made: a name it never gives, an entry of a previous
    /// output with no mark, and one whose mark is no text or climbs out of the repository are each left as they
    /// are and named, never removed and never put in place, even where the output's path is empty.
    #[test]
    fn a_turn_leaves_every_name_it_did_not_make_as_it_is() {
        let root = Scratch::new("swap-strangers");
        let [unmarked, climbing, no_text] = [(); 3].map(|()| format!("{FOLDER}/{}", crate::scratch::name(Kind::Previous.tag())));
        let mut strangers = vec![format!("{FOLDER}/someone-elses/a.txt")];
        strangers.extend([&unmarked, &climbing, &no_text].map(|entry| format!("{entry}/{TREE}/generated/a.txt")));
        for stranger in &strangers {
            root.write(stranger, "not the swap's\n");
        }
        root.write(&format!("{climbing}/{MARK}"), "../gen/generated");
        root.write(&format!("{no_text}/{MARK}"), [0xff]);
        let (_turn, lines) = turn_saying(&root.0);
        for stranger in &strangers {
            assert_eq!(fs::read_to_string(root.0.join(stranger)).unwrap(), "not the swap's\n", "{stranger}");
        }
        let left: Vec<String> = [format!("{FOLDER}/someone-elses"), unmarked, climbing, no_text]
            .iter()
            .map(|entry| format!("left {} as it is: no run of this swap made it", root.0.join(entry).display()))
            .collect();
        let mut lines = lines;
        lines.sort();
        let mut left = left;
        left.sort();
        assert_eq!(lines, left);
        assert_eq!(output_files(&root.0), vec![], "nothing it did not make was put in place");
    }

    /// A second run waits for the first's turn, and puts back only once it holds it: it says it waits while
    /// the first stands with its new output staged, the staged tree is still there for the first to publish,
    /// and the second goes on only once the first has let go, finding the first's output in place.
    #[test]
    fn a_second_run_waits_for_the_first_s_turn_and_puts_back_only_once_it_holds_it() {
        let root = with_old_output("swap-turns");
        let (first, _) = turn_saying(&root.0);
        let staged = staged_new(&first);
        let (told, hears) = mpsc::channel();
        let waiting = root.0.clone();
        let second = std::thread::spawn(move || {
            let told = Mutex::new(told);
            Turn::take(&waiting, &|line| {
                told.lock().unwrap().send(line.to_string()).unwrap();
                Ok(())
            })
            .map(drop)
        });
        assert_eq!(hears.recv_timeout(Duration::from_secs(60)).as_deref(), Ok(WAITING), "the second run says it waits before it waits");
        first.publish(staged, Times::Now).unwrap();
        drop(first);
        second.join().unwrap().unwrap();
        assert_eq!(output_files(&root.0), new_files());
        assert!(hears.try_recv().is_err(), "the second run found nothing left to put back");
    }

    /// What a run keeps is never in the folder `cargo clean` empties, however that folder is set, so a clean
    /// between a stopped run and the next cannot take the only copy of an output moved aside.
    #[test]
    fn what_a_run_keeps_lies_outside_the_folder_cargo_builds_in() {
        let root = fs::canonicalize(crate::repo_root()).unwrap();
        let built_in = resolved(&crate::meta::target_directory(&root.join("rust")).unwrap());
        assert!(!root.join(FOLDER).starts_with(&built_in), "{FOLDER} lies in {}, which `cargo clean` empties", built_in.display());
    }

    /// `path` with its nearest existing ancestor resolved as the file system names it and the rest joined on,
    /// since the folder Cargo reports need not exist yet (a build sent elsewhere by `--target-dir`, which
    /// `cargo metadata` does not hear of), while a link above it must still compare as where it leads.
    fn resolved(path: &std::path::Path) -> PathBuf {
        let mut missing = Vec::new();
        let mut at = path;
        loop {
            if let Ok(real) = fs::canonicalize(at) {
                return missing.iter().rev().fold(real, |whole, part| whole.join(part));
            }
            match (at.parent(), at.file_name()) {
                (Some(up), Some(name)) => {
                    missing.push(name.to_owned());
                    at = up;
                }
                _ => return path.to_path_buf(),
            }
        }
    }

    /// A folder that does not exist yet is named under its existing ancestor as the file system resolves it.
    #[test]
    fn a_folder_not_yet_made_resolves_through_its_existing_ancestor() {
        let made = Scratch::new("swap-resolved");
        let real = fs::canonicalize(&made.0).unwrap();
        assert_eq!(resolved(&made.0.join("not").join("yet")), real.join("not").join("yet"));
    }

    /// Leave `root` as a run stopped between a publish's two moves does, its new output staged and its old one moved
    /// aside, and answer the entry that holds the old one.
    fn stopped_aside(root: &Scratch) -> PathBuf {
        let (turn, _) = turn_saying(&root.0);
        std::mem::forget(staged_new(&turn));
        turn.aside(Path::new(OUTPUT), Times::Now).unwrap().unwrap()
    }

    /// An old output moved aside is never put back or removed on a guess: where it cannot be read whether
    /// it stands in its entry, or whether anything stands at its path, the next turn fails naming what it
    /// could not read and keeps the entry as it is, and once both can be read the turn after puts it back.
    #[test]
    fn an_old_output_whose_state_cannot_be_read_is_kept_and_put_back_once_it_can() {
        let root = with_old_output("swap-unreadable-previous");
        let previous = stopped_aside(&root);
        for (folder, unreadable) in [(previous.join(TREE), tree_of(&previous, Path::new(OUTPUT))), (root.0.join("gen"), root.0.join(OUTPUT))] {
            let hidden = Withheld::new(folder, 0o600);
            let unread = fs::symlink_metadata(&unreadable).unwrap_err();
            let refused = Turn::take(&root.0, &|_| Ok(())).err();
            drop(hidden);
            assert_eq!(refused, Some(format!("could not read {}: {unread}", unreadable.display())));
            assert_eq!(fs::read_to_string(previous.join(MARK)).unwrap(), OUTPUT, "the entry was kept under its own name");
        }
        let (_next, lines) = turn_saying(&root.0);
        assert_eq!(output_files(&root.0), old_files());
        assert_eq!(lines, ["put back gen/generated, which a stopped run had moved aside"]);
        assert_eq!(entries(&root.0), Vec::<String>::new());
    }

    /// An output whose state cannot be read is never taken for one that is missing: the publish fails
    /// naming it, before anything is moved, and the output stands as it was.
    #[test]
    fn an_output_whose_state_cannot_be_read_is_left_as_it_is() {
        let root = with_old_output("swap-unreadable-output");
        let (turn, _) = turn_saying(&root.0);
        let staged = staged_new(&turn);
        let output = root.0.join(OUTPUT);
        let hidden = Withheld::new(root.0.join("gen"), 0o600);
        let unread = fs::symlink_metadata(&output).unwrap_err();
        let refused = turn.publish(staged, Times::Now);
        drop(hidden);
        assert_eq!(refused, Err(format!("could not read {}: {unread}; {AS_IT_WAS}", output.display())));
        assert_eq!(output_files(&root.0), old_files());
        assert_eq!(entries(&root.0), Vec::<String>::new());
    }

    /// A previous output whose mark is there but cannot be read is never taken for an entry the swap did not
    /// make: the next turn fails naming the mark and keeps the entry, and once the mark can be read the turn
    /// after puts the old output back.
    #[test]
    fn an_old_output_whose_mark_cannot_be_read_is_kept_and_put_back_once_it_can() {
        let root = with_old_output("swap-unreadable-mark");
        let previous = stopped_aside(&root);
        let mark = previous.join(MARK);
        let hidden = Withheld::new(mark.clone(), 0o000);
        let unread = fs::read_to_string(&mark).unwrap_err();
        let refused = Turn::take(&root.0, &|_| Ok(())).err();
        drop(hidden);
        assert_eq!(refused, Some(format!("could not read {}: {unread}", mark.display())));
        assert_eq!(output_files(&root.0), vec![], "the old output was not put back on a guess");
        assert_eq!(fs::read_to_string(&mark).unwrap(), OUTPUT, "the entry was kept under its own name");
        let (_next, lines) = turn_saying(&root.0);
        assert_eq!(output_files(&root.0), old_files());
        assert_eq!(lines, ["put back gen/generated, which a stopped run had moved aside"]);
        assert_eq!(entries(&root.0), Vec::<String>::new());
    }

    /// An entry that holds nothing live and will not go, here a discarded one holding a folder that takes no
    /// change, stops no publish and no turn: the publish that leaves it succeeds and names it, and the next
    /// turn puts back an output a stopped run had moved aside first, names the entry again and goes on, and
    /// its own publish succeeds.
    #[test]
    fn an_entry_that_will_not_go_is_named_and_stops_no_publish_and_no_turn() {
        use std::os::unix::fs::PermissionsExt;
        let root = with_old_output("swap-stuck");
        root.write("gen/generated/stuck/inner.txt", "a folder that takes no change\n");
        root.write("other/generated/x.txt", "other\n");
        fs::set_permissions(root.0.join("gen/generated/stuck"), fs::Permissions::from_mode(0o555)).unwrap();
        let heard = Mutex::new(Vec::new());
        let hear = |line: &str| {
            heard.lock().unwrap().push(line.to_string());
            Ok(())
        };
        let said = || heard.lock().unwrap().drain(..).filter(|line| line != WAITING).collect::<Vec<_>>();
        let turn = Turn::take(&root.0, &hear).unwrap();
        assert_eq!(turn.publish(staged_new(&turn), Times::Now), Ok(()));
        assert_eq!(output_files(&root.0), new_files());
        let stuck = root.0.join(FOLDER).join(entries(&root.0).first().unwrap());
        let named = |line: &String| line.starts_with(&format!("could not remove {}: ", stuck.display())) && line.ends_with(", left for the next turn");
        assert!(matches!(said().as_slice(), [line] if named(line)));
        left_aside(&turn, Path::new("other/generated"));
        drop(turn);
        let next = Turn::take(&root.0, &hear).unwrap();
        assert!(matches!(said().as_slice(), [put, line] if put == "put back other/generated, which a stopped run had moved aside" && named(line)));
        assert_eq!(fs::read_to_string(root.0.join("other/generated/x.txt")).unwrap(), "other\n");
        let staged = next.stage(Path::new(OUTPUT)).unwrap();
        fs::create_dir_all(staged.tree()).unwrap();
        assert_eq!(next.publish(staged, Times::Now), Ok(()));
        assert_eq!(output_files(&root.0), Vec::new(), "the second publish put its own empty output in");
        fs::set_permissions(tree_of(&stuck, Path::new(OUTPUT)).join("stuck"), fs::Permissions::from_mode(0o755)).unwrap();
    }

    /// A file is replaced whole, written in an entry of its own and renamed over it in one step. A run stopped
    /// between the write and the rename leaves the old file whole, and the next turn removes what it wrote; a
    /// rename the file's folder refuses leaves it whole too, naming the move; and once the rename is made, the
    /// path holds the new file while a reader that opened the old one still reads it whole.
    #[test]
    fn an_interrupted_replacement_leaves_the_old_file_whole() {
        use std::io::Read;
        let root = Scratch::new("swap-replace");
        root.write("rust/Cargo.toml", "old\n");
        let file = Path::new("rust/Cargo.toml");
        let (turn, _) = turn_saying(&root.0);
        let staged = turn.stage(file).unwrap();
        fs::write(staged.tree(), "new\n").unwrap();
        std::mem::forget(staged);
        drop(turn);
        assert_eq!(fs::read_to_string(root.0.join(file)).unwrap(), "old\n", "a run stopped before the rename leaves the old file whole");
        let (turn, _) = turn_saying(&root.0);
        assert_eq!(entries(&root.0), Vec::<String>::new(), "the next turn removes what the stopped run wrote");
        let closed = Withheld::new(root.0.join("rust"), 0o500);
        let refused = turn.write(file, b"new\n");
        drop(closed);
        assert!(refused.as_ref().is_err_and(|error| error.starts_with("could not move ")), "{refused:?}");
        assert_eq!(fs::read_to_string(root.0.join(file)).unwrap(), "old\n", "a refused rename leaves the old file whole");
        let mut reader = fs::File::open(root.0.join(file)).unwrap();
        turn.write(file, b"new\n").unwrap();
        let mut read = String::new();
        reader.read_to_string(&mut read).unwrap();
        assert_eq!((read.as_str(), fs::read_to_string(root.0.join(file)).unwrap().as_str()), ("old\n", "new\n"));
        assert_eq!(entries(&root.0), Vec::<String>::new(), "a replacement leaves no entry");
    }

    /// A publish whose new output cannot go in, here because the writer wrote nothing, fails and leaves the
    /// old output where it was, with no entry behind.
    #[test]
    fn a_publish_whose_new_output_cannot_go_in_puts_the_old_one_back() {
        let root = with_old_output("swap-not-in");
        let (turn, _) = turn_saying(&root.0);
        let staged = turn.stage(Path::new(OUTPUT)).unwrap();
        let refused = turn.publish(staged, Times::Now);
        assert!(refused.as_ref().is_err_and(|failed| failed.starts_with("could not move ")), "{refused:?}");
        assert_eq!(output_files(&root.0), old_files());
        assert_eq!(entries(&root.0), Vec::<String>::new());
    }

    /// A publish whose last output cannot go in, once the ones before it have, puts every old output back, byte for
    /// byte, takes out the new one where none stood before, says so, and leaves no entry. An old output that goes
    /// back in place of a new one is newer than a build made from that one, where the publish's caller asks for the
    /// present; every other keeps its times.
    #[test]
    fn a_publish_that_fails_part_way_puts_every_output_back() {
        let long_ago = std::time::SystemTime::UNIX_EPOCH;
        for times in [Times::Now, Times::Kept] {
            let root = with_old_output("swap-part-way");
            root.write("other/generated/x.txt", "other\n");
            let [replaced, unreplaced] = [root.0.join(OUTPUT).join("a.txt"), root.0.join("other/generated/x.txt")];
            for file in [&replaced, &unreplaced] {
                File::open(file).unwrap().set_modified(long_ago).unwrap();
            }
            let (turn, _) = turn_saying(&root.0);
            let added = turn.stage(Path::new("docs/generated")).unwrap();
            fs::create_dir(added.tree()).unwrap();
            let unwritten = turn.stage(Path::new("other/generated")).unwrap();
            let built = std::time::SystemTime::now();
            let failed = turn.publish_all(vec![staged_new(&turn), added, unwritten], times).unwrap_err();
            assert!(failed.starts_with("could not move ") && failed.ends_with(&format!("; {AS_IT_WAS}")), "{failed}");
            assert_eq!(output_files(&root.0), old_files());
            assert_eq!(fs::read_to_string(&unreplaced).unwrap(), "other\n");
            assert!(!root.0.join("docs/generated").exists());
            assert_eq!(entries(&root.0), Vec::<String>::new());
            let [replaced, unreplaced] = [replaced, unreplaced].map(|file| fs::metadata(file).unwrap().modified().unwrap());
            assert!(if times == Times::Now { replaced >= built } else { replaced == long_ago }, "{times:?}: {replaced:?}");
            assert_eq!(unreplaced, long_ago, "{times:?}");
        }
    }

    /// One output that cannot be put back keeps no other from going back, and the failure names it. An old one whose
    /// path takes nothing, its new one gone from there meanwhile, stays whole in the entry the failure names, and the
    /// next turn puts it back; a new one that cannot be taken out stays whole in its place.
    #[test]
    fn an_output_that_cannot_go_back_is_named_and_an_old_one_is_put_back_by_the_next_turn() {
        let root = with_old_output("swap-not-back");
        let (new, back) = ("gen/second/generated", "docs/generated");
        root.write(&format!("{new}/old.txt"), "old\n");
        root.write(&format!("{back}/old.txt"), "old\n");
        let (turn, _) = turn_saying(&root.0);
        let staged = [OUTPUT, new, back].map(|output| turn.stage(Path::new(output)).unwrap());
        let trees = staged.each_ref().map(Staged::tree);
        let begun = staged.map(|new| Begun { previous: turn.aside(&new.output, Times::Now).unwrap(), new, went_in: true });
        let entry = begun[0].previous.clone().unwrap();
        root.write(&format!("{new}/new.txt"), "new\n");
        root.write(&format!("{back}/new.txt"), "new\n");
        let closed = [root.0.join("gen"), root.0.join("gen/second")].map(|folder| Withheld::new(folder, 0o500));
        let failed = Publish { turn: &turn, times: Times::Now, begun: begun.into() }.undo();
        drop(closed);
        let refused = |from: &Path, to: &Path| format!("could not move {} to {}: Permission denied (os error 13)", from.display(), to.display());
        let stays = format!("the new {new} could not be taken out again: {}", refused(&root.0.join(new), &trees[1]));
        let kept = format!(
            "the old output stays in {} for the next run, which puts it back only where nothing stands at its path: {}",
            entry.display(),
            refused(&tree_of(&entry, Path::new(OUTPUT)), &root.0.join(OUTPUT))
        );
        assert_eq!(failed, Err(format!("{stays}; {kept}")));
        assert_eq!(crate::bindings::files_under(&root.0.join(back)).unwrap(), [Path::new("old.txt")]);
        drop(turn);
        let (_next, lines) = turn_saying(&root.0);
        assert_eq!(lines, ["put back gen/generated, which a stopped run had moved aside"]);
        assert_eq!(output_files(&root.0), old_files());
        assert_eq!(crate::bindings::files_under(&root.0.join(new)).unwrap(), [Path::new("new.txt")]);
        assert_eq!(entries(&root.0), Vec::<String>::new());
    }

    /// An old output, be it a folder, a file or a link, goes back over nothing: what another program wrote at its path
    /// while it was out stays, and the failure names the entry that keeps the old one. Once the path is empty it goes
    /// back as it was, and a folder also where an empty folder stands.
    #[test]
    fn an_old_output_goes_back_over_nothing_another_program_wrote() {
        for (old, wrote) in [("folder", "file"), ("file", "file"), ("link", "file"), ("folder", "empty folder")] {
            let root = Scratch::new("swap-over-nothing");
            let at = root.0.join(OUTPUT);
            match old {
                "folder" => root.write("gen/generated/a.txt", "old\n"),
                "file" => root.write(OUTPUT, "old\n"),
                _ => {
                    root.write("gen/a.txt", "old\n");
                    std::os::unix::fs::symlink("a.txt", &at).unwrap();
                }
            }
            let was = fs::symlink_metadata(&at).unwrap().file_type();
            let (turn, _) = turn_saying(&root.0);
            let staged = turn.stage(Path::new(OUTPUT)).unwrap();
            let begun = [Begun { new: &staged, previous: turn.aside(&staged.output, Times::Now).unwrap(), went_in: false }];
            let entry = begun[0].previous.as_deref().unwrap();
            match wrote {
                "file" => fs::write(&at, "another's\n").unwrap(),
                _ => fs::create_dir(&at).unwrap(),
            }
            let mut failed = turn.undone("it could not go in", &begun);
            if wrote == "file" {
                assert!(failed.contains(&format!("the old output stays in {}", entry.display())), "{old}: {failed}");
                assert_eq!(fs::read_to_string(&at).unwrap(), "another's\n", "{old}");
                fs::remove_file(&at).unwrap();
                failed = turn.undone("it could not go in", &begun);
            }
            assert_eq!(failed, format!("it could not go in; {AS_IT_WAS}"), "{old}: {failed}");
            assert_eq!(fs::symlink_metadata(&at).unwrap().file_type(), was, "{old}");
            assert_eq!(fs::read_to_string(if old == "folder" { at.join("a.txt") } else { at }).unwrap(), "old\n", "{old}");
            drop(staged);
            assert_eq!(entries(&root.0), Vec::<String>::new(), "{old}");
        }
    }

    /// An old file goes back as one file under two names: the second name stands a step before the entry's own name
    /// goes. A run stopped in between leaves the file whole at its path and in its entry; the next turn finds the path
    /// taken, lets the entry go, and leaves that one file at its path, saying nothing.
    #[test]
    fn a_turn_takes_up_a_put_back_stopped_between_an_old_outputs_two_names() {
        use std::os::unix::fs::MetadataExt;
        let root = Scratch::new("swap-two-names");
        root.write(OUTPUT, "old\n");
        let (turn, _) = turn_saying(&root.0);
        let staged = turn.stage(Path::new(OUTPUT)).unwrap();
        let entry = turn.aside(&staged.output, Times::Now).unwrap().unwrap();
        let at = root.0.join(OUTPUT);
        returned(&tree_of(&entry, &staged.output), &at).unwrap(); // the second name stands: the run stops before the entry goes
        std::mem::forget(staged);
        drop(turn);
        let (_next, lines) = turn_saying(&root.0);
        assert!(lines.is_empty(), "{lines:?}");
        assert_eq!(fs::read_to_string(&at).unwrap(), "old\n");
        assert_eq!(fs::metadata(&at).unwrap().nlink(), 1, "the entry still holds a name of the file");
        assert_eq!(entries(&root.0), Vec::<String>::new());
    }

    /// A file whose time cannot be set fails a publish whose caller asks for the present, which names it: a new one
    /// before any output has moved, and an old one once its output is back, byte for byte, since a build made from
    /// the new one would read as newer than it. Once each can be set, both outputs go in and no entry is left.
    #[test]
    fn a_file_whose_time_cannot_be_set_is_named_and_every_output_is_back() {
        let root = with_old_output("swap-unstamped");
        root.write("other/generated/c.txt", "other\n");
        let unset = |file: &Path| format!("could not set the time of {}: Permission denied (os error 13)", file.display());
        let other = |turn: &Turn| {
            let staged = turn.stage(Path::new("other/generated")).unwrap();
            fs::create_dir(staged.tree()).unwrap();
            fs::write(staged.tree().join("c.txt"), "new other\n").unwrap();
            staged
        };
        let others = || fs::read_to_string(root.0.join("other/generated/c.txt")).unwrap();
        let (turn, _) = turn_saying(&root.0);
        let second = other(&turn);
        let file = second.tree().join("c.txt");
        let closed = Withheld::new(file.clone(), 0o000);
        assert_eq!(turn.publish_all(vec![staged_new(&turn), second], Times::Now), Err(format!("{}; {AS_IT_WAS}", unset(&file))));
        drop(closed);
        assert_eq!((output_files(&root.0), others().as_str()), (old_files(), "other\n"));
        let old = root.0.join(OUTPUT).join("a.txt");
        let closed = Withheld::new(old.clone(), 0o000);
        let unwritten = turn.stage(Path::new("other/generated")).unwrap();
        let failed = turn.publish_all(vec![staged_new(&turn), unwritten], Times::Now).unwrap_err();
        drop(closed);
        assert!(failed.starts_with("could not move ") && failed.ends_with(&format!("; {OUTPUT} is back, but {}", unset(&old))), "{failed}");
        assert_eq!((output_files(&root.0), others().as_str()), (old_files(), "other\n"));
        drop(turn);
        let (turn, _) = turn_saying(&root.0);
        assert_eq!(turn.publish_all(vec![staged_new(&turn), other(&turn)], Times::Now), Ok(()));
        assert_eq!((output_files(&root.0), others().as_str()), (new_files(), "new other\n"));
        assert_eq!(entries(&root.0), Vec::<String>::new());
    }

    /// A turn puts back every old output it can, whatever stops another: one whose mark cannot be read stays in its
    /// entry for the turn after, and a file whose time cannot be set goes back with the time it had, and the turn fails
    /// naming each. Every other file it puts back is new to a build, an output that is one file among them; an output
    /// that is a link goes back as the link it was, and the file it leads to keeps its time.
    #[test]
    fn a_turn_puts_back_every_old_output_it_can_and_names_each_that_stops_it() {
        let long_ago = std::time::SystemTime::UNIX_EPOCH;
        let root = with_old_output("swap-each-put-back");
        for file in ["gen/generated/nested/c.txt", "docs/generated/x.txt", "other/file.txt", "linked/to.txt"] {
            root.write(file, "old\n");
        }
        std::os::unix::fs::symlink("to.txt", root.0.join("linked/generated")).unwrap();
        let [settable, file, led_to] = ["gen/generated/nested/c.txt", "other/file.txt", "linked/to.txt"].map(|file| root.0.join(file));
        for old in [&settable, &file, &led_to] {
            File::open(old).unwrap().set_modified(long_ago).unwrap();
        }
        let closed = ["a.txt", "nested/b.txt"].map(|file| root.0.join(OUTPUT).join(file)).map(|file| Withheld::new(file, 0o000));
        let (turn, _) = turn_saying(&root.0);
        let [marked, ..] =
            ["docs/generated", OUTPUT, "other/file.txt", "linked/generated"].map(|output| turn.aside(Path::new(output), Times::Now).unwrap().unwrap());
        drop(turn);
        let mark = marked.join(MARK);
        let hidden = Withheld::new(mark.clone(), 0o000);
        let built = std::time::SystemTime::now();
        let (refused, lines) = asked_turn(&root.0);
        drop(hidden);
        let unset = ["a.txt", "nested/b.txt"]
            .map(|file| format!("could not set the time of {}: Permission denied (os error 13)", root.0.join(OUTPUT).join(file).display()));
        assert_eq!(
            refused.err(),
            Some(format!("could not read {}: Permission denied (os error 13); {OUTPUT} is back, but {}", mark.display(), unset.join("; ")))
        );
        assert_eq!(lines, ["other/file.txt", "linked/generated"].map(|output| format!("put back {output}, which a stopped run had moved aside")));
        drop(closed);
        let time = |file: &Path| fs::metadata(file).unwrap().modified().unwrap();
        assert!(time(&settable) >= built && time(&file) >= built, "a build made meanwhile reads as newer than what is back");
        assert_eq!(time(&led_to), long_ago, "the file a link leads to is no part of the output");
        assert_eq!(fs::read_link(root.0.join("linked/generated")).unwrap(), Path::new("to.txt"));
        let (_next, lines) = turn_saying(&root.0);
        assert_eq!(lines, ["put back docs/generated, which a stopped run had moved aside"]);
        assert_eq!(fs::read_to_string(root.0.join("docs/generated/x.txt")).unwrap(), "old\n");
        assert_eq!(entries(&root.0), Vec::<String>::new());
    }

    /// A link inside an old output goes back as it was, by the publish that fails and by the turn after a stopped run
    /// alike: neither the file one leads to nor any in a folder one leads to is part of the output, so each keeps its
    /// time, while the output's own files take the present.
    #[test]
    fn what_a_link_inside_an_old_output_leads_to_keeps_its_time() {
        let long_ago = std::time::SystemTime::UNIX_EPOCH;
        for stopped in [false, true] {
            let root = with_old_output("swap-links-inside");
            let [file, folder] = ["elsewhere/to.txt", "elsewhere/folder"].map(|to| root.0.join(to));
            root.write("elsewhere/to.txt", "theirs\n");
            root.write("elsewhere/folder/in.txt", "theirs\n");
            let [own, in_folder] = [root.0.join(OUTPUT).join("nested/b.txt"), folder.join("in.txt")];
            for old in [&own, &file, &in_folder] {
                File::open(old).unwrap().set_modified(long_ago).unwrap();
            }
            let links = [("nested/file", &file), ("nested/folder", &folder)].map(|(link, to)| (root.0.join(OUTPUT).join(link), to));
            for (link, to) in &links {
                std::os::unix::fs::symlink(to, link).unwrap();
            }
            if stopped {
                stopped_aside(&root);
                turn_saying(&root.0);
            } else {
                let (turn, _) = turn_saying(&root.0);
                let unwritten = turn.stage(Path::new("other/generated")).unwrap();
                turn.publish_all(vec![staged_new(&turn), unwritten], Times::Now).unwrap_err();
            }
            for (link, to) in &links {
                assert_eq!(fs::read_link(link).unwrap(), **to, "stopped: {stopped}");
            }
            let time = |file: &Path| fs::metadata(file).unwrap().modified().unwrap();
            assert!(time(&own) > long_ago, "stopped: {stopped}: the output's own file kept its time");
            assert_eq!((time(&file), time(&in_folder)), (long_ago, long_ago), "stopped: {stopped}");
        }
    }

    /// A publish that fails only since it cannot say which old output would not go says that every new one stands.
    #[test]
    fn a_publish_that_cannot_say_what_it_left_says_that_every_new_output_stands() {
        use std::os::unix::fs::PermissionsExt;
        let root = with_old_output("swap-unsaid");
        fs::set_permissions(root.0.join(OUTPUT).join("nested"), fs::Permissions::from_mode(0o555)).unwrap();
        let turn = Turn::take(&root.0, &|line| if line == WAITING { Ok(()) } else { Err("stdout is gone".to_string()) }).unwrap();
        assert_eq!(turn.publish(staged_new(&turn), Times::Now), Err(format!("stdout is gone; {ALL_NEW}")));
        assert_eq!(output_files(&root.0), new_files());
        let stuck = root.0.join(FOLDER).join(entries(&root.0).first().unwrap());
        fs::set_permissions(tree_of(&stuck, Path::new(OUTPUT)).join("nested"), fs::Permissions::from_mode(0o755)).unwrap();
    }
}
