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
//! that switch off, and every door that can open a project runs
//! [`after_call`] once its call has run: `open` and `new`, `exec`, `run`, `replay` and each tool call
//! of `mcp`.
//!
//! The check looks for what moved under the project's own folder alone. The copies staged for the app
//! ([`crate::staging`]) and the bundle's files lie elsewhere, and move with the container and the bundle,
//! so before the check each medium that is not where the project names it, below a root this app is
//! recorded to have had, is named at its place below that root now ([`follow_roots`]).
//!
//! The rule reads the call's own commands, in the order it ran them, and whether the call succeeded,
//! and nothing else: nothing is kept from one call to the next, and a failed call runs no check.

use std::iter;
use std::path::Path;
use std::sync::Arc;

use craftbridge_core::former_roots::FormerRoots;
use effectcraft_automation::Backend;
use effectcraft_engine::project::{Footage, ItemKind};
use effectcraft_engine::{Event, Session, footage_check};
use serde_json::Value;

use crate::methods::reached;

/// The command that opens the project at `path`, the one the MCP tool `open_project` runs for a path.
pub(crate) const OPEN: &str = "file.open";

/// The commands that open a file into the session: the project is read from the file, and the session
/// stands at it (`crates/engine/src/cmd/file.rs`:43-84; `file.openRecent` opens through the same
/// function, `crates/engine/src/cmd/settings.rs`:226-232).
const OPENINGS: [&str; 2] = [OPEN, "file.openRecent"];

/// Every other command a confined session runs that replaces the project, each through
/// `Session::replace_project`: a new project, the demo, a revert, closing the project, a project made
/// from a template, and a tutorial step whose Show me opens the demo (`crates/engine/src/cmd/file.rs`:15-41,
/// :122-125, `crates/engine/src/cmd/file_more.rs`:98-101, `crates/engine/src/home/templates.rs`:818-841,
/// `crates/engine/src/home/learn.rs`:148-156, :422-431). A revert reads the session's own file again, but
/// it is a command of its own, which the rule does not count as an opening. The registry marks no
/// command as one that replaces the project (`crates/engine/src/cmd.rs`:106-121), so they are named
/// here. The shutdown scripts replace it too (`crates/engine/src/cmd/scripts.rs`:429-433), but the
/// confinement refuses every command that runs a script, so no call that succeeds runs them.
const REPLACEMENTS: [&str; 6] = ["file.newProject", "file.openDemoProject", "file.revert", "file.closeProject", "templates.create", "learn.step"];

/// Whether a command saves the project to a file the session may not have stood at, and so stands the
/// session at that file: a save as, an increment and save, and a save given a `path`, which is read as
/// another file whatever it names, since the rule compares no paths (`crates/engine/src/cmd/file.rs`:95-120).
fn saves_elsewhere(command: &str, params: &Value) -> bool {
    matches!(command, "file.saveAs" | "file.incrementAndSave") || (command == "file.save" && params.get("path").and_then(Value::as_str).is_some())
}

/// Whether the last of `commands` that replaced the project is an opening, and none after it saved the
/// project to another file: so the project the call leaves open is the one its latest opening read,
/// and the session stands at the file it was read from. A batch is read by its steps, in the order the
/// engine runs them ([`reached`]).
fn opened<'a>(commands: impl IntoIterator<Item = (&'a str, &'a Value)>) -> bool {
    commands.into_iter().flat_map(|(command, params)| reached(command, params)).fold(false, |opened, (command, params)| {
        if OPENINGS.contains(&command) {
            true
        } else if REPLACEMENTS.contains(&command) || saves_elsewhere(command, params) {
            false
        } else {
            opened
        }
    })
}

/// The rule every door runs once its call has run, given the commands the call ran, in order: when the
/// call succeeded and [`opened`] reads them as leaving open the project its latest opening read, the
/// project's media are followed to where the app's roots, `former`, are now ([`follow_roots`]; a server no
/// app holds has none), and EffectCraft's footage check runs over the whole project and is waited for, so
/// its findings are written before the call answers. The call answers its own answer whatever the check found: how the
/// check ended, done or failed, is written into the session's job log (`crates/engine/src/background/jobs.rs`:116-192),
/// where `jobs.list` reads it, and a project that names no media is checked without a record.
pub(crate) fn after_call(backend: &mut Backend, former: Option<&FormerRoots>, succeeded: bool, commands: &[(impl AsRef<str>, Value)]) {
    if succeeded
        && opened(commands.iter().map(|(command, params)| (command.as_ref(), params)))
        && let Some(session) = backend.session()
    {
        if let Some(former) = former {
            follow_roots(session, former);
        }
        let _ended = footage_check::start(session, None, true);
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
        session.project = project;
        session.bump();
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
    /// opening keeps saying so.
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
        }
    }

    fn reads(commands: &[(&str, Value)]) -> bool {
        opened(commands.iter().map(|(command, params)| (*command, params)))
    }

    /// An opening counts when nothing after it replaced the project or saved it to another file: an edit
    /// and a save to the file the session stands at keep the project the opening read, and an opening
    /// after another replacement is the last replacement. A batch's steps count as the commands it runs.
    #[test]
    fn the_last_replacement_is_an_opening() {
        let path = json!({"path": "/c/p.ecproj"});
        for commands in [
            vec![("file.open", path.clone())],
            vec![("file.openRecent", json!({"index": 0}))],
            vec![("file.open", path.clone()), ("layer.newSolid", json!({}))],
            vec![("file.open", path.clone()), ("file.save", json!({}))],
            vec![("file.open", path.clone()), ("file.save", json!({"path": null}))],
            vec![("file.newProject", json!({})), ("file.open", path.clone())],
            vec![("engine.batch", json!({"steps": [{"command": "file.newProject"}, {"command": "file.open", "params": path}]}))],
            vec![("engine.batch", json!({"steps": [{"id": "file.open", "params": path}]}))],
        ] {
            assert!(reads(&commands), "{commands:?} leaves open the project its opening read");
        }
    }

    /// No opening, another replacement after the latest opening, or a save to another file after it,
    /// and the call is read as leaving open no project its own opening read.
    #[test]
    fn a_later_replacement_or_save_elsewhere_undoes_the_opening() {
        let open = ("file.open", json!({"path": "/c/p.ecproj"}));
        assert!(!reads(&[]), "a call that ran nothing opened nothing");
        assert!(!reads(&[("layer.newSolid", json!({}))]), "an edit opens nothing");
        for replacement in ["file.newProject", "file.openDemoProject", "file.revert", "file.closeProject", "templates.create", "learn.step"] {
            assert!(!reads(&[open.clone(), (replacement, json!({}))]), "{replacement} after the opening");
            assert!(!reads(&[("engine.batch", json!({"steps": [{"command": "file.open"}, {"command": replacement}]}))]), "{replacement} as a later step");
        }
        for (save, params) in
            [("file.saveAs", json!({"path": "/c/q.ecproj"})), ("file.incrementAndSave", json!({})), ("file.save", json!({"path": "/c/p.ecproj"}))]
        {
            assert!(!reads(&[open.clone(), (save, params.clone())]), "{save} {params} after the opening");
        }
        let nested = json!({"steps": [{"command": "engine.batch", "params": {"steps": [{"command": "file.open"}]}}]});
        assert!(!reads(&[("engine.batch", nested)]), "a batch inside a batch runs no steps");
    }
}
