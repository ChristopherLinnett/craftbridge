//! The iPhone simulator the Swift Testing suite runs on: `cargo xtask simulator -- <program> <argument>…`
//! runs the program with every `{simulator}` in its arguments replaced by the id of one of the machine's
//! own iPhone simulators, and exits as the program does.
//!
//! The simulators are the machine's, shared by every run on it — another worktree's gate, a developer's or
//! an agent's own test run — so nothing here creates, deletes, erases or renames one. A run takes one that
//! is running already when one is free, and boots one only when none is: the newest iOS runtime's, so the
//! choice never rests on the order `simctl` happens to list its runtimes in. It keeps off a simulator a test
//! of a run outside the lock runs in: such a run boots its destination itself and shuts down what it booted
//! when it ends, and nothing holding a lock can wait that out. The run says which it did and why: it takes
//! another available iPhone of the used one's runtime, booting it under its own lock as it boots one it
//! found stopped, or, when the machine has no other of that runtime free, waits for the run using it to end
//! and chooses again.
//!
//! Runs of this command take turns through the system's file locks in `CRAFTBRIDGE_SIMULATOR_LOCKS`
//! (`tools/env.sh`), which the system lets go however a run ends. A run hands its lock to the program it
//! starts, as a descriptor above that program's three streams — descriptor 3: a file crosses the exec in
//! a stream slot or through nothing safe else, every stream slot is spoken for, and 3 is the first number
//! none is — so a program still running when its run was killed holds the lock with it, and the next run
//! of the suite waits for that program as it would have waited for the run. The program's input stays its
//! caller's own: what a program run through this command reads, it reads from whoever ran the command. A
//! run holds one simulator's lock whole
//! while its program runs on it, so two runs never test on one simulator together, and the run on it
//! decides alone whether to shut down one it booted: a program may write into the simulator's own data
//! folder, which is every run's on that simulator — a Swift package's tests do, as their app sandbox,
//! unless given one of their own, as the `swift_test` stage gives them — and the engine's export journal
//! there lets one process hold it at a time. A run that finds its chosen simulator held waits for its
//! turn; what it looked at before waiting is stale once the lock is its own — the simulator may have been
//! booted, tested on and shut down meanwhile — so it looks at the state again under the lock, and boots a
//! simulator it finds stopped itself.
//!
//! A run shuts down only a boot it claims, and only once its looks find no test of another run in it. It
//! claims the boot `simctl` records (`lastBootedAt`) within the whole seconds of a call of its own that
//! booted the simulator under its lock — its `boot` of a simulator it found stopped, or the `bootstatus -b`
//! that waits for the boot to finish, which boots again a simulator found down just before it; a call that
//! could not start booted nothing, and claims nothing — or the boot the lock file hands it, which a run of
//! this command claimed so and did not shut down. The lock folder is the machine's, shared by every
//! checkout on it, and the runner of an older checkout names the boot it hands on by the one second
//! `simctl` recorded it in (`booted at <second>`): that line is a claim of that one second. A claim handed
//! on is kept while the boot found has no `lastBootedAt` yet, since that boot may be the one it names, and
//! a claim decides a shutdown only by naming the boot the simulator runs. Any other boot is left running.
//! The lock file says what a run claims once the call that makes the claim returns, before the run asks
//! the machine anything more, so a run killed after that hands its claim on as one that ends does. However
//! a run's turn ends — its program run, or a step before it failed — it gives the simulator back in one
//! place: it hands its claim on in the lock file, and, when it claims a boot, looks at the simulator's
//! state, asks the launchd of a simulator that runs whether a test of another run runs in it, then looks
//! once more at the boot the simulator runs, and shuts it down only when that is the claimed boot; a
//! simulator that runs no boot ends the turn there, and any other boot is left running. A claim ends with
//! its boot: a give-back that finds the simulator running no boot, or shuts down the boot its claim names,
//! writes the file back handing on none — a boot standing in the simulator after either is whoever made it
//! then's, whatever second it stands in.
//!
//! What the command reads is what the runs and the simulators themselves say, and nothing else about the
//! machine: the lock files of the paragraphs above, the state `simctl list --json` keeps — which runtimes
//! are iOS's and available, which device types are iPhones (the runtime's own `productFamily`), each
//! device's state, and the boot it records while it runs (`lastBootedAt`) — and, of a running simulator
//! alone, the jobs its own launchd reports. That is how a test of another run shows: a Swift package's
//! tests run in Xcode's test runner, `xctest`, a job of the device's own launchd. The one question about
//! it is asked of that simulator alone — `xcrun simctl spawn <udid> launchctl list` reaches one named
//! device's own launchd, never the machine's — and `launchctl list` has no other form than its table of
//! jobs, a pid or `-`, a status and a label, which is what is read of it. The command starts no listing
//! of the machine's processes: it never asks the machine which processes it holds, only a simulator,
//! through `simctl`, what it runs.
//!
//! What that leaves unseen, and open, is said here once. A run started by hand outside the lock is seen
//! only while a test of it runs inside a running simulator. It is not seen naming a simulator in its
//! arguments at all — not before its tests start, not after they end and before its `xcodebuild` shuts
//! down what it booted, and not while the simulator it named is still shut — and a run naming its
//! destination by device name, not id, is no better seen: a name belongs to no one simulator, so no rule
//! can tell that such a run would take this one, or has. In the moments no test of it shows, such a run
//! may boot and shut down a simulator under a suite already running on it, and a run of this command may
//! shut down its own boot under such a run; either fails the other's tests. Beside those moments, two stand
//! open that no `simctl` look can close, because `simctl` names a boot only by its record and acts on a
//! simulator only by its id. `lastBootedAt` keeps whole seconds, so a hand that ends a run's boot and boots
//! the simulator again within the seconds of the run's own call, or boots it while the run's `bootstatus
//! -b` waits, makes a boot no look can tell from the call's own, and the run claims it. And `simctl
//! shutdown` names the simulator, never a boot, so a hand that replaces the boot between the give-back's
//! look and the shutdown has its own boot shut down. A boot of the run's own that its claim does not name
//! — one `simctl` has not timed yet, whose claim stays handed on for a later run to match once it is, one
//! `bootstatus -b` made after the look before it found the simulator still running, one made by a `boot`
//! whose answer the run could not read, or one whose run was killed before the call that made it returned
//! — falls the safe way: it is left running. What holds whatever runs outside the lock: a run never takes
//! and never shuts down a simulator another run of this command holds the lock for, and asks for a
//! shutdown only once its last looks found no test of another run in the simulator and then the boot it
//! claims running.

use command_fds::{CommandFdExt, FdMapping};
use serde_json::Value;
use std::fs::File;
use std::os::fd::{OwnedFd, RawFd};
use std::path::Path;
use std::process::{Command, ExitCode, ExitStatus, Output, Stdio};

/// What a program's arguments say where the simulator's id goes.
const PLACEHOLDER: &str = "{simulator}";

/// Where the lock of a run stands inside the program it starts: the first descriptor above the three
/// streams. A file crosses the exec into a program in a stream slot or through a descriptor mapping, and
/// every stream is spoken for — the program's outputs are the gate's, its input the caller's — so the
/// lock rides on a mapping at 3, the first number no stream sits on.
const LOCK_DESCRIPTOR: RawFd = 3;

/// What the machine is told when it holds no iPhone simulator the suite could run on: `where_to_run`
/// says it, finding nothing to take and no run to wait for.
const NO_IPHONE: &str = "no iPhone simulator is available to run the Swift suite on: install the runtime with xcodebuild -downloadPlatform iOS and create a device with xcrun simctl create";

/// What a tool that started answered: its whole output, or the failure to read it or to wait for it,
/// which leaves the tool free to have done whatever it does.
type Answer = Result<Output, std::io::Error>;

/// Every program a run of this command starts, started through this seam and nowhere else: production
/// starts the `xcrun` of the machine's Xcode and the program the run was given; a test's stand-in starts
/// nothing, answers from the listing and the job table the test wrote into it, and keeps a line for every
/// program it was asked to start — so a test holds what the command really starts, among it that no
/// program of it lists the machine's processes, which is what the module's doc promises. `Send + Sync`
/// so a test can drive a run of the decision on a thread of its own while it holds another run's lock.
trait Machine: Send + Sync {
    /// Start `program` with `arguments` and give its whole answer: what it printed on each of its
    /// streams, and how it ended. The one place a tool is started for what it answers; the answer is read
    /// whole, so what a tool prints beyond what the decision reads is left unread — `simctl`'s boot
    /// progress among it — and only its exit stands in the failure's words. `Err` only when the tool
    /// could not start at all, which `Command::spawn` alone answers: such a tool did nothing. Once it has
    /// started, what follows is its `Answer`, a failure to read it among it.
    fn start(&self, program: &str, arguments: &[&str]) -> Result<Answer, std::io::Error>;

    /// Start the program the run was given, sharing this command's own output streams with it — its output
    /// is the gate's output, and a test program that filled a pipe nobody read would hang the wait on it —
    /// with `lock`, the simulator lock this run holds, mapped into the program onto `LOCK_DESCRIPTOR`, and
    /// give how it ended. A mapping is the one safe way a file crosses the exec beside a stream slot: the
    /// descriptor it lays down holds the same lock as the file it was mapped from and carries no
    /// close-on-exec mark, so a program that outlives a killed run holds the lock while it runs. The
    /// program's input stays its caller's — no lock rides in a stream the caller can write to, and the lock
    /// file is opened for writing only, so nothing of a run reaches a program that reads its input.
    /// Nothing else of this run's descriptors crosses: the `simctl`s of `start` keep their own nulled input.
    fn run_program(&self, program: &str, arguments: &[String], lock: &File) -> Result<ExitStatus, std::io::Error>;

    /// `simctl`'s whole listing, as its JSON.
    fn listing(&self) -> Result<Value, String> {
        let output = self.start("xcrun", &["simctl", "list", "--json"]).flatten().map_err(|error| format!("could not run xcrun simctl list: {error}"))?;
        if !output.status.success() {
            return Err(format!("xcrun simctl list --json failed ({})", output.status));
        }
        serde_json::from_slice(&output.stdout).map_err(|error| format!("xcrun simctl list --json printed no JSON: {error}"))
    }

    /// When the simulator with this id was booted, as the listing says it now, while it runs: `None`
    /// when it does not.
    fn booted_now(&self, udid: &str) -> Result<Option<String>, String> {
        Ok(booted_at(&self.listing()?, udid))
    }

    /// Boot the simulator: `true` when this run booted it, and `false` when another run booted it first,
    /// which is no failure of the boot, since the simulator runs. Only a run that takes no lock can do
    /// that, an `xcodebuild` booting its destination, so that boot is that run's.
    fn boot(&self, device: &Device) -> Result<bool, String> {
        let output = self.start("xcrun", &["simctl", "boot", &device.udid]).flatten().map_err(|error| format!("could not run xcrun simctl boot: {error}"))?;
        if output.status.success() {
            return Ok(true);
        }
        if self.booted_now(&device.udid)?.is_some() {
            return Ok(false);
        }
        Err(format!("the iPhone simulator {} ({}) would not boot: {}", device.name, device.udid, String::from_utf8_lossy(&output.stderr).trim()))
    }

    /// Wait until the simulator has finished booting: a test run on one still starting fails. `simctl
    /// bootstatus -b` boots a simulator that went down meanwhile again, so a call that started may have
    /// booted it, whatever it answers: the outer `Err` is a call that could not start, which booted
    /// nothing, and the inner result is what a call that started answered.
    fn wait_until_booted(&self, device: &Device) -> Result<Result<(), String>, String> {
        let could_not_run = |error: std::io::Error| format!("could not run xcrun simctl bootstatus: {error}");
        let answer = self.start("xcrun", &["simctl", "bootstatus", &device.udid, "-b"]).map_err(could_not_run)?;
        Ok(answer.map_err(could_not_run).and_then(|output| {
            if output.status.success() { Ok(()) } else { Err(format!("the iPhone simulator {} ({}) did not finish booting", device.name, device.udid)) }
        }))
    }

    /// Shut the simulator down. A simulator that stopped between the look that asked for this and its
    /// answer — one that went down on its own, or a hand-started run ending and shutting down what it
    /// booted — is shut down already: `simctl` refuses a shutdown of a simulator that does not run, and
    /// its refusal of such a device is no failure of the run's, which wanted the same end. A simulator
    /// that runs after a refused call is a boot the run could not undo, and stands as a failure.
    fn shutdown(&self, device: &Device) -> Result<(), String> {
        let output =
            self.start("xcrun", &["simctl", "shutdown", &device.udid]).flatten().map_err(|error| format!("could not run xcrun simctl shutdown: {error}"))?;
        if output.status.success() {
            return Ok(());
        }
        if self.booted_now(&device.udid)?.is_none() {
            return Ok(());
        }
        Err(format!("the iPhone simulator {} ({}), which a run of the suite booted, would not shut down", device.name, device.udid))
    }

    /// The tests running in the simulator, by their launchd jobs — the one look inside a simulator, asked
    /// of that simulator alone through `simctl spawn`, which reaches no process of the machine and no
    /// other simulator's. A simulator seen running may have gone down since, shut down by whoever booted
    /// it — an `xcodebuild` ending does — and its launchd answers nothing while it shuts down or once it
    /// has: no test runs in it then, which is all this asks, so that answer is no failure of the look.
    fn tests_running(&self, device: &Device) -> Result<Vec<String>, String> {
        let output = self
            .start("xcrun", &["simctl", "spawn", &device.udid, "launchctl", "list"])
            .flatten()
            .map_err(|error| format!("could not ask the iPhone simulator {} ({}) what it runs: {error}", device.name, device.udid))?;
        if output.status.success() {
            return Ok(test_jobs(&String::from_utf8_lossy(&output.stdout)));
        }
        if self.booted_now(&device.udid)?.is_none() {
            return Ok(Vec::new());
        }
        Err(format!(
            "could not ask the iPhone simulator {} ({}) what it runs: launchctl list failed ({}): {}",
            device.name,
            device.udid,
            output.status,
            String::from_utf8_lossy(&output.stderr).trim()
        ))
    }
}

/// The machine as it is: the `xcrun` of the Xcode this run's `PATH` finds answers its questions, and the
/// program it was given runs as a process of its own.
struct Simctl;

impl Machine for Simctl {
    fn start(&self, program: &str, arguments: &[&str]) -> Result<Answer, std::io::Error> {
        // The streams `Command::output` sets, through `spawn`, which alone fails for a program that never
        // started: `output` gives that failure and a failure to read a started program's answer alike.
        let started = Command::new(program).args(arguments).stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped()).spawn()?;
        Ok(started.wait_with_output())
    }

    fn run_program(&self, program: &str, arguments: &[String], lock: &File) -> Result<ExitStatus, std::io::Error> {
        // The lock rides on `LOCK_DESCRIPTOR`, above the streams: the dup a mapping lays down crosses the
        // exec holding the same lock as the file it was mapped from and carries no close-on-exec mark —
        // the mark sits on this run's own copy, which std put there when the file was opened — and a
        // mapping is the only safe way to lay a file anywhere but a stream: the wider hook, `pre_exec`, is
        // unsafe, which no host tool of this repository writes. The input stays the caller's own. A
        // mapping collides only when two are given for one child descriptor, and this is the one mapping.
        let mut command = Command::new(program);
        command.args(arguments).stdin(Stdio::inherit());
        let mapping = FdMapping { parent_fd: OwnedFd::from(lock.try_clone()?), child_fd: LOCK_DESCRIPTOR };
        command.fd_mappings(vec![mapping]).map_err(std::io::Error::other)?;
        command.status()
    }
}

/// A boot a run may call its own, and so shut down: the one `simctl` records (`lastBootedAt`) within the
/// whole seconds `from` through `through` of a call that booted the simulator under a run's lock, or in
/// the one second a lock file names it by. The module's doc says why a boot is named by those seconds,
/// and what they leave open.
#[derive(Clone, Debug, PartialEq)]
struct Claim {
    from: String,
    through: String,
}

impl Claim {
    /// Make `call`, one of this run's own calls that may boot the simulator, and give what it answered with
    /// the claim of what it may have booted: the whole seconds it ran in, read off the run's own clock on
    /// either side of it, whatever it answered — so no look made after the call stands between the call's
    /// boot and its claim, and a look that fails there loses nothing. The caller drops the claim of a call
    /// that cannot have booted the simulator: one that could not start, or a `boot` that failed.
    fn of_call<T>(call: impl FnOnce() -> T) -> (T, Claim) {
        let from = recorded_second(std::time::SystemTime::now());
        let answered = call();
        (answered, Claim { from, through: recorded_second(std::time::SystemTime::now()) })
    }

    /// Whether `at`, a boot as the listing records it, is the boot this claims.
    fn names(&self, at: &str) -> bool {
        recorded_in(at, &self.from, &self.through)
    }
}

/// The lock file's words for what a run claims, read back by `handed_on`: none when it claims nothing.
fn said_of(claim: Option<&Claim>) -> String {
    claim.map(|claim| format!("booted between {} and {}\n", claim.from, claim.through)).unwrap_or_default()
}

/// The claim a lock file's words hand on, `None` when they hand none. The lock folder is the machine's,
/// and the runner of an older checkout writes the boot it hands on as the one second `simctl` recorded it
/// in, `booted at <second>`: a claim of that one second, which the boot found must match as any claim's.
fn handed_on(said: &str) -> Option<Claim> {
    let said = said.strip_suffix('\n')?;
    if let Some(at) = said.strip_prefix("booted at ") {
        return Some(Claim { from: at.to_string(), through: at.to_string() });
    }
    let (from, through) = said.strip_prefix("booted between ")?.split_once(" and ")?;
    Some(Claim { from: from.to_string(), through: through.to_string() })
}

/// Say in the simulator's lock file what this run claims, for the run that takes the simulator after it.
fn hand_on(marker: &Path, claim: Option<&Claim>) -> Result<(), String> {
    std::fs::write(marker, said_of(claim)).map_err(|error| format!("could not write {}: {error}", marker.display()))
}

/// One of the machine's iPhone simulators, as `simctl` lists it.
#[derive(Clone, Debug, PartialEq)]
struct Device {
    udid: String,
    name: String,
    running: bool,
}

/// `cargo xtask simulator -- <program> <argument>…`.
pub(crate) fn run(arguments: &[&str]) -> ExitCode {
    match naming_the_simulator(arguments).and_then(|(program, arguments)| on_simulator(&Simctl, &crate::filelock::folder()?, program, arguments)) {
        Ok(exit) => exit,
        Err(failure) => crate::report::failed("simulator", failure),
    }
}

/// The program and its arguments, refused unless an argument names the simulator: a program that names it
/// nowhere would run wherever it chose, beside the simulator this run holds and the others take turns on.
fn naming_the_simulator<'a>(arguments: &'a [&'a str]) -> Result<(&'a str, &'a [&'a str]), String> {
    arguments
        .split_first()
        .filter(|(_, arguments)| arguments.iter().any(|argument| argument.contains(PLACEHOLDER)))
        .map(|(program, arguments)| (*program, arguments))
        .ok_or_else(|| format!("names no program to run with {PLACEHOLDER} where the simulator's id goes: cargo xtask simulator -- <program> <argument>…"))
}

/// Take a simulator, run the program on it, and give the simulator back. The give-back follows however the
/// turn ends — a readiness that failed and a program that could not start among it — with the claim as the
/// turn left it, so a run that booted one never leaves it running for want of a program. `machine` is the
/// seam every program this starts goes through, and `locks` the folder of the locks of the module's doc —
/// production takes both from the machine it stands on; a test brings its own.
fn on_simulator(machine: &dyn Machine, locks: &Path, program: &str, arguments: &[&str]) -> Result<ExitCode, String> {
    let (device, mut claim, using) = take(machine, locks)?;
    let marker = crate::filelock::for_id(locks, &device.udid);
    let ran = ready(machine, &marker, &device, &mut claim).and_then(|()| {
        println!("simulator: the suite runs on {} ({})", device.name, device.udid);
        machine.run_program(program, &with_simulator(arguments, &device.udid), &using).map_err(|error| format!("could not run {program}: {error}"))
    });
    let left = give_back(machine, &marker, &device, claim.as_ref(), using);
    let status = ran?;
    left?;
    Ok(crate::report::exit_of("simulator", program, status))
}

/// The simulator to run on, held whole so that this run is alone on it, with what this run claims of its
/// boot: `where_to_run` says which the listing offers and what to make of a simulator a run outside the
/// lock is using — another of its runtime to boot, or the wait for that run to end — and the simulator's
/// lock, which waits out any run whose program is still testing, says when it is this run's turn. Another
/// run may have booted, tested on and shut down a listed running simulator while this one looked or
/// waited, so under the lock the state is looked at again, and the lock file read for the claim it hands
/// on: a simulator a run outside the lock has taken in the meantime is passed over for that look to place.
fn take(machine: &dyn Machine, locks: &Path) -> Result<(Device, Option<Claim>, File), String> {
    // The one look of a run outside the lock using a simulator, the one `give_back` reads too: a run of
    // this command is never on a simulator without holding its lock, so while the lock is held the
    // simulator is another run's own, and this answers nothing of it.
    let used = |device: &Device| -> Result<Option<String>, String> {
        if crate::filelock::held(&crate::filelock::for_id(locks, &device.udid))? {
            return Ok(None);
        }
        used_outside_the_lock(machine, device, device.running)
    };
    loop {
        let device = match where_to_run(&iphones(&machine.listing()?), &used)? {
            Choice::Take { device, instead_of: Some((busy, because)) } => {
                println!("{}", said_taking_instead(&device, &busy, &because));
                device
            }
            Choice::Take { device, instead_of: None } => device,
            Choice::Wait { device, because } => {
                println!("{}", said_waiting(&device, &because));
                wait_until_unused(machine, &device)?;
                continue;
            }
        };
        let marker = crate::filelock::for_id(locks, &device.udid);
        if crate::filelock::held(&marker)? {
            println!("simulator: the suite waits for {} ({}): another run is testing on it", device.name, device.udid);
        }
        let using = crate::filelock::hold(&marker)?;
        let handed = handed_on(&std::fs::read_to_string(&marker).unwrap_or_default());
        // Passed over, the run lets the lock go as this turn of the loop ends, and starts again from the look.
        let Held::Taken(claim) = under_the_lock(machine, &machine.listing()?, &device, handed)? else { continue };
        return Ok((device, claim, using));
    }
}

/// What a run makes of the simulator whose lock it has just taken.
#[derive(Debug, PartialEq)]
enum Held {
    /// Passed over, for the look to place: gone, used from outside the lock, or booted by a run outside
    /// the lock as this run booted it.
    PassedOver,
    /// Taken, with what this run claims of its boot: the seconds of the `boot` it made, or the claim the
    /// lock file handed on when it names the boot found running, or when that boot is not timed yet;
    /// `None` for a boot found running that no claim names.
    Taken(Option<Claim>),
}

/// What a run that has just taken a simulator's lock makes of it, from `listed`, the listing read under
/// the lock, `machine`, which answers what the simulator itself says it runs, and `handed`, the claim the
/// lock file hands on. Under the lock the look is exact: no run of this command is on the simulator
/// without its lock, which this run holds. A run outside the lock may have chosen the simulator since the
/// look that chose it, and its own end would shut the simulator down under tests that cannot stop it, so
/// such a simulator is passed over. A simulator found stopped is booted here, and its claim is that call's;
/// one somebody else boots as this run does is passed over too, since only a run outside the lock can — an
/// `xcodebuild` booting its destination, which shuts it down when it ends.
fn under_the_lock(machine: &dyn Machine, listed: &Value, device: &Device, handed: Option<Claim>) -> Result<Held, String> {
    if simulator(listed, &device.udid).is_none() {
        return Ok(Held::PassedOver); // the simulator is gone, its runtime deleted while this run waited for it
    }
    let running = booted_at(listed, &device.udid);
    if used_outside_the_lock(machine, device, running.is_some())?.is_some() {
        return Ok(Held::PassedOver);
    }
    if let Some(at) = running {
        // A boot `simctl` has not timed yet may be the one the handed claim names, so the claim is kept,
        // and the give-back shuts down only a boot it names.
        return Ok(Held::Taken(handed.filter(|claim| at.is_empty() || claim.names(&at))));
    }
    let (booted, claim) = Claim::of_call(|| machine.boot(device));
    Ok(if booted? { Held::Taken(Some(claim)) } else { Held::PassedOver })
}

/// Wait for the run outside the lock using the simulator to end: such a run took no lock, so nothing can
/// make it wait its turn, and its own end frees the simulator and shuts down what it booted there. The
/// machine is looked at again every second: between looks the simulator may have gone down, or the test
/// that used it may have ended, and only while a test of it runs is it used. The wait has no bound, as the
/// wait for a simulator's lock has none: a run by hand lasts as long as whoever started it lets it, and a
/// run that gave up on it would fail the gate for a run by hand, which says nothing about the code. The
/// line said before the wait names what it waits out.
fn wait_until_unused(machine: &dyn Machine, device: &Device) -> Result<(), String> {
    let mut look = || used_now(machine, device);
    let mut pause = || std::thread::sleep(std::time::Duration::from_secs(1));
    until_unused(&mut look, &mut pause)
}

/// The wait itself: `look`, the one look at the simulator as it is now, again after each `pause`, until it
/// clears the simulator. A look that could not answer ends the wait with its failure.
fn until_unused(look: &mut dyn FnMut() -> Result<Option<String>, String>, pause: &mut dyn FnMut()) -> Result<(), String> {
    while look()?.is_some() {
        pause();
    }
    Ok(())
}

/// Make the taken simulator ready for the program. The lock file says what this run claims before anything
/// is asked, since a run killed from here on never reaches its give-back, and the file is all the next run
/// reads of it. `simctl bootstatus -b` boots again a simulator that went down meanwhile: when the look just
/// before it finds the simulator down, the claimed boot has ended, and the run claims what that call may
/// boot instead, by the call's own seconds and whatever it answers once it has started, so the claim
/// reaches the give-back even when the call fails. A call that could not start booted nothing, and the
/// claim stays as it was.
fn ready(machine: &dyn Machine, marker: &Path, device: &Device, claim: &mut Option<Claim>) -> Result<(), String> {
    hand_on(marker, claim.as_ref())?;
    let down = machine.booted_now(&device.udid)?.is_none();
    let (started, call) = Claim::of_call(|| machine.wait_until_booted(device));
    let waited = started?;
    if !down {
        return waited;
    }
    *claim = Some(call);
    waited.and_then(|()| hand_on(marker, claim.as_ref()))
}

/// The program's arguments with the simulator's id where each says.
fn with_simulator(arguments: &[&str], udid: &str) -> Vec<String> {
    arguments.iter().map(|argument| argument.replace(PLACEHOLDER, udid)).collect()
}

/// The machine's iPhone simulators in the order this run chooses among them: the newest available iOS
/// runtime's first, and `simctl`'s own order within a runtime. Only iPhones, as their runtime names its
/// device types: the suite is the iPhone's (plan §28). Only what `simctl` marks available, which leaves
/// out a device whose runtime is gone, or one this Xcode cannot run. `where_to_run` takes from this list
/// and says what the machine lacks when it is empty.
fn iphones(listing: &Value) -> Vec<(Vec<u64>, Device)> {
    let devices = listing.get("devices").and_then(Value::as_object);
    let mut found: Vec<(Vec<u64>, Device)> = Vec::new();
    for runtime in listing.get("runtimes").and_then(Value::as_array).into_iter().flatten() {
        if runtime.get("platform").and_then(Value::as_str) != Some("iOS") || runtime.get("isAvailable").and_then(Value::as_bool) != Some(true) {
            continue;
        }
        let Some(identifier) = runtime.get("identifier").and_then(Value::as_str) else { continue };
        let version: Vec<u64> = runtime.get("version").and_then(Value::as_str).unwrap_or_default().split('.').map(|part| part.parse().unwrap_or(0)).collect();
        let iphones: Vec<&str> = runtime
            .get("supportedDeviceTypes")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .filter(|kind| kind.get("productFamily").and_then(Value::as_str) == Some("iPhone"))
            .filter_map(|kind| kind.get("identifier").and_then(Value::as_str))
            .collect();
        for device in devices.and_then(|devices| devices.get(identifier)).and_then(Value::as_array).into_iter().flatten() {
            let kind = device.get("deviceTypeIdentifier").and_then(Value::as_str).unwrap_or_default();
            if device.get("isAvailable").and_then(Value::as_bool) != Some(true) || !iphones.contains(&kind) {
                continue;
            }
            let (Some(udid), Some(name), Some(state)) =
                (device.get("udid").and_then(Value::as_str), device.get("name").and_then(Value::as_str), device.get("state").and_then(Value::as_str))
            else {
                continue;
            };
            found.push((version.clone(), Device { udid: udid.to_string(), name: name.to_string(), running: matches!(state, "Booted" | "Booting") }));
        }
    }
    // Newest runtime first; the sort is stable, so within a runtime `simctl`'s own order stands.
    found.sort_by(|one, other| other.0.cmp(&one.0));
    found
}

/// Where this run runs: a simulator to take now, or one to wait for.
#[derive(Debug)]
enum Choice {
    /// The simulator to take now. `instead_of` names the running simulator this run passed over because a
    /// run outside the lock was using it, with the words that say so — `None` when it passed nothing over.
    Take { device: Device, instead_of: Option<(Device, String)> },
    /// The simulator whose run outside the lock this run waits out before it chooses again: every
    /// simulator this run could take is used from outside the lock, and none of the runtime it wanted most
    /// has another free to boot. `because` says what uses it.
    Wait { device: Device, because: String },
}

/// Where this run runs among `iphones`' ordered simulators, as `used` — the one look of a run outside
/// the lock using a running one — says each stands: the first running simulator `used` clears, so a
/// running one is taken before a second is booted beside it; when every running one is used, the first
/// available simulator of the first of theirs that `used` clears, to boot under this run's lock — a
/// simulator of another runtime is not booted while one of that runtime may free, because that runtime is
/// where this machine chose to run already; and with none of that runtime free, the run waits for the run
/// using the first to end. With nothing running, the newest runtime's first simulator is booted: a
/// stopped simulator runs no test, so nothing is asked of one, and what that leaves of a run outside the
/// lock unseen is the module's last paragraph.
fn where_to_run(found: &[(Vec<u64>, Device)], used: &dyn Fn(&Device) -> Result<Option<String>, String>) -> Result<Choice, String> {
    let mut passed: Option<((Vec<u64>, Device), String)> = None;
    for candidate in found.iter().filter(|(_, device)| device.running) {
        match used(&candidate.1)? {
            None => return Ok(Choice::Take { device: candidate.1.clone(), instead_of: None }),
            Some(because) => {
                if passed.is_none() {
                    passed = Some((candidate.clone(), because));
                }
            }
        }
    }
    if let Some(((version, busy), because)) = passed {
        return match found.iter().find(|(v, device)| *v == version && !device.running) {
            Some((_, other)) => Ok(Choice::Take { device: other.clone(), instead_of: Some((busy, because)) }),
            None => Ok(Choice::Wait { device: busy, because }),
        };
    }
    match found.first() {
        Some((_, device)) => Ok(Choice::Take { device: device.clone(), instead_of: None }),
        None => Err(NO_IPHONE.to_string()),
    }
}

/// What the run says when it takes another simulator in place of the one a run outside the lock is using.
fn said_taking_instead(device: &Device, instead_of: &Device, because: &str) -> String {
    format!("simulator: the suite takes {} ({}) instead of {} ({}): {because}", device.name, device.udid, instead_of.name, instead_of.udid)
}

/// What the run says when it waits for the run outside the lock using a simulator to end, the machine
/// having no other of that runtime free to boot. Once that run ends the run chooses again, since its end may
/// have shut the simulator down, and the choice with nothing running takes the newest runtime's first.
fn said_waiting(device: &Device, because: &str) -> String {
    format!(
        "simulator: the suite waits for {} ({}): {because}; no other iPhone of its runtime is free to boot, so it chooses again once that run ends",
        device.name, device.udid
    )
}

/// The device with this id among those the listing lists, as `simctl` listed it: `None` when it lists
/// none, a runtime deleted between the look and now.
fn simulator<'a>(listing: &'a Value, udid: &str) -> Option<&'a Value> {
    listing
        .get("devices")
        .and_then(Value::as_object)
        .into_iter()
        .flat_map(|devices| devices.values())
        .filter_map(Value::as_array)
        .flatten()
        .find(|device| device.get("udid").and_then(Value::as_str) == Some(udid))
}

/// When the simulator with this id was booted, as the listing records it, while it is running — empty
/// while `simctl` has not timed the boot yet — and `None` when it is not running.
fn booted_at(listing: &Value, udid: &str) -> Option<String> {
    simulator(listing, udid)
        .filter(|device| matches!(device.get("state").and_then(Value::as_str), Some("Booted" | "Booting")))
        .map(|device| device.get("lastBootedAt").and_then(Value::as_str).unwrap_or_default().to_string())
}

/// The whole second `at` falls in, written the way `simctl list --json` writes `lastBootedAt`: seconds
/// since the epoch, UTC, as `2026-12-05T06:32:54Z` — the shape `simctl`'s own listing on a real machine
/// shows for every booted device, whole seconds and nothing finer. A run's clock and a `lastBootedAt`
/// read alike against each other only through this shape: the finest thing any look can tell is the
/// whole second a boot was recorded in.
fn recorded_second(at: std::time::SystemTime) -> String {
    let since = at.duration_since(std::time::UNIX_EPOCH).unwrap_or_default();
    let (days, second) = (since.as_secs() as i64 / 86_400, since.as_secs() % 86_400);
    let (year, month, day) = civil_from_days(days);
    format!("{year:04}-{month:02}-{day:02}T{:02}:{:02}:{:02}Z", second / 3_600, second / 60 % 60, second % 60)
}

/// The civil date of `days`, days counted from the epoch, by Howard Hinnant's algorithm: the 400-year
/// era first, then the year within the era, then the shifted month on which the algorithm's March-based
/// calendar makes every month the same shape. Proleptic Gregorian, and it answers every day the epoch
/// seconds of a `SystemTime` can count.
fn civil_from_days(days: i64) -> (i64, u32, u32) {
    let shifted = days + 719_468; // the algorithm's count from its own epoch of 1 March 0000, not the Unix one
    let era = (if shifted >= 0 { shifted } else { shifted - 146_096 }) / 146_097;
    let day_of_era = shifted - era * 146_097;
    let year_of_era = (day_of_era - day_of_era / 1460 + day_of_era / 36_524 - day_of_era / 146_096) / 365;
    let year = year_of_era + era * 400;
    let day_of_year = day_of_era - (365 * year_of_era + year_of_era / 4 - year_of_era / 100);
    let month_shift = (5 * day_of_year + 2) / 153;
    let day = (day_of_year - (153 * month_shift + 2) / 5 + 1) as u32;
    let month = if month_shift < 10 { month_shift + 3 } else { month_shift - 9 };
    (if month <= 2 { year + 1 } else { year }, month as u32, day)
}

/// Whether the whole second a boot was recorded in, as `simctl` writes it, falls inside the span whose
/// ends are written the same way: same shape and same length throughout, so the words order as their
/// seconds do. A stamp that is not of that writing — a booting simulator the listing has not timed yet, a
/// stamp no `simctl` wrote, or a span's end a lock file holds that no run wrote — falls in no span, which
/// is the safe way to fall: a boot no span can place is named by no claim, so nothing shuts it down.
fn recorded_in(at: &str, from: &str, through: &str) -> bool {
    let written = |stamp: &str| {
        stamp.len() == 20
            && stamp.bytes().enumerate().all(|(at, byte)| match at {
                4 | 7 => byte == b'-',
                10 => byte == b'T',
                13 | 16 => byte == b':',
                19 => byte == b'Z',
                _ => byte.is_ascii_digit(),
            })
    };
    [at, from, through].into_iter().all(written) && from <= at && at <= through
}

/// Give the simulator back: the one way a run that took a simulator ends its turn. The lock file hands this
/// run's claim on first, so whatever follows — a test of another run that keeps the simulator running, a
/// look that cannot answer, a kill — leaves the next run what this one claimed. A claim ends with its boot:
/// when a look finds the simulator running none, or this run shuts down the boot the claim names, the
/// file is written back with no claim — a boot standing in the simulator after either belongs to whoever
/// made it then, and no later run may undo it on a claim whose own boot is gone. With nothing claimed,
/// nothing is asked. One look at the boot decides whether the claim ends: a simulator found stopped runs
/// no test of another run and runs no boot, so the turn ends there — asked nothing, looked at no more —
/// and whatever a hand boots after that look is the hand's, in whatever second it stands, for a second
/// look could only mistake such a boot for the claimed one. The launchd and the further look come only
/// to a simulator the first look found running: `used_now` says whether a test of another run runs in
/// it, asking the launchd only while the state shows the simulator running, and one further look at the
/// boot decides: the claimed boot is shut down, a simulator that runs none ends the turn, and any other
/// boot is left running, a boot not timed yet among them. The launchd question comes before that
/// further look, so a boot that replaces the claimed one while the simulator is being asked is the one
/// the look sees. This run has held the simulator's lock since it took it — `_using` is that hold,
/// dropped only as this ends — so no run of this command is on the simulator meanwhile.
fn give_back(machine: &dyn Machine, marker: &Path, device: &Device, claim: Option<&Claim>, _using: File) -> Result<(), String> {
    let said = hand_on(marker, claim);
    let Some(claim) = claim else {
        println!("simulator: {} is left to whoever booted it: this run claims no boot of it", device.name);
        return said;
    };
    if machine.booted_now(&device.udid)?.is_none() {
        println!("simulator: {} is shut down already: something else shut it down", device.name);
        return said.and(hand_on(marker, None));
    }
    if let Some(used) = used_now(machine, device)? {
        println!("simulator: {} is left running: {used}", device.name);
        return said;
    }
    match machine.booted_now(&device.udid)? {
        None => {
            println!("simulator: {} is shut down already: something else shut it down", device.name);
            said.and(hand_on(marker, None))
        }
        Some(at) if claim.names(&at) => {
            machine.shutdown(device)?;
            println!("simulator: {} shut down: a run of the suite booted it, and nothing uses it now", device.name);
            said.and(hand_on(marker, None))
        }
        Some(_) => {
            println!("simulator: {} is left running: this run's claim does not name the boot it runs", device.name);
            said
        }
    }
}

/// The look of a run outside the lock using the simulator as it is now: its state read first, so that
/// the launchd of a simulator that does not run is not asked. The give-back asks it once before its look
/// at the boot, and `wait_until_unused` asks it again after each pause.
fn used_now(machine: &dyn Machine, device: &Device) -> Result<Option<String>, String> {
    used_outside_the_lock(machine, device, machine.booted_now(&device.udid)?.is_some())
}

/// Whether a run outside the lock is seen to be using the simulator, and the words that say how: a test
/// of it is running in it, which the simulator's own launchd reports. This is the one definition here of
/// a run outside the gate using a simulator, in its one wording, read at both decisions that turn on it:
/// `give_back` refuses to shut such a simulator down, and `where_to_run` refuses to take one — such a run
/// boots its destination itself and shuts down what it booted when it ends, and nothing holding a lock
/// can wait that out. `running` says whether the simulator runs: a simulator that is not running runs no
/// test, and its launchd answers nothing, so it is not asked of — what a run outside the lock with no
/// test running shows not of itself is the module's last paragraph.
fn used_outside_the_lock(machine: &dyn Machine, device: &Device, running: bool) -> Result<Option<String>, String> {
    if !running {
        return Ok(None);
    }
    let tests = machine.tests_running(device)?;
    Ok((!tests.is_empty()).then(|| used_by_tests(&tests)))
}

/// The words for test jobs running in the simulator: a run outside the lock whose test has started
/// inside it, the one moment the simulator says of it anything at all.
fn used_by_tests(tests: &[String]) -> String {
    format!("a test of another run runs in it ({})", tests.join(", "))
}

/// The labels of the running test jobs in a `launchctl list` table: a job with a pid, not `-`, whose label
/// is Xcode's test runner, `xctest`, in which a Swift package's tests run on a simulator, as a job of the
/// device's own launchd (`com.apple.xpc.launchd.oneshot.0x10000001.xctest`).
fn test_jobs(table: &str) -> Vec<String> {
    table
        .lines()
        .filter_map(|line| {
            let mut columns = line.split('\t');
            let (pid, _status, label) = (columns.next()?, columns.next()?, columns.next()?);
            (pid.parse::<u32>().is_ok() && label.rsplit('.').next() == Some("xctest")).then(|| label.to_string())
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::scratch::Scratch;
    use serde_json::json;
    use std::collections::VecDeque;
    use std::path::PathBuf;
    use std::sync::Mutex;
    use std::time::{Duration, SystemTime, UNIX_EPOCH};

    /// How long a test gives a run that must not have done something to have done it anyway, and a run
    /// waiting on a released lock to take its turn: seconds, where the waits under test are held or moved
    /// on the millisecond.
    const PATIENCE: Duration = Duration::from_secs(10);

    /// A machine with two iOS runtimes and one it cannot run, an iPad and a watch beside the iPhones, and a
    /// device whose runtime is gone: what `xcrun simctl list --json` holds, cut to what is read. A running
    /// device's boot is recorded, as `simctl` keeps `lastBootedAt` while a device runs.
    fn machine(booted: &[&str]) -> Value {
        let state = |udid: &str| if booted.contains(&udid) { "Booted" } else { "Shutdown" };
        let iphone = |name: &str| json!({ "identifier": format!("com.apple.CoreSimulator.SimDeviceType.{name}"), "productFamily": "iPhone" });
        let ipad = json!({ "identifier": "com.apple.CoreSimulator.SimDeviceType.iPad-A16", "productFamily": "iPad" });
        let device = |udid: &str, name: &str, kind: &str, available: bool| {
            let mut device = json!({ "udid": udid, "name": name, "state": state(udid), "isAvailable": available, "deviceTypeIdentifier": format!("com.apple.CoreSimulator.SimDeviceType.{kind}") });
            if booted.contains(&udid) {
                device["lastBootedAt"] = json!("T1");
            }
            device
        };
        json!({
            "runtimes": [
                { "identifier": "ios-26-2", "platform": "iOS", "version": "26.2", "isAvailable": true, "supportedDeviceTypes": [iphone("iPhone-16e")] },
                { "identifier": "ios-26-10", "platform": "iOS", "version": "26.10", "isAvailable": true, "supportedDeviceTypes": [iphone("iPhone-17-Pro"), iphone("iPhone-17"), ipad] },
                { "identifier": "ios-27-0", "platform": "iOS", "version": "27.0", "isAvailable": false, "supportedDeviceTypes": [iphone("iPhone-18")] },
                { "identifier": "watchos-26-5", "platform": "watchOS", "version": "26.5", "isAvailable": true, "supportedDeviceTypes": [iphone("Watch")] },
            ],
            "devices": {
                "ios-26-2": [device("OLD", "iPhone 16e", "iPhone-16e", true)],
                "ios-26-10": [
                    device("IPAD", "iPad (A16)", "iPad-A16", true),
                    device("GONE", "iPhone 17 Pro", "iPhone-17-Pro", false),
                    device("NEW", "iPhone 17", "iPhone-17", true),
                    device("NEWER", "iPhone 17 Pro", "iPhone-17-Pro", true),
                ],
                "ios-27-0": [device("BETA", "iPhone 18", "iPhone-18", true)],
                "watchos-26-5": [device("WATCH", "Watch", "Watch", true)],
            },
        })
    }

    /// Write `udid`'s state, and its boot when it has one, into a `simctl` listing: a fixture's and the
    /// stand-in's living one alike.
    fn set_state(listing: &mut Value, udid: &str, state: &str, at: Option<&str>) {
        for devices in listing["devices"].as_object_mut().unwrap().values_mut().filter_map(Value::as_array_mut) {
            for device in devices.iter_mut().filter(|device| device["udid"] == json!(udid)) {
                device["state"] = json!(state);
                match at {
                    Some(at) => device["lastBootedAt"] = json!(at),
                    None => drop(device.as_object_mut().unwrap().remove("lastBootedAt")),
                }
            }
        }
    }

    /// What befalls the simulator at the first listing after one of the run's own boots — its `simctl boot`,
    /// or the boot its `bootstatus -b` makes again — as a test scripts it. Each boot puts the next script in
    /// place and the listing after it spends it, so a script falls on the first look the run makes once its
    /// own call has booted the simulator, whichever look that is.
    #[derive(Clone, Copy, Debug, PartialEq)]
    enum AtTheLook {
        /// The boot ends: the simulator stands stopped.
        Ends,
        /// A hand outside the lock ends the boot and boots the simulator again, recorded later than any second
        /// the run's call can have run in.
        Replaced,
        /// `simctl` fails this once, and answers again the next time it is asked.
        Fails,
    }

    /// The machine a test holds: it starts nothing, answers each scripted `simctl` call from what the test
    /// wrote into it, and keeps a line for every program it was asked to start — one seam giving a test
    /// both the answers and the record of what the command really starts. A program it was not scripted
    /// for fails to start, so no run of a test reaches a real tool, or answers from nothing. Every script
    /// falls at a call of the run's, in the order the run makes its calls, never at a time.
    #[derive(Default)]
    struct StandIn {
        started: Mutex<Vec<Vec<String>>>,
        ran: Mutex<Vec<Vec<String>>>,
        listing: Mutex<Value>,
        jobs: Mutex<String>,
        /// Every boot the listing came to record, in order: the run's own, a hand's, and one the test set.
        boots: Mutex<Vec<String>>,
        boot_beats_the_run: Mutex<bool>,
        launchd_answers_nothing: Mutex<bool>,
        /// Every `simctl spawn` fails to start, so the simulator's launchd cannot even be asked.
        launchd_cannot_be_asked: Mutex<bool>,
        refuses_to_shut_down: Mutex<bool>,
        stops_as_it_is_shut_down: Mutex<bool>,
        /// The scripts for the looks after the run's next boots, one for each boot, in the order they come.
        after_boots: Mutex<VecDeque<Vec<AtTheLook>>>,
        /// The simulator the last boot booted, and the script it put in place for the next listing.
        poised: Mutex<Option<(String, Vec<AtTheLook>)>>,
        /// The readiness call boots the simulator, as `-b` does, and then answers that it did not finish.
        readiness_fails_once_it_booted: Mutex<bool>,
        /// A test of another run starts in the simulator as the readiness call boots it.
        a_test_starts_as_readiness_boots_it: Mutex<bool>,
        /// The readiness call cannot start, and a hand boots the simulator in the second it was asked.
        readiness_cannot_start_as_a_hand_boots_it: Mutex<bool>,
        /// The lock file whose hold marks the run's look under its lock: once the simulator's launchd has
        /// answered that look, the boot the run found ends.
        ends_once_asked_under: Mutex<Option<PathBuf>>,
        /// After the program: the boot ends once the launchd has answered clean-up's question.
        ends_once_asked_after_the_program: Mutex<bool>,
        /// After the program: a hand ends the boot and boots again while clean-up asks the launchd.
        hand_as_it_is_asked_what_it_runs: Mutex<bool>,
        /// After the program: a hand boots the simulator right after a look found it stopped.
        hand_boots_once_seen_stopped: Mutex<bool>,
        /// After the program: once the number of clean-up's looks the test named have each found the
        /// simulator stopped, a hand boots it in the last second of the claim the lock file hands on.
        hand_in_the_claim_after_seen_gone: Mutex<Option<(PathBuf, u32)>>,
        /// While the program runs: a hand ends the boot and boots again.
        hand_during_the_program: Mutex<bool>,
        /// While the program runs: the boot ends, and the simulator stands stopped.
        ends_during_the_program: Mutex<bool>,
        /// While the program runs: a test of another run starts in the simulator.
        a_test_starts_during_the_program: Mutex<bool>,
        /// The lock file the program reads while it runs, and what it read there.
        read_by_the_program: Mutex<Option<PathBuf>>,
        said_while_the_program_ran: Mutex<Option<String>>,
    }

    /// Xcode's test runner as the device's own launchd prints it, header line above it.
    const XCTEST_JOBS: &str = "PID\tStatus\tLabel\n17439\t0\tcom.apple.xpc.launchd.oneshot.0x10000001.xctest\n";
    /// A launchd that runs no test: its table's header line alone.
    const NO_JOBS: &str = "PID\tStatus\tLabel\n";
    /// The test runner's job label, as the looks' words quote it.
    const XCTEST: &str = "com.apple.xpc.launchd.oneshot.0x10000001.xctest";
    /// The program every stand-in run is given: it answers nothing itself, only how it ended.
    const PROGRAM: &str = "/bin/true";
    /// The arguments every stand-in run is given: the program names the simulator, as any program must.
    const ARGS: [&str; 2] = ["test", "id={simulator}"];

    /// Take a script's flag: `true` once, the first time it is asked after the test set it.
    fn once(flag: &Mutex<bool>) -> bool {
        std::mem::take(&mut *flag.lock().unwrap())
    }

    impl StandIn {
        fn answers(listing: Value) -> Self {
            StandIn { listing: Mutex::new(listing), jobs: Mutex::new(NO_JOBS.to_string()), ..Default::default() }
        }

        /// Every program the run asked this machine to start, in order: each, with its arguments, one line.
        fn started(&self) -> Vec<Vec<String>> {
            self.started.lock().unwrap().clone()
        }

        /// Every program the run ran as its own, in order.
        fn ran(&self) -> Vec<Vec<String>> {
            self.ran.lock().unwrap().clone()
        }

        /// The state `simctl` prints for `udid` now, after a run: what its boot and shutdown left.
        fn state(&self, udid: &str) -> String {
            simulator(&self.listing.lock().unwrap(), udid).and_then(|device| device.get("state").and_then(Value::as_str)).unwrap_or_default().to_string()
        }

        /// Write `udid`'s state into the living listing, with the boot it records when it has one.
        fn set(&self, udid: &str, state: &str, at: Option<&str>) {
            set_state(&mut self.listing.lock().unwrap(), udid, state, at);
            if let Some(at) = at {
                self.boots.lock().unwrap().push(at.to_string());
            }
        }

        /// A hand outside the lock ends the boot `udid` runs and boots it again: recorded two seconds from
        /// now, so later than any second a call the run has already made can have run in.
        fn booted_by_a_hand(&self, udid: &str) {
            self.set(udid, "Booted", Some(&stamp(2)));
        }

        /// A boot of the run's own, recorded now, which puts the next scripted look in place.
        fn booted_by_the_run(&self, udid: &str) {
            self.set(udid, "Booted", Some(&stamp(0)));
            let script = self.after_boots.lock().unwrap().pop_front().unwrap_or_default();
            *self.poised.lock().unwrap() = Some((udid.to_string(), script));
        }

        /// The simulator the run's program ran on, as its arguments named it.
        fn program_simulator(&self) -> Option<String> {
            self.ran().last()?.iter().find_map(|argument| argument.strip_prefix("id=").map(str::to_string))
        }

        /// Every boot the listing came to record, in order.
        fn boots(&self) -> Vec<String> {
            self.boots.lock().unwrap().clone()
        }

        /// The boot the listing records last: what its next answer says the simulator was booted at.
        fn boot_stamp(&self) -> String {
            self.boots().last().cloned().unwrap_or_default()
        }

        /// Write the job table the next `launchctl list` prints.
        fn with_jobs(&self, table: &str) {
            *self.jobs.lock().unwrap() = table.to_string();
        }

        /// Answer every boot as a device that runs already: somebody else's boot beat this run's.
        fn boot_beats_the_run(&self) {
            *self.boot_beats_the_run.lock().unwrap() = true;
        }

        /// Answer every `launchctl list` as a failure, the way a launchd answers nothing.
        fn launchd_answers_nothing(&self) {
            *self.launchd_answers_nothing.lock().unwrap() = true;
        }

        /// Fail every `simctl spawn` to start, the way a tool that cannot be run fails: the simulator's
        /// launchd is never reached.
        fn launchd_cannot_be_asked(&self) {
            *self.launchd_cannot_be_asked.lock().unwrap() = true;
        }

        /// Answer the next `shutdown` as the running simulator refusing it: the call fails and it runs on.
        fn refuses_to_shut_down(&self) {
            *self.refuses_to_shut_down.lock().unwrap() = true;
        }

        /// Let the boot end under the next `shutdown` itself, before `simctl` can act on it.
        fn stops_as_it_is_shut_down(&self) {
            *self.stops_as_it_is_shut_down.lock().unwrap() = true;
        }

        /// What befalls the simulator at the first look after the run's next boot not yet scripted.
        fn after_its_next_boot(&self, script: &[AtTheLook]) {
            self.after_boots.lock().unwrap().push_back(script.to_vec());
        }

        /// The readiness call finds the simulator down, boots it as `-b` does, and answers that it did not
        /// finish booting.
        fn its_readiness_call_boots_it_and_fails(&self) {
            *self.readiness_fails_once_it_booted.lock().unwrap() = true;
        }

        /// A test of another run starts in the simulator as the readiness call boots it.
        fn a_test_of_another_run_starts_as_readiness_boots_it(&self) {
            *self.a_test_starts_as_readiness_boots_it.lock().unwrap() = true;
        }

        /// The readiness call cannot start, and a hand outside the lock boots the simulator in the very
        /// second the run asked for that call: a boot recorded within the seconds the call would have run in.
        fn its_readiness_call_cannot_start_as_a_hand_boots_it(&self) {
            *self.readiness_cannot_start_as_a_hand_boots_it.lock().unwrap() = true;
        }

        /// The boot the run found ends once the simulator's launchd has answered the run's look under the lock
        /// `marker` — the one look `under_the_lock` makes after the listing it took the boot from.
        fn its_boot_ends_once_asked_under(&self, marker: &Path) {
            *self.ends_once_asked_under.lock().unwrap() = Some(marker.to_path_buf());
        }

        /// The boot ends once the simulator's launchd has answered clean-up's question, after the program.
        fn its_boot_ends_once_asked_after_the_program(&self) {
            *self.ends_once_asked_after_the_program.lock().unwrap() = true;
        }

        /// While clean-up asks the simulator's launchd what it runs, a hand outside the lock ends the run's
        /// boot and boots the simulator again: the launchd still answers, of the hand's boot.
        fn a_hand_reboots_it_as_it_is_asked_what_it_runs(&self) {
            *self.hand_as_it_is_asked_what_it_runs.lock().unwrap() = true;
        }

        /// After the program, right after a look finds the simulator stopped, a hand outside the lock boots it.
        fn a_hand_boots_it_once_seen_stopped(&self) {
            *self.hand_boots_once_seen_stopped.lock().unwrap() = true;
        }

        /// Once `after_looks` of the clean-up looks following the program have each found the simulator
        /// stopped, a hand outside the lock boots it again, recorded in the very last second of the claim
        /// the lock file hands on: a boot within that claim's seconds, made only after the boot the claim
        /// names ended, and only once the looks the test named have each answered that it has.
        fn a_hand_boots_it_in_the_claim_once_its_boot_was_seen_gone(&self, marker: &Path, after_looks: u32) {
            *self.hand_in_the_claim_after_seen_gone.lock().unwrap() = Some((marker.to_path_buf(), after_looks));
        }

        /// While the program runs, after it has read the lock file, a hand outside the lock ends the boot the
        /// program runs under and boots the simulator again.
        fn booted_again_by_a_hand_during_the_program(&self) {
            *self.hand_during_the_program.lock().unwrap() = true;
        }

        /// While the program runs, the boot it runs under ends.
        fn its_boot_ends_during_the_program(&self) {
            *self.ends_during_the_program.lock().unwrap() = true;
        }

        /// While the program runs, a test of another run starts in the simulator.
        fn a_test_of_another_run_starts_during_the_program(&self) {
            *self.a_test_starts_during_the_program.lock().unwrap() = true;
        }

        /// Let the program read the lock file `marker` as it starts: what the run says of its boot while its
        /// suite runs, which is what a run killed then would hand the next.
        fn the_program_reads(&self, marker: &Path) {
            *self.read_by_the_program.lock().unwrap() = Some(marker.to_path_buf());
        }

        /// What the lock file said while the program ran.
        fn said_while_the_program_ran(&self) -> String {
            self.said_while_the_program_ran.lock().unwrap().clone().unwrap_or_default()
        }

        /// The starts it recorded that name each of `words` somewhere in their line.
        fn started_naming(&self, words: &[&str]) -> usize {
            self.started().iter().filter(|line| words.iter().all(|word| line.iter().any(|part| part == word))).count()
        }
    }

    impl Machine for StandIn {
        fn start(&self, program: &str, arguments: &[&str]) -> Result<Answer, std::io::Error> {
            self.started.lock().unwrap().push(line(program, arguments));
            let after_the_program = !self.ran.lock().unwrap().is_empty();
            match arguments {
                ["simctl", "list", "--json"] => {
                    let poised = self.poised.lock().unwrap().take();
                    if let Some((udid, script)) = poised {
                        if script.contains(&AtTheLook::Ends) {
                            self.set(&udid, "Shutdown", None);
                        }
                        if script.contains(&AtTheLook::Replaced) {
                            self.booted_by_a_hand(&udid);
                        }
                        if script.contains(&AtTheLook::Fails) {
                            return answer(1, "", "xcrun simctl list --json could not reach CoreSimulator this time");
                        }
                    }
                    let listed = self.listing.lock().unwrap().to_string();
                    if let Some(udid) = self.program_simulator().filter(|udid| after_the_program && self.state(udid) == "Shutdown")
                        && once(&self.hand_boots_once_seen_stopped)
                    {
                        // The look has answered that the simulator is stopped; a hand boots it straight after.
                        self.booted_by_a_hand(&udid);
                    }
                    let in_the_claim = self.hand_in_the_claim_after_seen_gone.lock().unwrap().clone();
                    if let Some((marker, seen)) = in_the_claim
                        && let Some(udid) = self.program_simulator().filter(|udid| after_the_program && self.state(udid) == "Shutdown")
                    {
                        if seen > 1 {
                            *self.hand_in_the_claim_after_seen_gone.lock().unwrap() = Some((marker, seen - 1));
                        } else {
                            *self.hand_in_the_claim_after_seen_gone.lock().unwrap() = None;
                            // The looks the test named have each answered stopped; a hand boots the
                            // simulator now, recorded in the last second of the claim the file holds as
                            // this look answers.
                            if let Some(claim) = claimed_in(&marker) {
                                self.set(&udid, "Booted", Some(&claim.through));
                            }
                        }
                    }
                    answer(0, &listed, "")
                }
                ["simctl", "boot", udid] => {
                    if *self.boot_beats_the_run.lock().unwrap() {
                        // The simulator runs now by somebody else's doing, so this run's own boot fails on a
                        // device already running, and the listing says whose boot the simulator has.
                        self.set(udid, "Booted", Some(&stamp(0)));
                        return answer(1, "", "Unable to boot device in current state: Booted");
                    }
                    self.booted_by_the_run(udid);
                    answer(0, "", "")
                }
                ["simctl", "bootstatus", udid, "-b"] => {
                    if once(&self.readiness_cannot_start_as_a_hand_boots_it) {
                        // The call never starts, and in that second a hand outside the lock boots the simulator.
                        self.set(udid, "Booted", Some(&stamp(0)));
                        return Err(std::io::Error::other("xcrun could not be started"));
                    }
                    if self.state(udid) == "Booting" {
                        // A boot under way: the call waits for it to finish, and the listing keeps whatever
                        // record of it `simctl` has, none among it.
                        let at = booted_at(&self.listing.lock().unwrap(), udid).filter(|at| !at.is_empty());
                        set_state(&mut self.listing.lock().unwrap(), udid, "Booted", at.as_deref());
                    } else if self.state(udid) != "Booted" {
                        // That is what `-b` says it does: a simulator that does not run is booted by the call
                        // itself, and the listing records the boot at the moment the call makes it.
                        self.booted_by_the_run(udid);
                        if once(&self.a_test_starts_as_readiness_boots_it) {
                            self.with_jobs(XCTEST_JOBS);
                        }
                        if once(&self.readiness_fails_once_it_booted) {
                            return answer(1, "", "Timed out waiting for the device to finish booting");
                        }
                    }
                    answer(0, "", "")
                }
                ["simctl", "spawn", udid, "launchctl", "list"] => {
                    if *self.launchd_cannot_be_asked.lock().unwrap() {
                        return Err(std::io::Error::other("xcrun could not be started"));
                    }
                    if after_the_program && once(&self.hand_as_it_is_asked_what_it_runs) {
                        self.booted_by_a_hand(udid);
                    }
                    if *self.launchd_answers_nothing.lock().unwrap() {
                        return answer(1, "", &format!("No such domain: the simulator {udid} runs no launchd"));
                    }
                    let jobs = self.jobs.lock().unwrap().clone();
                    let under = self.ends_once_asked_under.lock().unwrap().clone();
                    if let Some(marker) = under
                        && crate::filelock::held(&marker).unwrap()
                    {
                        // The run asks from under its own lock: the launchd has answered, and the boot ends.
                        *self.ends_once_asked_under.lock().unwrap() = None;
                        self.set(udid, "Shutdown", None);
                    }
                    if after_the_program && once(&self.ends_once_asked_after_the_program) {
                        self.set(udid, "Shutdown", None);
                    }
                    answer(0, &jobs, "")
                }
                ["simctl", "shutdown", udid] => {
                    if once(&self.stops_as_it_is_shut_down) {
                        self.set(udid, "Shutdown", None);
                    }
                    if once(&self.refuses_to_shut_down) {
                        return answer(1, "", &format!("Unable to shut down the running simulator {udid}"));
                    }
                    if self.state(udid) == "Shutdown" {
                        // `simctl` refuses to shut down a simulator that does not run, and names its state.
                        return answer(1, "", "Unable to shutdown device in current state: Shutdown");
                    }
                    self.set(udid, "Shutdown", None);
                    answer(0, "", "")
                }
                _ => Err(std::io::Error::other(format!("the stand-in was not scripted to start {program} {arguments:?}"))),
            }
        }

        /// The stand-in starts nothing, so the lock it is handed crosses into no program of its own.
        fn run_program(&self, program: &str, arguments: &[String], _lock: &File) -> Result<ExitStatus, std::io::Error> {
            self.ran.lock().unwrap().push(line(program, arguments));
            let reads = self.read_by_the_program.lock().unwrap().clone();
            if let Some(marker) = reads {
                *self.said_while_the_program_ran.lock().unwrap() = Some(std::fs::read_to_string(&marker).unwrap_or_default());
            }
            if once(&self.a_test_starts_during_the_program) {
                self.with_jobs(XCTEST_JOBS);
            }
            if let Some(udid) = self.program_simulator()
                && once(&self.hand_during_the_program)
            {
                self.booted_by_a_hand(&udid);
            }
            if let Some(udid) = self.program_simulator()
                && once(&self.ends_during_the_program)
            {
                self.set(&udid, "Shutdown", None);
            }
            Ok(exit(0))
        }
    }

    /// One line of the record: the program and its arguments as they were asked.
    fn line(program: &str, arguments: impl IntoIterator<Item = impl AsRef<str>>) -> Vec<String> {
        std::iter::once(program.to_string()).chain(arguments.into_iter().map(|argument| argument.as_ref().to_string())).collect()
    }

    /// A recorded line's words, so a test can read the call they spell.
    fn words(line: &[String]) -> Vec<&str> {
        line.iter().map(String::as_str).collect()
    }

    /// A started program's answer, as the seam gives it: how it ended, and what each of its streams printed.
    fn answer(code: i32, stdout: &str, stderr: &str) -> Result<Answer, std::io::Error> {
        Ok(Ok(Output { status: exit(code), stdout: stdout.as_bytes().to_vec(), stderr: stderr.as_bytes().to_vec() }))
    }

    /// An exit status as the wait that ended the process records one: the code, left-shifted the way the
    /// system reports an exited process.
    fn exit(code: i32) -> ExitStatus {
        use std::os::unix::process::ExitStatusExt;
        ExitStatus::from_raw(code << 8)
    }

    /// A boot time `secs` seconds from now, written as `simctl list --json` writes `lastBootedAt` —
    /// whole seconds, UTC — which is as finely as a boot is recorded at all, and how the stand-in stamps
    /// the boots it makes: no stand-in boot a test did not name to a second is a whole second from now.
    /// A named `T1` and the like is a stamp no `simctl` wrote, and stands for a boot no run can place.
    fn stamp(secs: i64) -> String {
        let now = SystemTime::now();
        let at = if secs >= 0 { now.checked_add(Duration::from_secs(secs as u64)) } else { now.checked_sub(Duration::from_secs(secs.unsigned_abs())) };
        recorded_second(at.unwrap_or(now))
    }

    /// The locks of the test's own, in a scratch of its own, off the machine's real `CRAFTBRIDGE_SIMULATOR_LOCKS`:
    /// the same locks the runs take turns on, so a test holding one holds what a run really waits for. The
    /// scratch rides along in the pair so it outlives the folder.
    fn lock_folder(why: &str) -> (Scratch, PathBuf) {
        let scratch = Scratch::new(&format!("simulator-{why}"));
        scratch.mkdir("locks");
        let folder = scratch.0.join("locks");
        (scratch, folder)
    }

    /// One whole run of the decision — take, ready, program, give back — over a folder of locks of the
    /// test's own. The stand-in answers every `simctl`, so a test of what a run does starts no real tool and
    /// boots, shuts down, or waits on nothing real.
    fn drive(stand: &StandIn, locks: &Path) -> ExitCode {
        on_simulator(stand, locks, PROGRAM, &ARGS).unwrap()
    }

    /// The simulator `where_to_run` takes, with the running one it passed over for when a run outside the
    /// lock was using one: `take`'s whole decision for a machine, read without a machine to look at.
    fn take_of(listing: &Value, users: &[&str]) -> (Device, Option<(Device, String)>) {
        let used = used_among(users);
        match where_to_run(&iphones(listing), &used).unwrap() {
            Choice::Take { device, instead_of } => (device, instead_of),
            Choice::Wait { device, because } => panic!("this test reads what is taken: {device:?} was waited for, {because}"),
        }
    }

    /// The look of a run outside the lock whose test runs in the simulators `users` names, answering with
    /// the test job in it — what the choosing tests need, since asking the running simulators their own
    /// jobs is all the real look does too.
    fn used_among<'a>(users: &'a [&'a str]) -> impl Fn(&Device) -> Result<Option<String>, String> + 'a {
        move |device| Ok(if users.contains(&device.udid.as_str()) { Some(used_by_tests(&[XCTEST.to_string()])) } else { None })
    }

    fn chosen(booted: &[&str]) -> String {
        take_of(&machine(booted), &[]).0.udid
    }

    #[test]
    fn a_running_iphone_is_taken_before_one_is_booted() {
        assert_eq!(chosen(&["OLD"]), "OLD", "a running iPhone, whatever its runtime, is taken rather than booting a second simulator");
        assert!(take_of(&machine(&["OLD"]), &[]).0.running);
        assert_eq!(chosen(&["OLD", "NEWER"]), "NEWER", "of two running, the newest runtime's");
        // Running, but no iPhone, or no device of this machine's Xcode: neither is taken.
        assert_eq!(chosen(&["IPAD", "WATCH", "GONE", "BETA"]), "NEW");
        let mut booting = machine(&[]);
        booting["devices"]["ios-26-2"][0]["state"] = json!("Booting");
        assert_eq!(take_of(&booting, &[]).0.udid, "OLD", "a simulator another run is booting is running already");
    }

    #[test]
    fn with_none_running_the_newest_runtimes_first_iphone_is_booted() {
        // 26.10 is newer than 26.2, which text would take for the newer; the runtime Xcode cannot run, the iPad
        // and the device whose runtime is gone are passed over, and `simctl`'s order stands within one.
        assert_eq!(take_of(&machine(&[]), &[]).0, Device { udid: "NEW".to_string(), name: "iPhone 17".to_string(), running: false });
    }

    #[test]
    fn a_machine_with_no_iphone_simulator_is_told_the_two_commands_that_make_one() {
        let mut bare = machine(&[]);
        bare["devices"] = json!({ "watchos-26-5": bare["devices"]["watchos-26-5"].clone(), "ios-26-10": [bare["devices"]["ios-26-10"][0].clone()] });
        let used = used_among(&[]);
        assert_eq!(
            where_to_run(&iphones(&bare), &used).unwrap_err(),
            "no iPhone simulator is available to run the Swift suite on: install the runtime with xcodebuild -downloadPlatform iOS and create a device with xcrun simctl create"
        );
        assert!(where_to_run(&iphones(&json!({})), &used).is_err(), "a listing that holds nothing holds no simulator");
    }

    /// A running simulator a run outside the lock is using — a test of it runs in it — is not taken: the
    /// next available iPhone of its own runtime is, to boot under this run's lock, and the saying carries
    /// which was taken, which was left, and why.
    #[test]
    fn a_running_simulator_used_from_outside_the_lock_gives_its_place_to_one_of_its_runtime() {
        let (device, instead_of) = take_of(&machine(&["NEW"]), &["NEW"]);
        assert_eq!(device.udid, "NEWER", "the same runtime's next iPhone, not one of another");
        let (busy, because) = instead_of.expect("the passed-over simulator and the why");
        assert_eq!(busy.udid, "NEW");
        assert_eq!(because, "a test of another run runs in it (com.apple.xpc.launchd.oneshot.0x10000001.xctest)");
    }

    /// With no other iPhone of the used one's runtime free, the run waits for the run using it to end:
    /// an iPhone of another runtime is left shut, and the wait is for the one this run would have taken
    /// first.
    #[test]
    fn without_another_of_its_runtime_the_run_waits_for_the_run_using_it() {
        let used = used_among(&["OLD"]);
        match where_to_run(&iphones(&machine(&["OLD"])), &used).unwrap() {
            Choice::Wait { device, because } => {
                assert_eq!(device.udid, "OLD", "no other iPhone of 26.2 is free to boot; an iPhone of 26.10 is not taken while OLD may free");
                assert_eq!(because, "a test of another run runs in it (com.apple.xpc.launchd.oneshot.0x10000001.xctest)");
            }
            taken => panic!("{taken:?} boots an iPhone of another runtime over a wait"),
        }
        let used = used_among(&["NEW", "NEWER"]);
        match where_to_run(&iphones(&machine(&["NEW", "NEWER"])), &used).unwrap() {
            Choice::Wait { device, .. } => {
                assert_eq!(device.udid, "NEW", "the newest runtime runs with both its iPhones used: its first is the one this run would have taken first")
            }
            taken => panic!("{taken:?}"),
        }
    }

    /// What a run says when it takes another simulator in place of a used one, and when it waits for
    /// the run using one to end: which it did, which simulator, and why.
    #[test]
    fn a_run_says_which_it_did_and_why() {
        let free = Device { udid: "BBBB".to_string(), name: "iPhone 17e".to_string(), running: false };
        let busy = Device { udid: "AAAA".to_string(), name: "iPhone 17 Pro".to_string(), running: true };
        let because = used_by_tests(&[XCTEST.to_string()]);
        assert_eq!(
            said_taking_instead(&free, &busy, &because),
            "simulator: the suite takes iPhone 17e (BBBB) instead of iPhone 17 Pro (AAAA): a test of another run runs in it (com.apple.xpc.launchd.oneshot.0x10000001.xctest)"
        );
        assert_eq!(
            said_waiting(&busy, &because),
            "simulator: the suite waits for iPhone 17 Pro (AAAA): a test of another run runs in it (com.apple.xpc.launchd.oneshot.0x10000001.xctest); no other iPhone of its runtime is free to boot, so it chooses again once that run ends"
        );
    }

    /// A running iPhone nobody outside the lock is using is taken before anything is booted, even when
    /// an iPhone of its own runtime stands free and a running one of another runtime is the used one.
    #[test]
    fn a_running_iphone_left_free_is_taken_before_another_is_booted() {
        let (device, instead_of) = take_of(&machine(&["NEW", "OLD"]), &["NEW"]);
        assert_eq!(device.udid, "OLD", "running and free: taken, as it ever was");
        assert!(instead_of.is_none(), "OLD is taken itself: nothing was passed over for it");
    }

    /// The one wording of what a run outside the lock is using a simulator by, at the taking and at the
    /// shutdown alike.
    #[test]
    fn what_uses_a_simulator_from_outside_the_lock_says_so_in_one_wording() {
        assert_eq!(
            used_by_tests(&[XCTEST.to_string(), "com.example.other.xctest".to_string()]),
            "a test of another run runs in it (com.apple.xpc.launchd.oneshot.0x10000001.xctest, com.example.other.xctest)"
        );
    }

    /// What a run outside the lock shows by, and only by: a test of it running in the simulator, which the
    /// simulator's own launchd reports. A simulator that does not run is not even asked — its launchd
    /// answers nothing — and a look that could not answer while it runs is no "unused": it stops the
    /// decision, rather than shutting a simulator down under a test it did not see.
    #[test]
    fn a_run_outside_the_lock_shows_only_as_a_test_running_in_the_simulator() {
        let device = Device { udid: "NEW".to_string(), name: "iPhone 17".to_string(), running: true };
        let free = StandIn::answers(machine(&["NEW"]));
        assert_eq!(used_outside_the_lock(&free, &device, true).unwrap(), None, "the simulator runs and its launchd names no test: nothing uses it");
        let tested = StandIn::answers(machine(&["NEW"]));
        tested.with_jobs(XCTEST_JOBS);
        assert_eq!(
            used_outside_the_lock(&tested, &device, true).unwrap().as_deref(),
            Some("a test of another run runs in it (com.apple.xpc.launchd.oneshot.0x10000001.xctest)"),
            "a test of another run runs in it"
        );
        let not_running = StandIn::answers(machine(&[]));
        not_running.launchd_answers_nothing();
        let stopped = Device { running: false, ..device.clone() };
        assert_eq!(used_outside_the_lock(&not_running, &stopped, false).unwrap(), None, "a simulator that is not running runs no test");
        assert_eq!(not_running.started_naming(&["spawn"]), 0, "and its launchd, which answers nothing, is not asked");
        let answers_nothing = StandIn::answers(machine(&["NEW"]));
        answers_nothing.launchd_answers_nothing();
        assert!(used_outside_the_lock(&answers_nothing, &device, true).is_err(), "no answer is no \"unused\"");
        // The launchd of a simulator that went down between the look and the answer fails to answer, and
        // no test runs in one that does not run: that answer is no failure of the look.
        let went_down = StandIn::answers(machine(&[]));
        went_down.launchd_answers_nothing();
        assert_eq!(used_outside_the_lock(&went_down, &device, true).unwrap(), None, "the simulator stopped between the look and the question");
    }

    #[test]
    fn a_running_test_runner_is_a_test_in_the_simulator_and_nothing_else_is() {
        let table = "PID\tStatus\tLabel\n\
            17439\t0\tcom.apple.xpc.launchd.oneshot.0x10000001.xctest\n\
            -\t0\tcom.apple.xpc.launchd.oneshot.0x10000002.xctest\n\
            17396\t0\tcom.apple.testmanagerd\n\
            17196\t0\tUIKitApplication:com.apple.mobilecal[1ffd][rb-legacy]\n\
            17500\t0\tcom.example.notxctest\n";
        assert_eq!(test_jobs(table), ["com.apple.xpc.launchd.oneshot.0x10000001.xctest"]);
        assert!(test_jobs("PID\tStatus\tLabel\n17396\t0\tcom.apple.testmanagerd\n").is_empty());
    }

    /// What the module's doc promises, held of every program a run starts: none of them lists the machine's
    /// processes, and the only look inside a machine's own table is the one at a single named simulator.
    /// The whole decision — take, boot, wait for the boot, run, look inside, shut down — runs through the
    /// seam that records them, so what the stand-in recorded is what the command starts.
    #[test]
    fn no_program_the_run_starts_lists_the_machines_processes() {
        let stand = StandIn::answers(machine(&[]));
        let (_locks, folder) = lock_folder("starts");
        assert_eq!(drive(&stand, &folder), ExitCode::SUCCESS);
        let started = stand.started();
        let listers = listings_of_the_machine(&started);
        assert!(listers.is_empty(), "the run started a listing of the machine's processes: {listers:?}");
        let beyond: Vec<&Vec<String>> = started
            .iter()
            .filter(|start| start.first().is_some_and(|program| program == "xcrun"))
            .filter(|start| {
                !matches!(
                    words(&start[1..]).as_slice(),
                    ["simctl", "list", "--json"]
                        | ["simctl", "boot", _]
                        | ["simctl", "bootstatus", _, "-b"]
                        | ["simctl", "spawn", _, "launchctl", "list"]
                        | ["simctl", "shutdown", _]
                )
            })
            .collect();
        assert!(beyond.is_empty(), "the run started a call besides `simctl list`, `boot`, `bootstatus`, `spawn launchctl list` and `shutdown`: {beyond:?}");
        let looks: Vec<&Vec<String>> = started.iter().filter(|start| start.iter().any(|part| part == "launchctl")).collect();
        assert!(
            !looks.is_empty()
                && looks.iter().all(|start| matches!(words(start).as_slice(), [_, "simctl", "spawn", udid, "launchctl", "list"] if *udid == "NEW")),
            "a launchctl look reached past the one simulator it names: {looks:?}",
        );
        assert_eq!(
            stand.ran(),
            [vec![PROGRAM.to_string(), "test".to_string(), "id=NEW".to_string()]],
            "the run ran its own program once, on the simulator it took"
        );
    }

    /// The programs a run starts whose head is a tool that lists the machine's processes, whichever
    /// folder the binary was started from: the rule is that a run starts none of them, so what this
    /// returns is the failure, named by the tool that broke it.
    fn listings_of_the_machine(started: &[Vec<String>]) -> Vec<Vec<String>> {
        const TOOLS: [&str; 9] = ["pgrep", "ps", "pidof", "lsof", "top", "launchctl", "kill", "pkill", "killall"];
        started
            .iter()
            .filter(|start| {
                let program = std::path::Path::new(start.first().map(String::as_str).unwrap_or_default());
                TOOLS.iter().any(|tool| program.file_name().is_some_and(|name| name == std::ffi::OsStr::new(tool)))
            })
            .cloned()
            .collect()
    }

    /// A simulator another run holds the lock for is never taken or shut down: the run waits at the lock,
    /// and starts nothing on the simulator — no look inside it, no boot, no wait for a boot, its own
    /// program above all — until the other run lets go, and only then takes its turn under its own lock.
    #[test]
    fn a_simulator_another_run_holds_the_lock_for_is_never_taken_or_shut_down() {
        let stand = StandIn::answers(machine(&["NEW"]));
        let (_locks, folder) = lock_folder("held");
        let marker = crate::filelock::for_id(&folder, "NEW");
        let holding = crate::filelock::hold(&marker).expect("the test can hold a lock of its own");
        std::thread::scope(|turns| {
            let (done, arrived) = std::sync::mpsc::channel();
            let waiting_run = &stand;
            let locks = &folder;
            turns.spawn(move || {
                let _ = done.send(on_simulator(waiting_run, locks, PROGRAM, &ARGS));
            });
            let too_early = arrived.recv_timeout(PATIENCE);
            assert!(too_early.is_err(), "a run finished its turn while another run held the lock: {too_early:?}");
            let waiting = stand.started();
            assert!(
                waiting.iter().all(|start| matches!(words(start).as_slice(), ["xcrun", "simctl", "list", "--json"])),
                "a run waiting for a held lock looked at, booted or ran on the simulator beside its holder: {waiting:?}",
            );
            assert!(stand.ran().is_empty(), "a run ran its program on a simulator another run holds the lock for: {:?}", stand.ran());
            drop(holding);
            match arrived.recv_timeout(PATIENCE) {
                Ok(Ok(exit)) => assert_eq!(exit, ExitCode::SUCCESS, "the waiting run's turn failed"),
                other => panic!("the waiting run never took its turn once the lock was free: {other:?}"),
            }
        });
        assert_eq!(stand.started_naming(&["shutdown"]), 0, "a shut-down during another run's hold would be that run's simulator, shut under it");
        assert_eq!(stand.ran().len(), 1, "the run ran its program once the lock was free");
        assert_eq!(std::fs::read_to_string(&marker).unwrap(), "", "the boot it found stays not a run's: the file says so for the next run");
    }

    /// A claim of exactly the second `at`: what a run's call claims when it ran within that one second.
    fn claim_of(at: &str) -> Claim {
        Claim { from: at.to_string(), through: at.to_string() }
    }

    /// The claim the lock file `marker` hands on now.
    fn claimed_in(marker: &Path) -> Option<Claim> {
        handed_on(&std::fs::read_to_string(marker).unwrap())
    }

    /// An earlier run of this command booted the simulator `NEW` a minute ago, claimed that boot in its lock
    /// file, and left it running for a test of another run: the boot's record, which the next run finds.
    fn left_running_by_an_earlier_run(stand: &StandIn, marker: &Path) -> String {
        let at = stamp(-60);
        stand.set("NEW", "Booted", Some(&at));
        std::fs::write(marker, said_of(Some(&claim_of(&at)))).unwrap();
        at
    }

    /// A simulator booted outside the lock is left running: the run finds its boot is no run's, runs its
    /// program on it as the runs agree it may, and neither shuts it down nor claims its boot — it leaves
    /// the lock file saying so, for the next run to read.
    #[test]
    fn a_simulator_booted_outside_the_lock_is_left_running() {
        let stand = StandIn::answers(machine(&["NEW"])); // Booted at T1, which no claim names: not a run's.
        let (_locks, folder) = lock_folder("left-running");
        let marker = crate::filelock::for_id(&folder, "NEW");
        std::fs::write(&marker, said_of(Some(&claim_of(&stamp(-120))))).unwrap(); // a claim of a boot long gone
        assert_eq!(drive(&stand, &folder), ExitCode::SUCCESS);
        assert_eq!(stand.started_naming(&["shutdown"]), 0, "a run shut down a simulator no run of its command booted");
        assert_eq!(stand.state("NEW"), "Booted", "the run outside the lock keeps the simulator it booted");
        assert_eq!(std::fs::read_to_string(&marker).unwrap(), "", "the file now says, for the next run, that this boot is no run's");
        assert_eq!(stand.ran().len(), 1, "the run ran its program on it all the same, under the lock");
    }

    /// The mirror, so the leaving test means something: a simulator this run booted under its own lock is
    /// shut down when the run ends — and its claim ends with it, the file written back with none to hand on.
    #[test]
    fn a_simulator_a_run_booted_under_its_own_lock_is_shut_down_when_the_run_ends() {
        let stand = StandIn::answers(machine(&[]));
        let (_locks, folder) = lock_folder("own-boot");
        let marker = crate::filelock::for_id(&folder, "NEW");
        assert_eq!(drive(&stand, &folder), ExitCode::SUCCESS);
        assert_eq!(stand.started_naming(&["shutdown", "NEW"]), 1, "a boot this run made is this run's to undo");
        assert_eq!(stand.state("NEW"), "Shutdown", "it shut down what it booted, once nothing used it");
        assert!(claimed_in(&marker).is_none(), "the boot this run claimed is shut down and the file still hands its claim on: {:?}", claimed_in(&marker));
    }

    /// A boot an earlier run of this command claimed and left running, its claim in the lock file: the next
    /// run finds that very boot, claims it by the file, and shuts it down once nothing uses it.
    #[test]
    fn a_boot_an_earlier_run_left_running_is_shut_down_by_the_next_once_nothing_uses_it() {
        let stand = StandIn::answers(machine(&[]));
        let (_locks, folder) = lock_folder("handed-on");
        let marker = crate::filelock::for_id(&folder, "NEW");
        left_running_by_an_earlier_run(&stand, &marker);
        assert_eq!(drive(&stand, &folder), ExitCode::SUCCESS);
        assert_eq!(stand.started_naming(&["boot"]), 0, "the boot was found running, not made");
        assert_eq!(stand.started_naming(&["shutdown", "NEW"]), 1, "the boot the lock file handed on is the runs' to undo");
        assert_eq!(stand.state("NEW"), "Shutdown");
    }

    /// The lock folder is the machine's, and the runner of an older checkout names the boot it left running
    /// by the one second `simctl` recorded it in, written here as that runner writes it. The next run reads
    /// that line as a claim of that one second: the very boot recorded then is shut down once nothing uses
    /// it, and a boot recorded at any other second is left running.
    #[test]
    fn a_boot_the_lock_file_names_by_its_one_second_is_claimed_for_that_second_alone() {
        let (_locks, folder) = lock_folder("one-second");
        let marker = crate::filelock::for_id(&folder, "NEW");
        let at = stamp(-60);
        let named = StandIn::answers(machine(&[]));
        named.set("NEW", "Booted", Some(&at));
        std::fs::write(&marker, format!("booted at {at}\n")).unwrap();
        assert_eq!(drive(&named, &folder), ExitCode::SUCCESS);
        assert_eq!(named.started_naming(&["shutdown", "NEW"]), 1, "the boot the one-second line names was left running with no claim");
        assert_eq!(named.state("NEW"), "Shutdown");
        let other = StandIn::answers(machine(&[]));
        other.set("NEW", "Booted", Some(&at));
        std::fs::write(&marker, "booted at 2026-01-01T00:00:00Z\n").unwrap();
        assert_eq!(drive(&other, &folder), ExitCode::SUCCESS);
        assert_eq!(other.started_naming(&["shutdown"]), 0, "a run shut down a boot the one-second line does not name");
        assert_eq!(other.state("NEW"), "Booted");
    }

    /// An earlier run claimed its boot and handed the claim on, and the next run finds that boot still under
    /// way, listed with no `lastBootedAt` yet: no look can tell it from the claimed boot, so the claim is
    /// kept, and nothing is shut down on it. Once `simctl` has timed the boot at the claimed second, the run
    /// after shuts it down.
    #[test]
    fn a_handed_claim_is_kept_while_the_boot_found_is_not_timed_yet() {
        let stand = StandIn::answers(machine(&[]));
        let (_locks, folder) = lock_folder("untimed");
        let marker = crate::filelock::for_id(&folder, "NEW");
        let earlier = left_running_by_an_earlier_run(&stand, &marker);
        stand.set("NEW", "Booting", None);
        assert_eq!(drive(&stand, &folder), ExitCode::SUCCESS);
        assert_eq!(stand.started_naming(&["shutdown"]), 0, "a run shut down a boot no look could name yet");
        assert_eq!(claimed_in(&marker), Some(claim_of(&earlier)), "the claim was dropped while the boot it may name was untimed");
        stand.set("NEW", "Booted", Some(&earlier));
        assert_eq!(drive(&stand, &folder), ExitCode::SUCCESS);
        assert_eq!(stand.started_naming(&["shutdown", "NEW"]), 1, "the boot, timed at the claimed second, was left running with no claim");
        assert_eq!(stand.state("NEW"), "Shutdown");
    }

    /// A boot the lock file hands on, with a test of another run starting in it while the suite runs:
    /// shutting it down would fail that test, so the simulator is left running, and the claim stays in the
    /// file for the run after.
    #[test]
    fn a_test_running_in_a_simulator_keeps_it_running() {
        let stand = StandIn::answers(machine(&[]));
        let (_locks, folder) = lock_folder("test-inside");
        let marker = crate::filelock::for_id(&folder, "NEW");
        let earlier = left_running_by_an_earlier_run(&stand, &marker);
        stand.a_test_of_another_run_starts_during_the_program();
        assert_eq!(drive(&stand, &folder), ExitCode::SUCCESS);
        assert_eq!(stand.ran(), [vec![PROGRAM.to_string(), "test".to_string(), "id=NEW".to_string()]], "the run took the simulator whose boot was handed on");
        assert_eq!(stand.started_naming(&["shutdown"]), 0, "a run shut down the simulator a test of another run is running in");
        assert_eq!(stand.state("NEW"), "Booted");
        assert!(claimed_in(&marker).is_some_and(|claimed| claimed.names(&earlier)), "the boot stays claimed, left running for the test that shows");
    }

    /// A claimed boot ends under clean-up's own shutdown, before `simctl` can act on it — the shutdown
    /// answers non-zero, as `simctl` answers a simulator that does not run: the suite passed, and a boot
    /// that ended under clean-up is no failure of the run that passed on it.
    #[test]
    fn a_simulator_that_stops_during_clean_up_does_not_fail_the_run_that_passed_on_it() {
        let stand = StandIn::answers(machine(&[]));
        stand.stops_as_it_is_shut_down();
        let (_locks, folder) = lock_folder("stops-in-clean-up");
        assert_eq!(
            on_simulator(&stand, &folder, PROGRAM, &ARGS),
            Ok(ExitCode::SUCCESS),
            "the suite passed; the simulator going down during clean-up failed it anyway"
        );
        assert_eq!(stand.started_naming(&["shutdown", "NEW"]), 1, "the run asked for the shutdown, the boot being its own");
        assert_eq!(stand.state("NEW"), "Shutdown", "stopped before the run could shut it down, and shut down it is");
    }

    /// The other half of the same rule: a `shutdown` answered non-zero on a simulator that runs still —
    /// a boot that will not end — is the run's own failure to undo its boot, and stands as a failure.
    #[test]
    fn a_simulator_refusing_to_shut_down_while_it_runs_is_still_a_failing_run() {
        let stand = StandIn::answers(machine(&[]));
        stand.refuses_to_shut_down();
        let (_locks, folder) = lock_folder("refuses-shutdown");
        let marker = crate::filelock::for_id(&folder, "NEW");
        assert_eq!(
            on_simulator(&stand, &folder, PROGRAM, &ARGS),
            Err("the iPhone simulator iPhone 17 (NEW), which a run of the suite booted, would not shut down".to_string())
        );
        assert_eq!(stand.state("NEW"), "Booted", "the simulator that will not come down runs on, as the failure says");
        assert!(claimed_in(&marker).is_some_and(|claimed| claimed.names(&stand.boot_stamp())), "the boot stays claimed, for a later run to undo");
    }

    /// The run boots the simulator itself, and its claim is in the lock file while its program runs; during
    /// the suite a hand ends that boot and boots the simulator again. The claim names the run's own boot and
    /// no later one: the hand's boot is left running, and the claim handed on names no boot that runs.
    #[test]
    fn a_boot_that_replaced_the_one_the_run_made_is_left_running_and_never_claimed() {
        let stand = StandIn::answers(machine(&[]));
        let (_locks, folder) = lock_folder("hand-replaces-own");
        let marker = crate::filelock::for_id(&folder, "NEW");
        stand.the_program_reads(&marker);
        stand.booted_again_by_a_hand_during_the_program();
        assert_eq!(drive(&stand, &folder), ExitCode::SUCCESS);
        let boots = stand.boots();
        let [own, hands] = boots.as_slice() else { panic!("the run's boot and the hand's, in that order: {boots:?}") };
        let claimed = handed_on(&stand.said_while_the_program_ran()).expect("the lock file named no claim while the program ran");
        assert!(claimed.names(own), "the claim the suite ran under is not the run's own boot: {claimed:?}, {own}");
        assert!(!claimed.names(hands), "the claim reaches past the run's own boot to the hand's: {claimed:?}, {hands}");
        assert_eq!(stand.started_naming(&["shutdown"]), 0, "a run shut down a boot it did not make: the hand's replacement of its own");
        assert_eq!(stand.state("NEW"), "Booted", "the boot the hand made runs on for the hand");
        assert_eq!(claimed_in(&marker), Some(claimed), "the file hands on the run's claim, which names no boot that runs");
    }

    /// The same rule for a boot the lock file hands on: the run claims that very boot, the file says so
    /// while its program runs, and during the suite a hand ends it and boots the simulator again. The
    /// handed claim does not reach the replacement, which is left running.
    #[test]
    fn a_boot_that_replaced_the_one_the_lock_file_handed_on_is_left_running() {
        let stand = StandIn::answers(machine(&[]));
        let (_locks, folder) = lock_folder("hand-replaces-handed");
        let marker = crate::filelock::for_id(&folder, "NEW");
        let earlier = left_running_by_an_earlier_run(&stand, &marker);
        stand.the_program_reads(&marker);
        stand.booted_again_by_a_hand_during_the_program();
        assert_eq!(drive(&stand, &folder), ExitCode::SUCCESS);
        let claimed = handed_on(&stand.said_while_the_program_ran()).expect("the lock file named no claim while the program ran");
        assert!(claimed.names(&earlier), "the run did not claim the boot the file handed on: {claimed:?}, {earlier}");
        assert!(!claimed.names(&stand.boot_stamp()), "the claim reaches the hand's boot: {claimed:?}");
        assert_eq!(stand.started_naming(&["shutdown"]), 0, "a run shut down a boot it did not make: the hand's replacement of the handed one");
        assert_eq!(stand.state("NEW"), "Booted", "the boot the hand made runs on for the hand");
    }

    /// The hand's moment falls between this run's own `boot` and the first look after it: the hand ends
    /// the boot the call made and boots the simulator again, recorded later than the call can have run. A
    /// boot outside the seconds of the run's own call is no boot the call made, whoever made it: the suite
    /// runs under it all the same, and it is left running, the claim naming only the run's own boot.
    #[test]
    fn a_boot_a_hand_made_before_the_run_could_record_its_own_is_left_running_and_unclaimed() {
        let stand = StandIn::answers(machine(&[]));
        stand.after_its_next_boot(&[AtTheLook::Replaced]);
        let (_locks, folder) = lock_folder("hand-beats-the-record");
        let marker = crate::filelock::for_id(&folder, "NEW");
        assert_eq!(drive(&stand, &folder), ExitCode::SUCCESS);
        assert_eq!(
            stand.started_naming(&["shutdown"]),
            0,
            "a run shut down a boot its own call cannot have made: the hand's, replacing the run's before the run's look could place it"
        );
        assert_eq!(stand.state("NEW"), "Booted", "the boot the hand made runs on for the hand");
        let claimed = claimed_in(&marker).expect("the file hands on what the run claimed");
        assert!(!claimed.names(&stand.boot_stamp()), "the claim the file hands on names the hand's boot: {claimed:?}");
        assert_eq!(stand.ran().len(), 1, "the suite ran under it all the same");
    }

    /// An earlier run's boot, which the lock file hands on, ends after this run took it and before the
    /// readiness call; `simctl bootstatus -b`, the run's own command, finds a stopped simulator and boots
    /// it again, as `-b` says it does. That boot is the call's own, claimed by the call's own seconds, and
    /// the run shuts it down when it ends, as it shuts down any boot of its own.
    #[test]
    fn a_boot_the_readiness_call_made_is_claimed_as_the_run_s_own_and_shut_down() {
        let stand = StandIn::answers(machine(&[]));
        let (_locks, folder) = lock_folder("readiness-booted-again");
        let marker = crate::filelock::for_id(&folder, "NEW");
        left_running_by_an_earlier_run(&stand, &marker);
        stand.its_boot_ends_once_asked_under(&marker);
        assert_eq!(drive(&stand, &folder), ExitCode::SUCCESS);
        assert_eq!(stand.started_naming(&["shutdown", "NEW"]), 1, "the boot this run's own readiness call made is this run's to undo");
        assert_eq!(stand.state("NEW"), "Shutdown");
        assert!(claimed_in(&marker).is_none(), "the readiness call's boot was shut down with the run: the file hands on no claim of a boot that is gone");
    }

    /// The look after the run's own boot does not answer at all. The run cannot take its turn on a simulator
    /// whose state it cannot read, and it leaves no boot of its own running for want of a look: the one
    /// give-back looks again, finds the boot its call made, and shuts it down, and the run fails with the
    /// look's own failure.
    #[test]
    fn a_failed_look_at_the_run_s_own_boot_leaves_that_boot_undone_and_fails_the_run() {
        let stand = StandIn::answers(machine(&[]));
        stand.after_its_next_boot(&[AtTheLook::Fails]);
        let (_locks, folder) = lock_folder("record-fails");
        let failure = on_simulator(&stand, &folder, PROGRAM, &ARGS).unwrap_err();
        assert!(failure.contains("xcrun simctl list --json failed"), "the look's own failure did not reach the run: {failure}");
        assert_eq!(stand.started_naming(&["shutdown", "NEW"]), 1, "a boot of the run's own was left booted for want of a look");
        assert_eq!(stand.state("NEW"), "Shutdown", "the run gave back the boot it made");
        assert!(stand.ran().is_empty(), "the run failed before its program, as the look's failure says");
    }

    /// The look after the run's own boot does not answer, and by then a test of another run is running in
    /// the simulator. The run fails with the look's failure and leaves the simulator running for that test,
    /// and its claim stays in the lock file: the next run, once the test is gone, shuts the boot down as the
    /// runs' own.
    #[test]
    fn a_boot_kept_running_by_a_test_after_a_failed_look_is_handed_to_the_next_run() {
        let stand = StandIn::answers(machine(&[]));
        stand.after_its_next_boot(&[AtTheLook::Fails]);
        stand.with_jobs(XCTEST_JOBS);
        let (_locks, folder) = lock_folder("kept-after-a-failed-look");
        let failure = on_simulator(&stand, &folder, PROGRAM, &ARGS).unwrap_err();
        assert!(failure.contains("xcrun simctl list --json failed"), "the look's own failure did not reach the run: {failure}");
        assert_eq!(stand.started_naming(&["shutdown"]), 0, "a run shut down a simulator a test of another run runs in");
        assert_eq!(stand.state("NEW"), "Booted");
        stand.with_jobs(NO_JOBS);
        assert_eq!(drive(&stand, &folder), ExitCode::SUCCESS);
        assert_eq!(stand.started_naming(&["shutdown", "NEW"]), 1, "the next run found the boot unclaimed: the run that made it handed nothing on");
        assert_eq!(stand.state("NEW"), "Shutdown");
    }

    /// The look after the run's own boot does not answer, and in that moment a hand ends the run's boot and
    /// boots the simulator again. The give-back's look finds a boot recorded outside the seconds of the run's
    /// own call: the hand's, which is left running.
    #[test]
    fn a_hands_boot_that_replaced_the_run_s_own_as_a_look_failed_is_left_running() {
        let stand = StandIn::answers(machine(&[]));
        stand.after_its_next_boot(&[AtTheLook::Replaced, AtTheLook::Fails]);
        let (_locks, folder) = lock_folder("replaced-as-a-look-failed");
        let failure = on_simulator(&stand, &folder, PROGRAM, &ARGS).unwrap_err();
        assert!(failure.contains("xcrun simctl list --json failed"), "the look's own failure did not reach the run: {failure}");
        assert_eq!(stand.started_naming(&["shutdown"]), 0, "the run shut down a boot recorded outside its own call's seconds: the hand's");
        assert_eq!(stand.state("NEW"), "Booted", "the hand's boot runs on for the hand");
    }

    /// The readiness call boots again an earlier run's boot that ended under this run, and the look after it
    /// does not answer — the give-back's own look, which cannot decide, so nothing is shut down. The claim
    /// of the readiness call's boot stays in the lock file all the same: the next run shuts that boot down.
    #[test]
    fn a_boot_the_readiness_call_made_stays_claimed_when_the_look_after_it_fails() {
        let stand = StandIn::answers(machine(&[]));
        let (_locks, folder) = lock_folder("readiness-look-fails");
        let marker = crate::filelock::for_id(&folder, "NEW");
        left_running_by_an_earlier_run(&stand, &marker);
        stand.its_boot_ends_once_asked_under(&marker);
        stand.after_its_next_boot(&[AtTheLook::Fails]);
        let failure = on_simulator(&stand, &folder, PROGRAM, &ARGS).unwrap_err();
        assert!(failure.contains("xcrun simctl list --json failed"), "the look's own failure did not reach the run: {failure}");
        assert_eq!(stand.started_naming(&["bootstatus"]), 1, "the readiness call ran, and booted the simulator again");
        assert_eq!(stand.started_naming(&["shutdown"]), 0);
        assert_eq!(drive(&stand, &folder), ExitCode::SUCCESS);
        assert_eq!(stand.started_naming(&["shutdown", "NEW"]), 1, "the next run found the readiness call's boot unclaimed");
        assert_eq!(stand.state("NEW"), "Shutdown");
    }

    /// The readiness call boots again an earlier run's boot that ended under this run, and then answers that
    /// the boot did not finish; a test of another run has started in the simulator by then. The run fails with
    /// the call's failure and leaves the simulator running for that test, and the claim of the call's boot
    /// stays in the lock file, made whatever the call answered: the next run shuts that boot down.
    #[test]
    fn a_boot_the_readiness_call_made_stays_claimed_when_that_call_fails() {
        let stand = StandIn::answers(machine(&[]));
        let (_locks, folder) = lock_folder("readiness-call-fails");
        let marker = crate::filelock::for_id(&folder, "NEW");
        left_running_by_an_earlier_run(&stand, &marker);
        stand.its_boot_ends_once_asked_under(&marker);
        stand.its_readiness_call_boots_it_and_fails();
        stand.a_test_of_another_run_starts_as_readiness_boots_it();
        assert_eq!(on_simulator(&stand, &folder, PROGRAM, &ARGS), Err("the iPhone simulator iPhone 17 (NEW) did not finish booting".to_string()));
        assert_eq!(stand.started_naming(&["shutdown"]), 0, "a run shut down a simulator a test of another run runs in");
        stand.with_jobs(NO_JOBS);
        assert_eq!(drive(&stand, &folder), ExitCode::SUCCESS);
        assert_eq!(stand.started_naming(&["shutdown", "NEW"]), 1, "the next run found the readiness call's boot unclaimed");
        assert_eq!(stand.state("NEW"), "Shutdown");
    }

    /// An earlier run's boot, which the lock file hands on, ends after this run took it, and the readiness
    /// call then cannot start, while a hand outside the lock boots the simulator in that very second. A call
    /// that never started booted nothing, so the run claims nothing by it: it keeps the claim it had, which
    /// names the earlier boot, leaves the hand's boot running, and fails with the call's own words.
    #[test]
    fn a_readiness_call_that_could_not_start_claims_nothing() {
        let stand = StandIn::answers(machine(&[]));
        let (_locks, folder) = lock_folder("readiness-cannot-start");
        let marker = crate::filelock::for_id(&folder, "NEW");
        let earlier = left_running_by_an_earlier_run(&stand, &marker);
        stand.its_boot_ends_once_asked_under(&marker);
        stand.its_readiness_call_cannot_start_as_a_hand_boots_it();
        assert_eq!(on_simulator(&stand, &folder, PROGRAM, &ARGS), Err("could not run xcrun simctl bootstatus: xcrun could not be started".to_string()));
        assert_eq!(stand.started_naming(&["shutdown"]), 0, "a run shut down a hand's boot by the seconds of a readiness call that never started");
        assert_eq!(stand.state("NEW"), "Booted", "the hand's boot runs on for the hand");
        assert_eq!(claimed_in(&marker), Some(claim_of(&earlier)), "the file hands on a claim made by a call that never started");
    }

    /// The line the stand-in's script stands on, drawn by the machine as it is: a program that is not
    /// there never starts, `Command::spawn` fails for it, and `start` gives that as its own `Err`, never as
    /// the answer of a program that started. Nothing starts here: the path names nothing.
    #[test]
    fn a_program_that_cannot_start_is_no_answer_of_a_started_one() {
        let missing = Scratch::new("simulator-missing-tool");
        let tool = missing.0.join("no-such-tool");
        let started = Simctl.start(tool.to_str().unwrap(), &[]);
        assert!(started.is_err(), "a program that never started answered as one that did: {started:?}");
    }

    /// The lock goes to the program the run starts, so a program outliving its run holds the simulator
    /// against the runs after it. Here the shape stands out through the real seam: the program says it is
    /// up, puts a process of its own to wait until released, and ends — that end is the run's end, the
    /// wrapper dying while its program lives on — and the test sees the lock held all the while the
    /// process runs, and free once it has ended itself.
    #[test]
    fn a_program_outliving_its_run_holds_the_lock_the_run_handed_it() {
        let (scratch, folder) = lock_folder("outliving-program");
        let marker = crate::filelock::for_id(&folder, "NEW");
        let alive = scratch.0.join("alive");
        let release = scratch.0.join("release");
        // The program: it says it is up, puts a process of its own to wait until released, and ends —
        // its process outliving it. The job's own `< /dev/null` is what narrows the proof: the job lets
        // go of the input, so only the descriptor above the streams — the one the run hands the program
        // — can carry the lock into it and hold it past the run. Every step waits on a file, never on
        // time; the process gives itself over at a minute at the latest, whatever the test below goes
        // on to do.
        let script =
            format!("touch {}; ( i=0; while [ ! -e {} ] && [ $i -lt 600 ]; do sleep 0.1; i=$((i+1)); done ) < /dev/null &", alive.display(), release.display());
        let (ended, run_ended) = std::sync::mpsc::channel();
        let held_by_run = marker.clone();
        let runner = std::thread::spawn(move || {
            let lock = crate::filelock::hold(&held_by_run).expect("the test holds what a run hands to its program");
            let started = Simctl.run_program("/bin/sh", &["-c".to_string(), script], &lock).is_ok();
            drop(lock); // the run ends, wrapper and all, while the program's process lives on
            let _ = ended.send(started);
        });
        assert!(craftbridge_process::poll_until(PATIENCE, || alive.exists()), "the program never said it started");
        assert!(run_ended.recv().expect("the run ended, its program left running"), "the program could not start");
        assert!(runner.join().is_ok(), "the run carrying the lock to its program could not be waited on");
        assert!(
            crate::filelock::held(&marker).expect("the machine answers whether the lock is held"),
            "the lock let go when its run ended while the program it started still lives: a run taking its turn now would wait for nothing"
        );
        std::fs::write(&release, "").expect("the test releases the program's process");
        assert!(
            craftbridge_process::poll_until(PATIENCE, || !crate::filelock::held(&marker).unwrap()),
            "the lock stayed held after the program's own process ended"
        );
    }

    /// What the program a run starts reads, it reads from the caller: the lock crossed on a descriptor
    /// above the streams, so the input stands free for whoever ran the command. The test binary cannot
    /// say what its own input holds, so this test is the caller of a second run of itself, started with
    /// its input already in a file — as `craftbridge_process::rerun` starts an `#[ignore]`d child, except
    /// that `rerun` hands a child extra variables and reads its streams, and cannot give it a descriptor.
    /// The child holds a lock the way a run holds one and starts its program through the same seam; the
    /// program reads its input and writes back what it read; this test weighs those words against the
    /// ones it put in the file itself.
    #[test]
    fn a_program_run_through_the_entrypoint_reads_the_input_its_caller_gives() {
        let scratch = Scratch::new("simulator-caller-input");
        let words = "words the caller gave\n";
        let words_file = scratch.0.join("words");
        std::fs::write(&words_file, words).unwrap();
        let read_back = scratch.0.join("read-back");
        let child = Command::new(std::env::current_exe().unwrap())
            .args(["--exact", "simulator::tests::the_child_whose_program_reads_its_input", "--ignored", "--test-threads=1"])
            .env("CRAFTBRIDGE_SIMULATOR_CALLER_READ_BACK", &read_back)
            .stdin(Stdio::from(std::fs::File::open(&words_file).unwrap()))
            .output()
            .unwrap();
        let answer = format!("{}{}", String::from_utf8_lossy(&child.stdout), String::from_utf8_lossy(&child.stderr));
        assert!(child.status.success(), "the child whose program reads its input did not pass: {answer}");
        assert!(answer.contains("running 1 test"), "the child ran no test, so it proved nothing: {answer}");
        assert_eq!(
            std::fs::read_to_string(&read_back).unwrap(),
            words.trim_end(),
            "the program run through the entrypoint read something other than its caller's input"
        );
    }

    /// The child half of `a_program_run_through_the_entrypoint_reads_the_input_its_caller_gives`: its
    /// input is a file its caller chose, it holds a simulator lock the way a run holds one, and it starts
    /// its program through the very seam a run starts its program through. The program reads its input
    /// and writes what it read where the caller said to look.
    #[test]
    #[ignore = "run by a_program_run_through_the_entrypoint_reads_the_input_its_caller_gives, which gives the child its input"]
    fn the_child_whose_program_reads_its_input() {
        let read_back = std::env::var_os("CRAFTBRIDGE_SIMULATOR_CALLER_READ_BACK").expect("the caller names where the program writes what it read");
        let (_locks, folder) = lock_folder("caller-input-child");
        let marker = crate::filelock::for_id(&folder, "NEW");
        let lock = crate::filelock::hold(&marker).expect("the child holds a lock the way a run holds one");
        let script = "read -r line; printf %s \"$line\" > \"$1\"";
        let ended = Simctl
            .run_program("/bin/sh", &["-c".to_string(), script.to_string(), "simulator".to_string(), read_back.to_string_lossy().to_string()], &lock)
            .expect("the child's program started");
        assert!(ended.success(), "the program ended badly: {ended}");
    }

    /// Clean-up's look inside the simulator answers, and while it is being asked a hand ends the claimed
    /// boot and boots the simulator again. The look at the boot comes after that question, and the shutdown
    /// is asked only if the simulator runs the boot the claim names: what this shutdown would stop is the
    /// hand's boot, so none is asked, and the simulator runs on.
    #[test]
    fn a_boot_replaced_as_clean_up_asks_what_it_runs_is_left_running() {
        let stand = StandIn::answers(machine(&[]));
        stand.a_hand_reboots_it_as_it_is_asked_what_it_runs();
        let (_locks, folder) = lock_folder("hand-before-shutdown");
        assert_eq!(drive(&stand, &folder), ExitCode::SUCCESS);
        assert_eq!(stand.started_naming(&["shutdown"]), 0, "clean-up shut down a boot no rule here lets it shut down: the hand's, made after the last look");
        assert_eq!(stand.state("NEW"), "Booted", "the hand's boot runs on for the hand");
    }

    /// Clean-up's look inside the simulator answers and the claimed boot then ends, so the look at the boot
    /// finds the simulator stopped; a hand boots it straight after. The look found nothing to shut down, so
    /// nothing is asked, and the hand's boot runs on.
    #[test]
    fn a_simulator_found_stopped_at_the_last_look_is_not_asked_to_shut_down() {
        let stand = StandIn::answers(machine(&[]));
        stand.its_boot_ends_once_asked_after_the_program();
        stand.a_hand_boots_it_once_seen_stopped();
        let (_locks, folder) = lock_folder("stopped-at-the-last-look");
        assert_eq!(drive(&stand, &folder), ExitCode::SUCCESS);
        assert_eq!(stand.started_naming(&["shutdown"]), 0, "clean-up asked for a shutdown its last look found nothing to shut down for");
        assert_eq!(stand.state("NEW"), "Booted", "the hand's boot runs on for the hand");
    }

    /// The claim ends with its boot. The run's own boot ends while its program runs; clean-up's first look
    /// at the simulator — the one that decides — finds it stopped, and straight after that look a hand
    /// outside the lock boots it again, recorded in the very last second the claim in the lock file names.
    /// The turn ended on the first look, so the run never saw this boot: the file keeps no claim whose
    /// boot has gone, and the run that comes after leaves the hand's boot running, owning nothing that
    /// names it.
    #[test]
    fn a_claim_ends_with_its_boot_and_hands_nothing_to_a_boot_made_after() {
        let stand = StandIn::answers(machine(&[]));
        stand.its_boot_ends_during_the_program();
        let (_locks, folder) = lock_folder("claim-ends-with-boot");
        let marker = crate::filelock::for_id(&folder, "NEW");
        stand.a_hand_boots_it_in_the_claim_once_its_boot_was_seen_gone(&marker, 1);
        assert_eq!(drive(&stand, &folder), ExitCode::SUCCESS, "clean-up failed a suite whose boot had simply ended");
        assert!(
            claimed_in(&marker).is_none(),
            "the file hands on the claim of a boot clean-up watched leave: a boot recorded in its last second now stands claimed by a run that never made it"
        );
        assert_eq!(stand.state("NEW"), "Booted", "the hand's boot is recorded within the seconds the claim named");
        assert_eq!(drive(&stand, &folder), ExitCode::SUCCESS);
        assert_eq!(stand.started_naming(&["shutdown"]), 0, "a later run shut down a boot made after the claim it read had already ended");
        assert_eq!(stand.state("NEW"), "Booted", "the hand's boot runs on for the hand");
    }

    /// The run's own boot ends while its program runs, and the simulator's launchd could not even be asked.
    /// The give-back reads the simulator's state before it asks the launchd anything, finds it stopped, and
    /// asks nothing of a simulator that runs no test, so the run that passed on it passes.
    #[test]
    fn the_give_back_asks_no_launchd_of_a_simulator_it_finds_stopped() {
        let stand = StandIn::answers(machine(&[]));
        stand.its_boot_ends_during_the_program();
        stand.launchd_cannot_be_asked();
        let (_locks, folder) = lock_folder("stopped-at-the-give-back");
        assert_eq!(
            on_simulator(&stand, &folder, PROGRAM, &ARGS),
            Ok(ExitCode::SUCCESS),
            "the suite passed; a question to a stopped simulator's launchd failed it"
        );
        assert_eq!(stand.started_naming(&["spawn"]), 0, "the give-back asked the launchd of a simulator its state showed stopped");
        assert_eq!(stand.started_naming(&["shutdown"]), 0, "a stopped simulator was asked to shut down");
        assert_eq!(stand.state("NEW"), "Shutdown");
    }

    /// Under its lock a run passes over a simulator that is gone, one a run outside the lock uses — asked
    /// with the state the listing under the lock reads — and one somebody else booted as this run booted
    /// it; it takes a running one with the claim the lock file hands on when that claim names its boot, and
    /// boots a stopped one itself, claiming that call's seconds.
    #[test]
    fn under_its_lock_a_run_passes_over_what_a_run_outside_the_lock_uses_or_booted_under_it() {
        let earlier = stamp(-60);
        let mut listed = machine(&["NEW"]); // NEW runs; NEWER stands by, stopped.
        set_state(&mut listed, "NEW", "Booted", Some(&earlier));
        let device = |udid: &str| Device { udid: udid.to_string(), name: "iPhone 17".to_string(), running: false };
        let free = StandIn::answers(listed.clone());
        assert_eq!(under_the_lock(&free, &listed, &device("NEW"), None).unwrap(), Held::Taken(None), "running and free, no claim handed on: it claims nothing");
        assert_eq!(
            under_the_lock(&free, &listed, &device("NEW"), Some(claim_of(&earlier))).unwrap(),
            Held::Taken(Some(claim_of(&earlier))),
            "running and free, with the claim of that very boot handed on: it claims that"
        );
        assert_eq!(
            under_the_lock(&free, &listed, &device("NEW"), Some(claim_of(&stamp(-120)))).unwrap(),
            Held::Taken(None),
            "a claim handed on of another boot is no claim of the boot found"
        );
        let tested = StandIn::answers(listed.clone());
        tested.with_jobs(XCTEST_JOBS);
        assert_eq!(under_the_lock(&tested, &listed, &device("NEW"), None).unwrap(), Held::PassedOver, "running, and a test of another run is in it");
        let stopped = StandIn::answers(listed.clone());
        let Held::Taken(Some(claimed)) = under_the_lock(&stopped, &listed, &device("NEWER"), None).unwrap() else { panic!("stopped and free, and not taken") };
        assert!(claimed.names(&stopped.boot_stamp()), "booted by this run, at a second its own call ran in: {claimed:?}");
        assert_eq!(stopped.started_naming(&["boot", "NEWER"]), 1, "and it is this run's boot the machine made");
        assert_eq!(stopped.state("NEWER"), "Booted");
        let beaten = StandIn::answers(listed.clone());
        beaten.boot_beats_the_run();
        assert_eq!(under_the_lock(&beaten, &listed, &device("NEWER"), None).unwrap(), Held::PassedOver, "booted by somebody else as this run booted it");
        assert_eq!(under_the_lock(&free, &listed, &device("NOSUCH"), None).unwrap(), Held::PassedOver, "gone while the run waited for it");
        let answers_nothing = StandIn::answers(listed.clone());
        answers_nothing.launchd_answers_nothing();
        assert!(under_the_lock(&answers_nothing, &listed, &device("NEW"), None).is_err(), "a look that could not answer takes nothing");
        assert_eq!(free.started_naming(&["spawn", "NEW"]), 3, "the running one was asked its own jobs once in each look under the lock");
        assert_eq!(free.started_naming(&["boot"]), 0, "a running simulator is not booted");
    }

    /// The wait looks at the simulator again after each pause until the look clears it, and a look that
    /// could not answer ends it with its failure.
    #[test]
    fn a_wait_looks_again_after_each_pause_until_the_simulator_is_free() {
        let wait = |answers: Vec<Result<Option<String>, String>>| {
            let mut answers = answers.into_iter();
            let (mut looks, mut pauses) = (0, 0);
            let mut look = || {
                looks += 1;
                answers.next().unwrap_or(Ok(None))
            };
            let ended = until_unused(&mut look, &mut || pauses += 1);
            (ended, looks, pauses)
        };
        let used = || Ok(Some(used_by_tests(&[XCTEST.to_string()])));
        assert_eq!(wait(vec![used(), used(), Ok(None)]), (Ok(()), 3, 2));
        assert_eq!(wait(vec![Ok(None)]), (Ok(()), 1, 0), "free at once: no pause");
        assert_eq!(
            wait(vec![used(), Err("the simulator's launchd could not answer".to_string())]),
            (Err("the simulator's launchd could not answer".to_string()), 2, 1)
        );
    }

    /// What a run claims, and the lock file's words for it: a claim names a boot recorded within its
    /// seconds and no other, a boot not timed yet among the others; a call's claim is the seconds of the
    /// run's own clock on either side of the call; the words hand a claim on whole; the one-second line an
    /// older checkout's runner writes, spelt here as it writes it, hands on the claim of that one second;
    /// and words that are not a claim's hand none on.
    #[test]
    fn a_claim_names_the_boots_of_its_seconds_and_the_lock_file_hands_it_on_whole() {
        let claim = Claim { from: "2026-12-05T06:32:52Z".to_string(), through: "2026-12-05T06:32:54Z".to_string() };
        assert!(claim.names("2026-12-05T06:32:53Z"), "a boot recorded within the call's seconds is the call's");
        assert!(!claim.names("2026-12-05T06:32:55Z"), "a boot recorded after the call's seconds is no boot of the call's");
        assert!(!claim.names(""), "a boot `simctl` has not timed yet is named by no claim");
        let (answered, call) = Claim::of_call(|| recorded_second(SystemTime::now()));
        assert!(call.names(&answered), "the second the call ran in falls outside its claim: {call:?}, {answered}");
        assert_eq!(said_of(Some(&claim)), "booted between 2026-12-05T06:32:52Z and 2026-12-05T06:32:54Z\n");
        assert_eq!(handed_on(&said_of(Some(&claim))), Some(claim.clone()), "the words hand the claim on whole");
        assert_eq!(said_of(None), "", "a run that claims nothing hands nothing on");
        assert_eq!(handed_on("booted at 2026-12-05T06:32:52Z\n"), Some(claim_of("2026-12-05T06:32:52Z")), "the one-second line claims that second");
        for not_a_claim in [
            "",
            "garbled",
            "booted at 2026-12-05T06:32:52Z",
            "booted between 2026-12-05T06:32:52Z\n",
            "booted between 2026-12-05T06:32:52Z and 2026-12-05T06:32:54Z",
        ] {
            assert_eq!(handed_on(not_a_claim), None, "{not_a_claim:?} hands on no claim");
        }
    }

    /// A boot falls inside a call's span only when it is written the way `simctl` writes a record, at a
    /// second the span holds: whole seconds since the epoch, UTC, as `simctl list --json` itself writes
    /// `lastBootedAt` — the reading is checked against dated epochs, a leap day and the example of a
    /// real machine's listing — and a stamp not of that writing falls in no span, which is the safe way
    /// to fall: a boot no look can place is named by no claim. So does any boot in a span whose ends are
    /// not of that writing, such as a lock file no run wrote may hold. Each of the three stamps is held to
    /// that writing by its own check: the misspellings of each still order inside the span as text, so
    /// only that check turns them away.
    #[test]
    fn a_boot_falls_in_a_call_only_if_recorded_within_its_seconds() {
        let at = |secs: u64| recorded_second(UNIX_EPOCH + Duration::from_secs(secs));
        assert_eq!(at(0), "1970-01-01T00:00:00Z");
        assert_eq!(at(951_782_400), "2000-02-29T00:00:00Z", "the leap day the algorithm must not skip");
        assert_eq!(at(1_796_452_374), "2026-12-05T06:32:54Z", "a second as its own machine's listing wrote one");
        assert!(
            recorded_in("2026-12-05T06:32:52Z", "2026-12-05T06:32:52Z", "2026-12-05T06:32:54Z"),
            "the call started in the second the boot was recorded in: it made it"
        );
        assert!(recorded_in("2026-12-05T06:32:54Z", "2026-12-05T06:32:52Z", "2026-12-05T06:32:54Z"), "and so of the second it ended in");
        assert!(
            !recorded_in("2026-12-05T06:32:51Z", "2026-12-05T06:32:52Z", "2026-12-05T06:32:54Z"),
            "a boot recorded before the call started is none of its doing"
        );
        assert!(!recorded_in("2026-12-05T06:32:55Z", "2026-12-05T06:32:52Z", "2026-12-05T06:32:54Z"), "and a boot recorded after it ended came from a hand");
        let (from, at, through) = ("2026-12-05T06:32:52Z", "2026-12-05T06:32:53Z", "2026-12-05T06:32:54Z");
        assert!(recorded_in(at, from, through), "written as `simctl` writes them, the boot falls in the span");
        // Without its `Z`, with a blank after it, or with a fraction of a second: no `simctl` writing, and
        // each still between the other two stamps as text.
        let misspelt = |stamp: &str| [stamp.trim_end_matches('Z').to_string(), format!("{stamp} "), stamp.replace('Z', ".5Z")];
        for boot in misspelt(at) {
            assert!(!recorded_in(&boot, from, through), "{boot:?} is no record and falls in no span");
        }
        for start in misspelt(from) {
            assert!(!recorded_in(at, &start, through), "a span from {start:?}, which no run wrote, holds no boot");
        }
        for end in misspelt(through) {
            assert!(!recorded_in(at, from, &end), "a span through {end:?}, which no run wrote, holds no boot");
        }
    }

    #[test]
    fn a_simulator_has_its_boot_while_it_is_booted_or_booting() {
        let mut listing = machine(&["OLD"]);
        listing["devices"]["ios-26-2"][0]["lastBootedAt"] = json!("2026-11-18T14:19:05Z");
        assert_eq!(booted_at(&listing, "OLD").as_deref(), Some("2026-11-18T14:19:05Z"));
        assert_eq!(booted_at(&listing, "NEW"), None, "shut down, it has no boot to compare");
        listing["devices"]["ios-26-10"][2]["state"] = json!("Booting");
        assert_eq!(booted_at(&listing, "NEW").as_deref(), Some(""), "booting, before simctl records the time");
        assert_eq!(booted_at(&listing, "NOSUCH"), None);
    }

    /// A program that names the simulator nowhere is refused, before any simulator is chosen or booted.
    #[test]
    fn a_program_that_names_no_simulator_is_refused() {
        let refusal = "names no program to run with {simulator} where the simulator's id goes: cargo xtask simulator -- <program> <argument>…";
        assert_eq!(naming_the_simulator(&[]).unwrap_err(), refusal);
        assert_eq!(naming_the_simulator(&["xcodebuild", "-destination", "platform=iOS Simulator", "test-without-building"]).unwrap_err(), refusal);
        assert_eq!(naming_the_simulator(&["{simulator}"]).unwrap_err(), refusal, "the program itself is no argument that names it");
        let named = ["xcodebuild", "-destination", "platform=iOS Simulator,id={simulator}"];
        assert_eq!(naming_the_simulator(&named).unwrap(), ("xcodebuild", &named[1..]));
    }

    #[test]
    fn the_id_goes_where_each_argument_says() {
        assert_eq!(
            with_simulator(&["-destination", "platform=iOS Simulator,id={simulator}", "test-without-building"], "E334"),
            ["-destination", "platform=iOS Simulator,id=E334", "test-without-building"]
        );
    }
}
