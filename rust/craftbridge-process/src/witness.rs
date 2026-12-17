//! How a test learns that the processes it watches have ended, from those processes alone: a named pipe
//! each of them holds open, whose reading reaches its end only once every one has gone. Nothing lists the
//! machine's processes, which can name one that has since ended and whose number is another's.

use crate::command::output_of;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender, channel};
use std::time::{Duration, Instant};

/// What the reader of a [`Witness`] hears: a byte a process wrote, the end of the pipe once its last writer
/// has gone, or why it could not read.
type Heard = Result<Option<u8>, String>;

/// A named pipe the processes a test watches open for writing and hold while they run: a script opens it by
/// its path (`exec 3>"$path"`), and everything it starts inherits it. A thread of its own reads it, and the
/// reading reaches its end only once every process that held it has ended, however it ended, so a test that
/// waits for [`Witness::ended`] learns that a group ended whole from its processes' own ends. A byte a
/// process writes on it is heard by [`Witness::said`], so a script says when it has started what it waits
/// on. The pipe is removed when the witness is dropped.
pub struct Witness {
    path: PathBuf,
    heard: Receiver<Heard>,
    ended: bool,
}

impl Witness {
    /// A witness at `path`, which must not exist yet, its reader waiting for the first process to open it.
    pub fn at(path: PathBuf) -> Result<Self, String> {
        let made = output_of(Command::new("mkfifo").arg(&path))?;
        if !made.status.success() {
            return Err(format!("could not make the named pipe {}: {}", path.display(), String::from_utf8_lossy(&made.stderr).trim()));
        }
        let (tell, heard) = channel();
        let reading = path.clone();
        std::thread::Builder::new()
            .spawn(move || read_to_its_end(&reading, &tell))
            .map_err(|error| format!("could not start the reader of {}: {error}", path.display()))?;
        Ok(Self { path, heard, ended: false })
    }

    /// Where the pipe is, for the processes to open.
    pub fn path(&self) -> &Path {
        &self.path
    }

    /// The next byte a process wrote, waiting up to `within`; none once every writer has gone, or when none
    /// came in time. A `within` past what the clock can count is an error.
    pub fn said(&mut self, within: Duration) -> Result<Option<u8>, String> {
        match self.next(self.deadline(within)?)? {
            Some(Some(byte)) => Ok(Some(byte)),
            _ => Ok(None),
        }
    }

    /// Whether every process that opened the pipe has ended within `within`, reading past whatever they
    /// still write. A pipe no process ever opened has not ended. A `within` past what the clock can count is
    /// an error.
    pub fn ended(&mut self, within: Duration) -> Result<bool, String> {
        let deadline = self.deadline(within)?;
        loop {
            match self.next(deadline)? {
                Some(Some(_)) => continue,
                Some(None) => return Ok(true),
                None => return Ok(false),
            }
        }
    }

    /// The instant `within` from now, or an error naming a wait longer than the clock can count.
    fn deadline(&self, within: Duration) -> Result<Instant, String> {
        crate::poll::deadline(within).ok_or_else(|| format!("cannot wait {within:?} for {}: the clock counts no instant that far ahead", self.path.display()))
    }

    /// What the reader heard next, waiting until `deadline`: a byte, the end, or nothing in time.
    fn next(&mut self, deadline: Instant) -> Result<Option<Option<u8>>, String> {
        if self.ended {
            return Ok(Some(None));
        }
        match self.heard.recv_timeout(deadline.saturating_duration_since(Instant::now())) {
            Ok(heard) => {
                let heard = heard?;
                self.ended = heard.is_none();
                Ok(Some(heard))
            }
            Err(RecvTimeoutError::Timeout) => Ok(None),
            Err(RecvTimeoutError::Disconnected) => Err(format!("the reader of {} has gone", self.path.display())),
        }
    }
}

/// Open the pipe at `path` for reading, which waits for its first writer, and tell each byte read, then its
/// end or why it could not be read.
fn read_to_its_end(path: &Path, tell: &Sender<Heard>) {
    let mut pipe = match std::fs::File::open(path) {
        Ok(pipe) => pipe,
        Err(error) => {
            let _ = tell.send(Err(format!("could not open {}: {error}", path.display())));
            return;
        }
    };
    let mut byte = [0; 1];
    loop {
        let heard = match pipe.read(&mut byte) {
            Ok(0) => Ok(None),
            Ok(_) => Ok(byte.first().copied()),
            Err(error) if error.kind() == std::io::ErrorKind::Interrupted => continue,
            Err(error) => Err(format!("could not read {}: {error}", path.display())),
        };
        let last = !matches!(heard, Ok(Some(_)));
        if tell.send(heard).is_err() || last {
            return;
        }
    }
}

impl Drop for Witness {
    /// A reader no process ever came to still waits to open the pipe: opening it for reading and writing at
    /// once, which waits for nothing, lets that open through, and closing it again ends the reading, so no
    /// thread is left waiting. Nothing here fails: a drop runs while a failure unwinds too.
    fn drop(&mut self) {
        drop(std::fs::OpenOptions::new().read(true).write(true).open(&self.path));
        let _ = std::fs::remove_file(&self.path);
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use std::process::Stdio;

    const WITHIN: Duration = Duration::from_secs(60);

    /// A witness in this crate's tests, at a path of its own in the system's temporary folder.
    pub(crate) fn witness() -> Witness {
        use std::sync::atomic::{AtomicUsize, Ordering};
        static NEXT: AtomicUsize = AtomicUsize::new(0);
        let name = format!("craftbridge-process-witness-{}-{}", std::process::id(), NEXT.fetch_add(1, Ordering::Relaxed));
        Witness::at(std::env::temp_dir().join(name)).unwrap()
    }

    /// What a process writes is heard byte by byte, and the reading ends only once the last process holding
    /// the pipe has gone: here a child the test holds, which inherited it, outlives the shell that opened it
    /// until the test ends it through its own handle.
    #[test]
    fn a_witness_hears_what_is_said_and_ends_with_its_last_writer() {
        let mut witness = witness();
        let mut child =
            Command::new("/bin/sh").args(["-c", "exec 3>\"$1\"; printf x >&3; read -r line", "sh"]).arg(witness.path()).stdin(Stdio::piped()).spawn().unwrap();
        assert_eq!(witness.said(WITHIN), Ok(Some(b'x')));
        assert_eq!(witness.ended(Duration::from_millis(200)), Ok(false), "the pipe ended while its writer still held it");
        child.kill().unwrap();
        child.wait().unwrap();
        assert_eq!(witness.ended(WITHIN), Ok(true), "the pipe never ended once its writer had gone");
        assert_eq!(witness.said(WITHIN), Ok(None), "an ended pipe says nothing more");
    }

    /// A wait too long for the clock to count is refused, naming the wait and the pipe, never a panic.
    #[test]
    fn a_wait_past_what_the_clock_counts_is_refused() {
        let mut witness = witness();
        let refused = format!("cannot wait {:?} for {}: the clock counts no instant that far ahead", Duration::MAX, witness.path().display());
        assert_eq!(witness.said(Duration::MAX), Err(refused.clone()));
        assert_eq!(witness.ended(Duration::MAX), Err(refused));
    }

    /// A pipe no process opened has not ended, and dropping its witness lets its reader go and removes it.
    #[test]
    fn a_pipe_no_process_opened_has_not_ended_and_goes_with_its_witness() {
        let mut witness = witness();
        let path = witness.path().to_path_buf();
        assert_eq!(witness.ended(Duration::from_millis(200)), Ok(false));
        drop(witness);
        assert!(!path.exists(), "the pipe stayed behind its witness");
    }
}
