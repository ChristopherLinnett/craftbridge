//! The iPhone simulator the Swift Testing suite runs on: `cargo xtask simulator -- <program> <argument>…`
//! runs the program with every `{simulator}` in its arguments replaced by the id of one of the machine's
//! own iPhone simulators, and exits as the program does.
//!
//! The simulators are the machine's, shared by every run on it — another worktree's gate, a developer's or
//! an agent's own test run — so nothing here creates, deletes, erases or renames one. A run takes one that
//! is running already when one is free, and boots one only when none is: the newest iOS runtime's, so the
//! choice never rests on the order `simctl` happens to list its runtimes in. It shuts down only a boot a
//! run of this command made with its own `boot` under its lock, or one its lock file hands it, left by
//! an earlier run of it, and only once nothing
//! uses it: no run of this command holds it, and no test of another run runs in it, whoever started it.
//! The same look, made when a run chooses, keeps it off a simulator a run outside the lock has a test
//! running in: such a run boots its destination itself and shuts down what it booted when it ends, and
//! nothing holding a lock can wait that out. The run says which it did and why: it takes another available
//! iPhone of the used one's runtime, booting it under its own lock as it boots one it found stopped, or,
//! when the machine has no other of that runtime free, waits for the run using it to end and chooses again.
//!
//! Runs of this command take turns through the system's file locks in `CRAFTBRIDGE_SIMULATOR_LOCKS`
//! (`tools/env.sh`), which the system lets go however a run ends. A run holds one simulator's lock whole
//! while its program runs on it, so two runs never test on one simulator together, and the run on it
//! decides alone whether to shut down one it booted: a program may write into the simulator's own data
//! folder, which is every run's on that simulator — a Swift package's tests do, as their app sandbox,
//! unless given one of their own, as the `swift_test` stage gives them — and the engine's export journal
//! there lets one process hold it at a time. A run that finds its chosen simulator held waits for its
//! turn; what it looked at before waiting is stale once the lock is its own — the simulator may have been
//! booted, tested on and shut down meanwhile — so it looks at the state again under the lock, and boots a
//! simulator it finds stopped itself. Under the lock no other run of this command boots the simulator or
//! shuts it down, yet what a run may call a boot of the suite's is only a boot it can name, and a look
//! names a boot only by the seconds of the call that made it: the boot `simctl` records within the whole
//! seconds the run's own `boot` of a simulator it found stopped ran, or the boot `simctl bootstatus -b`
//! records within its own seconds when that call found the simulator down and booted it again, or, when
//! the run took the simulator running and the lock file named that very boot, the boot the file hands
//! over with the lock as one a run of this command left for the next. A boot recorded outside those
//! seconds came from a hand outside the lock, whoever shut the simulator down and booted it in between;
//! and a boot no look can place in a call's seconds is no boot of the run's, whoever made it — and a run
//! that shut down every boot its lock saw would stop a hand-started run under its own tests. What the
//! seconds cannot split stands open, and it is little: `lastBootedAt` keeps whole seconds, UTC, so a
//! hand that ends the run's boot and boots the simulator again within the same whole second the run's
//! own call was recorded in reads as the call's own; and while the readiness call itself runs, the
//! command and a hand that found the simulator down make the same boot to the same listing, and the
//! call's own seconds must stand for the call having made it. A boot the run cannot name runs on, and
//! the file says no run of this command caused it; the hand that made it ends it, as `xcodebuild` shuts
//! down what it booted. The same lock file says, with
//! the boot `simctl` records (`lastBootedAt`), that a run of this command caused the boot the simulator
//! has: the run holding the lock at the shutdown decision shuts it down, and a boot a run left running
//! for another's use is the runs' when the next run finds that very boot. A run that takes no lock —
//! `xcodebuild` started by hand, which boots its destination itself, and shuts down when it ends a
//! simulator it booted — is seen where it shows in the simulator it uses, and nothing about it is decided
//! without that showing: while a test of it runs in the simulator, the simulator is used from outside the
//! lock, at both the decisions that read it — whether to take it, and whether to shut it down.
//!
//! What the command reads is what the runs and the simulators themselves say, and nothing else about the
//! machine: the lock files of the paragraph above, the state `simctl list --json` keeps — which runtimes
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
//! What that leaves unseen of a run started by hand outside the lock, the command says plainly: it sees
//! such a run only while a test of it runs inside a running simulator. It is not seen naming a simulator
//! in its arguments at all — not before its tests start, not after they end and before its `xcodebuild`
//! shuts down what it booted, and not while the simulator it named is still shut — and a run naming its
//! destination by device name, not id, is no better seen: a name belongs to no one simulator, so no rule
//! can tell that such a run would take this one, or has. Such a run may boot and shut down under a suite
//! already running on the simulator, and fail that suite, in the moments no test of it shows; the one
//! look narrows that harm to those moments, and closes it for every run of this command, which stands in
//! no window beside its own lock. Clean-up answers for its shutdown the way the record answers for a
//! boot: the boot is looked at once more, just before the shutdown is asked, and only the boot the run's
//! claim names is shut down — `simctl shutdown` names the simulator, never the boot, so the breath from
//! that last look to the shutdown is the last window, and a hand replacing the boot inside it goes down
//! with it. So does a hand replacing it in the moment of a look that could not answer, on the path where
//! a run gives back its own unrecordable boot on the spot: the merge base's check of the machine's own
//! processes, which could name a hand whose command line named the simulator and refuse a shutdown of
//! that hand's boot, was given up on purpose, at this issue's first line — the command reads simulators
//! and what they read of themselves, and never the machine's table of processes — and these two moments
//! are what that giving-up costs, the one look inside the simulator standing between them and a test of
//! another run. What the lock and the boot record hold whatever runs stand outside
//! them: a run never takes and never shuts down a simulator another run of it holds the lock for, and
//! never shuts down a boot it did not cause.

use serde_json::Value;
use std::fs::File;
use std::path::Path;
use std::process::{Command, ExitCode, ExitStatus, Output};

/// What a program's arguments say where the simulator's id goes.
const PLACEHOLDER: &str = "{simulator}";

/// What the machine is told when it holds no iPhone simulator the suite could run on: `where_to_run`
/// says it, finding nothing to take and no run to wait for.
const NO_IPHONE: &str = "no iPhone simulator is available to run the Swift suite on: install the runtime with xcodebuild -downloadPlatform iOS and create a device with xcrun simctl create";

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
    /// progress among it — and only its exit stands in the failure's words.
    fn start(&self, program: &str, arguments: &[&str]) -> Result<Output, std::io::Error>;

    /// Start the program the run was given, this command's own streams shared with it — its output is the
    /// gate's output, and a test program that filled a pipe nobody read would hang the wait on it — and
    /// give how it ended.
    fn run_program(&self, program: &str, arguments: &[String]) -> Result<ExitStatus, std::io::Error>;

    /// `simctl`'s whole listing, as its JSON.
    fn listing(&self) -> Result<Value, String> {
        let output = self.start("xcrun", &["simctl", "list", "--json"]).map_err(|error| format!("could not run xcrun simctl list: {error}"))?;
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
        let output = self.start("xcrun", &["simctl", "boot", &device.udid]).map_err(|error| format!("could not run xcrun simctl boot: {error}"))?;
        if output.status.success() {
            return Ok(true);
        }
        if self.booted_now(&device.udid)?.is_some() {
            return Ok(false);
        }
        Err(format!("the iPhone simulator {} ({}) would not boot: {}", device.name, device.udid, String::from_utf8_lossy(&output.stderr).trim()))
    }

    /// Wait until the simulator has finished booting: a test run on one still starting fails. `simctl
    /// bootstatus -b` boots a simulator that went down meanwhile again.
    fn wait_until_booted(&self, device: &Device) -> Result<(), String> {
        let output =
            self.start("xcrun", &["simctl", "bootstatus", &device.udid, "-b"]).map_err(|error| format!("could not run xcrun simctl bootstatus: {error}"))?;
        if output.status.success() {
            return Ok(());
        }
        Err(format!("the iPhone simulator {} ({}) did not finish booting", device.name, device.udid))
    }

    /// Shut the simulator down. A simulator that stopped between the look that asked for this and its
    /// answer — one that went down on its own, or a hand-started run ending and shutting down what it
    /// booted — is shut down already: `simctl` refuses a shutdown of a simulator that does not run, and
    /// its refusal of such a device is no failure of the run's, which wanted the same end. A simulator
    /// that runs after a refused call is a boot the run could not undo, and stands as a failure.
    fn shutdown(&self, device: &Device) -> Result<(), String> {
        let output = self.start("xcrun", &["simctl", "shutdown", &device.udid]).map_err(|error| format!("could not run xcrun simctl shutdown: {error}"))?;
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
    fn start(&self, program: &str, arguments: &[&str]) -> Result<Output, std::io::Error> {
        Command::new(program).args(arguments).output()
    }

    fn run_program(&self, program: &str, arguments: &[String]) -> Result<ExitStatus, std::io::Error> {
        Command::new(program).args(arguments).status()
    }
}

/// What a simulator's lock file holds while its boot, which `simctl` records at `at`, is one a run of this
/// command caused. The words are the file's, read back by `boot_of_a_run`.
fn booted_by_a_run(at: &str) -> String {
    format!("booted at {at}\n")
}

/// The boot a lock file's words say a run of this command caused, `None` when they say none.
fn boot_of_a_run(said: &str) -> Option<&str> {
    said.strip_prefix("booted at ")?.strip_suffix('\n')
}

/// The one boot a run that has taken the simulator may call its own, and so claim and undo when it ends:
/// `made`, the boot this run's own `boot` made, which `simctl` names at the moment that boot ends; or,
/// when the run took the simulator running and `said`, the lock file, names that very boot as one a run
/// of this command left running for another's use, the boot found, handed over with the lock. No other
/// boot is a run's: a boot found that no run caused is somebody else's, and so is any boot that took its
/// place while the run held the lock — only a hand outside the lock makes one, and a run that undid boots
/// it did not make would stop a hand-started run under its own tests.
fn claim<'a>(found: Option<&'a str>, said: &str, made: Option<&'a str>) -> Option<&'a str> {
    made.or(found.filter(|at| boot_of_a_run(said) == Some(*at)))
}

/// What the lock file says while the simulator runs at `at` under a run that claims boot `claim`: a boot
/// a run of this command caused, and only where the run can name it: `at` itself. Any other boot the
/// simulator comes to hold came from a hand outside the lock, and the file says nothing about it: the
/// boot is left running, as its maker left it.
fn said_while_running(claim: Option<&str>, at: &str) -> String {
    if claim == Some(at) { booted_by_a_run(at) } else { String::new() }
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

/// Take a simulator, run the program on it, and leave the simulator as the runs on the machine need it.
/// The simulator is left behind even when it did not finish booting or the program could not start, so a
/// run that booted one never leaves it running for want of a program. `machine` is the seam every program
/// this starts goes through, and `locks` the folder of the locks of the module's doc — production takes
/// both from the machine it stands on; a test brings its own.
fn on_simulator(machine: &dyn Machine, locks: &Path, program: &str, arguments: &[&str]) -> Result<ExitCode, String> {
    let (device, claim, using) = take(machine, locks)?;
    let marker = crate::filelock::for_id(locks, &device.udid);
    // The claim is what the run holds at the moment of leaving, not only at the moment of taking: the
    // readiness call may have made a boot of its own, and what it made is what the leaving must undo.
    let mut claim = claim;
    let ran = ready(machine, &marker, &device, claim.as_deref()).and_then(|after_ready| {
        claim = after_ready;
        println!("simulator: the suite runs on {} ({})", device.name, device.udid);
        machine.run_program(program, &with_simulator(arguments, &device.udid)).map_err(|error| format!("could not run {program}: {error}"))
    });
    let left = leave(machine, &marker, &device, claim.as_deref(), using);
    let status = ran?;
    left?;
    Ok(crate::report::exit_of("simulator", program, status))
}

/// The simulator to run on, held whole so that this run is alone on it: `where_to_run` says which the
/// listing offers and what to make of a simulator a run outside the lock is using — another of its
/// runtime to boot, or the wait for that run to end — and the simulator's lock, which waits out any run
/// whose program is still testing, says when it is this run's turn. Another run may have booted, tested
/// on and shut down a listed running simulator while this one looked or waited, so under the lock the
/// state is looked at again: a simulator a run outside the lock has taken in the meantime is passed over
/// for that look to place, and a simulator found stopped is booted here, which no other run of this
/// command can be doing at the same time because it is this run that holds the simulator's lock — so the
/// boot is this run's to record, and to undo, and a boot that beats it is a run's outside the lock, whose
/// simulator is passed over the same way. Taken with it is the one boot this run may call its own: the
/// boot its own `boot` made, at the time `simctl` recorded then, or the boot the lock file hands it as
/// one a run of this command left running; every other boot stays with whoever made it.
fn take(machine: &dyn Machine, locks: &Path) -> Result<(Device, Option<String>, File), String> {
    // The one look of a run outside the lock using a simulator, the one `leave` reads too: a run of this
    // command is never on a simulator without holding its lock, so while the lock is held the simulator is
    // another run's own, and this answers nothing of it.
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
        // Passed over, the run lets the lock go as this turn of the loop ends, and starts again from the look.
        let Held::Taken { found, made } = under_the_lock(machine, &machine.listing()?, &device)? else { continue };
        let said = std::fs::read_to_string(&marker).unwrap_or_default();
        return Ok((device, claim(found.as_deref(), &said, made.as_deref()).map(str::to_string), using));
    }
}

/// What a run makes of the simulator whose lock it has just taken.
#[derive(Debug, PartialEq)]
enum Held {
    /// Passed over, for the look to place: gone, used from outside the lock, or booted by a run outside
    /// the lock as this run booted it.
    PassedOver,
    /// Taken, with the boot the simulator had when the run looked under the lock (`found`, `None` when it
    /// stood stopped), and with the boot this run's own `boot` made (`made`), as `simctl` recorded it
    /// inside that call's own seconds — `None` when this run made no boot because it found the simulator
    /// running, or when no record places the boot it made inside the call's seconds.
    Taken { found: Option<String>, made: Option<String> },
}

/// What a run that has just taken a simulator's lock makes of it, from `listed`, the listing read under
/// the lock, and `machine`, which answers what the simulator itself says it runs. Under the lock the look
/// is exact: no run of this command is on the simulator without its lock, which this run holds. A run
/// outside the lock may have chosen the simulator since the look that chose it, and its own end would shut
/// the simulator down under tests that cannot stop it, so such a simulator is passed over. A simulator
/// found stopped is booted here; one somebody else boots as this run does is passed over too, since only
/// a run outside the lock can — an `xcodebuild` booting its destination, which shuts it down when it ends.
fn under_the_lock(machine: &dyn Machine, listed: &Value, device: &Device) -> Result<Held, String> {
    if simulator(listed, &device.udid).is_none() {
        return Ok(Held::PassedOver); // the simulator is gone, its runtime deleted while this run waited for it
    }
    let running = booted_at(listed, &device.udid);
    if used_outside_the_lock(machine, device, running.is_some())?.is_some() {
        return Ok(Held::PassedOver);
    }
    if running.is_some() {
        return Ok(Held::Taken { found: running, made: None });
    }
    // The boot this run's own `boot` made is the one boot this run can call its own whenever it next
    // looks at the simulator, and `boot_the_call_made` names it by the seconds the call itself ran in:
    // no boot outside those seconds is this run's, by any hand, whoever ended this run's boot and
    // booted the simulator again before the run could read the record.
    let mut booted_by_this_run = false;
    let made = boot_the_call_made(machine, device, &mut || {
        booted_by_this_run = machine.boot(device)?;
        Ok(())
    });
    let made = match made {
        Ok(made) => made,
        Err(failure) => {
            if booted_by_this_run {
                // The run's own boot stands where it left it and the look that would have named it
                // could not answer. The run cannot take its turn on a simulator whose boot it cannot
                // name, and it leaves no boot of its own both running and unsaid: the boot is given
                // back here, on the spot, and the run fails with the look's own failure.
                if let Err(undo) = undo_the_boot(machine, device) {
                    return Err(format!("{failure}; and the boot this run made was not given back either: {undo}"));
                }
            }
            return Err(failure);
        }
    };
    if !booted_by_this_run {
        return Ok(Held::PassedOver); // somebody outside the lock booted it as this run did: that boot is theirs
    }
    Ok(Held::Taken { found: None, made })
}

/// Give back a boot this run's own `boot` made when the look that would have recorded it could not
/// answer: the run can neither claim it nor leave it — the next run would stand before a boot no rule
/// lets it stop, and no hand is coming to end it. So it is undone now, the way clean-up undoes any boot
/// of the run's: nothing is shut down with a test of another run running inside it, as ever, and a
/// simulator that stopped meanwhile is shut down already, which `shutdown` already answers as no
/// failure. The run's own call ties this boot to this run; no recorded time does, and a hand that ended
/// the run's boot and booted the simulator again in the moment of the failed look is shut down with it
/// — the module's doc stands that cost, which is what giving up the look at the machine's processes
/// leaves here.
fn undo_the_boot(machine: &dyn Machine, device: &Device) -> Result<(), String> {
    if let Some(used) = used_outside_the_lock(machine, device, true)? {
        println!("simulator: {} is left running: {used}", device.name);
        return Ok(());
    }
    machine.shutdown(device)
}

/// Wait for the run outside the lock using the simulator to end: such a run took no lock, so nothing can
/// make it wait its turn, and its own end frees the simulator and shuts down what it booted there. The
/// machine is looked at again every second: between looks the simulator may have gone down, or the test
/// that used it may have ended, and only while a test of it runs is it used. The wait has no bound, as the
/// wait for a simulator's lock has none: a run by hand lasts as long as whoever started it lets it, and a
/// run that gave up on it would fail the gate for a run by hand, which says nothing about the code. The
/// line said before the wait names what it waits out.
fn wait_until_unused(machine: &dyn Machine, device: &Device) -> Result<(), String> {
    let mut look = || used_outside_the_lock(machine, device, machine.booted_now(&device.udid)?.is_some());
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

/// Make the taken simulator ready for the program. The lock file says whose its boot is as soon as it runs,
/// since a run killed while it waits for the boot never lets go of the simulator, and leaves it running with
/// only the file to tell the next run it is the runs'. The readiness call is the run's own boot-making
/// operation too: `simctl bootstatus -b` boots a simulator that went down meanwhile again, and
/// `boot_the_call_made` answers that boot by the one rule, in the call's own seconds, as it answers the
/// run's `boot` — what it names becomes this run's claim from here, and the claim it found stands untouched
/// when the call made no boot of its own. A boot the call did not make is no more claimed than a hand's
/// boot is: the simulator keeps it, and the file says no run of this command caused it. The claim the
/// leaving is given is the one this settles on, so a boot this run's readiness call made is a boot this
/// run shuts down when its turn ends.
fn ready(machine: &dyn Machine, marker: &Path, device: &Device, claim: Option<&str>) -> Result<Option<String>, String> {
    record(machine, marker, device, claim)?;
    let made = boot_the_call_made(machine, device, &mut || machine.wait_until_booted(device))?;
    let claim = made.as_deref().or(claim);
    record(machine, marker, device, claim)?;
    Ok(claim.map(str::to_string))
}

/// Say in the simulator's lock file whose the boot it has now is, when it is running.
fn record(machine: &dyn Machine, marker: &Path, device: &Device, claim: Option<&str>) -> Result<(), String> {
    match machine.booted_now(&device.udid)? {
        Some(at) => say(marker, &said_while_running(claim, &at)),
        None => Ok(()),
    }
}

/// Write the simulator's lock file.
fn say(marker: &Path, words: &str) -> Result<(), String> {
    std::fs::write(marker, words).map_err(|error| format!("could not write {}: {error}", marker.display()))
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

/// When the simulator with this id was booted, as the listing records it, while it is running: `None`
/// when it is not.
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
/// seconds do. A stamp that is not of that writing — a booting simulator the listing has not timed yet,
/// or a stamp no `simctl` wrote — falls in no span, which is the safe way to fall: a boot that cannot be
/// placed in a call's span is claimed by nobody, and no look can place it anywhere else either.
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
    written(at) && from <= at && at <= through
}

/// The boot one of this run's own `simctl` boot-making calls made — asked the same way of its `boot` of a
/// simulator found stopped and of its `bootstatus -b` that waits for the simulator to be ready, which
/// boots a simulator that went down meanwhile again. `simctl` gives neither call a boot to point at, so
/// the call's own span says what it made: the listing's boot counts as the call's when it is not the boot
/// the simulator was recorded with when the call started — a boot the call changed, not one that stood
/// and stayed — and when it was recorded inside the seconds the call itself ran. A boot recorded outside
/// those seconds came from a hand outside the lock: whoever shut the simulator down and booted it
/// between; no later look can tie it to this run, and it is left as a hand's. What no look can tell
/// apart stands in the module's doc: a replacement that finishes inside the same whole second the call's
/// own record is written in, and a replacement a hand makes while the readiness call itself is running,
/// read as the call's own, because `lastBootedAt` keeps whole seconds and `simctl` says no more than
/// that about which call a boot answers to.
fn boot_the_call_made(machine: &dyn Machine, device: &Device, act: &mut dyn FnMut() -> Result<(), String>) -> Result<Option<String>, String> {
    let stood = machine.booted_now(&device.udid)?;
    let before = recorded_second(std::time::SystemTime::now());
    act()?;
    let after = recorded_second(std::time::SystemTime::now());
    Ok(machine.booted_now(&device.udid)?.filter(|at| Some(at.as_str()) != stood.as_deref() && recorded_in(at, &before, &after)))
}

/// Let go of the simulator, and shut it down when its boot is the run's own — the boot `claim` names, the
/// one this run made or its lock file handed it — and nothing uses it: no test of another run runs in it.
/// This run has held the simulator's lock whole since it took it — `_using` is that hold, dropped only as
/// this ends — so no run of this command is on the simulator through these looks and the shutdown, and a
/// run waiting for its turn takes the lock only once this has shut the simulator down or decided to leave
/// it running, with the file saying whose boot it left.
fn leave(machine: &dyn Machine, marker: &Path, device: &Device, claim: Option<&str>, _using: File) -> Result<(), String> {
    let Some(at) = machine.booted_now(&device.udid)? else {
        println!("simulator: {} is shut down already: something else shut it down", device.name);
        return Ok(());
    };
    let said = said_while_running(claim, &at);
    say(marker, &said)?;
    if boot_of_a_run(&said).is_none() {
        println!("simulator: {} is left running, as it was found: no run of the suite booted it", device.name);
        return Ok(());
    }
    // The one look of a run outside the lock using the simulator, in its one words — the same look and
    // words `take` reads before choosing a simulator. The simulator runs — it was just found booted — so
    // the tests in it are asked about too.
    if let Some(used) = used_outside_the_lock(machine, device, true)? {
        println!("simulator: {} is left running: {used}", device.name);
        return Ok(());
    }
    // Every look, this one included, says what was true when it was made, and the shutdown asks about
    // what is true as it is made: a hand can end the claimed boot and boot the simulator again between
    // the launchd answer and this call, and a shutdown blind to that would stop the hand's boot, which
    // no rule here lets it stop. So the boot is looked at once more, at the point of acting, and only
    // the boot the claim names is shut down. Any other boot is left running and said back as what the
    // file says of any boot no run made; a simulator stopped meanwhile has nothing left to shut down,
    // and `shutdown` answers one that stopped under the call itself as shut down already, as it always
    // has. The moment from this last look to the shutdown, and what the host look the issue gave up
    // would still have caught here, are the module's to say.
    if let Some(now) = machine.booted_now(&device.udid)?
        && claim != Some(now.as_str())
    {
        say(marker, &said_while_running(claim, &now))?;
        println!("simulator: {} is left running, as it was found: a boot that is not the run's took the claim's place", device.name);
        return Ok(());
    }
    machine.shutdown(device)?;
    println!("simulator: {} shut down: a run of the suite booted it, and nothing uses it now", device.name);
    Ok(())
}

/// Whether a run outside the lock is seen to be using the simulator, and the words that say how: a test
/// of it is running in it, which the simulator's own launchd reports. This is the one definition here of
/// a run outside the gate using a simulator, in its one wording, read at both decisions that turn on it:
/// `leave` refuses to shut such a simulator down, and `where_to_run` refuses to take one — such a run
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

    /// The machine a test holds: it starts nothing, answers each scripted `simctl` call from what the test
    /// wrote into it, and keeps a line for every program it was asked to start — one seam giving a test
    /// both the answers and the record of what the command really starts. A program it was not scripted
    /// for fails to start, so no run of a test reaches a real tool, or answers from nothing.
    #[derive(Default)]
    struct StandIn {
        started: Mutex<Vec<Vec<String>>>,
        ran: Mutex<Vec<Vec<String>>>,
        listing: Mutex<Value>,
        jobs: Mutex<String>,
        boot_at: Mutex<Option<String>>,
        boot_beats_the_run: Mutex<bool>,
        launchd_answers_nothing: Mutex<bool>,
        goes_down_when_asked: Mutex<bool>,
        refuses_to_shut_down: Mutex<bool>,
        hand_boot_at: Mutex<Option<String>>,
        /// Scripts poised to act at the first listing after the next boot this run makes: a listing that
        /// cannot answer, and a hand ending this run's boot and booting the simulator again. The boot
        /// arms them; the listing spends them, so they fall where the run reads its own boot's record,
        /// whichever calls the run makes there.
        look_fails_after_its_boot: Mutex<bool>,
        look_poised: Mutex<Option<String>>,
        hand_after_its_boot: Mutex<bool>,
        hand_poised: Mutex<Option<String>>,
        /// The script's own boot ended at the readiness call, which boots it again as `-b` does.
        ends_as_the_readiness_wait_starts: Mutex<bool>,
        /// A hand's replacement of the run's boot at clean-up's one look inside the simulator.
        hand_as_it_is_asked_what_it_runs: Mutex<bool>,
        /// The time the listing records for the last boot this stand-in made, however it came about.
        last_boot: Mutex<Option<String>>,
    }

    /// Xcode's test runner as the device's own launchd prints it, header line above it.
    const XCTEST_JOBS: &str = "PID\tStatus\tLabel\n17439\t0\tcom.apple.xpc.launchd.oneshot.0x10000001.xctest\n";
    /// The test runner's job label, as the looks' words quote it.
    const XCTEST: &str = "com.apple.xpc.launchd.oneshot.0x10000001.xctest";
    /// The program every stand-in run is given: it answers nothing itself, only how it ended.
    const PROGRAM: &str = "/bin/true";
    /// The arguments every stand-in run is given: the program names the simulator, as any program must.
    const ARGS: [&str; 2] = ["test", "id={simulator}"];

    impl StandIn {
        fn answers(listing: Value) -> Self {
            StandIn { listing: Mutex::new(listing), jobs: Mutex::new("PID\tStatus\tLabel\n".to_string()), ..Default::default() }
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

        /// Say when the next boot this run makes happened, as `simctl` would record it.
        fn boot_made_at(&self, at: &str) {
            *self.boot_at.lock().unwrap() = Some(at.to_string());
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

        /// Let the boot end at the first look inside the simulator made after the run's own program ran:
        /// that look finds the launchd answering nothing, and the listing has the simulator stopped from it.
        fn goes_down_when_asked_what_it_runs(&self) {
            *self.goes_down_when_asked.lock().unwrap() = true;
        }

        /// Answer every `shutdown` as the running simulator refusing it: the call fails and it runs on.
        fn refuses_to_shut_down(&self) {
            *self.refuses_to_shut_down.lock().unwrap() = true;
        }

        /// Boot the simulator again, at `at`, while the run's own program runs: a hand outside the lock
        /// ends the boot the run lives under and makes one of its own, which the listing now records.
        fn booted_again_by_a_hand_at(&self, at: &str) {
            *self.hand_boot_at.lock().unwrap() = Some(at.to_string());
        }

        /// At the first listing after this run's own next boot, end that boot and boot the simulator
        /// again: a hand outside the lock in the moment between the run's call and the look that would
        /// have recorded it. The hand's boot is stamped later than the call can have been recorded, as
        /// any boot that is not the call's own must be.
        fn a_hand_replaces_the_run_s_own_boot_at_the_next_look(&self) {
            *self.hand_after_its_boot.lock().unwrap() = true;
        }

        /// Answer the first listing after this run's own next boot as a `simctl` that fails once and
        /// answers again the next time it is asked.
        fn the_look_after_its_next_boot_fails(&self) {
            *self.look_fails_after_its_boot.lock().unwrap() = true;
        }

        /// End the simulator's own boot at the readiness call itself, which finds a stopped simulator
        /// and, being `bootstatus -b`, boots it again.
        fn its_boot_ends_as_the_readiness_wait_starts(&self) {
            *self.ends_as_the_readiness_wait_starts.lock().unwrap() = true;
        }

        /// At clean-up's one look inside the simulator — the launchd question that stands before the
        /// shutdown — end this run's boot and boot the simulator again, of a hand outside the lock.
        fn a_hand_reboots_it_as_it_is_asked_what_it_runs(&self) {
            *self.hand_as_it_is_asked_what_it_runs.lock().unwrap() = true;
        }

        /// The time the listing records for the last boot this stand-in made: what its next answer says
        /// the simulator was booted at, and what the run can name in its claim.
        fn boot_stamp(&self) -> String {
            self.last_boot.lock().unwrap().clone().unwrap_or_default()
        }

        /// The starts it recorded that name each of `words` somewhere in their line.
        fn started_naming(&self, words: &[&str]) -> usize {
            self.started().iter().filter(|line| words.iter().all(|word| line.iter().any(|part| part == word))).count()
        }
    }

    impl Machine for StandIn {
        fn start(&self, program: &str, arguments: &[&str]) -> Result<Output, std::io::Error> {
            self.started.lock().unwrap().push(line(program, arguments));
            match arguments {
                ["simctl", "list", "--json"] => {
                    if std::mem::take(&mut *self.look_poised.lock().unwrap()).is_some() {
                        // The look after this run's own boot, answered as a `simctl` that fails once and
                        // answers again when next asked: nothing about the listing has changed.
                        return Ok(answer(1, "", "xcrun simctl list --json could not reach CoreSimulator this time"));
                    }
                    if let Some(udid) = std::mem::take(&mut *self.hand_poised.lock().unwrap()) {
                        // A hand outside the lock ended this run's boot and booted the simulator again
                        // while this run was between its call and this look: the listing now records the
                        // hand's boot, at a time later than the run's own call can have been recorded.
                        let at = stamp(2);
                        let mut listing = self.listing.lock().unwrap();
                        set_state(&mut listing, &udid, "Booted", Some(&at));
                        *self.last_boot.lock().unwrap() = Some(at);
                    }
                    Ok(answer(0, &self.listing.lock().unwrap().to_string(), ""))
                }
                ["simctl", "boot", udid] => {
                    let at = self.boot_at.lock().unwrap().take().unwrap_or_else(|| stamp(0));
                    let mut listing = self.listing.lock().unwrap();
                    set_state(&mut listing, udid, "Booted", Some(&at));
                    *self.last_boot.lock().unwrap() = Some(at.clone());
                    if *self.boot_beats_the_run.lock().unwrap() {
                        // The simulator runs now by somebody else's doing, so this run's own boot fails on
                        // a device already running, and the listing says whose boot the simulator has.
                        return Ok(answer(1, "", "Unable to boot device in current state: Booted"));
                    }
                    if std::mem::take(&mut *self.look_fails_after_its_boot.lock().unwrap()) {
                        *self.look_poised.lock().unwrap() = Some(udid.to_string());
                    }
                    if std::mem::take(&mut *self.hand_after_its_boot.lock().unwrap()) {
                        *self.hand_poised.lock().unwrap() = Some(udid.to_string());
                    }
                    Ok(answer(0, "", ""))
                }
                ["simctl", "bootstatus", udid, "-b"] => {
                    if std::mem::take(&mut *self.ends_as_the_readiness_wait_starts.lock().unwrap()) {
                        // The simulator's own boot ends just as this run asks for its boot to be ready.
                        let mut listing = self.listing.lock().unwrap();
                        set_state(&mut listing, udid, "Shutdown", None);
                    }
                    if self.state(udid) != "Booted" {
                        // That is what `-b` says it does: a simulator that does not run is booted by the
                        // call itself, and the listing records the boot at the moment the call makes it.
                        let at = stamp(0);
                        let mut listing = self.listing.lock().unwrap();
                        set_state(&mut listing, udid, "Booted", Some(&at));
                        *self.last_boot.lock().unwrap() = Some(at);
                    }
                    Ok(answer(0, "", ""))
                }
                ["simctl", "spawn", udid, "launchctl", "list"] => {
                    if !self.ran.lock().unwrap().is_empty() && std::mem::take(&mut *self.hand_as_it_is_asked_what_it_runs.lock().unwrap()) {
                        // Clean-up's look inside the simulator: while it is being asked, a hand ends this
                        // run's boot and boots the simulator again — the boot the run claimed is gone
                        // before the answer about what runs is read, and the simulator still answers.
                        let at = stamp(2);
                        let mut listing = self.listing.lock().unwrap();
                        set_state(&mut listing, udid, "Booted", Some(&at));
                        *self.last_boot.lock().unwrap() = Some(at);
                    }
                    let ends_now = !self.ran.lock().unwrap().is_empty() && std::mem::take(&mut *self.goes_down_when_asked.lock().unwrap());
                    if ends_now {
                        // The run's own program ran, so this look is clean-up's: the boot ends here, and a
                        // simulator that does not run answers nothing of its jobs.
                        let mut listing = self.listing.lock().unwrap();
                        set_state(&mut listing, udid, "Shutdown", None);
                        return Ok(answer(1, "", &format!("No such domain: the simulator {udid} runs no launchd")));
                    }
                    if *self.launchd_answers_nothing.lock().unwrap() {
                        return Ok(answer(1, "", &format!("No such domain: the simulator {udid} runs no launchd")));
                    }
                    Ok(answer(0, &self.jobs.lock().unwrap().clone(), ""))
                }
                ["simctl", "shutdown", udid] => {
                    if std::mem::take(&mut *self.refuses_to_shut_down.lock().unwrap()) {
                        return Ok(answer(1, "", &format!("Unable to shut down the running simulator {udid}")));
                    }
                    if self.state(udid) == "Shutdown" {
                        // `simctl` refuses to shut down a simulator that does not run, and names its state.
                        return Ok(answer(1, "", "Unable to shutdown device in current state: Shutdown"));
                    }
                    let mut listing = self.listing.lock().unwrap();
                    set_state(&mut listing, udid, "Shutdown", None);
                    Ok(answer(0, "", ""))
                }
                _ => Err(std::io::Error::other(format!("the stand-in was not scripted to start {program} {arguments:?}"))),
            }
        }

        fn run_program(&self, program: &str, arguments: &[String]) -> Result<ExitStatus, std::io::Error> {
            self.ran.lock().unwrap().push(line(program, arguments));
            if let Some(at) = self.hand_boot_at.lock().unwrap().take() {
                // A hand outside the lock takes the moment the run's suite runs to end its boot and boot
                // the simulator again at `at`: the listing now records the hand's boot, not the run's.
                let mut listing = self.listing.lock().unwrap();
                for udid in arguments.iter().filter_map(|argument| argument.strip_prefix("id=")) {
                    set_state(&mut listing, udid, "Booted", Some(&at));
                }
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

    /// A started program's answer: how it ended, and what each of its streams printed.
    fn answer(code: i32, stdout: &str, stderr: &str) -> Output {
        Output { status: exit(code), stdout: stdout.as_bytes().to_vec(), stderr: stderr.as_bytes().to_vec() }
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

    /// One whole run of the decision — take, ready, program, leave — over a folder of locks of the test's
    /// own. The stand-in answers every `simctl`, so a test of what a run does starts no real tool and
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

    /// The rule of the issue, held of every program a run starts: none of them lists the machine's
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

    /// A simulator booted outside the lock is left running: the run finds its boot is no run's, runs its
    /// program on it as the runs agree it may, and neither shuts it down nor claims its boot — it leaves
    /// the lock file saying so, for the next run to read.
    #[test]
    fn a_simulator_booted_outside_the_lock_is_left_running() {
        let stand = StandIn::answers(machine(&["NEW"])); // Booted at T1, which no run's file names: not a run's.
        let (_locks, folder) = lock_folder("left-running");
        let marker = crate::filelock::for_id(&folder, "NEW");
        std::fs::write(&marker, "booted at T0\n").unwrap();
        assert_eq!(drive(&stand, &folder), ExitCode::SUCCESS);
        assert_eq!(stand.started_naming(&["shutdown"]), 0, "a run shut down a simulator no run of its command booted");
        assert_eq!(stand.state("NEW"), "Booted", "the run outside the lock keeps the simulator it booted");
        assert_eq!(std::fs::read_to_string(&marker).unwrap(), "", "the file now says, for the next run, that this boot is no run's");
        assert_eq!(stand.ran().len(), 1, "the run ran its program on it all the same, under the lock");
    }

    /// The mirror, so the leaving test means something: a simulator this run booted under its own lock is
    /// shut down when the run ends, and the file says, until the next boot, whose the boot was.
    #[test]
    fn a_simulator_a_run_booted_under_its_own_lock_is_shut_down_when_the_run_ends() {
        let stand = StandIn::answers(machine(&[]));
        let (_locks, folder) = lock_folder("own-boot");
        let marker = crate::filelock::for_id(&folder, "NEW");
        assert_eq!(drive(&stand, &folder), ExitCode::SUCCESS);
        assert_eq!(stand.started_naming(&["shutdown", "NEW"]), 1, "a boot this run made is this run's to undo");
        assert_eq!(stand.state("NEW"), "Shutdown", "it shut down what it booted, once nothing used it");
        assert_eq!(
            std::fs::read_to_string(&marker).unwrap(),
            format!("booted at {}\n", stand.boot_stamp()),
            "the boot was the run's, until somebody else's replaced it"
        );
    }

    /// A boot a run of this command caused, with a test of another run running in it: shutting it down
    /// would fail that test, so the simulator is left running even though the run could shut it down.
    #[test]
    fn a_test_running_in_a_simulator_keeps_it_running() {
        let stand = StandIn::answers(machine(&["NEW"]));
        stand.with_jobs(XCTEST_JOBS);
        let (_locks, folder) = lock_folder("test-inside");
        let marker = crate::filelock::for_id(&folder, "NEW");
        std::fs::write(&marker, "booted at T1\n").unwrap(); // an earlier run of this command booted this very boot
        assert_eq!(drive(&stand, &folder), ExitCode::SUCCESS);
        assert_eq!(stand.started_naming(&["shutdown"]), 0, "a run shut down the simulator a test of another run is running in");
        assert_eq!(stand.state("NEW"), "Booted");
        assert_eq!(std::fs::read_to_string(&marker).unwrap(), "booted at T1\n", "the boot stays a run's, left running for the test that shows");
    }

    /// A run's own boot ends after clean-up found the simulator running and before its shutdown was asked
    /// — the shutdown answers non-zero, as `simctl` answers a simulator that does not run: the suite
    /// passed, and a boot that ended under clean-up is no failure of the run that passed on it.
    #[test]
    fn a_simulator_that_stops_during_clean_up_does_not_fail_the_run_that_passed_on_it() {
        let stand = StandIn::answers(machine(&["NEW"]));
        stand.goes_down_when_asked_what_it_runs(); // the boot ends at clean-up's own look inside the simulator
        let (_locks, folder) = lock_folder("stops-in-clean-up");
        let marker = crate::filelock::for_id(&folder, "NEW");
        std::fs::write(&marker, "booted at T1\n").unwrap(); // an earlier run of this command left this very boot to this one
        assert_eq!(
            on_simulator(&stand, &folder, PROGRAM, &ARGS),
            Ok(ExitCode::SUCCESS),
            "the suite passed; the simulator going down during clean-up failed it anyway"
        );
        assert_eq!(stand.started_naming(&["shutdown", "NEW"]), 1, "the run asked for the shutdown, the boot being the runs'");
        assert_eq!(stand.state("NEW"), "Shutdown", "stopped before the run could shut it down, and shut down it is");
        assert_eq!(std::fs::read_to_string(&marker).unwrap(), "booted at T1\n");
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
        assert_eq!(std::fs::read_to_string(&marker).unwrap(), format!("booted at {}\n", stand.boot_stamp()), "the boot stays claimed, for a later run to undo");
    }

    /// The run found a boot of a hand outside the lock, at T1, no file naming it; during its suite that
    /// hand ends T1 and boots the simulator again, at T2. The replacement is no boot this run made, and
    /// a run never shuts down a boot it did not make: it runs on, and the file says no run caused it.
    #[test]
    fn a_boot_that_replaced_the_one_found_is_left_running_and_never_claimed() {
        let stand = StandIn::answers(machine(&["NEW"])); // Booted at T1, which no run's file names: not a run's.
        stand.booted_again_by_a_hand_at("T2"); // the hand ends T1 and boots the simulator again during the suite
        let (_locks, folder) = lock_folder("hand-replaces-found");
        let marker = crate::filelock::for_id(&folder, "NEW");
        assert_eq!(drive(&stand, &folder), ExitCode::SUCCESS);
        assert_eq!(stand.started_naming(&["shutdown"]), 0, "a run shut down a boot it did not make: the hand's replacement of the one it found");
        assert_eq!(stand.state("NEW"), "Booted", "the boot the hand made runs on for the hand");
        assert_eq!(std::fs::read_to_string(&marker).unwrap(), "", "and the file says, for the next run, that it is no run's");
        assert_eq!(stand.ran().len(), 1, "the suite ran on it all the same");
    }

    /// The same rule for the run's own boot: a hand ending it mid-suite and booting the simulator again
    /// leaves a boot no run made — the claim ties to the boot this run made, not to one that replaced it.
    #[test]
    fn a_boot_that_replaced_the_one_the_run_made_is_left_running_and_never_claimed() {
        let stand = StandIn::answers(machine(&[]));
        stand.boot_made_at("T2"); // this run boots the simulator, at T2
        stand.booted_again_by_a_hand_at("T3"); // during the suite, a hand ends T2 and boots the simulator at T3
        let (_locks, folder) = lock_folder("hand-replaces-own");
        let marker = crate::filelock::for_id(&folder, "NEW");
        assert_eq!(drive(&stand, &folder), ExitCode::SUCCESS);
        assert_eq!(stand.started_naming(&["shutdown"]), 0, "a run shut down a boot it did not make: the hand's replacement of its own");
        assert_eq!(stand.state("NEW"), "Booted", "the boot the hand made runs on for the hand");
        assert_eq!(std::fs::read_to_string(&marker).unwrap(), "", "the run's own boot gone under it, and the replacement no run's");
    }

    /// The hand's moment falls between this run's own `boot` and the look that records it: the hand ends
    /// the boot the call made and boots the simulator again before the run can read what `simctl`
    /// recorded, and the listing names a time no later than which the call can have been recorded. A
    /// boot outside the seconds of the run's own call is no boot the call made, whoever made it: the
    /// suite runs under it all the same, and it is left running and unclaimed, as every boot is that no
    /// look ties to a run's own operation.
    #[test]
    fn a_boot_a_hand_made_before_the_run_could_record_its_own_is_left_running_and_unclaimed() {
        let stand = StandIn::answers(machine(&[]));
        stand.a_hand_replaces_the_run_s_own_boot_at_the_next_look();
        let (_locks, folder) = lock_folder("hand-beats-the-record");
        let marker = crate::filelock::for_id(&folder, "NEW");
        assert_eq!(drive(&stand, &folder), ExitCode::SUCCESS);
        assert_eq!(
            stand.started_naming(&["shutdown"]),
            0,
            "a run shut down a boot its own call cannot have made: the hand's, replacing the run's before the run's look could place it"
        );
        assert_eq!(stand.state("NEW"), "Booted", "the boot the hand made runs on for the hand");
        assert_eq!(std::fs::read_to_string(&marker).unwrap(), "", "the file says, for the next run, that this boot is no run's");
        assert_eq!(stand.ran().len(), 1, "the suite ran under it all the same");
    }

    /// The run's own boot ends after its call recorded it, before the readiness wait; `simctl bootstatus
    /// -b`, the run's own command, finds a stopped simulator and boots it again, as `-b` says it does.
    /// That boot is the call's own, named by the same look-in-its-own-seconds rule as the run's `boot`,
    /// and the run shuts it down when it ends, as it shuts down any boot of its own: what its own command
    /// made is no hand's boot left running for a hand.
    #[test]
    fn a_boot_the_readiness_call_made_is_claimed_as_the_run_s_own_and_shut_down() {
        let stand = StandIn::answers(machine(&["NEW"]));
        stand.its_boot_ends_as_the_readiness_wait_starts();
        let (_locks, folder) = lock_folder("readiness-booted-again");
        let marker = crate::filelock::for_id(&folder, "NEW");
        std::fs::write(&marker, "booted at T1\n").unwrap(); // an earlier run of this command booted the boot this one found
        assert_eq!(drive(&stand, &folder), ExitCode::SUCCESS);
        let boot = stand.boot_stamp(); // the second `simctl` recorded the readiness call's own boot at
        assert_eq!(
            stand.started_naming(&["shutdown", "NEW"]),
            1,
            "the boot this run's own readiness call made is this run's to undo, as the merge base undid it"
        );
        assert_eq!(stand.state("NEW"), "Shutdown");
        assert_eq!(
            std::fs::read_to_string(&marker).unwrap(),
            format!("booted at {boot}\n"),
            "the file says whose the readiness call's boot was, for whatever comes after this run"
        );
    }

    /// The listing the run reads to name its own boot does not answer at all. The run cannot take its
    /// turn on a simulator whose boot it cannot name, and it leaves no boot of its own both running and
    /// unsaid — the next run would find it as a hand's boot no rule may stop: the boot is given back on
    /// the spot, the way clean-up gives back any boot of the run's, and the run fails with the look's
    /// own failure.
    #[test]
    fn a_failed_look_at_the_run_s_own_boot_leaves_that_boot_undone_and_fails_the_run() {
        let stand = StandIn::answers(machine(&[]));
        stand.the_look_after_its_next_boot_fails();
        let (_locks, folder) = lock_folder("record-fails");
        let failure = on_simulator(&stand, &folder, PROGRAM, &ARGS).unwrap_err();
        assert!(failure.contains("xcrun simctl list --json failed"), "the look's own failure did not reach the run: {failure}");
        assert_eq!(
            stand.started_naming(&["shutdown", "NEW"]),
            1,
            "a boot of the run's own was left booted and unrecorded, for a later run to mistake for a hand's"
        );
        assert_eq!(stand.state("NEW"), "Shutdown", "the run gave back the boot it made");
        assert!(stand.ran().is_empty(), "the run failed before its program, as the look's failure says");
    }

    /// Clean-up's look inside the simulator answers, and while it is being asked a hand ends the claimed
    /// boot and boots the simulator again. The boot is looked at once more, at the point of acting, and
    /// the shutdown is asked only if the simulator still runs the boot the claim names: what this
    /// shutdown would stop is the hand's boot, so none is asked, the file is said back as it says of any
    /// boot no run made, and the simulator runs on.
    #[test]
    fn a_boot_replaced_before_the_shutdown_is_left_running_and_stops_being_claimed() {
        let stand = StandIn::answers(machine(&[]));
        stand.a_hand_reboots_it_as_it_is_asked_what_it_runs();
        let (_locks, folder) = lock_folder("hand-before-shutdown");
        let marker = crate::filelock::for_id(&folder, "NEW");
        assert_eq!(drive(&stand, &folder), ExitCode::SUCCESS);
        assert_eq!(stand.started_naming(&["shutdown"]), 0, "clean-up shut down a boot no rule here lets it shut down: the hand's, made after the last look");
        assert_eq!(stand.state("NEW"), "Booted", "the hand's boot runs on for the hand");
        assert_eq!(std::fs::read_to_string(&marker).unwrap(), "", "the file now says the boot it claimed is gone, and what stands is no run's");
    }

    /// Under its lock a run passes over a simulator that is gone, one a run outside the lock uses — asked
    /// with the state the listing under the lock reads — and one somebody else booted as this run booted
    /// it; it takes a running one with the boot it had, and boots a stopped one itself.
    #[test]
    fn under_its_lock_a_run_passes_over_what_a_run_outside_the_lock_uses_or_booted_under_it() {
        let listed = machine(&["NEW"]); // NEW runs at T1; NEWER stands by, stopped.
        let device = |udid: &str| Device { udid: udid.to_string(), name: "iPhone 17".to_string(), running: false };
        let free = StandIn::answers(listed.clone());
        assert_eq!(
            under_the_lock(&free, &listed, &device("NEW")).unwrap(),
            Held::Taken { found: Some("T1".to_string()), made: None },
            "running and free: taken with the boot it had, and none this run made"
        );
        let tested = StandIn::answers(listed.clone());
        tested.with_jobs(XCTEST_JOBS);
        assert_eq!(under_the_lock(&tested, &listed, &device("NEW")).unwrap(), Held::PassedOver, "running, and a test of another run is in it");
        let stopped = StandIn::answers(listed.clone());
        assert_eq!(
            under_the_lock(&stopped, &listed, &device("NEWER")).unwrap(),
            Held::Taken { found: None, made: Some(stopped.boot_stamp()) },
            "stopped and free: booted by this run, at the second simctl recorded inside its own call"
        );
        assert_eq!(stopped.started_naming(&["boot", "NEWER"]), 1, "and it is this run's boot the machine made");
        assert_eq!(stopped.state("NEWER"), "Booted");
        let beaten = StandIn::answers(listed.clone());
        beaten.boot_beats_the_run();
        assert_eq!(under_the_lock(&beaten, &listed, &device("NEWER")).unwrap(), Held::PassedOver, "booted by somebody else as this run booted it");
        assert_eq!(under_the_lock(&free, &listed, &device("NOSUCH")).unwrap(), Held::PassedOver, "gone while the run waited for it");
        let answers_nothing = StandIn::answers(listed.clone());
        answers_nothing.launchd_answers_nothing();
        assert!(under_the_lock(&answers_nothing, &listed, &device("NEW")).is_err(), "a look that could not answer takes nothing");
        assert_eq!(free.started_naming(&["spawn", "NEW"]), 1, "the running one was asked its own jobs once, under the lock");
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

    /// What one run may call its boot while it holds the simulator, and what its lock file then says: the
    /// boot its own `boot` made, or the boot the file hands it — never another, and never a boot that
    /// took one of those places while the run held the lock, which only a hand outside the lock can make.
    #[test]
    fn a_run_claims_the_boot_it_made_or_the_one_its_lock_hands_it() {
        // Found running with a boot no run caused, a hand-started run's, whatever the file said before:
        // theirs, at the boot found and at any boot that took its place while the run held the lock.
        for said in ["", "booted at T0\n", "garbled", "booted at T1"] {
            assert_eq!(claim(Some("T1"), said, None), None, "{said:?}");
        }
        assert_eq!(said_while_running(claim(Some("T1"), "", None), "T1"), "", "a hand-started run's boot is left to it");
        assert_eq!(said_while_running(claim(Some("T1"), "", None), "T2"), "", "and so is a boot that replaced it under the run's lock");
        // Found running with the boot a run left running for another's use: the runs', at that very boot.
        assert_eq!(claim(Some("T1"), "booted at T1\n", None), Some("T1"));
        assert_eq!(said_while_running(claim(Some("T1"), "booted at T1\n", None), "T1"), "booted at T1\n");
        assert_eq!(said_while_running(claim(Some("T1"), "booted at T1\n", None), "T2"), "", "a replacement is not the boot the lock handed over");
        // Found stopped, so booted by the run: its own boot, at the time `simctl` named it, and no other.
        assert_eq!(claim(None, "", Some("T2")), Some("T2"));
        assert_eq!(said_while_running(claim(None, "", Some("T2")), "T2"), "booted at T2\n");
        assert_eq!(said_while_running(claim(None, "", Some("T2")), "T3"), "", "a boot later than the run's own was not made by the run");
    }

    /// A boot falls inside a call's span only when it is written the way `simctl` writes a record, at a
    /// second the span holds: whole seconds since the epoch, UTC, as `simctl list --json` itself writes
    /// `lastBootedAt` — the reading is checked against dated epochs, a leap day and the example of a
    /// real machine's listing — and a stamp not of that writing falls in no span, which is the safe way
    /// to fall: the boot goes unclaimed, as a boot no look can place is claimed by nobody.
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
        for not_a_record in ["", "T-boot", "T2", "1970-01-01T00:00:00", "2026-12-05T06:32:54Z ", "2026:12:05T06:32:54Z", "2026-12-05 06:32:54Z"] {
            assert!(!recorded_in(not_a_record, "2026-12-05T06:32:52Z", "2026-12-05T06:32:54Z"), "{not_a_record:?} is no record and falls in no span");
        }
    }

    /// The lock file across runs, each run taking the simulator as the last one left it, and claiming only
    /// a boot it can name: one its own `boot` made, or the one the file hands it as a run's.
    #[test]
    fn a_boot_left_running_passes_to_the_next_run_and_one_somebody_else_made_never_does() {
        // A run finds it stopped, boots it at T1 and leaves it running for a hand-started run that names
        // it: the next run finds that boot, takes it as the runs', and shuts it down once nothing uses it.
        let left = said_while_running(claim(None, "", Some("T1")), "T1");
        assert_eq!(left, "booted at T1\n");
        assert_eq!(said_while_running(claim(Some("T1"), &left, None), "T1"), "booted at T1\n");
        // After that shutdown somebody else boots it, at T2: no run's, then or in any run after — the
        // file names T1, not T2, and the next run can name no boot of its own.
        let found = said_while_running(claim(Some("T2"), &left, None), "T2");
        assert_eq!(found, "");
        assert_eq!(said_while_running(claim(Some("T2"), &found, None), "T2"), "");
        // Two runs back to back: the second finds it stopped and boots it itself, whatever the first left.
        assert_eq!(said_while_running(claim(None, &found, Some("T3")), "T3"), "booted at T3\n");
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
        // A record holds for the one boot it names: another boot a later run finds running is not a run's.
        assert_ne!(booted_by_a_run("2026-11-18T14:19:05Z"), booted_by_a_run("2026-11-18T15:02:11Z"));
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
