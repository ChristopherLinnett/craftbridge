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
//! that switch off, and every door that can open a project runs its call through [`watching`]: `open` and
//! `new`, `exec`, `run`, `replay` and each tool call of `mcp`.
//!
//! The check looks for what moved under the project's own folder alone. The copies staged for the app
//! ([`crate::staging`]) and the bundle's files lie elsewhere, and move with the container and the bundle,
//! so before the check each medium that is not where the project names it, below a root this app is
//! recorded to have had, is named at its place below that root now ([`follow_roots`]).
//!
//! The check belongs to the opening that is live when the call ends, whatever the call answers: a `run`, a
//! batch that keeps its steps or a replay can fail after its opening, and the project it leaves open is the
//! one the app's next call reads. So the rule reads what each command did to the session, as the next is
//! reached ([`Opened`]), and never how the call ended; nothing is kept from one call to the next.

use std::iter;
use std::path::Path;
use std::sync::{Arc, Mutex, PoisonError};

use craftbridge_core::former_roots::FormerRoots;
use effectcraft_engine::project::{Footage, ItemKind};
use effectcraft_engine::{CommandGate, Event, Session, footage_check};
use serde_json::Value;

use crate::gate::{Gated, OnSession};
use crate::session::restate;

/// The command that opens the project at `path`, the one the MCP tool `open_project` runs for a path.
pub(crate) const OPEN: &str = "file.open";

/// The command that reads the session's own file again. The journal holds it as an opening of that file,
/// but it is a command of its own, which the rule does not count as one.
const REVERT: &str = "file.revert";

/// Every other command a confined session runs that replaces the project, each through
/// `Session::replace_project`: a new project, the demo, closing the project, a project made from a
/// template, and a tutorial step whose Show me opens the demo (`crates/engine/src/cmd/file.rs`:15-41,
/// `crates/engine/src/cmd/file_more.rs`:98-101, `crates/engine/src/home/templates.rs`:818-841,
/// `crates/engine/src/home/learn.rs`:148-156, :422-431). The registry marks no command as one that
/// replaces the project (`crates/engine/src/cmd.rs`:106-121), so they are named here. The shutdown scripts
/// replace it too (`crates/engine/src/cmd/scripts.rs`:429-433), but the confinement refuses every command
/// that runs a script.
const REPLACEMENTS: [&str; 5] = ["file.newProject", "file.openDemoProject", "file.closeProject", "templates.create", "learn.step"];

/// What the commands of one call have opened, told from the session as each is reached and as the last ends.
#[derive(Default)]
struct Opened {
    /// The command reached last, with the count of projects the session had held and the state of its
    /// history then.
    reached: Option<(String, u64, u64)>,
    /// The file the project now open was read from, when the call opened it and left it standing there.
    file: Option<String>,
}

impl Opened {
    /// The session reaches `command`, so the one before it has ended.
    fn reaches(&mut self, session: &Session, command: &str) {
        self.ends(session);
        self.reached = Some((command.to_string(), session.script_ui.project_epoch, session.history.current_id));
    }

    /// The command reached last has ended. One that put another project in the session has moved the count,
    /// which no rollback moves back, and given its history a state no other has, which the rollback of a
    /// batch takes back with the project (`crates/engine/src/cmd/batch.rs`:119-121). What was read is the
    /// latest replacement the engine's journal holds, where each command that succeeded stands, a batch's
    /// steps as commands of their own, and an opening under the file it read
    /// (`crates/engine/src/session/dispatch.rs`:52-64): so an opening counts though a later step of its
    /// batch failed, and not when its batch was rolled back or replaced the project again. A replacement that
    /// failed once it had replaced, a template's project whose file could not be written, is in no journal,
    /// but no replacement except an opening leaves the session at a file it was read from, so an earlier
    /// opening is not taken for it.
    fn ends(&mut self, session: &Session) {
        let Some((command, projects, state)) = self.reached.take() else { return };
        if session.script_ui.project_epoch == projects || session.history.current_id == state {
            return;
        }
        let replaced = session.journal.iter().rev().find(|(ran, _)| ran == OPEN || REPLACEMENTS.contains(&ran.as_str()));
        let read = replaced.filter(|(ran, _)| ran == OPEN && command != REVERT).and_then(|(_, params)| params.get("path")?.as_str());
        self.file = read.filter(|read| session.path.as_deref() == Some(*read)).map(str::to_string);
    }

    /// Whether the project open in `session`, once the call's last command has ended, is one the call read
    /// from the file the session stands at: not one it has since saved to another file, nor one that a
    /// batch which opened another before it was rolled back left standing at that other's file.
    fn is_live(&self, session: &Session) -> bool {
        self.file.is_some() && self.file == session.path
    }
}

/// Run `call`, one call of an app, on `host`, asking `gate` of each command it reaches, and then check the
/// opening it leaves live ([`Opened::is_live`]): the project's media are followed to where the app's roots,
/// `former`, are now ([`follow_roots`]; a server no app holds has none), and EffectCraft's footage check,
/// which looks for media beside the file the session stands at, runs over the whole project and is waited
/// for, so its findings are written before the call answers. The call answers its own answer whatever the
/// check found: how the check ended, done or failed, is written into the session's job log
/// (`crates/engine/src/background/jobs.rs`:116-192), where `jobs.list` reads it, and a project that names no
/// media is checked without a record.
pub(crate) fn watching<H: OnSession, T>(host: &mut H, former: Option<&FormerRoots>, gate: Option<CommandGate>, call: impl FnOnce(&mut H) -> T) -> T {
    let opened = Arc::new(Mutex::new(Opened::default()));
    let noted = Arc::clone(&opened);
    let noting: CommandGate = Arc::new(move |session: &mut Session, command: &str, params: &Value| {
        noted.lock().unwrap_or_else(PoisonError::into_inner).reaches(session, command);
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
            let _ended = footage_check::start(session, None, true);
        }
    }
    answered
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
    /// Two projects saved in a folder of their own, and a session that has opened the first and then begun a
    /// new one, so an earlier call's opening stands in its journal.
    fn two_projects() -> (tempfile::TempDir, [String; 2], Session) {
        let folder = tempfile::tempdir().expect("a scratch folder");
        let files = ["a.ecproj", "b.ecproj"].map(|name| at(folder.path(), name));
        let mut session = Session::new();
        for file in &files {
            session.execute("file.saveAs", json!({"path": file})).expect("the project is saved");
        }
        session.execute(OPEN, json!({"path": files[0]})).expect("the first opens");
        session.execute("file.newProject", json!({})).expect("a new project");
        (folder, files, session)
    }

    /// Whether a call of `commands` leaves an opening live, each command run whether or not one before it failed.
    fn leaves_live(session: &mut Session, commands: &[(&str, Value)]) -> bool {
        let mut opened = Opened::default();
        for (command, params) in commands {
            opened.reaches(session, command);
            let _ = session.execute(command, params.clone());
        }
        opened.ends(session);
        opened.is_live(session)
    }

    /// The opening of `file`.
    fn open(file: &str) -> (&'static str, Value) {
        (OPEN, json!({"path": file}))
    }

    /// A replacement of the project that opens no file, and a command that fails.
    fn steps() -> [(&'static str, Value); 2] {
        [("file.newProject", json!({})), ("comp.info", json!({"comp": "nope"}))]
    }

    /// A batch of `steps`.
    fn batch(atomic: bool, steps: &[(&str, Value)]) -> (&'static str, Value) {
        let steps: Vec<Value> = steps.iter().map(|(command, params)| json!({"id": command, "params": params})).collect();
        ("engine.batch", json!({"atomic": atomic, "steps": steps}))
    }

    /// An opening is live when the project it read is open and the session stands at its file: after an edit
    /// and a save there, after a command that failed or a rolled-back batch that opened nothing else, and as a
    /// step of a batch, one that kept its steps when a later one failed among them.
    #[test]
    fn an_opening_whose_project_is_open_at_its_file_is_live() {
        let (_folder, [a, b], mut session) = two_projects();
        let [new, fails] = steps();
        for commands in [
            vec![open(&a)],
            vec![open(&b), ("file.openRecent", json!({"path": a}))],
            vec![open(&a), ("comp.new", json!({})), ("file.save", json!({})), ("file.save", json!({"path": a}))],
            vec![new.clone(), open(&a), fails.clone(), open("/no/such.ecproj")],
            vec![open(&a), batch(true, &[("comp.new", json!({})), fails.clone()])],
            vec![batch(true, &[new.clone(), open(&a), ("comp.new", json!({}))])],
            vec![batch(false, &[new.clone(), open(&a), fails, new])],
        ] {
            assert!(leaves_live(&mut session, &commands), "{commands:?} leaves its opening live");
        }
    }

    /// No opening of the call is live when it made none, whatever file the session stands at; when another
    /// replacement came after it, a revert to the same file among them; when the project was saved to another
    /// file; and when a batch that was rolled back made it, or left the session at another project's file.
    #[test]
    fn an_opening_undone_or_moved_from_its_file_is_not_live() {
        let (folder, [a, b], mut session) = two_projects();
        let [new, fails] = steps();
        let save_as = |file: &str| ("file.saveAs", json!({"path": file}));
        let other = at(folder.path(), "c.ecproj");
        let (tutorial, show_me) = (("learn.start", json!({"id": "track-attach"})), ("learn.step", json!({"action": "showMe"})));
        let mut calls = vec![
            Vec::new(),
            vec![("comp.new", json!({}))],
            vec![open("/no/such.ecproj")],
            vec![new.clone(), save_as(&a)],
            vec![batch(true, &[new.clone(), save_as(&a)])],
            vec![open(&a), save_as(&other)],
            vec![open(&a), ("file.incrementAndSave", json!({}))],
            vec![batch(true, &[open(&a), save_as(&other)])],
            vec![open(&a), ("file.revert", json!({}))],
            vec![batch(true, &[open(&a), fails.clone()])],
            vec![open(&a), batch(true, &[open(&b), fails.clone()])],
            vec![batch(false, &[new, fails, open(&a)])],
            vec![batch(true, &[batch(true, &[open(&a)])])],
            vec![tutorial.clone(), open(&a), show_me.clone()],
            vec![tutorial, batch(true, &[open(&a), show_me, save_as(&a)])],
            vec![open(&a), ("templates.create", json!({"id": "lower-third", "projectPath": "/no/such/folder/d.ecproj"})), save_as(&a)],
        ];
        for replacement in ["file.newProject", "file.openDemoProject", "file.closeProject", "templates.create"] {
            let replace = (replacement, json!({"id": "lower-third"}));
            calls.extend([
                vec![open(&a), replace.clone()],
                vec![batch(true, &[open(&a), replace.clone()])],
                vec![batch(true, &[open(&a), replace, save_as(&a)])],
            ]);
        }
        for commands in calls {
            assert!(!leaves_live(&mut session, &commands), "{commands:?} leaves no opening of its own live");
        }
    }
}
