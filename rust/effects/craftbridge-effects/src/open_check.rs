//! The footage check an opening runs before its call answers (AD25).
//!
//! A project names each of its media by a whole path, and the folder an app keeps its files in moves:
//! iOS gives the container a new path when the app is updated, and Android documents the data path of
//! an app moved to adopted storage as one that may change. EffectCraft's own footage check finds a
//! medium again at the same place under the project's folder once the project has moved, and marks
//! every other medium it cannot find missing, with no undo step and a saved project kept clean
//! (`crates/engine/src/footage/footage_check.rs`:30-151 at the pin). The engine starts it after an
//! opening only when the session asks, and then in the background (`crates/engine/src/cmd/file.rs`:78-82),
//! where its findings are written only when something polls the session's jobs: on a phone the engine's
//! tick, after the call has answered (AD27). A read after the call must see them, so the session leaves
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
//! (`crates/engine/src/session/dispatch.rs`:60-63), and one batch can run more than it holds. So a project the
//! call began is checked as one it opened. Its media may need it as much, when they came in with a template or
//! another project. Where they do not, the check asks the disk once for each, and reads a 3D model once more,
//! since a model has no size to be saved with.

use std::iter;
use std::path::Path;
use std::sync::{Arc, Mutex, PoisonError};

use craftbridge_core::former_roots::FormerRoots;
use effectcraft_engine::project::{Footage, ItemKind};
use effectcraft_engine::{CommandGate, Event, Session, footage_check};
use serde_json::Value;

use crate::gate::{Gated, OnSession};
use crate::session::{keep_branches, restate};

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
    /// its history, and so the state from before, but not the file (`crates/engine/src/cmd/batch.rs`:119-121),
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

/// Run `call`, one call of an app, on `host`, asking `gate` of each command it reaches, and then check the
/// project it put in the session and leaves open ([`Opened::is_live`]): the project's media are followed to
/// where the app's roots, `former`, are now ([`follow_roots`]; a server no app holds has none), and
/// EffectCraft's footage check, which looks for media beside the file the session stands at, runs over the
/// whole project and is waited for, so its findings are written before the call answers. The call answers its
/// own answer whatever the check found: how the check ended, done or failed, is written into the session's job
/// log (`crates/engine/src/background/jobs.rs`:116-192), where `jobs.list` reads it.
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
            if let Some(former) = former {
                follow_roots(session, former);
            }
            check(session);
        }
    }
    answered
}

/// Run EffectCraft's footage check over the whole project, and wait for it. It writes into a project of a new
/// allocation, one it finds nothing to write in too (`crates/engine/src/footage/footage_check.rs`:280), and the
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
    // The disk is asked first: the confinement resolves each folder of a path that is not there in turn,
    // which a sequence of missing frames in deep folders would wait for.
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
        let original = if let ItemKind::Footage(footage) = &mut item.kind { Some(footage) } else { None };
        for footage in original.into_iter().chain(item.proxy.as_mut().map(|proxy| &mut proxy.footage)) {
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
}
