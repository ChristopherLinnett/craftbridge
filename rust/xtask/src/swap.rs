//! Putting the outputs `cargo xtask` writes in place: the generators' folders (`crate::generate`) and the
//! XCFramework the Swift package links (`crate::xcframework`) go in through this one swap, all the outputs of
//! one publish or none of them. This is the contract a stopped run leaves, in the order a run meets it.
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
//! 3. [`Turn::publish`] puts the staged outputs of a run in place together. It gives every staged file the
//!    present as its time where its caller asks ([`Times::Now`]), so no build made from the old outputs while
//!    the new ones were staged reads as newer than they are, and records in one new entry each output, whether
//!    anything stood at its path, and what its new tree holds. Then, output by output, it moves the old tree
//!    into that entry and the new one into its place, each a single rename. The old trees go only once the last
//!    new one stands. A move that fails puts every output back as it was before the publish fails; one that
//!    cannot go back is named, and the entry stays with its old tree for the next turn to put back.
//! 4. [`Turn::write`] replaces a file whole: written in an entry of its own, as a staged output is, and renamed
//!    over the file in one step ([`replaced`]), so the file stands as it was or as written, never cut short.
//!
//! A run stopped between two moves of a publish leaves the outputs before the stop new, the ones after it old,
//! and the one it was at old, new, or with nothing at its path and its old tree whole in the entry. The next turn
//! puts every one of them back as it was before that publish, so the outputs again come from one run; a run
//! stopped once the last new one stood has replaced them all, and the next turn only removes the old trees. A
//! `generate --check` takes no turn and repairs nothing: until the next run that writes, it fails on the files
//! that are missing or differ.
//!
//! Everything a run keeps lies in [`FOLDER`], inside the checkout and outside Cargo's build folder
//! `rust/target`, which `cargo clean` empties and which may sit on another filesystem. The root `.gitignore`
//! ignores it, so a stopped run leaves nothing git would add and nothing the gate's rules read. Each move is
//! a rename, which holds only within one filesystem: the swap assumes that [`FOLDER`] and every output lie on
//! the checkout's own, as they do unless a folder inside the checkout is mounted from elsewhere. Where one
//! is, the first move across fails (`EXDEV`), naming both paths, before that output has moved.
//!
//! An entry's name says what it is, and the `output` file in it what it is for: the output a staged tree is of,
//! as a path from the root, or the record of a publish. Putting back reads only those and where each tree
//! stands, and moves nothing on a guess. Where nothing stands at an output's path, its old tree goes back. Where
//! the new tree stands there as the publish put it, that one goes and the old one, if there was one, goes back,
//! every file of it with the present as its time where the publish gave its files that, so no build made from the
//! new tree reads as newer. Anything else that stands there was written since, by git or by hand: it stays, is
//! named, and the old tree goes. Where it cannot be read what stands at a path or in an entry, or what a record
//! says, the entry is kept and the turn fails naming it. Then a staged entry, and one a run was removing, is removed. Such an entry holds nothing live, so one that
//! will not go, as one holding a folder that takes no change, never stops a turn or a publish: it is named
//! each time and left for the next turn. Any other name is left as it is and named.

use std::fs::{self, File};
use std::path::{Component, Path, PathBuf};

use serde_json::Value;

/// The folder the swap keeps everything in, as a path from the root, which the root `.gitignore` ignores.
pub(crate) const FOLDER: &str = "rust/.xtask-swap";

/// What a turn says before it waits for the lock another run holds, so the wait shows in the run's log.
pub(crate) const WAITING: &str = "another run that writes this checkout, an update or a process it started among them, is still running: waiting for it to end";

/// The file in an entry saying what it is for: the output a staged tree is of, or the record of a publish
/// ([`Replacement`]).
const MARK: &str = "output";

/// The folder in an entry holding its trees, each at its output's own path, so two outputs of one name lie
/// apart and each keeps the name a tool writing it may need: `xcodebuild` names a framework after its folder.
const TREE: &str = "tree";

/// The folder in a publish's entry that takes the new trees moved out again as the old ones go back.
const OUT: &str = "out";

/// What a publish that failed says once every output stands as it was before it.
const AS_IT_WAS: &str = "every output stands as it was";

/// What an entry is, as the start of its name says it ([`crate::scratch::prefix`]).
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Kind {
    /// A new output being written, never yet in place.
    Staged,
    /// A publish under way: its record, and the old outputs it has moved aside.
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
        self.entry.join(TREE).join(&self.output)
    }
}

impl Drop for Staged {
    /// No run puts a staged entry in place, so one left here, by a removal that fails, goes with the next turn.
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.entry);
    }
}

/// One output of a publish, as its record holds it from before anything moves.
struct Place {
    /// The output, as a path from the root.
    output: PathBuf,
    /// Whether anything stood at its path.
    stood: bool,
    /// What its new tree holds ([`listing`]), none where its writer wrote no folder.
    new: Option<String>,
}

impl Place {
    /// The place a record names, when it names one inside the repository.
    fn read(recorded: &Value) -> Option<Self> {
        let output = PathBuf::from(recorded.get("output")?.as_str()?);
        from_root(&output).then_some(())?;
        Some(Self { output, stood: recorded.get("stood")?.as_bool()?, new: recorded.get("new")?.as_str().map(str::to_string) })
    }
}

/// A publish under way: the outputs it puts in place together, and its entry, which records them and holds
/// each old one moved aside. The entry's removal starts with one rename, which ends the publish.
struct Replacement {
    entry: PathBuf,
    times: Times,
    places: Vec<Place>,
}

/// What became of one output as a publish that did not end was put back.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Back {
    /// Nothing: the publish had not reached the output, or it was back already.
    Untouched,
    /// The old tree is back at its path, which was empty.
    Aside,
    /// The old tree is back in place of the new one.
    Replaced,
    /// The new tree is gone from a path where nothing had stood.
    Removed,
    /// What stands there is neither tree: it was written since, and stays.
    WrittenSince,
}

impl Back {
    /// What the turn that put `output` back after a stopped run says of it, if anything.
    fn line(self, output: &Path) -> Option<String> {
        let output = output.display();
        match self {
            Back::Untouched => None,
            Back::Aside => Some(format!("put back {output}, which a stopped run had moved aside")),
            Back::Replaced => Some(format!("put back {output}, which a stopped run had replaced")),
            Back::Removed => Some(format!("removed {output}, which a stopped run had put where nothing stood")),
            Back::WrittenSince => Some(format!("left {output} as it is: it was written since the run replacing it stopped")),
        }
    }
}

impl Replacement {
    /// What the entry's mark says of a publish of `places` with `times`.
    fn record(times: Times, places: &[Place]) -> String {
        // Built by hand: `json!` expands to an `unwrap`, which the never-crash rule refuses.
        let output = |place: &Place| {
            Value::from_iter([("output", Value::from(place.output.to_str())), ("stood", Value::from(place.stood)), ("new", Value::from(place.new.as_deref()))])
        };
        let outputs: Vec<Value> = places.iter().map(output).collect();
        Value::from_iter([("stamped", Value::from(times == Times::Now)), ("outputs", Value::from(outputs))]).to_string()
    }

    /// The publish `entry`'s mark records. An entry with no mark, or one that is no record of outputs inside the
    /// repository, is none the swap made; a mark that is there but cannot be read fails, so an old output is
    /// never left aside on a guess.
    fn read(entry: &Path) -> Result<Option<Self>, String> {
        let mark = entry.join(MARK);
        match fs::read_to_string(&mark) {
            Ok(text) => Ok(Self::recorded(entry, &text)),
            Err(error) if matches!(error.kind(), std::io::ErrorKind::NotFound | std::io::ErrorKind::InvalidData | std::io::ErrorKind::IsADirectory) => Ok(None),
            Err(error) => Err(format!("could not read {}: {error}", mark.display())),
        }
    }

    fn recorded(entry: &Path, text: &str) -> Option<Self> {
        let record: Value = serde_json::from_str(text).ok()?;
        let times = if record.get("stamped")?.as_bool()? { Times::Now } else { Times::Kept };
        let places = record.get("outputs")?.as_array()?.iter().map(Place::read).collect::<Option<Vec<_>>>()?;
        Some(Self { entry: entry.to_path_buf(), times, places })
    }

    /// Where the entry holds the old tree of `place`.
    fn old(&self, place: &Place) -> PathBuf {
        self.entry.join(TREE).join(&place.output)
    }

    /// The renames that put `staged`, a tree for each place in turn, in place under `root`, in order, each with
    /// the output it is for.
    fn moves(&self, root: &Path, staged: &[Staged]) -> Vec<(&Path, PathBuf, PathBuf)> {
        let mut moves = Vec::new();
        for (place, new) in self.places.iter().zip(staged) {
            let at = root.join(&place.output);
            if place.stood {
                moves.push((place.output.as_path(), at.clone(), self.old(place)));
            }
            moves.push((place.output.as_path(), new.tree(), at));
        }
        moves
    }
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

    /// A fresh entry for `output`, a path from the root, with the folder its tree goes in.
    pub(crate) fn stage(&self, output: &Path) -> Result<Staged, String> {
        let mark = output.to_str().filter(|_| from_root(output)).ok_or_else(|| format!("{} is no path inside the repository", output.display()))?;
        let staged = Staged { entry: self.entry(Kind::Staged, mark)?, output: output.to_path_buf() };
        folder_for(&staged.tree())?;
        Ok(staged)
    }

    /// Put the tree of each of `staged` in place of its output, its files' times as `times` says: every one of
    /// them, or, where one cannot go in, none, each old output kept aside until the last new one stands.
    pub(crate) fn publish(&self, staged: Vec<Staged>, times: Times) -> Result<(), String> {
        let replacement = self.begun(&staged, times).map_err(|error| format!("{error}; {AS_IT_WAS}"))?;
        for (output, from, to) in replacement.moves(&self.root, &staged) {
            if let Err(error) = moved(&from, &to) {
                return Err(format!("{}: {error}; {}", output.display(), self.undone(&replacement)));
            }
        }
        self.discard(&replacement.entry)
    }

    /// The publish of `staged`, recorded in an entry of its own with nothing moved yet.
    fn begun(&self, staged: &[Staged], times: Times) -> Result<Replacement, String> {
        let place = |new: &Staged| {
            if times == Times::Now {
                stamped_now(&new.tree())?;
            }
            Ok(Place { output: new.output.clone(), stood: stands(&self.root.join(&new.output))?, new: listing(&new.tree())? })
        };
        let places = staged.iter().map(place).collect::<Result<Vec<_>, String>>()?;
        Ok(Replacement { entry: self.entry(Kind::Previous, &Replacement::record(times, &places))?, times, places })
    }

    /// Put each output of `replacement` back in the run that could not end it, and say where that leaves them.
    fn undone(&self, replacement: &Replacement) -> String {
        let (done, stuck) = self.put_back_each(replacement);
        let meanwhile = done.iter().filter(|(_, back)| *back == Back::WrittenSince);
        let mut left: Vec<String> = meanwhile.map(|(output, _)| format!("{} was written meanwhile and stays as it is", output.display())).collect();
        let entry = if stuck.is_empty() { self.discard(&replacement.entry).err() } else { None };
        left.extend(stuck);
        if left.is_empty() {
            left.push(AS_IT_WAS.to_string());
        }
        left.into_iter().chain(entry).collect::<Vec<_>>().join("; ")
    }

    /// Put back what a stopped run left of `replacement`, saying a line for each output it moved: nothing where
    /// every new tree stands, since the run then only had the old ones left to remove.
    fn recovered(&self, replacement: &Replacement) -> Result<(), String> {
        if !self.whole(replacement)? {
            let (done, stuck) = self.put_back_each(replacement);
            for line in done.into_iter().filter_map(|(output, back)| back.line(output)) {
                (self.said)(&line)?;
            }
            if !stuck.is_empty() {
                return Err(stuck.join("; "));
            }
        }
        self.discard(&replacement.entry)
    }

    /// Whether every new tree of `replacement` stands in its place.
    fn whole(&self, replacement: &Replacement) -> Result<bool, String> {
        for place in &replacement.places {
            if !self.holds_new(place)? {
                return Ok(false);
            }
        }
        Ok(true)
    }

    /// Whether what stands at `place`'s output is the new tree the publish put there, unchanged since.
    fn holds_new(&self, place: &Place) -> Result<bool, String> {
        Ok(place.new.is_some() && listing(&self.root.join(&place.output))? == place.new)
    }

    /// Put each output of `replacement` back that can go back, whatever stops another: what that did with each,
    /// and a line for each that could not, whose old tree stays in the entry.
    fn put_back_each<'r>(&self, replacement: &'r Replacement) -> (Vec<(&'r Path, Back)>, Vec<String>) {
        let (mut done, mut stuck) = (Vec::new(), Vec::new());
        for place in &replacement.places {
            match self.back(replacement, place) {
                Ok(back) => done.push((place.output.as_path(), back)),
                Err(error) => stuck.push(format!(
                    "{} could not be put back: {error}; {} stays for the next run to put it back from",
                    place.output.display(),
                    replacement.entry.display()
                )),
            }
        }
        (done, stuck)
    }

    /// Put the output of `place` back as it was before `replacement`, as the module's contract says. It reads
    /// where each tree stands, never how far the publish came, so a put-back that is itself stopped is taken up
    /// where it ended.
    fn back(&self, replacement: &Replacement, place: &Place) -> Result<Back, String> {
        let (at, old) = (self.root.join(&place.output), replacement.old(place));
        let aside = stands(&old)?;
        if place.stood && !aside {
            return Ok(Back::Untouched);
        }
        if !stands(&at)? {
            return if aside { moved(&old, &at).map(|()| Back::Aside) } else { Ok(Back::Untouched) };
        }
        if !self.holds_new(place)? {
            return Ok(Back::WrittenSince);
        }
        if aside && replacement.times == Times::Now {
            stamped_now(&old)?;
        }
        moved(&at, &replacement.entry.join(OUT).join(&place.output))?;
        if aside { moved(&old, &at).map(|()| Back::Replaced) } else { Ok(Back::Removed) }
    }

    /// A new entry of `kind` holding `mark`. It is made under a name no run reads and renamed to its kind's
    /// whole, so no entry is ever seen half made.
    fn entry(&self, kind: Kind, mark: &str) -> Result<PathBuf, String> {
        let made = crate::scratch::create_in(&self.folder, Kind::Discarded.tag())?;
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

    /// Put back what a stopped run left, as the module's contract says.
    fn put_back(&self) -> Result<(), String> {
        let read = |error: std::io::Error| format!("could not read {}: {error}", self.folder.display());
        let mut entries = fs::read_dir(&self.folder)
            .map_err(read)?
            .map(|entry| entry.map(|entry| (entry.file_name().to_str().and_then(Kind::of), entry.path())))
            .collect::<Result<Vec<_>, _>>()
            .map_err(read)?;
        entries.sort_by_key(|(kind, entry)| (*kind != Some(Kind::Previous), entry.clone()));
        let left = |entry: &Path| (self.said)(&format!("left {} as it is: no run of this swap made it", entry.display()));
        for (kind, entry) in entries {
            match kind {
                Some(Kind::Previous) => match Replacement::read(&entry)? {
                    Some(replacement) => self.recovered(&replacement)?,
                    None => left(&entry)?,
                },
                Some(Kind::Staged | Kind::Discarded) => self.removed(&entry)?,
                None => left(&entry)?,
            }
        }
        Ok(())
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

/// Give every file of `tree` the present as its time. Cargo judges a build fresh while no source it read is
/// newer than it, and a staged file keeps the time it was written at, so a build made from the files `tree`
/// replaces while it was staged would read as newer than the new files, and Cargo would go on using it once
/// they are in place. A tree the writer never wrote holds nothing to stamp, and its move then fails in its
/// own words.
fn stamped_now(tree: &Path) -> Result<(), String> {
    if !stands(tree)? {
        return Ok(());
    }
    let now = std::time::SystemTime::now();
    for file in crate::bindings::files_under(tree)? {
        let path = tree.join(file);
        File::open(&path).and_then(|opened| opened.set_modified(now)).map_err(|error| format!("could not set the time of {}: {error}", path.display()))?;
    }
    Ok(())
}

/// What `tree` holds, as a publish's record keeps it to know the tree again: the path, length and time of each
/// file, bar the names no rule counts, which Finder adds to a folder it shows. None where no folder stands.
fn listing(tree: &Path) -> Result<Option<String>, String> {
    use std::os::unix::fs::MetadataExt;
    if !stands(tree)? || !tree.is_dir() {
        return Ok(None);
    }
    let line = |file: &PathBuf| {
        let path = tree.join(file);
        let found = fs::symlink_metadata(&path).map_err(|error| format!("could not read {}: {error}", path.display()))?;
        Ok(format!("{} {} {}:{}\n", file.display(), found.len(), found.mtime(), found.mtime_nsec()))
    };
    crate::bindings::files_under(tree)?.iter().filter(|file| !crate::layout::ignored(file)).map(line).collect::<Result<String, String>>().map(Some)
}

/// Leave the outputs of `staged` as a publish stopped after `moves` of its moves leaves them, answering its entry.
/// Nothing of its own runs once it has stopped, so the staged entries stay too, for the next turn to remove.
#[cfg(test)]
pub(crate) fn stopped(turn: &Turn, staged: Vec<Staged>, times: Times, moves: usize) -> PathBuf {
    let replacement = turn.begun(&staged, times).unwrap();
    for (_, from, to) in replacement.moves(&turn.root, &staged).into_iter().take(moves) {
        moved(&from, &to).unwrap();
    }
    std::mem::forget(staged);
    replacement.entry
}

/// Leave `output` as a publish stopped once it has moved it aside leaves it: whole in the publish's entry, its
/// path empty, for the next turn to put back.
#[cfg(test)]
pub(crate) fn left_aside(turn: &Turn, output: &Path) -> PathBuf {
    stopped(turn, vec![turn.stage(output).unwrap()], Times::Now, 1)
}

/// Whether `path` names a place inside the repository: a path from the root that never climbs out of it.
fn from_root(path: &Path) -> bool {
    path.file_name().is_some() && path.components().all(|part| matches!(part, Component::Normal(_)))
}

/// Write `bytes` whole at `beside`, a path on `path`'s filesystem that no other run writes, then rename it over
/// `path` in one step: the one way a file is replaced, so `path` holds what it held or `bytes`, never a file cut
/// short, and a reader that opened it before reads the old file whole.
pub(crate) fn replaced(beside: &Path, path: &Path, bytes: &[u8]) -> Result<(), String> {
    fs::write(beside, bytes).map_err(|error| format!("could not write {}: {error}", beside.display()))?;
    moved(beside, path)
}

/// Make the folder `path` goes in, when it is missing.
fn folder_for(path: &Path) -> Result<(), String> {
    path.parent().map_or(Ok(()), |parent| fs::create_dir_all(parent).map_err(|error| format!("could not create {}: {error}", parent.display())))
}

/// Rename `from` to `to`, making `to`'s folder when it is missing: one step, so `to` then holds all of
/// `from` and `from` is gone, or nothing changed.
fn moved(from: &Path, to: &Path) -> Result<(), String> {
    folder_for(to)?;
    fs::rename(from, to).map_err(|error| format!("could not move {} to {}: {error}", from.display(), to.display()))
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

    /// A turn, and every line it said as it was taken but that it waits: a child another test starts in the instant
    /// a turn is let go holds a copy of its lock until the child's own program replaces this one, so a
    /// later turn may truly find it held for that instant.
    fn turn_saying(root: &Path) -> (Turn<'static>, Vec<String>) {
        // Leaked, as the turn the test goes on with says its later lines through it too.
        let lines: &'static Mutex<Vec<String>> = Box::leak(Box::default());
        let said: &'static dyn Fn(&str) -> Result<(), String> = Box::leak(Box::new(move |line: &str| {
            lines.lock().unwrap().push(line.to_string());
            Ok(())
        }));
        let turn = Turn::take(root, said).unwrap();
        let taken = std::mem::take(&mut *lines.lock().unwrap());
        (turn, taken.into_iter().filter(|line| line != WAITING).collect())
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
            let entry = staged.entry.clone();
            assert!(staged.tree().starts_with(&entry) && staged.tree().ends_with(OUTPUT), "{}", staged.tree().display());
            assert_eq!(entry.parent(), Some(root.0.join(FOLDER).as_path()), "{}", staged.tree().display());
            assert_eq!(fs::read_to_string(entry.join(MARK)).unwrap(), OUTPUT);
            assert_eq!(entry.file_name().and_then(|name| name.to_str()).and_then(Kind::of), Some(Kind::Staged));
            assert!(!staged.tree().starts_with(root.0.join(OUTPUT)));
        }
        assert_ne!(first.tree(), second.tree(), "two runs told to write at one path");
        drop(second);
        turn.publish(vec![first], Times::Now).unwrap();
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
            turn.publish(vec![staged], times).unwrap();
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

    /// The outputs the tests of a publish of several put in place together: two whose old files stand, and between
    /// them one at whose path nothing does.
    const OUTPUTS: [&str; 3] = [OUTPUT, "docs/generated", "gen/other/generated"];

    /// How many moves a publish of [`OUTPUTS`] makes: one for each new tree, and one for each old one.
    const MOVES: usize = 5;

    /// A root holding the old files of [`OUTPUTS`].
    fn with_old_outputs(tag: &str) -> Scratch {
        let root = with_old_output(tag);
        root.write("gen/other/generated/a.txt", "other old a\n");
        root
    }

    /// Every file of `root` outside the swap's folder, by path and text.
    fn tree_files(root: &Path) -> Vec<(String, String)> {
        let files = crate::bindings::files_under(root).unwrap();
        let kept = files.iter().filter(|file| !file.starts_with(FOLDER));
        kept.map(|file| (file.to_string_lossy().into_owned(), fs::read_to_string(root.join(file)).unwrap())).collect()
    }

    /// The new trees of [`OUTPUTS`], each with a file naming its output.
    fn all_staged(turn: &Turn) -> Vec<Staged> {
        let one = |output: &str| {
            let staged = turn.stage(Path::new(output)).unwrap();
            fs::create_dir_all(staged.tree()).unwrap();
            fs::write(staged.tree().join("c.txt"), format!("new {output}\n")).unwrap();
            staged
        };
        OUTPUTS.map(one).into()
    }

    /// What [`tree_files`] reads once every new tree of [`all_staged`] stands.
    fn all_new() -> Vec<(String, String)> {
        let mut files: Vec<_> = OUTPUTS.iter().map(|output| (format!("{output}/c.txt"), format!("new {output}\n"))).collect();
        files.sort();
        files
    }

    /// The time `file` of `root` was last written at.
    fn time_of(root: &Scratch, file: &str) -> std::time::SystemTime {
        fs::metadata(root.0.join(file)).unwrap().modified().unwrap()
    }

    /// A publish of several outputs stopped before any of its moves, after each one, and after the last: the next
    /// turn leaves every output as it was before the publish, or, once the last new one stood, every new one,
    /// says what it did with each it moved, and leaves no entry; and the turn after finds nothing to do. A stop is
    /// a run that ends there: no drop of its own runs, and its lock goes as a process's does.
    #[test]
    fn a_publish_stopped_at_any_moment_leaves_every_output_as_it_was_or_every_new_one() {
        let back = |output: &str, how: &str| format!("put back {output}, which a stopped run had {how}");
        let removed = "removed docs/generated, which a stopped run had put where nothing stood".to_string();
        let (first, last) = (OUTPUT, "gen/other/generated");
        let said = [
            vec![],
            vec![back(first, "moved aside")],
            vec![back(first, "replaced")],
            vec![back(first, "replaced"), removed.clone()],
            vec![back(first, "replaced"), removed, back(last, "moved aside")],
            vec![],
        ];
        assert_eq!(said.len(), MOVES + 1, "a stop before the first move, and after each");
        for (moves, said) in said.into_iter().enumerate() {
            let root = with_old_outputs("swap-stopped");
            let before = tree_files(&root.0);
            let (turn, _) = turn_saying(&root.0);
            stopped(&turn, all_staged(&turn), Times::Now, moves);
            drop(turn);
            assert_eq!(tree_files(&root.0) == before, moves == 0, "stopped after {moves} moves: the tree the stop leaves");
            let (next, lines) = turn_saying(&root.0);
            assert_eq!(tree_files(&root.0), if moves == MOVES { all_new() } else { before }, "stopped after {moves} moves");
            assert_eq!(lines, said, "stopped after {moves} moves");
            assert_eq!(entries(&root.0), Vec::<String>::new(), "stopped after {moves} moves: the next turn leaves no entry");
            drop(next);
            assert_eq!(turn_saying(&root.0).1, Vec::<String>::new(), "stopped after {moves} moves: nothing is left to put back");
        }
    }

    /// A put-back that is itself stopped, with the first output back and the next one's new tree just taken out,
    /// is taken up by the turn after it, which leaves every output as it was before the publish.
    #[test]
    fn a_put_back_stopped_on_the_way_is_taken_up_by_the_next_turn() {
        let root = with_old_outputs("swap-stopped-twice");
        let before = tree_files(&root.0);
        let (turn, _) = turn_saying(&root.0);
        // Of the five moves, all but the last: the last output is aside, with nothing at its path.
        let entry = stopped(&turn, all_staged(&turn), Times::Now, MOVES - 1);
        let replacement = Replacement::read(&entry).unwrap().unwrap();
        assert_eq!(turn.back(&replacement, &replacement.places[0]), Ok(Back::Replaced));
        moved(&root.0.join("docs/generated"), &entry.join(OUT).join("docs/generated")).unwrap();
        drop(turn);
        let (_next, lines) = turn_saying(&root.0);
        assert_eq!(tree_files(&root.0), before);
        assert_eq!(lines, ["put back gen/other/generated, which a stopped run had moved aside"]);
        assert_eq!(entries(&root.0), Vec::<String>::new());
    }

    /// An old output that goes back in place of a new one takes the present as its time where the publish gave its
    /// files that, so a build made from the new one, however long after the stop, never reads as newer than the
    /// files it was not made from. One that goes back to an empty path, from which nothing can have been built,
    /// keeps its times, as does every one of a publish that kept them.
    #[test]
    fn an_old_output_that_goes_back_in_place_of_a_new_one_is_newer_than_a_build_from_the_new_one() {
        for times in [Times::Now, Times::Kept] {
            let root = with_old_outputs("swap-back-stamped");
            let (replaced, aside) = ("gen/generated/nested/b.txt", "gen/other/generated/a.txt");
            for file in [replaced, aside] {
                File::open(root.0.join(file)).unwrap().set_modified(std::time::SystemTime::UNIX_EPOCH).unwrap();
            }
            let (turn, _) = turn_saying(&root.0);
            stopped(&turn, all_staged(&turn), times, MOVES - 1);
            drop(turn);
            let built = std::time::SystemTime::now();
            turn_saying(&root.0);
            assert_eq!(time_of(&root, aside), std::time::SystemTime::UNIX_EPOCH, "{times:?}");
            match times {
                Times::Now => assert!(time_of(&root, replaced) >= built, "went back with the time it was written at"),
                Times::Kept => assert_eq!(time_of(&root, replaced), std::time::SystemTime::UNIX_EPOCH),
            }
        }
    }

    /// A tree is known again by its files' paths, lengths and times: one file written again, longer or at another
    /// time, one more or one fewer is another tree, and Finder's file is no difference. Where no folder stands
    /// there is no tree to know.
    #[test]
    fn a_tree_is_known_again_by_its_files_paths_lengths_and_times() {
        let root = with_old_output("swap-listing");
        let output = root.0.join(OUTPUT);
        let file = output.join("a.txt");
        let written = |text: &str, time: std::time::SystemTime| {
            fs::write(&file, text).unwrap();
            File::open(&file).unwrap().set_modified(time).unwrap();
            listing(&output).unwrap().unwrap()
        };
        let (epoch, later) = (std::time::SystemTime::UNIX_EPOCH, std::time::SystemTime::UNIX_EPOCH + Duration::from_nanos(1));
        let first = written("old a\n", epoch);
        assert_ne!(written("longer\n", epoch), first, "another length");
        assert_ne!(written("old a\n", later), first, "another time");
        assert_eq!(written("old a\n", epoch), first);
        root.write("gen/generated/nested/.DS_Store", "Finder's\n");
        assert_eq!(listing(&output).unwrap().as_ref(), Some(&first), "Finder's file");
        root.write("gen/generated/nested/c.txt", "one more\n");
        assert_ne!(listing(&output).unwrap().as_ref(), Some(&first), "one more file");
        fs::remove_dir_all(output.join("nested")).unwrap();
        assert_ne!(listing(&output).unwrap().as_ref(), Some(&first), "one fewer");
        assert_eq!((listing(&file), listing(&root.0.join("none"))), (Ok(None), Ok(None)));
    }

    /// What stands at an output's path is taken out only while it is what the stopped publish put there. One
    /// written since, here by hand, stays as it is and is named, and the outputs beside it go back; Finder's file
    /// is no change.
    #[test]
    fn an_output_written_since_the_stop_stays_as_it_is_and_is_named() {
        let root = with_old_outputs("swap-written-since");
        let before = tree_files(&root.0);
        let (turn, _) = turn_saying(&root.0);
        stopped(&turn, all_staged(&turn), Times::Now, MOVES - 1);
        drop(turn);
        fs::remove_dir_all(root.0.join(OUTPUT)).unwrap();
        root.write("gen/generated/a.txt", "restored by hand\n");
        root.write("docs/generated/.DS_Store", "Finder's\n");
        let (_next, lines) = turn_saying(&root.0);
        let expected: Vec<_> = [("gen/generated/a.txt".to_string(), "restored by hand\n".to_string())]
            .into_iter()
            .chain(before.into_iter().filter(|(file, _)| !file.starts_with(OUTPUT)))
            .collect();
        assert_eq!(tree_files(&root.0), expected);
        assert_eq!(
            lines,
            [
                "left gen/generated as it is: it was written since the run replacing it stopped",
                "removed docs/generated, which a stopped run had put where nothing stood",
                "put back gen/other/generated, which a stopped run had moved aside",
            ]
        );
        assert_eq!(entries(&root.0), Vec::<String>::new());
    }

    /// The next turn reads only what a run of the swap made: a name it never gives, and an entry of a publish with
    /// no mark, one whose mark is no record, and one whose record climbs out of the repository are each left as
    /// they are and named, never removed and never put in place, even where the output's path is empty.
    #[test]
    fn a_turn_leaves_every_name_it_did_not_make_as_it_is() {
        let root = Scratch::new("swap-strangers");
        let climbing = Replacement::record(Times::Now, &[Place { output: PathBuf::from("../gen/generated"), stood: true, new: None }]);
        let marks = [None, Some(OUTPUT), Some(climbing.as_str())];
        let mut left = vec![format!("{FOLDER}/someone-elses")];
        for mark in marks {
            let entry = format!("{FOLDER}/{}", crate::scratch::name(Kind::Previous.tag()));
            if let Some(mark) = mark {
                root.write(&format!("{entry}/{MARK}"), mark);
            }
            left.push(entry);
        }
        let strangers: Vec<String> = left.iter().map(|entry| format!("{entry}/{TREE}/{OUTPUT}/a.txt")).collect();
        for stranger in &strangers {
            root.write(stranger, "not the swap's\n");
        }
        let (_turn, lines) = turn_saying(&root.0);
        for stranger in &strangers {
            assert_eq!(fs::read_to_string(root.0.join(stranger)).unwrap(), "not the swap's\n", "{stranger}");
        }
        let mut left: Vec<String> = left.iter().map(|entry| format!("left {} as it is: no run of this swap made it", root.0.join(entry).display())).collect();
        let mut lines = lines;
        lines.sort();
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
        first.publish(vec![staged], Times::Now).unwrap();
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

    /// An old output moved aside is never put back or removed on a guess: where it cannot be read whether
    /// it stands in its entry, or whether anything stands at its path, the next turn fails naming what it
    /// could not read and keeps the entry as it is, and once both can be read the turn after puts it back.
    #[test]
    fn an_old_output_whose_state_cannot_be_read_is_kept_and_put_back_once_it_can() {
        let root = with_old_output("swap-unreadable-previous");
        let (turn, _) = turn_saying(&root.0);
        let previous = stopped(&turn, vec![staged_new(&turn)], Times::Now, 1);
        drop(turn);
        let mark = fs::read_to_string(previous.join(MARK)).unwrap();
        let old = previous.join(TREE).join(OUTPUT);
        let stuck = |unread: String| format!("{OUTPUT} could not be put back: {unread}; {} stays for the next run to put it back from", previous.display());
        for (folder, unreadable, said) in
            [(previous.join(TREE), &old, &stuck as &dyn Fn(String) -> String), (root.0.join("gen"), &root.0.join(OUTPUT), &|unread| unread)]
        {
            let hidden = Withheld::new(folder, 0o600);
            let unread = fs::symlink_metadata(unreadable).unwrap_err();
            let refused = Turn::take(&root.0, &|_| Ok(())).err();
            drop(hidden);
            assert_eq!(refused, Some(said(format!("could not read {}: {unread}", unreadable.display()))));
            assert_eq!(fs::read_to_string(previous.join(MARK)).unwrap(), mark, "the entry was kept under its own name");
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
        let refused = turn.publish(vec![staged], Times::Now);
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
        let (turn, _) = turn_saying(&root.0);
        let mark = left_aside(&turn, Path::new(OUTPUT)).join(MARK);
        drop(turn);
        let recorded = fs::read_to_string(&mark).unwrap();
        let hidden = Withheld::new(mark.clone(), 0o000);
        let unread = fs::read_to_string(&mark).unwrap_err();
        let refused = Turn::take(&root.0, &|_| Ok(())).err();
        drop(hidden);
        assert_eq!(refused, Some(format!("could not read {}: {unread}", mark.display())));
        assert_eq!(output_files(&root.0), vec![], "the old output was not put back on a guess");
        assert_eq!(fs::read_to_string(&mark).unwrap(), recorded, "the entry was kept under its own name");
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
        assert_eq!(turn.publish(vec![staged_new(&turn)], Times::Now), Ok(()));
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
        assert_eq!(next.publish(vec![staged], Times::Now), Ok(()));
        assert_eq!(output_files(&root.0), Vec::new(), "the second publish put its own empty output in");
        fs::set_permissions(stuck.join(TREE).join(OUTPUT).join("stuck"), fs::Permissions::from_mode(0o755)).unwrap();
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

    /// A publish that fails at either of its last output's moves leaves every output as it was before it, the ones
    /// already in place included, and no entry, and names the output that could not go in and says so. Where that
    /// output's folder takes no change, its old tree cannot be moved aside; where its writer wrote nothing, its
    /// new one cannot go in.
    #[test]
    fn a_publish_that_fails_part_way_puts_every_output_back() {
        for closed in [true, false] {
            let root = with_old_outputs("swap-not-in");
            let before = tree_files(&root.0);
            let (turn, _) = turn_saying(&root.0);
            let staged = all_staged(&turn);
            let (last, at) = (staged.last().unwrap().tree(), root.0.join("gen/other/generated"));
            let withheld = closed.then(|| Withheld::new(root.0.join("gen/other"), 0o500));
            if !closed {
                fs::remove_dir_all(&last).unwrap();
            }
            let failed = if closed { at } else { last };
            let refused = turn.publish(staged, Times::Now).unwrap_err();
            drop(withheld);
            let named = format!("gen/other/generated: could not move {} to ", failed.display());
            assert!(refused.starts_with(&named) && refused.ends_with(&format!("; {AS_IT_WAS}")), "{refused}");
            assert_eq!(tree_files(&root.0), before);
            assert_eq!(entries(&root.0), Vec::<String>::new());
        }
    }

    /// Where an output cannot go back in the run that failed, the run names it and the entry that stays and never
    /// says every output stands as it was; the others go back all the same, and the next turn puts it back. One
    /// that was written meanwhile is named too, and stays.
    #[test]
    fn an_output_that_cannot_go_back_is_named_and_put_back_by_the_next_turn() {
        let root = with_old_outputs("swap-not-back");
        let before = tree_files(&root.0);
        let (turn, _) = turn_saying(&root.0);
        let entry = stopped(&turn, all_staged(&turn), Times::Now, MOVES);
        let replacement = Replacement::read(&entry).unwrap().unwrap();
        let closed = Withheld::new(root.0.join("gen"), 0o500);
        root.write("docs/generated/c.txt", "written meanwhile\n");
        let said = turn.undone(&replacement);
        drop(closed);
        let (meanwhile, stuck) = ("docs/generated was written meanwhile and stays as it is; ", "gen/generated could not be put back: could not move ");
        assert!(said.starts_with(&format!("{meanwhile}{stuck}")), "{said}");
        assert!(said.ends_with(&format!("; {} stays for the next run to put it back from", entry.display())), "{said}");
        assert_eq!(fs::read_to_string(root.0.join("gen/other/generated/a.txt")).unwrap(), "other old a\n", "the one after it went back");
        assert_eq!(output_files(&root.0), [("c.txt".to_string(), format!("new {OUTPUT}\n"))], "the one that could not go back stands new, whole");
        drop(turn);
        let (_next, lines) = turn_saying(&root.0);
        let left = "left docs/generated as it is: it was written since the run replacing it stopped";
        assert_eq!(lines, ["put back gen/generated, which a stopped run had replaced", left]);
        let written = ("docs/generated/c.txt".to_string(), "written meanwhile\n".to_string());
        assert_eq!(tree_files(&root.0), [vec![written], before].concat());
        assert_eq!(entries(&root.0), Vec::<String>::new());
    }
}
