//! The folders an export has for itself ([`crate::export::own_folders`]): listed before they are made, gone
//! as the export ends, and gone at the next start after a kill.

use super::earlier_files::finish;
use super::*;
use crate::export::{Place, own_folder_in, own_folders};
use rustix::io::Errno;
use std::os::unix::fs::symlink;
use std::slice::from_ref;
use std::sync::atomic::AtomicBool;

pub(super) type Failed = Box<dyn std::error::Error>;

/// The name an own folder may have.
fn named(letters: &str) -> String {
    format!(".craftbridge-export-{letters}")
}

/// Where the output of [`running`]'s export lies, and what another writer puts there.
const OUTPUT: &str = "exports/new/card.mp4";
pub(super) const THEIRS: &[u8] = b"a movie of another writer";

/// What a writer leaves in an own folder: a half-written file, a folder it made with a file in it, and a link
/// out of the container, to a photo no removal may reach.
fn leave_things_in(folder: &Path, outside: &Path) -> io::Result<()> {
    fs::write(outside.join("photo.jpg"), b"not ours")?;
    fs::create_dir_all(folder.join(".cleanup/deeper"))?;
    fs::write(folder.join(".cleanup/deeper/part"), b"half")?;
    fs::write(folder.join("card.mp4"), b"half")?;
    symlink(outside, folder.join("out"))
}

/// An export that has listed `exports/new/card.mp4` and put a finished file there, in the folder `new` that was
/// made for it, and the folder of its own beside `new`, holding what a writer leaves.
fn running(sand: &Sandbox) -> std::result::Result<(Pending, PathBuf), Failed> {
    sand.put("exports/earlier.mp4", b"a finished movie");
    let output = sand.folders.container.join(OUTPUT);
    let mut export = sand.journal().pending();
    export.list(from_ref(&output))?;
    let folders = export.own_folders(from_ref(&output))?;
    let own = folders.of(&output).ok_or("no folder")?.to_path_buf();
    finish(&folders, &output, b"another finished movie")?;
    leave_things_in(&own, &sand.outside)?;
    Ok((export, own))
}

/// How many own folders lie in `folder`.
fn own_in(folder: &Path) -> io::Result<usize> {
    Ok(fs::read_dir(folder)?.flatten().filter(|entry| entry.file_name().to_string_lossy().starts_with(&named(""))).count())
}

/// What a start answers that removes `own`, which the disk kept as its export ended, and finds nothing else.
fn left_by_an_ended_export(own: &Path) -> Recovery {
    Recovery { journal: vec![format!("removed {}, the own folder of an export that had ended", own.display())], ..Recovery::default() }
}

/// What the journal on the disk holds.
pub(super) fn journal(sand: &Sandbox) -> std::result::Result<Value, Failed> {
    Ok(serde_json::from_slice(&fs::read(sand.file())?)?)
}

/// The acceptance: a killed export's own folder goes at the next start with all it holds, after its files and
/// before the folder it made for them, and what a link in it reaches stays. One the kill came too early for,
/// listed and not made yet, is no answer at all.
#[test]
fn a_start_removes_a_killed_exports_own_folder_with_all_it_holds() -> Test {
    let sand = Sandbox::new()?;
    let (export, own) = running(&sand)?;
    export.killed();
    let removed = vec![sand.real(OUTPUT), own.clone(), sand.real("exports/new")];
    assert_eq!(sand.start()?.recovery(), &Recovery { removed, ..Recovery::default() });
    assert!(!own.exists() && !sand.file().exists(), "the folder or its entry outlived the start");
    assert!(sand.outside.join("photo.jpg").is_file() && sand.folders.container.join("exports/earlier.mp4").is_file());

    let (export, own) = running(&sand)?;
    export.killed();
    fs::remove_dir_all(&own)?;
    assert_eq!(sand.start()?.recovery().removed, [sand.real(OUTPUT), sand.real("exports/new")]);
    Ok(())
}

/// The acceptance: however an export ends, its own folder has gone when its caller hears the answer, one whose
/// caller holds its finished files included, and its outputs are dealt with as they are without one. No file it
/// listed in that folder keeps the folder.
#[test]
fn every_end_of_an_export_removes_its_own_folder() -> Test {
    for (how, holds) in [("finishes", false), ("finishes", true), ("fails", false), ("cancels", false), ("panics", false)] {
        let sand = Sandbox::new()?;
        let output = sand.folders.container.join("card.mp4");
        let (at, outside, (made, folder)) = (output.clone(), sand.outside.clone(), mpsc::channel());
        let engine = sand.start_running(Box::new(move |_, list_outputs| {
            list_outputs(from_ref(&at))?;
            let folders = own_folders(from_ref(&at))?;
            let own = folders.of(&at).unwrap().to_path_buf();
            list_outputs(&[own.join("card.mp4")])?;
            leave_things_in(&own, &outside).unwrap();
            Place::put([(folders.replaceable(&at)?, own.join("card.mp4"))], || Ok(()))?;
            made.send(own).unwrap();
            ends_as(how, Value::Null)
        }))?;
        let cancel = CancelToken::new();
        let held = holds.then(|| engine.send_request_with_progress_holding_files("export", Value::Null, |_, _, _| {}, &cancel)?.wait());
        if !holds {
            assert_eq!(engine.request_with_progress("export", Value::Null, |_, _, _| {}, &cancel).is_ok(), how == "finishes", "{how}");
        }
        assert!(!folder.recv()?.exists(), "{how}, its files held: {holds}: the folder was there when the caller had the answer");
        assert!(output.exists() == (how == "finishes") && sand.outside.join("photo.jpg").is_file(), "{how}, its files held: {holds}");
        drop(held.transpose()?);
        assert!(!sand.file().exists(), "{how}, its files held: {holds}: an entry outlived the export");
    }
    Ok(())
}

/// A folder asked for in a folder is told by that folder, and so is why there is none, whether a journal lists it or not.
#[test]
fn an_own_folder_in_a_folder_is_told_by_that_folder() -> Test {
    let sand = Sandbox::new()?;
    let folders = ["open", "shut"].map(|name| sand.real(name));
    let [open, shut] = folders.clone();
    fs::create_dir(&open)?;
    fs::create_dir(&shut)?;
    let shuts = permissions_hold(&sand)?;
    set_mode(&shut, 0o500)?;
    let told = move || {
        let [own, denied] = [own_folder_in(&folders[0])?, own_folder_in(&folders[1])?];
        Ok::<_, CraftError>((own.of(&folders[0]).map(Path::to_path_buf), denied.of(&folders[1]).is_none(), denied.replaceable(&folders[1]).map(drop)))
    };
    let (unlisted, (tell, listed)) = (told()?, mpsc::channel());
    let engine = sand.start_running(Box::new(move |_, _| {
        tell.send(told()?).unwrap();
        ends_as("finishes", Value::Null)
    }))?;
    engine.request_with_progress("export", Value::Null, |_, _, _| {}, &CancelToken::new())?;
    set_mode(&shut, 0o700)?;
    for (own, none, why) in [unlisted, listed.recv()?] {
        let own = own.ok_or("no folder")?;
        assert!(own.parent() == Some(open.as_path()) && !own.exists(), "{}", own.display());
        if shuts {
            assert_eq!((none, why), (true, Err(CraftError::io(format!("{}: {}", shut.display(), io::Error::from(Errno::ACCESS))))));
        }
    }
    Ok(())
}

/// The acceptance: a folder of the drawn form that the journal does not list as an export's own stays with
/// what it holds: one it does not list at all, which the start names nowhere, one it lists as a folder a
/// writer made, and one it lists as a file. So does a folder it lists as an export's own under a name no
/// export draws.
#[test]
fn a_start_leaves_a_folder_of_that_form_no_export_listed() -> Test {
    let sand = Sandbox::new()?;
    let (unlisted, made, file) = (named("00000000000000aa"), named("00000000000000bb"), named("00000000000000cc"));
    let undrawn = ["photos".into(), named(""), named("0123456789abcde"), named("0123456789abcdef0"), named("0123456789ABCDEF"), named("0123456789abcdeg")];
    let kept: Vec<PathBuf> = [&unlisted, &made, &file].into_iter().chain(&undrawn).map(|name| sand.put(&format!("{name}/kept.jpg"), b"not ours")).collect();
    let own: Vec<Value> = undrawn.iter().map(|name| entry(name)).collect();
    fs::write(sand.file(), json!({ OUTPUTS: [entry(&file)], FOLDERS: [entry(&made)], OWN_FOLDERS: own }).to_string())?;

    let mut recovery = sand.start()?.recovery().clone();
    assert!(kept.iter().all(|kept| kept.is_file()), "a folder lost what it held: {recovery:?}");
    recovery.refused.sort();
    let mut refused = vec![(sand.real(&file), "it is a folder, not a file an export writes".to_string())];
    refused.extend(undrawn.iter().map(|name| (sand.real(name), "it is something whose name no export draws, not a folder a writer makes".to_string())));
    refused.sort();
    assert_eq!(recovery, Recovery { untouched: vec![sand.real(&made)], refused, ..Recovery::default() });
    Ok(())
}

/// The acceptance: another engine's start leaves a running export's own folder, and what it holds, whatever a
/// journal set aside says of it: that it is a killed run's, by its own path, through a link or in another case,
/// or that a killed run made the folder it lies in.
#[test]
fn a_running_exports_own_folder_is_left_however_it_is_spelt() -> Test {
    let sand = Sandbox::new()?;
    let (export, own) = running(&sand)?;
    symlink(sand.folders.container.join("exports"), sand.folders.container.join("linked"))?;
    let name = own.file_name().ok_or("no name")?.to_string_lossy().into_owned();
    let mut spelt = vec![(OWN_FOLDERS, format!("exports/{name}")), (OWN_FOLDERS, format!("linked/{name}")), (FOLDERS, "exports".to_string())];
    if !volume_rules(&sand).case_sensitive {
        spelt.push((OWN_FOLDERS, format!("EXPORTS/{name}")));
    }
    for (key, path) in spelt {
        fs::write(sand.shelf(), json!({ OUTPUTS: [], key: [entry(&path)] }).to_string())?;
        let engine = sand.start()?;
        let recovery = Recovery { journal: Vec::new(), ..engine.recovery().clone() };
        assert_eq!((recovery, engine.recovery().journal.len()), (Recovery::default(), 1), "{path}: {:?}", engine.recovery());
        assert!(own.join(".cleanup/deeper/part").is_file(), "{path}: the running export's folder went");
        assert!(journal(&sand)?.to_string().contains(&name), "{path}: the running export's entry went");
    }
    export.clear()?;
    assert!(!own.exists() && !sand.file().exists());
    Ok(())
}

/// What proves a folder a running export's to another process is the journal's lock, which the export's process
/// holds from the ask on, an export that lists nothing else included: a start there leaves the folder and its
/// entry, and the first start after that process has gone removes both.
#[test]
fn another_processs_start_leaves_a_running_exports_own_folder() -> Test {
    let sand = Sandbox::new()?;
    let output = sand.folders.container.join("card.mp4");
    let mut export = sand.journal().pending();
    let own = export.own_folders(from_ref(&output))?.of(&output).ok_or("no folder")?.to_path_buf();
    assert!(!lock_is_free(&sand)?, "another process could take the journal while the export runs");
    export.killed();
    let theirs = held_elsewhere(&sand)?;
    let listed = journal(&sand)?;
    let engine = sand.start()?;
    assert!(own.is_dir() && engine.recovery().removed.is_empty(), "{:?}", engine.recovery());
    assert_eq!(journal(&sand)?, listed);
    drop(theirs);
    assert_eq!(sand.start()?.recovery().removed, [own]);
    Ok(())
}

/// The acceptance: a link at an own folder's name is refused, wherever it leads, and what it reaches stays; so
/// is a file there, and a folder of the name that lies past a link put on the way to it since.
#[test]
fn a_link_at_an_own_folders_name_is_never_followed() -> Test {
    let (sand, name) = (Sandbox::new()?, named("0123456789abcdef"));
    let at = |path: &str| sand.folders.container.join(path);
    let theirs = sand.outside.join(&name);
    fs::create_dir(&theirs)?;
    fs::write(theirs.join("kept.jpg"), b"theirs")?;
    let kept = [sand.put("inner/kept.jpg", b"theirs"), sand.put(&format!("inner/{name}/kept.jpg"), b"theirs"), theirs.join("kept.jpg")];
    for (folder, leads) in [("a", at("inner")), ("b", theirs), ("c", at("nowhere"))] {
        fs::create_dir(at(folder))?;
        symlink(leads, at(folder).join(&name))?;
    }
    sand.put(&format!("d/{name}"), b"a file");
    symlink(at("inner"), at("e"))?;
    symlink(&sand.outside, at("f"))?;
    let link = "it is a link, a file or past a link, not a folder a writer makes";
    for (folder, words) in [("a", link), ("b", link), ("c", link), ("d", link), ("e", link), ("f", "is outside the container")] {
        fs::write(sand.file(), json!({ OUTPUTS: [], OWN_FOLDERS: [entry(&format!("{folder}/{name}"))] }).to_string())?;
        let recovery = sand.start()?.recovery().clone();
        assert!(matches!(recovery.refused.as_slice(), [(_, why)] if why.contains(words)), "{folder}: {recovery:?}");
        assert_eq!(Recovery { refused: Vec::new(), ..recovery }, Recovery::default(), "{folder}");
        assert!(kept.iter().all(|kept| kept.is_file()) && fs::symlink_metadata(at(folder).join(&name)).is_ok(), "{folder}: something went");
    }
    Ok(())
}

/// The acceptance: an own folder lies in the deepest folder of its output's path that is there, inside the
/// container, for an output at its top and one whose folders are not there yet; outputs that land in one
/// folder have one, however they reach it, and one that is a link has it where the link leads. One output whose
/// listing would be refused for where it lands has the ask refused in the same words, with nothing made.
#[test]
fn an_own_folder_lies_in_the_deepest_folder_that_is_there() -> Test {
    let sand = Sandbox::new()?;
    let at = |name: &str| sand.folders.container.join(name);
    sand.put("exports/earlier.mp4", b"a finished movie");
    sand.put("other/real.mp4", b"a finished movie");
    symlink(at("exports"), at("linked"))?;
    symlink(at("other/real.mp4"), at("exports/link.mp4"))?;
    let top = [("top.mp4", "."), ("new/deep/a.mp4", ".")];
    let exports = [("exports/b.mp4", "exports"), ("exports/seq/f_0.png", "exports"), ("linked/c.mp4", "exports"), ("exports/link.mp4", "other")];
    let mut export = sand.journal().pending();
    let folders = export.own_folders(&[top.as_slice(), &exports].concat().iter().map(|(output, _)| at(output)).collect::<Vec<_>>())?;
    for (output, folder) in top.iter().chain(&exports) {
        let own = folders.of(&at(output)).ok_or("no folder")?;
        assert!(own.is_dir() && own.parent() == Some(&sand.real(folder)), "{output}: {}", own.display());
    }
    assert_eq!(folders.of(&at("exports/seq/f_[#####].png")), folders.of(&at("exports/b.mp4")), "a name beside an output has its folder");
    assert_eq!(folders.of(&at("other/unasked.mp4")), None);
    let made = || -> io::Result<_> { Ok([own_in(&at(""))?, own_in(&at("exports"))?, own_in(&at("other"))?, own_in(&sand.outside)?]) };
    assert_eq!(made()?, [1, 1, 1, 0]);

    let no_file = "is a folder or a link, not a file an export writes";
    symlink(sand.outside.join("missing.mp4"), at("exports/leads-out.mp4"))?;
    symlink(at("missing.mp4"), at("exports/leads-nowhere.mp4"))?;
    let refused =
        [("exports/leads-out.mp4", no_file), ("exports/leads-nowhere.mp4", no_file), ("other", no_file), ("../outside/a.mp4", "is outside the container")];
    for (output, words) in refused {
        let (mut other, outputs) = (sand.journal().pending(), [at("top.mp4"), at(output)]);
        let refused = other.own_folders(&outputs).err();
        assert!(matches!(&refused, Some(CraftError::Io { message, .. }) if message.contains(words)), "{output}: {refused:?}");
        assert_eq!(refused, other.list(&outputs).err(), "{output}: the ask and the listing tell two things of where it lands");
        assert_eq!(made()?, [1, 1, 1, 0], "{output}: a refused ask made a folder");
    }
    export.clear()?;
    assert_eq!(made()?, [0; 4]);
    Ok(())
}

/// The acceptance: an export whose work outlives its call keeps its own folder, claimed with its files, until
/// that work ends, and the start after that removes it with what the work wrote there meanwhile.
#[test]
fn an_own_folder_waits_for_a_writer_that_outlives_its_call() -> Test {
    for how in ["fails", "cancels", "panics"] {
        let sand = Sandbox::new()?;
        let (at, (keep, kept)) = (sand.folders.container.join("card.mp4"), mpsc::channel());
        let engine = sand.start_running(Box::new(move |_, list_outputs| {
            list_outputs(from_ref(&at))?;
            let own = own_folders(from_ref(&at))?.of(&at).unwrap().to_path_buf();
            keep.send((crate::export::work_outlives_the_call(), own)).unwrap();
            ends_as(how, Value::Null)
        }))?;
        assert!(engine.request_with_progress("export", Value::Null, |_, _, _| {}, &CancelToken::new()).is_err(), "{how}");
        let (writer, own) = kept.recv()?;
        fs::write(own.join("card.mp4"), b"written after the answer").map_err(|error| format!("{how}: the writer lost its folder: {error}"))?;
        assert_eq!(sand.start()?.recovery(), &Recovery::default(), "{how}");
        assert!(own.join("card.mp4").is_file(), "{how}: a start took the folder of a writer that still runs");
        drop(writer);
        assert_eq!(sand.start()?.recovery().removed, [own], "{how}");
    }
    Ok(())
}

/// An earlier build reads `outputs`, `folders` and `taken`, and past every other key, in an entry too: what it
/// finds there is what an export with no folder of its own lists, so it deals with the files and leaves the folder.
#[test]
fn an_earlier_build_reads_past_an_own_folder() -> Test {
    let sand = Sandbox::new()?;
    let (export, own) = running(&sand)?;
    let (mut now, by) = (journal(&sand)?, export.export);
    let Some(Value::Object(left)) = now[OUTPUTS][0].as_object_mut().and_then(|entry| entry.remove(LEFT)) else { panic!("{now}") };
    let numbers = [FILE, BYTES, MODIFIED, CHANGED].map(|key| left.get(key).is_some_and(Value::is_i64));
    assert_eq!((numbers, left.len()), ([true; 4], 4), "an earlier build takes no other file: {left:?}");
    let listed = format!("exports/{}", own.file_name().ok_or("no name")?.to_string_lossy());
    assert_eq!(now.as_object_mut().and_then(|now| now.remove(OWN_FOLDERS)), Some(json!([{ PATH: listed, EXPORT: by }])));
    assert_eq!(now, json!({ OUTPUTS: [{ PATH: OUTPUT, EXPORT: by }], FOLDERS: [{ PATH: "exports/new", EXPORT: by }] }));
    Ok(export.clear()?)
}

/// A journal an earlier build left names no own folder, and is dealt with as that build would have: its files,
/// then the folders made for them, and nothing of the drawn form.
#[test]
fn an_earlier_builds_journal_is_dealt_with_as_it_was() -> Test {
    let sand = Sandbox::new()?;
    let theirs = sand.put(&format!("exports/{}/kept.jpg", named("0123456789abcdef")), b"not ours");
    sand.put(OUTPUT, b"half");
    sand.write_journal_with(&[entry(OUTPUT)], &[entry("exports/new"), entry("exports")]);
    let (removed, untouched) = (vec![sand.real(OUTPUT), sand.real("exports/new")], vec![sand.real("exports")]);
    assert_eq!(sand.start()?.recovery(), &Recovery { removed, untouched, ..Recovery::default() });
    assert!(theirs.is_file() && !sand.file().exists());
    Ok(())
}

/// The answer to an export that asks for a folder for `output`, in `locked`, which closes between the look at it and
/// the making.
pub(super) fn own_folders_as_it_closes(export: &mut Pending, sand: &Sandbox, output: &Path) -> std::result::Result<Result<OwnFolders>, Failed> {
    let (folders, chosen) = OwnFolders::chosen(&export.journal.root, &[output.to_path_buf()], Some(export.listing()))?;
    set_mode(&sand.real("locked"), 0o500)?;
    let answer = export.with_own(folders, &chosen);
    set_mode(&sand.real("locked"), 0o700)?;
    Ok(answer)
}

/// What a disk that refuses costs: a folder it will not make fails the ask, which names it, and is listed no
/// more, since whatever comes to stand at its name is not the export's; one it will not let go of stays
/// listed, the export's own answer standing, with nothing in it but what the disk keeps, says why that stays,
/// and goes at the first start the disk lets.
#[test]
fn a_disk_that_refuses_an_own_folder_leaves_the_journal_true() -> Test {
    let sand = Sandbox::new()?;
    if !permissions_hold(&sand)? {
        return Ok(());
    }
    let (export, own) = running(&sand)?;
    for part in 0..32 {
        fs::write(own.join(format!("part_{part}")), b"half")?;
    }
    let (shut, locked) = (own.join(".cleanup/deeper"), sand.put("locked/earlier.mp4", b"a movie"));
    let refused = own_folders_as_it_closes(&mut sand.journal().pending(), &sand, &locked)?;
    let listed = journal(&sand)?.get(OWN_FOLDERS).and_then(Value::as_array).map(Vec::len);
    let words = format!("cannot make the export's own folder {}", sand.real("locked").display());
    assert!(matches!(&refused, Err(CraftError::Io { message, .. }) if message.starts_with(&words)), "{refused:?}");
    assert_eq!(listed, Some(1), "the journal lists a folder the export did not make");

    set_mode(&shut, 0o500)?;
    let ended = export.clear();
    // The disk keeps a file of a folder nothing may be taken out of, and then a folder it will not open.
    for mode in [0o500, 0o000] {
        set_mode(&shut, mode)?;
        let recovery = sand.start()?.recovery().clone();
        set_mode(&shut, 0o700)?;
        let failed = vec![(own.clone(), "Permission denied (os error 13)".to_string())];
        assert_eq!(recovery, Recovery { failed, ..Recovery::default() }, "{mode:o}");
        assert_eq!(fs::read_dir(&own)?.count(), 1, "{mode:o}: what lies beside the one thing the disk keeps stayed with it");
    }
    assert!(ended.is_ok(), "{ended:?}");
    assert_eq!(sand.start()?.recovery(), &left_by_an_ended_export(&own));
    Ok(())
}

/// An own folder the disk keeps may lie in a folder the export's writer made. That one stays listed with it
/// when the export is cancelled, or taken back once it had finished, and goes after it at the first start the
/// disk lets.
#[test]
fn a_folder_made_for_the_files_waits_for_the_own_folder_kept_in_it() -> Test {
    for finished in [false, true] {
        let sand = Sandbox::new()?;
        if !permissions_hold(&sand)? {
            return Ok(());
        }
        let output = sand.folders.container.join("new/card.mp4");
        let mut export = sand.journal().pending();
        export.list(from_ref(&output))?;
        fs::create_dir(sand.real("new"))?;
        let folders = export.own_folders(from_ref(&output))?;
        let own = folders.of(&output).ok_or("no folder")?.to_path_buf();
        finish(&folders, &output, b"a finished movie")?;
        let shut = own.join("shut");
        fs::create_dir_all(shut.join("in"))?;
        set_mode(&shut, 0o500)?;
        if finished {
            export.await_delivery();
        }
        let ended = export.remove();
        set_mode(&shut, 0o700)?;
        assert!(ended.is_ok() && shut.is_dir() && !output.exists(), "{ended:?}");
        let removed = vec![sand.real("new")];
        assert_eq!(sand.start()?.recovery(), &Recovery { removed, ..left_by_an_ended_export(&own) }, "it had finished: {finished}");
    }
    Ok(())
}

/// An export that has finished may have both a file whose caller has no answer yet and an own folder the disk
/// keeps, and the journal lists the two. Whether the caller then keeps the file or takes it back, or a kill
/// leaves both to a start, each is dealt with by its own rule: the file by what the export left there, so another
/// writer's stays, and the folder as soon as the disk lets it go, which it holds up nothing else for.
#[test]
fn a_finished_file_and_an_own_folder_the_disk_keeps_wait_side_by_side() -> Test {
    for how in ["kept", "taken back", "killed"] {
        for (replaced, lets_go) in [(false, true), (false, false), (true, true), (true, false)] {
            let case = format!("{how}, replaced by another writer: {replaced}, the disk lets the folder go by then: {lets_go}");
            let sand = Sandbox::new()?;
            if !permissions_hold(&sand)? {
                return Ok(());
            }
            let (mut export, own) = running(&sand)?;
            let (card, shut) = (sand.real(OUTPUT), own.join(".cleanup/deeper"));
            set_mode(&shut, 0o500)?;
            export.await_delivery();
            let listed = journal(&sand)?;
            assert!(listed.pointer("/outputs/0/left/file").is_some_and(Value::is_u64), "{case}: {listed}");
            assert_eq!(listed.get(OWN_FOLDERS).and_then(Value::as_array).map(Vec::len), Some(1), "{case}: {listed}");

            if replaced {
                sand.put(OUTPUT, THEIRS);
            }
            if lets_go {
                set_mode(&shut, 0o700)?;
            }
            match how {
                "kept" => export.clear()?,
                "taken back" => export.remove()?,
                _ => {
                    export.killed();
                    let recovery = sand.start()?.recovery().clone();
                    let failed: Vec<PathBuf> = recovery.failed.into_iter().map(|(path, _)| path).collect();
                    assert_eq!(failed, if lets_go { vec![] } else { vec![own.clone()] }, "{case}");
                }
            }
            let stays = replaced || how == "kept";
            assert_eq!((card.exists(), own.exists(), sand.file().exists()), (stays, !lets_go, !lets_go), "{case}");
            if !lets_go {
                set_mode(&shut, 0o700)?;
                // Only the killed one was stopped, which is what an app offers a retry for.
                let expected = if how == "killed" { Recovery { removed: vec![own], ..Recovery::default() } } else { left_by_an_ended_export(&own) };
                assert_eq!(sand.start()?.recovery(), &expected, "{case}");
                assert_eq!((card.exists(), sand.file().exists()), (stays, false), "{case}");
            }
        }
    }
    Ok(())
}

/// A folder a finished export made for its file may hold the own folder of an export that runs now. Taken back,
/// the finished one leaves both where they are, and the folder it made goes at a start once the other has ended.
#[test]
fn a_folder_a_finished_export_made_waits_for_an_own_folder_another_has_in_it() -> Test {
    let sand = Sandbox::new()?;
    let (finished, card) = undelivered(&sand, "new/card.mp4")?;
    let output = sand.folders.container.join("new/other.mp4");
    let mut other = sand.journal().pending();
    let own = other.own_folders(from_ref(&output))?.of(&output).ok_or("no folder")?.to_path_buf();
    finished.remove()?;
    assert!(!card.exists() && own.is_dir(), "the file stayed, or a running export lost its folder");
    other.clear()?;
    assert!(!own.exists());
    assert_eq!(sand.start()?.recovery().removed, [sand.real("new")]);
    Ok(())
}

/// An own folder goes with all it holds, whoever put it there, so no other export may list an output in one or ask
/// for a folder there, however the output is spelt: not while its export runs, nor once it has finished, nor while
/// the folder waits for a start, in the journal or in one set aside unread. The refusal names the folder and
/// changes nothing, and the folder goes as it would have. A folder that is not there now is told as its volume
/// folds names, so one that has the form but for its case is refused where that is the same folder, and there alone.
#[test]
fn no_output_may_lie_in_an_own_folder_of_another_export() -> Test {
    for how in ["runs", "has finished", "has ended, the disk keeping its folder", "was killed, its journal set aside unread"] {
        let sand = Sandbox::new()?;
        if !permissions_hold(&sand)? {
            return Ok(());
        }
        let (mut export, own) = running(&sand)?;
        let shut = own.join(".cleanup/deeper");
        set_mode(&shut, 0o500)?;
        let export = match how {
            "runs" => Some(export),
            "has finished" => {
                export.await_delivery();
                Some(export)
            }
            "has ended, the disk keeping its folder" => {
                export.clear()?;
                None
            }
            _ => {
                export.killed();
                fs::rename(sand.file(), sand.shelf())?;
                None
            }
        };
        symlink(sand.folders.container.join("exports"), sand.folders.container.join("linked"))?;
        let name = own.file_name().and_then(|name| name.to_str()).ok_or("no name")?;
        let mut outputs = vec![(format!("exports/{name}/theirs.mp4"), own.clone()), (format!("linked/{name}/new/theirs.mp4"), own.clone())];
        // As `ﬀ` is `ff` by the full case folding alone.
        let respelt = [named("00000000000000aa").to_uppercase(), named("00000000000000\u{fb00}")];
        let other_case = respelt.map(|name| (format!("{name}/theirs.mp4"), sand.real(&name)));
        let folds = !volume_rules(&sand).case_sensitive;
        if folds {
            outputs.extend(other_case);
        } else {
            for (output, _) in other_case {
                let mut other = sand.journal().pending();
                other.list(&[sand.folders.container.join(&output)])?;
                other.clear()?;
            }
        }
        let before = fs::read(sand.file()).ok();
        for (output, folder) in outputs {
            let (mut other, output) = (sand.journal().pending(), [sand.folders.container.join(&output)]);
            let words = format!(" lies in {}, another export's own folder, which goes with all it holds", folder.display());
            for refused in [other.list(&output).err(), other.own_folders(&output).err()] {
                assert!(matches!(&refused, Some(CraftError::Io { message }) if message.ends_with(&words)), "the export {how}, {output:?}: {refused:?}");
            }
        }
        assert_eq!(fs::read(sand.file()).ok(), before, "the export {how}: a refusal wrote the journal");
        set_mode(&shut, 0o700)?;
        export.map_or(Ok(()), Pending::clear)?;
        sand.start()?;
        assert!(!own.exists() && !sand.file().exists(), "the export {how}: its folder or an entry was left for good");
        // A file that only has such a name itself lies in no such folder.
        sand.journal().pending().list(&[sand.folders.container.join(name)])?;
    }
    Ok(())
}

/// An export may list files in its own folder however they are spelt, and also while the folder is not there, when
/// only the volume's rules tell another spelling of it as the same folder. It may not in another export's, though it
/// has a folder of its own too.
#[test]
fn an_export_lists_files_in_its_own_folder_however_it_is_spelt() -> Test {
    for there in [true, false] {
        let sand = Sandbox::new()?;
        let (mut export, own) = running(&sand)?;
        symlink(sand.folders.container.join("exports"), sand.folders.container.join("linked"))?;
        if !there {
            fs::remove_dir_all(&own)?;
        }
        let name = own.file_name().and_then(|name| name.to_str()).ok_or("no name")?;
        let mut spelt = vec![format!("exports/{name}"), format!("linked/{name}")];
        if !volume_rules(&sand).case_sensitive {
            spelt.push(format!("exports/{}", name.to_uppercase()));
        }
        for (n, folder) in spelt.iter().enumerate() {
            let output = sand.folders.container.join(folder).join(format!("part_{n}.mp4"));
            assert_eq!(export.list(from_ref(&output)), Ok(()), "{folder}, the folder there: {there}");
            assert!(export.own_folders(from_ref(&output)).is_ok(), "{folder}, the folder there: {there}");
        }
        let beside = [sand.folders.container.join("exports/other.mp4")];
        let mut other = sand.journal().pending();
        other.list(&beside)?;
        other.own_folders(&beside)?;
        assert!(other.list(&[own.join("theirs.mp4")]).is_err(), "an export with a folder of its own, the folder there: {there}");
        other.clear()?;
        export.clear()?;
        assert!(!own.exists() && !sand.file().exists(), "the folder there: {there}");
    }
    Ok(())
}

/// While the journal cannot be written, a kill in the seconds an own folder takes to go would have the next start
/// read the export's file as one nobody has dealt with, so the folder stays listed, at an export's end and at a
/// start alike, and goes at the first start that can write. The caller hears of its file alone, where that is at
/// risk.
#[test]
fn no_own_folder_goes_before_the_journal_can_be_written() -> Test {
    for (how, keeps) in [("succeeds", true), ("kept", true), ("taken back", false), ("killed", false), ("killed, and a start", false)] {
        let sand = Sandbox::new()?;
        if !permissions_hold(&sand)? {
            return Ok(());
        }
        let (mut export, own) = running(&sand)?;
        let (card, new, starts) = (sand.real(OUTPUT), sand.real("exports/new"), sand.journal());
        set_mode(&sand.folders.config, 0o500)?;
        if how != "succeeds" {
            export.await_delivery();
        }
        let ended = match how {
            "succeeds" | "kept" => export.clear(),
            "taken back" => export.remove(),
            _ => {
                export.killed();
                Ok(())
            }
        };
        let started = how == "killed, and a start";
        if started {
            let recovery = starts.recover();
            let failed = vec![(own.clone(), "the pending-export journal could not be written first".to_string())];
            assert_eq!((&recovery.removed, &recovery.failed), (&vec![card.clone(), new.clone()], &failed), "{how}: {recovery:?}");
        }
        set_mode(&sand.folders.config, 0o700)?;
        assert!(own.join("card.mp4").is_file() && journal(&sand)?.get(OWN_FOLDERS).is_some(), "{how}: the folder went");
        let named = format!("may delete {}: copy", card.display());
        match &ended {
            Err(CraftError::Io { message }) => assert!(keeps && message.contains(&named), "{how}: {message}"),
            _ => assert!(!keeps && ended.is_ok(), "{how}: {ended:?}"),
        }
        let removed = if how == "taken back" || started { vec![own] } else { vec![card, own, new] };
        assert_eq!(sand.start()?.recovery(), &Recovery { removed, ..Recovery::default() }, "{how}");
        assert!(!sand.file().exists(), "{how}");
    }
    Ok(())
}

/// Fill `own` with `parts` files, so that removing it takes the disk a while.
fn fill(own: &Path, parts: usize) -> io::Result<()> {
    (0..parts).try_for_each(|part| fs::write(own.join(format!("part_{part}")), b"half"))
}

/// Whether `own`, once filled with `parts` files, has begun to go.
fn begun_to_go(own: &Path, parts: usize) -> bool {
    fs::read_dir(own).map_or(true, |left| left.count() < parts)
}

/// How many files an own folder is filled with, the next where the one before it had gone before the test could do
/// its part.
const PARTS: [usize; 4] = [1000, 4000, 16_000, 64_000];

/// An export ended by `ends`, and `meanwhile` done after its own folder has begun to go and before it has gone.
fn as_its_folder_goes<T>(
    ends: impl Fn(&Sandbox, Pending) -> T,
    meanwhile: impl Fn(&Sandbox) -> io::Result<()> + Sync,
) -> std::result::Result<(Sandbox, PathBuf, T), Failed> {
    for parts in PARTS {
        let sand = Sandbox::new()?;
        let (export, own) = running(&sand)?;
        fill(&own, parts)?;
        let over = AtomicBool::new(false);
        let (ended, in_time) = thread::scope(|threads| {
            let other = threads.spawn(|| {
                while !over.load(Ordering::Relaxed) && !begun_to_go(&own, parts) {
                    thread::yield_now();
                }
                meanwhile(&sand).map(|()| own.exists())
            });
            let ended = ends(&sand, export);
            over.store(true, Ordering::Relaxed);
            (ended, other.join())
        });
        set_mode(&sand.folders.config, 0o700)?;
        if in_time.map_err(|_| "what was to happen meanwhile panicked")?? {
            return Ok((sand, own, ended));
        }
    }
    Err("the own folder had gone each time before anything happened meanwhile".into())
}

/// Removing an own folder of many files takes a while, and another writer may put a file at the output
/// meanwhile. The export's file was looked at before, so a take-back does not take the other one for it.
#[test]
fn a_file_put_at_the_output_while_an_own_folder_goes_is_not_the_exports() -> Test {
    let finishes = |_: &Sandbox, mut export: Pending| {
        export.await_delivery();
        export
    };
    let (sand, own, export) = as_its_folder_goes(finishes, |sand| fs::rename(sand.put("theirs.mp4", THEIRS), sand.real(OUTPUT)))?;
    export.remove()?;
    assert_eq!(fs::read(sand.real(OUTPUT)).ok().as_deref(), Some(THEIRS));
    assert!(!own.exists() && !sand.file().exists());
    Ok(())
}

/// Once the journal has been written without the export's file, a journal that cannot be written as the own folder
/// has gone puts nothing at risk, so the caller hears of a success as one.
#[test]
fn a_journal_that_lists_an_own_folder_alone_puts_no_file_at_risk() -> Test {
    if !permissions_hold(&Sandbox::new()?)? {
        return Ok(());
    }
    let (sand, own, ended) = as_its_folder_goes(|_, export| export.clear(), |sand| set_mode(&sand.folders.config, 0o500))?;
    assert_eq!(ended, Ok(()));
    assert!(!own.exists() && journal(&sand)?.get(OWN_FOLDERS).is_some(), "the journal was written once the folder had gone");
    assert_eq!(sand.start()?.recovery(), &Recovery::default());
    assert!(sand.real(OUTPUT).is_file() && !sand.file().exists());
    Ok(())
}

/// While an own folder goes the journal lists all that is not dealt with yet, so that after a kill the next start
/// deals with it: a file the disk kept, the folders, what a running export has listed, a file nobody can tell of,
/// and which set-aside entries yield, those of the files the export wrote or the start has dealt with among them.
#[test]
fn the_journal_lists_what_is_left_to_do_while_an_own_folder_goes() -> Test {
    if !permissions_hold(&Sandbox::new()?)? {
        return Ok(());
    }
    let beside = |sand: &Sandbox| {
        let mut other = sand.journal().pending();
        other.list(&[sand.folders.container.join("other.mp4")]).map(|()| other)
    };
    let fails = |sand: &Sandbox, mut export: Pending| -> std::result::Result<Pending, Failed> {
        fs::write(sand.shelf(), json!({ OUTPUTS: [entry("in-place.mp4")] }).to_string())?;
        export.list(&[sand.folders.container.join("in-place.mp4")])?;
        sand.put("in-place.mp4", b"half a movie");
        let other = beside(sand)?;
        set_mode(&sand.real("exports/new"), 0o500)?;
        assert!(export.remove().is_err(), "the disk let the file go");
        set_mode(&sand.real("exports/new"), 0o700)?;
        Ok(other)
    };
    let starts = |sand: &Sandbox, export: Pending| -> std::result::Result<Pending, Failed> {
        export.killed();
        let mut listed = journal(sand)?;
        listed[OUTPUTS].as_array_mut().ok_or("no files")?.push(json!({ PATH: "untold.mp4", LEFT: UNREAD }));
        listed[TAKEN] = json!([entry("taken.mp4")]);
        fs::write(sand.file(), listed.to_string())?;
        fs::write(sand.shelf(), json!({ OUTPUTS: [entry("taken.mp4"), entry("older.mp4")], FOLDERS: [entry("older")] }).to_string())?;
        let other = beside(sand)?;
        sand.start()?;
        Ok(other)
    };
    type Ends<'a> = &'a dyn Fn(&Sandbox, Pending) -> std::result::Result<Pending, Failed>;
    let failed = (&fails as Ends, &[OUTPUT, "other.mp4"][..], &["exports/new"][..], &[OUTPUT, "in-place.mp4"][..]);
    let started = (&starts as Ends, &["other.mp4", "untold.mp4"][..], &["exports/new", "older"][..], &["older.mp4", "taken.mp4"][..]);
    for (ends, files, folders, taken) in [failed, started] {
        let (sand, own, ended) = as_its_folder_goes(ends, |sand| fs::copy(sand.file(), sand.outside.join("then")).map(drop))?;
        let _running = ended?;
        let then: Value = serde_json::from_slice(&fs::read(sand.outside.join("then"))?)?;
        let listed = |key: &str| then[key].as_array().into_iter().flatten().filter_map(|entry| entry[PATH].as_str()).collect::<BTreeSet<_>>();
        let own = own.strip_prefix(sand.real(""))?.to_str().ok_or("the folder's path is no text")?;
        for (key, expected) in [(OUTPUTS, files), (FOLDERS, folders), (OWN_FOLDERS, &[own]), (TAKEN, taken)] {
            assert_eq!(listed(key), expected.iter().copied().collect(), "{key}: {then}");
        }
    }
    Ok(())
}

/// What the child of [`a_kill_while_an_own_folder_goes_costs_no_other_writer_a_file`] is told, and where it says
/// which folder its export has.
#[cfg(not(target_os = "ios"))]
const CHILD_TOLD: &str = "CRAFTBRIDGE_CHILD_KILLED_WHILE_A_FOLDER_GOES";
#[cfg(not(target_os = "ios"))]
const CHILD_SAYS: &str = "own-folder";

/// Ends its export once its input has ended, which the parent has it do with the folder filled, and which its own
/// end does as well.
#[cfg(not(target_os = "ios"))]
#[test]
#[ignore = "run by a_kill_while_an_own_folder_goes_costs_no_other_writer_a_file, which kills it"]
fn child_that_is_killed() -> Test {
    let told: Value = serde_json::from_str(&std::env::var(CHILD_TOLD)?)?;
    let root = Path::new(told["root"].as_str().ok_or("no folder to work in")?);
    let sand = Sandbox { root: TempDir::new_in(root)?, folders: Folders::inside(root.join("container"), ""), outside: root.join("outside") };
    let (mut export, own) = running(&sand)?;
    if told["how"] == MOVES {
        export.list(&[sand.folders.container.join(UNMET)])?;
    }
    fs::write(root.join(CHILD_SAYS), own.to_str().ok_or("the folder's path is no text")?)?;
    io::stdin().read_to_string(&mut String::new())?;
    match told["how"].as_str() {
        Some(MOVES) => {
            let finished: Vec<PathBuf> = parts_in(&own)?;
            let outputs: Vec<PathBuf> = finished.iter().filter_map(|part| Some(sand.real("exports/new").join(part.file_name()?))).collect();
            export.list(&outputs)?;
            let folders = export.own_folders(&outputs[..1])?;
            let places = outputs.iter().map(|output| folders.replaceable(output)).collect::<Result<Vec<_>>>()?;
            Place::put(places.into_iter().zip(finished), || Ok(()))?;
        }
        Some("succeeds") => export.clear()?,
        Some("finishes") => export.await_delivery(),
        Some("fails") => export.remove()?,
        _ => {
            export.killed();
            sand.start()?;
        }
    }
    Ok(())
}

/// What such a child is told whose job moves all its folder holds to `exports/new`, and an output that no job of it
/// comes to.
#[cfg(not(target_os = "ios"))]
pub(super) const MOVES: &str = "moves its files";
#[cfg(not(target_os = "ios"))]
pub(super) const UNMET: &str = "exports/new/unmet.mp4";

/// The files `own` was filled with that are there still.
#[cfg(not(target_os = "ios"))]
pub(super) fn parts_in(own: &Path) -> io::Result<Vec<PathBuf>> {
    let mut parts = fs::read_dir(own)?.map(|entry| entry.map(|entry| entry.path())).collect::<io::Result<Vec<_>>>()?;
    parts.retain(|part| part.file_name().is_some_and(|name| name.to_string_lossy().starts_with("part_")));
    Ok(parts)
}

/// The storage of a child whose export ended as `how` says, killed after the files in its own folder had begun to go
/// and before the last had gone, what is left of that folder, and how many files it had. An older entry of its file
/// waits in a journal set aside where `set_aside`. `meanwhile` is done with the folder filled, before the end.
#[cfg(not(target_os = "ios"))]
pub(super) fn killed_as_its_folder_goes(
    how: &str,
    set_aside: bool,
    meanwhile: impl Fn(&Sandbox, usize),
) -> std::result::Result<(Sandbox, PathBuf, usize), Failed> {
    use std::process::Stdio;
    for parts in PARTS {
        let sand = Sandbox::new()?;
        if set_aside {
            fs::write(sand.shelf(), json!({ OUTPUTS: [entry(OUTPUT)] }).to_string())?;
        }
        let told = json!({ "root": sand.root.path(), "how": how }).to_string();
        let mut child = craftbridge_process::rerun_command("journal::tests::own_folders::child_that_is_killed")?;
        let mut child = child.env(CHILD_TOLD, told).stdin(Stdio::piped()).stdout(Stdio::null()).spawn()?;
        let mut own = PathBuf::new();
        let said = eventually(|| {
            own = fs::read_to_string(sand.root.path().join(CHILD_SAYS)).unwrap_or_default().into();
            own.is_dir()
        });
        let filled = if said { fill(&own, parts) } else { Ok(()) };
        meanwhile(&sand, parts);
        drop(child.stdin.take());
        let begun = eventually(|| begun_to_go(&own, parts));
        child.kill()?;
        child.wait()?;
        filled?;
        assert!(said && begun, "{how}: the child made its folder: {said}, and it began to go: {begun}");
        if parts_in(&own).is_ok_and(|left| !left.is_empty()) {
            return Ok((sand, own, parts));
        }
    }
    Err(format!("{how}: the own folder had gone each time before the kill").into())
}

/// A kill may land in the seconds an own folder of many files takes to go, whether an export's end has it go or a
/// start does. The journal says by then what has become of the export's file, and of the entries a journal set aside
/// has of it, so the next start removes the rest of the folder and leaves what another writer has put at the output
/// since. The kill is a real one. (An iPhone starts no process.)
#[cfg(not(target_os = "ios"))]
#[test]
fn a_kill_while_an_own_folder_goes_costs_no_other_writer_a_file() -> Test {
    let start = "was killed, at a start";
    for (how, set_aside) in ["finishes", "succeeds", "fails", start].into_iter().flat_map(|how| [(how, false), (how, true)]) {
        let (sand, own, _) = killed_as_its_folder_goes(how, set_aside, |_, _| {})?;
        sand.put(OUTPUT, THEIRS);
        let recovery = sand.start()?.recovery().clone();
        let case = format!("the export {how}, an older entry set aside: {set_aside}: {recovery:?}");
        assert_eq!(fs::read(sand.real(OUTPUT)).ok().as_deref(), Some(THEIRS), "{case}");
        assert_eq!((recovery.removed, own.exists(), sand.file().exists()), (vec![own], false, false), "{case}");
    }
    Ok(())
}

/// An own folder in a folder the disk will not look into at that moment stays listed, at the export's end and at
/// a start, and goes at the first start the disk lets: dropped, it would stay for good.
#[test]
fn an_own_folder_the_disk_will_not_reach_stays_listed() -> Test {
    for finishes in [false, true] {
        let sand = Sandbox::new()?;
        if !permissions_hold(&sand)? {
            return Ok(());
        }
        let output = sand.folders.container.join("exports/deep/card.mp4");
        sand.put("exports/deep/earlier.mp4", b"a finished movie");
        let mut export = sand.journal().pending();
        let own = export.own_folders(from_ref(&output))?.of(&output).ok_or("no folder")?.to_path_buf();
        let shut = sand.real("exports");
        set_mode(&shut, 0o000)?;
        if finishes {
            export.await_delivery();
        }
        let ended = if finishes { export.clear() } else { export.remove() };
        let recovery = sand.start()?.recovery().clone();
        set_mode(&shut, 0o700)?;
        assert!(ended.is_ok() && matches!(recovery.failed.as_slice(), [(path, _)] if *path == own), "{finishes}: {ended:?}, {recovery:?}");
        assert_eq!(Recovery { failed: Vec::new(), ..recovery }, Recovery::default(), "{finishes}");
        assert_eq!(sand.start()?.recovery(), &left_by_an_ended_export(&own), "{finishes}");
    }
    Ok(())
}

/// While the disk will not write the journal, no own folder is made, since none could be listed; and an export
/// that has nothing else keeps its answer as it ends, for it leaves no file its caller must hear of, though the one
/// it has stays for the next start.
#[test]
fn no_own_folder_is_made_that_the_journal_cannot_list() -> Test {
    let sand = Sandbox::new()?;
    if !permissions_hold(&sand)? {
        return Ok(());
    }
    let mut export = sand.journal().pending();
    let output = [sand.folders.container.join("card.mp4")];
    export.own_folders(&output)?;
    set_mode(&sand.folders.config, 0o500)?;
    let (refused, made) = (export.own_folders(&output), own_in(&sand.folders.container)?);
    let ended = export.clear();
    set_mode(&sand.folders.config, 0o700)?;
    assert!(refused.is_err() && made == 1, "{refused:?}: {made} made");
    assert!(ended.is_ok() && sand.file().exists() && own_in(&sand.folders.container)? == 1, "{ended:?}");
    sand.start()?;
    assert!(!sand.file().exists() && own_in(&sand.folders.container)? == 0);
    Ok(())
}

/// With no journal, in an engine started without the app's folders and outside an export, an own folder lies
/// where it does with one, and goes with all it holds as the last holder of its handle lets go: not with the
/// call, whose writer may still run.
#[test]
fn with_no_journal_an_own_folder_goes_with_its_handle() -> Test {
    let sand = Sandbox::new()?;
    let output = sand.outside.join("new/card.mp4");
    let (at, (keep, kept)) = (output.clone(), mpsc::channel());
    let script: Script = Box::new(move |_, _| {
        keep.send(own_folders(from_ref(&at))?).unwrap();
        Ok(Value::Null)
    });
    let engine = Engine::start(Scripted(script), GpuChoice::CpuOnly)?;
    engine.request_with_progress("export", Value::Null, |_, _, _| {}, &CancelToken::new())?;
    for folders in [kept.recv()?, own_folders(from_ref(&output))?] {
        let own = folders.of(&output).ok_or("no folder")?.to_path_buf();
        assert_eq!(own.parent(), Some(fs::canonicalize(&sand.outside)?.as_path()));
        leave_things_in(&own, &sand.outside)?;
        drop(folders);
        assert!(!own.exists() && sand.outside.join("photo.jpg").is_file(), "the folder outlived its handle, or took what a link in it reaches");
    }
    Ok(())
}
