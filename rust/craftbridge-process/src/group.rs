use crate::command::output_of;
use crate::live::live_processes;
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

/// A group's two watchers, by the names their errors give them: the guard, which leads the group, and the
/// sweeper, which watches it from outside.
const GUARD_NAME: &str = "guard";
const SWEEPER_NAME: &str = "sweeper";

/// What a group's guard runs. It reads its end of a socket whose other end only the program that started
/// the group holds, and which that program never writes, so `read` returns only once the kernel closes the
/// program's end as the program ends, however it ends; then it kills its own process group, which it leads.
/// It names that group as its own, `0`, from inside it and while it still runs, so the kill reaches this
/// group and no other, however long the program has been gone. That one kill can leave a process of the
/// group running, which the sweeper ([`sweeper_script`]) of a group that has one ends. It ignores the signals
/// a softer stop sends ([`signal_group`]): the program may ask its group to end its own way, and the guard,
/// which leads the group and so hears that request too, stays to kill what is left should the program
/// itself go first.
const GUARD: &str = "trap '' INT TERM HUP; read -r held; kill -s KILL 0";

/// What the sweeper of the group `group` runs. It waits as the guard does, on a socket of its own, then kills
/// the group at once and again every [`POLL`] for as long as a kill of it succeeds. One kill can leave a
/// process running, for the reason [`end`] repeats its own: on macOS a process that forks while the kill is
/// being sent has a child the kill misses, which Linux's fork does not allow, and the guard, ended by its own
/// kill, sends no second. The sweeper leads a process group of its own, which no kill of the guard's group
/// reaches, so it asks its shell for no job control, which dash and zsh, either of which `/bin/sh` may be,
/// refuse without a terminal. A kill fails once the group is gone, or, on macOS, holds only processes that
/// have exited (Linux signals a zombie, so there a kill fails only once every process of the group has been
/// reaped, as the system does for a group whose program is gone), and the sweeper stops there. While this
/// program runs it holds the group's guard unreaped, and with it the group's id, so it stops a group's
/// sweeper before it reaps the guard, whose id, the group's, is free to be another's once the guard is
/// reaped. Once this program has gone, nothing holds that id: the system reaps the guard as soon as its kill
/// ends it, so once the group's last process has gone too the id is free, and the kill that finds the group
/// gone, sent after a pause in which it ended, can reach another group the system has given that id since. A
/// group nothing may signal so is started with its guard alone ([`Group::spawn_unswept`]).
fn sweeper_script(group: u32) -> String {
    format!("read -r held; while kill -s KILL -- -{group}; do sleep {}; done", POLL.as_secs_f64())
}

/// Send `signal` to every process in the group `group` leads, as a terminal sends Ctrl-C. A group with
/// nothing left alive in it is as gone as one that no longer exists: the signal has no one to reach,
/// and that is no failure. Only a group that still holds a live process the signal did not reach is
/// one. The shell's own `kill` sends it, as the watchers' scripts do, because a standalone `kill` reads
/// a small negative number as a signal on Linux; a refusal is told apart from a group that is gone by
/// the group's live processes, never by the words either gives. Nothing here panics: a [`Group`]'s
/// `Drop` stops it through here while a failure unwinds, where a panic would abort the whole suite.
pub fn signal_group(group: u32, signal: &str) -> Result<(), String> {
    // `kill` reads the group 0 as the sender's own and 1 as every process it may signal, and a number past the
    // largest process id as whatever a shell makes of it: none of them is the one group asked for.
    if !i32::try_from(group).is_ok_and(|group| group > 1) {
        return Err(format!("{group} is no process group a signal can be sent to alone"));
    }
    let sent = output_of(Command::new(SCRIPT_SHELL).args(["-c", "kill -s \"$1\" -- \"-$2\"", SCRIPT_SHELL, signal, &group.to_string()]))?;
    if sent.status.success() || !group_has_live_process(group)? {
        return Ok(());
    }
    Err(format!("could not send {signal} to the process group {group}: {}", String::from_utf8_lossy(&sent.stderr).trim()))
}

/// Does the process group `group` hold a process that has not yet exited? A group whose every process has
/// exited and not yet been reaped holds none, though a signal to it is refused on macOS, whose kernel
/// signals no zombie, and accepted on Linux, whose kernel does: the platform's own record of its
/// processes says which are alive ([`live_processes`]), so neither answer of `kill` stands for the group.
pub fn group_has_live_process(group: u32) -> Result<bool, String> {
    Ok(!live_processes(group)?.is_empty())
}

/// Stop the whole group `leader` leads, and answer once no process of it is left alive and `leader` has
/// been reaped. `leader` was started leading a group of its own (`process_group(0)`) and has not been
/// reaped since: a reaped process's id is free, and another group may already carry it.
pub fn stop_group(leader: &mut Child) -> Result<(), String> {
    let group = leader.id();
    end(group, &mut [leader])
}

/// Kill the group `group` until no process of it is left alive, then reap `members`, processes of it this
/// program started, its leader last when it is one of them ([`Group::stop`] reaps its guard itself). The
/// kill is repeated: a process that forked while one was being sent joined the group after the signal's
/// list was made, and the next one reaches it. Nothing is reaped while a process of the group lives, and the
/// leader is reaped last: an unreaped process keeps its id, and the group's id is its leader's, so no other
/// group can have taken the number each kill is sent to.
fn end(group: u32, members: &mut [&mut Child]) -> Result<(), String> {
    let deadline = Instant::now() + STOP_BOUND;
    loop {
        signal_group(group, "KILL")?;
        if !group_has_live_process(group)? && reaped(group, members)? {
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

/// A process started in a process group of its own, which a guard leads: everything the process starts
/// joins the group, and [`Group::stop`] ends the group whole. The guard, and a sweeper outside the group where
/// it has one, end it too should the program that started it end first, however that ends (a Ctrl-C, which a
/// terminal sends to its own group and so no longer to this one, or a kill no handler sees), since the kernel
/// then closes this program's ends of their sockets.
pub struct Group {
    process: Child,
    guard: Child,
    /// The sweeper, which [`Group::spawn`] starts and [`Group::spawn_unswept`] does not.
    sweeper: Option<Child>,
    /// This program's ends of the guard's socket and of the sweeper's where there is one, in that order, held
    /// and never written: their closing is what wakes the watchers, and a watcher's end closing, as it exits,
    /// is what this program's end reads as the stream's end.
    held: Vec<UnixStream>,
    stopped: bool,
}

impl Group {
    /// Start `command` in a new process group, led by its guard and watched by its sweeper. Once this
    /// program has gone, the sweeper's last kill can reach the group's id after the group has ended, when it
    /// may be another's ([`sweeper_script`]).
    pub fn spawn(command: &mut Command) -> std::io::Result<Self> {
        Self::watched(command, true)
    }

    /// Start `command` in a new process group led by its guard alone, for a group nothing may signal by its id
    /// once this program has gone, which a sweeper cannot promise ([`sweeper_script`]): the guard's one kill,
    /// from inside the group, is then the only signal it is sent. On macOS that kill can miss a process forking
    /// at that instant, as the sweeper's doc says, which then runs on until it ends by itself.
    pub(crate) fn spawn_unswept(command: &mut Command) -> std::io::Result<Self> {
        Self::watched(command, false)
    }

    /// Start `command` in a new process group led by its guard, and watched by a sweeper when `swept`.
    fn watched(command: &mut Command, swept: bool) -> std::io::Result<Self> {
        let (guard_held, guard_reads) = socket()?;
        let (sweeper_held, sweeper_reads) = swept.then(socket).transpose()?.unzip();
        let (process, guard, sweeper) = guarded((SCRIPT_SHELL, guard_reads), sweeper_reads.map(|reads| (SCRIPT_SHELL, reads)), command)?;
        Ok(Self { process, guard, sweeper, held: std::iter::once(guard_held).chain(sweeper_held).collect(), stopped: false })
    }

    /// The group's id, which is its guard's process id: the guard leads it.
    pub fn id(&self) -> u32 {
        self.guard.id()
    }

    /// Wait for the process, started with its output piped, to end, and keep what it printed, as
    /// [`Child::wait_with_output`] does: its error output is read on a thread of its own while this reads
    /// the rest, so a process that fills one pipe while the other is read never stalls. A failure, a thread
    /// the system will not start or a read that fails, stops the whole group before it is returned: the
    /// process may have ended by then, which the drop would take for an end of its own, and so leave what
    /// the process started running.
    pub(crate) fn wait_with_output(&mut self) -> std::io::Result<Output> {
        self.wait_with_output_reading_on(std::thread::Builder::new())
    }

    /// [`Group::wait_with_output`], reading the error output on a thread `reader` starts.
    fn wait_with_output_reading_on(&mut self, reader: std::thread::Builder) -> std::io::Result<Output> {
        self.output_read_on(reader).map_err(|error| match self.stop() {
            Ok(()) => error,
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

    /// The process's exit status once it has ended, as [`Child::try_wait`] gives it. A watcher that has gone
    /// while the process still runs is an error naming it: something ended it, and the group is no longer
    /// watched as it must be should the program that started it end first. The group is then still whole,
    /// and [`Group::stop`] ends it.
    pub fn try_wait(&mut self) -> std::io::Result<Option<ExitStatus>> {
        if let Some(status) = self.process.try_wait()? {
            return Ok(Some(status));
        }
        for (name, held) in [GUARD_NAME, SWEEPER_NAME].into_iter().zip(&self.held) {
            if has_gone(held)? {
                return Err(std::io::Error::other(format!("the process group's {name} has gone while its process still runs")));
            }
        }
        Ok(None)
    }

    /// Stop the whole group, and answer once no process of it is left alive and the process and both
    /// watchers have been reaped. The sweeper is stopped only once no process of the group is left alive,
    /// so a program that ends while it stops a group still leaves none of it running, and before the guard
    /// is reaped ([`sweeper_script`]): until then the guard, killed with its group, keeps the group's id.
    /// A group already stopped is not signalled again: its id may since be another's.
    pub fn stop(&mut self) -> Result<(), String> {
        if self.stopped {
            return Ok(());
        }
        self.stopped = true;
        let group = self.id();
        end(group, &mut [&mut self.process])?;
        self.sweeper.iter_mut().for_each(stop_watcher);
        stop_watcher(&mut self.guard);
        Ok(())
    }
}

/// Has the watcher reading the other end of `held` exited? Its end of the socket closes as it exits, which
/// `held` reads as the stream's end. Nothing is reaped here: the guard leads the group, and until it is
/// reaped its id, which is the group's, can be no other process's or group's, so every kill [`Group::stop`]
/// sends reaches this group. The sweeper kills only once this program has ended, and keeps to the group as
/// [`sweeper_script`] says.
fn has_gone(held: &UnixStream) -> std::io::Result<bool> {
    let mut held = held;
    match held.read(&mut [0; 1]) {
        Ok(0) => Ok(true),
        // A watcher writes nothing, and a read the system broke off, or one with nothing to read yet, is a
        // watcher still waiting.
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

/// The shell the crate's scripts run in: a group's watchers, and the signal [`signal_group`] sends.
const SCRIPT_SHELL: &str = "/bin/sh";

/// A socket for one of a group's watchers: this program's end, which it holds and never writes, and reads
/// only to learn whether its watcher has gone, which must never wait; and the end the watcher reads.
fn socket() -> std::io::Result<(UnixStream, UnixStream)> {
    let (held, reads) = UnixStream::pair()?;
    held.set_nonblocking(true)?;
    Ok((held, reads))
}

/// Start the watcher `name`, `script` in `shell`, reading `reads` and leading a process group of its own.
fn watcher(shell: &str, name: &str, script: &str, reads: UnixStream) -> std::io::Result<Child> {
    Command::new(shell)
        .args(["-c", script])
        .process_group(0)
        .stdin(OwnedFd::from(reads))
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|error| std::io::Error::other(format!("could not start its process group's {name}, {shell}: {error}")))
}

/// Kill `watcher` by its own id, which no other process can carry while it is unreaped, and reap it. Nothing
/// here fails or panics: it runs while a failure unwinds, and on a watcher that has already gone.
fn stop_watcher(watcher: &mut Child) {
    let _ = watcher.kill();
    let _ = watcher.wait();
}

/// Start a group's guard, in the shell `guard` names and reading its socket, leading a group of its own; then
/// its sweeper, where `sweeper` names one, in its own shell and reading its own socket; then `command` in the
/// guard's group, in that order. A shell for each lets a test make either watcher's start fail. The watchers
/// start first, so a watcher that cannot start fails the process before it runs, and the process never runs
/// unwatched. std's sockets are closed on exec, so neither the process nor anything it starts holds this
/// program's ends, which would keep a watcher waiting after the program had gone. On macOS std can only mark
/// a socket close-on-exec just after making it, so a process another thread of this program starts in that
/// instant holds a copy, and the watchers then wait for that process to end as well: a program whose
/// watchers must answer for it alone makes its groups while none of its other threads starts a process.
fn guarded(
    (guard_shell, guard_reads): (&str, UnixStream),
    sweeper: Option<(&str, UnixStream)>,
    command: &mut Command,
) -> std::io::Result<(Child, Child, Option<Child>)> {
    let mut guard = watcher(guard_shell, GUARD_NAME, GUARD, guard_reads)?;
    let group = guard.id();
    let mut sweeper = match sweeper.map(|(shell, reads)| watcher(shell, SWEEPER_NAME, &sweeper_script(group), reads)).transpose() {
        Ok(sweeper) => sweeper,
        Err(error) => {
            stop_watcher(&mut guard);
            return Err(error);
        }
    };
    match i32::try_from(group).map_err(std::io::Error::other).and_then(|group| command.process_group(group).spawn()) {
        Ok(process) => Ok((process, guard, sweeper)),
        Err(error) => {
            sweeper.iter_mut().for_each(stop_watcher);
            stop_watcher(&mut guard);
            Err(error)
        }
    }
}

impl Drop for Group {
    /// A process still running when its group is dropped is one its program gave up on, through an error
    /// or a panic, so the group is stopped. One that ended on its own leaves its group as a process that
    /// ends leaves it, and only its watchers go, the sweeper first ([`sweeper_script`]). Nothing here panics:
    /// a drop runs while a failure unwinds too.
    fn drop(&mut self) {
        if !matches!(self.process.try_wait(), Ok(Some(_))) {
            let _ = self.stop();
        }
        self.sweeper.iter_mut().for_each(stop_watcher);
        stop_watcher(&mut self.guard);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::poll_until;

    /// Long enough that nothing in a test outlives it by chance, short enough that a leak ends by itself.
    const OUTLASTING: &str = "120";
    const STUCK_AFTER: Duration = Duration::from_secs(60);

    /// `program` started leading a group of its own, unguarded, as [`stop_group`] takes its leader.
    fn leader(program: &str, args: &[&str]) -> Child {
        Command::new(program).args(args).stdin(Stdio::null()).stdout(Stdio::null()).process_group(0).spawn().unwrap()
    }

    /// The live processes of the group `group`.
    fn pids_of(group: u32) -> Vec<String> {
        live_processes(group).unwrap().iter().map(u32::to_string).collect()
    }

    /// Scripts that outlast every test, each with the number of processes it runs once it has started them
    /// all: a shell running `sleep` without `exec`, which waits on a child of its own; one whose child starts
    /// a child; and one whose child and grandchild ignore every signal a terminal or a softer stop sends.
    fn outlasting_scripts() -> [(String, usize); 3] {
        [
            (format!("sleep {OUTLASTING}; true"), 2),
            (format!("sh -c 'sleep {OUTLASTING}; true' & wait"), 3),
            (format!("sh -c 'trap \"\" TERM INT HUP; sleep {OUTLASTING}; true' & wait"), 3),
        ]
    }

    /// The state `ps` gives the process `pid`, `Z` for one that has exited and not been reaped, and nothing
    /// for one that is gone.
    fn state_of(pid: u32) -> String {
        let state = output_of(Command::new("ps").args(["-o", "stat=", "-p", &pid.to_string()])).unwrap();
        String::from_utf8_lossy(&state.stdout).trim().to_string()
    }

    /// Wait until the group `group` runs `count` live processes.
    fn wait_for_processes(group: u32, count: usize, script: &str) {
        assert!(poll_until(STUCK_AFTER, || pids_of(group).len() == count), "{script}: the group never ran {count} processes");
    }

    /// Start `script` in a group `start` makes, and once the group runs `count` live processes let go of this
    /// program's ends of its watchers' sockets, as a program that ends does: whether its watchers then ended
    /// the group. Whatever they left is killed, and the process and the guard are reaped, as the system reaps
    /// what an ended program started; a sweeper must then end by itself, the group being gone.
    fn ended_by_its_watchers(start: fn(&mut Command) -> std::io::Result<Group>, script: &str, count: usize) -> bool {
        let mut group = start(Command::new("sh").args(["-c", script])).unwrap();
        let id = group.id();
        wait_for_processes(id, count, script);
        group.held.clear();
        let ended = poll_until(STUCK_AFTER, || !group_has_live_process(id).unwrap());
        if !ended {
            signal_group(id, "KILL").unwrap();
        }
        group.process.wait().unwrap();
        group.guard.wait().unwrap();
        let swept = poll_until(STUCK_AFTER, || group.sweeper.iter_mut().all(|sweeper| sweeper.try_wait().unwrap().is_some()));
        assert!(swept, "{script}: the sweeper ran on after its group had gone");
        ended
    }

    /// [`guarded`], with a guard in the first of `shells` and a sweeper in the second, and this program's ends
    /// of their sockets, which the test holds.
    fn guarded_in([guard_shell, sweeper_shell]: [&str; 2], command: &mut Command) -> (std::io::Result<(Child, Child, Option<Child>)>, [UnixStream; 2]) {
        let ((guard_held, guard_reads), (sweeper_held, sweeper_reads)) = (socket().unwrap(), socket().unwrap());
        (guarded((guard_shell, guard_reads), Some((sweeper_shell, sweeper_reads)), command), [guard_held, sweeper_held])
    }

    /// A process group is signalled quietly and correctly whatever state it is in: a live one is killed, one
    /// whose every process has exited but not been reaped (which macOS refuses as "Operation not
    /// permitted", a zombie taking no signal) and one that is gone altogether are no failure, and say
    /// nothing; a live one the signal did not reach is a failure, naming the signal and the group.
    #[test]
    fn a_group_is_killed_when_alive_and_left_quietly_when_gone() {
        let mut live = leader("sleep", &[OUTLASTING]);
        let unsent = signal_group(live.id(), "NOSUCHSIGNAL");
        let named = format!("could not send NOSUCHSIGNAL to the process group {}: ", live.id());
        assert!(
            unsent.as_ref().is_err_and(|words| words.starts_with(&named)),
            "a live group no signal reached is a failure, naming the signal and the group: {unsent:?}"
        );
        assert_eq!(live.try_wait().unwrap(), None, "and the group it did not reach lives on");
        signal_group(live.id(), "KILL").unwrap();
        assert!(!live.wait().unwrap().success(), "the live group's leader was killed");
        let exited = leader("true", &[]);
        assert!(poll_until(STUCK_AFTER, || state_of(exited.id()).starts_with('Z')), "gave up waiting for the group's only process to exit");
        assert_eq!(signal_group(exited.id(), "KILL"), Ok(()), "a group of exited processes is gone, not unreachable");
        let mut exited = exited;
        exited.wait().unwrap();
        assert_eq!(signal_group(exited.id(), "KILL"), Ok(()), "and so is one whose processes were all reaped");
    }

    /// A number that names no one group is refused before anything is sent: `kill` would read 0 as this
    /// program's own group and 1 as every process it may signal. The signal is 0, which reaches no process, so
    /// the test does no harm should the refusal go.
    #[test]
    fn a_number_that_names_no_one_group_is_refused() {
        let past_every_id = u32::try_from(i32::MAX).unwrap() + 1;
        for group in [0, 1, past_every_id, u32::MAX] {
            assert_eq!(signal_group(group, "0"), Err(format!("{group} is no process group a signal can be sent to alone")));
        }
    }

    /// An exited process that has not been reaped, a zombie, is no live process of its group, whether it is the
    /// group's only one or sits beside one that lives: the platform's record counts the live one alone, and
    /// the group is gone once that one is killed, though a zombie keeps its place until its parent reaps it.
    #[test]
    fn a_zombie_is_no_live_process_of_its_group() {
        let exited = leader("true", &[]);
        assert!(poll_until(STUCK_AFTER, || state_of(exited.id()).starts_with('Z')), "gave up waiting for the group's only process to exit");
        assert_eq!(live_processes(exited.id()), Ok(Vec::new()), "a group of a zombie alone holds no live process");
        assert_eq!(group_has_live_process(exited.id()), Ok(false));
        let mut exited = exited;
        exited.wait().unwrap();
        assert_eq!(group_has_live_process(exited.id()), Ok(false), "and nor does one that was reaped");
        let script = format!("sleep {OUTLASTING} & exit 0");
        let mut beside = leader("sh", &["-c", &script]);
        let group = beside.id();
        assert!(poll_until(STUCK_AFTER, || state_of(group).starts_with('Z')), "gave up waiting for the group's leader to exit");
        let live = live_processes(group).unwrap();
        assert_eq!(live.len(), 1, "the zombie leader beside the live child is no second live process: {live:?}");
        assert!(!live.contains(&group), "the exited leader was counted as alive");
        assert_eq!(group_has_live_process(group), Ok(true), "the live child keeps its group alive");
        signal_group(group, "KILL").unwrap();
        assert!(poll_until(STUCK_AFTER, || !group_has_live_process(group).unwrap()), "the live child outlived the kill");
        beside.wait().unwrap();
    }

    /// Stopping a group leaves no process of it alive and its leader reaped, whatever the leader runs: a
    /// kill of the leader alone leaves its children running.
    #[test]
    fn stopping_a_group_leaves_no_process_of_it_alive() {
        for (script, count) in outlasting_scripts() {
            let mut shell = leader("sh", &["-c", &script]);
            let group = shell.id();
            wait_for_processes(group, count, &script);
            stop_group(&mut shell).unwrap();
            assert_eq!(shell.try_wait().unwrap().map(|status| status.success()), Some(false), "the leader was reaped: {script}");
            assert!(!group_has_live_process(group).unwrap(), "a process of the group is still alive: {script}");
        }
    }

    /// A softer stop sent to a guarded group reaches its process, which ends its own way, and leaves its
    /// guard watching: the process's end is its exit, never a watcher gone while it still runs.
    #[test]
    fn a_softer_stop_ends_the_groups_process_its_own_way_and_spares_its_guard() {
        for signal in ["TERM", "INT", "HUP"] {
            let script = format!("trap 'sleep 1; exit 3' {signal}; sleep {OUTLASTING} & wait");
            let mut group = Group::spawn(Command::new("sh").args(["-c", &script])).unwrap();
            let id = group.id();
            wait_for_processes(id, 3, &script);
            signal_group(id, signal).unwrap();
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

    /// A guarded group is stopped whole, its guard with it, and the three processes this program started, the
    /// process and its two watchers, are reaped.
    #[test]
    fn a_guarded_group_is_stopped_whole() {
        for (script, count) in outlasting_scripts() {
            let mut group = Group::spawn(Command::new("sh").args(["-c", &script])).unwrap();
            let id = group.id();
            wait_for_processes(id, count + 1, &script);
            group.stop().unwrap();
            assert!(!group_has_live_process(id).unwrap(), "a process of the group is still alive: {script}");
            assert_eq!(group.try_wait().unwrap().map(|status| status.success()), Some(false), "the process was reaped: {script}");
            assert!(group.guard.try_wait().unwrap().is_some(), "and so was its guard: {script}");
            assert!(group.sweeper.as_mut().unwrap().try_wait().unwrap().is_some(), "and its sweeper: {script}");
        }
    }

    /// A group whose program ends without stopping it, as one does when it is interrupted or killed, is
    /// ended by its guard and sweeper: the kernel closes the program's ends of the sockets they read, as
    /// letting go of them here does.
    #[test]
    fn a_group_whose_program_ends_is_ended_by_its_guard() {
        for (script, count) in outlasting_scripts() {
            assert!(ended_by_its_watchers(Group::spawn, &script, count + 1), "its watchers did not end its group when its program let go: {script}");
        }
    }

    /// A group its guard alone watches, as a guarded run's is (`guarded_output_of`), has no watcher outside
    /// it, so nothing of this program's is left to signal its id once the program has gone, and the guard's
    /// one kill ends it whole when its program ends, whatever it runs.
    #[test]
    fn a_group_its_guard_alone_watches_is_ended_by_that_guard_with_nothing_outside_it() {
        let unswept = Group::spawn_unswept(&mut Command::new("true")).unwrap();
        assert!(unswept.sweeper.is_none() && unswept.held.len() == 1, "a group its guard alone watches has a watcher outside it");
        drop(unswept);
        for (script, count) in outlasting_scripts() {
            assert!(ended_by_its_watchers(Group::spawn_unswept, &script, count + 1), "its guard did not end its group when its program let go: {script}");
        }
    }

    /// How many times the forking test's program ends: a kill lands inside a fork only some of the time.
    const FORKING_ENDS: usize = 50;

    /// A group whose program ends while its process forks is ended whole all the same: on macOS a kill sent
    /// while a process forks misses the child that fork makes, which a guard that killed once would leave
    /// running. The step forks child after child, each of which would outlast the test, and kills and reaps
    /// each before the next, and its program ends over and over, so the guard's kill lands inside a fork.
    #[test]
    fn a_group_whose_program_ends_while_its_process_forks_is_ended_whole() {
        // The child the shell starts first lives on, so the group's count shows when the forking has begun:
        // each later child lives too briefly to be counted.
        let script = format!("sleep {OUTLASTING} & while :; do sleep {OUTLASTING} & p=$!; kill -s KILL $p; wait $p; done");
        for end in 1..=FORKING_ENDS {
            // The guard, the shell and its first child; the sweeper is in a group of its own.
            assert!(
                ended_by_its_watchers(Group::spawn, &script, 3),
                "end {end}: the watchers left a process of their group running when its program let go while it forked"
            );
        }
    }

    /// Start a group, kill the watcher `pick` names by its id while the process runs, and answer what the
    /// group's `try_wait` then said and the state `ps` then gave the guard. The group must still stop whole.
    fn told_of_a_killed_watcher(pick: fn(&Group) -> u32) -> (String, String) {
        let script = format!("sleep {OUTLASTING}; true");
        let mut group = Group::spawn(Command::new("sh").args(["-c", &script])).unwrap();
        let id = group.id();
        wait_for_processes(id, 3, &script);
        assert!(group.try_wait().unwrap().is_none(), "watchers that wait are no error");
        let killed = output_of(Command::new("kill").args(["-s", "KILL", &pick(&group).to_string()])).unwrap();
        assert!(killed.status.success(), "the watcher alone was killed");
        let mut told = String::new();
        poll_until(STUCK_AFTER, || {
            told = group.try_wait().err().map(|error| error.to_string()).unwrap_or_default();
            !told.is_empty()
        });
        let guard_state = state_of(id);
        group.stop().unwrap();
        assert!(!group_has_live_process(id).unwrap(), "a process of the group is still alive");
        assert!(group.try_wait().unwrap().is_some(), "the process was reaped");
        (told, guard_state)
    }

    /// A guard killed while its process runs is told of, not left: a group whose watchers no longer both run
    /// is stopped rather than trusted to the one left. The group is whole still, and stopping it ends it.
    #[test]
    fn a_guard_that_ends_before_its_process_is_an_error_and_the_group_still_stops() {
        let (told, guard_state) = told_of_a_killed_watcher(Group::id);
        assert_eq!(told, "the process group's guard has gone while its process still runs");
        assert!(
            guard_state.starts_with('Z'),
            "the guard was reaped before its group had ended, freeing the id every kill of the group goes to: {guard_state:?}"
        );
    }

    /// A sweeper killed while its process runs is told of too: the guard's one kill alone could leave a
    /// process of the group running. The group is whole still, and stopping it ends it.
    #[test]
    fn a_sweeper_that_ends_before_its_process_is_an_error_and_the_group_still_stops() {
        let (told, _) = told_of_a_killed_watcher(|group| group.sweeper.as_ref().unwrap().id());
        assert_eq!(told, "the process group's sweeper has gone while its process still runs");
    }

    /// A watcher that cannot start fails its group before the process is started: the process never runs
    /// unwatched, the error names the watcher and its shell, and no watcher is left waiting, the guard
    /// started before a sweeper that could not start included.
    #[test]
    fn a_watcher_that_cannot_start_fails_the_group_before_its_process_runs() {
        let missing = "/craftbridge-no-such-shell";
        for (shells, name) in [([missing, SCRIPT_SHELL], GUARD_NAME), ([SCRIPT_SHELL, missing], SWEEPER_NAME)] {
            // What the process writes is read to the end of the pipe once the command, which holds its own end, is
            // dropped: a process that was started has written by then, and one never started has not, with no
            // wait for either.
            let (mut written, writes) = std::io::pipe().unwrap();
            let mut command = Command::new("sh");
            command.args(["-c", "echo ran"]).stdout(writes);
            let (started, held) = guarded_in(shells, &mut command);
            let error = started.err().map(|error| error.to_string()).unwrap_or_default();
            drop(command);
            let mut ran = String::new();
            written.read_to_string(&mut ran).unwrap();
            let waiting = !poll_until(STUCK_AFTER, || held.iter().all(|end| has_gone(end).unwrap()));
            assert!(error.starts_with(&format!("could not start its process group's {name}, {missing}: ")), "{error}");
            assert_eq!(ran, "", "the process ran although its {name} never started");
            assert!(!waiting, "a watcher was left waiting after the {name} could not start");
        }
    }

    /// A step that cannot start leaves neither watcher waiting behind it. This program's ends of their sockets
    /// stay open here, so nothing but a kill of each, by its own id, can end them: the error may only answer
    /// once both have gone, the way the drop ends the watchers of a group whose process ended, or a guard left
    /// waiting holds a group's id over a group with nothing in it, and a sweeper left waiting holds a kill
    /// for that id once this program ends.
    #[test]
    fn a_step_that_cannot_start_leaves_no_watcher_waiting() {
        let mut command = Command::new("/craftbridge-no-such-binary");
        let (started, held) = guarded_in([SCRIPT_SHELL; 2], &mut command);
        assert!(started.is_err(), "a step that cannot start is an error");
        let gone = poll_until(STUCK_AFTER, || held.iter().all(|end| has_gone(end).unwrap()));
        assert!(gone, "a watcher was still waiting after the step that could not start had failed: its end of the socket never closed");
    }

    /// A group whose process ends on its own is left as the process that ends leaves it: what the step
    /// started in the group runs on, for its own program to answer for, and the drop takes only the
    /// watchers. The runner answers for a step it cut short; for one that finished on its own it kills
    /// nothing it did not ask to stop, so a step that ends while leaving work running finds that work
    /// still there.
    #[test]
    fn a_group_whose_process_ends_on_its_own_leaves_the_group_behind_it() {
        let marker = std::env::temp_dir().join(format!("craftbridge-process-leftover-{}", std::process::id()));
        // The id is written beside the marker and moved onto it, so the marker is there only once it holds the
        // whole id: a file the shell has made and not yet written would read as no id.
        let script = format!("sleep {OUTLASTING} & echo $! > '{0}.partial' && mv '{0}.partial' '{0}'", marker.display());
        let mut ended = Group::spawn(Command::new("sh").args(["-c", &script])).unwrap();
        let group = ended.id();
        assert!(poll_until(STUCK_AFTER, || marker.is_file()), "the step never wrote the id of what it left running");
        let leftover: u32 = std::fs::read_to_string(&marker).unwrap().trim().parse().unwrap();
        let _ = std::fs::remove_file(&marker);
        assert!(poll_until(STUCK_AFTER, || ended.try_wait().unwrap().is_some()), "the step never ended");
        drop(ended);
        let state = state_of(leftover);
        // Running, sleeping or waiting on the disk are all alive: only a process killed is gone, or a zombie.
        assert!(!state.is_empty() && !state.starts_with('Z'), "a step that ended on its own stopped its group anyway: the process it left is {state:?}");
        signal_group(group, "KILL").unwrap();
    }

    /// A group that ends leaves no watcher once it is dropped: one whose process ended on its own, whose
    /// watchers are killed by their own ids and reaped, and one whose every process was killed from outside,
    /// which answers that kill as the process's end.
    #[test]
    fn a_group_that_ends_leaves_no_watcher() {
        let mut ended = Group::spawn(&mut Command::new("true")).unwrap();
        let (id, sweeper) = (ended.id(), ended.sweeper.as_ref().unwrap().id());
        assert!(poll_until(STUCK_AFTER, || ended.try_wait().unwrap().is_some_and(|status| status.success())), "the process never ended");
        drop(ended);
        assert_eq!(state_of(id), "", "the guard of a group whose process ended was left behind");
        assert_eq!(state_of(sweeper), "", "the sweeper of a group whose process ended was left behind");
        let script = format!("sleep {OUTLASTING}; true");
        let mut killed = Group::spawn(Command::new("sh").args(["-c", &script])).unwrap();
        let (id, sweeper) = (killed.id(), killed.sweeper.as_ref().unwrap().id());
        wait_for_processes(id, 3, &script);
        signal_group(id, "KILL").unwrap();
        let answered = poll_until(STUCK_AFTER, || killed.try_wait().is_ok_and(|status| status.is_some_and(|status| !status.success())));
        drop(killed);
        assert!(answered, "a group killed from outside never answered the kill as its process's end");
        assert_eq!(state_of(id), "", "the guard of a group killed from outside was left unreaped");
        assert_eq!(state_of(sweeper), "", "the sweeper of a group killed from outside was left behind");
        assert!(!group_has_live_process(id).unwrap(), "a process of the group is still alive");
    }

    /// A failure to collect the output is an error, never a panic, and stops the whole group before it is
    /// returned, even once the process has ended, which the drop would take for an end of its own and so
    /// leave what the process started running. The failure here is a thread for the error output the system
    /// will not start, since none grants a thread a stack of an exbibyte; the process is a shell that leaves
    /// a child holding a pipe and exits, and the pipe reads to its end only once that child is gone.
    #[test]
    fn a_failure_to_collect_the_output_is_an_error_and_stops_the_group_its_ended_process_left() {
        let held = std::env::temp_dir().join(format!("craftbridge-process-collecting-{}", std::process::id()));
        let _ = std::fs::remove_file(&held);
        assert!(output_of(Command::new("mkfifo").arg(&held)).unwrap().status.success());
        let script = format!("exec 3<>\"$1\"; sleep {OUTLASTING} >/dev/null 2>&1 & exit 0");
        let mut group = Group::spawn(Command::new("sh").args(["-c", &script, "sh"]).arg(&held).stdout(Stdio::piped()).stderr(Stdio::piped())).unwrap();
        let (told, hears) = std::sync::mpsc::channel();
        let reading = held.clone();
        std::thread::spawn(move || {
            let mut pipe = std::fs::File::open(&reading).unwrap();
            told.send("opened").unwrap();
            let _ = pipe.read_to_end(&mut Vec::new());
            let _ = told.send("closed");
        });
        let opened = hears.recv_timeout(STUCK_AFTER);
        let exited = poll_until(STUCK_AFTER, || group.try_wait().unwrap().is_some());
        let refused = group.wait_with_output_reading_on(std::thread::Builder::new().stack_size(usize::MAX / 16));
        let closed = hears.recv_timeout(STUCK_AFTER);
        group.stop().unwrap();
        let _ = std::fs::remove_file(&held);
        assert_eq!((opened, exited), (Ok("opened"), true), "the shell never opened its pipe and exited");
        assert!(refused.is_err(), "a reader that cannot start is an error: {refused:?}");
        assert_eq!(closed, Ok("closed"), "what the ended shell left in its group ran on after the error was returned");
    }

    /// A group already gone is stopped without complaint: a leader that exited and was not yet reaped, and
    /// a guarded group whose process has ended and been reaped, its guard keeping the group's id its own.
    #[test]
    fn stopping_a_group_that_has_already_ended_is_no_failure() {
        let mut ended = leader("true", &[]);
        // A stop sent before the leader has exited kills it, which this would read as no end of its own.
        assert!(poll_until(STUCK_AFTER, || state_of(ended.id()).starts_with('Z')), "gave up waiting for the leader to exit");
        stop_group(&mut ended).unwrap();
        assert!(ended.try_wait().unwrap().is_some_and(|status| status.success()), "the leader ended on its own and was reaped");
        let mut group = Group::spawn(&mut Command::new("true")).unwrap();
        assert!(poll_until(STUCK_AFTER, || group.try_wait().unwrap().is_some()), "the guarded process never ended");
        group.stop().unwrap();
        group.stop().unwrap();
        assert!(!group_has_live_process(group.id()).unwrap(), "the guard went with the stop");
    }
}
