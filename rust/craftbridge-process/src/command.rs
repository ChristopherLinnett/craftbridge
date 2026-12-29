use crate::group::Group;
use std::ffi::OsStr;
use std::process::{Command, Output, Stdio};

/// Perl's program that becomes the one it is given, with Ctrl-C and a hang-up at their defaults.
const AT_THEIR_DEFAULTS: &str = "$SIG{$_} = 'DEFAULT' for qw(INT HUP); exec { $ARGV[0] } @ARGV or die \"$ARGV[0]: $!\\n\"";

/// A command that runs `program` as a terminal starts a job: with Ctrl-C and a hang-up at their defaults, whatever
/// this program was started with. A shell starts a background job ignoring Ctrl-C, `nohup` starts one ignoring a
/// hang-up, and all that such a job starts ignores the same, so a test run started so would send either to a process
/// that rightly runs on. std leaves both as they are, a shell cannot take back a signal it was started ignoring, and
/// a call of the system's own needs `unsafe`, so Perl sets them and then becomes `program`, under the id it was
/// started with. The command starts Perl, so a `program` that cannot be started is Perl's failure, which names it.
pub fn as_from_a_terminal(program: impl AsRef<OsStr>) -> Command {
    let mut command = Command::new("perl");
    command.args(["-e", AT_THEIR_DEFAULTS]).arg(program);
    command
}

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
    let program = command.get_program().to_string_lossy().into_owned();
    let failed = |error: std::io::Error| format!("could not run {program}: {error}");
    let mut group = Group::spawn(command.stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped())).map_err(failed)?;
    group.wait_with_output().map_err(failed)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::group::SCRIPT_SHELL;
    use std::os::unix::process::ExitStatusExt;

    /// A guarded run answers as [`Command::output`] does: the status, and each stream whole and apart; a
    /// program that cannot start is named, as [`output_of`] names it.
    #[test]
    fn a_guarded_run_keeps_its_status_and_each_stream_and_names_a_program_that_cannot_start() {
        let output = guarded_output_of(Command::new("sh").args(["-c", "printf out; printf err >&2; exit 3"])).unwrap();
        assert_eq!((output.status.code(), output.stdout.as_slice(), output.stderr.as_slice()), (Some(3), &b"out"[..], &b"err"[..]));
        let missing = guarded_output_of(&mut Command::new("/nonexistent/program")).unwrap_err();
        assert!(missing.starts_with("could not run /nonexistent/program: "), "{missing}");
    }

    /// Started by a shell that ignores Ctrl-C and a hang-up, a program ignores both, and one started as from a
    /// terminal ends by each; a program that cannot start is named.
    #[test]
    fn a_program_started_as_from_a_terminal_ends_by_what_its_starter_ignores() {
        let ended = |command: &Command| {
            let mut ignoring = Command::new(SCRIPT_SHELL);
            ignoring.args(["-c", "trap '' INT HUP; exec \"$@\"", SCRIPT_SHELL]).arg(command.get_program()).args(command.get_args());
            output_of(&mut ignoring).unwrap().status
        };
        for (signal, number) in [("INT", 2), ("HUP", 1)] {
            let script = format!("kill -s {signal} $$");
            assert_eq!(ended(Command::new(SCRIPT_SHELL).args(["-c", &script])).code(), Some(0), "{signal}: its starter's to ignore");
            assert_eq!(ended(as_from_a_terminal(SCRIPT_SHELL).args(["-c", &script])).signal(), Some(number), "{signal}: at its default");
        }
        let missing = output_of(&mut as_from_a_terminal("/nonexistent/program")).unwrap();
        assert!(!missing.status.success() && String::from_utf8_lossy(&missing.stderr).contains("/nonexistent/program: "), "{missing:?}");
    }
}
