use crate::group::Group;
use std::process::{Command, Output, Stdio};

/// Run `command` to its end and keep what it printed. A program that cannot be started is named in the
/// error, from the command itself, so a missing tool says which one it is wherever it is started.
pub fn output_of(command: &mut Command) -> Result<Output, String> {
    command.output().map_err(|error| format!("could not run {}: {error}", command.get_program().to_string_lossy()))
}

/// [`output_of`] for a process that must not outlive the program that started it: `command` runs in a
/// [`Group`] of its own, led by its guard, with its input closed and its output kept, as
/// [`Command::output`] runs it. Should this program end while the process runs, however it ends, the guard
/// kills the whole group once this program has gone, and nothing else signals it after that ([`Group`] says
/// what that kill can miss). Nothing waits for that kill, so the group can run on for that moment after this
/// program has ended. A process that ends by itself takes only its guard with it: anything it started that
/// still runs then is no longer watched and runs on until it ends by itself. A failure to collect the output
/// stops the group ([`Group::stop`]) before the error is returned.
pub fn guarded_output_of(command: &mut Command) -> Result<Output, String> {
    guarded_output_reading(command, Stdio::null())
}

/// [`guarded_output_of`], with `input` as the process's standard input in place of none. A process handed
/// an open file this way holds it for as long as it runs, so a lock the system keeps on that open file,
/// taken before, stays held until the process ends too, whatever ends the program that started it.
pub fn guarded_output_reading(command: &mut Command, input: Stdio) -> Result<Output, String> {
    let program = command.get_program().to_string_lossy().into_owned();
    let failed = |error: std::io::Error| format!("could not run {program}: {error}");
    let mut group = Group::spawn(command.stdin(input).stdout(Stdio::piped()).stderr(Stdio::piped())).map_err(failed)?;
    group.wait_with_output().map_err(failed)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A guarded run answers as [`Command::output`] does: the status, and each stream whole and apart; a
    /// program that cannot start is named, as [`output_of`] names it.
    #[test]
    fn a_guarded_run_keeps_its_status_and_each_stream_and_names_a_program_that_cannot_start() {
        let output = guarded_output_of(Command::new("sh").args(["-c", "printf out; printf err >&2; exit 3"])).unwrap();
        assert_eq!((output.status.code(), output.stdout.as_slice(), output.stderr.as_slice()), (Some(3), &b"out"[..], &b"err"[..]));
        let missing = guarded_output_of(&mut Command::new("/nonexistent/program")).unwrap_err();
        assert!(missing.starts_with("could not run /nonexistent/program: "), "{missing}");
    }

    /// A guarded run handed an input reads it as its standard input, and one handed none reads nothing.
    #[test]
    fn a_guarded_run_reads_the_input_it_is_handed() {
        let (reader, mut writer) = std::io::pipe().unwrap();
        std::io::Write::write_all(&mut writer, b"handed").unwrap();
        drop(writer);
        let read = guarded_output_reading(Command::new("sh").args(["-c", "cat"]), Stdio::from(reader)).unwrap();
        assert_eq!((read.status.code(), read.stdout.as_slice()), (Some(0), &b"handed"[..]));
        let none = guarded_output_of(Command::new("sh").args(["-c", "cat"])).unwrap();
        assert_eq!((none.status.code(), none.stdout.as_slice()), (Some(0), &b""[..]));
    }
}
