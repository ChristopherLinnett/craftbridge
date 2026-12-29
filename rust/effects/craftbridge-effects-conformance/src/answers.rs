//! The SDKs' answers on the host (`--answers`): each call on standard input made on one engine through the
//! request door the SDKs call, and answered on a line of standard output in the shape
//! `conformance/effects/README.md` sets out, so a binding's tests hold what the SDKs answer, a refusal in the
//! kind and sentence they give it, with no device and no second copy of the mapping that sorts the engine's
//! failures (`craftbridge-effects`' `map_engine`).
//!
//! The engine is the one an app starts, `start_effects_engine`, over the working folder as its container,
//! with its working folders inside it as the plug-in side's are (`host::folders`), rendering on the CPU,
//! which every host has.

use crate::corpus::Host;
use crate::host;
use crate::oracle::config_folder;
use craftbridge_core_ffi::{CraftError, Engine, Folders, GpuChoice, craft_error_message};
use serde_json::Value;
use std::io::{BufRead, Write};
use std::path::{Path, PathBuf};
use std::sync::Arc;

/// The flag that makes the runner answer calls.
pub(crate) const FLAG: &str = "--answers";

/// Answers every line of `input` on a line of `output`, each before the next is read, on one engine
/// started over `container`, which is shut down once the input ends.
pub(crate) fn answer_all(input: impl BufRead, output: &mut impl Write, container: &Path) -> Result<(), String> {
    let engine = start(container)?;
    let answered = input.lines().try_for_each(|call| {
        let call = call.map_err(|error| format!("cannot read a call: {error}"))?;
        writeln!(output, "{}", answer(&engine, &call)).map_err(|error| format!("cannot write an answer: {error}"))
    });
    let shut = pollster::block_on(engine.shut_down()).map_err(|error| format!("the engine did not shut down: {}", craft_error_message(error)));
    answered.and(shut)
}

/// One call's answer: the line's method, and after its first space the parameters as JSON text, handed to
/// the request door as written; the reply as the door answers it, or the refusal it throws.
fn answer(engine: &Engine, call: &str) -> String {
    let (method, params) = call.split_once(' ').unwrap_or((call, ""));
    match pollster::block_on(engine.request(method.to_string(), params.to_string())) {
        Ok(reply) => reply,
        Err(error) => refusal(error),
    }
}

/// A refusal as its line: the kind's name, as the SDKs' error types name it, and the sentence they give it.
fn refusal(error: CraftError) -> String {
    let kind = Value::from(host::kind(&error));
    let message = Value::from(craft_error_message(error));
    host::document([("refused", host::document([("kind", kind), ("message", message)]))]).to_string()
}

/// The engine an app starts, over `container`, every working folder inside it as the plug-in side has them.
fn start(container: &Path) -> Result<Arc<Engine>, String> {
    let folders = boundary(host::folders(container, config_folder(container), &Host::default()))?;
    craftbridge_effects_ffi::start_effects_engine(folders, GpuChoice::CpuOnly)
        .map_err(|error| format!("the engine did not start: {}", craft_error_message(error)))
}

/// `folders` as an app hands them over, in text: a path that is not Unicode, which no SDK can name, is refused.
fn boundary(folders: craftbridge_core::folders::Folders) -> Result<Folders, String> {
    let text = |path: PathBuf| path.into_os_string().into_string().map_err(|path| format!("the folder {path:?} is not Unicode, which an app's folders are"));
    let craftbridge_core::folders::Folders { container, bundle, config, cache, models, staged, plugins, fonts } = folders;
    Ok(Folders {
        container: text(container)?,
        bundle: bundle.map(text).transpose()?,
        config: text(config)?,
        cache: text(cache)?,
        models: text(models)?,
        staged: text(staged)?,
        plugins: plugins.map(text).transpose()?,
        fonts: fonts.into_iter().map(text).collect::<Result<_, _>>()?,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::corpus::{Call, Expect, Step, in_folder};
    use crate::documents::without_folder;
    use crate::host::Plan;
    use std::collections::BTreeMap;

    /// The answers of `calls`, one a line, made on an engine over `folder`.
    fn answered(calls: &[String], folder: &Path) -> Vec<String> {
        let mut output = Vec::new();
        answer_all(calls.join("\n").as_bytes(), &mut output, folder).expect("the calls are answered");
        String::from_utf8(output).expect("the answers are UTF-8").lines().map(str::to_string).collect()
    }

    /// What the plug-in side prints for `calls` made as one step over `folder`, as the corpus's runner has
    /// one made: the last call's answer, and a refusal as `{error, kind}`.
    fn plugged(host: &Host, calls: &[Call], folder: &Path) -> String {
        let failures = crate::check::failures().expect("the rows read").to_vec();
        let plan =
            serde_json::to_string(&Plan { host: host.clone(), calls: calls.to_vec(), under_way: 0, reads: None, failures }).expect("the plan is written");
        host::run(&in_folder(&plan, folder), "", folder, config_folder(folder)).expect("the plug-in side makes the step")
    }

    /// Whether the request door makes `step`'s calls as written: not a step whose app is handed plug-ins or
    /// the GPU, nor one that holds a call of another door.
    fn door_makes(step: &Step) -> bool {
        let request = |call: &Call| matches!(call, Call::Request { files, progress: None, .. } if files.is_empty());
        step.host.plugins.is_none() && !step.host.gpu && step.calls.iter().all(request)
    }

    /// The door's answer to the last of `step`'s calls over `folder`: each call made on one engine as
    /// [`answer_all`] makes a line, one after another, and a call that takes a parameter from the answer
    /// before it handed that answer's value through the plug-in side's own carry, as its runner hands it.
    fn door_answer(step: &Step, folder: &Path) -> String {
        let engine = start(folder).expect("the engine starts");
        let mut before = String::new();
        for call in &step.calls {
            let Call::Request { method, params, from_answer, .. } = call else { continue };
            let written: Value = serde_json::from_str(&in_folder(&params.to_string(), folder)).expect("the parameters are JSON");
            let sent = host::taking(method, written, from_answer, &before).expect("the answer before the call holds what it takes");
            before = answer(&engine, &format!("{method} {sent}"));
        }
        pollster::block_on(engine.shut_down()).expect("the engine shuts down");
        before
    }

    /// Every refusal the corpus holds, each step an expectation of `/kind` reads, made through the door over
    /// what its scenario's steps before it left, in a folder beside the plug-in side's: the kind and the
    /// sentence are the ones the plug-in prints, which are what the SDKs' runners print, and the corpus's. The
    /// steps before it are the plug-in's on both sides, since all that reaches a later step is the files one
    /// leaves. The one refusal the door does not make is the stop of an export at a fraction of its frames:
    /// the caller's own stop of a call that reports progress, which no request makes.
    #[test]
    fn each_refusal_of_the_corpus_is_answered_in_the_kind_and_sentence_the_plug_in_gives_it() {
        let file = crate::default_corpus();
        let corpus = crate::testing::repository_corpus();
        let (mut listed, mut refused, mut unmade) = (0, 0, Vec::new());
        for scenario in &corpus.scenarios {
            let wanted = |pointer: &str| -> BTreeMap<usize, Option<String>> {
                let equals = |expect: &Expect| expect.equals.as_ref().and_then(toml::Value::as_str).map(str::to_string);
                scenario.expects.iter().filter(|expect| expect.pointer == pointer).map(|expect| (expect.step, equals(expect))).collect()
            };
            let (kinds, sentences) = (wanted("/kind"), wanted("/error"));
            listed += kinds.len();
            let scratch = tempfile::tempdir().expect("scratch");
            // Names of one length, as a refusal may name a path.
            let [door, plugin] = ["door", "plug"].map(|side| scratch.path().join(side));
            let made: Vec<usize> = kinds.keys().copied().filter(|index| scenario.steps.get(*index).is_some_and(door_makes)).collect();
            unmade.extend(kinds.keys().filter(|index| !made.contains(index)).map(|index| format!("{} step {index}", scenario.id)));
            let Some(last) = made.last() else { continue };
            for folder in [&door, &plugin] {
                std::fs::create_dir(folder).expect("the side's folder");
                for fixture in &scenario.fixtures {
                    crate::check::place(fixture, file.parent().expect("the corpus's folder"), folder).expect("the fixture is placed");
                }
            }
            for (index, step) in scenario.steps.iter().enumerate().take(last + 1) {
                let printed = plugged(&step.host, &step.calls, &plugin);
                let (Some(kind), true) = (kinds.get(&index), door_makes(step)) else {
                    plugged(&step.host, &step.calls, &door);
                    continue;
                };
                let at = format!("{} step {index}", scenario.id);
                let printed: Value = serde_json::from_str(&printed).expect("the plug-in printed JSON");
                assert_eq!(printed["kind"].as_str(), kind.as_deref(), "{at}: the plug-in's kind is not the corpus's");
                if let Some(Some(words)) = sentences.get(&index) {
                    assert_eq!(printed["error"].as_str(), Some(words.as_str()), "{at}: the plug-in's sentence is not the corpus's");
                }
                let refusal = host::document([("refused", host::document([("kind", printed["kind"].clone()), ("message", printed["error"].clone())]))]);
                let answer = door_answer(step, &door);
                let marked = |text: &str, folder: &Path| serde_json::from_str::<Value>(&without_folder(text, folder)).ok();
                assert_eq!(marked(&answer, &door), marked(&refusal.to_string(), &plugin), "{at}: the door's answer is not the plug-in's refusal");
                refused += 1;
            }
        }
        assert_eq!(unmade, ["T22 step 1"], "a refusal the door does not make must be one no request makes");
        assert_eq!(refused + unmade.len(), listed, "every refusal of the corpus is made through the door or named as one it does not make");
    }

    /// A reply is the text the SDKs' request door answers, unchanged, and every line is made on the one
    /// engine: each line answers what the same call answers on an engine an app starts, after the same calls,
    /// and the last what the plug-in side prints for them made as one step.
    #[test]
    fn a_reply_is_the_text_the_request_door_answers_after_the_calls_before_it() {
        let calls = [
            (
                "run",
                r#"{"steps":[{"command":"comp.new","params":{"name":"Card","width":64,"height":36}},{"command":"layer.newText","params":{"comp":1,"text":"Hi"}}]}"#,
            ),
            ("commands", r#"{"filter":"comp.new"}"#),
            ("exec", r#"{"command":"comp.info","params":{"comp":1}}"#),
        ];
        let scratch = tempfile::tempdir().expect("scratch");
        let [door, sdk, plugin] = ["door", "sdks", "plug"].map(|side| scratch.path().join(side));
        let answers = answered(&calls.map(|(method, params)| format!("{method} {params}")), &door);
        let engine = start(&sdk).expect("the engine starts");
        let replies = calls.map(|(method, params)| pollster::block_on(engine.request(method.to_string(), params.to_string())).expect("the call answers"));
        pollster::block_on(engine.shut_down()).expect("the engine shuts down");
        assert_eq!(answers, replies);
        let requests = calls.map(|(method, params)| Call::Request {
            method: method.to_string(),
            params: serde_json::from_str(params).expect("JSON"),
            files: BTreeMap::new(),
            progress: None,
            from_answer: BTreeMap::new(),
        });
        assert_eq!(answers.last(), Some(&plugged(&Host::default(), &requests, &plugin)));
        let made: Value = serde_json::from_str(answers.last().expect("the last reply")).expect("JSON");
        assert_eq!(made["layers"][0]["name"], "Hi", "the last call read what the first made: {made}");
    }
}
