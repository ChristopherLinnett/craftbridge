//! The plug-in as a side of a scenario: the runner started again with the step's calls (`--plugin-step`),
//! so the plug-in runs as a process of its own under the environment every side has (`oracle.rs`), and a
//! crash or a hang of the app is that step's failure and not the runner's.

use crate::corpus::Step;
use crate::host::Plan;
use crate::oracle::{Cli, Outcome, Side};
use std::path::Path;

/// The flag that makes the runner a plug-in host for one step.
pub(crate) const FLAG: &str = "--plugin-step";

/// The runner itself, started once per step.
pub(crate) struct Plugin {
    pub(crate) cli: Cli,
    /// Whether each step records what the reads answer of the document it left, beside its folder
    /// ([`Plan::reads`], [`crate::replies::beside`]).
    pub(crate) reads: bool,
}

impl Plugin {
    /// The text of the plan of `step` run in `folder`. The folder is written into every path of the host and
    /// the calls before the plan is serialized, and the plan's text is handed on as it is: a rewrite of that
    /// text would reach a name or a pointer a call takes from an answer, and would write a folder's quote or
    /// backslash into JSON unescaped.
    pub(crate) fn plan(folder: &Path, step: &Step, reads: bool) -> Result<String, String> {
        let reads = reads.then(|| crate::replies::beside(folder));
        let calls = step.calls.iter().map(|call| call.in_folder(folder)).collect();
        let failures = crate::check::failures()?.to_vec();
        let plan = Plan { host: step.host.in_folder(folder), calls, under_way: step.under_way, reads, failures };
        serde_json::to_string(&plan).map_err(|error| format!("cannot write the step's calls: {error}"))
    }
}

impl Side for Plugin {
    fn run(&self, folder: &Path, step: &Step) -> Result<Outcome, String> {
        self.cli.invoke(folder, &[FLAG.to_string(), Self::plan(folder, step, self.reads)?], &step.stdin)
    }
}

#[cfg(test)]
#[cfg(unix)]
mod tests {
    use super::*;
    use crate::corpus::{Call, Host};

    /// The plug-in side over a script that reports how it was started: the plug-in is the runner started
    /// again, and the script stands for the runner so what reaches it can be read.
    fn side(folder: &Path, body: &str) -> Plugin {
        Plugin { cli: Cli { binary: crate::testing::executable(folder, "runner.sh", body), timeout: crate::STEP_TIMEOUT }, reads: false }
    }

    /// A request of `info` with `params`, taking from the answer before it what `from_answer` names.
    fn info(params: serde_json::Value, from_answer: &[(&str, &str)]) -> Call {
        Call::Request {
            method: "info".to_string(),
            params,
            files: Default::default(),
            progress: None,
            from_answer: from_answer.iter().map(|(name, pointer)| (name.to_string(), pointer.to_string())).collect(),
        }
    }

    fn step(plugins: Option<&str>) -> Step {
        Step {
            args: Vec::new(),
            stdin: vec!["a line in <container>".to_string()],
            fails: false,
            host: Host { plugins: plugins.map(str::to_string), gpu: true },
            calls: vec![info(serde_json::json!({"path": "<container>/x"}), &[])],
            under_way: 0,
        }
    }

    /// The plug-in side has the oracle's environment: the same cleared one, with the one variable naming
    /// its own configuration folder, and not a variable of the runner's own (HOME and cargo's are there).
    #[test]
    fn the_plug_in_is_started_in_the_environment_the_oracle_has() {
        let scratch = tempfile::tempdir().expect("scratch");
        let dir = scratch.path().to_path_buf();
        let outcome = side(&dir, "/usr/bin/env").run(&dir, &step(None)).expect("runs");
        crate::testing::assert_only_the_configuration_folder(&outcome.stdout, &dir);
    }

    #[test]
    fn the_calls_reach_the_runner_as_one_argument_and_the_lines_on_its_input_with_the_folder_written_in() {
        let scratch = tempfile::tempdir().expect("scratch");
        let dir = scratch.path().to_path_buf();
        let leaving = Step { under_way: 2, ..step(Some("plug-ins")) };
        let outcome = side(&dir, "echo \"$1\"; echo \"$#\"; echo \"$2\"; cat").run(&dir, &leaving).expect("runs");
        let lines: Vec<&str> = outcome.stdout.lines().collect();
        let [flag, count, plan, input] = lines.as_slice() else { panic!("four lines expected: {lines:?}") };
        assert_eq!((*flag, *count), (FLAG, "2"));
        assert_eq!(*input, format!("a line in {}", dir.display()));
        let plan: Plan = serde_json::from_str(plan).expect("the plan is JSON");
        assert_eq!(plan.host.plugins.as_deref(), Some("plug-ins"));
        assert!(plan.host.gpu);
        assert_eq!(plan.under_way, 2);
        assert!(
            matches!(plan.calls.as_slice(), [Call::Request { method, params, .. }] if method == "info" && params["path"] == format!("{}/x", dir.display())),
            "{plan:?}"
        );
    }

    /// The side hands every step the plan its maker set the mark into: a step of a description run records
    /// the reads of the document it left beside the step's folder and a step of a gate records none, and both
    /// learn which from the plan the side writes, so what reaches the runner is what the side was made to ask for.
    #[test]
    fn the_plan_says_whether_the_steps_record_the_reads() {
        let scratch = tempfile::tempdir().expect("scratch");
        let dir = scratch.path().to_path_buf();
        let asked = |reads: bool| {
            let plugin = Plugin { reads, ..side(&dir, "printf '%s' \"$2\"") };
            let outcome = plugin.run(&dir, &step(None)).expect("runs");
            serde_json::from_str::<Plan>(&outcome.stdout).expect("the plan is JSON").reads
        };
        assert_eq!(asked(false), None, "a step of a gate records no reads");
        assert_eq!(asked(true), Some(crate::replies::beside(&dir)), "a step of a description run records them beside its folder");
    }

    /// The folder reaches the runner in the calls' parameters and nowhere else: a call that takes from an answer
    /// under a name and at a pointer that both say `<container>` reaches it as the corpus wrote it, and the
    /// runner's failure for that pointer names it unchanged. The folder's name holds a quote and a backslash,
    /// which the plan's JSON escapes.
    #[test]
    fn the_folder_is_written_into_the_parameters_and_never_into_what_a_call_takes_from_an_answer() {
        let scratch = tempfile::tempdir().expect("scratch");
        let dir = scratch.path().join("a \"quoted\" \\ folder");
        std::fs::create_dir(&dir).expect("the folder");
        let calls = vec![info(serde_json::json!({}), &[]), info(serde_json::json!({"path": "<container>/y"}), &[("at <container>", "/<container>")])];
        let step = Step { host: Host::default(), calls, ..step(None) };
        let outcome = side(&dir, "printf '%s' \"$2\"").run(&dir, &step).expect("runs");
        let handed = outcome.stdout.as_str();
        let plan: Plan = serde_json::from_str(handed).expect("the plan is JSON");
        assert!(
            matches!(plan.calls.as_slice(), [_, Call::Request { params, from_answer, .. }]
                if params["path"] == format!("{}/y", dir.display()) && from_answer.iter().eq([(&"at <container>".to_string(), &"/<container>".to_string())])),
            "{plan:?}"
        );
        let made = crate::host::run(handed, "", &dir, crate::oracle::config_folder(&dir));
        assert_eq!(made, Err("the answer before the call holds nothing at \"/<container>\"".to_string()));
    }

    /// Every path of the plan names the side's folder where it says `<container>`: a file a call reads, a frame's
    /// `out` and the host's plug-in folder, as well as the parameters. So the runner reads the script staged in
    /// the folder, writes the frame there and finds its plug-in folder there.
    #[test]
    fn every_path_of_the_plan_names_the_folder_where_it_says_so_and_the_runner_reads_and_writes_there() {
        let scratch = tempfile::tempdir().expect("scratch");
        let dir = scratch.path().to_path_buf();
        std::fs::write(dir.join("repro.jsonl"), "{\"start\": \"new\"}\n").expect("the script");
        std::fs::create_dir(dir.join("plug-ins")).expect("the plug-in folder");
        let calls = serde_json::from_value(serde_json::json!([
            {"kind": "request", "method": "replay", "files": {"script": "<container>/repro.jsonl"}},
            {"kind": "request", "method": "run", "params": {"steps": [{"command": "comp.new", "params": {"width": 8, "height": 6}}]}},
            {"kind": "frame", "format": "png", "out": "<container>/frame.png"},
        ]))
        .expect("calls");
        let step = Step { host: Host { plugins: Some("<container>/plug-ins".to_string()), gpu: false }, calls, ..step(None) };
        let outcome = side(&dir, "printf '%s' \"$2\"").run(&dir, &step).expect("runs");
        let plan: Plan = serde_json::from_str(&outcome.stdout).expect("the plan is JSON");
        let staged = |name: &str| dir.join(name).display().to_string();
        assert_eq!(plan.host.plugins, Some(staged("plug-ins")));
        assert!(
            matches!(plan.calls.as_slice(), [Call::Request { files, .. }, _, Call::Frame { out, .. }]
                if files.get("script") == Some(&staged("repro.jsonl")) && *out == staged("frame.png")),
            "{plan:?}"
        );
        let made = crate::host::run(&outcome.stdout, "", &dir, crate::oracle::config_folder(&dir)).expect("runs");
        assert_eq!(serde_json::from_str::<serde_json::Value>(&made).expect("JSON"), serde_json::json!({"width": 8, "height": 6}));
        assert_eq!(image::open(dir.join("frame.png")).expect("a PNG").to_rgba8().dimensions(), (8, 6));
    }
}
