//! File services that stand in the place of another: a confined session keeps one, which writes inside the
//! write roots alone (AD9), a replay notes through one the files its lines could not write, a fill's task
//! keeps one for its whole run (AD20), and a scratch session reads through one (AD22). Each differs from the
//! service it stands in for in how a file is written and in nothing else, so the passing on of every other
//! call is written once, here.
//!
//! EffectCraft's `Services` answers most of its methods with a body of its own, so a stand-in that leaves
//! one out compiles, and answers the trait's words in the session's place: a recovery file it cannot open, a
//! whole file read before it is weighed against its bound, a folder policy that permits every path. So every
//! method is written out here, and the crate's lint for a method left to its trait (`lib.rs`) names one
//! EffectCraft adds.

use std::fs::File;
use std::io;
use std::sync::Arc;

use effectcraft_engine::{PictureInput, Services};

/// The two ways a command writes a file, as one stand-in answers them; `own` is the service it stands in for.
pub(crate) trait Writes: Send + Sync {
    fn write_file(&self, own: &dyn Services, path: &str, data: &[u8]) -> io::Result<()>;
    fn store_file(&self, own: &dyn Services, path: &str, data: &[u8]) -> io::Result<()>;
}

/// The service `own` with its writes answered by `writes`, and every other call its own.
pub(crate) struct StandIn<W> {
    pub(crate) own: Arc<dyn Services>,
    pub(crate) writes: W,
}

impl<W: Writes> Services for StandIn<W> {
    fn read_file(&self, path: &str) -> io::Result<Vec<u8>> {
        self.own.read_file(path)
    }
    fn open_picture_file(&self, path: &str) -> io::Result<File> {
        self.own.open_picture_file(path)
    }
    fn picture_input(&self, path: &str) -> io::Result<PictureInput> {
        self.own.picture_input(path)
    }
    fn verify_picture_file(&self, path: &str, file: &File) -> io::Result<()> {
        self.own.verify_picture_file(path, file)
    }
    fn file_fingerprint(&self, path: &str) -> io::Result<[u8; 32]> {
        self.own.file_fingerprint(path)
    }
    fn read_pcraft(&self, path: &str) -> io::Result<Vec<u8>> {
        self.own.read_pcraft(path)
    }
    fn read_file_bounded(&self, path: &str, max: u64) -> io::Result<Vec<u8>> {
        self.own.read_file_bounded(path, max)
    }
    fn write_file(&self, path: &str, data: &[u8]) -> io::Result<()> {
        self.writes.write_file(&*self.own, path, data)
    }
    fn allows(&self, path: &str) -> bool {
        self.own.allows(path)
    }
    fn exists(&self, path: &str) -> bool {
        self.own.exists(path)
    }
    fn stamp(&self, path: &str) -> Option<(u64, u128)> {
        self.own.stamp(path)
    }
    fn store_file(&self, path: &str, data: &[u8]) -> io::Result<()> {
        self.writes.store_file(&*self.own, path, data)
    }
    fn list_dir(&self, dir: &str) -> Vec<String> {
        self.own.list_dir(dir)
    }
    fn list_dir_with_links(&self, dir: &str, counts: &dyn Fn(&str) -> bool) -> Vec<String> {
        self.own.list_dir_with_links(dir, counts)
    }
    fn is_dir(&self, path: &str) -> bool {
        self.own.is_dir(path)
    }
    fn full_path(&self, path: &str) -> Option<String> {
        self.own.full_path(path)
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use std::sync::Mutex;

    /// A file service that notes each call it is asked, with its arguments, and gives each an answer that is
    /// neither the disk's nor the trait's own, so a call answered anywhere else is told from one passed on.
    #[derive(Default)]
    struct Asked(Mutex<Vec<String>>);

    impl Asked {
        fn note<T>(&self, call: String, answer: T) -> T {
            self.0.lock().expect("the notes").push(call);
            answer
        }
    }

    // The lint names a method EffectCraft adds, which this must note before a test can ask it.
    #[deny(clippy::missing_trait_methods)]
    impl Services for Asked {
        fn read_file(&self, path: &str) -> io::Result<Vec<u8>> {
            self.note(format!("read_file {path}"), Ok(b"read".to_vec()))
        }
        fn open_picture_file(&self, path: &str) -> io::Result<File> {
            self.note(format!("open_picture_file {path}"), Err(io::Error::other("no such picture")))
        }
        fn picture_input(&self, path: &str) -> io::Result<PictureInput> {
            self.note(format!("picture_input {path}"), Ok(PictureInput::Bytes { data: Arc::from(&b"picture"[..]), version: 7 }))
        }
        fn verify_picture_file(&self, path: &str, file: &File) -> io::Result<()> {
            let length = file.metadata().map(|meta| meta.len());
            self.note(format!("verify_picture_file {path} {length:?}"), Ok(()))
        }
        fn file_fingerprint(&self, path: &str) -> io::Result<[u8; 32]> {
            self.note(format!("file_fingerprint {path}"), Ok([9; 32]))
        }
        fn read_pcraft(&self, path: &str) -> io::Result<Vec<u8>> {
            self.note(format!("read_pcraft {path}"), Ok(b"bundle".to_vec()))
        }
        fn read_file_bounded(&self, path: &str, max: u64) -> io::Result<Vec<u8>> {
            self.note(format!("read_file_bounded {path} {max}"), Ok(b"bounded".to_vec()))
        }
        fn write_file(&self, path: &str, data: &[u8]) -> io::Result<()> {
            self.note(format!("write_file {path} {data:?}"), Ok(()))
        }
        fn allows(&self, path: &str) -> bool {
            self.note(format!("allows {path}"), false)
        }
        fn exists(&self, path: &str) -> bool {
            self.note(format!("exists {path}"), true)
        }
        fn stamp(&self, path: &str) -> Option<(u64, u128)> {
            self.note(format!("stamp {path}"), Some((3, 4)))
        }
        fn store_file(&self, path: &str, data: &[u8]) -> io::Result<()> {
            self.note(format!("store_file {path} {data:?}"), Ok(()))
        }
        fn list_dir(&self, dir: &str) -> Vec<String> {
            self.note(format!("list_dir {dir}"), vec!["listed".into()])
        }
        fn list_dir_with_links(&self, dir: &str, counts: &dyn Fn(&str) -> bool) -> Vec<String> {
            self.note(format!("list_dir_with_links {dir} {} {}", counts("counted"), counts("other")), vec!["linked".into()])
        }
        fn is_dir(&self, path: &str) -> bool {
            self.note(format!("is_dir {path}"), true)
        }
        fn full_path(&self, path: &str) -> Option<String> {
            self.note(format!("full_path {path}"), Some("whole".into()))
        }
    }

    /// One call of the trait, with its answer in words, so the answers of every method are compared alike.
    type Call = fn(&dyn Services, &str) -> String;

    /// The calls that write, which a stand-in may answer its own way.
    const WRITES: [Call; 2] =
        [|services, path| format!("{:?}", services.write_file(path, b"written")), |services, path| format!("{:?}", services.store_file(path, b"stored"))];

    /// Every other call of the trait.
    const READS: [Call; 14] = [
        |services, path| format!("{:?}", services.read_file(path)),
        |services, path| format!("{:?}", services.open_picture_file(path)),
        |services, path| match services.picture_input(path) {
            Ok(PictureInput::Bytes { data, version }) => format!("bytes {data:?} of version {version}"),
            Ok(PictureInput::File(file)) => format!("{file:?}"),
            Err(error) => format!("{error:?}"),
        },
        |services, path| format!("{:?}", services.verify_picture_file(path, &tempfile::tempfile().expect("a file"))),
        |services, path| format!("{:?}", services.file_fingerprint(path)),
        |services, path| format!("{:?}", services.read_pcraft(path)),
        |services, path| format!("{:?}", services.read_file_bounded(path, 5)),
        |services, path| services.allows(path).to_string(),
        |services, path| services.exists(path).to_string(),
        |services, path| format!("{:?}", services.stamp(path)),
        |services, path| format!("{:?}", services.list_dir(path)),
        |services, path| format!("{:?}", services.list_dir_with_links(path, &|link| link == "counted")),
        |services, path| services.is_dir(path).to_string(),
        |services, path| format!("{:?}", services.full_path(path)),
    ];

    /// Ask `calls` of a service that notes them, straight and through the stand-in `writes` makes of it, about
    /// a file that is not there, and hold each to one note and one answer, the same both ways.
    fn hold_passed_on<W: Writes>(writes: W, calls: impl IntoIterator<Item = Call>) {
        let asked = Arc::new(Asked::default());
        let stand_in = StandIn { own: asked.clone(), writes };
        let noted = |services: &dyn Services, call: Call| {
            let answer = call(services, "/not/there");
            (answer, std::mem::take(&mut *asked.0.lock().expect("the notes")))
        };
        for call in calls {
            let (answer, notes) = noted(&*asked, call);
            assert_eq!(notes.len(), 1, "one call is one note: {notes:?}");
            assert_eq!(noted(&stand_in, call), (answer, notes), "a call the stand-in did not pass on as it came");
        }
    }

    /// Hold the stand-in `writes` makes to passing on every call but the two that write.
    pub(crate) fn passes_every_read_on(writes: impl Writes) {
        hold_passed_on(writes, READS);
    }

    /// Hold the stand-in `writes` makes to passing on every call, a write of a file it does not know included.
    pub(crate) fn passes_every_call_on(writes: impl Writes) {
        hold_passed_on(writes, READS.into_iter().chain(WRITES));
    }
}
