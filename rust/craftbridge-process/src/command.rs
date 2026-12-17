use crate::group::Group;
use std::process::{Command, Output, Stdio};

/// Run `command` to its end and keep what it printed. A program that cannot be started is named in the
/// error, from the command itself, so a missing tool says which one it is wherever it is started.
pub fn output_of(command: &mut Command) -> Result<Output, String> {
    command.output().map_err(|error| format!("could not run {}: {error}", command.get_program().to_string_lossy()))
}

/// [`output_of`] for a process that must not outlive the program that started it: `command` runs in a
/// [`Group`] of its own, led by its guard alone, with its input closed and its output kept, as
/// [`Command::output`] runs it. Should this program end while the process runs, however it ends, the guard
/// kills the whole group, from inside it, once this program has gone, and nothing else signals the group
/// after that, so no signal can reach a group that has since taken its id. Nothing waits for that kill, so
/// the group can run on for that moment after this program has ended, and on macOS a process that forks at
/// the instant of the kill can leave a child it misses, which runs on until it ends by itself. A process
/// that ends by itself takes only its guard with it: anything it started that still runs then is no longer
/// watched and runs on until it ends by itself. A failure to collect the output stops the whole group before
/// the error is returned.
pub fn guarded_output_of(command: &mut Command) -> Result<Output, String> {
    let program = command.get_program().to_string_lossy().into_owned();
    let failed = |error: std::io::Error| format!("could not run {program}: {error}");
    let mut group = Group::spawn_unswept(command.stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped())).map_err(failed)?;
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
}
