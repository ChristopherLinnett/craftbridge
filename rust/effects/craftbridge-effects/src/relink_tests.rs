//! Media that moved, was saved on its own clock, or is read again (AD1): the session's importer against the
//! one EffectCraft's own host imports through, and each way an app points an item at a moved file, up to the
//! pixels of its frame. The media are made here, so the tests run on a phone as on the host.

use std::fs::File;
use std::path::{Path, PathBuf};

use craftbridge_core::{CraftApp, PixelFormat, Platform};
use effectcraft_engine::project::Footage;
use effectcraft_engine::{Importer, PictureInput};
use serde_json::{Value, json};

use crate::EffectCraftApp;
use crate::hardware::HardwareChoice;
use crate::session;
use crate::session::tests::{Scratch, folders, hosts_importer};

/// The pictures of [`movie`], each a coded slice of one grey over a 16 by 16 picture, darkest first. They, and of
/// the first the headers of [`PICTURE`], are what `ffmpeg -f lavfi -i
/// "nullsrc=size=16x16:rate=25,geq=lum=32+20*N:cb=128:cr=128" -frames:v 4 -c:v mpeg2video -g 5 -bf 0 -threads 1
/// -flags:v +bitexact` writes of four flat pictures, each of which it codes on its own.
const GREYS: [&[u8]; 4] = [&[0xf8, 0xfd, 0x29, 0x48, 0x88], &[0xf9, 0x9d, 0x29, 0x48, 0x88], &[0xf0, 0xf4, 0xa5, 0x22, 0x20], &[0xf3, 0x74, 0xa5, 0x22, 0x20]];

/// What comes before each slice: the sequence header of a 16 by 16 progressive MPEG-2 video of 25 pictures
/// a second with its extension, the header of a closed group of one picture, and that intra picture's header
/// and extension, up to the start of its one slice.
const PICTURE: &[u8] = &[
    0, 0, 1, 0xb3, 0x01, 0x00, 0x10, 0x13, 0xff, 0xff, 0xe0, 0x18, 0, 0, 1, 0xb5, 0x14, 0x8a, 0x00, 0x01, 0x00, 0x00, 0, 0, 1, 0xb8, 0x00, 0x08, 0x00, 0x40, 0,
    0, 1, 0x00, 0x00, 0x0f, 0xff, 0xf8, 0, 0, 1, 0xb5, 0x8f, 0xff, 0xf3, 0x41, 0x80, 0, 0, 1, 0x01, 0x13,
];

/// An MPEG-2 program stream of the four [`GREYS`], a packet each, those of `stamped` with their time, and
/// then a packet of DTS sound where `sound` asks for one, which EffectCraft plays none of and an import says
/// it left out. EffectCraft plays a stream on its picture clock when some of its pictures carry a time and
/// others do not, and on the reader's index when every one does.
fn movie(stamped: &[usize], sound: bool) -> Vec<u8> {
    let mut stream = vec![0, 0, 1, 0xba, 0x21, 0x00, 0x01, 0x00, 0x01, 0xc3, 0x33, 0x67];
    let mut packet = |id: u8, contents: &[&[u8]]| {
        let contents = contents.concat();
        stream.extend([0, 0, 1, id]);
        stream.extend(u16::try_from(contents.len()).unwrap().to_be_bytes());
        stream.extend(contents);
    };
    let unstamped: &[u8] = &[0x0f];
    for (at, grey) in GREYS.iter().enumerate() {
        // A time counts the 90 kHz clock, 3600 to a picture, in 33 bits with a marker after each group of them.
        let time = 45_000 + 3_600 * at;
        let byte = |bits: usize| u8::try_from(bits & 0xff).unwrap();
        let time = [0x21 | byte(time >> 29 & 0x0e), byte(time >> 22), byte(time >> 14) | 1, byte(time >> 7), byte(time << 1) | 1];
        packet(0xe0, &[if stamped.contains(&at) { &time } else { unstamped }, PICTURE, grey]);
    }
    if sound {
        packet(0xbd, &[unstamped, &[0x88, 1, 0, 0], &[0x7f, 0xfe, 0x80, 0x01]]);
    }
    stream.extend([0, 0, 1, 0xb9]);
    stream
}

/// A movie EffectCraft plays on its picture clock, which an item keeps when it is saved.
const KEPT: &str = "kept.mpg";
/// The same pictures, which EffectCraft plays on the reader's index.
const INDEXED: &str = "indexed.mpg";
/// A still.
const STILL: &str = "still.png";

/// Write the three media into `folder`.
fn write_media(folder: &Path) {
    std::fs::write(folder.join(KEPT), movie(&[0, 2], false)).unwrap();
    std::fs::write(folder.join(INDEXED), movie(&[0, 1, 2, 3], false)).unwrap();
    image::RgbImage::from_pixel(16, 16, image::Rgb([200, 30, 30])).save(folder.join(STILL)).unwrap();
}

/// What a probe answers: the footage and what was left out of it, or its refusal; nothing for a file the
/// importer leaves to the probe of its path.
type Probed = Option<Result<(Footage, Option<String>), String>>;

/// One probe of the file at a path.
type Probe = fn(&dyn Importer, &str) -> Probed;

/// The opened file at `path`, as the session's services hand one to a probe.
fn opened(path: &str) -> PictureInput {
    PictureInput::File(File::open(path).unwrap())
}

/// The bytes of the file at `path`, which only a host whose files are in memory hands a probe.
fn in_memory(path: &str) -> PictureInput {
    PictureInput::Bytes { data: std::fs::read(path).unwrap().into(), version: 1 }
}

fn alone(probed: Result<Footage, String>) -> Probed {
    Some(probed.map(|footage| (footage, None)))
}

/// Every probe EffectCraft asks its importer for, on each clock.
const PROBES: [(&str, Probe); 16] = [
    ("probe", |importer, path| alone(importer.probe(path))),
    ("probe_noting", |importer, path| Some(importer.probe_noting(path))),
    ("probe_with_origin, picture clock", |importer, path| alone(importer.probe_with_origin(path, true))),
    ("probe_with_origin, index", |importer, path| alone(importer.probe_with_origin(path, false))),
    ("probe_replacing, picture clock", |importer, path| alone(importer.probe_replacing(path, true, "/before"))),
    ("probe_replacing, index", |importer, path| alone(importer.probe_replacing(path, false, "/before"))),
    ("probe_reload, picture clock", |importer, path| Some(importer.probe_reload(path, true))),
    ("probe_reload, index", |importer, path| Some(importer.probe_reload(path, false))),
    ("probe_native_indexed_video", |importer, path| {
        importer.probe_native_indexed_video(path, File::open(path).unwrap()).map(|probed| probed.map(|footage| (footage, None)))
    }),
    ("probe_relink", |importer, path| alone(importer.probe_relink(path, opened(path)))),
    ("probe_relink_noting, picture clock", |importer, path| Some(importer.probe_relink_noting(path, opened(path), true))),
    ("probe_relink_noting, index", |importer, path| Some(importer.probe_relink_noting(path, opened(path), false))),
    ("probe_picture_clock", |importer, path| alone(importer.probe_picture_clock(path, opened(path)))),
    ("probe_relink, bytes", |importer, path| alone(importer.probe_relink(path, in_memory(path)))),
    ("probe_relink_noting, bytes", |importer, path| Some(importer.probe_relink_noting(path, in_memory(path), false))),
    ("probe_picture_clock, bytes", |importer, path| alone(importer.probe_picture_clock(path, in_memory(path)))),
];

/// The session's importer answers each probe of each kind of file as the importer of EffectCraft's own host
/// does, refusals and notes word for word: a movie that keeps its picture clock, one that cannot and one with
/// sound to leave out, a movie of every name EffectCraft reads from its opened file and of one it does not, a
/// still, a model with all it needs in its own file and one that names a file, and a file that is no medium.
#[test]
fn the_sessions_importer_answers_every_probe_as_effectcrafts_own_host_does() {
    let dir = tempfile::tempdir().unwrap();
    write_media(dir.path());
    let mut names = vec![KEPT.to_string(), INDEXED.to_string(), STILL.to_string()];
    for (name, stamped) in [("kept-dts.mpg", &[0, 2][..]), ("indexed-dts.mpg", &[0, 1, 2, 3])] {
        std::fs::write(dir.path().join(name), movie(stamped, true)).unwrap();
        names.push(name.to_string());
    }
    for extension in ["MPG", "mpeg", "ts", "m2ts", "mp4", "MOV", "webm", "dat"] {
        let name = format!("clip.{extension}");
        std::fs::copy(dir.path().join(KEPT), dir.path().join(&name)).unwrap();
        names.push(name);
    }
    let triangle = "v 0 0 0\nv 1 0 0\nv 0 1 0\nf 1 2 3\n";
    for (name, contents) in [("whole.obj", triangle.to_string()), ("needs.obj", format!("mtllib absent.mtl\n{triangle}")), ("notes.txt", "words".to_string())] {
        std::fs::write(dir.path().join(name), contents).unwrap();
        names.push(name.to_string());
    }
    let ours = session::build(Platform::current(), &folders(None), &HardwareChoice::default()).importer.unwrap();
    let hosts = hosts_importer();
    for name in &names {
        let path = dir.path().join(name).to_string_lossy().into_owned();
        for (asked, probe) in PROBES {
            assert_eq!(probe(&*ours, &path), probe(&*hosts, &path), "{asked} of {name}");
        }
    }
    // The media are what their names say, so the two importers agreed on more than refusals.
    let relinked = |name: &str| ours.probe_relink_noting(name, opened(&dir.path().join(name).to_string_lossy()), true).unwrap();
    assert_eq!([KEPT, INDEXED].map(|name| relinked(name).0.mpeg_picture_clock), [true, false]);
    let left_out = |name: &str| format!("{name}: its DTS sound can't be played, so it was left out");
    assert_eq!(["kept-dts.mpg", "indexed-dts.mpg"].map(|name| relinked(name).1), ["kept-dts.mpg", "indexed-dts.mpg"].map(|name| Some(left_out(name))));
}

/// The third picture of the composition the medium is in, as pixels.
fn frame(app: &mut EffectCraftApp) -> Vec<u8> {
    app.frame(json!({"comp": "Clip", "frame": 2}), PixelFormat::Rgba8Straight).expect("the frame renders").data
}

fn exec(app: &mut EffectCraftApp, command: &str, params: Value) -> Value {
    app.request("exec", json!({"command": command, "params": params})).unwrap_or_else(|error| panic!("{command}: {error}"))
}

/// One way an app points `item` at its file, now at `file` in a folder that moved with the project beside it.
type Way = fn(&mut EffectCraftApp, item: &Value, file: &Path);

/// The project's file, in the folder its media are in.
const PROJECT: &str = "clip.ecproj";

/// The ways an app has: a search of a folder, the file named, the file put in the item's place, and the project
/// opened from the folder it moved with.
const WAYS: [(&str, Way); 4] = [
    ("file.relinkFootage", |app, _, file| {
        let found = exec(app, "file.relinkFootage", json!({"folder": file.parent(), "wait": true}));
        assert_eq!(found.get("relinked"), Some(&json!(1)), "{found}");
    }),
    ("footage.relink", |app, item, file| {
        let found = exec(app, "footage.relink", json!({"item": item, "path": file}));
        assert_eq!(found, json!({"relinked": [item], "stillMissing": 0}));
    }),
    ("file.replaceFootage", |app, item, file| drop(exec(app, "file.replaceFootage", json!({"item": item, "path": file})))),
    ("opening the project where it now lies", |app, _, file| drop(app.request("open", json!({"path": file.with_file_name(PROJECT)})).expect("it opens"))),
];

/// The acceptance, as an app meets it: a project's folder moves with the media in it, and each way of
/// pointing the item at its file again brings back the frame it had, on the clock it was saved with.
#[test]
fn a_moved_medium_is_found_again_and_plays_as_it_did() {
    for name in [KEPT, INDEXED, STILL] {
        for (way, point) in WAYS {
            let scratch = Scratch::new(false, None);
            let mut app = scratch.app(Platform::current());
            // The spelling the disk gives the folder, which the engine names a file found in it by.
            let container = std::fs::canonicalize(&scratch.folders.container).unwrap();
            let (before, after) = (container.join("before"), container.join("after"));
            std::fs::create_dir(&before).unwrap();
            write_media(&before);
            exec(&mut app, "comp.new", json!({"name": "Clip", "width": 16, "height": 16, "duration": 0.16, "frameRate": 25}));
            let imported = exec(&mut app, "file.import", json!({"paths": [before.join(name)]}));
            let item = imported.pointer("/items/0").expect("the medium imports").clone();
            exec(&mut app, "layer.addItem", json!({"comp": "Clip", "item": item}));
            exec(&mut app, "file.saveAs", json!({"path": before.join(PROJECT)}));
            let shown = frame(&mut app);
            assert!(shown.chunks(4).all(|pixel| pixel[0] > 50 && pixel[3] == 255), "{name}: the medium is shown: {:?}", &shown[..4]);
            std::fs::rename(&before, &after).unwrap();

            let file: PathBuf = after.join(name);
            point(&mut app, &item, &file);
            assert_eq!(frame(&mut app), shown, "{name} by {way}: the frame it had");
            exec(&mut app, "file.saveAs", json!({"path": after.join(PROJECT)}));
            let saved: Value = serde_json::from_slice(&std::fs::read(after.join(PROJECT)).unwrap()).unwrap();
            let kind = saved.pointer(&format!("/items/{item}/kind")).expect("the item is saved");
            assert_eq!(kind.get("path"), Some(&json!(file)), "{name} by {way}");
            assert_eq!(kind.get("missing"), Some(&json!(false)), "{name} by {way}");
            assert_eq!(kind.get("mpeg_picture_clock"), (name == KEPT).then_some(&json!(true)), "{name} by {way}: the clock it was saved with");
        }
    }
}
