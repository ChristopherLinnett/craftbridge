//! The run under a held lock, whole, which two commands share: `cargo xtask device-lock` queues its
//! runs of one device, and `cargo xtask release-lock` refuses its second runs of one staging; both hold
//! the lock on the same terms, and those terms are written here once.
//!
//! The run belongs to the process that started the command, its caller: a run still waiting when its
//! caller has gone never starts, and one running is asked to end (`TERM` to its process group, which a
//! run's own cleanup answers) and is killed once [`GRACE`] is out, as far as `craftbridge_process::Killed`
//! says. The lock is let go only once the run has ended, so the next run never meets this one's cleanup.
//!
//! The program runs in a process group of its own whose guard kills it should this command go first,
//! however it goes, though nothing then cleans up after the run. The system lets go of the lock as such a
//! command ends, before the guard's kill has landed; on macOS that kill can miss a child a process of the
//! run forks at its instant, which then runs on until it ends by itself (`craftbridge_process::Group`); and
//! a process that has left the group, or runs as another user, is reached by no kill of it. So the lock
//! alone never says that the last run's processes have gone, and a second file does: the run's work file,
//! beside the lock ([`crate::filelock::work_beside`]), which the run makes and locks once it holds the lock
//! and hands to its program ([`crate::filelock::hand_to`]), which hands it on to what it starts. The system
//! keeps it locked until the last process that holds it has closed it or gone, however each ends, with none
//! of them listed or signalled. The work file is the runs' alone: only a run that holds the lock makes, reads
//! or removes it, and no person has a reason to. It says which run it is by the program's name, the lock
//! command's process and the time, and never by an argument, which the next run's log would repeat.
//!
//! - A run whose program ends by itself, whatever its status, removes its work file, so no run waits for what
//!   it left running, and the next one starts at once.
//! - A run cut short — this command killed or failing, its program ended by a signal, or the run asked to end
//!   since its caller had gone — leaves its work file, and the next run waits, before it starts its program,
//!   until no process holds the file. It starts then, or beside what is left, saying so, once [`LEFT_RUNNING`]
//!   is out or somebody has ended the wait by deleting the file the line about it names. That file is the
//!   wait's own, made for it in the system's temporary folder under a name no other wait has, so deleted late
//!   it takes nothing from the run that has started since; where none can be made, the line says so and the run
//!   waits all the same. The work file the last run left is gone by then, whichever it was, so what a run left
//!   holds up the runs after it only until one of them has started. A daemon is why the wait ends in a start
//!   and not in a failure: one the run started holds the work file for as long as it lives, and a failure would
//!   stop every run under the lock until somebody found it, though it has nothing to do with their work.
//!
//! So this is what a run may count on, and no more: once its program starts, no process holds the work file
//! the last run left when it was cut short, unless this run has said that one does. That tells it nothing of:
//!
//! - a process of that run that does not hold the file: one started without it, as Java, Node, Python and
//!   Apple's Foundation start theirs unless told otherwise, and `xcodebuild` a build's scripts; or one that
//!   closed it, or whose starter put another file at its descriptor, as a run under another lock does;
//! - what a run that ended by itself left running, a script among them though a signal ended a command of it,
//!   since the script then ends with a status of its own; or what outlived the wait of an earlier run, which
//!   said so;
//! - what a process the run did not start does at its asking, an app still running on the device among it;
//! - a run whose files somebody removed from the locks folder while it ran, its lock as much as its work file:
//!   the next run makes both anew, and nothing tells it of the first;
//! - a run of an older version of this command, which takes the same lock and makes no work file.
//!
//! A program that starts a daemon on purpose can close the file for it (`3>&-`), and then no run waits for
//! that daemon.
//!
//! The program is told it holds the lock by a variable naming the lock and this command's process id,
//! which a program checks against its own parent — the one fact no inherited or exported variable can
//! carry for it, so a shell that exported the variable, or a run started inside a run, holds no lock.

use crate::clock::recorded_second;
use crate::report;
use craftbridge_process::Group;
use std::fs::File;
use std::io::{BufRead, BufReader, ErrorKind, Write};
use std::os::unix::process::parent_id;
use std::path::{Path, PathBuf};
use std::process::{Command, ExitCode, ExitStatus};
use std::time::{Duration, SystemTime};

/// How often the wait for the program looks again, at the program and at the caller.
const POLL: Duration = Duration::from_millis(20);

/// How long a run whose caller has gone is given to end its own way before it is killed: a run's own
/// cleanup is a few quick calls — the device's uninstalls, a tag's `git tag -d` — each well inside it,
/// and a run past it has stopped answering.
pub(crate) const GRACE: Duration = Duration::from_secs(120);

/// How long a run waits for the processes a run cut short left running. It outlasts the longest command of a
/// run that has a bound of its own, one launch of an app on the phone (`launch_limit` in
/// `tools/ios-device-test.sh`, which a test holds this to): cut off from its run, a launch goes on testing
/// there until that bound. What still runs after this is taken for a daemon, which ends for no run. The wait
/// errs on the long side because the two mistakes cost unlike: too short, and a run starts beside the very
/// work the lock keeps it from; too long, and one run waits for a daemon once, having said at once what it
/// waits for and how to end the wait.
const LEFT_RUNNING: Duration = Duration::from_secs(2100);

/// What one lock command's locks are, all that sets it apart from the other's but what it does on a lock
/// another run holds ([`Busy`]).
pub(crate) struct Lock {
    /// The command's own name, which every line it says leads with.
    pub command: &'static str,
    /// What a lock's name names, for the refusal of a name no lock file can be named after, since one
    /// that spells a path would point the lock at another folder than the machine's.
    pub names: &'static str,
    /// How such a name is written, for the same refusal.
    pub written_as: &'static str,
    /// What the lines about a run call the thing its lock stands for, before its name ("device CB-…",
    /// "release lock CB-…").
    pub called: &'static str,
    /// The lock file a name takes in the machine's lock folder.
    pub marker: fn(&Path, &str) -> PathBuf,
    /// The variable the program runs with: `<name>:<pid>`, naming the lock and this command's process,
    /// which is the program's parent.
    pub holder: &'static str,
}

/// What a run does when another run already holds the lock.
pub(crate) enum Busy {
    /// Wait for the lock: say `said` once, before waiting, so the queue shows in the log, and if the
    /// caller goes while waiting, never start and fail with `gave_up`.
    Waits { said: String, gave_up: String },
    /// Refuse this run with `refused`, in words that name the lock: waiting would start it on facts the
    /// run it waited for has since changed.
    Refuses { refused: String },
}

/// The command itself: hold the lock of `name`, run the program under it and end as the program did, or
/// fail in the command's own words, naming what stopped the run.
pub(crate) fn run(lock: &Lock, name: &str, busy: &Busy, program: &str, arguments: &[&str]) -> ExitCode {
    match under_the_lock(lock, name, busy, program, arguments) {
        Ok(exit) => exit,
        Err(failure) => report::failed(lock.command, failure),
    }
}

/// Hold the lock, run the program under it, and end as the program did. A name no lock file can be
/// named after is refused before the locks folder is touched. The lock is taken before the program
/// starts, so a run that waits or is refused reads and writes nothing of its work meanwhile; it is held
/// whole until the program ends, its cleanup too when its caller has gone, and letting go of it is the
/// last thing this command does.
fn under_the_lock(lock: &Lock, name: &str, busy: &Busy, program: &str, arguments: &[&str]) -> Result<ExitCode, String> {
    if !crate::filelock::is_name(name) {
        return Err(format!(
            "{name} is no {} a lock can be named after: name it by {}, of letters, digits, dashes and underscores",
            lock.names, lock.written_as
        ));
    }
    let subject = format!("{} {name}", lock.called);
    let caller = parent_id();
    let marker = (lock.marker)(&crate::filelock::folder()?, name);
    let _held = match busy {
        Busy::Waits { said, gave_up } => {
            if crate::filelock::held(&marker)? {
                println!("{said}");
            }
            let held = crate::filelock::hold(&marker)?;
            if parent_id() != caller {
                return Err(gave_up.clone());
            }
            held
        }
        Busy::Refuses { refused } => crate::filelock::try_hold(&marker)?.ok_or_else(|| refused.clone())?,
    };
    let work = crate::filelock::work_beside(&marker);
    wait_out_the_last_run(&work, &subject, caller, LEFT_RUNNING, &mut |line| println!("{}: {line}", lock.command))?;
    let mut command = Command::new(program);
    command.args(arguments);
    let _working = begin(&work, &mut command)?;
    command.env(lock.holder, format!("{name}:{}", std::process::id()));
    let mut group = match Group::spawn(&mut command) {
        Ok(group) => group,
        Err(error) => {
            remove(&work)?;
            return Err(format!("could not run {program}: {error}"));
        }
    };
    let status = loop {
        if let Some(status) = ended(&mut group, program)? {
            // A program a signal ended had no end of its own: what it had started and not yet waited for runs
            // on, so its work file stays for the next run to wait on.
            if status.code().is_some() {
                remove(&work)?;
            }
            break status;
        }
        if parent_id() != caller {
            // Said to the standard error, and lost without failing should that have gone with the caller.
            let _ = writeln!(std::io::stderr(), "{}: the caller of the run for {subject} has gone: the run is asked to end", lock.command);
            break stopped(&mut group, &subject, program, GRACE)?;
        }
        std::thread::sleep(POLL);
    };
    Ok(report::exit_of(lock.command, program, status))
}

/// Wait until no process holds the work file at `work`, which a run cut short left there, then remove it; no
/// file there is a last run that ended by itself, and nothing to wait for. A run that has to wait says so
/// first, through `say`, naming the last run and a file made for this wait alone, whose deletion ends it:
/// whoever reads the line may know that what is left is no matter, as a daemon is, and needs no process found
/// or ended to say so. That file goes with the wait; a command killed while it waits leaves it to the system's
/// clearing of its temporary folder. It only ends the wait sooner, so a run that cannot make it waits as long
/// without it, a look at it that fails is no deletion, and a run that cannot remove it says so and goes on. A
/// run that starts with something left, that file deleted or `within` out, says that too. A run whose `caller`
/// goes while it waits never starts, though what it waited for has gone too by then, and leaves the work file
/// for the next run to wait on in its turn. The command waits [`LEFT_RUNNING`]; `within` is a parameter so a
/// test can outwait it, as [`stopped`]'s grace is.
fn wait_out_the_last_run(work: &Path, subject: &str, caller: u32, within: Duration, say: &mut dyn FnMut(String)) -> Result<(), String> {
    let unread = |error: std::io::Error| format!("could not read {}: {error}", work.display());
    let left = match File::open(work) {
        Ok(left) => left,
        Err(error) if error.kind() == ErrorKind::NotFound => return Ok(()),
        Err(error) => return Err(unread(error)),
    };
    if !crate::filelock::try_lock(&left).map_err(unread)? {
        let mut ran = String::new();
        BufReader::new(&left).read_line(&mut ran).map_err(unread)?;
        let running = format!("something the last run for {subject} ({}) started still runs", ran.trim_end());
        let seconds = within.as_secs();
        let waiting = std::env::temp_dir().join(crate::scratch::name("lock-wait"));
        let file = waiting.display();
        let made = File::create_new(&waiting).map(drop);
        let sooner = match &made {
            Ok(()) => format!("to start this run now, beside it, delete {file}"),
            Err(error) => format!("the file whose deletion would start this run sooner could not be made: {file}: {error}"),
        };
        say(format!("{running}: that run was cut short, so this one waits up to {seconds} seconds for it to end; {sooner}"));
        let mut gone = Ok(false);
        let mut deleted = false;
        craftbridge_process::poll_until(within, || {
            gone = crate::filelock::try_lock(&left);
            deleted = made.is_ok() && matches!(waiting.try_exists(), Ok(false));
            deleted || !matches!(gone, Ok(false)) || parent_id() != caller
        });
        if made.is_ok()
            && let Err(error) = remove(&waiting)
        {
            say(format!("the wait is over, but its file stays: {error}"));
        }
        if parent_id() != caller {
            return Err(format!("the caller of the run for {subject} went while it waited for what the last run left running, so the run never started"));
        }
        if !gone.map_err(unread)? {
            let ends = if deleted { format!("and {file} was deleted") } else { format!("after {seconds} seconds") };
            say(format!("{running} {ends}: this run starts beside it"));
        }
    }
    remove(work)
}

/// Make this run's work file at `work`, saying in it which run this is, and hand it to the program `command`
/// starts. It is written before the program starts, so whatever is left holding the file, the run that finds
/// it can say what started it. The answer is this command's own hold of the file.
fn begin(work: &Path, command: &mut Command) -> Result<File, String> {
    let program = Path::new(command.get_program()).file_name().unwrap_or_default().to_string_lossy();
    let runs = format!("{program}, process {}, begun {}\n", std::process::id(), recorded_second(SystemTime::now()));
    let mut working = crate::filelock::hold(work)?;
    working
        .write_all(runs.as_bytes())
        .and_then(|()| crate::filelock::hand_to(command, &working))
        .map_err(|error| format!("could not write {}: {error}", work.display()))?;
    Ok(working)
}

/// Remove `file`, a run's work file or a wait's own: a process that still holds a work file holds one no run
/// finds. One already gone, as when somebody ends a wait, or clears the machine's caches while a run is under
/// way, fails no run whose program passed.
fn remove(file: &Path) -> Result<(), String> {
    match std::fs::remove_file(file) {
        Err(error) if error.kind() != ErrorKind::NotFound => Err(format!("could not remove {}: {error}", file.display())),
        _ => Ok(()),
    }
}

/// The program's exit status once it has ended.
fn ended(group: &mut Group, program: &str) -> Result<Option<ExitStatus>, String> {
    group.try_wait().map_err(|error| format!("could not wait for {program}: {error}"))
}

/// Stop the run of a caller that has gone: its process group is asked to end, as a terminal's Ctrl-C asks
/// the run in its foreground, so the run's own cleanup runs while this command still holds the lock,
/// and whatever has not ended once `grace` is out is killed, which the failure reports in the stop's own
/// words. The command gives the run [`GRACE`] — the bound a real cleanup needs room for; `grace` is a
/// parameter so its test can outwait it without waiting out the bound itself.
pub(crate) fn stopped(group: &mut Group, subject: &str, program: &str, grace: Duration) -> Result<ExitStatus, String> {
    group.signal("TERM")?;
    let mut status = Ok(None);
    craftbridge_process::poll_until(grace, || {
        status = ended(group, program);
        !matches!(status, Ok(None))
    });
    if let Some(status) = status? {
        return Ok(status);
    }
    let killed = group.stop()?;
    Err(format!("the run for {subject} did not end within {} seconds of being asked, and {killed}", grace.as_secs()))
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::device_lock::LOCK as DEVICE;
    use crate::filelock::{for_device, held, hold, work_beside};
    use crate::release_lock::LOCK as RELEASE;
    use crate::scratch::{Scratch, Withheld, xtask_binary};
    use craftbridge_process::{Witness, poll_until};
    use std::io::Read;
    use std::process::{Child, ChildStdin, Stdio};
    use std::sync::mpsc;
    use std::time::Instant;

    /// How long a wait inside a test may run before the test calls it lost.
    pub(crate) const PATIENCE: Duration = Duration::from_secs(120);

    /// `cargo xtask <command> <name> -- <program> <argument>…` on the locks in `locks`, its output a pipe: a
    /// test's own name keeps every test its own lane, and the files there are the command's own to make.
    pub(crate) fn on_locks(command: &str, name: &str, program: &str, arguments: &[&str], locks: &Path) -> Command {
        let mut run = Command::new(xtask_binary());
        run.args([command, name, "--", program]).args(arguments).env("CRAFTBRIDGE_SIMULATOR_LOCKS", locks).stdout(Stdio::piped());
        run
    }

    /// `run`, started by a caller of its own, a shell that waits for it in the background as the scripts that
    /// take a lock do, and hands it its own input; what the run says on either stream comes on the caller's
    /// output, a pipe unless the test names another.
    pub(crate) fn through_a_caller(run: &Command) -> Command {
        let mut caller = Command::new("/bin/sh");
        caller.args(["-c", "exec 4<&0; \"$@\" <&4 2>&1 & wait", "sh"]).arg(run.get_program()).args(run.get_args());
        caller.envs(run.get_envs().filter_map(|(variable, value)| Some((variable, value?)))).stdout(Stdio::piped());
        caller
    }

    /// The lines a run prints, as they come: a reader thread hands each to the test, which asks for the
    /// next with a patience no test may wait out silently.
    pub(crate) fn lines_as_they_come(child: &mut Child) -> mpsc::Receiver<String> {
        let (sender, lines) = mpsc::channel();
        let pipe = child.stdout.take().unwrap();
        std::thread::spawn(move || {
            for line in BufReader::new(pipe).lines().map_while(Result::ok) {
                let _ = sender.send(line);
            }
        });
        lines
    }

    pub(crate) fn next_line(lines: &mpsc::Receiver<String>) -> String {
        lines.recv_timeout(PATIENCE).unwrap_or_else(|_| panic!("the line did not come"))
    }

    /// A repository whose configuration names a program as git's file system monitor, which git asks where it
    /// would otherwise start and ask its own daemon, and which notes that it was asked: so a test sees that a
    /// run under a lock would start that daemon, which would hold the run's work file for as long as it lives,
    /// and none is started.
    pub(crate) struct Monitored {
        pub(crate) repository: PathBuf,
        asked: PathBuf,
        /// Where the stand-ins of [`Self::read_by`] stand, and what their git answers.
        tools: PathBuf,
        changes: PathBuf,
    }

    impl Monitored {
        /// The repository, in `scratch`, holding a release's manifest with a change that is not committed.
        pub(crate) fn new(scratch: &Scratch) -> Self {
            let [repository, asked, tools, changes, monitor] = ["repository", "asked", "tools", "changes", "monitor"].map(|name| scratch.0.join(name));
            scratch.write("repository/rust/Cargo.toml", "");
            crate::git::committed(&repository);
            scratch.write("repository/rust/Cargo.toml", "# changed\n");
            scratch.program("monitor", format!("#!/bin/sh\necho asked >'{}'\nexit 1\n", asked.display()));
            let monitor = monitor.to_string_lossy();
            crate::git::output(&repository, &["config", "core.fsmonitor", &monitor]).unwrap();
            let monitored = Self { repository, asked, tools, changes };
            crate::git::output(&monitored.repository, &["-c", &format!("core.fsmonitor={monitor}"), "status", "--porcelain"]).unwrap();
            assert!(monitored.was_asked(), "git reads a tree's changes and asks no monitor, so nothing here would show a daemon");
            std::fs::remove_file(&monitored.asked).unwrap();
            monitored
        }

        pub(crate) fn was_asked(&self) -> bool {
            self.asked.exists()
        }

        /// Give `run` a stand-in for the program `tool`: a git of its own reads the repository's changes, as
        /// SwiftPM's and xcodebuild's do, and it fails, so the script that started it ends there.
        pub(crate) fn read_by(&self, tool: &str, run: &mut Command) {
            std::fs::create_dir_all(&self.tools).unwrap();
            let reads = format!("#!/bin/sh\ngit -C '{}' status --porcelain >'{}'\nexit 1\n", self.repository.display(), self.changes.display());
            craftbridge_process::write_program(&self.tools.join(tool), reads).unwrap();
            run.env("PATH", format!("{}:{}", self.tools.display(), std::env::var("PATH").unwrap()));
        }

        /// A stand-in of [`Self::read_by`] was started, its git read the changes, and it asked no monitor; `run`
        /// is what started it, for a failure to name.
        pub(crate) fn was_read_and_not_asked(&self, run: &str) {
            assert_eq!(
                std::fs::read_to_string(&self.changes).unwrap_or_default(),
                " M rust/Cargo.toml\n",
                "{run}: the tool's git did not read the tree's changes"
            );
            std::fs::remove_file(&self.changes).unwrap();
            assert!(!self.was_asked(), "{run}: a git of a tool it starts would start git's daemon");
        }
    }

    /// The names in the folder of the locks.
    fn files(locks: &Path) -> Vec<String> {
        std::fs::read_dir(locks).unwrap().map(|entry| entry.unwrap().file_name().into_string().unwrap()).collect()
    }

    /// The line that ends the process a [`leaving`] script leaves.
    const LET_GO: &str = "end";

    /// A script that leaves a process running and then ends as `ends` says. The process stands outside the
    /// run's group from its start, since `set -m` gives each background job of a shell a group of its own;
    /// `redirected` is one more redirection of it. It says `x` on the witness once it is there, answers `y` to
    /// each line it is sent, and ends, writing first that it has, once it is sent [`LET_GO`] or its input
    /// ends, as the system ends it for a test that ends early. The word is what a test ends it by, since a
    /// child another test starts can hold a copy of the input's other end for as long as that child runs.
    fn leaving(redirected: &str, ends: &str) -> String {
        format!(
            "exec 4<&0 5>\"$1\"\nset -m\n{{ printf x >&5; while read -r line <&4 && [ \"$line\" != {LET_GO} ]; do printf y >&5; done; printf gone >\"$2\"; }} >/dev/null 2>&1 {redirected} &\n{ends}\n"
        )
    }

    /// A run under a lock, and the process its program left running.
    ///
    /// That process stands for the child a process of the run forks at the instant of the guard's kill: the
    /// next run meets the same thing in both, a process of the killed run that still holds its work file and
    /// that the kill did not reach. A test that raced for that instant would lose the race most times and
    /// prove nothing then; a process that has left the group before the kill is missed by it every time.
    struct Left {
        scratch: Scratch,
        locks: PathBuf,
        /// What stands under the lock, as the command names it.
        subject: String,
        run: Child,
        lines: mpsc::Receiver<String>,
        /// The run's work file, and what the run wrote there of itself: nothing where it has ended by itself
        /// already and taken the file with it.
        work: PathBuf,
        ran: String,
        /// The input of the process left.
        input: ChildStdin,
        witness: Witness,
    }

    impl Left {
        /// The run of `lock`'s command and the name `name` of the program `script`, one of [`leaving`]'s,
        /// started as `started` makes its command, once the process it leaves has said it is there.
        fn by(lock: &Lock, name: &str, script: &str, started: fn(Command) -> Command) -> Self {
            let scratch = Scratch::new("lock-run-left");
            scratch.write("leaving", script);
            let locks = scratch.0.join("locks");
            let mut witness = Witness::at(scratch.0.join("witness")).unwrap();
            let program = program_in(&scratch);
            let arguments: Vec<&str> = program.iter().skip(1).map(String::as_str).collect();
            let mut run = started(on_locks(lock.command, name, &program[0], &arguments, &locks)).stdin(Stdio::piped()).spawn().unwrap();
            let lines = lines_as_they_come(&mut run);
            let input = run.stdin.take().unwrap();
            assert_eq!(witness.said(PATIENCE), Ok(Some(b'x')), "the run never started the process it leaves");
            let work = work_beside(&(lock.marker)(&locks, name));
            let ran = std::fs::read_to_string(&work).unwrap_or_default();
            Self { scratch, locks, subject: format!("{} {name}", lock.called), run, lines, work, ran, input, witness }
        }

        /// What a run of the device `name` left, its command killed outright.
        fn by_a_killed_run(name: &str, redirected: &str) -> Self {
            let mut left = Self::by(&DEVICE, name, &leaving(redirected, "wait"), std::convert::identity);
            left.killed();
            left
        }

        /// Kill what the test started, the run's command or the caller it was started through, by the test's own
        /// handle, and wait until the run's own processes have gone after it: each holds the run's output, and
        /// the process left does not.
        fn killed(&mut self) {
            self.run.kill().unwrap();
            self.run.wait().unwrap();
            let ended = loop {
                if let Err(ended) = self.lines.recv_timeout(PATIENCE) {
                    break ended;
                }
            };
            assert_eq!(ended, mpsc::RecvTimeoutError::Disconnected, "the program of the killed run ran on");
        }

        /// How the next run names what is left, by what the last run wrote of itself.
        fn named(&self) -> String {
            format!("something the last run for {} ({}) started still runs", self.subject, self.ran.trim_end())
        }

        /// The file whose deletion ends the next run's wait, from the `line` it says before it waits for
        /// `seconds`, which holds nothing else but the name of the `command` that says it, where one does.
        fn ended_by(&self, command: &str, line: &str, seconds: u64) -> PathBuf {
            let waits = format!(
                "{command}{}: that run was cut short, so this one waits up to {seconds} seconds for it to end; to start this run now, beside it, delete ",
                self.named()
            );
            let file = PathBuf::from(line.strip_prefix(&waits).unwrap_or_else(|| panic!("the run said {line:?}, not {waits:?} and a file")));
            assert_eq!(
                file.parent(),
                Some(std::env::temp_dir().as_path()),
                "the file stands outside the system's temporary folder, where a killed wait leaves it for good"
            );
            file
        }

        /// The process left answers, so it runs.
        fn still_runs(&mut self) {
            self.input.write_all(b"\n").unwrap();
            assert_eq!(self.witness.said(PATIENCE), Ok(Some(b'y')), "the process the run left has gone");
        }

        /// Let the process left go, and wait until it has.
        fn ends(&mut self) {
            writeln!(self.input, "{LET_GO}").unwrap();
            assert_eq!(self.witness.ended(PATIENCE), Ok(true), "the process the run left never ended");
        }

        /// The next run of `lock`'s command and the name `name`. Its program says whether it started after the
        /// process left had gone or beside it, from what that process writes as it ends, so a run that did not
        /// wait is told apart whatever the timing; then it runs until [`Self::leaves_no_work_file`] ends it.
        fn next_run(&self, lock: &Lock, name: &str) -> Command {
            let looks = "if [ -e \"$1\" ]; then echo after it; else echo beside it; fi; read -r _";
            let gone = &program_in(&self.scratch)[3];
            let mut next = on_locks(lock.command, name, "/bin/sh", &["-c", looks, "sh", gone], &self.locks);
            next.stdin(Stdio::piped());
            next
        }

        /// The next run of `lock`'s command and the name `name`, once it has said what it waits for, the lines
        /// it says after, and the file whose deletion ends its wait.
        fn next_run_waits(&mut self, lock: &Lock, name: &str) -> (Child, mpsc::Receiver<String>, PathBuf) {
            let mut next = self.next_run(lock, name).spawn().unwrap();
            let lines = lines_as_they_come(&mut next);
            let file = self.ended_by(&format!("{}: ", lock.command), &next_line(&lines), LEFT_RUNNING.as_secs());
            self.still_runs();
            (next, lines, file)
        }

        /// The run `next` of `lock`'s command, told to end, ends as its program did, and leaves no work file.
        fn leaves_no_work_file(&self, lock: &Lock, mut next: Child) {
            next.stdin.take().unwrap().write_all(b"\n").unwrap();
            assert!(next.wait().unwrap().success(), "{}: the run did not end as its program did", lock.command);
            let kept = files(&self.locks);
            assert!(kept.len() == 1 && kept[0].ends_with(".lock"), "{}: the runs left more than the lock's own file: {kept:?}", lock.command);
        }

        /// The next run of `lock`'s command and the name `name` starts its program only once the process left
        /// has gone. The file its wait named is gone too, so whoever deletes it now deletes nothing, and the
        /// run that has started keeps its own work file. The answer is that file.
        fn holds_up_the_next_run(&mut self, lock: &Lock, name: &str) -> PathBuf {
            let (next, lines, file) = self.next_run_waits(lock, name);
            self.ends();
            assert_eq!(next_line(&lines), "after it", "{}: the run started its program while a process of the last run lived", lock.command);
            let deleted = std::fs::remove_file(&file).map_err(|error| error.kind());
            assert_eq!(deleted, Err(ErrorKind::NotFound), "{}: the wait is over, and the file it named is still there to delete", lock.command);
            assert!(held(&self.work).unwrap(), "{}: the deletion took the work file of the run that has since started", lock.command);
            self.leaves_no_work_file(lock, next);
            file
        }

        /// The next run of the device `name` starts at once and says nothing, while the process left still runs.
        fn holds_up_no_run(&mut self, name: &str) {
            let mut next = on_locks("device-lock", name, "/bin/echo", &["started"], &self.locks).spawn().unwrap();
            let lines = lines_as_they_come(&mut next);
            assert_eq!(next_line(&lines), "started", "the next run had something to say before its program started");
            assert!(next.wait().unwrap().success(), "the next run did not end as its program did");
            self.still_runs();
            assert_eq!(files(&self.locks), [format!("device-{name}.lock")], "a run that ended by itself left more than the lock's own file");
        }
    }

    /// The program of a [`Left`]'s run and its arguments: the script, and where it finds the witness and writes
    /// that the process it leaves has gone.
    fn program_in(scratch: &Scratch) -> [String; 4] {
        let [script, witness, gone] = ["leaving", "witness", "gone"].map(|name| scratch.0.join(name).to_string_lossy().into_owned());
        ["/bin/bash".to_string(), script, witness, gone]
    }

    /// A run started while a process of a killed run lives waits for that process. Both commands wait so, the
    /// one whose runs queue and the one whose second run is refused.
    #[test]
    fn a_run_starts_only_once_what_a_killed_run_left_running_has_gone() {
        for (lock, name, subject) in [(&DEVICE, "CB-LEFT-1", "device CB-LEFT-1"), (&RELEASE, "9f86d081884c7d66", "release lock 9f86d081884c7d66")] {
            let mut left = Left::by(lock, name, &leaving("", "wait"), std::convert::identity);
            assert_eq!(left.subject, subject);
            left.killed();
            left.holds_up_the_next_run(lock, name);
        }
    }

    /// Whoever reads the line a waiting run says can end its wait at once by the act it names, deleting the
    /// file, and the run says what it starts beside; the process left is not touched.
    #[test]
    fn a_waiting_run_starts_at_once_when_the_file_it_names_is_deleted() {
        let mut left = Left::by_a_killed_run("CB-DELETED-1", "");
        let (next, lines, file) = left.next_run_waits(&DEVICE, "CB-DELETED-1");
        std::fs::remove_file(&file).unwrap();
        assert_eq!(next_line(&lines), format!("device-lock: {} and {} was deleted: this run starts beside it", left.named(), file.display()));
        assert_eq!(next_line(&lines), "beside it");
        left.leaves_no_work_file(&DEVICE, next);
        left.still_runs();
        left.ends();
    }

    /// The file a waiting run names ends that wait and nothing else, however late somebody deletes it: it is
    /// gone with the wait, and the next wait names another.
    #[test]
    fn the_file_a_waiting_run_names_is_that_waits_alone() {
        let named = ["CB-LATE-1", "CB-LATE-1"].map(|device| Left::by_a_killed_run(device, "").holds_up_the_next_run(&DEVICE, device));
        assert_ne!(named[0], named[1], "two waits for one device named one file");
    }

    /// A run that can make no file for its wait, its temporary folder missing or no folder at all, waits all the
    /// same and says why nothing ends the wait sooner, since the wait is what keeps the two runs' work apart.
    #[test]
    fn a_waiting_run_that_can_make_no_file_waits_all_the_same() {
        for folder in ["missing", "no-folder"] {
            let mut left = Left::by_a_killed_run("CB-NO-FILE-1", "");
            left.scratch.write("no-folder", "");
            let folder = left.scratch.0.join(folder);
            let mut next = left.next_run(&DEVICE, "CB-NO-FILE-1").env("TMPDIR", &folder).spawn().unwrap();
            let lines = lines_as_they_come(&mut next);
            let waits = format!(
                "device-lock: {}: that run was cut short, so this one waits up to {} seconds for it to end; the file whose deletion would start this run sooner could not be made: {}/",
                left.named(),
                LEFT_RUNNING.as_secs(),
                folder.display()
            );
            let line = next_line(&lines);
            assert!(line.starts_with(&waits), "the run said {line:?}, not {waits:?} and why");
            left.still_runs();
            left.ends();
            assert_eq!(next_line(&lines), "after it", "the run started its program while a process of the last run lived");
            left.leaves_no_work_file(&DEVICE, next);
        }
    }

    /// A waiting run that can no longer reach its wait's file, here in a folder nobody may search, takes that for
    /// no deletion: it waits on. It starts once what it waits for has gone, though it cannot remove the file
    /// then, and says that the file stays.
    #[test]
    fn a_waiting_run_that_can_no_longer_reach_its_file_waits_on_and_then_starts() {
        let mut left = Left::by_a_killed_run("CB-UNSEEN-1", "");
        left.scratch.mkdir("tmp");
        let folder = left.scratch.0.join("tmp");
        let stays = format!("device-lock: the wait is over, but its file stays: could not remove {}/", folder.display());
        let mut next = left.next_run(&DEVICE, "CB-UNSEEN-1").env("TMPDIR", &folder).spawn().unwrap();
        let lines = lines_as_they_come(&mut next);
        assert!(next_line(&lines).contains(&format!(" delete {}/", folder.display())), "the run named no file in its temporary folder");
        let _unseen = Withheld::new(folder, 0o600);
        assert_eq!(lines.recv_timeout(Duration::from_secs(1)), Err(mpsc::RecvTimeoutError::Timeout), "the run ended its wait on a look that failed");
        left.ends();
        let line = next_line(&lines);
        assert!(line.starts_with(&stays), "the run said {line:?}, not {stays:?} and why");
        assert_eq!(next_line(&lines), "after it", "the run did not start once what it waited for had gone");
        left.leaves_no_work_file(&DEVICE, next);
    }

    /// A run is known to the next one by its program's name, its command's process and the second it began. No
    /// argument it was given is in a file of the locks folder, nor in the line the next run says, which
    /// [`Left::ended_by`] reads whole.
    #[test]
    fn no_argument_of_a_run_is_in_the_locks_folder_or_in_the_next_runs_words() {
        let now = || recorded_second(SystemTime::now());
        let earliest = now();
        let mut left = Left::by(&DEVICE, "CB-ARGUMENT-1", &leaving("", "wait"), std::convert::identity);
        let latest = now();
        let begun = left.ran.strip_prefix(&format!("bash, process {}, begun ", left.run.id())).and_then(|rest| rest.strip_suffix('\n'));
        assert!(begun.is_some_and(|begun| (earliest.as_str()..=latest.as_str()).contains(&begun)), "the run is known as {:?}", left.ran);
        for file in files(&left.locks) {
            let holds = std::fs::read_to_string(left.locks.join(&file)).unwrap();
            for argument in &program_in(&left.scratch)[1..] {
                assert!(!holds.contains(argument), "{file} holds {argument}, an argument of the run: {holds}");
            }
        }
        left.killed();
        left.holds_up_the_next_run(&DEVICE, "CB-ARGUMENT-1");
    }

    /// No git below a script that a run under a lock starts would start git's daemon, though each such script
    /// drops git's variables as it starts. Each of them, the native library's two builders, the host command
    /// line's and the check of an AAR's libraries that Gradle starts, runs here by its own lines up to the first
    /// tool it starts, which stands for the tools after it. What starts it here is a shell that has called
    /// `craftbridge_start_no_git_monitor`, as `tools/ios-device-test.sh` and `tools/release.sh` have by then. A
    /// script this list does not hold is held to the order that makes this so by `crate::early_pipes`'s tests.
    #[test]
    fn no_script_a_run_under_a_lock_starts_would_start_a_daemon_of_gits() {
        let scratch = Scratch::new("lock-run-monitor");
        let monitored = Monitored::new(&scratch);
        scratch.mkdir("tmp");
        for script in ["build-xcframework.sh --keep-bindings", "build-android.sh --keep-bindings", "answers.sh", "aar-native-libraries.sh effects none.aar"] {
            let mut run = Command::new("bash");
            run.args(["-c", &format!("source tools/env.sh && craftbridge_start_no_git_monitor && exec bash tools/{script}")]);
            run.current_dir(crate::repo_root()).env("TMPDIR", scratch.0.join("tmp"));
            monitored.read_by("cargo", &mut run);
            let ended = run.output().unwrap();
            assert_eq!(ended.status.code(), Some(1), "{script} did not end at its first tool: {ended:?}");
            monitored.was_read_and_not_asked(script);
        }
    }

    /// A run whose program a signal ended was cut short too, and what it left running is waited for. The
    /// system itself ends the program here, for writing to a pipe nobody reads any more, since only the
    /// command holds a handle its program could be ended by. That signal is the one std puts back to its
    /// default in every program it starts, whatever a program above this test did with it, and it leaves no
    /// core file on any system.
    #[test]
    fn what_a_run_a_signal_ended_left_running_is_waited_for() {
        let unread = leaving("", "exec 6> >(:)\nwhile printf x >&6; do :; done");
        let mut left = Left::by(&DEVICE, "CB-SIGNAL-1", &unread, |mut run| {
            run.stderr(Stdio::piped());
            run
        });
        assert_eq!(left.run.wait().unwrap().code(), Some(1), "a program a signal ended is a failed run");
        let mut said = String::new();
        left.run.stderr.take().unwrap().read_to_string(&mut said).unwrap();
        assert!(said.starts_with("cargo xtask device-lock: /bin/bash was ended by signal: 13 "), "{said}");
        left.holds_up_the_next_run(&DEVICE, "CB-SIGNAL-1");
    }

    /// The wait outlasts the longest one launch of an app may go on working on the phone after its run was cut
    /// short, by the limit the device runner itself gives a launch.
    #[test]
    fn the_wait_for_what_is_left_outlasts_the_longest_launch_on_the_phone() {
        let runner = std::fs::read_to_string(crate::repo_root().join("tools/ios-device-test.sh")).unwrap();
        let limits: Vec<u64> = runner.lines().filter_map(|line| line.strip_prefix("launch_limit=")).map(|limit| limit.parse().unwrap()).collect();
        assert_eq!(limits.len(), 1, "the runner sets the limit of a launch in one place");
        assert!(LEFT_RUNNING > Duration::from_secs(limits[0]), "a run starts beside a launch of {} seconds after {LEFT_RUNNING:?}", limits[0]);
    }

    /// A daemon a killed run started, which ends for no run, holds the next one up for the bound and no
    /// longer, and that run says what it starts beside; the runs after it wait for nothing.
    #[test]
    fn a_daemon_a_killed_run_started_holds_up_one_run_and_only_for_the_bound() {
        let mut left = Left::by_a_killed_run("CB-DAEMON-1", "");
        let within = Duration::from_secs(1);
        let mut said = Vec::new();
        let asked = Instant::now();
        wait_out_the_last_run(&left.work, &left.subject, parent_id(), within, &mut |line| said.push(line)).unwrap();
        // The bound given is the bound waited; the upper margin is a hang guard for a slow machine, far below the
        // bound the command itself waits.
        let waited = asked.elapsed();
        assert!(waited >= within && waited < within + Duration::from_secs(60), "the run waited {waited:?} for what never ends");
        assert!(!left.ended_by("", &said[0], 1).exists(), "the wait is over, and the file it named is still there");
        assert_eq!(said[1..], [format!("{} after 1 seconds: this run starts beside it", left.named())]);
        left.still_runs();
        left.holds_up_no_run("CB-DAEMON-1");
        left.ends();
    }

    /// A daemon started with the work file closed for it holds up no run, though the run that started it was
    /// killed: the file is free once the run's own processes have gone.
    #[test]
    fn a_daemon_started_without_the_work_file_holds_up_no_run() {
        let mut left = Left::by_a_killed_run("CB-CLOSED-1", "3>&-");
        assert!(poll_until(PATIENCE, || !held(&left.work).unwrap()), "the work file is held by a process it was closed for");
        left.holds_up_no_run("CB-CLOSED-1");
        left.ends();
    }

    /// A run whose program ends by itself, passed or failed, leaves no work file, so nothing it left running, a
    /// daemon among them, holds up the next run. The last status is what a shell ends with for a command of its
    /// own that a signal ended, 128 and the signal's number, and the shell has ended by itself.
    #[test]
    fn what_a_run_that_ended_by_itself_left_running_holds_up_no_run() {
        for status in [0, 7, 141] {
            let mut left = Left::by(&DEVICE, "CB-ENDED-1", &leaving("", &format!("exit {status}")), std::convert::identity);
            assert_eq!(left.run.wait().unwrap().code(), Some(status), "the run did not end as its program did");
            left.holds_up_no_run("CB-ENDED-1");
            left.ends();
        }
    }

    /// A run asked to end since its caller had gone is one cut short too: what it leaves running is waited for.
    /// And a run whose own caller goes while it waits never starts, and leaves the work file to the run after
    /// it, which has the same process to wait for.
    #[test]
    fn a_run_asked_to_end_is_waited_for_and_a_waiting_run_whose_caller_goes_never_starts() {
        let mut left = Left::by(&DEVICE, "CB-ASKED-1", &leaving("", "wait"), |run| through_a_caller(&run));
        left.killed();
        let ran = left.scratch.0.join("ran");
        let mut caller = through_a_caller(&on_locks("device-lock", "CB-ASKED-1", "/usr/bin/touch", &[&ran.to_string_lossy()], &left.locks)).spawn().unwrap();
        let lines = lines_as_they_come(&mut caller);
        let file = left.ended_by("device-lock: ", &next_line(&lines), LEFT_RUNNING.as_secs());
        caller.kill().unwrap();
        caller.wait().unwrap();
        let gave_up = "the caller of the run for device CB-ASKED-1 went while it waited for what the last run left running, so the run never started";
        assert_eq!(next_line(&lines), format!("cargo xtask device-lock: {gave_up}"));
        assert_eq!(lines.recv_timeout(PATIENCE), Err(mpsc::RecvTimeoutError::Disconnected), "the run went on after it gave up");
        assert!(!ran.exists(), "the run of a caller that had gone was started");
        assert!(!file.exists(), "the run that never started left the file its wait named");
        assert!(held(&left.work).unwrap(), "the run that never started took the work file with it");
        left.ends();
    }

    /// A caller that goes in the moment the wait ends is seen all the same: the run never starts, and leaves the
    /// work file. The one place that says what the run waits for lets go of the file here, and sees that it is
    /// free, since a child another test starts can hold a copy of it for a moment, so the wait's first look
    /// finds it free; and this test's own id stands for a caller that has gone, being no parent of it.
    #[test]
    fn a_waiting_run_whose_caller_goes_as_the_wait_ends_never_starts() {
        let scratch = Scratch::new("lock-run-both");
        let work = scratch.0.join("CB-BOTH-1.work");
        let mut left = Some(hold(&work).unwrap());
        let waited = wait_out_the_last_run(&work, "device CB-BOTH-1", std::process::id(), PATIENCE, &mut |_| {
            drop(left.take());
            assert!(poll_until(PATIENCE, || !held(&work).unwrap()), "the work file is held though its holder let go");
        });
        let gave_up = "the caller of the run for device CB-BOTH-1 went while it waited for what the last run left running, so the run never started";
        assert_eq!(waited, Err(gave_up.to_string()));
        assert!(work.exists(), "the run that never started took the work file with it");
    }

    /// A program that cannot start leaves no work file, and a locks folder cleared while its run is under way
    /// fails no run: the run ends as its program did.
    #[test]
    fn a_program_that_cannot_start_and_a_cleared_folder_leave_no_work_file_and_no_failure_of_their_own() {
        let scratch = Scratch::new("lock-run-files");
        let locks = scratch.0.join("locks");
        let missing = "/craftbridge-no-such-program";
        let refused = on_locks("device-lock", "CB-FILES-1", missing, &[], &locks).stderr(Stdio::piped()).output().unwrap();
        assert!(String::from_utf8_lossy(&refused.stderr).starts_with(&format!("cargo xtask device-lock: could not run {missing}: ")), "{refused:?}");
        assert_eq!(files(&locks), ["device-CB-FILES-1.lock"], "a program that never started left a work file");
        let clears =
            on_locks("device-lock", "CB-FILES-1", "/bin/sh", &["-c", "rm -r \"$1\"; exit 7", "sh", &locks.to_string_lossy()], &locks).output().unwrap();
        assert_eq!(clears.status.code(), Some(7), "the run did not end as its program did: {clears:?}");
    }

    /// A run that waits its turn, or is refused it, leaves the work file of the run that holds the lock as it
    /// stands: here one nobody has locked, as it is for the moment before that run locks it, which a run that
    /// looked before it held the lock would take for one left behind and remove.
    #[test]
    fn a_run_without_the_lock_leaves_the_work_file_alone() {
        let scratch = Scratch::new("lock-run-turns");
        let locks = scratch.0.join("locks");
        scratch.mkdir("locks");
        for (command, name, marker) in [
            ("device-lock", "CB-TURNS-1", for_device(&locks, "CB-TURNS-1")),
            ("release-lock", "9f86d081884c7d67", crate::filelock::for_release(&locks, "9f86d081884c7d67")),
        ] {
            let holding = hold(&marker).unwrap();
            let work = work_beside(&marker);
            std::fs::write(&work, "").unwrap();
            let mut run = on_locks(command, name, "/bin/echo", &["started"], &locks).stderr(Stdio::null()).spawn().unwrap();
            let lines = lines_as_they_come(&mut run);
            if command == "device-lock" {
                assert!(next_line(&lines).contains("the run waits for device CB-TURNS-1"), "the run did not wait its turn");
            } else {
                assert!(!run.wait().unwrap().success(), "the second run was not refused");
            }
            assert!(work.exists(), "{command}: a run that held no lock removed the work file of the run that does");
            drop(holding);
            run.wait().unwrap();
        }
    }
}
