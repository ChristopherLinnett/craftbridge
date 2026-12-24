//! The rule by which a start follows a file, held over every short history of an app's folders: what each file a
//! project can name is answered, once the bundles over one config folder have been updated, renamed, taken away
//! or put back, and the container has moved.
//!
//! **The same file.** A folder is known here by which it is, never by its name or its path. The file a project
//! names is the one in the folder it was in, wherever that folder is now, or else the one in the folder that
//! updates put in its place. A file at the same place in any other folder is another file.
//!
//! **What a start can go by** is which folders the starts were given, and which of them stood at each. Histories
//! whose starts saw the same have one answer, so the disk is laid out once for them, and the answer is held
//! against what became of the folders in each.

use super::tests::places;
use super::{FORMER_ROOTS_FILE, FormerRoots};
use crate::folders::Folders;
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::{fs, io, iter};
use tempfile::TempDir;

/// How many events a history has, at most, before the start that opens the project.
const EVENTS: usize = 4;

/// What can happen to the bundle of one of two engines, or to the container they share.
#[derive(Clone, Copy, Debug)]
enum Event {
    /// The engine starts.
    Start(usize),
    /// An update puts a new folder of the same name in the bundle's place, or gives an engine that has none one.
    Update(usize),
    /// An update does so, and leaves the old folder standing.
    UpdateBeside(usize),
    /// An update puts a folder of another name in its place, which is the same name for both engines.
    Rename(usize),
    /// The old folders that were left standing go.
    Clean(usize),
    /// The bundle goes, and the engine has none.
    Remove(usize),
    /// The folder the engine had before comes back where it was, and the one it has goes.
    Return(usize),
    /// The container moves to a place of its own, with all it holds.
    Move,
    /// The container moves back to its first place.
    MoveBack,
}

/// A bundle's folder.
#[derive(Clone)]
struct Folder {
    engine: usize,
    name: &'static str,
    /// Whether it lies in the container, and moves with it.
    inside: bool,
    stands: bool,
    /// The folder an update put in its place.
    next: Option<usize>,
}

/// What one start saw: the places it was given, and which of the folders given to a start so far stood. A folder
/// and a place of the container are each known by how many the starts had been given before it.
#[derive(Clone, PartialEq, Eq, PartialOrd, Ord, Debug)]
struct Sight {
    container: usize,
    bundle: Option<usize>,
    stood: Vec<bool>,
}

/// What the starts of a history saw, the one that opens the project last: the name of each folder they were given
/// and whether it lies in the container, and each start.
#[derive(Clone, Default, PartialEq, Eq, PartialOrd, Ord, Debug)]
struct Seen {
    folders: Vec<(&'static str, bool)>,
    starts: Vec<Sight>,
}

/// One history, as far as it has come.
#[derive(Clone)]
struct History {
    events: Vec<Event>,
    folders: Vec<Folder>,
    /// The folder each engine has now.
    bundles: [Option<usize>; 2],
    /// The place the container is at, and how many it has had.
    container: (usize, usize),
    /// The folders and the container's places the starts were given, in that order.
    given: (Vec<usize>, Vec<usize>),
    seen: Seen,
}

/// For each folder the starts were given, whether updates led from it to the one the last start has.
type Led = Vec<bool>;

impl History {
    /// Two engines, each with a bundle in a folder of its own.
    fn new(names: [&'static str; 2], inside: [bool; 2]) -> Self {
        let folder = |engine| Folder { engine, name: names[engine], inside: inside[engine], stands: true, next: None };
        let folders = [0, 1].map(folder).to_vec();
        Self { events: Vec::new(), folders, bundles: [Some(0), Some(1)], container: (0, 1), given: Default::default(), seen: Seen::default() }
    }

    /// This history with a start of `engine` after it.
    fn started(mut self, engine: usize) -> Self {
        let nth = |given: &mut Vec<usize>, one| given.iter().position(|had| *had == one).unwrap_or_else(|| (given.push(one), given.len() - 1).1);
        let container = nth(&mut self.given.1, self.container.0);
        let bundle = self.bundles[engine].map(|bundle| nth(&mut self.given.0, bundle));
        self.seen.folders = self.given.0.iter().map(|given| (self.folders[*given].name, self.folders[*given].inside)).collect();
        let stood = self.given.0.iter().map(|given| self.folders[*given].stands).collect();
        self.seen.starts.push(Sight { container, bundle, stood });
        // A start that sees what the one before it saw is that one again.
        self.seen.starts.dedup();
        self
    }

    /// This history with `event` after it, or `None` where nothing would happen.
    fn after(&self, event: Event) -> Option<Self> {
        let mut now = self.clone();
        now.events.push(event);
        let had = |engine| (0..self.folders.len()).rev().filter(move |id| self.folders[*id].engine == engine && Some(*id) != self.bundles[engine]);
        match event {
            Event::Start(engine) => {
                now = now.started(engine);
                (now.seen != self.seen).then_some(())?;
            }
            Event::Update(engine) | Event::UpdateBeside(engine) | Event::Rename(engine) => {
                let old = self.bundles[engine].or_else(|| had(engine).next().filter(|_| matches!(event, Event::Update(_))))?;
                let name = if matches!(event, Event::Rename(_)) { "Named.app" } else { self.folders[old].name };
                (matches!(event, Event::Rename(_)) != (name == self.folders[old].name)).then_some(())?;
                now.bundles[engine] = Some(now.folders.len());
                now.folders[old].stands = matches!(event, Event::UpdateBeside(_));
                now.folders[old].next = now.bundles[engine];
                now.folders.push(Folder { name, stands: true, next: None, ..self.folders[old].clone() });
            }
            Event::Clean(engine) => {
                had(engine).any(|id| self.folders[id].stands).then_some(())?;
                had(engine).for_each(|id| now.folders[id].stands = false);
            }
            Event::Remove(engine) => now.folders[now.bundles[engine].take()?].stands = false,
            Event::Return(engine) => {
                let old = had(engine).find(|id| !self.folders[*id].stands)?;
                if let Some(bundle) = now.bundles[engine].replace(old) {
                    now.folders[bundle] = Folder { stands: false, next: Some(old), ..now.folders[bundle].clone() };
                }
                now.folders[old] = Folder { stands: true, next: None, ..now.folders[old].clone() };
            }
            Event::Move => now.container = (self.container.1, self.container.1 + 1),
            Event::MoveBack => now.container.0 = (self.container.0 != 0).then_some(0)?,
        }
        Some(now)
    }

    /// Hand `each` this history and every one that begins with it and has at most `more` events more, once the
    /// first engine's start has opened the project.
    fn walk(&self, more: usize, each: &mut impl FnMut(Self)) {
        each(self.clone().started(0));
        let of_an_engine = [Event::Start, Event::Update, Event::UpdateBeside, Event::Rename, Event::Clean, Event::Remove, Event::Return];
        let events = of_an_engine.iter().flat_map(|event| [0, 1].map(event)).chain([Event::Move, Event::MoveBack]);
        events.filter(|_| more > 0).filter_map(|event| self.after(event)).for_each(|history| history.walk(more - 1, each));
    }

    fn led(&self) -> Led {
        let line = |folder: usize| iter::successors(Some(folder), |folder| self.folders[*folder].next);
        self.given.0.iter().map(|given| line(*given).any(|folder| Some(folder) == self.bundles[0])).collect()
    }
}

/// How many files were asked for; for how many, though the same file is there to be read, the answer is none; and
/// for how many it is another file; and each answer nothing excuses.
#[derive(Default)]
struct Tally {
    asked: usize,
    none: usize,
    another: usize,
    faults: Vec<String>,
}

impl Seen {
    /// The folder `folder` while the container is at its place `container`.
    fn folder(&self, root: &Path, folder: usize, container: usize) -> PathBuf {
        let (name, inside) = self.folders[folder];
        let base = if inside { Self::container(root, container) } else { root.join("apps") };
        base.join(folder.to_string()).join(name)
    }

    fn container(root: &Path, container: usize) -> PathBuf {
        root.join(format!("container-{container}"))
    }

    /// The starts before the last one.
    fn before(&self) -> Option<Self> {
        let (_, before) = self.starts.split_last()?;
        let given = before.last()?.stood.len();
        Some(Self { folders: self.folders.iter().take(given).copied().collect(), starts: before.to_vec() })
    }

    /// Lay the folders out below `root` as the last start saw them, and make that start: what it follows. A start
    /// leaves the next one its record alone, which `records` keeps for each it was made for.
    fn lived(&self, root: &Path, records: &mut BTreeMap<Self, Vec<u8>>) -> io::Result<FormerRoots> {
        let before = self.before();
        if let Some(before) = before.as_ref().filter(|before| !records.contains_key(before)) {
            before.lived(root, records)?;
        }
        let Some(last) = self.starts.last() else { return Ok(FormerRoots::default()) };
        let folders = Folders {
            bundle: last.bundle.map(|bundle| self.folder(root, bundle, last.container)),
            ..Folders::inside(Self::container(root, last.container), "")
        };
        if root.exists() {
            fs::remove_dir_all(root)?;
        }
        fs::create_dir_all(&folders.config)?;
        for (folder, _) in last.stood.iter().enumerate().filter(|(_, stood)| **stood) {
            fs::create_dir_all(self.folder(root, folder, last.container))?;
        }
        let record = folders.config.join(FORMER_ROOTS_FILE);
        if let Some(left) = before.and_then(|before| records.get(&before)) {
            fs::write(&record, left)?;
        }
        let former = FormerRoots::remember(&folders);
        records.insert(self.clone(), fs::read(record)?);
        Ok(former)
    }

    /// Whether no start that was given a folder named `name` found a second one standing.
    fn alone(&self, name: &str) -> bool {
        self.starts.iter().filter(|start| start.bundle.is_some_and(|bundle| self.folders[bundle].0 == name)).all(|start| {
            let stood = iter::zip(&self.folders, &start.stood).filter(|(folder, stood)| **stood && folder.0 == name);
            stood.count() == 1
        })
    }

    /// Ask where each file is that a project can name, saved while an engine ran that a start had given its
    /// places: with the file in the folder it was in, in the one the last start has, in both and in neither,
    /// while every other folder holds a file of its own at the same place. `histories` are the ones that were
    /// seen so.
    fn ask(&self, former: &FormerRoots, histories: &BTreeMap<Led, Vec<Event>>, root: &Path, tally: &mut Tally) {
        let Some(last) = self.starts.last() else { return };
        let file = |folder: PathBuf| folder.join("a.png");
        for start in &self.starts {
            let named = file(Self::container(root, start.container));
            let moved = (start.container != last.container).then(|| file(Self::container(root, last.container)));
            if places(former, &named) != Vec::from_iter(moved) {
                tally.faults.push(format!("the container's file named in {start:?} is not followed: {self:?}"));
            }
        }
        // The confinement reads the container and the engine's own bundle.
        let reads = |folder: &usize| last.stood[*folder] && (self.folders[*folder].1 || last.bundle == Some(*folder));
        let read: Vec<_> = (0..self.folders.len()).filter(reads).map(|folder| (file(self.folder(root, folder, last.container)), folder)).collect();
        for (folder, container) in self.starts.iter().filter_map(|start| Some((start.bundle?, start.container))).collect::<BTreeSet<_>>() {
            let (named, name) = (file(self.folder(root, folder, container)), self.folders[folder].0);
            let followed = places(former, &named);
            for gone in [[None, None], [Some(folder), None], [None, last.bundle], [Some(folder), last.bundle]] {
                let there = |folder: &usize| reads(folder) && !gone.contains(&Some(*folder));
                let answer = iter::once(&named).chain(&followed).find_map(|at| read.iter().find(|(file, folder)| file == at && there(folder)));
                // What is gone goes where the rest of its folder went.
                let apart = answer.is_some_and(|(at, _)| *at != named && Some(at) != followed.first());
                let (answer, updated) = (answer.map(|(_, folder)| *folder), last.bundle.filter(there));
                for (led, events) in histories {
                    let same = Some(folder).filter(there).or(updated.filter(|_| led[folder]));
                    tally.asked += 1;
                    if answer == same && !apart {
                        continue;
                    }
                    let renamed = last.bundle.is_some_and(|bundle| self.folders[bundle].0 != name);
                    match answer {
                        // The guides say so of a new name, and of a name two folders have had at one time.
                        None if !there(&folder) && (renamed || !self.alone(name)) => tally.none += 1,
                        // The starts saw what those of one app do that was updated, and its files are to be found.
                        Some(_) if answer == updated && !renamed && self.alone(name) && !apart => tally.another += 1,
                        _ => tally.faults.push(format!("a file of folder {folder}, {gone:?} gone: {answer:?}, not {same:?}, after {events:?} in {self:?}")),
                    }
                }
            }
        }
    }
}

/// Two engines over one config folder, their bundles of one name or two, each in the container or outside it, and
/// every history of at most [`EVENTS`] events. The answer is the same file, or none where the guides say so, or
/// another engine's file where no start could tell the two engines from one app that was updated.
#[test]
fn a_file_is_followed_to_the_same_file_or_to_none() -> io::Result<()> {
    let (mut count, mut histories) = (0, BTreeMap::<Seen, BTreeMap<Led, Vec<Event>>>::new());
    for names in [["Card.app", "Card.app"], ["Card.app", "Share.appex"]] {
        for inside in [[false, false], [false, true], [true, false], [true, true]] {
            History::new(names, inside).walk(EVENTS, &mut |history| {
                count += 1;
                let led = history.led();
                histories.entry(history.seen).or_default().entry(led).or_insert(history.events);
            });
        }
    }
    let scratch = TempDir::new()?;
    let (root, mut records, mut tally) = (scratch.path().join("app"), BTreeMap::new(), Tally::default());
    for (seen, histories) in &histories {
        seen.ask(&seen.lived(&root, &mut records)?, histories, &root, &mut tally);
    }
    let Tally { asked, none, another, faults } = tally;
    assert!(faults.is_empty(), "{} wrong: {:#?}", faults.len(), faults.iter().take(5).collect::<Vec<_>>());
    assert_eq!((count, histories.len(), asked, none, another), (131_312, 1504, 16_592, 822, 152));
    Ok(())
}
