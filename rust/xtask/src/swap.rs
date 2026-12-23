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
//!    the new ones were staged reads as newer than they are, and gathers the staged trees in one new entry with
//!    the record of each output. Then, output by output, it moves the old tree into that entry and the new one
//!    out of it into its place, each a single rename, and removes the entry once the last new one stands. A move
//!    that fails puts every output back as it was before the publish fails; one that cannot go back is named,
//!    and its old tree stays in the entry for the next turn to put back.
//! 4. [`Turn::write`] replaces a file whole: written in an entry of its own, as a staged output is, and renamed
//!    over the file in one step ([`replaced`]), so the file stands as it was or as written, never cut short.
//!
//! A run stopped among a publish's moves leaves some outputs new, some old, and one perhaps missing. The next turn
//! reads how far the publish came from where the entry's trees lie, which nothing done to an output since can
//! change, and leaves the outputs of one run:
//!
//! - The last new tree has left the entry: every new one went in. They stay, with whatever was done to them
//!   since, and the entry goes.
//! - It has not: every output the publish had reached goes back. One was reached where its old tree lies in the
//!   entry, or where nothing had stood and its new tree has left: what stands at its path moves into the entry,
//!   then its old tree goes back. Any other stays as it is, with whatever was done to it since. Those moves undo
//!   the publish's own, so a turn stopped on its way leaves each output as a publish does that stopped earlier,
//!   for the turn after it.
//!
//! What moved out of a path is compared with the record only once it lies in the entry, where no path of the
//! checkout leads. The new tree as the publish put it in goes with the entry; anything else was written since, by
//! git or by hand, and keeps the entry whole under a name no turn reads, named by this turn and each later one until
//! someone removes it. Every file that goes back takes the present as its time where the publish gave its files that,
//! whatever stood at its path by then, since a build may have read the new ones. A `generate --check` takes no turn
//! and repairs nothing: until the next run that writes, it fails on the files that are missing or differ.
//!
//! A checkout of another commit since, or a restore, as `tools/update-put-back.sh` makes one, has put the outputs
//! right by itself. So where every one stands as `HEAD` holds it (`crate::update::differs`), and none is missing
//! whose old tree lies in the entry, nothing goes back, which would put one run's outputs beside that commit's.
//!
//! The lock keeps out every run of `cargo xtask`, never git or an editor. A folder one of them fills at a path in the
//! instant between two moves that it is empty makes the second fail rather than be replaced. What it writes through a
//! file it opened before a tree moved goes where that tree goes: with an old output, as an edit of a generated folder
//! does at every run, or with a new one that was moved out and has been compared. And but for that rule of `HEAD`,
//! each output is judged alone: where several were written since, by hand or by a checkout of a commit without one
//! that lay aside, those the publish had reached are kept in the entry, and the others stay.
//!
//! Everything a run keeps lies in [`FOLDER`], inside the checkout and outside Cargo's build folder `rust/target`,
//! which `cargo clean` empties and which may sit on another filesystem. The root `.gitignore` ignores it, so a stopped
//! run leaves nothing git would add and nothing the gate's rules read. Whoever removes it while an old output lies
//! there, as `git clean -fdx` does, removes that output, which no turn can tell. Each move is a rename, which holds only
//! within one filesystem: the swap assumes that [`FOLDER`] and every output lie on the checkout's own, as they do
//! unless a folder inside the checkout is mounted from elsewhere. Where one is, the first move across fails (`EXDEV`),
//! naming both paths, before that output has moved.
//!
//! An entry's name says what it is ([`Kind`]), and the `output` file in it what it is for: the output its tree is
//! of, as a path from the root, or the record of a publish. A checkout may hold an entry of another commit's
//! `xtask`, and its name is all that tells the two apart: each leaves a name it does not know as it is and says so,
//! so an entry whose folders or `output` file come to mean something else takes a new name. Where it cannot be read
//! what stands at a path or in an entry, or what an entry is for, the entry is kept and the turn fails naming it:
//! nothing moves on a guess. A staged entry, and one a run was making or removing, holds nothing live, so the next
//! turn removes it, and one that will not go, as one holding a folder that takes no change, never stops a turn or
//! a publish: it is named each time and left for the next turn.

use std::fs::{self, File};
use std::path::{Component, Path, PathBuf};

use serde_json::Value;

/// The folder the swap keeps everything in, as a path from the root, which the root `.gitignore` ignores.
pub(crate) const FOLDER: &str = "rust/.xtask-swap";

/// What a turn says before it waits for the lock another run holds, so the wait shows in the run's log.
pub(crate) const WAITING: &str = "another run that writes this checkout, an update or a process it started among them, is still running: waiting for it to end";

/// The file in an entry saying what it is for: the output its tree is of, or the record of a publish
/// ([`Publish`]).
const MARK: &str = "output";

/// The folder in an entry of one output holding its tree, under the output's own name, which a tool writing it
/// may need: `xcodebuild` names a framework after its folder.
const TREE: &str = "tree";

/// The folder in a publish's entry holding each new tree until it goes in, and again once it is moved out. In
/// this folder and the two below, a tree lies at its output's whole path, so two outputs of one name lie apart.
const NEW: &str = "new";

/// The folder in a publish's entry holding each old tree moved aside.
const OLD: &str = "old";

/// The folder in a publish's entry that takes what was written at a path while its old tree lay aside.
const WRITTEN: &str = "written";

/// What a publish that failed says once every output stands as it was before it.
const AS_IT_WAS: &str = "every output stands as it was";

/// What a publish says that could not remove its entry once every new output stood.
const ALL_NEW: &str = "every new output stands in its place";

/// What an entry is, as the start of its name says it ([`crate::scratch::prefix`]), in the order a turn puts
/// them right: an old output moved aside alone first, since the run that moved one aside while a publish's entry
/// lay there came after that publish.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Debug)]
enum Kind {
    /// One old output moved aside by an `xtask` that puts its outputs in one at a time, put back as it does: this one makes none.
    Previous,
    /// A publish under way: its record, the new outputs to go in, and the old ones moved aside.
    Publish,
    /// A new output being written, never yet in place.
    Staged,
    /// An entry being made or being removed, which no run reads.
    Discarded,
    /// The entry of a publish that was put back, holding what someone wrote at an output since.
    Kept,
}

impl Kind {
    const ALL: [Kind; 5] = [Kind::Previous, Kind::Publish, Kind::Staged, Kind::Discarded, Kind::Kept];

    fn tag(self) -> &'static str {
        match self {
            Kind::Previous => "previous",
            Kind::Publish => "publish",
            Kind::Staged => "staged",
            Kind::Discarded => "discarded",
            Kind::Kept => "kept",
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

/// One output of a publish, as its record holds it from before anything moves.
struct Place {
    /// The output, as a path from the root.
    output: PathBuf,
    /// Whether anything stood at its path.
    stood: bool,
    /// What its new tree holds ([`listing`]).
    new: String,
}

impl Place {
    /// The place a record names, when it names one inside the repository.
    fn read(recorded: &Value) -> Option<Self> {
        let output = PathBuf::from(recorded.get("output")?.as_str()?);
        from_root(&output).then_some(())?;
        Some(Self { output, stood: recorded.get("stood")?.as_bool()?, new: recorded.get("new")?.as_str()?.to_string() })
    }
}

/// A publish under way: the outputs it puts in place together, and its entry, which holds each of their trees that
/// is not at its path.
struct Publish {
    entry: PathBuf,
    times: Times,
    places: Vec<Place>,
}

impl Publish {
    /// What the entry's mark says of a publish of `places` with `times`.
    fn record(times: Times, places: &[Place]) -> String {
        // Built by hand: `json!` expands to an `unwrap`, which the never-crash rule refuses.
        let output = |place: &Place| {
            Value::from_iter([("output", Value::from(place.output.to_str())), ("stood", Value::from(place.stood)), ("new", Value::from(place.new.as_str()))])
        };
        let outputs: Vec<Value> = places.iter().map(output).collect();
        Value::from_iter([("stamped", Value::from(times == Times::Now)), ("outputs", Value::from(outputs))]).to_string()
    }

    /// The publish `entry`'s mark records, when it is a record of outputs inside the repository.
    fn read(entry: &Path) -> Result<Option<Self>, String> {
        let recorded = |text: String| {
            let record: Value = serde_json::from_str(&text).ok()?;
            let times = if record.get("stamped")?.as_bool()? { Times::Now } else { Times::Kept };
            let places = record.get("outputs")?.as_array()?.iter().map(Place::read).collect::<Option<Vec<_>>>()?;
            Some(Self { entry: entry.to_path_buf(), times, places })
        };
        Ok(marked(entry)?.and_then(recorded))
    }

    /// Where the entry holds the tree of `place` in `folder`, one of [`NEW`], [`OLD`] and [`WRITTEN`].
    fn tree(&self, folder: &str, place: &Place) -> PathBuf {
        self.entry.join(folder).join(&place.output)
    }

    /// Whether every new tree went in: they leave the entry in order, and the last of them never comes back.
    fn went_in(&self) -> Result<bool, String> {
        self.places.last().map_or(Ok(true), |last| stands(&self.tree(NEW, last)).map(|waits| !waits))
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
        Ok(Staged { entry: self.entry(Kind::Staged, mark, |made| folder_for(&tree_of(made, output)))?, output: output.to_path_buf() })
    }

    /// Put the tree of each of `staged` in place of its output, its files' times as `times` says: every one of
    /// them, or, where one cannot go in, none, as the module's contract says.
    pub(crate) fn publish(&self, staged: Vec<Staged>, times: Times) -> Result<(), String> {
        let publish = self.begun(&staged, times).map_err(|error| format!("{error}; {AS_IT_WAS}"))?;
        for place in &publish.places {
            let at = self.root.join(&place.output);
            let aside = if place.stood { moved(&at, &publish.tree(OLD, place)) } else { Ok(()) };
            if let Err(error) = aside.and_then(|()| moved(&publish.tree(NEW, place), &at)) {
                let (_, mut end) = self.undone(&publish);
                // Each new tree lies in the entry again once its output is back, unless someone removed what lay there.
                let back = publish.places.iter().all(|place| stands(&publish.tree(NEW, place)) == Ok(true));
                if end.is_empty() && back {
                    end.push(AS_IT_WAS.to_string());
                    end.extend(self.settled(&publish).unwrap_or_else(|left| vec![left]));
                } else if end.is_empty() {
                    end.push("a tree of this publish was removed meanwhile, so an output may not stand as it was".to_string());
                }
                return Err(format!("{}: {error}; {}", place.output.display(), end.join("; ")));
            }
        }
        self.ended(&publish)
    }

    /// The publish of `staged`, each tree gathered in the entry that records it, with no output moved yet.
    fn begun(&self, staged: &[Staged], times: Times) -> Result<Publish, String> {
        let place = |new: &Staged| {
            if times == Times::Now {
                stamped_now(&new.tree())?;
            }
            Ok(Place { output: new.output.clone(), stood: stands(&self.root.join(&new.output))?, new: listing(&new.tree())? })
        };
        let named = |new: &Staged| place(new).map_err(|error: String| format!("{}: {error}", new.output.display()));
        let places = staged.iter().map(named).collect::<Result<Vec<_>, _>>()?;
        let gather = |made: &Path| staged.iter().try_for_each(|new| moved(&new.tree(), &made.join(NEW).join(&new.output)));
        Ok(Publish { entry: self.entry(Kind::Publish, &Publish::record(times, &places), gather)?, times, places })
    }

    /// Remove the entry of `publish`, every new tree of which stands in its place.
    fn ended(&self, publish: &Publish) -> Result<(), String> {
        self.discard(&publish.entry).map_err(|error| format!("{error}; {ALL_NEW}"))
    }

    /// Put right what a stopped run left of `publish`, as the module's contract says.
    fn recovered(&self, publish: &Publish) -> Result<(), String> {
        if publish.went_in()? {
            return self.ended(publish);
        }
        if !self.committed(publish)? {
            let (moved, stuck) = self.undone(publish);
            moved.iter().try_for_each(|line| (self.said)(line))?;
            if !stuck.is_empty() {
                return Err(stuck.join("; "));
            }
        }
        self.settled(publish)?.iter().try_for_each(|line| (self.said)(line))
    }

    /// Whether every output of `publish` stands as `HEAD` holds it, and none is missing whose old tree lies in the entry:
    /// an output no commit holds is no change where it is missing.
    fn committed(&self, publish: &Publish) -> Result<bool, String> {
        if !crate::git::is_checkout(&self.root) {
            return Ok(false);
        }
        for place in &publish.places {
            if stands(&publish.tree(OLD, place))? && !listing(&self.root.join(&place.output)).is_ok_and(|held| !held.is_empty()) {
                return Ok(false);
            }
        }
        let outputs: Vec<&str> = publish.places.iter().filter_map(|place| place.output.to_str()).collect();
        Ok(crate::update::differs(&self.root, "HEAD", &outputs)?.iter().all(|changed| crate::layout::ignored(Path::new(changed))))
    }

    /// Put every output of `publish` back that can go back, whatever stops another: a line for each it moved, and one
    /// for each that could not go back, whose trees stay in the entry for the next turn.
    fn undone(&self, publish: &Publish) -> (Vec<String>, Vec<String>) {
        let (mut lines, mut stuck) = (Vec::new(), Vec::new());
        for place in &publish.places {
            match self.back(publish, place) {
                Ok(line) => lines.extend(line),
                Err(error) => stuck.push(format!(
                    "{} could not be put back: {error}; {} stays for the next run to put it back from",
                    place.output.display(),
                    publish.entry.display()
                )),
            }
        }
        (lines, stuck)
    }

    /// Put the output of `place` back as it was before `publish`, and say what that moved, if anything.
    fn back(&self, publish: &Publish, place: &Place) -> Result<Option<String>, String> {
        let (at, new, old) = (self.root.join(&place.output), publish.tree(NEW, place), publish.tree(OLD, place));
        let (waits, aside, stood) = (stands(&new)?, stands(&old)?, stands(&at)?);
        if !aside && (place.stood || waits) {
            return Ok(None);
        }
        if stood {
            // While the new tree lies in the entry, what stands at the path was written there since.
            let out = if waits { publish.tree(WRITTEN, place) } else { new };
            // A rename puts one file over another with no word.
            if stands(&out)? {
                return Err(format!("{} holds what was written there before", out.display()));
            }
            moved(&at, &out)?;
        }
        if aside {
            if publish.times == Times::Now {
                stamped_now(&old)?;
            }
            moved(&old, &at)?;
            return Ok(Some(put_back_line(&place.output)));
        }
        Ok(stood.then(|| format!("removed {}, which a stopped run had put where nothing stood", place.output.display())))
    }

    /// Remove the entry of `publish`, whose outputs are all back, or, where it holds what someone wrote at one of
    /// them since, keep it: a line for each it keeps.
    fn settled(&self, publish: &Publish) -> Result<Vec<String>, String> {
        let mut written = Vec::new();
        for place in &publish.places {
            let new = publish.tree(NEW, place);
            // One that cannot be read is no tree this swap knows, so it is kept.
            if stands(&new)? && listing(&new).ok().as_ref() != Some(&place.new) {
                written.push((place, NEW));
            }
            if stands(&publish.tree(WRITTEN, place))? {
                written.push((place, WRITTEN));
            }
        }
        if written.is_empty() {
            return self.discard(&publish.entry).map(|()| Vec::new());
        }
        let kept = self.renamed(&publish.entry, Kind::Kept)?;
        let line = |(place, folder): &(&Place, &str)| {
            format!("kept what was written at {} meanwhile: {}", place.output.display(), kept.join(folder).join(&place.output).display())
        };
        Ok(written.iter().map(line).collect())
    }

    /// A new entry of `kind` holding `mark` and what `fill` puts in it. It is made under a name no run reads and
    /// renamed to its kind's whole, so no entry is ever seen half made.
    fn entry(&self, kind: Kind, mark: &str, fill: impl FnOnce(&Path) -> Result<(), String>) -> Result<PathBuf, String> {
        let made = crate::scratch::create_in(&self.folder, Kind::Discarded.tag())?;
        fill(&made)?;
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
        entries.sort();
        let left = |entry: &Path, why: &str| (self.said)(&format!("left {} as it is: {why}", entry.display()));
        let strange = "no run of this swap made it";
        for (kind, entry) in entries {
            match kind {
                Some(Kind::Previous) => match marked(&entry)?.map(PathBuf::from).filter(|output| from_root(output)) {
                    Some(output) => {
                        let (at, tree) = (self.root.join(&output), tree_of(&entry, &output));
                        if !stands(&at)? && stands(&tree)? {
                            moved(&tree, &at)?;
                            (self.said)(&put_back_line(&output))?;
                        }
                        self.discard(&entry)?;
                    }
                    None => left(&entry, strange)?,
                },
                Some(Kind::Publish) => match Publish::read(&entry)? {
                    Some(publish) => self.recovered(&publish)?,
                    None => left(&entry, strange)?,
                },
                Some(Kind::Staged | Kind::Discarded) => self.removed(&entry)?,
                Some(Kind::Kept) => left(&entry, "it holds what was written at an output after a run stopped, until someone removes it")?,
                None => left(&entry, strange)?,
            }
        }
        Ok(())
    }
}

/// What a turn says of an old output it put back.
fn put_back_line(output: impl AsRef<Path>) -> String {
    format!("put back {}, which a stopped run had moved aside", output.as_ref().display())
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
/// they are in place. A link is given the time itself, never what it leads to; a tree that is no folder, as an old
/// output may be where someone put a file or a link at its path, holds no file a build read.
fn stamped_now(tree: &Path) -> Result<(), String> {
    let now = fs::FileTimes::new().set_modified(std::time::SystemTime::now());
    let folder = fs::symlink_metadata(tree).map_err(|error| format!("could not read {}: {error}", tree.display()))?.is_dir();
    for file in if folder { crate::bindings::files_under(tree)? } else { Vec::new() } {
        let path = tree.join(file);
        fs::set_times_nofollow(&path, now).map_err(|error| format!("could not set the time of {}: {error}", path.display()))?;
    }
    Ok(())
}

/// What the folder `tree` holds, as a publish's record keeps it to know the tree again: the path, length and time
/// of each file, bar the names no rule counts, which Finder adds to a folder it shows.
fn listing(tree: &Path) -> Result<String, String> {
    use std::os::unix::fs::MetadataExt;
    let line = |file: &PathBuf| {
        let path = tree.join(file);
        let found = fs::symlink_metadata(&path).map_err(|error| format!("could not read {}: {error}", path.display()))?;
        Ok(format!("{} {} {}:{}\n", file.display(), found.len(), found.mtime(), found.mtime_nsec()))
    };
    crate::bindings::files_under(tree)?.iter().filter(|file| !crate::layout::ignored(file)).map(line).collect()
}

/// Whether `path` names a place inside the repository: a path from the root that never climbs out of it.
fn from_root(path: &Path) -> bool {
    path.file_name().is_some() && path.components().all(|part| matches!(part, Component::Normal(_)))
}

/// What `entry`'s mark says. An entry with no mark, or one that is no text, is none the swap made; a mark that is
/// there but cannot be read fails, so an old output is never left aside on a guess.
fn marked(entry: &Path) -> Result<Option<String>, String> {
    let mark = entry.join(MARK);
    match fs::read_to_string(&mark) {
        Ok(text) => Ok(Some(text)),
        Err(error) if matches!(error.kind(), std::io::ErrorKind::NotFound | std::io::ErrorKind::InvalidData | std::io::ErrorKind::IsADirectory) => Ok(None),
        Err(error) => Err(format!("could not read {}: {error}", mark.display())),
    }
}

/// Where an entry of one output holds the tree of `output`.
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

/// Make the folder `path` goes in, when it is missing.
fn folder_for(path: &Path) -> Result<(), String> {
    path.parent().map_or(Ok(()), |parent| fs::create_dir_all(parent).map_err(|error| format!("could not create {}: {error}", parent.display())))
}

/// Rename `from` to `to`, making `to`'s folder when it is missing: one step, so `to` then holds all of
/// `from` and `from` is gone, or nothing changed. Every move of the swap is one of these.
fn moved(from: &Path, to: &Path) -> Result<(), String> {
    #[cfg(test)]
    AT_MOVE.with_borrow_mut(|meanwhile| meanwhile.as_mut().map_or(Ok(()), |meanwhile| meanwhile(from, to)))?;
    folder_for(to)?;
    fs::rename(from, to).map_err(|error| format!("could not move {} to {}: {error}", from.display(), to.display()))
}

/// What a test does in the instant before a rename, handed its two paths: write there, as an editor may, or refuse it.
#[cfg(test)]
type Meanwhile = Box<dyn FnMut(&Path, &Path) -> Result<(), String>>;

#[cfg(test)]
thread_local! {
    static AT_MOVE: std::cell::RefCell<Option<Meanwhile>> = const { std::cell::RefCell::new(None) };
}

/// `run` with `meanwhile` done before each of its renames.
#[cfg(test)]
fn with_meanwhile<T>(meanwhile: impl FnMut(&Path, &Path) -> Result<(), String> + 'static, run: impl FnOnce() -> T) -> T {
    AT_MOVE.set(Some(Box::new(meanwhile)));
    let ended = run();
    AT_MOVE.set(None);
    ended
}

/// `run`, whose every rename after the first `renames` is refused, so it leaves each tree where a run stopped there
/// leaves it.
#[cfg(test)]
fn stopped_after<T>(renames: usize, run: impl FnOnce() -> T) -> T {
    let mut left = renames;
    let refuses = move |_: &Path, _: &Path| {
        left = left.checked_sub(1).ok_or("the run stopped here")?;
        Ok(())
    };
    with_meanwhile(refuses, run)
}

/// Leave the outputs of `staged` as a publish stopped after `moves` of their moves leaves them. The renames before
/// those gather each staged tree and name the entry.
#[cfg(test)]
fn stopped(turn: &Turn, staged: Vec<Staged>, times: Times, moves: usize) {
    stopped_after(staged.len() + 1 + moves, || turn.publish(staged, times)).unwrap_err();
}

/// Leave `output` as a publish stopped once it has moved it aside leaves it: whole in the publish's entry, its
/// path empty, for the next turn to put back.
#[cfg(test)]
pub(crate) fn left_aside(turn: &Turn, output: &Path) {
    let staged = turn.stage(output).unwrap();
    fs::create_dir(staged.tree()).unwrap();
    stopped(turn, vec![staged], Times::Now, 1);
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
        if root.join(OUTPUT).exists() { tree_files(&root.join(OUTPUT)) } else { Vec::new() }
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

    /// The entry of the publish a run left stopped.
    fn pending(root: &Path) -> PathBuf {
        let name = entries(root).into_iter().find(|name| Kind::of(name) == Some(Kind::Publish)).unwrap();
        root.join(FOLDER).join(name)
    }

    /// How a turn is taken, and every line it said but that it waits: a child another test starts in the instant a
    /// turn is let go holds a copy of its lock until the child's own program replaces this one, so a later turn may
    /// truly find it held for that instant.
    fn turn_heard(root: &Path) -> (Result<Turn<'static>, String>, Vec<String>) {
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

    /// A turn that is taken, and what it said ([`turn_heard`]).
    fn turn_saying(root: &Path) -> (Turn<'static>, Vec<String>) {
        let (turn, lines) = turn_heard(root);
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
            let entry = staged.entry.clone();
            assert!(staged.tree().starts_with(&entry) && staged.tree().ends_with("generated"), "{}", staged.tree().display());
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
        stopped(&turn, vec![staged_new(&turn)], Times::Now, 1);
        drop(turn);
        let entry = pending(&root.0);
        let mark = fs::read_to_string(entry.join(MARK)).unwrap();
        for (folder, unreadable) in [(entry.join(OLD), entry.join(OLD).join(OUTPUT)), (root.0.join("gen"), root.0.join(OUTPUT))] {
            let hidden = Withheld::new(folder, 0o600);
            let unread = fs::symlink_metadata(&unreadable).unwrap_err();
            let refused = turn_heard(&root.0).0.map(drop);
            drop(hidden);
            assert_eq!(refused, Err(not_back(OUTPUT, &format!("could not read {}: {unread}", unreadable.display()), &entry)));
            assert_eq!(fs::read_to_string(entry.join(MARK)).unwrap(), mark, "the entry was kept under its own name");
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
        assert_eq!(refused, Err(format!("{OUTPUT}: could not read {}: {unread}; {AS_IT_WAS}", output.display())));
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
        left_aside(&turn, Path::new(OUTPUT));
        drop(turn);
        let mark = pending(&root.0).join(MARK);
        let recorded = fs::read_to_string(&mark).unwrap();
        let hidden = Withheld::new(mark.clone(), 0o000);
        let unread = fs::read_to_string(&mark).unwrap_err();
        let refused = turn_heard(&root.0).0.map(drop);
        drop(hidden);
        assert_eq!(refused, Err(format!("could not read {}: {unread}", mark.display())));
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
        fs::set_permissions(stuck.join(OLD).join(OUTPUT).join("stuck"), fs::Permissions::from_mode(0o755)).unwrap();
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

    /// The outputs the tests of a publish of several put in place together: two whose old files stand, and between
    /// them one at whose path nothing does.
    const OUTPUTS: [&str; 3] = [OUTPUT, "docs/generated", "gen/other/generated"];

    /// How many moves a publish of [`OUTPUTS`] makes: one for each new tree, and one for each old one.
    const MOVES: usize = 5;

    /// How many renames a publish of [`OUTPUTS`] has made once the last new tree is in: each staged tree gathered in
    /// the entry, the entry named, and the moves. One more starts the entry's removal.
    const LAST_IN: usize = OUTPUTS.len() + 1 + MOVES;

    /// Files by path and text.
    type Files = Vec<(String, String)>;

    /// A root holding the old files of [`OUTPUTS`].
    fn with_old_outputs(tag: &str) -> Scratch {
        let root = with_old_output(tag);
        root.write("gen/other/generated/a.txt", "other old a\n");
        root
    }

    /// Every file of `root` outside the swap's folder and git's.
    fn tree_files(root: &Path) -> Files {
        let files = crate::bindings::files_under(root).unwrap();
        let kept = files.iter().filter(|file| !file.starts_with(FOLDER) && !file.starts_with(".git"));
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
    fn all_new() -> Files {
        let mut files: Files = OUTPUTS.iter().map(|output| (format!("{output}/c.txt"), format!("new {output}\n"))).collect();
        files.sort();
        files
    }

    /// A root whose publish of [`OUTPUTS`] with `times` stopped after `moves` of its moves, and what it held before that.
    fn stopped_publish(tag: &str, times: Times, moves: usize) -> (Scratch, Files) {
        let root = with_old_outputs(tag);
        let before = tree_files(&root.0);
        let (turn, _) = turn_saying(&root.0);
        stopped(&turn, all_staged(&turn), times, moves);
        drop(turn);
        (root, before)
    }

    /// What a turn says of `output`, which `why` keeps from going back from `entry`.
    fn not_back(output: &str, why: &str, entry: &Path) -> String {
        format!("{output} could not be put back: {why}; {} stays for the next run to put it back from", entry.display())
    }

    /// The path a turn said it kept what was written at `output` under, and what lies there.
    fn kept_tree(lines: &[String], output: &str) -> (PathBuf, Files) {
        let kept = lines.iter().find_map(|line| line.strip_prefix(&format!("kept what was written at {output} meanwhile: ")));
        let kept = PathBuf::from(kept.unwrap_or_else(|| panic!("no line names what was written at {output}: {lines:?}")));
        let files = tree_files(&kept).into_iter().map(|(file, text)| (format!("{output}/{file}"), text)).collect();
        (kept, files)
    }

    /// Do what `since` says in `root`, whose outputs a turn is to leave as `whole` holds them, answering what the
    /// turn must leave now and what it must keep: an output that already stood so stays as it now is, and any
    /// other is left as `whole` holds it, with what was written there kept.
    fn done_since(root: &Scratch, since: Option<(&str, bool)>, whole: Files) -> (Files, Option<Files>) {
        let Some((output, writes)) = since else { return (whole, None) };
        let split = |files: Files| files.into_iter().partition::<Files, _>(|(file, _)| Path::new(file).starts_with(output));
        let ((at_the_stop, _), (as_left, others)) = (split(tree_files(&root.0)), split(whole.clone()));
        if writes {
            root.write(&format!("{output}/since.txt"), "written since\n");
        } else if root.0.join(output).exists() {
            fs::remove_dir_all(root.0.join(output)).unwrap();
        }
        let (now, _) = split(tree_files(&root.0));
        if at_the_stop != as_left {
            return (whole, writes.then_some(now));
        }
        let mut left = [now, others].concat();
        left.sort();
        (left, None)
    }

    /// Stop a publish of [`OUTPUTS`] after `publish` of its renames, and the turn that puts that right after `turn` of its
    /// own, with `since` done `early`, before that turn, or else after it: check what the next turn leaves, and
    /// answer whether the one before it was stopped.
    fn stopped_twice(publish: usize, turn: usize, since: Option<(&str, bool)>, early: bool) -> bool {
        let stop = format!("stopped after {publish} renames, its turn after {turn}, and {since:?} done, early: {early}");
        let root = with_old_outputs("swap-stops");
        let before = tree_files(&root.0);
        let (first, _) = turn_saying(&root.0);
        let staged = all_staged(&first);
        let published = stopped_after(publish, || first.publish(staged, Times::Now));
        drop(first);
        let (all_in, whole) = if publish < LAST_IN { (false, before) } else { (true, all_new()) };
        assert_eq!((tree_files(&root.0) == all_new(), published.is_ok()), (all_in, publish > LAST_IN), "{stop}: {published:?}");
        assert_eq!(published.is_err_and(|error| error.ends_with(ALL_NEW)), publish == LAST_IN, "{stop}: it says that every new output stands");
        let (mut left, mut written) = done_since(&root, since.filter(|_| early), whole);
        let (taken, first) = stopped_after(turn, || turn_heard(&root.0));
        let again = taken.map(drop).is_err();
        if !early {
            (left, written) = done_since(&root, since, left);
        }
        let lines = [first, turn_saying(&root.0).1].concat();
        assert_eq!(tree_files(&root.0), left, "{stop}");
        let named: Vec<_> = entries(&root.0).iter().map(|entry| root.0.join(FOLDER).join(entry)).collect();
        assert_eq!(named.len(), usize::from(written.is_some()), "{stop}: {named:?} for {written:?}");
        assert_eq!(lines.iter().filter(|line| line.starts_with("kept ")).count(), named.len(), "{stop}: {lines:?}");
        if let (Some(written), Some((output, _)), [entry]) = (written, since, named.as_slice()) {
            let (at, files) = kept_tree(&lines, output);
            assert_eq!((at.starts_with(entry), files), (true, written), "{stop}: {}", at.display());
        }
        let still = |entry: &PathBuf| {
            format!("left {} as it is: it holds what was written at an output after a run stopped, until someone removes it", entry.display())
        };
        assert_eq!(turn_saying(&root.0).1, named.iter().map(still).collect::<Vec<_>>(), "{stop}: each later turn");
        assert_eq!(tree_files(&root.0), left, "{stop}: each later turn");
        again
    }

    /// Whichever rename a run stops at, of a publish and of the turn that puts it right, and whatever someone does
    /// to one output meanwhile, the next turn leaves the outputs of one run: every new one once the last had gone
    /// in, and else every one as it was before the publish. What was done to an output that stood so already
    /// stands, and what was written at any other is kept whole, and named by that turn and each later one until
    /// someone removes it: no outcome is a mix, and none loses what someone wrote.
    #[test]
    fn a_stop_at_any_rename_leaves_the_outputs_of_one_run_and_keeps_what_was_written_since() {
        let done = OUTPUTS.into_iter().flat_map(|output| [(output, true), (output, false)]).map(Some);
        let since: Vec<_> = std::iter::once(None).chain(done).collect();
        let mut longest = 0;
        for publish in 0..=LAST_IN + 1 {
            for turn in 0.. {
                // Every case runs, whichever of them the turn was stopped in.
                let stopped = |since: &Option<_>| [true, false].map(|early| stopped_twice(publish, turn, *since, early)).contains(&true);
                if since.iter().filter(|since| stopped(since)).count() == 0 {
                    longest = longest.max(turn);
                    break;
                }
            }
        }
        // The last new tree never went in, so all the moves but its own are undone; one tree written since moves out
        // of an empty path; and the entry is renamed.
        assert_eq!(longest, MOVES - 1 + 1 + 1, "a turn was stopped at each rename it makes");
    }

    /// Every file that goes back takes the present as its time where the publish gave its files that, so a build made
    /// from the new ones, however long after the stop, never reads as newer than the files it was not made from: one
    /// that goes back in place of a new one, one whose new one was deleted once it had been built from, and one
    /// that lay aside. A publish that kept its files' times keeps them here too.
    #[test]
    fn every_old_output_that_goes_back_is_newer_than_a_build_from_the_new_ones() {
        let epoch = std::time::SystemTime::UNIX_EPOCH;
        for (times, deleted) in [(Times::Now, false), (Times::Now, true), (Times::Kept, false), (Times::Kept, true)] {
            let root = with_old_outputs("swap-back-stamped");
            let files = ["gen/generated/nested/b.txt", "gen/other/generated/a.txt"].map(|file| root.0.join(file));
            for file in &files {
                File::open(file).unwrap().set_modified(epoch).unwrap();
            }
            let (turn, _) = turn_saying(&root.0);
            stopped(&turn, all_staged(&turn), times, MOVES - 1);
            drop(turn);
            let built = std::time::SystemTime::now();
            if deleted {
                fs::remove_dir_all(root.0.join(OUTPUT)).unwrap();
            }
            turn_saying(&root.0);
            for file in &files {
                let back = fs::metadata(file).unwrap().modified().unwrap();
                assert!(
                    if times == Times::Now { back >= built } else { back == epoch },
                    "{times:?}, deleted: {deleted}: {} went back at {back:?}",
                    file.display()
                );
            }
        }
    }

    /// A tree is known again by its files' paths, lengths and times: one file written again, longer or at another
    /// time, one more or one fewer is another tree, and Finder's file is no difference.
    #[test]
    fn a_tree_is_known_again_by_its_files_paths_lengths_and_times() {
        let root = with_old_output("swap-listing");
        let output = root.0.join(OUTPUT);
        let file = output.join("a.txt");
        let written = |text: &str, time: std::time::SystemTime| {
            fs::write(&file, text).unwrap();
            File::open(&file).unwrap().set_modified(time).unwrap();
            listing(&output).unwrap()
        };
        let (epoch, later) = (std::time::SystemTime::UNIX_EPOCH, std::time::SystemTime::UNIX_EPOCH + Duration::from_nanos(1));
        let first = written("old a\n", epoch);
        assert_ne!(written("longer\n", epoch), first, "another length");
        assert_ne!(written("old a\n", later), first, "another time");
        assert_eq!(written("old a\n", epoch), first);
        root.write("gen/generated/nested/.DS_Store", "Finder's\n");
        assert_eq!(listing(&output).unwrap(), first, "Finder's file");
        root.write("gen/generated/nested/c.txt", "one more\n");
        assert_ne!(listing(&output).unwrap(), first, "one more file");
        fs::remove_dir_all(output.join("nested")).unwrap();
        assert_ne!(listing(&output).unwrap(), first, "one fewer");
    }

    /// What is compared is the tree that moved, never the one that stood at the path before: a file written there in
    /// the very instant before the move is kept with the rest.
    #[test]
    fn what_is_written_in_the_instant_before_a_move_is_kept() {
        let (root, before) = stopped_publish("swap-instant", Times::Now, 2);
        let at = root.0.join(OUTPUT);
        let edits = move |from: &Path, _: &Path| {
            if from == at {
                fs::write(from.join("instant.txt"), "in that instant\n").unwrap();
            }
            Ok(())
        };
        let (_, lines) = with_meanwhile(edits, || turn_saying(&root.0));
        assert_eq!(tree_files(&root.0), before);
        let written = [("gen/generated/c.txt", "new gen/generated\n"), ("gen/generated/instant.txt", "in that instant\n")];
        assert_eq!(kept_tree(&lines, OUTPUT).1, written.map(|(file, text)| (file.to_string(), text.to_string())));
    }

    /// A second file written at one path, once a stopped turn has moved the first into the entry, is never put over it:
    /// the turn fails naming the output until one of the two is taken away.
    #[test]
    fn a_second_file_written_at_one_path_is_never_put_over_the_first() {
        let (root, ..) = stopped_publish("swap-written-twice", Times::Now, 1);
        let kept = pending(&root.0).join(WRITTEN).join(OUTPUT);
        root.write(OUTPUT, "first\n");
        assert!(stopped_after(1, || turn_heard(&root.0)).0.is_err());
        root.write(OUTPUT, "second\n");
        let why = format!("{} holds what was written there before", kept.display());
        assert_eq!(turn_heard(&root.0).0.map(drop), Err(not_back(OUTPUT, &why, &pending(&root.0))));
        assert_eq!([root.0.join(OUTPUT), kept].map(|file| fs::read_to_string(file).unwrap()), ["second\n", "first\n"]);
    }

    /// What stood at an output's path goes back whatever it was, here where someone had put a link, a file and a folder
    /// of links. No file a link leads to is given a time: it is none of the output's.
    #[test]
    fn whatever_stood_at_an_output_s_path_goes_back() {
        use std::os::unix::fs::symlink;
        let theirs = with_old_output("swap-theirs");
        let file = theirs.0.join("gen/generated/a.txt");
        let given = fs::metadata(&file).unwrap().modified().unwrap();
        let root = Scratch::new("swap-whatever");
        root.write("docs/generated", "a file\n");
        root.mkdir("gen/other/generated");
        let nowhere = Path::new("nowhere");
        for (at, to) in
            [(OUTPUT, nowhere), ("gen/other/generated/folder", &theirs.0), ("gen/other/generated/file", &file), ("gen/other/generated/lost", nowhere)]
        {
            symlink(to, root.0.join(at)).unwrap();
        }
        let before = crate::bindings::files_under(&root.0).unwrap();
        let (turn, _) = turn_saying(&root.0);
        stopped(&turn, all_staged(&turn), Times::Now, 5);
        drop(turn);
        assert_eq!(turn_saying(&root.0).1, OUTPUTS.map(put_back_line));
        assert_eq!(crate::bindings::files_under(&root.0).unwrap(), before);
        assert_eq!(fs::metadata(&file).unwrap().modified().unwrap(), given);
    }

    /// A scratch root the swap can ask git of, with nothing committed yet.
    fn checkout(tag: &str) -> Scratch {
        let root = Scratch::new(tag);
        root.write(".gitignore", format!("/{FOLDER}/\n"));
        crate::update::put_back_in(&root);
        root
    }

    /// Where git has made every output `HEAD`'s since the stop, here at another commit than the publish began from, the
    /// next turn puts nothing back over them and says nothing, and Finder's file is no difference. What someone wrote
    /// and a stopped turn had moved into the entry is kept all the same.
    #[test]
    fn outputs_git_made_one_commit_s_since_the_stop_stay_so() {
        for (moves, written) in [(2, false), (4, false), (4, true)] {
            let root = checkout("swap-git");
            for output in OUTPUTS {
                root.write(&format!("{output}/a.txt"), "another commit's\n");
            }
            crate::git::committed(&root.0);
            let other = tree_files(&root.0);
            fs::remove_dir_all(root.0.join("docs")).unwrap();
            root.write("gen/generated/a.txt", "old a\n");
            root.write("gen/other/generated/a.txt", "other old a\n");
            crate::git::commit_all(&root.0, "the old outputs");
            let (turn, _) = turn_saying(&root.0);
            stopped(&turn, all_staged(&turn), Times::Now, moves);
            drop(turn);
            if written {
                root.write("gen/generated/since.txt", "written since\n");
                assert!(stopped_after(1, || turn_heard(&root.0)).0.is_err());
            }
            crate::git::output(&root.0, &["checkout", "-q", "-f", "HEAD~1"]).unwrap();
            crate::git::output(&root.0, &["clean", "-q", "-f", "-d"]).unwrap();
            root.write("gen/other/generated/.DS_Store", "Finder's\n");
            let (_, lines) = turn_saying(&root.0);
            fs::remove_file(root.0.join("gen/other/generated/.DS_Store")).unwrap();
            assert_eq!(tree_files(&root.0), other, "stopped after {moves} moves, written since: {written}");
            assert_eq!([lines.len(), entries(&root.0).len()], [usize::from(written); 2], "stopped after {moves} moves: {lines:?}");
            let since = ("gen/generated/since.txt".to_string(), "written since\n".to_string());
            assert!(!written || kept_tree(&lines, OUTPUT).1.contains(&since), "{lines:?}");
        }
    }

    /// Every output goes back while one is not as `HEAD` holds it, though the new trees of the others are, and git names
    /// no change: where it holds a change to a file the index marks, and where no commit holds it and it is missing
    /// while its old tree lies in the entry.
    #[test]
    fn an_old_output_git_names_no_change_of_goes_back_with_the_others() {
        for (moves, marked) in [(4, true), (5, false)] {
            let root = checkout("swap-git-unnamed");
            for output in &OUTPUTS[..if marked { 3 } else { 2 }] {
                root.write(&format!("{output}/c.txt"), format!("new {output}\n"));
            }
            crate::git::committed(&root.0);
            if marked {
                crate::git::output(&root.0, &["update-index", "--skip-worktree", "gen/other/generated/c.txt"]).unwrap();
            }
            for output in OUTPUTS {
                root.write(&format!("{output}/c.txt"), "old\n");
            }
            let before = tree_files(&root.0);
            let (turn, _) = turn_saying(&root.0);
            stopped(&turn, all_staged(&turn), Times::Now, moves);
            drop(turn);
            let reached = OUTPUTS[..moves.div_ceil(2)].iter().map(put_back_line).collect();
            assert_eq!((turn_saying(&root.0).1, tree_files(&root.0)), (reached, before), "stopped after {moves} moves");
        }
    }

    /// Move the output of `root` at `output` aside as an `xtask` that puts its outputs in one at a time does.
    fn aside_alone(root: &Scratch, output: &str) {
        let entry = format!("{FOLDER}/{}", crate::scratch::name("previous"));
        root.write(&format!("{entry}/output"), output);
        root.mkdir(&format!("{entry}/tree"));
        fs::rename(root.0.join(output), root.0.join(&entry).join("tree/generated")).unwrap();
    }

    /// An old output moved aside by the `xtask` of a commit that puts its outputs in one at a time goes back where
    /// nothing stands at its path, and is removed where something does, as that one's own next turn does; and one it
    /// moved aside over a stopped publish's goes back before that publish does, so nothing is taken for written
    /// since. Neither the entry of a publish nor a kept one has a name that `xtask` knows, so it leaves both.
    #[test]
    fn an_entry_of_another_commit_s_xtask_is_put_back_as_that_one_does() {
        let root = with_old_output("swap-other-version");
        aside_alone(&root, OUTPUT);
        assert_eq!(turn_saying(&root.0).1, [put_back_line(OUTPUT)]);
        assert_eq!((output_files(&root.0), entries(&root.0)), (old_files(), Vec::new()));
        aside_alone(&root, OUTPUT);
        root.write("gen/generated/c.txt", "new c\n");
        assert_eq!(turn_saying(&root.0).1, Vec::<String>::new());
        assert_eq!((output_files(&root.0), entries(&root.0)), (new_files(), Vec::new()));

        let (root, before) = stopped_publish("swap-other-version-over", Times::Now, 2);
        aside_alone(&root, OUTPUT);
        assert_eq!(turn_saying(&root.0).1, [put_back_line(OUTPUT), put_back_line(OUTPUT)]);
        assert_eq!((tree_files(&root.0), entries(&root.0)), (before, Vec::new()));
        for kind in [Kind::Publish, Kind::Kept] {
            assert!(!["staged", "previous", "discarded"].contains(&kind.tag()), "{kind:?} would be read by an xtask that does not know it");
        }
    }

    /// The next turn reads only what a run of the swap made: a name it never gives, as a later format's would be,
    /// and an entry with no mark, or one whose mark is no path inside the repository or no record of such, are each
    /// left as they are and named, never removed and never put in place, even where the output's path is empty.
    #[test]
    fn a_turn_leaves_every_name_it_did_not_make_as_it_is() {
        let root = Scratch::new("swap-strangers");
        let climbs = "../gen/generated";
        let climbing = Publish::record(Times::Now, &[Place { output: PathBuf::from(climbs), stood: true, new: String::new() }]);
        let mut left = vec![format!("{FOLDER}/someone-elses"), format!("{FOLDER}/{}", crate::scratch::name("publish2"))];
        for (kind, mark) in [
            (Kind::Previous, None),
            (Kind::Previous, Some(climbs)),
            (Kind::Publish, None),
            (Kind::Publish, Some(OUTPUT)),
            (Kind::Publish, Some(climbing.as_str())),
        ] {
            let entry = format!("{FOLDER}/{}", crate::scratch::name(kind.tag()));
            if let Some(mark) = mark {
                root.write(&format!("{entry}/{MARK}"), mark);
            }
            left.push(entry);
        }
        let strangers: Vec<String> =
            left.iter().flat_map(|entry| [format!("{entry}/{TREE}/generated/a.txt"), format!("{entry}/{OLD}/{OUTPUT}/a.txt")]).collect();
        for stranger in &strangers {
            root.write(stranger, "not the swap's\n");
        }
        let (_turn, mut lines) = turn_saying(&root.0);
        for stranger in &strangers {
            assert_eq!(fs::read_to_string(root.0.join(stranger)).unwrap(), "not the swap's\n", "{stranger}");
        }
        let mut left: Vec<String> = left.iter().map(|entry| format!("left {} as it is: no run of this swap made it", root.0.join(entry).display())).collect();
        lines.sort();
        left.sort();
        assert_eq!(lines, left);
        assert_eq!(output_files(&root.0), vec![], "nothing it did not make was put in place");
    }

    /// A publish that cannot end leaves every output as it was before it, the ones already in place included, and no
    /// entry, and names the output that could not go in and says so: where that output's folder takes no change,
    /// so its old tree cannot be moved aside; and where someone makes one at its path in the instant it is empty,
    /// which is kept and named too.
    #[test]
    fn a_publish_that_fails_part_way_puts_every_output_back() {
        let last = "gen/other/generated";
        let failing = |tag: &str, publish: &dyn Fn(&Scratch, &Turn, Vec<Staged>) -> Result<(), String>| {
            let root = with_old_outputs(tag);
            let before = tree_files(&root.0);
            let (turn, _) = turn_saying(&root.0);
            let failed = publish(&root, &turn, all_staged(&turn)).unwrap_err();
            assert_eq!(tree_files(&root.0), before, "{failed}");
            (root, failed)
        };
        let (root, failed) = failing("swap-not-aside", &|root, turn, staged| {
            let _closed = Withheld::new(root.0.join("gen/other"), 0o500);
            turn.publish(staged, Times::Now)
        });
        assert!(failed.starts_with(&format!("{last}: could not move {} to ", root.0.join(last).display())), "{failed}");
        assert!(failed.ends_with(&format!("; {AS_IT_WAS}")), "{failed}");
        assert_eq!(entries(&root.0), Vec::<String>::new());

        let (_root, failed) = failing("swap-filled", &|root, turn, staged| {
            let at = root.0.join(last);
            let fills = move |from: &Path, to: &Path| {
                if to == at && from.iter().any(|part| part == NEW) {
                    fs::create_dir(to).unwrap();
                    fs::write(to.join("instant.txt"), "in that instant\n").unwrap();
                }
                Ok(())
            };
            with_meanwhile(fills, || turn.publish(staged, Times::Now))
        });
        let (why, kept) = failed.split_once(&format!("; {AS_IT_WAS}; ")).unwrap();
        assert!(why.starts_with(&format!("{last}: could not move ")), "{why}");
        assert_eq!(kept_tree(&[kept.to_string()], last).1, [(format!("{last}/instant.txt"), "in that instant\n".to_string())]);
    }

    /// Whoever removes a publish's entry on its way takes the old outputs in it: the failed run never says that all stand.
    #[test]
    fn a_publish_whose_entry_was_removed_says_an_output_may_not_stand_as_it_was() {
        for reached in OUTPUTS {
            let root = with_old_outputs("swap-entry-removed");
            let (turn, _) = turn_saying(&root.0);
            let (folder, at, staged) = (root.0.join(FOLDER), root.0.join(reached), all_staged(&turn));
            let removes = move |_: &Path, to: &Path| if *to == at { fs::remove_dir_all(&folder).map_err(|error| error.to_string()) } else { Ok(()) };
            let failed = with_meanwhile(removes, || turn.publish(staged, Times::Now)).unwrap_err();
            let words = "; a tree of this publish was removed meanwhile, so an output may not stand as it was";
            assert!(failed.starts_with(&format!("{reached}: could not move ")) && failed.ends_with(words), "{failed}");
        }
    }

    /// Where an output cannot go back, in the run that failed or in the next turn, it is named with the entry that
    /// stays, and never does the run say that every output stands as it was; the others go back all the same, and the
    /// turn after puts it back once it can.
    #[test]
    fn an_output_that_cannot_go_back_is_named_and_put_back_by_the_next_turn() {
        let (root, before) = stopped_publish("swap-not-back", Times::Now, MOVES - 1);
        let (entry, last) = (pending(&root.0), "gen/other/generated");
        let closed = Withheld::new(root.0.join("gen"), 0o500);
        let (refused, lines) = turn_heard(&root.0);
        drop(closed);
        let why = format!("could not move {} to {}: Permission denied (os error 13)", root.0.join(OUTPUT).display(), entry.join(NEW).join(OUTPUT).display());
        assert_eq!(refused.map(drop), Err(not_back(OUTPUT, &why, &entry)));
        assert_eq!(lines, ["removed docs/generated, which a stopped run had put where nothing stood".to_string(), put_back_line(last)]);
        let (turn, lines) = turn_saying(&root.0);
        assert_eq!((lines, tree_files(&root.0), entries(&root.0)), (vec![put_back_line(OUTPUT)], before, Vec::new()));
        let (at, staged) = (root.0.join(last), all_staged(&turn));
        let refuses = move |from: &Path, to: &Path| if *to == at || from.iter().any(|part| part == OLD) { Err("refused".to_string()) } else { Ok(()) };
        let failed = with_meanwhile(refuses, || turn.publish(staged, Times::Now)).unwrap_err();
        let stuck = [OUTPUT, last].map(|output| not_back(output, "refused", &pending(&root.0))).join("; ");
        assert_eq!(failed, format!("{last}: refused; {stuck}"));
    }
}
