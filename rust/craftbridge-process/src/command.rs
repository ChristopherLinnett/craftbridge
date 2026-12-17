use crate::group::Group;
use std::process::{Command, Output, Stdio};

/// Run `command` to its end and keep what it printed. A program that cannot be started is named in the
/// error, from the command itself, so a missing tool says which one it is wherever it is started.
pub fn output_of(command: &mut Command) -> Result<Output, String> {
    command.output().map_err(|error| format!("could not run {}: {error}", command.get_program().to_string_lossy()))
}

/// [`output_of`] for a program that must not stand on once the one that started it has ended: `command`
/// runs in a process group of its own, watched by a guard and a sweeper, so whatever ends this program
/// then ends the program's whole group, children and grandchildren included. The watchers end the group
/// only once this program has gone, and nothing waits for them, so the group can still write for a
/// moment after this program has ended.
pub fn guarded_output_of(command: &mut Command) -> Result<Output, String> {
    let program = command.get_program().to_string_lossy().into_owned();
    command.stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped());
    let mut group = Group::spawn(command).map_err(|error| format!("could not run {program}: {error}"))?;
    group.wait_with_output().map_err(|error| format!("could not run {program}: {error}"))
}
