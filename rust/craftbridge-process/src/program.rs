use crate::group::SCRIPT_SHELL;
use std::io::Write;
use std::path::Path;
use std::process::{Command, Stdio};

/// Write `text` to `path` as a program that can be run at once, over whatever file stands there: a stand-in a
/// test makes and then starts. A shell of its own writes the file, never this process. Any child another
/// thread is starting at that moment would hold a file this process has open to write, until that child runs
/// its own program, and Linux refuses to run a file anything holds open to write ("Text file busy").
pub fn write_program(path: &Path, text: impl AsRef<[u8]>) -> Result<(), String> {
    let failed = |why: String| format!("could not write the program {}: {why}", path.display());
    let mut shell = Command::new(SCRIPT_SHELL)
        // `--`, since a path may begin with a dash, which `chmod` would read as options.
        .args(["-c", "cat >\"$1\" && chmod -- 755 \"$1\"", SCRIPT_SHELL])
        .arg(path)
        .stdin(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|error| failed(error.to_string()))?;
    // The write fails where the shell has ended without reading, and what it said then tells why.
    let written = shell.stdin.take().map_or(Ok(()), |mut input| input.write_all(text.as_ref()));
    let ended = shell.wait_with_output().map_err(|error| failed(error.to_string()))?;
    if !ended.status.success() {
        return Err(failed(String::from_utf8_lossy(&ended.stderr).trim_end().to_string()));
    }
    written.map_err(|error| failed(error.to_string()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::output_of;
    use std::path::PathBuf;

    /// How many threads write and run programs at once, and how many each does: enough that a write by this
    /// process itself meets another thread's child on Linux in every run of the test.
    const AT_ONCE: (usize, usize) = (8, 100);

    fn folder(tag: &str) -> PathBuf {
        let folder = std::env::temp_dir().join(format!("craftbridge-process-{tag}-{}", std::process::id()));
        std::fs::create_dir_all(&folder).unwrap();
        folder
    }

    /// A program runs the moment it is written, however many children other threads are starting, and one
    /// written over another is the one that runs. Its text is far longer than a pipe holds at once.
    #[test]
    fn a_program_runs_as_soon_as_it_is_written_while_other_threads_start_children() {
        let folder = folder("write-program");
        let (threads, times) = AT_ONCE;
        std::thread::scope(|scope| {
            for thread in 0..threads {
                let path = folder.join(format!("program-{thread}"));
                scope.spawn(move || {
                    for time in 0..times {
                        write_program(&path, format!("#!/bin/sh\nprintf {time}\nexit 0\n{}", "# padding\n".repeat(20_000))).unwrap();
                        let ran = output_of(&mut Command::new(&path)).unwrap();
                        assert_eq!((ran.status.code(), ran.stdout), (Some(0), time.to_string().into_bytes()));
                    }
                });
            }
        });
        std::fs::remove_dir_all(&folder).unwrap();
    }

    /// A program that cannot be written is named with what the shell said, whatever its length.
    #[test]
    fn a_program_that_cannot_be_written_is_named() {
        let folder = folder("no-program");
        for text in ["", "#!/bin/sh\n", &"# padding\n".repeat(20_000)] {
            let refused = write_program(&folder, text).unwrap_err();
            assert!(refused.starts_with(&format!("could not write the program {}: ", folder.display())) && refused.contains("directory"), "{refused}");
        }
        std::fs::remove_dir_all(&folder).unwrap();
    }
}
