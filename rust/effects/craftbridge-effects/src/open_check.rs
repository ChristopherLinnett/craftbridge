//! The footage check an opening runs before its call answers (AD25).
//!
//! A project names each of its media by a whole path, and the folder an app keeps its files in moves:
//! iOS gives the container a new path when the app is updated, and Android documents the data path of
//! an app moved to adopted storage as one that may change. EffectCraft's own footage check finds a
//! medium again at the same place under the project's folder once the project has moved, and marks
//! every other medium it cannot find missing, with no undo step and a saved project kept clean
//! (`crates/engine/src/footage/footage_check.rs`, `start`). The engine starts it after an opening only
//! when the session asks, and then in the background (`crates/engine/src/cmd/file.rs`, `open`), where its
//! findings are written only when something polls the session's jobs: on a phone the engine's tick, after
//! the call has answered (AD27). A read after the call must see them, so the session leaves
//! that switch off, and every door that can open a project runs its call through [`watching`], by
//! [`crate::app::watching`]: `open` and `new`, `exec`, `run`, `replay` and each tool call of `mcp`.
//!
//! The check looks for what moved under the project's own folder alone. The copies staged for the app
//! ([`crate::staging`]) and the bundle's files lie elsewhere, and move with the container and the bundle,
//! so before the check each medium that is not where the project names it, below a root this app is
//! recorded to have had, is named at its place below that root now ([`follow_roots`]).
//!
//! The check belongs to the project the call leaves open, when the call put it in the session, whatever the
//! call answers: a `run`, a batch that keeps its steps or a replay can fail after its opening, and the project
//! it leaves open is the one the app's next call reads. So the rule reads what each command did to the session,
//! as the next is reached ([`Opened`]), and never how the call ended; nothing is kept from one call to the next.
//! It reads only what the session holds for as long as a project is open: how many it has held, the state of
//! its history, how often it was saved and the file it stands at. How the project came is not told apart, since
//! nothing the session keeps tells it: the engine's journal drops its oldest entries as it grows
//! (`crates/engine/src/session/dispatch.rs`, `Session::execute`), and one batch can run more than it
//! holds. So a project the call began is checked as one it opened. Its media may need it as much, when they came in with a template or
//! another project. Where they do not, the check asks the disk once for each, and reads a 3D model once more,
//! since a model has no size to be saved with.
//!
//! An edit the call makes after its opening leaves the project from before it in the history, which names the
//! media where the file does. So what was found for the project open is written into every other state its
//! history holds, and a medium only such a state names, one the call deleted or gave another file, is looked for
//! too ([`keep_in_history`]): an undo, a redo or a jump then leaves each medium where it was found. It is done as
//! the call ends and not as the command after the opening is reached, since a batch with the opening among its
//! steps leaves such states as well, and no gate is asked between two of them ([`crate::gate`]).

use std::collections::BTreeMap;
use std::iter;
use std::path::Path;
use std::sync::{Arc, Mutex, PoisonError};

use craftbridge_core::former_roots::FormerRoots;
use effectcraft_engine::history::History;
use effectcraft_engine::project::{Footage, Item, ItemId, ItemKind, Project};
use effectcraft_engine::{CommandGate, Event, Session, footage_check};
use serde_json::Value;

use crate::gate::{Gated, OnSession};
use crate::session::{beside, keep_branches, restate};

/// The command that opens the project at `path`, the one the MCP tool `open_project` runs for a path.
pub(crate) const OPEN: &str = "file.open";

/// Where a session is between two commands of a call.
struct At {
    /// How many projects the session has held, which `Session::replace_project` counts and nothing takes back.
    projects: u64,
    /// The state its history stands at. A project put in the session begins a history at a state no other has.
    state: u64,
    /// How often the project open was made the saved one, as each save makes it, one over the file the session
    /// stood at already included.
    saves: u64,
}

impl At {
    fn now(session: &Session) -> Self {
        Self { projects: session.script_ui.project_epoch, state: session.history.current_id, saves: session.saved_baseline_generation }
    }
}

/// The project a call has put in the session, told from the session as each command is reached and as the last
/// ends.
#[derive(Default)]
struct Opened {
    /// Where the session was as the command reached last began.
    before: Option<At>,
    /// The file the project the call put in the session last stands at, the one it was read from or was saved to
    /// since, and none for one at no file; nothing when the call put none there that no rollback took back.
    stands: Option<Option<String>>,
}

impl Opened {
    /// The session reaches its next command, so the one before it has ended.
    fn reaches(&mut self, session: &Session) {
        self.ends(session);
        self.before = Some(At::now(session));
    }

    /// The command reached last has ended. When it moved the count it put another project in the session, which
    /// stands where the session does. The rollback of a batch is the exception: it takes the project back with
    /// its history, and so the state from before, but not the file (`crates/engine/src/cmd/batch.rs`, `batch`),
    /// so the project open stands where it stood, whatever file the session is left at. A save with the count as
    /// it was stands the open project at the session's file.
    fn ends(&mut self, session: &Session) {
        let Some(before) = self.before.take() else { return };
        let now = At::now(session);
        let placed = now.projects != before.projects && now.state != before.state;
        let saved = now.projects == before.projects && now.saves != before.saves;
        if placed || (saved && self.stands.is_some()) {
            self.stands = Some(session.path.clone());
        }
    }

    /// Whether the call leaves open a project it put in the session, and the session stands where that project
    /// does. A batch that was rolled back can leave the session at another project's file, beside which the check
    /// would look for this one's media.
    fn is_live(&self, session: &Session) -> bool {
        self.stands.as_ref() == Some(&session.path)
    }
}

/// Run `call`, one call of an app, on `host`, asking `gate` of each command it reaches, and then look for the
/// media of the project it put in the session and leaves open ([`Opened::is_live`], [`look`]), and of the states
/// its edits left in the history ([`keep_in_history`]). `former` is where the app's roots have been, and a server
/// no app holds has none. The call answers its own answer whatever the look found: how the check of the project
/// open ended, done or failed, is written into the session's job log
/// (`crates/engine/src/background/jobs.rs`, `finish_task`), where `jobs.list` reads it.
pub(crate) fn watching<H: OnSession, T>(host: &mut H, former: Option<&FormerRoots>, gate: Option<CommandGate>, call: impl FnOnce(&mut H) -> T) -> T {
    let opened = Arc::new(Mutex::new(Opened::default()));
    let noted = Arc::clone(&opened);
    let noting: CommandGate = Arc::new(move |session: &mut Session, command: &str, params: &Value| {
        noted.lock().unwrap_or_else(PoisonError::into_inner).reaches(session);
        gate.as_ref().map_or(Ok(()), |gate| gate(session, command, params))
    });
    let answered = {
        let gated = Gated::set(host, noting);
        call(gated.host)
    };
    if let Some(session) = host.on_session() {
        let mut opened = opened.lock().unwrap_or_else(PoisonError::into_inner);
        opened.ends(session);
        if opened.is_live(session) {
            let open = look(session, former);
            keep_in_history(session, former, open);
        }
    }
    answered
}

/// The media looks were asked about, by the path each had: its place in [`media`], the medium as it was, and as
/// the look left it. The place counts, since the check looks for no proxy beside the project. So does all the
/// project says of the medium: what the check finds depends on it, and what it left is written whole.
type Looked = BTreeMap<String, Vec<(usize, Footage, Footage)>>;

/// `medium`, which has `place` in its item's [`media`], as a look left it, when one was asked about it.
fn found<'a>(looked: &'a Looked, place: usize, medium: &Footage) -> Option<&'a Footage> {
    looked.get(&medium.path)?.iter().find(|(at, asked, _)| *at == place && asked == medium).map(|(.., left)| left)
}

/// Look for the media of the project `session` holds: they are followed to where the app's roots, `former`, are
/// now ([`follow_roots`]), and EffectCraft's footage check, which looks for media beside the file the session
/// stands at, runs over the whole project and is waited for, so its findings are written before this returns.
fn look(session: &mut Session, former: Option<&FormerRoots>) -> Looked {
    let asked = Arc::clone(&session.project);
    if let Some(former) = former {
        follow_roots(session, former);
    }
    check(session);
    let mut looked = Looked::new();
    for item in asked.items.values() {
        let left = session.project.items.get(&item.id).map_or([None, None], media);
        for (place, (asked, left)) in iter::zip(media(item), left).enumerate() {
            if let (Some(asked), Some(left)) = (asked, left) {
                looked.entry(asked.path.clone()).or_default().push((place, asked.clone(), left.clone()));
            }
        }
    }
    looked
}

/// The footage `item` names: its original and its proxy.
fn media(item: &Item) -> [Option<&Footage>; 2] {
    let original = if let ItemKind::Footage(footage) = &item.kind { Some(footage) } else { None };
    [original, item.proxy.as_ref().map(|proxy| &proxy.footage)]
}

/// [`media`], to write.
fn media_mut(item: &mut Item) -> [Option<&mut Footage>; 2] {
    let original = if let ItemKind::Footage(footage) = &mut item.kind { Some(footage) } else { None };
    [original, item.proxy.as_mut().map(|proxy| &mut proxy.footage)]
}

/// Write what `looked`, the look at the project open, found into every other state the history of `session` holds.
/// No state is made or dropped: each keeps its id, its place on the line or a branch, and whether it is the saved
/// one.
fn keep_in_history(session: &mut Session, former: Option<&FormerRoots>, mut looked: Looked) {
    // A copy, so a panic on the way leaves the session the history it had.
    let mut history = session.history.clone();
    // Each state as it was and as it is now, the project open first, which is as it should be. A state that a
    // branch grew from stands in more places than one, and the engine tells by its allocation that it is one.
    let mut states = vec![(Arc::clone(&session.project), Arc::clone(&session.project))];
    for place in places(&mut history) {
        let known = states.iter().find(|(was, _)| Arc::ptr_eq(was, place)).map(|(_, now)| Arc::clone(now));
        let now = known.unwrap_or_else(|| {
            let now = as_found(session, former, place, &mut looked);
            states.push((Arc::clone(place), Arc::clone(&now)));
            now
        });
        *place = now;
    }
    for (was, now) in states.iter().filter(|(was, now)| !Arc::ptr_eq(was, now)) {
        history.register(now, history.id_of(was));
        if history.same_state(was, &session.saved_project) {
            session.saved_project = Arc::clone(now);
        }
    }
    session.history = history;
}

/// Every place `history` holds a state at: those to undo and to redo to, and on each branch the state it grew
/// from and its own.
fn places(history: &mut History) -> impl Iterator<Item = &mut Arc<Project>> {
    let line = history.undo.iter_mut().chain(&mut history.redo).map(|(_, state)| state);
    let branches = history.branches.iter_mut().flat_map(|branch| iter::once(&mut branch.parent).chain(branch.steps.iter_mut().map(|(_, state)| state)));
    line.chain(branches)
}

/// `state` with its media as they were found. A medium no look was asked about is looked for first, once however
/// many items have it, and added to `looked`, on a session of its own ([`beside`]) and not on `session`, whose job
/// log and messages are about the project open, which has no such medium.
fn as_found(session: &Session, former: Option<&FormerRoots>, state: &Arc<Project>, looked: &mut Looked) -> Arc<Project> {
    let known = |place, medium: &Footage| found(looked, place, medium).is_some();
    let unknown = |(_, item): &(&ItemId, &Item)| media(item).into_iter().enumerate().any(|(place, medium)| medium.is_some_and(|medium| !known(place, medium)));
    let mut items: BTreeMap<ItemId, Item> = state.items.iter().filter(unknown).map(|(id, item)| (*id, item.clone())).collect();
    if !items.is_empty() {
        // The other medium of such an item may be known, and an item before it may have the same one to look for. The
        // check asks for each item by itself, and passes over footage that names no file.
        let mut sent = BTreeMap::<&str, Vec<(usize, &Footage)>>::new();
        for (place, medium) in items.values_mut().flat_map(|item| media_mut(item).into_iter().enumerate()) {
            let Some(medium) = medium else { continue };
            if known(place, medium) || sent.get(medium.path.as_str()).is_some_and(|sent| sent.contains(&(place, medium))) {
                *medium = Footage::default();
            } else {
                sent.entry(&medium.path).or_default().push((place, medium));
            }
        }
        let mut aside = beside(session, Arc::clone(&session.services));
        aside.stored_paths = session.stored_paths.clone();
        aside.project = Arc::new(Project { items, ..Project::default() });
        for (path, asked) in look(&mut aside, former) {
            looked.entry(path).or_default().extend(asked);
        }
    }
    let mut now = Arc::clone(state);
    for (id, item) in &state.items {
        for (place, medium) in media(item).into_iter().enumerate() {
            let Some(left) = medium.and_then(|medium| found(looked, place, medium).filter(|left| *left != medium)) else { continue };
            if let Some(Some(medium)) = Arc::make_mut(&mut now).items.get_mut(id).and_then(|item| media_mut(item).into_iter().nth(place)) {
                medium.clone_from(left);
            }
        }
    }
    now
}

/// Run EffectCraft's footage check over the whole project, and wait for it. It writes into a project of a new
/// allocation, one it finds nothing to write in too (`crates/engine/src/footage/footage_check.rs`, `apply`), and the
/// engine tells by its allocation whether a project is the saved one and which undone steps grew from it. So
/// what holds of the project before the check is said of the one after it: saved when it was, and with its
/// branches.
fn check(session: &mut Session) {
    let (before, saved) = (Arc::clone(&session.project), !session.is_dirty());
    let _ended = footage_check::start(session, None, true);
    keep_branches(session, &before);
    if saved {
        session.mark_saved();
    }
}

/// Name each file of the project's media, an item's original and its proxy alike and each frame of a
/// sequence by itself, at its place below the root that took the place of the one it lay below, when it is
/// there and not where the project names it. A frame that is gone goes with the frames that moved, since the
/// confinement reads none of a sequence with a frame outside its roots. Every other path is left as it is:
/// one below no root this app is recorded to have had, one whose file is still where it is named, and one of
/// a medium none of whose files moved, for the check to look for beside the project or report. What is there
/// is asked of the session's own files, so of what the confinement lets it read.
///
/// It writes as the check's own `apply` does (`crates/engine/src/footage/footage_check.rs`): it records
/// where the disk holds the media, so it makes no undo step and leaves a saved project saved. The new path
/// came from no document, so the session follows it as given.
fn follow_roots(session: &mut Session, former: &FormerRoots) {
    let services = Arc::clone(&session.services);
    // The disk is asked first: the confinement asks it of any path too, since a link can lead inside its roots,
    // and resolves each folder of one that is not there in turn, which a sequence of missing frames in deep
    // folders would wait for. What only the disk holds is taken for not there.
    let there = |file: &String| Path::new(file).exists() && services.exists(file);
    // Where one file goes, and whether it was found there: the first place that holds it, or else the first
    // it has.
    let place = |file: &String| {
        let mut places = former.moves(Path::new(file)).filter_map(|root| root.place(Path::new(file))?.into_os_string().into_string().ok()).peekable();
        if places.peek().is_none() || there(file) {
            return (file.clone(), false);
        }
        let first = places.peek().cloned();
        places.find(there).map_or_else(|| (first.unwrap_or_else(|| file.clone()), false), |at| (at, true))
    };
    let now = |footage: &Footage| {
        let (path, frames) = (place(&footage.path), footage.sequence.iter().map(place).collect::<Vec<_>>());
        let found = iter::once(&path).chain(&frames).any(|(_, found)| *found);
        found.then(|| (path.0, frames.into_iter().map(|(frame, _)| frame).collect()))
    };
    let mut project = Arc::clone(&session.project);
    let mut moved = false;
    for item in Arc::make_mut(&mut project).items.values_mut() {
        for footage in media_mut(item).into_iter().flatten() {
            if let Some(files) = now(footage) {
                (footage.path, footage.sequence) = files;
                moved = true;
            }
        }
    }
    if moved {
        let saved = !session.is_dirty();
        restate(session, project);
        if saved {
            session.mark_saved();
        }
        session.events.push(Event::PurgeCaches);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use craftbridge_core::folders::Folders;
    use effectcraft_engine::Services;
    use effectcraft_engine::color::Label;
    use effectcraft_engine::project::{FootageKind, Proxy};
    use serde_json::json;
    use std::io;
    use std::path::PathBuf;
    use std::sync::Mutex;

    /// An app whose folders `folders` lays out in `old` of a scratch folder, and which has moved with all it
    /// holds to `new`: the scratch folder, `old`, `new`, and the former roots a start in `new` answers.
    fn moved(folders: impl Fn(&Path) -> Folders) -> (tempfile::TempDir, PathBuf, PathBuf, FormerRoots) {
        let scratch = tempfile::tempdir().expect("a scratch folder");
        let (old, new) = (scratch.path().join("old"), scratch.path().join("new"));
        let before = folders(&old);
        if let Some(bundle) = &before.bundle {
            std::fs::create_dir_all(bundle).expect("the bundle");
        }
        before.prepare().expect("the folders are prepared");
        let _ = FormerRoots::remember(&before);
        std::fs::rename(&old, &new).expect("the app moves");
        let former = FormerRoots::remember(&folders(&new));
        (scratch, old, new, former)
    }

    /// The path `name` has below `root`, as a project names it.
    fn at(root: &Path, name: &str) -> String {
        root.join(name).display().to_string()
    }

    /// Footage at `path`, a sequence when it has frames.
    fn footage(path: String, sequence: Vec<String>) -> Footage {
        let kind = if sequence.is_empty() { FootageKind::Still } else { FootageKind::Sequence };
        Footage { path, sequence, kind, width: 1, height: 1, has_video: true, ..Default::default() }
    }

    /// Each file of a sequence is followed by the root it lay below itself: a frame of the container's and
    /// one of the bundle's, a gone frame with them, and one below neither stays where the project names it.
    #[test]
    fn each_frame_follows_the_root_it_lay_below() {
        let (scratch, old, new, former) = moved(|at| Folders { bundle: Some(at.join("App.app")), ..Folders::inside(at.join("Data"), "") });
        for file in ["Data/f_1.png", "App.app/f_2.png"] {
            std::fs::write(new.join(file), b"a frame").expect("the frame is written");
        }
        let elsewhere = at(&scratch.path().join("elsewhere"), "f_4.png");
        let run = |root: &Path| {
            let own = ["Data/f_1.png", "App.app/f_2.png", "App.app/f_3.png"].map(|frame| at(root, frame));
            own.into_iter().chain([elsewhere.clone()]).collect::<Vec<_>>()
        };
        let mut session = Session::new();
        let named = ItemKind::Footage(footage(at(&old, "Data/f_1.png"), run(&old)));
        let id = Arc::make_mut(&mut session.project).add_item("run", Label::None, None, named);
        follow_roots(&mut session, &former);
        let shown = session.project.items.get(&id).map(|item| item.kind.clone());
        assert_eq!(shown, Some(ItemKind::Footage(footage(at(&new, "Data/f_1.png"), run(&new)))));
    }

    /// The session's files, which note each path they are asked whether it exists, and answer all alike.
    struct Asked {
        answer: bool,
        paths: Mutex<Vec<String>>,
    }

    impl Services for Asked {
        fn read_file(&self, path: &str) -> io::Result<Vec<u8>> {
            Err(io::Error::other(format!("{path}: nothing is read")))
        }
        fn write_file(&self, path: &str, _: &[u8]) -> io::Result<()> {
            Err(io::Error::other(format!("{path}: nothing is written")))
        }
        fn exists(&self, path: &str) -> bool {
            self.paths.lock().expect("the record").push(path.to_string());
            self.answer
        }
    }

    /// The session's files are asked of nothing that is not on the disk, since the confinement resolves each
    /// missing folder of such a path in turn, and a file they do not have is not followed.
    #[test]
    fn a_medium_is_looked_for_on_the_disk_and_then_in_the_sessions_files() {
        let (_scratch, old, new, former) = moved(|at| Folders::inside(at.to_path_buf(), ""));
        std::fs::write(new.join("f_1.png"), b"a frame").expect("the frame is written");
        let run = |root: &Path| ["f_1.png", "f_2.png"].map(|frame| at(root, frame)).to_vec();
        for (answer, root) in [(true, &new), (false, &old)] {
            let mut session = Session::new();
            let asked = Arc::new(Asked { answer, paths: Mutex::default() });
            session.services = Arc::clone(&asked) as Arc<dyn Services>;
            let id = Arc::make_mut(&mut session.project).add_item("run", Label::None, None, ItemKind::Footage(footage(at(&old, "f_1.png"), run(&old))));
            follow_roots(&mut session, &former);
            let shown = session.project.items.get(&id).map(|item| item.kind.clone());
            assert_eq!(shown, Some(ItemKind::Footage(footage(at(root, "f_1.png"), run(root)))), "the session's files say {answer}");
            // The item's own path, and the frame it is.
            assert_eq!(*asked.paths.lock().expect("the record"), [at(&new, "f_1.png"), at(&new, "f_1.png")]);
        }
    }

    /// An undo leaves an item every file as the project open names it, each frame of its sequence and its proxy too.
    #[test]
    fn a_sequence_and_a_proxy_are_followed_in_the_history_whole() {
        let (_scratch, old, new, former) = moved(|at| Folders::inside(at.to_path_buf(), ""));
        let files = ["shot_1.png", "shot_2.png", "small.png"];
        for file in files {
            std::fs::write(new.join(file), b"a medium").expect("the medium is written");
        }
        let [first, second, small] = files.map(|file| at(&old, file));
        let mut session = Session::new();
        let shot = ItemKind::Footage(footage(first.clone(), vec![first, second]));
        let id = Arc::make_mut(&mut session.project).add_item("shot", Label::None, None, shot);
        if let Some(item) = Arc::make_mut(&mut session.project).items.get_mut(&id) {
            item.proxy = Some(Box::new(Proxy { footage: footage(small, Vec::new()), enabled: true }));
        }
        session.execute("comp.new", json!({})).expect("the edit is made");
        let open = look(&mut session, Some(&former));
        keep_in_history(&mut session, Some(&former), open);
        let named = |session: &Session| -> Vec<String> {
            let footage = session.project.items.get(&id).into_iter().flat_map(media).flatten();
            footage.flat_map(|footage| iter::once(&footage.path).chain(&footage.sequence)).cloned().collect()
        };
        let [first, second, small] = files.map(|file| at(&new, file));
        assert_eq!(named(&session), [first.clone(), first, second, small]);
        let open = named(&session);
        session.execute("edit.undo", json!({})).expect("the edit is undone");
        assert_eq!(named(&session), open);
    }

    /// The disk is asked for a medium once however many states of the history hold it, and for one that only a
    /// state before the last holds as it is for one of the project open.
    #[test]
    fn a_medium_is_looked_for_once_whatever_the_calls_edits_left() {
        let scratch = tempfile::tempdir().expect("a scratch folder");
        let asked_after = |edits: &[(&str, Value)]| {
            let mut session = Session::new();
            let asked = Arc::new(Asked { answer: true, paths: Mutex::default() });
            session.services = Arc::clone(&asked) as Arc<dyn Services>;
            for name in ["a.png", "b.png"] {
                let medium = ItemKind::Footage(footage(at(scratch.path(), name), Vec::new()));
                Arc::make_mut(&mut session.project).add_item(name, Label::None, None, medium);
            }
            for (command, params) in edits {
                session.execute(command, params.clone()).expect("the edit is made");
            }
            asked.paths.lock().expect("the record").clear();
            let open = look(&mut session, None);
            keep_in_history(&mut session, None, open);
            let mut paths = asked.paths.lock().expect("the record").clone();
            paths.sort();
            paths
        };
        let unedited = asked_after(&[]);
        assert!(["a.png", "b.png"].map(|name| at(scratch.path(), name)).iter().all(|path| unedited.contains(path)), "each is looked for: {unedited:?}");
        let made = ("comp.new", json!({}));
        let branched = [made.clone(), made.clone(), ("edit.undo", json!({})), made.clone()];
        assert_eq!(asked_after(&branched), unedited, "with states to undo to and one on a branch");
        assert_eq!(asked_after(&[made, ("project.delete", json!({"items": ["a.png", "b.png"]}))]), unedited, "with both media deleted since");
    }

    /// An item's original and its proxy are each a medium of their own, looked for once: also when the call gave the
    /// item another of the two, once or more, or named the file in another item, or deleted two items that had it.
    #[test]
    fn an_original_and_a_proxy_are_each_looked_for_once() {
        let scratch = tempfile::tempdir().expect("a scratch folder");
        let medium = |name: &str| footage(at(scratch.path(), name), Vec::new());
        // The items of each state the call left, the last the project open: an original and its proxy.
        let [a, b, c] = [("a.png", "a-small.png"), ("b.png", "b-small.png"), ("c.png", "c-small.png")];
        for states in [
            vec![[a, b]],
            vec![[a, b], [("a.png", "c-small.png"), b], [("a.png", "d-small.png"), b]],
            vec![[a, b], [("c.png", "a-small.png"), b], [("d.png", "a-small.png"), b]],
            vec![[a, b], [("c.png", "a-small.png"), b], [("c.png", "c-small.png"), b]],
            vec![[a, b], [b, a]],
            vec![[a, a], [b, c]],
        ] {
            let mut session = Session::new();
            for state in &states {
                let edit = |project: &mut Project| {
                    *project = Project::default();
                    for (original, proxy) in state {
                        let id = project.add_item(original, Label::None, None, ItemKind::Footage(medium(original)));
                        project.items.get_mut(&id).expect("the item").proxy = Some(Box::new(Proxy { footage: medium(proxy), enabled: true }));
                    }
                };
                session
                    .edit("Edit", None, |project, _| {
                        edit(project);
                        Ok(())
                    })
                    .expect("the edit is made");
            }
            let asked = Arc::new(Asked { answer: true, paths: Mutex::default() });
            session.services = Arc::clone(&asked) as Arc<dyn Services>;
            let open = look(&mut session, None);
            keep_in_history(&mut session, None, open);
            let mut asks = BTreeMap::new();
            for path in asked.paths.lock().expect("the record").iter() {
                *asks.entry(path.clone()).or_insert(0) += 1;
            }
            // The check asks for a medium as it looks and again as it writes.
            let once: BTreeMap<_, _> =
                states.iter().flatten().flat_map(|(original, proxy)| [original, proxy]).map(|name| (at(scratch.path(), name), 2)).collect();
            assert_eq!(asks, once, "{states:?}");
        }
    }

    /// The path of each of the media of the project's one item, and whether it is missing.
    fn told(session: &Session) -> Vec<(String, bool)> {
        session.project.items.values().flat_map(media).flatten().map(|medium| (medium.path.clone(), medium.missing)).collect()
    }

    /// Where a call gave an item another original or another proxy, the one it gave stays, and an undo leaves the
    /// one before it and the medium the call left alone each where it was found.
    #[test]
    fn a_replaced_original_or_proxy_and_the_medium_beside_it_are_each_told_by_themselves() {
        let (_scratch, old, new, former) = moved(|at| Folders::inside(at.to_path_buf(), ""));
        for file in ["clip.png", "small.png", "other.png"] {
            std::fs::write(new.join(file), b"a medium").expect("the medium is written");
        }
        let now = |names: [&str; 2]| names.map(|name| (at(&new, name), false));
        for (replaced, open) in [(0, ["other.png", "small.png"]), (1, ["clip.png", "other.png"])] {
            let mut session = Session::new();
            let project = Arc::make_mut(&mut session.project);
            let id = project.add_item("clip", Label::None, None, ItemKind::Footage(footage(at(&old, "clip.png"), Vec::new())));
            project.items.get_mut(&id).expect("the item").proxy = Some(Box::new(Proxy { footage: footage(at(&old, "small.png"), Vec::new()), enabled: true }));
            let replace = |project: &mut Project| {
                let medium = project.items.get_mut(&id).and_then(|item| media_mut(item).into_iter().nth(replaced)).flatten();
                medium.expect("the medium").path = at(&new, "other.png");
            };
            session
                .edit("Replace", None, |project, _| {
                    replace(project);
                    Ok(())
                })
                .expect("the medium is replaced");
            let found = look(&mut session, Some(&former));
            keep_in_history(&mut session, Some(&former), found);
            assert_eq!(told(&session), now(open));
            session.execute("edit.undo", json!({})).expect("the medium is back");
            assert_eq!(told(&session), now(["clip.png", "small.png"]), "{open:?}, undone");
        }
    }

    /// An undo gives back what the project said of a medium before the call interpreted it anew, at the place it was
    /// found.
    #[test]
    fn an_undo_gives_back_a_medium_as_it_was_interpreted() {
        let (_scratch, old, new, former) = moved(|at| Folders::inside(at.to_path_buf(), ""));
        std::fs::write(new.join("clip.png"), b"a medium").expect("the medium is written");
        let mut session = Session::new();
        let clip = |root: &Path, loop_count| ItemKind::Footage(Footage { loop_count, ..footage(at(root, "clip.png"), Vec::new()) });
        let id = Arc::make_mut(&mut session.project).add_item("clip", Label::None, None, clip(&old, 1));
        let interpret = |project: &mut Project| project.items.get_mut(&id).expect("the item").kind = clip(&old, 3);
        session
            .edit("Interpret Footage", None, |project, _| {
                interpret(project);
                Ok(())
            })
            .expect("the medium is interpreted");
        let open = look(&mut session, Some(&former));
        keep_in_history(&mut session, Some(&former), open);
        assert_eq!(session.project.items.get(&id).map(|item| &item.kind), Some(&clip(&new, 3)));
        session.execute("edit.undo", json!({})).expect("the edit is undone");
        assert_eq!(session.project.items.get(&id).map(|item| &item.kind), Some(&clip(&new, 1)));
    }

    /// EffectCraft looks for an original beside the project and for no proxy, so one file that is both is found as
    /// the one and missing as the other, in the project open and after an undo alike. Items that interpret the file
    /// differently are each told so, and items that name it and its proxy in the same way are each told what the one
    /// look that was asked about them found, also where the call deleted them.
    #[test]
    fn a_file_found_as_an_original_is_not_found_as_a_proxy() {
        let scratch = tempfile::tempdir().expect("a scratch folder");
        std::fs::write(scratch.path().join("clip.png"), b"a medium").expect("the medium is written");
        let each = [(at(scratch.path(), "clip.png"), false), ("/gone/clip.png".into(), true)];
        let all = [each.clone(), each.clone(), each].concat();
        for (deletes, open) in [(false, all.clone()), (true, Vec::new())] {
            let mut session = Session::new();
            let project = Arc::make_mut(&mut session.project);
            for loop_count in [1, 1, 3] {
                let gone = Footage { loop_count, ..footage("/gone/clip.png".into(), Vec::new()) };
                let id = project.add_item("clip", Label::None, None, ItemKind::Footage(gone.clone()));
                project.items.get_mut(&id).expect("the item").proxy = Some(Box::new(Proxy { footage: gone, enabled: true }));
            }
            session.execute("file.saveAs", json!({"path": at(scratch.path(), "moved.ecproj")})).expect("the project is saved");
            session
                .edit("Edit", None, |project, _| {
                    project.items.retain(|_, _| !deletes);
                    project.add_item("folder", Label::None, None, ItemKind::Folder);
                    Ok(())
                })
                .expect("the edit is made");
            let found = look(&mut session, None);
            keep_in_history(&mut session, None, found);
            assert_eq!(told(&session), open);
            session.execute("edit.undo", json!({})).expect("the edit is undone");
            assert_eq!(told(&session), all, "undone, the items deleted: {deletes}");
        }
    }

    /// A path the engine does not follow, as one on a share the project is not on, is not asked for
    /// (`crates/engine/src/footage/doc_path.rs`), only looked for beside the project, for a medium the call deleted
    /// as for one of the project open.
    #[test]
    fn a_path_the_engine_does_not_follow_is_not_asked_for_in_the_history_either() {
        let scratch = tempfile::tempdir().expect("a scratch folder");
        let project = at(scratch.path(), "shared.ecproj");
        let mut session = Session::new();
        let shared = "//server/share/clip.png";
        let medium = ItemKind::Footage(footage(shared.into(), Vec::new()));
        Arc::make_mut(&mut session.project).add_item("clip", Label::None, None, medium);
        session.execute("file.saveAs", json!({"path": project})).expect("the project is saved");
        session.execute(OPEN, json!({"path": project})).expect("the project opens");
        let asked = Arc::new(Asked { answer: false, paths: Mutex::default() });
        session.services = Arc::clone(&asked) as Arc<dyn Services>;
        session.execute("project.delete", json!({"items": ["clip"]})).expect("the medium is deleted");
        let open = look(&mut session, None);
        keep_in_history(&mut session, None, open);
        let asked = asked.paths.lock().expect("the record").clone();
        assert!(asked.contains(&at(scratch.path(), "clip.png")) && !asked.iter().any(|path| path == shared), "beside the project alone: {asked:?}");
        session.execute("edit.undo", json!({})).expect("the medium is back");
        assert!(session.project.items.values().any(Item::has_missing_footage), "it is told as missing");
    }

    /// A sequence is there while any of its frames is, so one whose first frame is gone is named where the
    /// rest are, every frame alike; so is a proxy; and a medium whose file is still where the project names
    /// it stays there, while its own proxy follows on its own. A project an edit has changed since its
    /// opening keeps saying so, and a step undone since stays on its branch.
    #[test]
    fn a_sequence_and_a_proxy_follow_the_root_whole() {
        let (_scratch, old, new, former) = moved(|at| Folders::inside(at.to_path_buf(), ""));
        std::fs::create_dir(&old).expect("a folder where it stood");
        for file in [new.join("run_2.png"), new.join("proxy.png"), new.join("kept.png"), new.join("proxy-only.png"), old.join("kept.png")] {
            std::fs::write(file, b"a medium").expect("the medium is written");
        }
        let run = |root: &Path| ["run_1.png", "run_2.png", "run_3.png"].map(|frame| at(root, frame)).to_vec();
        for edited in [false, true] {
            let mut session = Session::new();
            let project = Arc::make_mut(&mut session.project);
            let sequence = project.add_item("run", Label::None, None, ItemKind::Footage(footage(at(&old, "run_1.png"), run(&old))));
            let kept = project.add_item("kept", Label::None, None, ItemKind::Footage(footage(at(&old, "kept.png"), Vec::new())));
            if let Some(item) = project.items.get_mut(&kept) {
                item.proxy = Some(Box::new(Proxy { footage: footage(at(&old, "proxy-only.png"), Vec::new()), enabled: true }));
            }
            if let Some(item) = project.items.get_mut(&sequence) {
                item.proxy = Some(Box::new(Proxy { footage: footage(at(&old, "proxy.png"), Vec::new()), enabled: true }));
            }
            session.mark_saved();
            // Two steps undone, the first of which the second left on a branch growing from this state.
            for command in ["comp.new", "edit.undo", "comp.new", "edit.undo"] {
                session.execute(command, json!({})).expect("the step runs");
            }
            if edited {
                session.mark_unsaved();
            }
            follow_roots(&mut session, &former);
            let shown = |id| match session.project.items.get(&id).map(|item| (&item.kind, &item.proxy)) {
                Some((ItemKind::Footage(footage), proxy)) => {
                    (footage.path.clone(), footage.sequence.clone(), proxy.as_ref().map(|proxy| proxy.footage.path.clone()))
                }
                _ => panic!("the item is footage"),
            };
            assert_eq!(shown(sequence), (at(&new, "run_1.png"), run(&new), Some(at(&new, "proxy.png"))));
            assert_eq!(
                shown(kept),
                (at(&old, "kept.png"), Vec::new(), Some(at(&new, "proxy-only.png"))),
                "a proxy follows the root on its own, where its item's original stays"
            );
            assert_eq!(session.is_dirty(), edited, "following the root is no change of the project's");
            assert!(session.history.undo.is_empty() && session.events.contains(&Event::PurgeCaches));
            let grows_here: Vec<bool> = session.history.branches.iter().map(|branch| Arc::ptr_eq(&branch.parent, &session.project)).collect();
            assert_eq!(grows_here, [true], "the undone step's branch grows from the state followed");
        }
    }

    /// Two projects saved in a folder of their own, each showing a medium, a file there no project is at, and a
    /// session that has opened the first and then begun a new one, so an earlier call's opening stands in its
    /// journal.
    fn two_projects() -> (tempfile::TempDir, [String; 3], Session) {
        let folder = tempfile::tempdir().expect("a scratch folder");
        let [a, b, c] = ["a.ecproj", "b.ecproj", "c.ecproj"].map(|name| at(folder.path(), name));
        let mut session = Session::new();
        let medium = ItemKind::Footage(footage(at(folder.path(), "clip.png"), Vec::new()));
        Arc::make_mut(&mut session.project).add_item("clip", Label::None, None, medium);
        for file in [&a, &b] {
            session.execute("file.saveAs", json!({"path": file})).expect("the project is saved");
        }
        session.execute(OPEN, json!({"path": a})).expect("the first opens");
        session.execute("file.newProject", json!({})).expect("a new project");
        (folder, [a, b, c], session)
    }

    /// Whether a call of `commands` leaves open a project to check, each command run whether or not one before
    /// it failed.
    fn leaves_live(session: &mut Session, commands: &[(&str, Value)]) -> bool {
        let mut opened = Opened::default();
        for (command, params) in commands {
            opened.reaches(session);
            let _ = session.execute(command, params.clone());
        }
        opened.ends(session);
        opened.is_live(session)
    }

    /// Hold whether each of `calls`, made for the files of [`two_projects`] and run on projects of its own, leaves
    /// open a project to check.
    fn hold(live: bool, calls: impl Fn(&[String; 3]) -> Vec<Vec<(&'static str, Value)>>) {
        for index in 0..calls(&two_projects().1).len() {
            let (_folder, files, mut session) = two_projects();
            let commands = calls(&files).swap_remove(index);
            assert_eq!(leaves_live(&mut session, &commands), live, "whether {commands:?} leaves a project to check open");
        }
    }

    /// The opening of `file`.
    fn open(file: &str) -> (&'static str, Value) {
        (OPEN, json!({"path": file}))
    }

    /// The save of the open project to `file`.
    fn save_as(file: &str) -> (&'static str, Value) {
        ("file.saveAs", json!({"path": file}))
    }

    /// The import of the project at `file` into the open one.
    fn import_project(file: &str) -> (&'static str, Value) {
        ("file.importProject", json!({"path": file}))
    }

    /// The start of a new project, and a command that fails.
    fn steps() -> [(&'static str, Value); 2] {
        [("file.newProject", json!({})), ("comp.info", json!({"comp": "nope"}))]
    }

    /// A batch of `steps`.
    fn batch(atomic: bool, steps: &[(&str, Value)]) -> (&'static str, Value) {
        let steps: Vec<Value> = steps.iter().map(|(command, params)| json!({"id": command, "params": params})).collect();
        ("engine.batch", json!({"atomic": atomic, "steps": steps}))
    }

    /// A project the call put in the session is live while it is open where the session stands: one it opened,
    /// read again or began, a saved project imported into it or not; after an edit, a failed command and any save;
    /// as a step of a batch, one that kept its steps when a later one failed among them; and after a rolled-back
    /// batch that left the session where the project stands, or once it is saved where the batch left the session.
    #[test]
    fn a_project_the_call_put_in_the_session_and_leaves_open_is_live() {
        hold(true, |[a, b, c]| {
            let [new, fails] = steps();
            let save = ("file.save", json!({}));
            let rolled_back = |step: &(&'static str, Value)| batch(true, &[step.clone(), fails.clone()]);
            let mut calls = vec![
                vec![open(a)],
                vec![open(b), ("file.openRecent", json!({"path": a}))],
                vec![open(a), ("file.revert", json!({}))],
                vec![open(a), ("comp.new", json!({})), save.clone(), ("file.save", json!({"path": a}))],
                vec![new.clone(), open(a), fails.clone(), open("/no/such.ecproj")],
                vec![batch(true, &[new.clone(), open(a), ("comp.new", json!({}))])],
                vec![batch(false, &[new.clone(), open(a), fails.clone(), new.clone()])],
                vec![batch(false, &[new.clone(), fails.clone(), open(a)])],
                vec![open(a), save_as(c)],
                vec![open(a), ("file.incrementAndSave", json!({}))],
                vec![batch(true, &[open(a), save_as(c)])],
                vec![new.clone(), save_as(c)],
                vec![new.clone(), import_project(a)],
                vec![new.clone(), import_project(a), save_as(c)],
                vec![open(a), rolled_back(&("comp.new", json!({})))],
                vec![open(a), rolled_back(&open(a))],
                vec![open(a), rolled_back(&save_as(c))],
                vec![open(a), rolled_back(&open(b)), save.clone()],
                vec![open(a), rolled_back(&open(b)), save_as(c)],
                vec![open(a), rolled_back(&new), save_as(a)],
                vec![new.clone(), rolled_back(&open(b)), save],
            ];
            for (replacement, given) in [
                ("file.newProject", json!({})),
                ("file.openDemoProject", json!({})),
                ("file.closeProject", json!({})),
                ("templates.create", json!({"id": "lower-third"})),
            ] {
                let replace = (replacement, given);
                calls.extend([
                    vec![open(a), replace.clone()],
                    vec![batch(true, &[open(a), replace.clone()])],
                    vec![batch(true, &[open(a), replace, save_as(a)])],
                ]);
            }
            calls
        });
    }

    /// Nothing is live when the call put no project in the session, or a rolled-back batch took it back, whatever
    /// file the session stands at; nor when such a batch left the session at the file of another project than the
    /// open one, or at none, which a footage check of the call's own does not change.
    #[test]
    fn a_project_the_call_put_nowhere_or_that_stands_elsewhere_is_not_live() {
        hold(false, |[a, b, _]| {
            let [new, fails] = steps();
            let rolled_back = |step: &(&'static str, Value)| batch(true, &[step.clone(), fails.clone()]);
            vec![
                Vec::new(),
                vec![("comp.new", json!({}))],
                vec![open("/no/such.ecproj")],
                vec![rolled_back(&open(a))],
                vec![batch(true, &[batch(true, &[open(a)])])],
                vec![open(a), rolled_back(&open(b))],
                vec![open(a), rolled_back(&open(b)), ("footage.check", json!({"wait": true}))],
                vec![open(a), rolled_back(&new)],
                vec![new.clone(), rolled_back(&open(b))],
            ]
        });
    }

    /// A failed atomic batch puts back what the project was last saved as, so a saved project reads as saved, unless
    /// a step set that anew: a save of what the batch had made, a project put in the session, or a check or a reload
    /// that marked its media. An app is told so in both integration guides, which say what such a batch leaves.
    #[test]
    fn a_rolled_back_batch_leaves_a_saved_project_saved_unless_a_step_set_that_anew() {
        let calls = |[a, b, c]: &[String; 3]| {
            let comp = ("comp.new", json!({}));
            let alone = |command| vec![(command, json!({}))];
            [
                (true, vec![comp.clone()]),
                (true, vec![import_project(b)]),
                (true, alone("file.save")),
                (false, vec![comp.clone(), save_as(a)]),
                (false, vec![comp, save_as(c)]),
                (false, vec![open(a)]),
                (false, vec![open(b)]),
                (false, alone("file.revert")),
                (false, alone("file.newProject")),
                (false, alone("file.closeProject")),
                (false, vec![("footage.check", json!({"wait": true}))]),
                (false, alone("footage.reloadChanged")),
            ]
        };
        let [_, fails] = steps();
        for index in 0..calls(&two_projects().1).len() {
            let (_folder, files, mut session) = two_projects();
            session.execute(OPEN, json!({"path": files[0]})).expect("the first opens");
            let (project, saved) = (Arc::clone(&session.project), Arc::clone(&session.saved_project));
            let (stays, mut steps) = calls(&files)[index].clone();
            steps.push(fails.clone());
            let (command, params) = batch(true, &steps);
            session.execute(command, params).expect_err("the last step fails");
            assert!(Arc::ptr_eq(&project, &session.project), "{steps:?}: the project is put back");
            assert_eq!(Arc::ptr_eq(&saved, &session.saved_project), stays, "{steps:?}: what it was last saved as is put back");
            let summary = session.execute("project.summary", json!({})).expect("a summary");
            assert_eq!(summary["dirty"], json!(!stays), "{steps:?}: whether it reads as one with unsaved edits");
        }
    }

    /// A project an earlier call put in the session is no later call's to check, one that saves it, there or
    /// elsewhere, among them.
    #[test]
    fn a_project_an_earlier_call_opened_is_not_live() {
        let (_folder, [a, _, c], mut session) = two_projects();
        assert!(leaves_live(&mut session, &[open(&a)]), "the call that opened it");
        for later in [("comp.new", json!({})), ("file.save", json!({})), save_as(&c)] {
            assert!(!leaves_live(&mut session, std::slice::from_ref(&later)), "a later call: {later:?}");
        }
    }

    /// A pass that finds nothing to write in a state leaves that very allocation alone: only media a look
    /// found as other than the state holds are written, and a state with no such media stays as it was.
    /// The pass also tells no caches, having changed nothing the session shows.
    #[test]
    fn a_state_with_nothing_to_find_keeps_its_allocation() {
        let (_scratch, old, new, former) = moved(|at| Folders::inside(at.to_path_buf(), ""));
        std::fs::write(new.join("clip.png"), b"a medium").expect("the medium is written");
        let mut session = Session::new();
        Arc::make_mut(&mut session.project).add_item("clip", Label::None, None, ItemKind::Footage(footage(at(&old, "clip.png"), Vec::new())));
        session.execute("comp.new", json!({})).expect("the edit is made");
        let open = look(&mut session, Some(&former));
        keep_in_history(&mut session, Some(&former), open);
        // Every medium a look could find is found: a pass over the same history writes nothing anywhere.
        let held: Vec<Arc<Project>> = session.history.undo.iter().map(|(_, state)| Arc::clone(state)).collect();
        assert!(!held.is_empty(), "the edit left states for the pass to pass over");
        let open = look(&mut session, None);
        let purges = session.events.iter().filter(|event| matches!(event, Event::PurgeCaches)).count();
        keep_in_history(&mut session, None, open);
        for (before, now) in held.iter().zip(session.history.undo.iter().map(|(_, state)| state)) {
            assert!(Arc::ptr_eq(before, now), "a state with nothing to find kept its allocation");
        }
        assert_eq!(purges, session.events.iter().filter(|event| matches!(event, Event::PurgeCaches)).count(), "the pass told no caches");
    }

    /// A call writes no state left over from a project it did not open: an opening empties the session's
    /// history, and items two projects share an id by carry no path the other's look could send across.
    #[test]
    fn states_from_a_project_the_call_did_not_open_hold_nothing_the_call_found() {
        let (_scratch, old, new, former) = moved(|at| Folders::inside(at.to_path_buf(), ""));
        for file in ["x.png", "p.png"] {
            std::fs::write(new.join(file), b"a medium").expect("a medium is written");
        }
        let (x_file, p_file) = (new.join("x.ecproj"), new.join("p.ecproj"));
        let mut first = Session::new();
        let x_id = Arc::make_mut(&mut first.project).add_item("x", Label::None, None, ItemKind::Footage(footage(at(&old, "x.png"), Vec::new())));
        first.execute("file.saveAs", json!({"path": x_file.display().to_string()})).expect("the first project is saved");
        let mut second = Session::new();
        let p_id = Arc::make_mut(&mut second.project).add_item("p", Label::None, None, ItemKind::Footage(footage(at(&old, "p.png"), Vec::new())));
        second.execute("file.saveAs", json!({"path": p_file.display().to_string()})).expect("the second project is saved");
        assert_eq!(x_id, p_id, "each project's only item took the same id");
        // The session holds the first project from an earlier call, with an edit and a branch of its own.
        let mut session = Session::new();
        session.execute("file.open", json!({"path": x_file.display().to_string()})).expect("an earlier call opens the first project");
        session.execute("comp.new", json!({})).expect("the edit is made");
        session.execute("edit.undo", json!({})).expect("the edit is undone");
        session.execute("comp.new", json!({})).expect("a branch grows from the undone step");
        watching(&mut session, Some(&former), None, |session| -> Result<(), effectcraft_engine::EngineError> {
            session.execute("file.open", json!({"path": p_file.display().to_string()}))?;
            session.execute("comp.new", json!({})).map(|_| ())
        })
        .expect("the call opens the second project and edits");
        let paths = |project: &Project| project.items.values().flat_map(media).flatten().map(|named| named.path.clone()).collect::<Vec<_>>();
        let held: Vec<&Arc<Project>> = session
            .history
            .undo
            .iter()
            .map(|(_, state)| state)
            .chain(session.history.redo.iter().map(|(_, state)| state))
            .chain(session.history.branches.iter().flat_map(|branch| std::iter::once(&branch.parent).chain(branch.steps.iter().map(|(_, state)| state))))
            .collect();
        assert_eq!(held.len(), 1, "the opening emptied the first project's states, and the call's edit left one");
        let [only] = held.as_slice() else { panic!("the call left exactly one state") };
        let named = paths(only);
        assert!(!named.iter().any(|path| path.contains("x.png")), "no state holds a word of the project the call did not open: {named:?}");
        assert!(named.contains(&at(&new, "p.png")), "the state the call left names the medium it opened where the look found it: {named:?}");
    }
}
