//! `--answers` as a binding runs it: a process started in the folder that is to be the engine's container, a
//! call written on its input, and the call's answer read on its output while the input stays open, before the
//! next call is written; the end of the input ends it. Run as a process, because what is held is what its two
//! streams carry and when.

use serde_json::Value;
use std::io::{BufRead, BufReader, Write};
use std::process::{Command, Stdio};
use std::sync::mpsc;
use std::time::Duration;

/// Longest one answer may take. The engine starts before the first call is made, which takes seconds on a
/// loaded machine; this bounds a hang, and nothing waits it out, since an answer ends the wait as it comes.
const ANSWERED_WITHIN: Duration = Duration::from_secs(300);

#[test]
fn each_call_is_answered_on_a_line_of_its_own_before_the_next_is_written_and_the_end_of_the_input_ends_it() {
    let scratch = tempfile::tempdir().expect("scratch");
    let mut runner = Command::new(env!("CARGO_BIN_EXE_craftbridge-effects-conformance"))
        .arg("--answers")
        .current_dir(scratch.path())
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .expect("start the runner");
    let mut input = runner.stdin.take().expect("its input");
    let output = runner.stdout.take().expect("its output");
    let (lines, answers) = mpsc::channel();
    let reader = std::thread::spawn(move || BufReader::new(output).lines().map_while(Result::ok).try_for_each(|line| lines.send(line)));
    let mut ask = |call: &str| -> Value {
        writeln!(input, "{call}").expect("write the call");
        let answer = answers.recv_timeout(ANSWERED_WITHIN).expect("an answer while the input is still open");
        serde_json::from_str(&answer).unwrap_or_else(|error| panic!("an answer is one line of JSON: {error}: {answer}"))
    };
    let made = ask(r#"run {"steps":[{"command":"comp.new","params":{"name":"Card","width":64,"height":36}}]}"#);
    let missing = ask(r#"exec {"command":"comp.info","params":{"comp":9}}"#);
    let not_json = ask("info {");
    let read = ask(r#"exec {"command":"comp.info","params":{"comp":1}}"#);
    drop(input);
    let status = runner.wait().expect("the runner ends");
    assert!(status.success(), "the end of the input ended it with {status}");
    assert!(reader.join().is_ok_and(|read| read.is_ok()), "the reader of its output stopped early");
    assert!(answers.try_recv().is_err(), "it answered more than the calls it was given");
    assert_eq!(made[0]["command"], "comp.new", "{made}");
    for (refusal, kind) in [(&missing, "NotFound"), (&not_json, "InvalidParams")] {
        assert_eq!(refusal["refused"]["kind"], kind, "{refusal}");
        assert!(refusal["refused"]["message"].as_str().is_some_and(|words| !words.is_empty()), "{refusal}");
    }
    assert_eq!(read["name"], "Card", "a call after two refusals reads what the first call made: {read}");
}
