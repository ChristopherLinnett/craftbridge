//! The place of an earlier file: a finished one takes it whole ([`crate::export::Place`]), and nothing that ends
//! the export leaves it empty.

use super::own_folders::{Failed, THEIRS, journal, own_folders_as_it_closes};
#[cfg(not(target_os = "ios"))]
use super::own_folders::{MOVES, UNMET, killed_as_its_folder_goes, parts_in};
use super::*;
use crate::export::{OwnFolders, Place, own_folders, work_outlives_the_call};
use rustix::io::Errno;
use std::os::unix::fs::{MetadataExt, PermissionsExt, symlink};
use std::slice::from_ref;
use std::sync::atomic::AtomicBool;

const EARLIER: &[u8] = b"last week's movie";
const NEW: &[u8] = b"the finished movie";

/// Finish a file of `bytes` in the folder `folders` has for `output`, and move it there.
pub(super) fn finish(folders: &OwnFolders, output: &Path, bytes: &[u8]) -> Result<()> {
    let place = folders.replaceable(output)?;
    let finished = folders.of(output).unwrap().join("finished");
    fs::write(&finished, bytes).unwrap();
    Place::put([(place, finished)], || Ok(()))
}

/// The outputs of an export that has folders of its own: one with an earlier file the export replaces, one with
/// an earlier file it never reaches, and one where nothing stood, in a folder that is not there.
fn outputs(sand: &Sandbox) -> [PathBuf; 3] {
    [sand.put("over.mp4", EARLIER), sand.put("unreached.mp4", EARLIER), sand.folders.container.join("new/card.mp4")]
}

/// Render as such an export does until its work ends: list `outputs`, ask for the folders, once for the first and
/// once for the last, and finish those two. `ask_first` has it ask before it lists.
fn render(outputs: &[PathBuf; 3], ask_first: bool, list: &mut dyn FnMut(&[PathBuf]) -> Result<()>, ask: Ask<'_>) -> Result<()> {
    let [over, _, new] = outputs;
    if !ask_first {
        list(outputs)?;
    }
    let (for_over, for_new) = (ask(from_ref(over))?, ask(from_ref(new))?);
    if ask_first {
        list(outputs)?;
    }
    finish(&for_over, over, NEW)?;
    finish(&for_new, new, NEW)
}

/// How [`render`] asks for the folders.
type Ask<'a> = &'a mut dyn FnMut(&[PathBuf]) -> Result<OwnFolders>;

/// [`render`] as `export`, a listing with no engine around it.
fn rendered(export: Pending, outputs: &[PathBuf; 3], ask_first: bool) -> Result<Pending> {
    let export = RefCell::new(export);
    render(outputs, ask_first, &mut |files| export.borrow_mut().list(files), &mut |files| export.borrow_mut().own_folders(files))?;
    Ok(export.into_inner())
}

/// Whether what stands at `outputs` is what no end but a success may leave: the new file whole where an earlier
/// one stood, the earlier one where the export never came, and nothing where nothing stood.
fn only_an_earlier_files_place_is_kept(outputs: &[PathBuf; 3]) -> bool {
    let [over, unreached, new] = outputs;
    fs::read(over).is_ok_and(|bytes| bytes == NEW) && fs::read(unreached).is_ok_and(|bytes| bytes == EARLIER) && !new.exists()
}

/// The acceptance: whoever reads an output while a finished file takes its place has the earlier file whole, or
/// the new one whole, and one who has the earlier one open goes on reading it. The new file has the earlier
/// one's permissions, its folders are made where they are missing, and nothing of it stays behind.
#[test]
fn a_finished_file_takes_its_outputs_place_at_once() -> Test {
    const BYTES: usize = 1 << 16;
    let sand = Sandbox::new()?;
    let (card, deep) = (sand.put("card.mp4", &[b'a'; BYTES]), sand.folders.container.join("new/deep/card.mp4"));
    set_mode(&card, 0o640)?;
    let folders = own_folders(&[card.clone(), deep.clone()])?;
    let own = folders.of(&card).ok_or("no folder")?.to_path_buf();

    let mut open = File::open(&card)?;
    let mut read = vec![0; BYTES / 2];
    open.read_exact(&mut read)?;
    finish(&folders, &card, &[b'b'; BYTES])?;
    open.read_to_end(&mut read)?;
    assert!(read == [b'a'; BYTES], "a reader of the earlier file lost it");
    assert!(fs::read(&card)? == [b'b'; BYTES] && fs::metadata(&card)?.permissions().mode() & 0o777 == 0o640);
    finish(&folders, &deep, NEW)?;
    assert_eq!((fs::read(&deep)?.as_slice(), fs::read_dir(&own)?.count()), (NEW, 0));
    // As open to others as any folder the app makes.
    fs::create_dir(sand.real("plain"))?;
    let modes = ["plain", "new", "new/deep"].map(|folder| fs::metadata(sand.real(folder)).map(|found| found.mode()).ok());
    assert_eq!(modes, [modes[0]; 3]);

    let (reading, ended) = (AtomicBool::new(false), AtomicBool::new(false));
    let whole = |bytes: &[u8]| bytes.len() == BYTES && bytes.iter().all(|byte| Some(byte) == bytes.first());
    let (moved, seen) = thread::scope(|threads| {
        let reader = threads.spawn(|| {
            let mut seen = Vec::new();
            while !ended.load(Ordering::Relaxed) {
                match fs::read(&card) {
                    Ok(bytes) if whole(&bytes) => reading.store(true, Ordering::Relaxed),
                    Ok(bytes) => seen.push(format!("{} bytes, not whole", bytes.len())),
                    Err(error) => seen.push(error.to_string()),
                }
            }
            seen
        });
        let first_read = eventually(|| reading.load(Ordering::Relaxed));
        let moved = (0..500).try_for_each(|round| finish(&folders, &card, &[round as u8; BYTES]));
        ended.store(true, Ordering::Relaxed);
        (moved.map(|()| first_read), reader.join())
    });
    assert!(moved?, "nobody read the output before the files moved");
    assert_eq!(seen.map_err(|_| "the reader panicked")?, Vec::<String>::new());
    Ok(())
}

/// What stands at a path, to be told from anything else there: its number, its permissions and what it holds.
fn stands(path: &Path) -> Option<(u64, u32, Option<Vec<u8>>)> {
    let found = fs::symlink_metadata(path).ok()?;
    Some((found.ino(), found.mode(), found.is_file().then(|| fs::read(path).ok()).flatten()))
}

/// The acceptance, before the render: a file the app may not write, a folder and a link are refused, in the words
/// EffectCraft's exporter has for each, and stay as they are, what a link leads to included. The file a link leads
/// to may be replaced by its own path. So may no output the export asked for no folder for. All of it holds with no
/// journal as well.
#[test]
fn an_output_that_may_not_be_replaced_is_refused_before_the_render() -> Test {
    for listed in [false, true] {
        let sand = Sandbox::new()?;
        let at = |name: &str| sand.real(name);
        for name in ["read-only.mp4", "folder.mp4/kept.mp4", "else/there.mp4"] {
            sand.put(name, EARLIER);
        }
        symlink(at("else/there.mp4"), at("link.mp4"))?;
        symlink(at("nowhere"), at("dangling.mp4"))?;
        set_mode(&at("read-only.mp4"), 0o444)?;
        let (asked, mut export) = ([at("read-only.mp4"), at("link.mp4")], sand.journal().pending());
        let folders = if listed { export.list(&asked).and_then(|()| export.own_folders(&asked)) } else { own_folders(&asked) }?;
        let not_a_file = |name: &str| format!("cannot replace a non-regular file: {}", at(name).display());
        let mut refusals = vec![("folder.mp4", not_a_file("folder.mp4")), ("link.mp4", not_a_file("link.mp4")), ("dangling.mp4", not_a_file("dangling.mp4"))];
        if permissions_hold(&sand)? {
            refusals.push(("read-only.mp4", "Permission denied (os error 13)".to_string()));
        }
        for (name, why) in refusals {
            let before = stands(&at(name));
            let refused = folders.replaceable(&at(name)).map(drop);
            assert_eq!(refused, Err(CraftError::io(format!("{}: {why}", at(name).display()))));
            assert_eq!(stands(&at(name)), before, "{name}");
        }
        assert!(matches!(folders.replaceable(&at("else/other.mp4")), Err(CraftError::InvalidParams { .. })));
        finish(&folders, &at("else/there.mp4"), NEW)?;
        assert_eq!((fs::read(at("link.mp4"))?.as_slice(), fs::symlink_metadata(at("link.mp4"))?.is_symlink()), (NEW, true));
    }
    Ok(())
}

/// Why no file of an export goes to `at`, where it has listed none.
fn unlisted(at: &Path) -> CraftError {
    CraftError::io(format!("cannot replace {}: the export has listed no file to be moved there", at.display()))
}

/// Why no file of an export goes to `output`, which landed at `landed` as it was asked for and lies at `now`.
fn elsewhere(output: &Path, now: &Path, landed: &Path) -> CraftError {
    CraftError::io(format!("cannot replace {}: it leads to {} by now, and no longer to {}", output.display(), now.display(), landed.display()))
}

/// What a test does with a folder.
type Does = fn(&Path) -> io::Result<()>;

/// The closing that keeps the app from looking at what stands in the folder, so a listing refuses each file there.
const UNSEARCHED: &str = "a folder not to be searched";

/// What keeps the app from putting anything new in a folder of its own, each with what lets it again.
fn closings() -> std::result::Result<Vec<(&'static str, Does, Does)>, Failed> {
    let mut closings: Vec<(&str, Does, Does)> = Vec::new();
    if permissions_hold(&Sandbox::new()?)? {
        let modes: [(&str, Does); 3] = [
            ("a folder not to be written in", |out| set_mode(out, 0o500)),
            (UNSEARCHED, |out| set_mode(out, 0o600)),
            ("a folder not to be read", |out| set_mode(out, 0o300)),
        ];
        closings.extend(modes.map(|(what, closes)| (what, closes, (|out| set_mode(out, 0o700)) as Does)));
    }
    #[cfg(target_os = "macos")]
    closings.extend([
        (
            "a locked folder",
            (|out| run_program("chflags", &["uchg".as_ref(), out.as_ref()])) as Does,
            (|out| run_program("chflags", &["nouchg".as_ref(), out.as_ref()])) as Does,
        ),
        (
            "a folder that denies new files",
            |out| run_program("chmod", &["+a".as_ref(), "everyone deny add_file".as_ref(), out.as_ref()]),
            |out| run_program("chmod", &["-N".as_ref(), out.as_ref()]),
        ),
    ]);
    Ok(closings)
}

/// An output in a folder the app may put nothing new in, as the export asks, costs the outputs asked for with it
/// nothing: they have their folders, and it alone is refused, in the system's word, before it renders and for as long
/// as the export runs. So is one in a folder that is missing below such a one, and a link that leads into one. The
/// export leaves nothing there, so what another writer puts there stays though the export fails.
#[test]
fn an_output_in_a_folder_that_takes_nothing_new_is_refused_alone() -> Test {
    let closings = closings()?.into_iter().filter(|(what, ..)| *what != UNSEARCHED);
    for ((what, closes, opens), listed) in closings.flat_map(|closing| [(closing, false), (closing, true)]) {
        let (sand, case) = (Sandbox::new()?, format!("{what}, listed: {listed}"));
        let (earlier, open) = (sand.put("shut/earlier.mp4", EARLIER), sand.real("open/card.mp4"));
        let (new, deep, linked) = (sand.real("shut/new.mp4"), sand.real("shut/new/deep/card.mp4"), sand.real("linked.mp4"));
        fs::create_dir(sand.real("open"))?;
        symlink(&earlier, &linked)?;
        let shut = [&earlier, &new, &deep, &linked].map(Clone::clone);
        let outputs = [&shut[..], from_ref(&open)].concat();
        let mut export = sand.journal().pending();
        if listed {
            export.list(&outputs)?;
        }
        closes(&sand.real("shut"))?;
        let asked = if listed { export.own_folders(&outputs) } else { own_folders(&outputs) };
        let refusal = |folders: &OwnFolders, output: &PathBuf| (folders.of(output).is_some(), folders.replaceable(output).map(drop));
        let refusals = asked.as_ref().map(|folders| shut.each_ref().map(|output| refusal(folders, output)));
        opens(&sand.real("shut"))?;
        for (output, (own, refused)) in shut.iter().zip(refusals.map_err(|refused| format!("{case}: {refused}"))?) {
            let denied = [Errno::ACCESS, Errno::PERM].map(|denied| Err(CraftError::io(format!("{}: {}", output.display(), io::Error::from(denied)))));
            assert!(!own && denied.contains(&refused), "{case}: {refused:?}");
        }
        let folders = asked?;
        assert_eq!((fs::read_dir(sand.real("shut"))?.count(), folders.of(&open).is_some()), (1, true), "{case}");
        // The export has rendered nothing for it, though the folder takes a file by now.
        assert!(folders.replaceable(&new).is_err(), "{case}");
        finish(&folders, &open, NEW)?;
        assert_eq!(fs::read(&open)?, NEW, "{case}");
        if listed {
            assert_eq!(journal(&sand)?[OWN_FOLDERS].as_array().map(Vec::len), Some(1), "{case}");
            fs::write(&new, THEIRS)?;
            export.remove()?;
            assert_eq!([&earlier, &new, &open].map(|output| fs::read(output).ok()), [Some(EARLIER.to_vec()), Some(THEIRS.to_vec()), None], "{case}");
        }
    }
    Ok(())
}

/// What keeps a new file out of an output's folder is known before the render as well, where it has come up since
/// the export asked for its folders: a folder the app may not write in or search, by its mode, a flag or its access
/// list, the deepest that is there where some are missing; a file or a link to nothing where one is missing; and a name
/// too long for the disk, the file's or a missing folder's, which a missing folder does not say. Where it comes up
/// while the job renders, none of the job's files moves. Once it has gone, both do.
#[test]
fn what_keeps_a_new_file_out_is_known_before_the_render() -> Test {
    let mut obstacles: Vec<(&str, &str, bool, Does, Does)> = vec![
        ("a file for a folder", "out/new/card.mp4", false, |out| fs::write(out.join("new"), THEIRS), |out| fs::remove_file(out.join("new"))),
        ("a link for a folder", "out/new/card.mp4", false, |out| symlink("nowhere", out.join("new")), |out| fs::remove_file(out.join("new"))),
    ];
    for (what, closes, opens) in closings()? {
        obstacles.extend(
            [("out/card.mp4", false), ("out/card.mp4", true), ("out/new/deep/card.mp4", false)].map(|(name, stood)| (what, name, stood, closes, opens)),
        );
    }
    for (what, name, stood, comes, goes) in obstacles {
        let sand = Sandbox::new()?;
        let (out, card, first) = (sand.real("out"), sand.real(name), sand.real("first.mp4"));
        fs::create_dir(&out)?;
        if stood {
            sand.put(name, EARLIER);
        }
        let mut export = sand.journal().pending();
        export.list(&[card.clone(), first.clone()])?;
        let folders = export.own_folders(&[card.clone(), first.clone()])?;
        let finished = [&first, &card].map(|output| folders.of(output).unwrap().join("finished"));
        finished.iter().try_for_each(|file| fs::write(file, NEW))?;
        let job =
            || -> Result<Vec<_>> { [&first, &card].into_iter().zip(finished.clone()).map(|(output, file)| Ok((folders.replaceable(output)?, file))).collect() };

        let begun = job()?;
        comes(&out)?;
        let (refused, put) = (folders.replaceable(&card).map(drop), Place::put(begun, || Ok(())));
        let moved = first.exists();
        goes(&out)?;
        let folder = card.parent().unwrap().display().to_string();
        for refused in [&refused, &put] {
            assert!(matches!(refused, Err(CraftError::Io { message }) if message.contains(&folder)), "{what}: {refused:?}");
        }
        assert!(!moved && finished.iter().all(|file| file.exists()), "{what}");
        assert_eq!(fs::read(&card).ok().as_deref(), stood.then_some(EARLIER), "{what}");
        Place::put(job()?, || Ok(()))?;
        assert_eq!([&first, &card].map(|output| fs::read(output).ok()), [Some(NEW.to_vec()), Some(NEW.to_vec())], "{what}");
    }
    for long in ["new/N.mp4", "new/N/card.mp4"].map(|name| name.replace('N', &"n".repeat(300))) {
        let sand = Sandbox::new()?;
        let output = sand.real(&long);
        let mut export = sand.journal().pending();
        export.list(from_ref(&output))?;
        let refused = export.own_folders(from_ref(&output))?.replaceable(&output).map(drop);
        assert!(matches!(&refused, Err(CraftError::Io { message }) if message.contains("too long")), "{refused:?}");
    }
    Ok(())
}

/// A finished file goes only where its export has listed it, so no end of the export loses sight of it. Where the
/// output has come to lead elsewhere in the container, by a link in the place of its folder or by one turned, the job
/// is refused before it renders, and its files stay where they are where that came while it rendered: at another
/// export's own folder, which goes with that one, at an output of another's, at one of the export's own that another of
/// its folders is for, and at a plain name. So is a name the export has not listed.
#[test]
fn a_finished_file_goes_only_where_its_export_has_listed_it() -> Test {
    for (by_link, leads_to) in [false, true].into_iter().flat_map(|by_link| ["their own", "theirs", "ours", "plain"].map(|to| (by_link, to))) {
        let sand = Sandbox::new()?;
        ["out", "theirs", "ours", "plain"].iter().try_for_each(|folder| fs::create_dir(sand.real(folder)))?;
        if by_link {
            symlink(sand.real("out"), sand.real("way"))?;
        }
        let way = sand.real(if by_link { "way" } else { "out" });
        let (card, first, ours, theirs) = (way.join("card.mp4"), sand.real("first.mp4"), sand.real("ours/card.mp4"), sand.real("theirs/card.mp4"));
        let (mut export, mut other) = (sand.journal().pending(), sand.journal().pending());
        other.list(from_ref(&theirs))?;
        let their_own = other.own_folders(from_ref(&theirs))?.of(&theirs).ok_or("no folder")?.to_path_buf();
        let outputs = [first.clone(), card.clone(), ours];
        export.list(&outputs)?;
        let folders = export.own_folders(&outputs)?;
        let own = folders.of(&first).ok_or("no folder")?;
        let finished = [own.join("first"), own.join("card")];
        finished.iter().try_for_each(|file| fs::write(file, NEW))?;
        let places = [folders.replaceable(&first)?, folders.replaceable(&card)?];

        if by_link { fs::remove_file(&way) } else { fs::rename(&way, sand.real("moved")) }?;
        let to = if leads_to == "their own" { their_own } else { sand.real(leads_to) };
        symlink(&to, &way)?;
        let (journal, case) = (fs::read(sand.file())?, format!("to {leads_to}, by a link before: {by_link}"));
        let refused = Err(elsewhere(&card, &to.join("card.mp4"), &sand.real("out/card.mp4")));
        assert_eq!(folders.replaceable(&card).map(drop), refused, "{case}");
        assert_eq!(Place::put(places.into_iter().zip(finished.clone()), || Ok(())), refused, "{case}");
        assert_eq!((finished.iter().all(|file| file.exists()), first.exists(), to.join("card.mp4").exists()), (true, false, false), "{case}");
        assert_eq!(fs::read(sand.file())?, journal, "{case}");

        let beside = sand.real("nobody-listed.mp4");
        assert_eq!(folders.replaceable(&beside).map(drop), Err(unlisted(&beside)));
        let named = export.listing().names(&[("nobody-listed.mp4", None, fs::metadata(&finished[0])?)]);
        assert_eq!((named, fs::read(sand.file())?), (Err(unlisted(&beside)), journal));
    }
    Ok(())
}

/// So does the file of one output not go to another's place, where both have one own folder, since both of theirs were
/// missing as the export asked, and one has been made a link to the other since.
#[test]
fn no_file_goes_to_another_output_of_its_export() -> Test {
    let sand = Sandbox::new()?;
    let outputs = ["one/card.mp4", "two/card.mp4"].map(|name| sand.real(name));
    let mut export = sand.journal().pending();
    export.list(&outputs)?;
    let folders = export.own_folders(&outputs)?;
    let [one, two] = &outputs;
    assert_eq!(folders.of(one), folders.of(two));
    fs::create_dir(sand.real("two"))?;
    symlink(sand.real("two"), sand.real("one"))?;
    assert_eq!(folders.replaceable(one).map(drop), Err(elsewhere(one, two, one)));
    finish(&folders, two, NEW)?;
    assert_eq!(fs::read(two)?, NEW);
    Ok(())
}

/// A link put in the place of the output's folder between the last look at it and the move takes the file nowhere
/// else: the folder is reached from the container by its names alone. Nor does one on the output's own path that is
/// turned then: the file goes where it is listed.
#[test]
fn a_move_follows_no_link_put_there_after_the_look() -> Test {
    for turned in [false, true] {
        let sand = Sandbox::new()?;
        let (card, plain) = (sand.put("out/card.mp4", EARLIER), sand.real("plain"));
        fs::create_dir(&plain)?;
        symlink(sand.real("out"), sand.real("way"))?;
        let output = if turned { sand.real("way/card.mp4") } else { card.clone() };
        let mut export = sand.journal().pending();
        export.list(from_ref(&output))?;
        let folders = export.own_folders(from_ref(&output))?;
        let (place, finished) = (folders.replaceable(&output)?, sand.put("finished", NEW));
        if turned { fs::remove_file(sand.real("way")) } else { fs::rename(sand.real("out"), sand.real("moved")) }?;
        symlink(&plain, sand.real(if turned { "way" } else { "out" }))?;
        assert_eq!(place.taken_by(&finished).is_ok(), turned);
        assert_eq!((finished.exists(), fs::read_dir(&plain)?.count()), (!turned, 0), "turned: {turned}");
        assert!(!turned || fs::read(&card)? == NEW);
    }
    Ok(())
}

/// A folder that was missing as the export listed its files, and that another writer has made since, is the one they go
/// to however it is spelt, where the volume takes the spellings for one: whether the export asked for its folder
/// before that or after, though it asks in another spelling than it listed them in, and though it names the files
/// through a link.
#[test]
fn a_folder_made_since_in_another_spelling_is_the_outputs() -> Test {
    // As the files are listed, as they are asked for and as the folder is made. Where the volume keeps the first two
    // apart, the last is another folder.
    let mut spellings = vec![["Exports", "Exports", "exports"].map(str::to_string)];
    for (spelt, other) in spellings_folding_to_one(&Sandbox::new()?) {
        spellings.extend([&spelt, &other].map(|made| [&spelt, &other, made].map(String::clone)));
    }
    for (names, asks_after) in spellings.iter().flat_map(|names| [false, true].map(|after| (names, after))) {
        let (sand, case) = (Sandbox::new()?, format!("{names:?}, asked after: {asks_after}"));
        symlink(sand.real(""), sand.real("way"))?;
        let [listed, outputs] = [&names[0], &names[1]].map(|name| ["one", "two"].map(|file| sand.real(&format!("way/{name}/{name}-{file}"))));
        let mut export = sand.journal().pending();
        export.list(&listed)?;
        let asked = if asks_after { None } else { Some(export.own_folders(&outputs)?) };
        let begun = asked.as_ref().map(|folders| folders.replaceable(&outputs[0])).transpose()?;
        fs::create_dir(sand.real(&names[2]))?;
        let folders = asked.map_or_else(|| export.own_folders(&outputs), Ok)?;
        let places = [begun.map_or_else(|| folders.replaceable(&outputs[0]), Ok), folders.replaceable(&outputs[1])];
        let places = places.into_iter().collect::<Result<Vec<_>>>().map_err(|refused| format!("{case}: {refused}"))?;
        let finished = ["one", "two"].map(|name| folders.of(&outputs[0]).unwrap().join(name));
        finished.iter().try_for_each(|file| fs::write(file, NEW))?;
        Place::put(places.into_iter().zip(finished), || Ok(()))?;
        assert_eq!(outputs.each_ref().map(|output| fs::read(output).ok()), [Some(NEW.to_vec()), Some(NEW.to_vec())], "{case}");
        export.remove()?;
        assert_eq!(outputs.map(|output| output.exists()), [false, false], "{case}");
    }
    Ok(())
}

/// Two exports whose files go into one missing folder at once each find it made, whichever makes it.
#[test]
fn a_missing_folder_two_exports_make_at_once_takes_the_files_of_both() -> Test {
    // One round seldom has both between the look and the making.
    const ROUNDS: usize = 200;
    let sand = Sandbox::new()?;
    for round in 0..ROUNDS {
        let both = std::sync::Barrier::new(2);
        let moved = &|name: &str| -> io::Result<()> {
            let output = sand.real(&format!("{round}/a/b/c/d/{name}.mp4"));
            let folders = own_folders(from_ref(&output)).unwrap();
            let (place, finished) = (folders.replaceable(&output).unwrap(), folders.of(&output).unwrap().join("finished"));
            fs::write(&finished, NEW)?;
            both.wait();
            place.taken_by(&finished)
        };
        let moved = thread::scope(|threads| ["one", "two"].map(|name| threads.spawn(move || moved(name))).map(|export| export.join().unwrap().ok()));
        assert_eq!(moved, [Some(()), Some(())], "round {round}");
    }
    Ok(())
}

/// A job finds the places of a sequence's frames about as fast where their folder has been made in another spelling
/// since they were listed: the volume is not asked of each frame whether it is each other one.
#[test]
fn a_sequence_in_another_spelling_is_found_without_asking_of_each_pair() -> Test {
    let (other, same) = (places_of_a_sequence("exports")?.min(places_of_a_sequence("exports")?), places_of_a_sequence("Exports")?);
    assert!(other <= same * 40, "the places took {other:?} in another spelling and {same:?} in the same");
    Ok(())
}

/// How long it takes to find the places of frames listed in a missing folder `Exports`, made as `made` since.
fn places_of_a_sequence(made: &str) -> std::result::Result<std::time::Duration, Failed> {
    /// Enough that asking of each pair takes hundreds of times as long as asking of each frame.
    const FRAMES: usize = 2_000;
    let sand = Sandbox::new()?;
    let frames: Vec<PathBuf> = (0..FRAMES).map(|frame| sand.real(&format!("Exports/{frame:05}.png"))).collect();
    let mut export = sand.journal().pending();
    export.list(&frames)?;
    fs::create_dir(sand.real(made))?;
    let folders = export.own_folders(&frames)?;
    let then = std::time::Instant::now();
    frames.iter().try_for_each(|frame| folders.replaceable(frame).map(drop))?;
    let took = then.elapsed();
    println!("{FRAMES} frames listed in Exports, made as {made}: {took:?}");
    Ok(took)
}

/// A writer that writes through a link has the file it led to as the export asked for its folders replaced, and the
/// link stays. One that has come to lead elsewhere refuses the job, before it renders and as its file is finished, and
/// the files it led and leads to stay. So is a link to nothing refused, where no file is to be made, and one into a
/// folder that takes nothing new, each by the name its caller knows. All of it holds with no journal as well.
#[test]
fn an_output_that_is_a_link_is_replaced_where_it_led_while_it_leads_there() -> Test {
    for listed in [false, true] {
        let sand = Sandbox::new()?;
        let at = |name: &str| sand.real(name);
        for name in ["else/there.mp4", "else/first.mp4", "else/second.mp4", "shut/there.mp4"] {
            sand.put(name, EARLIER);
        }
        for (link, to) in
            [("link.mp4", "else/there.mp4"), ("turned.mp4", "else/first.mp4"), ("shut.mp4", "shut/there.mp4"), ("way", "else"), ("way/dangling.mp4", "nowhere")]
        {
            symlink(at(to), at(link))?;
        }
        let outputs = ["link.mp4", "card.mp4", "turned.mp4", "shut.mp4", "way/dangling.mp4"].map(at);
        // A journal lists no link to nothing.
        let (asked, mut export) = (if listed { &outputs[..4] } else { &outputs[..] }, sand.journal().pending());
        if listed {
            export.list(asked)?;
        }
        let shuts = permissions_hold(&sand)?;
        set_mode(&at("shut"), 0o500)?;
        let folders = if listed { export.own_folders(asked) } else { own_folders(asked) };
        set_mode(&at("shut"), 0o700)?;
        let folders = folders?;
        let put = |place: Place, output: &Path| {
            let finished = folders.of(output).unwrap().join("finished");
            fs::write(&finished, NEW).unwrap();
            Place::put([(place, finished)], || Ok(()))
        };
        let [link, card, turned, shut, dangling] = &outputs;
        for output in [link, card] {
            put(folders.replaceable_through(output)?, output)?;
        }
        assert_eq!((fs::read(at("else/there.mp4"))?.as_slice(), fs::read_link(link)?), (NEW, at("else/there.mp4")), "listed: {listed}");
        assert_eq!(fs::read(card)?, NEW, "listed: {listed}");

        let place = folders.replaceable_through(turned)?;
        fs::remove_file(turned)?;
        symlink(at("else/second.mp4"), turned)?;
        let refused = Err(elsewhere(turned, &at("else/second.mp4"), &at("else/first.mp4")));
        assert_eq!((put(place, turned), folders.replaceable_through(turned).map(drop)), (refused.clone(), refused), "listed: {listed}");
        assert_eq!(["else/first.mp4", "else/second.mp4"].map(|file| fs::read(at(file)).unwrap()), [EARLIER, EARLIER], "listed: {listed}");

        let refused = |output: &Path| folders.replaceable_through(output).map(drop);
        if shuts {
            assert_eq!(refused(shut), Err(CraftError::io(format!("{}: {}", shut.display(), io::Error::from(Errno::ACCESS)))), "listed: {listed}");
        }
        if !listed {
            assert_eq!(refused(dangling), Err(CraftError::io(format!("{0}: cannot replace a non-regular file: {0}", dangling.display()))));
        }
    }
    Ok(())
}

/// The caller's own last look comes once, with the journal told of the files and none of them moved. Where it refuses
/// none moves, and its error is the answer, that of a job with no file to move as well.
#[test]
fn a_callers_last_look_comes_just_before_the_first_move() -> Test {
    let sand = Sandbox::new()?;
    let outputs = [sand.put("first.mp4", EARLIER), sand.real("second.mp4")];
    let mut export = sand.journal().pending();
    export.list(&outputs)?;
    let folders = export.own_folders(&outputs)?;
    let untold = fs::read(sand.file())?;
    let there = || outputs.each_ref().map(|output| fs::read(output).ok());
    for answer in [Err(CraftError::Cancelled), Ok(())] {
        let job = outputs.each_ref().map(|output| (folders.replaceable(output).unwrap(), folders.of(output).unwrap().join(output.file_name().unwrap())));
        job.iter().try_for_each(|(_, finished)| fs::write(finished, NEW))?;
        let (mut looks, before) = (Vec::new(), there());
        let put = Place::put(job, || {
            looks.push((fs::read(sand.file()).unwrap() != untold, there()));
            answer.clone()
        });
        assert_eq!((&put, looks), (&answer, vec![(true, before.clone())]));
        assert_eq!(there(), if answer.is_ok() { [Some(NEW.to_vec()), Some(NEW.to_vec())] } else { before });
    }
    assert_eq!(Place::put([], || Err(CraftError::Cancelled)), Err(CraftError::Cancelled));
    Ok(())
}

/// The acceptance, after it: an output that is no longer what stood there as the job began is left as it is, and
/// the finished file where it was. That is one written to since, another of the same size and time, one that has
/// gone, one that came where nothing stood, one the app may write no more, and a folder. One whose permissions
/// alone have changed is replaced, by a file that has them. No other file of its job has moved either, though it was
/// handed over first.
#[test]
fn an_output_that_may_not_be_replaced_is_left_as_it_is() -> Test {
    /// What another writer does at an output while the job renders.
    type Since = fn(&Path) -> io::Result<()>;
    let changes: [(&str, bool, Since); 7] = [
        ("written to", true, |output| fs::write(output, b"an edit")),
        ("another of its size and time", true, |output| {
            let (other, earlier) = (output.with_extension("other"), fs::metadata(output)?.modified()?);
            fs::write(&other, EARLIER.to_ascii_uppercase())?;
            File::options().write(true).open(&other)?.set_modified(earlier)?;
            fs::rename(&other, output)
        }),
        ("gone", true, |output| fs::remove_file(output)),
        ("come", false, |output| fs::write(output, b"theirs")),
        ("read-only", true, |output| set_mode(output, 0o444)),
        ("a folder", true, |output| fs::remove_file(output).and_then(|()| fs::create_dir(output))),
        ("of other permissions", true, |output| set_mode(output, 0o600)),
    ];
    for (since, stood, change) in changes {
        let sand = Sandbox::new()?;
        if since == "read-only" && !permissions_hold(&sand)? {
            continue;
        }
        let output = sand.real("card.mp4");
        if stood {
            sand.put("card.mp4", EARLIER);
        }
        let (folders, first) = (own_folders(from_ref(&output))?, sand.real("first.mp4"));
        let own = folders.of(&output).ok_or("no folder")?;
        let (finished, before) = (own.join("finished"), own.join("first"));
        [&finished, &before].into_iter().try_for_each(|file| fs::write(file, NEW))?;
        let job = [(folders.replaceable(&first)?, before.clone()), (folders.replaceable(&output)?, finished.clone())];
        change(&output)?;
        let changed = stands(&output);
        let put = Place::put(job, || Ok(()));
        assert_eq!((first.exists(), before.exists()), (put.is_ok(), put.is_err()), "{since}");
        if since == "of other permissions" {
            assert_eq!((put, fs::read(&output)?.as_slice(), fs::metadata(&output)?.mode() & 0o777), (Ok(()), NEW, 0o600));
            continue;
        }
        assert!(matches!(&put, Err(CraftError::Io { message }) if message.contains(&output.display().to_string())), "{since}: {put:?}");
        assert_eq!((stands(&output), fs::read(&finished)?.as_slice()), (changed, NEW), "{since}");
    }
    Ok(())
}

/// The acceptance: after a kill, a start leaves what stands where an earlier file stood, the whole new file or the
/// earlier one, and names it; and deletes the new file where nothing stood. So it does whether the export listed
/// its files or asked for its folders first, and whether it was killed in its work or had finished, when its folders
/// have gone already.
#[test]
fn a_start_never_empties_an_earlier_files_place() -> Test {
    for (ask_first, finishes) in [(false, false), (false, true), (true, false), (true, true)] {
        let sand = Sandbox::new()?;
        let outputs = outputs(&sand);
        let mut export = rendered(sand.journal().pending(), &outputs, ask_first)?;
        let mut own: Vec<PathBuf> = export.listed.iter().filter(|entry| entry.kind == Kind::OwnFolder).map(|entry| sand.real(&entry.path)).collect();
        own.sort_by(|a, b| b.cmp(a));
        if finishes {
            export.await_delivery();
        }
        export.killed();
        let recovery = sand.start()?.recovery().clone();
        let removed = [sand.real("new/card.mp4")].into_iter().chain(own.into_iter().filter(|_| !finishes)).chain([sand.real("new")]).collect();
        let untouched = vec![sand.real("over.mp4"), sand.real("unreached.mp4")];
        let case = format!("asked before it listed: {ask_first}, had finished: {finishes}");
        assert_eq!(recovery, Recovery { removed, untouched, ..Recovery::default() }, "{case}");
        assert!(only_an_earlier_files_place_is_kept(&outputs) && !sand.file().exists(), "{case}");
    }
    Ok(())
}

/// So of the file an output that is a link leads to, which is where the export's own file is.
#[test]
fn a_start_never_empties_the_place_a_link_leads_to() -> Test {
    let sand = Sandbox::new()?;
    let (link, card) = (sand.folders.container.join("link.mp4"), sand.real("else/card.mp4"));
    sand.put("else/card.mp4", EARLIER);
    symlink(&card, &link)?;
    let mut export = sand.journal().pending();
    export.list(from_ref(&link))?;
    finish(&export.own_folders(from_ref(&link))?, &card, NEW)?;
    export.killed();
    assert_eq!(sand.start()?.recovery().untouched, [card]);
    assert_eq!(fs::read(&link)?, NEW);
    Ok(())
}

/// The acceptance: the same of an export that fails, is cancelled or panics once its file has taken the earlier
/// one's place, and of one that finished and is taken back. Its caller hears the export's own end, and a start
/// finds nothing left to do.
#[test]
fn an_export_that_ends_unfinished_never_empties_an_earlier_files_place() -> Test {
    for how in ["fails", "cancels", "panics", "finishes"] {
        let sand = Sandbox::new()?;
        let outputs = outputs(&sand);
        let at = outputs.clone();
        let engine = sand.start_running(Box::new(move |_, list_outputs| {
            render(&at, false, list_outputs, &mut own_folders)?;
            ends_as(how, Value::Null)
        }))?;
        let ended = engine.send_request_with_progress_holding_files("export", Value::Null, |_, _, _| {}, &CancelToken::new())?.wait();
        match (how, ended) {
            ("finishes", Ok(finished)) => finished.files.take_back()?,
            ("fails", Err(CraftError::CommandFailed { message, .. })) => assert_eq!(message, "disk full"),
            ("cancels", Err(CraftError::Cancelled)) | ("panics", Err(CraftError::Internal { .. })) => {}
            (_, ended) => panic!("{how}: {ended:?}"),
        }
        assert!(only_an_earlier_files_place_is_kept(&outputs) && !sand.file().exists(), "{how}");
        assert_eq!(sand.start()?.recovery(), &Recovery::default(), "{how}");
    }
    Ok(())
}

/// So does a writer that outlives its call, whose file takes the earlier one's place after the call has ended.
#[test]
fn a_writer_that_outlives_its_call_empties_no_earlier_files_place() -> Test {
    let sand = Sandbox::new()?;
    let (card, (keep, kept)) = (sand.put("card.mp4", EARLIER), mpsc::channel());
    let at = card.clone();
    let engine = sand.start_running(Box::new(move |_, list_outputs| {
        list_outputs(from_ref(&at))?;
        keep.send((own_folders(from_ref(&at))?, work_outlives_the_call())).unwrap();
        Err(CraftError::Cancelled)
    }))?;
    assert!(engine.request_with_progress("export", Value::Null, |_, _, _| {}, &CancelToken::new()).is_err());
    let (folders, writer) = kept.recv()?;
    finish(&folders, &card, NEW)?;
    drop(writer);
    assert_eq!(sand.start()?.recovery().untouched, [sand.real("card.mp4")]);
    assert_eq!(fs::read(&card)?, NEW);
    Ok(())
}

/// The module's table, each entry that can be over each thing that can stand at its path.
#[test]
fn a_start_deals_with_a_file_as_the_table_says() -> Test {
    const PLACE: &str = "out/card.mp4";
    for (before, left) in [false, true].into_iter().flat_map(|before| {
        ["", NOTHING, UNREAD, "this file", "this file, named before its move", "another", "another, named before its move"].map(|left| (before, left))
    }) {
        for now in ["nothing", "a folder", "no way to it", "the file from before", "any other file", "what the disk will not tell of"] {
            if now == "the file from before" && !before {
                continue;
            }
            let case = format!("a file before: {before}, left: {left:?}, now: {now}");
            let sand = Sandbox::new()?;
            if now == "what the disk will not tell of" && !permissions_hold(&sand)? {
                continue;
            }
            let mut listed = named(PLACE);
            let (card, folder) = (sand.put(PLACE, EARLIER), sand.real("out"));
            if before {
                listed.extend(Stamp::of(&fs::metadata(&card)?).fields());
            }
            if now != "the file from before" {
                fs::remove_file(&card)?;
            }
            match now {
                "a folder" => fs::create_dir(&card)?,
                "no way to it" => fs::remove_dir(&folder).and_then(|()| symlink("out", &folder))?,
                "any other file" | "what the disk will not tell of" => fs::write(&card, NEW)?,
                _ => {}
            }
            let there = match Left::at(&card) {
                Left::File(there) => there,
                _ => Written { number: 1, stamp: Stamp { bytes: 1, modified: None }, changed: 1 },
            };
            let left_there = match left {
                "" => None,
                "this file" => Some(Left::File(there).to_value()),
                "this file, named before its move" => Some(Left::File(Written { changed: UNMOVED, ..there }).to_value()),
                "another" => Some(Left::File(Written { changed: there.changed ^ 1, ..there }).to_value()),
                "another, named before its move" => Some(Left::File(Written { number: there.number ^ 1, changed: UNMOVED, ..there }).to_value()),
                said => Some(Value::from(said)),
            };
            listed.extend(left_there.map(|left| (LEFT.to_string(), left)));
            sand.write_journal(&[Value::Object(listed)]);
            let shut = now == "what the disk will not tell of";
            if shut {
                set_mode(&folder, 0o000)?;
            }
            let started = sand.start();
            if shut {
                set_mode(&folder, 0o700)?;
            }
            let recovery = started?.recovery().clone();
            let becomes = match (now, before, left) {
                ("nothing", _, _) => "goes",
                ("a folder" | "no way to it", _, _) => "refused",
                ("the file from before", _, _) | ("any other file", true, NOTHING) => "untouched",
                (_, _, UNREAD) => "refused",
                ("what the disk will not tell of", _, _) => "failed",
                (_, _, "" | "this file" | "this file, named before its move") => "removed",
                _ => "goes",
            };
            // Where no path leads to the file, it is named as its entry has it.
            let at = if now == "no way to it" { PathBuf::from(PLACE) } else { sand.real(PLACE) };
            let named = |which: &str| if becomes == which { vec![at.clone()] } else { Vec::new() };
            let paths = |notes: &[(PathBuf, String)]| notes.iter().map(|(path, _)| path.clone()).collect::<Vec<_>>();
            assert_eq!((&recovery.untouched, &recovery.removed), (&named("untouched"), &named("removed")), "{case}");
            assert_eq!((paths(&recovery.refused), paths(&recovery.failed)), (named("refused"), named("failed")), "{case}");
            assert_eq!(
                (card.exists(), sand.file().exists()),
                (!matches!(now, "nothing" | "no way to it") && becomes != "removed", becomes == "failed"),
                "{case}"
            );
        }
    }
    Ok(())
}

/// The file `out/card.mp4`, where [`EARLIER`] stood when an export with no folder of its own listed it, and stands
/// still unless that one `reached` it and left half a movie, and the journal it left as it was killed.
fn killed_in_place(sand: &Sandbox, reached: bool) -> std::result::Result<PathBuf, io::Error> {
    let card = sand.put("out/card.mp4", EARLIER);
    let mut listed = named("out/card.mp4");
    listed.extend(Stamp::of(&fs::metadata(&card)?).fields());
    sand.write_journal(&[Value::Object(listed)]);
    if reached {
        fs::write(&card, b"half")?;
    }
    Ok(card)
}

/// What an export with no folder of its own left half-written is no earlier file: one with folders that takes its
/// entry over deletes it where it does not succeed, before its own file has come and after. Where the older export
/// had not written there yet, the earlier file still stands, and its place is kept as if that export had never been.
#[test]
fn half_a_file_is_no_earlier_file_to_the_export_that_takes_its_entry_over() -> Test {
    for (half, killed, reached, ask_first) in [false, true]
        .into_iter()
        .flat_map(|half| [false, true].map(|killed| (half, killed)))
        .flat_map(|(half, killed)| [(false, false), (false, true), (true, false), (true, true)].map(|(reached, ask_first)| (half, killed, reached, ask_first)))
    {
        let sand = Sandbox::new()?;
        let card = killed_in_place(&sand, half)?;
        let mut export = sand.journal().pending();
        let asked = if ask_first { Some(export.own_folders(from_ref(&card))?) } else { None };
        export.list(from_ref(&card))?;
        let folders = asked.map_or_else(|| export.own_folders(from_ref(&card)), Ok)?;
        if reached {
            finish(&folders, &card, NEW)?;
        }
        if killed {
            export.killed();
            sand.start()?;
        } else {
            export.remove()?;
        }
        let stays = (!half).then_some(if reached { NEW } else { EARLIER });
        let case = format!("half a file: {half}, killed: {killed}, the new file had come: {reached}, asked before it listed: {ask_first}");
        assert_eq!((fs::read(&card).ok().as_deref(), sand.file().exists()), (stays, false), "{case}");
    }
    Ok(())
}

/// A file that took an earlier one's place whole is an earlier file to the next export, where no start came
/// between: it stays when that one, with no folder of its own, fails before it writes, and goes with what that one
/// writes over it, as any file such an export writes does. The entry of the killed one goes as the next lists it.
#[test]
fn a_whole_file_a_killed_export_left_is_an_earlier_file_to_the_next() -> Test {
    for reached in [false, true] {
        let sand = Sandbox::new()?;
        let outputs = outputs(&sand);
        rendered(sand.journal().pending(), &outputs, false)?.killed();
        let mut next = sand.journal().pending();
        next.list(&outputs)?;
        if reached {
            fs::write(&outputs[0], b"half")?;
        }
        next.remove()?;
        assert!(if reached { !outputs[0].exists() } else { only_an_earlier_files_place_is_kept(&outputs) }, "the next one wrote: {reached}");
        assert_eq!(journal(&sand)?[OUTPUTS], json!([]), "the next one wrote: {reached}");
    }
    Ok(())
}

/// The acceptance, for a file of another writer's: one that came where nothing stood when the export listed its
/// output is never the export's to delete, whether it came before the export asked for its folder or since, also
/// where the output was listed after the ask, whether a job meets it before its render or as its file is
/// finished, may not write it, or never comes to it, and however the export ends, by a kill as well. A job that
/// begins once it is there replaces it, and its place then stays like any earlier file's.
#[test]
fn a_file_of_another_writer_is_never_the_exports_to_delete() -> Test {
    for met in [
        "never, come before the ask",
        "never, come before the ask over an older export's half file",
        "never, listed after the ask",
        "never, where a link leads",
        "never",
        "before the render",
        "as its file is finished",
        "read-only",
        "replaced",
    ] {
        for how in ["fails", "is taken back", "outlives its call", "is killed", "is killed once finished"] {
            let sand = Sandbox::new()?;
            if met == "read-only" && !permissions_hold(&sand)? {
                continue;
            }
            let card = if met.ends_with("half file") { killed_in_place(&sand, true)? } else { sand.real("card.mp4") };
            let (mut export, ask_first) = (sand.journal().pending(), met == "never, listed after the ask");
            let output = if met == "never, where a link leads" { sand.real("links/card.mp4") } else { card.clone() };
            if output != card {
                // A link that leads to nothing is no output, so an earlier file stood there and theirs replaces it.
                sand.put("card.mp4", EARLIER);
                fs::create_dir(sand.real("links"))?;
                symlink(&card, &output)?;
            }
            if !ask_first {
                export.list(from_ref(&output))?;
            }
            if met.starts_with("never, come before the ask") {
                fs::write(&card, THEIRS)?;
            }
            let folders = export.own_folders(from_ref(&output))?;
            if ask_first {
                export.list(from_ref(&output))?;
            }
            let begun = folders.replaceable(&card)?;
            let finished = folders.of(&card).ok_or("no folder")?.join("finished");
            fs::write(&finished, NEW)?;
            // One that came before the ask is left alone, since a second write would tell it from any file there then.
            if !met.starts_with("never, come before the ask") {
                fs::write(&card, THEIRS)?;
            }
            match met {
                "before the render" => drop(folders.replaceable(&card)?),
                "as its file is finished" => assert!(Place::put([(begun, finished)], || Ok(())).is_err()),
                "read-only" => {
                    set_mode(&card, 0o444)?;
                    assert!(folders.replaceable(&card).is_err());
                }
                "replaced" => Place::put([(folders.replaceable(&card)?, finished)], || Ok(()))?,
                _ => {}
            }
            match how {
                "fails" => export.remove()?,
                "is taken back" => {
                    export.await_delivery();
                    export.remove()?;
                }
                "outlives its call" => {
                    let writer = Claim::default();
                    export.leave(&writer)?;
                    drop(writer);
                }
                "is killed" => export.killed(),
                _ => {
                    export.await_delivery();
                    export.killed();
                }
            }
            let recovery = sand.start()?.recovery().clone();
            let stays = if met == "replaced" { NEW } else { THEIRS };
            assert_eq!(fs::read(&card).ok().as_deref(), Some(stays), "met {met}, the export {how}: {recovery:?}");
            assert!(!sand.file().exists(), "met {met}, the export {how}");
        }
    }
    Ok(())
}

/// A kill may land among the moves of a job. Each output where an earlier file stood has then that one or the new
/// one, each whole, the new files are gone where nothing stood, and so is none of another writer's, at an output the
/// job never came to. The kill is a real one. (An iPhone starts no process.)
#[cfg(not(target_os = "ios"))]
#[test]
fn a_kill_among_the_moves_of_a_job_costs_nobody_a_file() -> Test {
    let place = |part: usize| format!("exports/new/part_{part}");
    let (sand, own, parts) = killed_as_its_folder_goes(MOVES, false, |sand, parts| {
        sand.put(UNMET, THEIRS);
        (0..parts).step_by(2).for_each(|part| drop(sand.put(&place(part), EARLIER)));
    })?;
    let left = parts_in(&own)?.len();
    let gone: Vec<PathBuf> = (1..parts).step_by(2).map(|part| sand.real(&place(part))).filter(|part| part.exists()).collect();
    assert!(!gone.is_empty() && left > 0, "of {parts} files {left} had not moved, and of those where nothing stood {} had", gone.len());
    let recovery = sand.start()?.recovery().clone();
    assert!(gone.iter().all(|part| recovery.removed.contains(part)) && !own.exists(), "{recovery:?}");
    assert_eq!(fs::read(sand.real(UNMET))?, THEIRS);
    for part in 0..parts {
        let there = fs::read(sand.real(&place(part))).ok();
        assert!(if part % 2 == 0 { matches!(there.as_deref(), Some(EARLIER | b"half")) } else { there.is_none() }, "{part}: {there:?}");
    }
    Ok(())
}

/// Nothing moves before the journal says which files are the export's: where it cannot be written, or the export has
/// ended, both files stay where they were and the caller hears why.
#[test]
fn a_file_the_journal_cannot_be_told_of_is_not_moved() -> Test {
    for ended in [false, true] {
        let sand = Sandbox::new()?;
        if !permissions_hold(&sand)? {
            return Ok(());
        }
        let outputs = [sand.put("over.mp4", EARLIER), sand.real("card.mp4")];
        let (mut export, mut other) = (sand.journal().pending(), sand.journal().pending());
        export.list(&outputs)?;
        // One that runs still, so the process knows the journal when the first has ended.
        other.list(&[sand.real("other.mp4")])?;
        let folders = export.own_folders(&outputs)?;
        let finished = folders.of(&outputs[0]).ok_or("no folder")?.to_path_buf();
        let job = [("first", &outputs[0]), ("second", &outputs[1])];
        let places = job.map(|(name, output)| (folders.replaceable(output).unwrap(), finished.join(name)));
        for (_, file) in &places {
            fs::write(file, NEW)?;
        }
        let why = if ended {
            let writer = Claim::default();
            export.leave(&writer)?;
            drop(writer);
            "the export has ended"
        } else {
            set_mode(&sand.folders.config, 0o500)?;
            "pending-export journal"
        };
        let put = Place::put(places, || Ok(()));
        set_mode(&sand.folders.config, 0o700)?;
        assert!(matches!(&put, Err(CraftError::Io { message }) if message.contains(why)), "{put:?}");
        assert_eq!((fs::read(&outputs[0])?.as_slice(), outputs[1].exists(), fs::read_dir(&finished)?.count()), (EARLIER, false, 2));
    }
    Ok(())
}

/// Only a whole file of the job's own export is moved. A folder and a link are refused where the finished file should
/// be, and what a link leads to keeps its permissions; so are the files of two exports together, since the journal
/// would name those of one. Each stays where it was, and so does what stands at the output. An output of another
/// export's, which the job's own has not listed, is refused before the render.
#[test]
fn only_a_file_of_the_jobs_own_export_is_moved() -> Test {
    for (what, stood) in ["a folder", "a link", "another export's"].into_iter().flat_map(|what| [false, true].map(|stood| (what, stood))) {
        let sand = Sandbox::new()?;
        let (card, first, theirs) = (sand.real("card.mp4"), sand.real("first.mp4"), sand.put("theirs.mp4", THEIRS));
        if stood {
            sand.put("card.mp4", EARLIER);
        }
        set_mode(&theirs, 0o600)?;
        let (mut export, mut other) = (sand.journal().pending(), sand.journal().pending());
        export.list(from_ref(&first))?;
        let whose = if what == "another export's" { &mut other } else { &mut export };
        whose.list(from_ref(&card))?;
        let (folders, for_first) = (whose.own_folders(from_ref(&card))?, export.own_folders(from_ref(&first))?);
        let (finished, before) = (folders.of(&card).ok_or("no folder")?.join("finished"), for_first.of(&first).ok_or("no folder")?.join("first"));
        fs::write(&before, NEW)?;
        match what {
            "a folder" => fs::create_dir(&finished)?,
            "a link" => symlink(&theirs, &finished)?,
            _ => fs::write(&finished, NEW)?,
        }
        let there = || [&card, &first, &finished, &before, &theirs].map(|path| stands(path));
        let was = there();
        let put = Place::put([(for_first.replaceable(&first)?, before.clone()), (folders.replaceable(&card)?, finished.clone())], || Ok(()));
        assert!(put.is_err(), "{what}, an earlier file: {stood}");
        assert_eq!(there(), was, "{what}, an earlier file: {stood}: {put:?}");
        if what == "another export's" {
            assert_eq!(for_first.replaceable(&card).map(drop), Err(unlisted(&card)), "an earlier file: {stood}");
        }
    }
    Ok(())
}

/// The journal names a moved file for the outputs that have a folder alone. One that is written in place, whose earlier
/// file is the very one the move replaced, by a second name, may be half-written and goes.
#[test]
fn a_move_says_nothing_of_a_file_written_in_place() -> Test {
    let sand = Sandbox::new()?;
    let (card, in_place) = (sand.put("a/card.mp4", EARLIER), sand.real("b/card.mp4"));
    fs::create_dir(sand.real("b"))?;
    if skipped_if_refused(fs::hard_link(&card, &in_place))?.is_none() {
        return Ok(());
    }
    let mut export = sand.journal().pending();
    export.list(&[card.clone(), in_place.clone()])?;
    finish(&export.own_folders(from_ref(&card))?, &card, NEW)?;
    fs::remove_file(&in_place)?;
    fs::write(&in_place, b"half")?;
    export.remove()?;
    assert_eq!((fs::read(&card)?.as_slice(), in_place.exists()), (NEW, false));
    Ok(())
}

/// The folder of [`long_name`].
fn long_folder() -> String {
    ["d".repeat(200), "e".repeat(200), "f".repeat(200)].join("/")
}

/// A frame of a sequence whose names are so long that few of them fill the journal.
fn long_name(frame: usize) -> String {
    format!("{}/{frame:0200}.png", long_folder())
}

/// Name a file like `whole` for each of the first `frames` ([`long_name`]) of `export`, where nothing stands.
fn named_all(export: &Pending, frames: usize, whole: &fs::Metadata) -> Result<()> {
    let names: Vec<String> = (0..frames).map(long_name).collect();
    export.listing().names(&names.iter().map(|name| (name.as_str(), None, whole.clone())).collect::<Vec<_>>())
}

/// Whether `listed` is refused in the words of a list that is too long.
fn too_long(listed: &Result<()>) -> bool {
    matches!(listed, Err(CraftError::Io { message }) if message.ends_with("the journal would grow past the 16777216 bytes it holds"))
}

/// A sequence is listed only where the journal can hold the names its files get later, each as long as one can come to,
/// so none is refused once it has rendered. One frame more is refused, in the words of a list that is too long, by the
/// listing or by the ask, whichever comes last. Where every export writes in place there are no names, and no room is
/// kept for any.
#[test]
fn a_sequence_the_journal_could_not_name_is_refused_before_it_renders() -> Test {
    for (ask_first, more) in [(false, 0), (false, 1000), (true, 1)] {
        let sand = Sandbox::new()?;
        fs::create_dir_all(sand.real(&long_folder()))?;
        let mut export = sand.journal().pending();
        let length = |frames: usize| {
            let left = json!({ FILE: u64::MAX, BYTES: u64::MAX, MODIFIED: u64::MAX, CHANGED: UNMOVED });
            let own = json!({ EXPORT: export.export, PATH: format!("{}/.craftbridge-export-0123456789abcdef", long_folder()) });
            let frames = vec![json!({ EXPORT: export.export, LEFT: left, PATH: long_name(0) }); frames];
            json!({ OUTPUTS: frames, OWN_FOLDERS: [own], TAKEN: EVERY }).to_string().len()
        };
        let fit = 1 + (usize::try_from(MAX_JOURNAL_BYTES)? - length(1)) / (length(2) - length(1));
        let frames: Vec<PathBuf> = (0..fit + more).map(|frame| sand.real(&long_name(frame))).collect();
        let listed = if ask_first {
            export.own_folders(&frames[..1])?;
            export.list(&frames)
        } else {
            // Until the ask they are files written in place, which take no names, so a thousand more than fit are listed.
            export.list(&frames)?;
            export.own_folders(&frames[..1]).map(drop)
        };
        let case = format!("{} frames, asked before it listed: {ask_first}", frames.len());
        if more > 0 {
            assert!(too_long(&listed), "{case}: {listed:?}");
            continue;
        }
        listed?;
        let whole = fs::metadata(sand.put("finished.png", NEW))?;
        assert_eq!(named_all(&export, frames.len(), &whole), Ok(()), "{case}");
    }
    Ok(())
}

/// What an export that writes in place has yet to say of its files, as it finishes, is kept room for as well while
/// another has a folder of its own, whichever of the two comes last: its finish takes no room from the names. Listed
/// beside each other are only as many as the journal can then hold all of.
#[test]
fn an_export_in_place_leaves_the_names_of_another_their_room() -> Test {
    for (in_place, in_place_last) in [(11_000, true), (11_000, false), (9_000, true)] {
        let sand = Sandbox::new()?;
        fs::create_dir_all(sand.real(&long_folder()))?;
        let frames: Vec<PathBuf> = (0..8_000 + in_place).map(|frame| sand.real(&long_name(frame))).collect();
        let (own, others) = frames.split_at(8_000);
        let (mut export, mut beside) = (sand.journal().pending(), sand.journal().pending());
        if !in_place_last {
            beside.list(others)?;
        }
        export.list(own)?;
        let asked = export.own_folders(&own[..1]).map(drop);
        let listed = if in_place_last { asked.and_then(|()| beside.list(others)) } else { asked };
        let case = format!("{in_place} in place, listed last: {in_place_last}");
        if in_place > 9_000 {
            assert!(too_long(&listed), "{case}: {listed:?}");
            continue;
        }
        listed?;
        fs::write(&others[0], NEW)?;
        let whole = fs::metadata(&others[0])?;
        beside.await_delivery();
        assert_eq!(named_all(&export, own.len(), &whole), Ok(()), "{case}");
    }
    Ok(())
}

/// The journal lists files only where it can hold the longest it may have to say of them later: the names, where the
/// disk would not say what an older export had left too. The most that fit are listed, and one more is refused. What is
/// taken meanwhile never has a write refused, however many files it names and whoever's they are, since a start and
/// the end of any export add to it: where their names have no room the journal says that every set-aside entry yields,
/// and it names them again once there is room.
#[test]
fn a_listing_leaves_room_for_the_longest_the_journal_may_have_to_say() -> Test {
    let sand = Sandbox::new()?;
    let journal = sand.journal();
    let named = Left::File(Written { number: u64::MAX, stamp: Stamp { bytes: u64::MAX, modified: Some(u64::MAX) }, changed: UNMOVED });
    let entries = |files: usize, left: Left| -> Vec<Entry> {
        (0..files).map(|file| Entry { path: long_name(file), kind: Kind::File(None), export: Some(1), left: Some(left) }).collect()
    };
    let taken = |files: usize| {
        let mut taken = Taken::default();
        taken.extend((0..files).map(|file| format!("{}-of-another-export", long_name(file))));
        taken
    };
    let length = |files: usize| {
        let files: Vec<Value> = entries(files, named).iter().map(Entry::to_value).collect();
        json!({ OUTPUTS: files, TAKEN: EVERY }).to_string().len()
    };
    let most = 1 + (usize::try_from(MAX_JOURNAL_BYTES)? - length(1)) / (length(2) - length(1));
    for (before, already) in [(Left::Unread, 0), (Left::Nothing, 1), (named, MAX_TAKEN)] {
        let list = |files: usize| {
            let entries = entries(files, before);
            journal.list(&entries, entries.iter(), &taken(already))
        };
        assert_eq!(list(most), Ok(()), "{before:?}, {already} taken");
        assert!(too_long(&list(most + 1)), "{before:?}, {already} taken");
    }
    for (files, comes, record) in [(most, 0, Value::Null), (most, 1, json!(EVERY)), (most, MAX_TAKEN, json!(EVERY)), (1, 1, taken(1).to_value().into())] {
        journal.write(&entries(files, named), &taken(comes))?;
        assert_eq!(super::own_folders::journal(&sand)?[TAKEN], record, "{files} files named, {comes} taken");
    }
    assert!(journal.write(&entries(most + 1, named), &taken(1)).is_err(), "one more was refused for nothing");
    Ok(())
}

/// What a listing leaves as room is what the journal takes up once its running files have said the longest they can, to
/// the byte: the names, the word of one that writes in place with the key it comes under, and that every set-aside
/// entry yields. Measured against real writes, not counted on paper.
#[test]
fn the_room_a_listing_leaves_covers_what_the_journal_must_then_hold() -> Test {
    let sand = Sandbox::new()?;
    let journal = sand.journal();
    let longest = |changed| Left::File(Written { number: u64::MAX, stamp: Stamp { bytes: u64::MAX, modified: Some(u64::MAX) }, changed });
    let entry = |file: usize, left: Option<Left>| Entry { path: long_name(file), kind: Kind::File(None), export: Some(1), left };
    let listed = [entry(1, Some(Left::Nothing)), entry(2, None)];
    journal.write(&listed, &Taken::default())?;
    let before = fs::metadata(sand.file())?.len();
    journal.write(&[entry(1, Some(longest(UNMOVED))), entry(2, Some(longest(i64::MAX)))], &Taken::every())?;
    let growth = usize::try_from(fs::metadata(sand.file())?.len() - before)?;
    assert_eq!(Journal::yet_to_say(listed.iter(), &Taken::default()), growth);
    Ok(())
}

/// A job that is stopped between its moves, by a place that has changed or a move the disk refuses, has moved the files
/// before that one and none after it. The export's end then deals with each as if the job had been whole: what came
/// where nothing stood goes, what took an earlier file's place stays, and so does what another writer puts since where
/// the job never came, though the journal has named the export's own file for it.
#[test]
fn a_job_stopped_between_its_moves_leaves_every_place_whole() -> Test {
    for killed in [false, true] {
        let sand = Sandbox::new()?;
        let (over, kept) = (sand.put("over.mp4", EARLIER), sand.put("kept.mp4", EARLIER));
        let outputs = [sand.real("card.mp4"), over, kept, sand.real("late.mp4")];
        let mut export = sand.journal().pending();
        export.list(&outputs)?;
        let folders = export.own_folders(&outputs)?;
        let mut job = Vec::new();
        for output in &outputs {
            let finished = folders.of(output).ok_or("no folder")?.join(output.file_stem().ok_or("no name")?);
            fs::write(&finished, NEW)?;
            job.push((folders.replaceable(output)?, finished));
        }
        // The first move takes this file along, so the disk has none for the third.
        job[2].1 = job[0].1.clone();
        let put = Place::put(job, || Ok(()));
        assert!(matches!(&put, Err(CraftError::Io { message }) if message.contains("kept.mp4")), "{put:?}");
        let there = || outputs.each_ref().map(|output| fs::read(output).unwrap_or_default());
        assert_eq!(there(), [NEW, NEW, EARLIER, b""]);
        sand.put("late.mp4", THEIRS);
        if killed {
            export.killed();
            sand.start()?;
        } else {
            export.remove()?;
        }
        assert_eq!(there(), [b"", NEW, EARLIER, THEIRS], "killed: {killed}");
    }
    Ok(())
}

/// Two jobs of one export may put one output, as the render log of two formats of one name is: the second file has
/// the place of the first, so it goes with an export that does not succeed where nothing stood before the first, and
/// stays where an earlier file did. One job that hands an output over twice puts it once.
#[test]
fn a_file_that_replaces_the_exports_own_goes_as_that_one_would() -> Test {
    for (stood, killed) in [(false, false), (false, true), (true, false), (true, true)] {
        let sand = Sandbox::new()?;
        let log = sand.real("card.log");
        if stood {
            sand.put("card.log", EARLIER);
        }
        let mut export = sand.journal().pending();
        export.list(from_ref(&log))?;
        let folders = export.own_folders(from_ref(&log))?;
        finish(&folders, &log, b"the first format's")?;
        finish(&folders, &log, NEW)?;
        let own = folders.of(&log).ok_or("no folder")?.to_path_buf();
        for name in ["one", "two"] {
            fs::write(own.join(name), name)?;
        }
        let twice = ["one", "two"].map(|name| (folders.replaceable(&log).unwrap(), own.join(name)));
        assert!(Place::put(twice, || Ok(())).is_err());
        assert_eq!((fs::read(&log)?.as_slice(), own.join("two").exists()), (b"one".as_slice(), true));
        if killed {
            export.killed();
            sand.start()?;
        } else {
            export.remove()?;
        }
        assert_eq!(log.exists(), stood, "killed: {killed}");
    }
    Ok(())
}

/// An output is listed where its folder lands, and one whose folder has become a link out of the container since is
/// refused, before the render and as its file is finished: the file would land where no end of the export removes it.
#[test]
fn a_finished_file_follows_no_link_out_of_the_container() -> Test {
    let sand = Sandbox::new()?;
    let (card, folder) = (sand.real("out/card.mp4"), sand.real("out"));
    fs::create_dir(&folder)?;
    let mut export = sand.journal().pending();
    export.list(from_ref(&card))?;
    let folders = export.own_folders(from_ref(&card))?;
    let place = folders.replaceable(&card)?;
    let finished = sand.put("finished.mp4", NEW);
    fs::rename(&folder, sand.real("moved"))?;
    symlink(&sand.outside, &folder)?;
    for refused in [Place::put([(place, finished.clone())], || Ok(())), folders.replaceable(&card).map(drop)] {
        assert!(matches!(&refused, Err(CraftError::Io { message }) if message.contains("outside the container")), "{refused:?}");
    }
    export.remove()?;
    assert!(finished.is_file() && !sand.outside.join("card.mp4").exists());
    Ok(())
}

/// Which file another writer has put at an output is told for each output apart: a copy of the earlier file at one,
/// of its size and time, put where nothing stood at another, is the only one left once the first is replaced.
#[test]
fn a_copy_of_one_outputs_earlier_file_at_another_is_not_the_exports() -> Test {
    let sand = Sandbox::new()?;
    let (card, copy) = (sand.put("card.mp4", EARLIER), sand.real("copy.mp4"));
    let mut export = sand.journal().pending();
    export.list(&[card.clone(), copy.clone()])?;
    let folders = export.own_folders(from_ref(&card))?;
    sand.put("copy.mp4", EARLIER);
    File::options().write(true).open(&copy)?.set_modified(fs::metadata(&card)?.modified()?)?;
    finish(&folders, &card, NEW)?;
    export.remove()?;
    assert_eq!((fs::read(&card)?.as_slice(), fs::read(&copy).ok().as_deref()), (NEW, Some(EARLIER)));
    Ok(())
}

/// A finished export that is taken back while another runs at its path leaves the other its place. Where its own
/// file stays, having taken an earlier one's place whole, that is the other's earlier file, and stays when the
/// other fails. Where it goes, being written in place, it goes with the other's end, whose folder saves nothing: no
/// earlier file is left by then.
#[test]
fn a_file_taken_back_under_a_running_export_is_its_earlier_file_only_where_it_stays() -> Test {
    for (whole, ask_late) in [(true, false), (true, true), (false, false), (false, true)] {
        let sand = Sandbox::new()?;
        let card = sand.put("card.mp4", EARLIER);
        let mut earlier = sand.journal().pending();
        earlier.list(from_ref(&card))?;
        if whole {
            finish(&earlier.own_folders(from_ref(&card))?, &card, NEW)?;
        } else {
            fs::write(&card, NEW)?;
        }
        earlier.await_delivery();
        let mut running = sand.journal().pending();
        running.list(from_ref(&card))?;
        if !ask_late {
            running.own_folders(from_ref(&card))?;
        }
        earlier.remove()?;
        assert_eq!(fs::read(&card)?, NEW, "a running export lost what is at its path");
        if ask_late {
            running.own_folders(from_ref(&card))?;
        }
        running.remove()?;
        assert_eq!(card.exists(), whole, "it asked for its folders once the other was taken back: {ask_late}");
        assert!(!sand.file().exists());
    }
    Ok(())
}

/// An older export that is taken back once a job has named its file, and before that file is moved, takes nothing from
/// the name: the file came where nothing stood, so it goes with its export, by its end or by a start after a kill.
#[test]
fn a_file_named_for_its_move_stays_its_exports_whoever_is_taken_back_meanwhile() -> Test {
    for (replaced, killed) in [(false, false), (false, true), (true, false), (true, true)] {
        let sand = Sandbox::new()?;
        let card = sand.real("card.mp4");
        let mut older = sand.journal().pending();
        if replaced {
            fs::write(&card, EARLIER)?;
        }
        older.list(from_ref(&card))?;
        let folders = older.own_folders(from_ref(&card))?;
        if replaced {
            finish(&folders, &card, b"another movie")?;
            fs::remove_file(&card)?;
        }
        older.await_delivery();
        let mut export = sand.journal().pending();
        export.list(from_ref(&card))?;
        let finished = export.own_folders(from_ref(&card))?.of(&card).ok_or("no folder")?.join("finished");
        fs::write(&finished, NEW)?;
        export.listing().names(&[("card.mp4", None, fs::metadata(&finished)?)])?;
        older.remove()?;
        fs::rename(&finished, &card)?;
        if killed {
            export.killed();
            sand.start()?;
        } else {
            export.remove()?;
        }
        assert!(!card.exists(), "the older one had replaced a file: {replaced}, killed: {killed}");
    }
    Ok(())
}

/// A journal that cannot be cleared puts a finished file at risk only where a start would delete it, so the export's
/// caller hears of the one where nothing stood, and of none where each took an earlier file's place whole.
#[test]
fn a_journal_that_cannot_be_cleared_puts_no_whole_file_at_risk() -> Test {
    for (holds, all) in [(false, false), (false, true), (true, false), (true, true)] {
        let sand = Sandbox::new()?;
        if !permissions_hold(&sand)? {
            return Ok(());
        }
        let outputs = outputs(&sand);
        if all {
            sand.put("new/card.mp4", EARLIER);
        }
        let mut export = rendered(sand.journal().pending(), &outputs, false)?;
        set_mode(&sand.folders.config, 0o500)?;
        if holds {
            export.await_delivery();
        }
        let kept = export.clear();
        set_mode(&sand.folders.config, 0o700)?;
        let named = format!("may delete {}: copy", sand.real("new/card.mp4").display());
        let case = format!("its caller held the files: {holds}, each over an earlier one: {all}");
        assert!(if all { kept.is_ok() } else { matches!(&kept, Err(CraftError::Io { message }) if message.contains(&named)) }, "{case}: {kept:?}");
        let recovery = sand.start()?.recovery().clone();
        assert_eq!((recovery.untouched.contains(&sand.real("over.mp4")), outputs[2].exists()), (true, all), "{case}: {recovery:?}");
        assert_eq!(fs::read(&outputs[0])?, NEW, "{case}");
    }
    Ok(())
}

/// So it is told by what the journal holds: a running export that took over the record of one taken back has a file a
/// start deletes, whatever folders it has, so a finish the journal never heard of is no success to its caller. Its
/// folder waits for that start too.
#[test]
fn a_finished_file_on_an_older_record_is_at_risk_while_the_journal_cannot_be_written() -> Test {
    let sand = Sandbox::new()?;
    if !permissions_hold(&sand)? {
        return Ok(());
    }
    let card = sand.real("card.mp4");
    let mut earlier = sand.journal().pending();
    earlier.list(from_ref(&card))?;
    sand.put("card.mp4", b"half");
    earlier.await_delivery();
    let mut running = sand.journal().pending();
    running.list(from_ref(&card))?;
    let folders = running.own_folders(from_ref(&card))?;
    let own = folders.of(&card).ok_or("no folder")?.to_path_buf();
    earlier.remove()?;
    finish(&folders, &card, NEW)?;
    set_mode(&sand.folders.config, 0o500)?;
    running.await_delivery();
    let kept = running.clear();
    set_mode(&sand.folders.config, 0o700)?;
    let named = format!("may delete {}: copy", card.display());
    assert!(matches!(&kept, Err(CraftError::Io { message }) if message.contains(&named)), "{kept:?}");
    assert_eq!(sand.start()?.recovery().removed, [card, own]);
    Ok(())
}

/// Only of what a folder of the export's own is for does the ask say that the export has left nothing there: not of
/// a file in a folder it asked for none in, and of none where the ask failed. Such a file may be half-written, so a
/// start deletes it though an earlier one stood there.
#[test]
fn a_file_with_no_folder_of_its_own_is_dealt_with_as_one_that_may_be_half_written() -> Test {
    let sand = Sandbox::new()?;
    if !permissions_hold(&sand)? {
        return Ok(());
    }
    let (asked, unasked, locked) = (sand.put("a/card.mp4", EARLIER), sand.put("b/card.mp4", EARLIER), sand.put("locked/card.mp4", EARLIER));
    let mut export = sand.journal().pending();
    export.list(&[asked.clone(), unasked.clone()])?;
    let folders = export.own_folders(from_ref(&asked))?;
    assert!(folders.of(&unasked).is_none());
    let mut refused = sand.journal().pending();
    refused.list(from_ref(&locked))?;
    let ask = own_folders_as_it_closes(&mut refused, &sand, &locked)?;
    assert!(ask.is_err(), "{ask:?}");
    for card in [&unasked, &locked] {
        fs::write(card, b"half")?;
    }
    let nothing: Vec<bool> = journal(&sand)?[OUTPUTS].as_array().ok_or("no outputs")?.iter().map(|entry| entry.get(LEFT) == Some(&json!(NOTHING))).collect();
    assert_eq!(nothing, [true, false, false]);
    export.killed();
    let recovery = sand.start()?.recovery().clone();
    assert_eq!(recovery.untouched, [sand.real("a/card.mp4")]);
    assert!(recovery.removed.starts_with(&[sand.real("b/card.mp4"), sand.real("locked/card.mp4")]), "{recovery:?}");
    Ok(())
}

/// An entry in a journal set aside costs an earlier file's place nothing either. Where the export that made it
/// never reached the file, the one a later export puts there whole stays, though that export is killed or fails;
/// where it left half a file and the later one never came, that goes. So does half a file the later one left,
/// having no folder of its own, though the entry set aside is of an export that had. Of the two, the record names the
/// one that goes with the later one's end, whose place is another writer's from then on.
#[test]
fn an_entry_set_aside_never_empties_an_earlier_files_place() -> Test {
    for (reached, killed) in [(false, true), (false, false), (true, true), (true, false)] {
        let sand = Sandbox::new()?;
        let card = killed_in_place(&sand, reached)?;
        fs::rename(sand.file(), sand.shelf())?;
        let mut later = sand.journal().pending();
        later.list(from_ref(&card))?;
        let folders = later.own_folders(from_ref(&card))?;
        if !reached {
            finish(&folders, &card, NEW)?;
        }
        if killed {
            later.killed();
        } else {
            later.remove()?;
        }
        let recovery = sand.start()?.recovery().clone();
        let case = format!("the earlier export had written there: {reached}, the later one was killed: {killed}: {recovery:?}");
        assert_eq!(fs::read(&card).ok().as_deref(), (!reached).then_some(NEW), "{case}");
        assert!(!sand.file().exists() && shelved(&sand)?.is_empty(), "{case}");
    }
    let sand = Sandbox::new()?;
    let card = killed_in_place(&sand, false)?;
    let mut listed = journal(&sand)?;
    listed[OUTPUTS][0][LEFT] = Value::from(NOTHING);
    fs::write(sand.shelf(), listed.to_string())?;
    fs::write(&card, b"half")?;
    let mut later = sand.journal().pending();
    later.list(&[sand.put("other.mp4", EARLIER)])?;
    fs::write(sand.real("other.mp4"), b"half")?;
    later.remove()?;
    assert_eq!(journal(&sand)?[TAKEN], json!([{ PATH: "other.mp4" }]));
    let recovery = sand.start()?.recovery().clone();
    assert_eq!((recovery.removed, recovery.untouched), (vec![sand.real("out/card.mp4")], Vec::new()));
    assert!(!card.exists());
    Ok(())
}

/// Nor does it where the disk will not tell of the file as the later export ends: not where that one has finished
/// and is killed before its caller has the answer, so that nobody can say which file it left, and not where it
/// fails, though the older one had left half a file.
#[test]
fn an_entry_set_aside_empties_no_place_the_disk_will_not_tell_of() -> Test {
    for finishes in [true, false] {
        let sand = Sandbox::new()?;
        if !permissions_hold(&sand)? {
            return Ok(());
        }
        let (card, folder) = (killed_in_place(&sand, !finishes)?, sand.real("out"));
        fs::rename(sand.file(), sand.shelf())?;
        let mut later = sand.journal().pending();
        later.list(from_ref(&card))?;
        finish(&later.own_folders(from_ref(&card))?, &card, NEW)?;
        set_mode(&folder, 0o000)?;
        let ended = if finishes {
            later.await_delivery();
            later.killed();
            Ok(())
        } else {
            later.remove()
        };
        set_mode(&folder, 0o700)?;
        assert_eq!(ended.is_ok(), finishes, "{ended:?}");
        let recovery = sand.start()?.recovery().clone();
        assert_eq!(fs::read(&card).ok().as_deref(), Some(NEW), "the later export finished: {finishes}: {recovery:?}");
        assert!(recovery.untouched.contains(&sand.real("out/card.mp4")) && !sand.file().exists(), "{recovery:?}");
    }
    Ok(())
}

/// Nor where the entry that says the file stays has gone by the time a start reads the journal set aside: with the
/// start before, which could not read it; with an export that finished there and is taken back, or yields to the next
/// that does, whose own end then says nothing of the file; with the next listing, of what a writer that outlived
/// its call left; and with one whose file another writer has replaced, or came before.
#[test]
fn a_file_that_stays_outlives_its_entry_while_a_journal_waits_set_aside() -> Test {
    let gone = ["a start", "a start, finished", "a take-back, then a failure", "a take-back, then a kill", "a later finish", "a listing"];
    let theirs = ["taken back, replaced", "killed, replaced", "failed, never met", "killed, met"];
    for how in gone.into_iter().chain(theirs) {
        let sand = Sandbox::new()?;
        if !permissions_hold(&sand)? {
            return Ok(());
        }
        let card = killed_in_place(&sand, false)?;
        fs::rename(sand.file(), sand.shelf())?;
        let stays = if theirs.contains(&how) { THEIRS } else { NEW };
        if stays == THEIRS {
            fs::remove_file(&card)?;
        }
        let (mut export, mut other) = (sand.journal().pending(), sand.journal().pending());
        export.list(from_ref(&card))?;
        let folders = export.own_folders(from_ref(&card))?;
        if stays == NEW || how.ends_with("replaced") {
            finish(&folders, &card, NEW)?;
        }
        match how {
            "a start" | "a start, finished" => {
                if how == "a start, finished" {
                    export.await_delivery();
                }
                export.killed();
                set_mode(&sand.shelf(), 0o000)?;
                let started = sand.start().map(drop);
                set_mode(&sand.shelf(), 0o600)?;
                started?;
                assert!(!shelved(&sand)?.is_empty(), "{how}: the journal set aside was read");
            }
            "a take-back, then a failure" | "a take-back, then a kill" | "a later finish" => {
                export.await_delivery();
                other.list(from_ref(&card))?;
                other.own_folders(from_ref(&card))?;
                if how == "a later finish" {
                    other.await_delivery();
                    other.remove()?;
                    export.remove()?;
                } else {
                    export.remove()?;
                    if how.ends_with("kill") { other.killed() } else { other.remove()? }
                }
            }
            "a listing" => {
                other.list(&[sand.real("other.mp4")])?;
                let writer = Claim::default();
                export.leave(&writer)?;
                drop(writer);
                let mut next = sand.journal().pending();
                next.list(from_ref(&card))?;
                next.remove()?;
                other.remove()?;
            }
            "taken back, replaced" | "killed, replaced" => {
                export.await_delivery();
                fs::remove_file(&card)?;
                sand.put("out/card.mp4", THEIRS);
                if how.starts_with("killed") { export.killed() } else { export.remove()? }
            }
            "failed, never met" => {
                sand.put("out/card.mp4", THEIRS);
                export.remove()?;
            }
            _ => {
                sand.put("out/card.mp4", THEIRS);
                drop(folders.replaceable(&card)?);
                export.killed();
            }
        }
        let recovery = sand.start()?.recovery().clone();
        assert_eq!(fs::read(&card).ok().as_deref(), Some(stays), "{how}: {recovery:?}");
        assert!(!sand.file().exists() && shelved(&sand)?.is_empty(), "{how}: {recovery:?}");
    }
    Ok(())
}

/// Of two entries of one file each deals with what its own export left, whenever the journal was last written: half a
/// file a running export left in place goes, though one that had finished before, with a folder of its own, never came
/// to the file. A start says of the file what became of it, once.
#[test]
fn a_finished_exports_entry_is_older_than_a_running_ones() -> Test {
    let sand = Sandbox::new()?;
    let card = sand.put("card.mp4", EARLIER);
    let mut finished = sand.journal().pending();
    finished.list(from_ref(&card))?;
    finished.own_folders(from_ref(&card))?;
    finished.await_delivery();
    let mut running = sand.journal().pending();
    running.list(from_ref(&card))?;
    let mut other = sand.journal().pending();
    other.list(&[sand.real("other.mp4")])?;
    other.remove()?;
    fs::write(&card, b"half")?;
    running.killed();
    let removed = vec![sand.real("card.mp4")];
    assert_eq!(sand.start()?.recovery(), &Recovery { removed, ..Recovery::default() });
    assert!(!card.exists());
    Ok(())
}

/// Where two journals wait set aside and each has an entry of the file, each deals with what its own export left: a
/// file that came whole stays though the older export had no folder of its own, and half a file goes though the older
/// one had.
#[test]
fn of_two_entries_set_aside_each_deals_with_its_own_exports_file() -> Test {
    for whole in [true, false] {
        let sand = Sandbox::new()?;
        let card = sand.put("card.mp4", EARLIER);
        for (at, own_folder) in [(1, !whole), (2, whole)] {
            let mut export = sand.journal().pending();
            export.list(from_ref(&card))?;
            match (own_folder, at) {
                (true, 1) => drop(export.own_folders(from_ref(&card))?),
                (true, _) => finish(&export.own_folders(from_ref(&card))?, &card, NEW)?,
                (false, 1) => {}
                (false, _) => fs::write(&card, b"half")?,
            }
            export.killed();
            fs::rename(sand.file(), sand.folders.config.join(format!("{SHELF_PREFIX}{at}.json")))?;
        }
        let recovery = sand.start()?.recovery().clone();
        assert_eq!((fs::read(&card).ok().as_deref(), shelved(&sand)?.len()), (whole.then_some(NEW), 0), "{recovery:?}");
    }
    Ok(())
}

/// A running export lists a file whose entry a journal set aside holds, from an export that had finished there. A
/// start says of the entry that nobody can tell whose the file is only where it might delete it: one whose export left
/// nothing there has nothing left to do, and goes.
#[test]
fn an_entry_of_a_whole_file_does_not_wait_for_a_running_export() -> Test {
    for whole in [false, true] {
        let sand = Sandbox::new()?;
        let card = sand.put("card.mp4", EARLIER);
        let mut running = sand.journal().pending();
        running.list(from_ref(&card))?;
        let mut waiting = json!({ PATH: "card.mp4", BYTES: 1, LEFT: Left::at(&card).to_value() });
        if whole {
            waiting[LEFT] = Value::from(NOTHING);
        }
        fs::write(sand.shelf(), json!({ OUTPUTS: [waiting] }).to_string())?;
        let recovery = sand.start()?.recovery().clone();
        assert_eq!(recovery.failed.len(), usize::from(!whole), "{recovery:?}");
        assert_eq!(journal(&sand)?[OUTPUTS].as_array().map(Vec::len), Some(if whole { 1 } else { 2 }));
        running.clear()?;
        assert_eq!(fs::read(&card)?, EARLIER);
    }
    Ok(())
}
