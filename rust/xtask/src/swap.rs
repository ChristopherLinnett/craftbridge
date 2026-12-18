//! Putting an output `cargo xtask` writes in place: each generator's folder (`crate::generate`), the
//! XCFramework the Swift package links (`crate::xcframework`), and what an update puts back as it was
//! before it moved the pin (`crate::update`) go in through this one swap. This is the contract a stopped
//! run leaves, in the order a run meets it.
//!
//! 1. [`Turn::take`] waits for the checkout's turn, the system's lock on [`FOLDER`], so two runs in one
//!    checkout never publish at once, and holds it until the run drops it after its last swap. Holding it,
//!    and before anything is staged, it puts back what a stopped run left there (below).
//! 2. [`Turn::stage`] makes a fresh entry in [`FOLDER`] for one output, and the writer writes the new output
//!    at [`Staged::tree`], a path no other run is given: a process a stopped run left behind, writing where
//!    that run told it to, never writes into a later run's entry or into an output.
//! 3. [`Turn::publish`] moves the output aside into an entry of its own, moves the staged tree into its
//!    place, and only then removes the old one. Each move is one rename, so a stop at any moment leaves the
//!    new output in place, or the old one, which between the two moves stands whole in its entry while the
//!    output's own path is empty. A publish whose second move fails moves the old output back before it
//!    fails; where that move fails too, the old output stays whole in its entry for the next turn to put back.
//!    A file put over a file goes in with one rename instead, which replaces it whole, so it is never
//!    missing. [`Turn::remove`] takes an output out by the first move, then removes its entry.
//! 4. Before an update moves the pin, [`Turn::keep`] copies every output it may write, whole, into an entry
//!    that names them all. The entry stays until the update's regeneration has ended well ([`Turn::release`])
//!    or every output stands as kept again ([`Turn::restore`], which puts each back by 2 and 3). So a run
//!    stopped at any moment before then leaves the entry, and the next turn puts all of it back before
//!    anything else: the pin and what is generated from it come back together.
//!
//! Everything a run keeps lies in [`FOLDER`], inside the checkout and outside Cargo's build folder
//! `rust/target`, which `cargo clean` empties and which may sit on another filesystem. The root `.gitignore`
//! ignores it, so a stopped run leaves nothing git would add and nothing the gate's rules read. Each move is
//! a rename, which holds only within one filesystem: the swap assumes that [`FOLDER`] and every output lie on
//! the checkout's own, as they do unless a folder inside the checkout is mounted from elsewhere. Where one
//! is, the first move across fails (`EXDEV`), naming both paths, before the output has moved.
//!
//! An entry's name says what it is, and the `output` file in it names the output it belongs to, as a path
//! from the root, or a kept entry's outputs, one a line. Putting back reads only those: a kept entry is put
//! back as [`Turn::restore`] does, and where an output cannot be, the turn fails naming the entry, which stays
//! for the turn after; an output moved aside goes back to its path when nothing
//! stands there, and is removed otherwise; one where it cannot be read whether something stands there, at
//! its path or in its entry, or which output its mark names, is kept as it is and the turn fails naming it; a staged entry, and one a run
//! was removing, is removed; any other name is left as it is and named. A `generate --check` repairs
//! nothing: after a stop between the two moves it fails on the files missing until the next run that writes
//! puts the output back.

use std::fs::{self, File};
use std::path::{Component, Path, PathBuf};

/// The folder the swap keeps everything in, as a path from the root, which the root `.gitignore` ignores.
pub(crate) const FOLDER: &str = "rust/.xtask-swap";

/// What a turn says before it waits for the turn another run holds, so the wait shows in the run's log.
pub(crate) const WAITING: &str = "another run in this checkout holds its turn to publish: waiting for it";

/// The file in an entry naming the output it belongs to.
const MARK: &str = "output";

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
    /// The outputs an update kept whole before it moved the pin.
    Kept,
    /// An entry being made or being removed, which no run reads.
    Discarded,
}

impl Kind {
    const ALL: [Kind; 4] = [Kind::Staged, Kind::Previous, Kind::Kept, Kind::Discarded];

    fn tag(self) -> &'static str {
        match self {
            Kind::Staged => "staged",
            Kind::Previous => "previous",
            Kind::Kept => "kept",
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

/// The checkout's turn to publish, held until it is dropped.
pub(crate) struct Turn {
    root: PathBuf,
    folder: PathBuf,
    _held: File,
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

/// What an update kept before it moved the pin ([`Turn::keep`]): an entry that stays until [`Turn::release`]
/// or [`Turn::restore`] takes it out, the one record of what to put back.
pub(crate) struct Kept(PathBuf);

impl Kept {
    /// Where the entry lies.
    pub(crate) fn entry(&self) -> &Path {
        &self.0
    }

    /// Where `output` is kept; nothing stands there when the tree held nothing at it.
    pub(crate) fn copy_of(&self, output: &str) -> PathBuf {
        kept_at(&self.0, Path::new(output))
    }
}

impl Turn {
    /// Wait for the checkout's turn and put back what a stopped run left. `said` hears each line the turn
    /// has to say: that it waits for another run's turn, before it waits, and each entry it puts back or
    /// leaves; a line it cannot say fails the turn.
    pub(crate) fn take(root: &Path, said: &dyn Fn(&str) -> Result<(), String>) -> Result<Self, String> {
        let folder = root.join(FOLDER);
        fs::create_dir_all(&folder).map_err(|error| format!("could not create {}: {error}", folder.display()))?;
        if crate::filelock::held(&folder)? {
            said(WAITING)?;
        }
        let turn = Self { _held: crate::filelock::hold(&folder)?, root: root.to_path_buf(), folder };
        turn.put_back(said)?;
        Ok(turn)
    }

    /// A fresh entry for `output`, a path from the root.
    pub(crate) fn stage(&self, output: &Path) -> Result<Staged, String> {
        Ok(Staged { entry: self.entry(Kind::Staged, &[output], &|_| Ok(()))?, output: output.to_path_buf() })
    }

    /// Keep `outputs`, paths from the root, whole as they stand, in an entry the next turn puts back should
    /// this run stop before [`Turn::release`] or [`Turn::restore`] takes it out.
    pub(crate) fn keep(&self, outputs: &[&str]) -> Result<Kept, String> {
        let outputs: Vec<&Path> = outputs.iter().map(Path::new).collect();
        let fill = |tree: &Path| {
            outputs.iter().try_for_each(|output| {
                let at = self.root.join(output);
                let kept = if stands(&at)? { copied(&at, &tree.join(output)) } else { Ok(()) };
                kept.map_err(|error| format!("could not keep {}: {error}", output.display()))
            })
        };
        self.entry(Kind::Kept, &outputs, &fill).map(Kept)
    }

    /// The run that kept `kept` has ended its regeneration well, so the outputs stay as they stand and the
    /// entry goes, by the one rename that takes it out of every turn's reading.
    pub(crate) fn release(&self, kept: &Kept) -> Result<(), String> {
        self.discard(&kept.0)
    }

    /// Make each output `kept` holds stand as it was kept, byte for byte, through the swap: staged whole and
    /// published, or taken out where the tree held nothing. The outputs put back, and each that could not be,
    /// with why, in the order they were kept. The entry goes only once every output stands as kept, so where
    /// one does not, it stays for the next turn to put back.
    pub(crate) fn restore(&self, kept: &Kept) -> (Vec<String>, Vec<String>) {
        match marked(&kept.0) {
            Ok(Some(outputs)) => self.restored(&kept.0, &outputs),
            Ok(None) => (Vec::new(), vec![format!("{} names no output", kept.0.display())]),
            Err(error) => (Vec::new(), vec![error]),
        }
    }

    /// [`Turn::restore`] of `entry`, which keeps `outputs`.
    fn restored(&self, entry: &Path, outputs: &[PathBuf]) -> (Vec<String>, Vec<String>) {
        let (mut put, mut failed) = (Vec::new(), Vec::new());
        for output in outputs {
            let (copy, at) = (kept_at(entry, output), self.root.join(output));
            // One whose state cannot be read is put back too, since nothing says it is as it was.
            if same(&copy, &at).unwrap_or(false) {
                continue;
            }
            let back = match stands(&copy) {
                Ok(false) => self.remove(output),
                Ok(true) => self.stage(output).and_then(|staged| {
                    copied(&copy, &staged.tree())?;
                    self.publish(staged)
                }),
                Err(error) => Err(error),
            };
            match back {
                Ok(()) => put.push(output.display().to_string()),
                Err(error) => failed.push(format!("{} ({error})", output.display())),
            }
        }
        if failed.is_empty()
            && let Err(error) = self.discard(entry)
        {
            failed.push(error);
        }
        (put, failed)
    }

    /// Put `staged`'s tree in place of its output, keeping the old output aside until the new one stands.
    pub(crate) fn publish(&self, staged: Staged) -> Result<(), String> {
        let at = self.root.join(&staged.output);
        let file = |path: &Path| standing(path).map(|metadata| metadata.is_some_and(|metadata| metadata.is_file()));
        if file(&staged.tree())? && file(&at)? {
            // The output is never missing, as it is between the two moves below: `rust/Cargo.toml` missing
            // for that instant would leave no `cargo xtask` able to build and put it back.
            return moved(&staged.tree(), &at);
        }
        let previous = self.aside(&staged.output)?;
        if let Err(failed) = moved(&staged.tree(), &at) {
            // The new output did not go in, so the old one goes back; where it cannot, it stays whole in its
            // entry, which the next turn puts back, and the output's path is empty until then.
            return Err(match previous {
                None => failed,
                Some(previous) => match moved(&tree_of(&previous, &staged.output), &at) {
                    Ok(()) => match self.discard(&previous) {
                        Ok(()) => failed,
                        Err(left) => format!("{failed}; {left}"),
                    },
                    Err(stuck) => format!("{failed}; the old output stays in {} for the next run to put back: {stuck}", previous.display()),
                },
            });
        }
        previous.map_or(Ok(()), |previous| self.discard(&previous))
    }

    /// Take whatever stands at `output` out, as a publish takes an old output out: moved aside into an entry
    /// of its own, then removed, so a stop leaves it gone or for the next turn to put back whole.
    pub(crate) fn remove(&self, output: &Path) -> Result<(), String> {
        self.aside(output)?.map_or(Ok(()), |previous| self.discard(&previous))
    }

    /// Move whatever stands at `output` into a new entry marked as its previous one.
    fn aside(&self, output: &Path) -> Result<Option<PathBuf>, String> {
        let at = self.root.join(output);
        if !stands(&at)? {
            return Ok(None);
        }
        let entry = self.entry(Kind::Previous, &[output], &|_| Ok(()))?;
        moved(&at, &tree_of(&entry, output))?;
        Ok(Some(entry))
    }

    /// A new entry of `kind` for `outputs`, holding its mark and the folder for its tree, which `fill` writes.
    /// It is made under a name no run reads and renamed to its kind's whole, so no entry is ever seen half
    /// made.
    fn entry(&self, kind: Kind, outputs: &[&Path], fill: &dyn Fn(&Path) -> Result<(), String>) -> Result<PathBuf, String> {
        // A line break inside a path would read back as two outputs.
        let marks = outputs
            .iter()
            .map(|output| {
                output
                    .to_str()
                    .filter(|text| from_root(output) && !text.contains('\n'))
                    .ok_or_else(|| format!("{} is no path inside the repository", output.display()))
            })
            .collect::<Result<Vec<&str>, _>>()?;
        let made = crate::scratch::create_in(&self.folder, Kind::Discarded.tag())?;
        fs::create_dir(made.join(TREE)).map_err(|error| format!("could not create {}: {error}", made.join(TREE).display()))?;
        fs::write(made.join(MARK), marks.join("\n")).map_err(|error| format!("could not write {}: {error}", made.join(MARK).display()))?;
        fill(&made.join(TREE))?;
        self.renamed(&made, kind)
    }

    /// `entry` renamed to a fresh name of `kind`, in one step.
    fn renamed(&self, entry: &Path, kind: Kind) -> Result<PathBuf, String> {
        let named = self.folder.join(crate::scratch::name(kind.tag()));
        moved(entry, &named)?;
        Ok(named)
    }

    /// Remove `entry`, first renamed so no run reads what is left of it: the rename takes it out, and a removal
    /// that stops or fails leaves a discarded entry, which the next turn removes.
    fn discard(&self, entry: &Path) -> Result<(), String> {
        let doomed = self.renamed(entry, Kind::Discarded)?;
        let _ = fs::remove_dir_all(&doomed);
        Ok(())
    }

    /// Put back what a stopped run left, as the module's contract says.
    fn put_back(&self, said: &dyn Fn(&str) -> Result<(), String>) -> Result<(), String> {
        let read = |error: std::io::Error| format!("could not read {}: {error}", self.folder.display());
        let mut entries =
            fs::read_dir(&self.folder).map_err(read)?.map(|entry| entry.map(|entry| entry.path())).collect::<Result<Vec<_>, _>>().map_err(read)?;
        entries.sort();
        let left = |entry: &Path| said(&format!("left {} as it is: no run of this swap made it", entry.display()));
        for entry in entries {
            let kind = entry.file_name().and_then(|name| name.to_str()).and_then(Kind::of);
            if let Some(Kind::Staged | Kind::Discarded) = kind {
                fs::remove_dir_all(&entry).map_err(|error| format!("could not remove {}: {error}", entry.display()))?;
                continue;
            }
            let outputs = if kind.is_some() { marked(&entry)? } else { None };
            match (kind, outputs.as_deref()) {
                (Some(Kind::Previous), Some([output])) => {
                    let (at, tree) = (self.root.join(output), tree_of(&entry, output));
                    if !stands(&at)? && stands(&tree)? {
                        moved(&tree, &at)?;
                        said(&format!("put back {}, which a stopped run had moved aside", output.display()))?;
                    }
                    self.discard(&entry)?;
                }
                (Some(Kind::Kept), Some(outputs)) => {
                    let (put, failed) = self.restored(&entry, outputs);
                    for output in put {
                        said(&format!("put back {output}, which a stopped update had kept before it moved the pin"))?;
                    }
                    if !failed.is_empty() {
                        return Err(format!(
                            "could not put back {}, which a stopped update had kept: all it kept stays in {}",
                            failed.join(", "),
                            entry.display()
                        ));
                    }
                }
                _ => left(&entry)?,
            }
        }
        Ok(())
    }
}

/// What stands at `path`, a link included, if anything does. A path that is not there is no failure, but
/// one whose state cannot be read is: nothing is moved or removed on a guess, so what it would decide stays
/// as it is.
fn standing(path: &Path) -> Result<Option<fs::Metadata>, String> {
    match fs::symlink_metadata(path) {
        Ok(metadata) => Ok(Some(metadata)),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(format!("could not read {}: {error}", path.display())),
    }
}

/// Whether anything stands at `path` ([`standing`]).
fn stands(path: &Path) -> Result<bool, String> {
    standing(path).map(|metadata| metadata.is_some())
}

/// Leave `output` as a publish whose new output could not go in, nor its old one go back, leaves it, and as
/// a run stopped between the two moves does: whole in an entry of its own, its path empty, for the next turn
/// to put back.
#[cfg(test)]
pub(crate) fn left_aside(turn: &Turn, output: &Path) {
    turn.aside(output).unwrap();
}

/// Whether `path` names a place inside the repository: a path from the root that never climbs out of it.
fn from_root(path: &Path) -> bool {
    path.file_name().is_some() && path.components().all(|part| matches!(part, Component::Normal(_)))
}

/// The outputs `entry`'s mark names, one a line, when it names some and each lies inside the repository. An
/// entry with no mark, or one that is no text or names no path inside the repository, is none the swap made; a
/// mark that is there but cannot be read fails, so an old output is never left aside on a guess.
fn marked(entry: &Path) -> Result<Option<Vec<PathBuf>>, String> {
    let mark = entry.join(MARK);
    match fs::read_to_string(&mark) {
        Ok(text) => {
            Ok(Some(text.lines().map(PathBuf::from).collect::<Vec<_>>())
                .filter(|outputs| !outputs.is_empty() && outputs.iter().all(|output| from_root(output))))
        }
        Err(error) if matches!(error.kind(), std::io::ErrorKind::NotFound | std::io::ErrorKind::InvalidData | std::io::ErrorKind::IsADirectory) => Ok(None),
        Err(error) => Err(format!("could not read {}: {error}", mark.display())),
    }
}

/// Where `entry` holds the tree of `output`.
fn tree_of(entry: &Path, output: &Path) -> PathBuf {
    entry.join(TREE).join(output.file_name().unwrap_or(output.as_os_str()))
}

/// Where a kept `entry` holds `output`: under its whole path from the root, since two outputs may share a name.
fn kept_at(entry: &Path, output: &Path) -> PathBuf {
    entry.join(TREE).join(output)
}

/// Whether `one` and `other` hold the same: nothing at both, files of the same bytes, or folders whose files
/// are the same by path and bytes.
fn same(one: &Path, other: &Path) -> Result<bool, String> {
    let read = |path: &Path| fs::read(path).map_err(|error| format!("could not read {}: {error}", path.display()));
    Ok(match (standing(one)?, standing(other)?) {
        (None, None) => true,
        (Some(first), Some(second)) if first.is_dir() && second.is_dir() => crate::generate::tree_differences(one, other, "kept", "tree")?.is_empty(),
        (Some(first), Some(second)) if first.is_file() && second.is_file() => read(one)? == read(other)?,
        _ => false,
    })
}

/// Copy what stands at `from` to `to`, where nothing stands: a file, or a folder with every file under it.
fn copied(from: &Path, to: &Path) -> Result<(), String> {
    let file = |from: &Path, to: &Path| {
        if let Some(parent) = to.parent() {
            fs::create_dir_all(parent).map_err(|error| format!("could not create {}: {error}", parent.display()))?;
        }
        fs::copy(from, to).map(drop).map_err(|error| format!("could not copy {} to {}: {error}", from.display(), to.display()))
    };
    if !standing(from)?.is_some_and(|metadata| metadata.is_dir()) {
        return file(from, to);
    }
    fs::create_dir_all(to).map_err(|error| format!("could not create {}: {error}", to.display()))?;
    crate::bindings::files_under(from)?.iter().try_for_each(|inside| file(&from.join(inside), &to.join(inside)))
}

/// Rename `from` to `to`, making `to`'s folder when it is missing: one step, so `to` then holds all of
/// `from` and `from` is gone, or nothing changed.
fn moved(from: &Path, to: &Path) -> Result<(), String> {
    if let Some(parent) = to.parent() {
        fs::create_dir_all(parent).map_err(|error| format!("could not create {}: {error}", parent.display()))?;
    }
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

    /// A turn, keeping every line it says but that it waits: a child another test starts in the instant
    /// a turn is let go holds a copy of its lock until the child's own program replaces this one, so a
    /// later turn may truly find it held for that instant.
    fn turn_saying(root: &Path) -> (Turn, Vec<String>) {
        let lines = Mutex::new(Vec::new());
        let turn = Turn::take(root, &|line| {
            lines.lock().unwrap().push(line.to_string());
            Ok(())
        })
        .unwrap();
        (turn, lines.into_inner().unwrap().into_iter().filter(|line| line != WAITING).collect())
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
        turn.publish(first).unwrap();
        assert_eq!(output_files(&root.0), new_files());
        assert_eq!(entries(&root.0), Vec::<String>::new());
    }

    /// Where a publish can be stopped: while the new output is written, once the old one is moved aside,
    /// and once the new one is in place.
    #[derive(Clone, Copy, Debug)]
    enum Stop {
        Writing,
        Aside,
        InPlace,
    }

    /// A publish stopped at each of its moments leaves the old output or the new one: the next turn puts an
    /// old one moved aside back where it was, byte for byte, keeps a new one in place, and leaves no entry.
    /// A stop is a run that ends there: no drop of its own runs, and its lock goes as a process's does.
    #[test]
    fn a_publish_stopped_at_any_moment_leaves_the_old_output_or_the_new_one() {
        for (stop, kept, said) in [
            (Stop::Writing, old_files(), vec![]),
            (Stop::Aside, old_files(), vec!["put back gen/generated, which a stopped run had moved aside".to_string()]),
            (Stop::InPlace, new_files(), vec![]),
        ] {
            let root = with_old_output("swap-stopped");
            let (turn, _) = turn_saying(&root.0);
            let staged = staged_new(&turn);
            match stop {
                Stop::Writing => {}
                Stop::Aside => {
                    turn.aside(Path::new(OUTPUT)).unwrap();
                    assert_eq!(output_files(&root.0), vec![], "{stop:?}: the output's path is empty between the two moves");
                }
                Stop::InPlace => {
                    turn.aside(Path::new(OUTPUT)).unwrap();
                    moved(&staged.tree(), &root.0.join(OUTPUT)).unwrap();
                }
            }
            std::mem::forget(staged);
            drop(turn);
            let (_next, lines) = turn_saying(&root.0);
            assert_eq!(output_files(&root.0), kept, "{stop:?}");
            assert_eq!(lines, said, "{stop:?}");
            assert_eq!(entries(&root.0), Vec::<String>::new(), "{stop:?}: the next turn leaves no entry");
        }
    }

    /// The next turn reads only what a run of the swap made: a name it never gives, an entry of a previous
    /// output with no mark, and one whose mark climbs out of the repository are each left as they are and
    /// named, never removed and never put in place, even where the output's path is empty.
    #[test]
    fn a_turn_leaves_every_name_it_did_not_make_as_it_is() {
        let root = Scratch::new("swap-strangers");
        let unmarked = format!("{FOLDER}/{}", crate::scratch::name(Kind::Previous.tag()));
        let climbing = format!("{FOLDER}/{}", crate::scratch::name(Kind::Previous.tag()));
        let strangers = [format!("{FOLDER}/someone-elses/a.txt"), format!("{unmarked}/{TREE}/generated/a.txt"), format!("{climbing}/{TREE}/generated/a.txt")];
        for stranger in &strangers {
            root.write(stranger, "not the swap's\n");
        }
        root.write(&format!("{climbing}/{MARK}"), "../gen/generated");
        let (_turn, lines) = turn_saying(&root.0);
        for stranger in &strangers {
            assert_eq!(fs::read_to_string(root.0.join(stranger)).unwrap(), "not the swap's\n", "{stranger}");
        }
        let left: Vec<String> = [format!("{FOLDER}/someone-elses"), unmarked, climbing]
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
        first.publish(staged).unwrap();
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
        let staged = staged_new(&turn);
        let previous = turn.aside(Path::new(OUTPUT)).unwrap().unwrap();
        std::mem::forget(staged);
        drop(turn);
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
        let refused = turn.publish(staged);
        drop(hidden);
        assert_eq!(refused, Err(format!("could not read {}: {unread}", output.display())));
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
        let staged = staged_new(&turn);
        let previous = turn.aside(Path::new(OUTPUT)).unwrap().unwrap();
        std::mem::forget(staged);
        drop(turn);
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

    /// A publish whose new output cannot go in, here because the writer wrote nothing, fails and leaves the
    /// old output where it was, with no entry behind.
    #[test]
    fn a_publish_whose_new_output_cannot_go_in_puts_the_old_one_back() {
        let root = with_old_output("swap-not-in");
        let (turn, _) = turn_saying(&root.0);
        let staged = turn.stage(Path::new(OUTPUT)).unwrap();
        let refused = turn.publish(staged);
        assert!(refused.as_ref().is_err_and(|failed| failed.starts_with("could not move ")), "{refused:?}");
        assert_eq!(output_files(&root.0), old_files());
        assert_eq!(entries(&root.0), Vec::<String>::new());
    }

    /// A file put over a file goes in with the one rename that replaces it, never through an entry aside, in
    /// which it would be missing between two moves: it goes in even where the swap's folder takes no new
    /// entry.
    #[test]
    fn a_file_put_over_a_file_replaces_it_in_one_move() {
        let root = Scratch::new("swap-file");
        root.write("rust/Cargo.toml", "old\n");
        let (turn, _) = turn_saying(&root.0);
        let staged = turn.stage(Path::new("rust/Cargo.toml")).unwrap();
        fs::write(staged.tree(), "new\n").unwrap();
        let closed = Withheld::new(root.0.join(FOLDER), 0o500);
        let published = turn.publish(staged);
        drop(closed);
        assert_eq!(published, Ok(()));
        assert_eq!(fs::read_to_string(root.0.join("rust/Cargo.toml")).unwrap(), "new\n");
    }
}
