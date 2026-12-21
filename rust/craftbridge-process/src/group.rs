use crate::command::output_of;
use crate::poll::POLL;
use std::io::Read;
use std::os::fd::OwnedFd;
use std::os::unix::net::UnixStream;
use std::os::unix::process::CommandExt;
use std::process::{Child, Command, ExitStatus, Output, Stdio};
use std::time::{Duration, Instant};

/// Longest a group is given to end once it has been killed: a kill ends a process at once, so a group
/// still alive after this holds a process no kill reaches, which the error then names.
const STOP_BOUND: Duration = Duration::from_secs(30);

/// Longest a guard is given to say it is ready: a shell running two builtins says so at once, so one silent
/// this long is held up for good, and its group is not started.
const READY_BOUND: Duration = Duration::from_secs(30);

/// The guard, by the name its errors give it.
const GUARD_NAME: &str = "guard";

/// What a group's guard runs. It reads its end of a socket whose other end only the program that started
/// the group holds, and which that program never writes, so `read` returns only once the kernel closes the
/// program's end as the program ends, however it ends; then it kills its own process group, which it leads.
/// It names that group as its own, `0`, from inside it and while it still runs, so the kill reaches this
/// group and no other, however long the program has been gone; [`Group`] says what that one kill can miss.
/// The guard ignores the signals a softer stop sends ([`Group::signal`]): the program may ask its group to
/// end its own way, and the guard, which leads the group and so hears that request too, stays to kill what
/// is left should the program itself go first. Once it ignores them it says so, one byte back on the
/// socket, and the group's process starts only then, so no signal the program sends its group can reach
/// the guard before its trap holds.
const GUARD: &str = "trap '' INT TERM HUP; printf r >&0; read -r held; kill -s KILL 0";

/// Whether one kill of a group reaches every process of it, a child one of them forks as the kill is sent
/// among them. On Linux it does: a fork the kill meets either fails on it or hands it to the child it makes
/// (`copy_process` in the kernel's `kernel/fork.c`), so a killed group starts no process the kill missed. On
/// macOS it does not: a process that forks as the kill is sent has a child the kill misses, which only a
/// later kill reaches.
const ONE_KILL_ENDS_A_GROUP: bool = cfg!(target_os = "linux");

/// Send `signal` to every process of the group `group`, whose leader this program holds unreaped, and
/// answer how the shell's `kill` ended and what it said. The unreaped leader keeps the group's number its
/// own, since the system gives no process or group a number a process still holds, so the signal reaches
/// this group and no other. The shell's own `kill` sends it, as the guard's does, because a standalone
/// `kill` reads a small negative number as a signal on Linux.
fn send(group: u32, signal: &str) -> Result<Output, String> {
    output_of(Command::new(SCRIPT_SHELL).args(["-c", "kill -s \"$1\" -- \"-$2\"", SCRIPT_SHELL, signal, &group.to_string()]))
}

/// Kill the group `group` until no kill can reach a process of it that still runs, as [`Group`] says each
/// platform tells, then reap `members`, the processes of it this program started, its leader last: it is
/// held unreaped until then, so every kill reaches this group alone, and once it is reaped nothing signals
/// the group, whose number may then be another's.
fn end(group: u32, members: &mut [&mut Child]) -> Result<(), String> {
    let deadline = Instant::now() + STOP_BOUND;
    let mut killing = true;
    loop {
        if killing {
            killing = send(group, "KILL")?.status.success() && !ONE_KILL_ENDS_A_GROUP;
        }
        if !killing && reaped(group, members)? {
            return Ok(());
        }
        if Instant::now() > deadline {
            return Err(format!("process group {group} was not gone {} s after it was killed", STOP_BOUND.as_secs()));
        }
        std::thread::sleep(POLL);
    }
}

/// Reap each of `members` in turn, and stop at the first that has not ended, so every one after it,
/// the leader among them, stays unreaped.
fn reaped(group: u32, members: &mut [&mut Child]) -> Result<bool, String> {
    for member in members.iter_mut() {
        let id = member.id();
        if member.try_wait().map_err(|error| format!("cannot wait for process {id} of group {group}: {error}"))?.is_none() {
            return Ok(false);
        }
    }
    Ok(true)
}

/// A process started in a process group of its own, which its guard leads and watches: everything the
/// process starts joins the group, and [`Group::stop`] kills the group, as far as [`Killed`] says.
///
/// The guard ends the group too should the program that started it end first, however that ends (a Ctrl-C,
/// which a terminal sends to its own group and so no longer to this one, or a kill no handler sees), since
/// the kernel then closes this program's end of the socket the guard reads. Its one kill, sent from inside
/// the group, is then the last signal the group is sent, so no signal can reach a group that has since
/// taken its number. On macOS that kill can miss a child a process of the group forks at its instant, which
/// runs on until it ends by itself; on Linux a fork lets no child past it. Nothing sends a second kill: the
/// guard's kill ends the guard too, as a kill of a group reaches every process of it, and once the program
/// has gone no process outside the group holds one of it unreaped, which is what would keep the number this
/// group's for a later kill.
///
/// This program signals the group only while it holds the guard unreaped, which keeps the group's number
/// its own, and never once it has reaped it; and it lists none of the machine's processes, so all it knows
/// of the group's processes is what a kill answers. On macOS a kill is refused once no process of the group
/// that this program may signal is left alive, the unreaped guard keeping the group in being, so
/// [`Group::stop`] kills it again until a kill is refused, each kill reaching the child of a fork the one
/// before missed. On Linux one kill reaches every process of the group, a child forked as it is sent among
/// them, and each ends without running again, so the stop sends one: Linux takes a kill for a process that
/// has exited until it is reaped, and would never refuse one while the guard is held. Either way the stop
/// then reaps the process and the guard. A process of the group this program may not signal, one running
/// as another user, takes no kill on either platform and is left running, and neither platform's answer
/// tells it from one that has exited: macOS refuses a kill that finds only such processes as it refuses one
/// that finds none, and Linux takes the kill for the rest. So a stop answers [`Killed`], and no more.
pub struct Group {
    process: Child,
    guard: Child,
    /// This program's end of the guard's socket, held and never written: its closing is what wakes the
    /// guard, and it reads the guard's word that it is ready ([`ready`]), then the guard's end closing, as it
    /// exits, as the stream's end.
    held: UnixStream,
    /// What the group's one stop answered, which a later stop answers again: the group is signalled no more
    /// once it has been stopped.
    stopped: Option<Result<Killed, String>>,
}

/// What [`Group::stop`] has made sure of, in the words its callers report: every process of the group that
/// this program may signal has been killed, and the group's process and guard have been reaped. It says no
/// more, because a process of the group running as another user takes no kill, and no answer the system
/// gives tells it from one that has exited ([`Group`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Killed;

impl std::fmt::Display for Killed {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str("every process of its group that this program may signal has been killed")
    }
}

impl Group {
    /// Start `command` in a new process group led by its guard, once the guard ignores a softer stop.
    pub fn spawn(command: &mut Command) -> std::io::Result<Self> {
        let (held, reads) = UnixStream::pair()?;
        let (process, guard) = guarded(SCRIPT_SHELL, &held, reads, command)?;
        Ok(Self { process, guard, held, stopped: None })
    }

    /// The group's id, which is its guard's process id: the guard leads it.
    pub fn id(&self) -> u32 {
        self.guard.id()
    }

    /// Send `signal` to every process of the group, as a terminal sends Ctrl-C to its job; the guard ignores
    /// a softer stop ([`GUARD`]). A group with no process left that this program may signal, every one
    /// exited or running as another user, which [`Group`] says nothing here tells apart, has no one left to
    /// reach, and that is no failure: macOS refuses a signal to it, which a signal `0`, refused too, tells
    /// apart from a signal the shell's `kill` does not know, by whether the group holds a process that takes
    /// a signal. A group once stopped is sent nothing: its guard may have been reaped, and its number be
    /// another's.
    pub fn signal(&self, signal: &str) -> Result<(), String> {
        if self.stopped.is_some() {
            return Ok(());
        }
        let group = self.id();
        let sent = send(group, signal)?;
        if sent.status.success() || !send(group, "0")?.status.success() {
            return Ok(());
        }
        Err(format!("could not send {signal} to the process group {group}: {}", String::from_utf8_lossy(&sent.stderr).trim()))
    }

    /// Wait for the process, started with its output piped, to end, and keep what it printed, as
    /// [`Child::wait_with_output`] does: its error output is read on a thread of its own while this reads
    /// the rest, so a process that fills one pipe while the other is read never stalls. A failure, a thread
    /// the system will not start or a read that fails, stops the group ([`Group::stop`]) before it is
    /// returned: the process may have ended by then, which the drop would take for an end of its own, and so
    /// leave what the process started running.
    pub(crate) fn wait_with_output(&mut self) -> std::io::Result<Output> {
        self.wait_with_output_reading_on(std::thread::Builder::new())
    }

    /// [`Group::wait_with_output`], reading the error output on a thread `reader` starts.
    fn wait_with_output_reading_on(&mut self, reader: std::thread::Builder) -> std::io::Result<Output> {
        self.output_read_on(reader).map_err(|error| match self.stop() {
            Ok(Killed) => error,
            Err(stopping) => std::io::Error::other(format!("{error}; stopping its process group then failed too: {stopping}")),
        })
    }

    /// What the process printed and its status, its error output read on a thread `reader` starts.
    fn output_read_on(&mut self, reader: std::thread::Builder) -> std::io::Result<Output> {
        let stderr = self.process.stderr.take();
        let reading = reader.spawn(move || read_all(stderr))?;
        let stdout = read_all(self.process.stdout.take())?;
        let stderr = reading.join().map_err(|_| std::io::Error::other("the reader of the process's error output panicked"))??;
        Ok(Output { status: self.process.wait()?, stdout, stderr })
    }

    /// The process's exit status once it has ended, as [`Child::try_wait`] gives it. A guard that has gone
    /// while the process still runs is an error: something ended it, and the group is no longer watched as
    /// it must be should the program that started it end first. The guard is not reaped here, so the group
    /// is still this program's to signal, and [`Group::stop`] ends it.
    pub fn try_wait(&mut self) -> std::io::Result<Option<ExitStatus>> {
        if let Some(status) = self.process.try_wait()? {
            return Ok(Some(status));
        }
        if has_gone(&self.held)? {
            return Err(std::io::Error::other(format!("the process group's {GUARD_NAME} has gone while its process still runs")));
        }
        Ok(None)
    }

    /// Kill every process of the group this program may signal, and answer [`Killed`] once no kill can
    /// reach one that still runs and the process and the guard have been reaped, as the type's doc says
    /// each platform tells. A group already stopped is not signalled again, since its number may since be
    /// another's, and the first stop's answer stands.
    pub fn stop(&mut self) -> Result<Killed, String> {
        if let Some(stopped) = &self.stopped {
            return stopped.clone();
        }
        let group = self.id();
        let stopped = end(group, &mut [&mut self.process, &mut self.guard]).map(|()| Killed);
        self.stopped = Some(stopped.clone());
        stopped
    }
}

/// Has the guard reading the other end of `held` exited? Its end of the socket closes as it exits, which
/// `held` reads as the stream's end. Nothing is reaped here: the guard leads the group, and until it is
/// reaped its id, which is the group's, can be no other process's or group's, so every signal this program
/// sends the group reaches it and no other.
fn has_gone(held: &UnixStream) -> std::io::Result<bool> {
    let mut held = held;
    match held.read(&mut [0; 1]) {
        Ok(0) => Ok(true),
        // The guard writes nothing after the byte its start waited for, and a read the system broke off, or
        // one with nothing to read yet, is a guard still waiting.
        Ok(_) => Ok(false),
        Err(error) if matches!(error.kind(), std::io::ErrorKind::WouldBlock | std::io::ErrorKind::Interrupted) => Ok(false),
        Err(error) => Err(error),
    }
}

/// Everything `pipe` holds until its writers close it; nothing for no pipe.
fn read_all(pipe: Option<impl Read>) -> std::io::Result<Vec<u8>> {
    let mut bytes = Vec::new();
    if let Some(mut pipe) = pipe {
        pipe.read_to_end(&mut bytes)?;
    }
    Ok(bytes)
}

/// The shell the crate's scripts run in: a group's guard, and the signals [`send`] sends.
const SCRIPT_SHELL: &str = "/bin/sh";

/// Wait, up to [`READY_BOUND`], for the guard at the other end of `held` to say it ignores a softer stop
/// ([`GUARD`]), then leave `held` never to wait again, since from then on it is read only to learn whether
/// the guard has gone ([`has_gone`]). A guard that ends first, or says nothing in time, is an error.
fn ready(held: &UnixStream) -> std::io::Result<()> {
    held.set_read_timeout(Some(READY_BOUND))?;
    let mut held = held;
    held.read_exact(&mut [0; 1]).map_err(|error| std::io::Error::other(format!("its process group's {GUARD_NAME} never said it was ready: {error}")))?;
    held.set_nonblocking(true)
}

/// Kill `guard` by its own id, which no other process can carry while it is unreaped, and reap it; std's
/// `Child` sends nothing to one it has already reaped. Nothing here fails or panics: it runs while a
/// failure unwinds, and on a guard that has already gone.
fn stop_guard(guard: &mut Child) {
    let _ = guard.kill();
    let _ = guard.wait();
}

/// Start a group's guard, in `shell` and reading `reads`, leading a group of its own; then, once it has said
/// on `held` that it is ready, `command` in the guard's group. A shell of its own lets a test make the
/// guard's start fail or slow it. The guard starts first and is ready first, so a guard that cannot start,
/// or ends before it is ready, fails the process before it runs, the process never runs unwatched, and no
/// signal sent to the group once this has returned meets a guard that does not yet ignore it. std's
/// sockets are closed on exec, so neither the process nor anything it starts holds this program's end, which
/// would keep the guard waiting after the program had gone. On macOS std can only mark a socket
/// close-on-exec just after making it, so a process another thread of this program starts in that instant
/// holds a copy, and the guard then waits for that process to end as well: a program whose guards must
/// answer for it alone makes its groups while none of its other threads starts a process.
fn guarded(shell: &str, held: &UnixStream, reads: UnixStream, command: &mut Command) -> std::io::Result<(Child, Child)> {
    let mut guard = Command::new(shell)
        .args(["-c", GUARD])
        .process_group(0)
        .stdin(OwnedFd::from(reads))
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|error| std::io::Error::other(format!("could not start its process group's {GUARD_NAME}, {shell}: {error}")))?;
    let started = ready(held).and_then(|()| i32::try_from(guard.id()).map_err(std::io::Error::other));
    match started.and_then(|group| command.process_group(group).spawn()) {
        Ok(process) => Ok((process, guard)),
        Err(error) => {
            stop_guard(&mut guard);
            Err(error)
        }
    }
}

impl Drop for Group {
    /// A process still running when its group is dropped is one its program gave up on, through an error
    /// or a panic, so the group is stopped. One that ended on its own leaves its group as a process that
    /// ends leaves it, and only its guard goes. Nothing here panics: a drop runs while a failure unwinds too.
    fn drop(&mut self) {
        if !matches!(self.process.try_wait(), Ok(Some(_))) {
            let _ = self.stop();
        }
        stop_guard(&mut self.guard);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::poll_until;
    use crate::witness::Witness;
    use crate::witness::tests::witness;
    use std::io::Write;
    use std::os::unix::process::ExitStatusExt;

    /// Long enough that nothing in a test outlives it by chance, short enough that a leak ends by itself.
    const OUTLASTING: &str = "120";
    const STUCK_AFTER: Duration = Duration::from_secs(60);

    /// `sh` running `body` once it has opened `witness` as its descriptor 3, which everything it starts
    /// inherits: the witness hears what the script says there, and ends once every process of it has gone.
    fn watched(body: &str, witness: &Witness) -> Command {
        let mut command = Command::new("sh");
        command.args(["-c", &format!("exec 3>\"$1\"; {body}"), "sh"]).arg(witness.path());
        command
    }

    /// `script` started in a group and watched, once it has said `x`, which it says when it has started
    /// every process it runs.
    fn started(script: &str) -> (Group, Witness) {
        let mut witness = witness();
        let group = Group::spawn(&mut watched(script, &witness)).unwrap();
        assert_eq!(witness.said(STUCK_AFTER), Ok(Some(b'x')), "{script}: never said it had started");
        (group, witness)
    }

    /// Scripts that outlast every test: a shell waiting on a child of its own; one whose child starts a
    /// child; and one whose child and grandchild ignore every signal a terminal or a softer stop sends.
    fn outlasting_scripts() -> [String; 3] {
        [
            format!("sleep {OUTLASTING} & printf x >&3; wait"),
            format!("sh -c 'sleep {OUTLASTING} & printf x >&3; wait' & wait"),
            format!("sh -c 'trap \"\" TERM INT HUP; sleep {OUTLASTING} & printf x >&3; wait' & wait"),
        ]
    }

    /// A script that forks child after child, each of which would outlast the test, and kills each through
    /// its own `$!` and reaps it before the next, so a kill of its group lands inside a fork some of the time.
    fn forking_script() -> String {
        format!("sleep {OUTLASTING} & printf x >&3; while :; do sleep {OUTLASTING} & p=$!; kill -s KILL $p; wait $p; done")
    }

    /// How many times a forking group is ended: a kill lands inside a fork only some of the time.
    const FORKING_ENDS: usize = 50;

    /// The numbers of the signals `KILL` and `TERM`, the same on every Unix, by which a process a signal
    /// ended says which.
    const KILL: i32 = 9;
    const TERM: i32 = 15;

    /// Let go of this program's end of the guard's socket, as the kernel does when the program ends, and
    /// answer whether the guard then ended the group whole. Whatever it left is stopped after: the guard,
    /// unreaped here, keeps the group this program's to signal.
    fn ended_by_its_guard(script: &str) -> bool {
        let (mut group, mut witness) = started(script);
        group.held.shutdown(std::net::Shutdown::Write).unwrap();
        let ended = witness.ended(STUCK_AFTER).unwrap();
        group.stop().unwrap();
        ended
    }

    /// The fact a stop stands on, as each platform answers it: a group whose leader has exited, held
    /// unreaped, takes a kill while another process of it runs, and once that one has gone too macOS refuses
    /// the kill, while Linux, which signals a process that has exited until it is reaped, takes it still.
    /// The leader's child waits for a word on the leader's input, so it ends when the test says so.
    #[test]
    fn a_group_left_with_its_exited_leader_alone_refuses_a_kill_on_macos_and_takes_it_on_linux() {
        let mut witness = witness();
        let mut leader = watched("exec 4<&0; { read -r word <&4; } & printf x >&3; exit 0", &witness).stdin(Stdio::piped()).process_group(0).spawn().unwrap();
        let mut word = leader.stdin.take().unwrap();
        let group = leader.id();
        assert_eq!(witness.said(STUCK_AFTER), Ok(Some(b'x')), "the leader never started its child");
        assert!(send(group, "0").unwrap().status.success(), "a group whose child still runs refused a signal");
        word.write_all(b"go\n").unwrap();
        assert_eq!(witness.ended(STUCK_AFTER), Ok(true), "the leader and its child never both ended");
        if ONE_KILL_ENDS_A_GROUP {
            assert!(send(group, "KILL").unwrap().status.success(), "Linux refused a kill to a group of its exited, unreaped leader");
        } else {
            assert!(poll_until(STUCK_AFTER, || !send(group, "KILL").unwrap().status.success()), "macOS took kills of a group of its exited leader alone");
        }
        assert!(leader.wait().unwrap().success(), "the leader ended on its own");
    }

    /// A guarded group is stopped whole, its guard with it, and the process and the guard are reaped.
    #[test]
    fn a_guarded_group_is_stopped_whole() {
        for script in outlasting_scripts() {
            let (mut group, mut witness) = started(&script);
            let killed = group.stop().map(|killed| killed.to_string());
            assert_eq!(killed.as_deref(), Ok("every process of its group that this program may signal has been killed"), "{script}");
            assert_eq!(witness.ended(STUCK_AFTER), Ok(true), "a process of the group outlived its stop: {script}");
            assert_eq!(group.try_wait().unwrap().map(|status| status.success()), Some(false), "the process was reaped: {script}");
            assert!(group.guard.try_wait().unwrap().is_some(), "and so was its guard: {script}");
        }
    }

    /// A group stopped while its process forks is stopped whole all the same: on macOS a kill sent while a
    /// process forks misses the child that fork makes, which the stop's next kill reaches.
    #[test]
    fn a_group_stopped_while_its_process_forks_is_stopped_whole() {
        for stop in 1..=FORKING_ENDS {
            let (mut group, mut witness) = started(&forking_script());
            group.stop().unwrap();
            assert_eq!(witness.ended(STUCK_AFTER), Ok(true), "stop {stop}: a child the group forked as it was killed ran on");
        }
    }

    /// A group whose program ends without stopping it, as one does when it is interrupted or killed, is
    /// ended by its guard: the kernel closes the program's end of the socket the guard reads, as letting go
    /// of it here does.
    #[test]
    fn a_group_whose_program_ends_is_ended_by_its_guard() {
        for script in outlasting_scripts() {
            assert!(ended_by_its_guard(&script), "its guard did not end its group when its program let go: {script}");
        }
    }

    /// On Linux the guard's one kill ends a group whose program ends while its process forks whole too, since
    /// there a fork cannot outrun a kill of its group.
    #[test]
    #[cfg_attr(not(target_os = "linux"), ignore = "on macOS a child forked at the instant of the guard's one kill can outlive it, as the guard's doc says")]
    fn a_group_whose_program_ends_while_its_process_forks_is_ended_whole_on_linux() {
        for end in 1..=FORKING_ENDS {
            assert!(ended_by_its_guard(&forking_script()), "end {end}: the guard left a process of its group running when its program let go while it forked");
        }
    }

    /// A group is signalled quietly and correctly whatever state it is in: a live one takes the signal; a
    /// signal the live group could not take is a failure, naming the signal and the group; one whose every
    /// process has exited, its guard unreaped, has no one left to reach, which is no failure; and a stopped
    /// one is sent nothing.
    #[test]
    fn a_group_is_signalled_when_alive_and_left_quietly_when_gone() {
        let (mut group, mut witness) = started(&format!("sleep {OUTLASTING} & printf x >&3; wait"));
        let id = group.id();
        let unsent = group.signal("NOSUCHSIGNAL");
        let named = format!("could not send NOSUCHSIGNAL to the process group {id}: ");
        assert!(unsent.as_ref().is_err_and(|words| words.starts_with(&named)), "a live group no signal reached is a failure, naming both: {unsent:?}");
        assert_eq!(group.try_wait().unwrap(), None, "and the group it did not reach lives on");
        group.signal("KILL").unwrap();
        assert_eq!(witness.ended(STUCK_AFTER), Ok(true), "the process and its child outlived the kill");
        assert!(poll_until(STUCK_AFTER, || has_gone(&group.held).unwrap()), "the guard outlived the kill");
        assert_eq!(group.signal("TERM"), Ok(()), "a group of exited processes is gone, not unreachable");
        group.stop().unwrap();
        assert_eq!(group.signal("TERM"), Ok(()), "and a stopped one is sent nothing");
    }

    /// A softer stop sent to a guarded group reaches its process, which ends its own way, and leaves its
    /// guard watching: the process's end is its exit, never a guard gone while it still runs.
    #[test]
    fn a_softer_stop_ends_the_groups_process_its_own_way_and_spares_its_guard() {
        for signal in ["TERM", "INT", "HUP"] {
            let (mut group, _witness) = started(&format!("trap 'sleep 1; exit 3' {signal}; sleep {OUTLASTING} & printf x >&3; wait"));
            group.signal(signal).unwrap();
            let mut ended = Ok(None);
            assert!(
                poll_until(STUCK_AFTER, || {
                    ended = group.try_wait().map_err(|error| error.to_string());
                    !matches!(ended, Ok(None))
                }),
                "{signal}: the process never ended"
            );
            assert_eq!(ended.map(|status| status.and_then(|status| status.code())), Ok(Some(3)), "{signal}: the process did not end its own way");
            group.stop().unwrap();
        }
    }

    /// A guard killed while its process runs is told of, not left: a group whose guard has gone is stopped
    /// rather than left unwatched. The guard is killed through this program's own handle and stays unreaped,
    /// so the group is still this program's to signal, and stopping it ends it whole.
    #[test]
    fn a_guard_that_ends_before_its_process_is_an_error_and_the_group_still_stops() {
        let (mut group, mut witness) = started(&format!("sleep {OUTLASTING} & printf x >&3; wait"));
        assert!(group.try_wait().unwrap().is_none(), "a guard that waits is no error");
        group.guard.kill().unwrap();
        let mut told = String::new();
        poll_until(STUCK_AFTER, || {
            told = group.try_wait().err().map(|error| error.to_string()).unwrap_or_default();
            !told.is_empty()
        });
        group.stop().unwrap();
        assert_eq!(told, "the process group's guard has gone while its process still runs");
        assert_eq!(witness.ended(STUCK_AFTER), Ok(true), "a process of the group outlived its stop");
    }

    /// A guard that cannot start, or that ends before it says it is ready, fails its group before the process
    /// is started: the process never runs unwatched, and the error names the guard, and the shell it could
    /// not start. `true` takes the guard's script and ends at once, saying nothing.
    #[test]
    fn a_guard_that_cannot_start_or_be_ready_fails_the_group_before_its_process_runs() {
        let missing = "/craftbridge-no-such-shell";
        for (shell, failure) in [
            (missing, format!("could not start its process group's guard, {missing}: ")),
            ("true", "its process group's guard never said it was ready: ".to_string()),
        ] {
            // What the process writes is read to the end of the pipe once the command, which holds its own end,
            // is dropped: a process that was started has written by then, and one never started has not, with
            // no wait for either.
            let (mut written, writes) = std::io::pipe().unwrap();
            let mut command = Command::new("sh");
            command.args(["-c", "echo ran"]).stdout(writes);
            let (held, reads) = UnixStream::pair().unwrap();
            let error = guarded(shell, &held, reads, &mut command).err().map(|error| error.to_string()).unwrap_or_default();
            drop(command);
            let mut ran = String::new();
            written.read_to_string(&mut ran).unwrap();
            assert!(error.starts_with(&failure), "{shell}: {error}");
            assert_eq!(ran, "", "{shell}: the process ran although its guard was never ready");
        }
    }

    /// A softer stop sent the moment a group has started meets its guard already ignoring it, however long
    /// the guard's shell takes to start: here one that waits a second before it runs the guard's script, as a
    /// loaded machine may hold a shell. The softer stop ends the process alone, and the guard ends by the
    /// stop's kill after it, never by the softer stop. The shell, a script written here, first runs once to
    /// its end, so the system's first look at a new program is over before the guard's start is timed. A
    /// shell of its own writes the script, never this test binary: a file the binary held open to write would
    /// be held too by any child another test's thread was starting at that moment, until that child ran its
    /// own program, and Linux refuses to run a file anything holds open to write ("Text file busy").
    #[test]
    fn a_softer_stop_sent_as_its_group_starts_meets_a_guard_that_ignores_it() {
        let slow = std::env::temp_dir().join(format!("craftbridge-process-slow-shell-{}", std::process::id()));
        let write = "printf %s \"$2\" >\"$1\" && chmod 755 \"$1\"";
        let written = Command::new(SCRIPT_SHELL).args(["-c", write, SCRIPT_SHELL]).arg(&slow).arg("#!/bin/sh\nsleep 1\neval \"$2\"\n").status().unwrap();
        assert!(written.success(), "the slow shell was never written");
        assert!(Command::new(&slow).args(["-c", ":"]).status().unwrap().success(), "the slow shell never ran to its end");
        let (held, reads) = UnixStream::pair().unwrap();
        let (process, guard) = guarded(&slow.to_string_lossy(), &held, reads, Command::new("/bin/sleep").arg(OUTLASTING)).unwrap();
        let mut group = Group { process, guard, held, stopped: None };
        group.signal("TERM").unwrap();
        group.stop().unwrap();
        std::fs::remove_file(&slow).unwrap();
        assert_eq!(group.try_wait().unwrap().and_then(|status| status.signal()), Some(TERM), "the softer stop never reached the process");
        assert_eq!(group.guard.try_wait().unwrap().and_then(|status| status.signal()), Some(KILL), "the guard was not left to the stop's kill");
    }

    /// A step that cannot start leaves no guard waiting behind it. This program's end of its socket stays
    /// open here, so nothing but a kill by its own id can end it: the error may only answer once it has
    /// gone, or a guard left waiting holds a group's id over a group with nothing in it.
    #[test]
    fn a_step_that_cannot_start_leaves_no_guard_waiting() {
        let (held, reads) = UnixStream::pair().unwrap();
        assert!(guarded(SCRIPT_SHELL, &held, reads, &mut Command::new("/craftbridge-no-such-binary")).is_err(), "a step that cannot start is an error");
        let gone = poll_until(STUCK_AFTER, || has_gone(&held).unwrap());
        assert!(gone, "the guard was still waiting after the step that could not start had failed: its end of the socket never closed");
    }

    /// A group whose process ends on its own is left as the process that ends leaves it: what the step
    /// started in the group runs on, for its own program to answer for, and the drop takes only the guard.
    /// The runner answers for a step it cut short; for one that finished on its own it kills nothing it did
    /// not ask to stop, so a step that ends while leaving work running finds that work still there. What it
    /// left here waits for a word on the shell's input, and answers it only after the drop has returned.
    #[test]
    fn a_group_whose_process_ends_on_its_own_leaves_the_group_behind_it() {
        let mut witness = witness();
        let mut ended = Group::spawn(watched("exec 4<&0; { read -r word <&4; printf y >&3; } & printf x >&3; exit 0", &witness).stdin(Stdio::piped())).unwrap();
        let mut word = ended.process.stdin.take().unwrap();
        assert_eq!(witness.said(STUCK_AFTER), Ok(Some(b'x')), "the step never started what it leaves");
        assert!(poll_until(STUCK_AFTER, || ended.try_wait().unwrap().is_some()), "the step never ended");
        drop(ended);
        // A write to a reader the drop killed fails, which the answer below then names.
        let _ = word.write_all(b"go\n");
        assert_eq!(witness.said(STUCK_AFTER), Ok(Some(b'y')), "a step that ended on its own stopped its group anyway");
        assert_eq!(witness.ended(STUCK_AFTER), Ok(true), "what the step left never ended once it had answered");
    }

    /// A group that ends leaves no guard once it is dropped: one whose process ended on its own, whose
    /// guard is killed by its own id and reaped, and one whose every process its program killed outright,
    /// which answers that kill as the process's end.
    #[test]
    fn a_group_that_ends_leaves_no_guard() {
        let mut ended = Group::spawn(&mut Command::new("true")).unwrap();
        let guard = ended.held.try_clone().unwrap();
        assert!(poll_until(STUCK_AFTER, || ended.try_wait().unwrap().is_some_and(|status| status.success())), "the process never ended");
        drop(ended);
        assert!(has_gone(&guard).unwrap(), "the guard of a group whose process ended was left behind");
        let (mut killed, mut witness) = started(&format!("sleep {OUTLASTING} & printf x >&3; wait"));
        let guard = killed.held.try_clone().unwrap();
        killed.signal("KILL").unwrap();
        let answered = poll_until(STUCK_AFTER, || killed.try_wait().is_ok_and(|status| status.is_some_and(|status| !status.success())));
        drop(killed);
        assert!(answered, "a group killed outright never answered the kill as its process's end");
        assert!(has_gone(&guard).unwrap(), "the guard of a group killed outright was left behind");
        assert_eq!(witness.ended(STUCK_AFTER), Ok(true), "a process of the group is still alive");
    }

    /// A failure to collect the output is an error, never a panic, and stops the whole group before it is
    /// returned, even once the process has ended, which the drop would take for an end of its own and so
    /// leave what the process started running. The failure here is a thread for the error output the system
    /// will not start, since none grants a thread a stack of an exbibyte; the process is a shell that leaves
    /// a child holding the witness and exits.
    #[test]
    fn a_failure_to_collect_the_output_is_an_error_and_stops_the_group_its_ended_process_left() {
        let mut witness = witness();
        let mut command = watched(&format!("sleep {OUTLASTING} >/dev/null 2>&1 & exit 0"), &witness);
        let mut group = Group::spawn(command.stdout(Stdio::piped()).stderr(Stdio::piped())).unwrap();
        let exited = poll_until(STUCK_AFTER, || group.try_wait().unwrap().is_some());
        let refused = group.wait_with_output_reading_on(std::thread::Builder::new().stack_size(usize::MAX / 16));
        let ended = witness.ended(STUCK_AFTER);
        group.stop().unwrap();
        assert!(exited, "the shell never exited");
        assert!(refused.is_err(), "a reader that cannot start is an error: {refused:?}");
        assert_eq!(ended, Ok(true), "what the ended shell left in its group ran on after the error was returned");
    }

    /// A group already gone is stopped without complaint: one whose process has ended and been reaped, its
    /// guard keeping the group's id its own until the stop reaps it too.
    #[test]
    fn stopping_a_group_that_has_already_ended_is_no_failure() {
        let mut group = Group::spawn(&mut Command::new("true")).unwrap();
        let guard = group.held.try_clone().unwrap();
        assert!(poll_until(STUCK_AFTER, || group.try_wait().unwrap().is_some()), "the guarded process never ended");
        group.stop().unwrap();
        group.stop().unwrap();
        assert!(has_gone(&guard).unwrap(), "the guard went with the stop");
    }

    /// A stop that failed is answered as it failed by every later one, which signals nothing: a group the
    /// program could not stop is never then reported killed. The failure is set by hand: a stop fails only
    /// for a group that outlives its kills, or when the shell that sends them cannot start, which this test
    /// cannot bring about.
    #[test]
    fn a_stop_after_one_that_failed_answers_its_failure_and_sends_nothing() {
        let mut group = Group::spawn(&mut Command::new("true")).unwrap();
        assert!(poll_until(STUCK_AFTER, || group.try_wait().unwrap().is_some()), "the guarded process never ended");
        group.stopped = Some(Err("an earlier stop failed".to_string()));
        assert_eq!(group.stop(), Err("an earlier stop failed".to_string()));
        assert_eq!(group.signal("NOSUCHSIGNAL"), Ok(()), "a group whose stop failed was signalled again");
    }

    /// Signalling a group and stopping it start no program found by name, so no tool that lists the
    /// machine's processes (`pgrep`, `ps`) is run: a child whose `PATH` names a folder that does not exist,
    /// where every such tool is missing, signals a group and stops it all the same.
    #[test]
    fn signalling_and_stopping_a_group_run_no_program_found_by_name() {
        let nowhere = std::env::temp_dir().join(format!("craftbridge-process-no-programs-{}", std::process::id()));
        crate::rerun(
            "group::tests::a_group_is_signalled_and_stopped_with_no_program_to_be_found",
            &[("PATH", nowhere.as_os_str())],
            "a group's signal or stop needed a program found by name",
        )
        .unwrap();
    }

    #[test]
    #[ignore = "run by signalling_and_stopping_a_group_run_no_program_found_by_name, with no program to be found by name"]
    fn a_group_is_signalled_and_stopped_with_no_program_to_be_found() {
        assert!(output_of(&mut Command::new("ps")).is_err(), "a program was found by name");
        // The process says `x` once it ignores `TERM`, so the `TERM` below reaches a group whose process takes
        // it and runs on, and only the stop's kill ends it.
        let mut group = Group::spawn(Command::new(SCRIPT_SHELL).args(["-c", "trap '' TERM; printf x; exec /bin/sleep 120"]).stdout(Stdio::piped())).unwrap();
        let mut said = [0; 1];
        group.process.stdout.take().unwrap().read_exact(&mut said).unwrap();
        assert_eq!(&said, b"x", "the process never said it ignores TERM");
        let id = group.id();
        group.signal("TERM").unwrap();
        let unsent = group.signal("NOSUCHSIGNAL");
        let named = format!("could not send NOSUCHSIGNAL to the process group {id}: ");
        assert!(unsent.as_ref().is_err_and(|words| words.starts_with(&named)), "{unsent:?}");
        group.stop().unwrap();
        assert_eq!(group.try_wait().unwrap().and_then(|status| status.signal()), Some(KILL), "the stop's kill did not end the process");
    }
}
