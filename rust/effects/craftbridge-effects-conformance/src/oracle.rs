//! A side of a scenario, and the one way either is started: as a process, in a cleared environment holding
//! only its configuration folder. The oracle is the EffectCraft command line, built from the pinned
//! official revision by `tools/oracle.sh`; the plug-in side is this runner started again (`plugin.rs`).
//! Behind a trait so the comparison is tested without either.

use crate::corpus::{Step, in_folder};
use craftbridge_process::Group;
use std::fs::File;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{Duration, Instant};

/// What one invocation did.
pub(crate) struct Outcome {
    pub(crate) success: bool,
    /// How the process ended, for the failure that names it.
    pub(crate) ended: String,
    pub(crate) stdout: String,
    pub(crate) stderr: String,
}

pub(crate) trait Side {
    /// Runs the step in `folder`, which holds every file the step reads or writes.
    fn run(&self, folder: &Path, step: &Step) -> Result<Outcome, String>;
}

/// The one variable a side is given: where EffectCraft keeps its settings. The command line reads it
/// itself, and the plug-in's host reads it for the app's configuration folder, so a side's settings are
/// its scenario's own on both.
pub(crate) const CONFIG_VARIABLE: &str = "EFFECTCRAFT_CONFIG_DIR";

/// A step's lines of standard input, each with the folder `folder` where it says `<container>`, as the step
/// reads them.
pub(crate) fn stdin_text(stdin: &[String], folder: &Path) -> String {
    stdin.iter().map(|line| format!("{}\n", in_folder(line, folder))).collect()
}

/// The configuration folder of a side that runs in `folder`.
pub(crate) fn config_folder(folder: &Path) -> PathBuf {
    folder.join(".config")
}

/// A binary run as a step. A step that outlives `timeout` is killed with everything it started, as far as
/// `craftbridge_process::Killed` says, so a hung export fails the gate instead of holding it, and leaves no
/// helper the runner may signal running on the machine; and so is a step the runner leaves running when it
/// is interrupted or killed itself, bar what `craftbridge_process::Group` says its guard's one kill can
/// miss.
pub(crate) struct Cli {
    pub(crate) binary: PathBuf,
    pub(crate) timeout: Duration,
}

/// How often a running step is looked at again.
const POLL: Duration = Duration::from_millis(20);

impl Side for Cli {
    fn run(&self, folder: &Path, step: &Step) -> Result<Outcome, String> {
        let args: Vec<String> = step.args.iter().map(|arg| in_folder(arg, folder)).collect();
        self.invoke(folder, &args, &step.stdin)
    }
}

impl Cli {
    /// Runs the binary with `args`, as they are, in `folder`, reading `stdin` as lines, each with `folder`
    /// written where it says [`crate::corpus::CONTAINER`]. An argument is never rewritten here: the plug-in's
    /// is its serialized plan, whose text holds what its calls take from an answer as the corpus wrote it.
    pub(crate) fn invoke(&self, folder: &Path, args: &[String], stdin: &[String]) -> Result<Outcome, String> {
        // Output goes to files, not pipes: nothing then has to be read while the process runs, and a step
        // that prints a lot cannot block on a full pipe.
        let stdout_path = folder.join(".oracle-stdout");
        let stderr_path = folder.join(".oracle-stderr");
        let stdin_path = folder.join(".oracle-stdin");
        std::fs::write(&stdin_path, stdin_text(stdin, folder)).map_err(|error| format!("cannot write {}: {error}", stdin_path.display()))?;
        let input = File::open(&stdin_path).map_err(|error| format!("cannot open {}: {error}", stdin_path.display()))?;
        let create = |path: &Path| File::create(path).map_err(|error| format!("cannot create {}: {error}", path.display()));
        // The step runs in a process group of its own, which is what a timeout stops: whatever the step
        // starts joins its group, and a kill of the step alone leaves those running. A terminal's Ctrl-C
        // goes to the runner's group and so no longer reaches the step's, which the group's guard ends
        // when the runner ends first, however it ends.
        let mut step = Group::spawn(
            Command::new(&self.binary)
                .args(args)
                .current_dir(folder)
                // A side inherits nothing from the runner's environment and is given one variable, its
                // configuration folder, the scenario's own. EffectCraft, the Craft libraries and the crates
                // under them read settings from variables spelt with no common prefix (font folders, the
                // compositor, the GPU adapter, thread counts, the locale, the time zone, the user's own font
                // folder through HOME, the loader's DYLD_ ones), and more with every pin, so no list of what to
                // drop stays complete: a variable a side is not given is one it reads at its default, which
                // is EffectCraft as it is, whatever shell starts the gate. It needs none to run; what stays the
                // machine's is the system itself, its own fonts among it. The plug-in side starts here too,
                // so both sides have the one environment this call makes.
                .env_clear()
                .env(CONFIG_VARIABLE, config_folder(folder))
                .stdin(input)
                .stdout(create(&stdout_path)?)
                .stderr(create(&stderr_path)?),
        )
        .map_err(|error| format!("cannot start {}: {error}", self.binary.display()))?;
        let started = Instant::now();
        let status = loop {
            match step.try_wait().map_err(|error| format!("cannot wait for {}: {error}", self.binary.display()))? {
                Some(status) => break status,
                None if started.elapsed() >= self.timeout => {
                    // The step may have ended in the meantime; either way its group is killed and the step
                    // reaped before this answers, which says as much as the stop knows and no more.
                    let seconds = self.timeout.as_secs();
                    return match step.stop() {
                        Ok(killed) => Err(format!("did not finish within {seconds} s, and {killed}")),
                        Err(error) => Err(format!("did not finish within {seconds} s and could not be stopped: {error}")),
                    };
                }
                None => std::thread::sleep(POLL),
            }
        };
        let read = |path: &Path| {
            std::fs::read(path).map(|bytes| String::from_utf8_lossy(&bytes).into_owned()).map_err(|error| format!("cannot read {}: {error}", path.display()))
        };
        Ok(Outcome { success: status.success(), ended: status.to_string(), stdout: read(&stdout_path)?, stderr: read(&stderr_path)? })
    }
}

#[cfg(test)]
#[cfg(unix)]
mod tests {
    use super::*;
    use crate::corpus::Host;
    use craftbridge_process::{Killed, Witness};

    /// How long the step the timeout test stops would run if nothing stopped it: longer than any bound a
    /// stop gives its group, so an orphan a stop missed is caught while it still runs — one that ended
    /// within the stop's own bound would excuse a stop that killed only the processes it started.
    const OUTLASTING_STEP: Duration = Duration::from_secs(120);

    /// A runner of the script `body`, under the bound the runner gives every real step. Every step but the
    /// timeout test's ends on its own, so that bound only stops one that is truly stuck: a loaded machine,
    /// or a freshly written script waiting for the system's first-run scan, holds a step far past any pace
    /// a test might guess, and no test's pace depends on it.
    fn script(folder: &Path, body: &str) -> Cli {
        Cli { binary: crate::testing::executable(folder, "oracle.sh", body), timeout: crate::STEP_TIMEOUT }
    }

    /// The oracle's whole environment is its configuration folder: whatever the runner's process holds (HOME,
    /// and here cargo's own variables) stays behind. Only the names the shell running the script exports
    /// for itself are left out of the comparison.
    #[test]
    fn the_oracle_is_given_its_configuration_folder_and_nothing_of_the_runners_environment() {
        let scratch = tempfile::tempdir().expect("scratch");
        let dir = scratch.path().to_path_buf();
        let outcome = script(&dir, "exec /usr/bin/env").invoke(&dir, &[], &[]).expect("runs");
        crate::testing::assert_only_the_configuration_folder(&outcome.stdout, &dir);
    }

    #[test]
    fn output_arguments_and_the_working_folder_reach_the_process_and_come_back() {
        let scratch = tempfile::tempdir().expect("scratch");
        let dir = scratch.path().to_path_buf();
        let cli = script(&dir, "echo \"$1 $2\"; pwd >&2; echo made > out.txt");
        let outcome = cli.invoke(&dir, &["a b".to_string(), "c".to_string()], &[]).expect("runs");
        assert!(outcome.success);
        assert_eq!(outcome.stdout.trim(), "a b c");
        assert!(outcome.stderr.trim().ends_with(dir.file_name().and_then(|name| name.to_str()).unwrap_or("?")), "{}", outcome.stderr);
        assert!(dir.join("out.txt").is_file());
    }

    /// The lines a step reads reach its standard input, one to a line, and a step's arguments and lines name
    /// its folder where they say the container is.
    #[test]
    fn lines_reach_the_step_on_its_input_and_the_container_is_the_folder_in_arguments_and_lines() {
        let scratch = tempfile::tempdir().expect("scratch");
        let dir = scratch.path().to_path_buf();
        let step = Step {
            args: vec!["<container>/a".to_string()],
            stdin: vec!["x <container>".to_string(), "y".to_string()],
            fails: false,
            host: Host::default(),
            calls: Vec::new(),
            under_way: 0,
        };
        let outcome = script(&dir, "echo \"$1\"; cat").run(&dir, &step).expect("runs");
        assert_eq!(outcome.stdout, format!("{0}/a\nx {0}\ny\n", dir.display()));
        let silent = script(&dir, "cat").invoke(&dir, &[], &[]).expect("runs");
        assert_eq!(silent.stdout, "", "a step with no lines reads an empty input");
    }

    #[test]
    fn a_failing_step_reports_how_it_ended() {
        let scratch = tempfile::tempdir().expect("scratch");
        let dir = scratch.path().to_path_buf();
        let outcome = script(&dir, "echo no >&2; exit 3").invoke(&dir, &[], &[]).expect("runs");
        assert!(!outcome.success && outcome.ended.contains('3') && outcome.stderr.trim() == "no");
    }

    #[test]
    fn a_step_that_outlives_the_timeout_is_stopped_and_named() {
        let scratch = tempfile::tempdir().expect("scratch");
        let dir = scratch.path().to_path_buf();
        let mut cli = script(&dir, &format!("exec sleep {}", OUTLASTING_STEP.as_secs()));
        cli.timeout = Duration::from_millis(200);
        let started = Instant::now();
        let error = cli.invoke(&dir, &[], &[]).err().unwrap_or_default();
        let elapsed = started.elapsed();
        assert_eq!(error, format!("did not finish within 0 s, and {Killed}"));
        // The step starts after `started` and cannot end by itself sooner than `OUTLASTING_STEP` after it,
        // so a return before then is the runner's stop: a slow start, the first-run scan included, delays
        // only the step, and the kill reaches a step held by the scan at once.
        assert!(elapsed >= cli.timeout && elapsed < OUTLASTING_STEP, "stopped after {elapsed:?}");
    }

    /// How long the processes of a step the runner cut short may take to end once it has answered: a kill
    /// ends them at once, and this stays well inside `OUTLASTING_STEP`, so their end is the runner's doing.
    const GONE_WITHIN: Duration = Duration::from_secs(60);

    /// Runs the step `body` until the runner cuts it short, by its timeout or because the step's group can
    /// no longer be guarded, and answers the runner's error and whether every process of the step had ended
    /// within `GONE_WITHIN` of its answer. The step first opens a witness, `witness` in its folder, as its
    /// descriptor 3, which everything it starts inherits, and `body` says `x` there once it has started what
    /// it runs. The script first runs once to its end under the runner's own bound, so the system's
    /// first-run scan of a freshly written file, which can outlast any timeout a test sets, is over before
    /// the timed run. A step the machine still starts later than the timeout never says it started, so it
    /// is given a longer timeout each time it has not.
    fn a_cut_short_step(body: &str) -> (String, bool) {
        let scratch = tempfile::tempdir().expect("scratch");
        let dir = scratch.path().to_path_buf();
        let mut cli = script(&dir, &format!("[ \"$1\" = once ] && exit 0\nexec 3>witness\n{body}"));
        assert!(cli.invoke(&dir, &["once".to_string()], &[]).is_ok_and(|outcome| outcome.success), "the script never ran to its end");
        for seconds in [1, 4, 16] {
            let mut witness = Witness::at(dir.join("witness")).expect("a witness");
            cli.timeout = Duration::from_secs(seconds);
            let error = cli.invoke(&dir, &[], &[]).err().unwrap_or_default();
            if witness.said(Duration::from_secs(1)) == Ok(Some(b'x')) {
                return (error, witness.ended(GONE_WITHIN).expect("the witness reads"));
            }
        }
        panic!("the step never started within 16 s");
    }

    /// A step that waits on a child of its own (the shell running `sleep` without `exec`), one whose child
    /// starts a child, and one whose children ignore every signal a terminal sends leave nothing of their
    /// group running once the runner has answered: a kill of the step alone leaves the sleeps behind.
    #[test]
    fn a_timed_out_step_leaves_no_process_of_its_group_running() {
        let sleep = OUTLASTING_STEP.as_secs();
        let bodies = [
            format!("sleep {sleep} & printf x >&3; wait"),
            format!("sh -c 'sleep {sleep} & printf x >&3; wait' & wait"),
            format!("sh -c 'trap \"\" INT TERM HUP; sleep {sleep} & printf x >&3; wait' & wait"),
        ];
        for body in bodies {
            let (error, ended) = a_cut_short_step(&body);
            assert!(error.ends_with(&format!(", and {Killed}")), "{body}: {error}");
            assert!(ended, "{body}: a process of the step ran on after the runner answered");
        }
    }

    /// A step whose group loses its guard while it runs is failed at once, naming the guard, and its group is
    /// stopped before the runner answers: a group no longer guarded is stopped rather than left unwatched.
    /// Here the step sends its own group, `0`, a signal it ignores and the guard does not, which ends the
    /// guard alone.
    #[test]
    fn a_step_whose_guard_is_killed_is_failed_and_its_group_stopped() {
        let (error, ended) = a_cut_short_step(&format!("trap '' USR1; sleep {} & printf x >&3; kill -s USR1 0; wait", OUTLASTING_STEP.as_secs()));
        assert!(error.contains("guard has gone"), "{error}");
        assert!(ended, "a process of the step ran on after the runner answered");
    }

    #[test]
    fn a_missing_binary_is_an_error_naming_it() {
        let scratch = tempfile::tempdir().expect("scratch");
        let dir = scratch.path().to_path_buf();
        let cli = Cli { binary: dir.join("nothing-here"), timeout: crate::STEP_TIMEOUT };
        assert!(cli.invoke(&dir, &[], &[]).err().unwrap_or_default().contains("nothing-here"));
    }
}
