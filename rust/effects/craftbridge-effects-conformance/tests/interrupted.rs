//! A runner that ends while a step runs leaves nothing of the step's process group running: interrupted
//! from its terminal, whose Ctrl-C reaches the runner's group and not the step's, or killed outright, which
//! no handler of the runner's would see. Run as a process, because what is held is what happens after the
//! runner itself has gone.

use craftbridge_process::{Group, Witness, poll_until};
use std::os::unix::fs::PermissionsExt;
use std::process::{Command, Stdio};
use std::time::Duration;

/// Longest the step may take to start: a freshly written script can wait on the system's first-run scan
/// for many seconds, so this is the bound the runner gives a step itself.
const STARTS_WITHIN: Duration = Duration::from_secs(300);

/// Longest the step's processes may outlive the runner. The wait ends at the step's witness's end, which
/// comes as soon as the last of them has gone, so nothing here waits a fixed time. The step's guard ends
/// its group within moments of the runner's end however it ends (`craftbridge_process::Group`), so this
/// bound is no budget for a loaded machine but a hang guard, as generous as the start bound above and well
/// inside the step's own sleep: it is reached only by a group the guard did not end whole, whether it died,
/// was never armed, or left a process of it running.
const GONE_WITHIN: Duration = Duration::from_secs(300);

#[test]
fn a_runner_that_ends_while_a_step_runs_leaves_nothing_of_the_step_running() {
    // Ctrl-C at a terminal signals the runner's whole group; a kill outright, which reaches the runner's group
    // too, is one no handler sees.
    for signal in ["INT", "KILL"] {
        let scratch = tempfile::tempdir().expect("scratch");
        let mut witness = Witness::at(scratch.path().join("witness")).expect("a witness");
        let oracle = scratch.path().join("oracle.sh");
        // The step opens the witness beside the script as its descriptor 3, which its `sleep` inherits, and
        // says so once its shell waits on that `sleep`; both outlast every bound here.
        std::fs::write(&oracle, "#!/bin/sh\nexec 3>\"${0%/*}/witness\"\nsleep 600 & printf x >&3; wait\n").expect("write the oracle");
        std::fs::set_permissions(&oracle, std::fs::Permissions::from_mode(0o755)).expect("make it executable");
        // A job of its own, as a terminal starts one, led by a guard of the test's.
        let mut runner = Group::spawn(
            Command::new(env!("CARGO_BIN_EXE_craftbridge-effects-conformance"))
                .args(["--scenario", "T1", "--oracle"])
                .arg(&oracle)
                // The runner's own scratch folders, which it cannot remove once it has been ended, go here.
                .env("TMPDIR", scratch.path())
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null()),
        )
        .expect("start the runner");
        assert_eq!(witness.said(STARTS_WITHIN), Ok(Some(b'x')), "{signal}: the step never started");
        runner.signal(signal).expect("signal the runner's group");
        // A kill outright ends the runner's guard beside it, which a look can find gone before the runner
        // itself has been reaped; the next look finds the runner's end.
        let mut ended_by = None;
        assert!(
            poll_until(GONE_WITHIN, || {
                ended_by = runner.try_wait().ok().flatten();
                ended_by.is_some()
            }),
            "{signal}: the runner never ended"
        );
        runner.stop().expect("stop what is left of the runner's group");
        let gone = witness.ended(GONE_WITHIN).expect("the witness reads");
        assert!(gone, "{signal}: the runner ended ({ended_by:?}) and a process of its step ran on");
    }
}
