//! The plug-in side of one step: an app built over the scenario's folder, the step's calls made on it, and
//! the last call's answer printed as the command line prints its own.
//!
//! The folder is the process's working folder, as it is the command line's, and the app's configuration
//! folder is the one the environment names, as the command line reads it from there. The plan arrives as
//! one JSON argument and the step's lines on standard input.

use crate::corpus::{Call, FrameFormat, Host, Progress};
use crate::hold::{Held, Hold};
use crate::under_way::UnderWay;
use craftbridge_core::folders::Folders;
use craftbridge_core::gpu::{GpuChoice, GpuDevice};
use craftbridge_core::{CraftApp, CraftError, PixelFormat};
use craftbridge_effects::EffectCraftApp;
use effectcraft_engine::render_queue::Exporter;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;

/// What a step asks of the plug-in.
#[derive(Debug, Serialize, Deserialize)]
pub(crate) struct Plan {
    pub(crate) host: Host,
    pub(crate) calls: Vec<Call>,
    /// How many background tasks the calls leave under way ([`crate::corpus::Step::under_way`]), each held so until
    /// the reads are recorded ([`crate::under_way`]).
    #[serde(default)]
    pub(crate) under_way: usize,
    /// The file the step adds what the reads answer of the document its calls left to, on a line of its own,
    /// beside what it prints as on any run ([`crate::replies::record`]): how the corpus is run to describe the
    /// reads' replies. None on every other run.
    #[serde(default)]
    pub(crate) reads: Option<PathBuf>,
    /// The failures an answer can report, each of which ends the step ([`crate::check::reports_a_failure`]): the
    /// runner reads them in the checkout it is started in, and the step is started in its scenario's folder.
    pub(crate) failures: Vec<crate::check::Failure>,
}

/// The variant of an error, as the plug-in's callers tell failures apart, by the name the SDKs' error types
/// give its row: what a step prints and what `--answers` answers. Exhaustive, so a new kind is named here
/// before the runner builds.
pub(crate) fn kind(error: &CraftError) -> &'static str {
    match error {
        CraftError::InvalidParams { .. } => "InvalidParams",
        CraftError::CommandFailed { .. } => "CommandFailed",
        CraftError::NotFound { .. } => "NotFound",
        CraftError::Unsupported { .. } => "Unsupported",
        CraftError::Cancelled => "Cancelled",
        CraftError::Io { .. } => "Io",
        CraftError::Gpu { .. } => "Gpu",
        CraftError::Internal { .. } => "Internal",
        CraftError::Busy { .. } => "Busy",
    }
}

/// A failed call as the document its step prints: a plug-in call that fails is an answer a scenario can
/// check, as the command line's `--json` failure is, where a step that could not run at all is not.
fn failure(error: &CraftError) -> Value {
    document([("error", Value::String(error.to_string())), ("kind", Value::String(kind(error).to_string()))])
}

/// Why a call printed no answer of its own: the plug-in's failure, which the step prints as the call's
/// answer, or the runner's, which fails the step, since no answer of the plug-in's could then be checked.
enum Unanswered {
    Plugin(CraftError),
    Runner(String),
}

impl From<CraftError> for Unanswered {
    fn from(error: CraftError) -> Self {
        Self::Plugin(error)
    }
}

/// An object of these entries. `json!` would do, but its expansion calls `unwrap`, which the gate refuses
/// everywhere outside a test.
pub(crate) fn document<const N: usize>(entries: [(&str, Value); N]) -> Value {
    Value::Object(entries.into_iter().map(|(key, value)| (key.to_string(), value)).collect())
}

/// The folders of an app whose container is `container`: the working folders sit inside it, and the
/// configuration folder is the one the environment names.
pub(crate) fn folders(container: &Path, config: PathBuf, host: &Host) -> Folders {
    Folders { config, plugins: host.plugins.as_ref().map(|folder| container.join(folder)), ..Folders::inside(container.to_path_buf(), ".") }
}

/// Makes the plan's calls in order on a new app over `container`, whose configuration folder is `config`,
/// and answers what the step prints: the last call's answer, or the first that refused or reports a failure, which
/// ends the step. A plan that asks for the reads has what they answer of the document the calls left, where they
/// ended, recorded beside that, and prints the same. The background tasks the plan says its calls leave under way are
/// held so from when they start until then, on every run: a plan that miscounts them fails its step, and so does one
/// that leaves any and whose call fails ([`printed`]), so no reads are recorded before every such task is held. Lines
/// of standard input are what `mcp` answers.
pub(crate) fn run(plan: &str, stdin: &str, container: &Path, config: PathBuf) -> Result<String, String> {
    let plan: Plan = serde_json::from_str(plan).map_err(|error| format!("the step's calls do not parse: {error}"))?;
    let (hold, under_way) = (Hold::default(), UnderWay::of(plan.under_way));
    let held = |exporter| -> Arc<dyn Exporter> { Arc::new(Held::new(exporter, hold.clone())) };
    let mut app = match EffectCraftApp::wrapping(&folders(container, config, &plan.host), held, |expressions| under_way.around(expressions)) {
        Ok(app) => app,
        Err(error) => return Ok(failure(&error).to_string()),
    };
    if plan.host.gpu {
        let gpu = gpu();
        // A machine with no device would run the GPU scenario on the CPU and pass it: the step fails instead.
        if gpu.parts().is_none() {
            return Err(format!("the step needs the GPU and the machine gave none: {}", gpu.summary()));
        }
        if let Err(error) = app.attach_gpu(&gpu) {
            return Ok(failure(&error).to_string());
        }
        // The app says where it renders: a step that asked for the GPU and renders on the CPU would compare
        // the CPU with itself.
        let renders_on =
            app.request("info", Value::Object(Default::default())).ok().and_then(|info| info.get("gpu").and_then(Value::as_str).map(str::to_string));
        if renders_on.as_deref() != Some(gpu.summary().as_str()) {
            return Err(format!("the app did not take the GPU: it says it renders on {renders_on:?}, not {}", gpu.summary()));
        }
    }
    let mut sent = Vec::new();
    let recorded = printed(&mut app, &plan, stdin, container, &hold, &mut sent).and_then(|printed| {
        under_way.reached()?;
        plan.reads.iter().try_for_each(|file| crate::replies::record(&mut app, &sent, file))?;
        Ok(printed)
    });
    // However the step ended, the tasks it started go on: none waits out the limit for a step that is over.
    let released = under_way.release();
    let printed = recorded?;
    released?;
    Ok(printed)
}

/// What the step prints: the last call's answer, or the first that refused or reports a failure, which ends the step
/// ([`crate::check::reports_a_failure`]), so the failure is the step's answer, which the scenario states at that step.
/// A step that leaves tasks under way is none a failure may end: it counts the tasks all its calls start, so nothing
/// says how many of them to hold before the reads, which would find each wherever the machine's speed left it.
fn printed(app: &mut EffectCraftApp, plan: &Plan, stdin: &str, container: &Path, hold: &Hold, sent: &mut Vec<Value>) -> Result<String, String> {
    let mut printed = String::new();
    for call in &plan.calls {
        let (answer, failed) = match make(app, call, &printed, stdin, container, hold, sent) {
            Ok(text) => {
                let failed = crate::check::reports_a_failure(&text, &plan.failures);
                (text, failed)
            }
            Err(Unanswered::Plugin(error)) => (failure(&error).to_string(), true),
            Err(Unanswered::Runner(why)) => return Err(why),
        };
        if failed && plan.under_way > 0 {
            return Err(format!(
                "the step says {} for the background tasks it leaves under way, so none of its calls may fail, and one answered {answer}",
                plan.under_way
            ));
        }
        printed = answer;
        if failed {
            break;
        }
    }
    Ok(printed)
}

/// The GPU a step that asks for one is given: the machine's own, asked for as an app asks for it. A machine
/// with no adapter answers a device that holds none ([`GpuDevice::parts`]).
pub(crate) fn gpu() -> GpuDevice {
    GpuDevice::request(GpuChoice::Preferred)
}

/// One call's answer as the text its step prints, made after the call that printed `before`; what the call hands
/// the plug-in is added to `sent`, as structured values, never text to be read again: a request's parameters as the
/// call sends them, with the commands of a script it hands over as the replay reads them; a frame's parameters; and
/// what each line of an MCP call sends, as the door reads the line.
fn make(app: &mut EffectCraftApp, call: &Call, before: &str, stdin: &str, container: &Path, hold: &Hold, sent: &mut Vec<Value>) -> Result<String, Unanswered> {
    match call {
        Call::Request { method, params, files, progress, from_answer } => {
            let mut params = params.clone();
            for (name, path) in files {
                let text = std::fs::read_to_string(container.join(path)).map_err(|error| CraftError::io(format!("cannot read {path}: {error}")))?;
                match params.as_object_mut() {
                    Some(object) => object.insert(name.clone(), Value::String(text)),
                    None => return Err(CraftError::invalid_params(format!("`{method}`: parameters that take a file must be an object")).into()),
                };
            }
            let params = taking(method, params, from_answer, before).map_err(Unanswered::Runner)?;
            sent.push(params.clone());
            sent.extend(craftbridge_effects::sent_in_script(method, &params));
            match progress {
                None => Ok(app.request(method, params)?.to_string()),
                Some(progress) => with_progress(app, method, params, progress, hold).map(|answer| answer.to_string()),
            }
        }
        Call::Frame { params, format, out } => {
            let wanted = match format {
                FrameFormat::Png => PixelFormat::Png,
                FrameFormat::Rgba8 => PixelFormat::Rgba8Straight,
            };
            sent.push(params.clone());
            let frame = app.frame(params.clone(), wanted)?;
            let bytes = match format {
                FrameFormat::Png => frame.data,
                FrameFormat::Rgba8 => encode_png(frame.width, frame.height, &frame.data)?,
            };
            std::fs::write(container.join(out), bytes).map_err(|error| CraftError::io(format!("cannot write {out}: {error}")))?;
            Ok(document([("width", frame.width.into()), ("height", frame.height.into())]).to_string())
        }
        Call::Mcp {} => {
            sent.extend(stdin.lines().flat_map(craftbridge_effects::sent_on_line));
            Ok(stdin.lines().filter_map(|line| app.mcp(line)).collect::<Vec<_>>().join("\n"))
        }
    }
}

/// `params`, the parameters of the request `method`, with each parameter `from_answer` names given the reference at
/// its pointer in the answer the request before the call printed, `before`, as `conformance/effects/from-answer.toml`
/// says, which every runner's tests hold it to: the parameters must be a table before any pointer is read, and the
/// names are taken in the order of their Unicode scalars, which is a `String`'s own order, its UTF-8 bytes'. Each
/// pointer is read by the runner's one parser and resolver ([`crate::pointer`]); the corpus's reader has refused a
/// malformed one before any step runs. What a pointer names is carried only as a [`reference`], sent as an
/// integer. A failure is the runner's, never the plug-in's: the plug-in answered what it answered, and the corpus
/// named a value it does not hold, or one that is no reference, which the plug-in is never sent.
pub(crate) fn taking(method: &str, mut params: Value, from_answer: &BTreeMap<String, String>, before: &str) -> Result<Value, String> {
    if from_answer.is_empty() {
        return Ok(params);
    }
    let object = params.as_object_mut().ok_or_else(|| format!("`{method}`: parameters that take from an answer must be a table"))?;
    let mut answer = crate::documents::stream(before)?.into_iter().next();
    for (name, pointer) in from_answer {
        // `Value`'s own text of a string is a JSON string literal, the one way every runner writes a pointer.
        let written = Value::from(pointer.as_str());
        let tokens = crate::pointer::parse(pointer)?;
        let held = answer.as_mut().ok_or_else(|| format!("there is no answer before the call to take {written} from"))?;
        let taken = crate::pointer::resolve(held, &tokens).ok_or_else(|| format!("the answer before the call holds nothing at {written}"))?;
        let whole = reference(taken).ok_or_else(|| {
            format!("the answer before the call holds no reference at {written}: a reference is a whole number from 0 to {LARGEST_REFERENCE}")
        })?;
        object.insert(name.clone(), Value::from(whole));
    }
    Ok(params)
}

/// The largest reference a call takes from an answer, 2^53 - 1: Swift's and Kotlin's JSON read every number as a
/// double, and this is the last whole number whose double no other whole number is read as (2^53 + 1 is read as
/// 2^53), so a larger one could reach the plug-in from those runners as its neighbour.
const LARGEST_REFERENCE: u64 = (1 << 53) - 1;

/// `value` as a reference: a whole number from 0 to [`LARGEST_REFERENCE`], however the answer spells it (`7`,
/// `7.0`, `-0`, `1e3`), or nothing for any other value. A number spelt with a fraction or an exponent is read as
/// the nearest double, as Swift and Kotlin read every number, so past 2^52, where every double is whole, such a
/// spelling is the whole number nearest it on every runner alike; `serde_json`'s `float_roundtrip` makes that
/// nearest double the correctly rounded one, which is what the other two read.
fn reference(value: &Value) -> Option<u64> {
    if let Some(whole) = value.as_u64() {
        return (whole <= LARGEST_REFERENCE).then_some(whole);
    }
    let real = value.as_f64().filter(|_| value.is_f64())?;
    // `-0` is read as a negative zero, which is the reference 0, and its cast is 0.
    (real.fract() == 0.0 && (0.0..=LARGEST_REFERENCE as f64).contains(&real)).then_some(real as u64)
}

/// A call that runs long: its answer, with the listener of the call told to stop once `progress` says so,
/// and the call's export held where that is until the stop reaches it ([`crate::hold`]), so the stop
/// never meets an export that has already finished, and the runner's failure when it was not the
/// plug-in's stop that released the export. The files the call may write are listed to nobody: the core's
/// journal that reads them is not part of the app a step builds, so a stopped export's files are removed
/// by the exporter itself, which the hold guarantees has frames left to stop.
fn with_progress(app: &mut EffectCraftApp, method: &str, params: Value, progress: &Progress, hold: &Hold) -> Result<Value, Unanswered> {
    let mut listen = |done: u64, total: u64, _left: Option<f64>| !progress.cancels(done, total);
    let answer = hold.around(progress, || app.request_with_progress(method, params, &mut listen, &mut |_| Ok(()))).map_err(Unanswered::Runner)?;
    Ok(answer?)
}

/// A PNG holding straight RGBA pixels exactly as they are, which is how a file can be compared with the
/// command line's PNG without either side being converted.
fn encode_png(width: u32, height: u32, pixels: &[u8]) -> Result<Vec<u8>, CraftError> {
    let mut bytes = Vec::new();
    image::write_buffer_with_format(&mut std::io::Cursor::new(&mut bytes), pixels, width, height, image::ExtendedColorType::Rgba8, image::ImageFormat::Png)
        .map_err(|error| CraftError::internal(format!("cannot encode the frame: {error}")))?;
    Ok(bytes)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::corpus_of;
    use tempfile::TempDir;

    /// The plan of `calls`, written as a corpus's step writes them.
    fn plan(host: &str, calls: &str) -> String {
        let text = format!("[[scenario]]\nid = \"X\"\ntitle = \"x\"\nsides = \"plugin\"\n[[scenario.step]]\n{host}{calls}");
        let corpus = corpus_of(&text).expect("parses");
        let step = corpus.scenarios.first().and_then(|scenario| scenario.steps.first()).expect("a step");
        let failures = crate::check::failures().expect("the rows read").to_vec();
        serde_json::to_string(&Plan { host: step.host.clone(), calls: step.calls.clone(), under_way: step.under_way, reads: None, failures })
            .expect("serialises")
    }

    /// A container with the plan's step run in it: what it printed.
    fn printed(host: &str, calls: &str, stdin: &str) -> (TempDir, Result<String, String>) {
        let scratch = tempfile::tempdir().expect("scratch");
        let config = scratch.path().join(".config");
        let answer = run(&plan(host, calls), stdin, scratch.path(), config);
        (scratch, answer)
    }

    const INFO: &str = "[[scenario.step.call]]\nkind = \"request\"\nmethod = \"info\"\n";

    #[test]
    fn the_last_calls_answer_is_what_the_step_prints() {
        let both = format!("{INFO}[[scenario.step.call]]\nkind = \"request\"\nmethod = \"commands\"\nparams = {{ filter = \"comp.new\" }}\n");
        let (_scratch, answer) = printed("", &both, "");
        let documents = crate::documents::stream(&answer.expect("runs")).expect("JSON");
        assert!(matches!(documents.as_slice(), [Value::Array(commands)] if commands.len() == 1), "{documents:?}");
    }

    #[test]
    fn a_call_that_fails_prints_its_error_and_kind_and_ends_the_step() {
        let calls = "[[scenario.step.call]]\nkind = \"request\"\nmethod = \"nothing\"\n".to_string() + INFO;
        let (_scratch, answer) = printed("", &calls, "");
        let document: Value = serde_json::from_str(&answer.expect("a failure is an answer")).expect("JSON");
        assert_eq!(document["kind"], "Unsupported");
        assert!(document["error"].as_str().is_some_and(|words| words.contains("nothing")), "{document}");
    }

    /// A step that leaves tasks under way fails at once by what a call of it that failed answered, refused or inside
    /// the call's answer: no task is waited for that the calls after it would have started.
    #[test]
    fn a_step_that_leaves_tasks_under_way_fails_by_what_a_failing_call_of_it_answered() {
        let refused = "[[scenario.step.call]]\nkind = \"request\"\nmethod = \"nothing\"\n";
        let line = r#"{"jsonrpc":"2.0","id":1,"method":"tools/call","params":{"name":"execute_command","arguments":{"command":"no.such"}}}"#;
        for (calls, stdin) in [(refused, ""), ("[[scenario.step.call]]\nkind = \"mcp\"\n", line)] {
            let (_scratch, answered) = printed("", calls, stdin);
            let (_scratch, failed) = printed("under_way = 1\n", calls, stdin);
            let words = "the step says 1 for the background tasks it leaves under way, so none of its calls may fail, and one answered";
            assert_eq!(failed, Err(format!("{words} {}", answered.expect("a failure is an answer"))));
        }
    }

    #[test]
    fn a_file_parameter_is_the_text_of_the_file_and_a_frame_is_written_where_it_says() {
        let scratch = tempfile::tempdir().expect("scratch");
        std::fs::write(scratch.path().join("repro.jsonl"), "{\"start\": \"new\"}\n").expect("written");
        let calls = "[[scenario.step.call]]\nkind = \"request\"\nmethod = \"replay\"\nfiles = { script = \"repro.jsonl\" }\n";
        let answer = run(&plan("", calls), "", scratch.path(), scratch.path().join(".config")).expect("runs");
        assert_eq!(serde_json::from_str::<Value>(&answer).expect("JSON")["ok"], true, "{answer}");
        let out = scratch.path().join("frame.png");
        let frame = "[[scenario.step.call]]\nkind = \"request\"\nmethod = \"run\"\nparams = { steps = [{ command = \"comp.new\", params = { width = 8, height = 6 } }] }\n[[scenario.step.call]]\nkind = \"frame\"\nformat = \"rgba8\"\nout = \"frame.png\"\n";
        let answer = run(&plan("", frame), "", scratch.path(), scratch.path().join(".config")).expect("runs");
        assert_eq!(serde_json::from_str::<Value>(&answer).expect("JSON"), serde_json::json!({"width": 8, "height": 6}));
        assert_eq!(image::open(&out).expect("a PNG").to_rgba8().dimensions(), (8, 6));
    }

    /// A `run` of two `comp.new` steps answers each step's `{comp}` and leaves the second composition the active
    /// one: a `previewRequest` given the first step's composition describes the first, where one that took nothing
    /// would describe the active one, and is sent it as the integer the engine reads a reference as. A value the
    /// answer does not hold, or one that is no reference, fails the step as the runner's failure, never as the
    /// plug-in's.
    #[test]
    fn a_parameter_taken_from_an_answer_is_the_reference_the_request_before_answered_there() {
        let made = "[[scenario.step.call]]\nkind = \"request\"\nmethod = \"run\"\nparams = { steps = [{ command = \"comp.new\", params = { name = \"First\", width = 8, height = 6 } }, { command = \"comp.new\", params = { name = \"Second\", width = 16, height = 12 } }] }\n";
        let fit = |pointer: &str| {
            format!(
                "[[scenario.step.call]]\nkind = \"request\"\nmethod = \"previewRequest\"\nparams = {{ width = 64, height = 64 }}\nfrom_answer = {{ comp = \"{pointer}\" }}\n"
            )
        };
        let (_scratch, answer) = printed("", &format!("{made}{}", fit("/0/result/comp")), "");
        let fitted: Value = serde_json::from_str(&answer.expect("runs")).expect("JSON");
        assert_eq!(
            (&fitted["contentWidth"], &fitted["contentHeight"], &fitted["request"]["comp"]),
            (&Value::from(8), &Value::from(6), &Value::from(1)),
            "{fitted}"
        );
        let (_scratch, missing) = printed("", &format!("{made}{}", fit("/nope")), "");
        assert_eq!(missing, Err("the answer before the call holds nothing at \"/nope\"".to_string()));
        let (_scratch, table) = printed("", &format!("{made}{}", fit("/0/result")), "");
        assert_eq!(
            table,
            Err("the answer before the call holds no reference at \"/0/result\": a reference is a whole number from 0 to 9007199254740991".to_string())
        );
        let listed = "[[scenario.step.call]]\nkind = \"request\"\nmethod = \"exec\"\nparams = [1]\nfrom_answer = { params = \"/0/result/comp\" }\n";
        let (_scratch, refused) = printed("", &format!("{made}{listed}"), "");
        assert_eq!(refused, Err("`exec`: parameters that take from an answer must be a table".to_string()));
    }

    /// Every case of `conformance/effects/from-answer.toml` comes out as it says, word for word, through the
    /// refusal this runner's corpus reader makes and then its carry: the table the Swift and Kotlin runners' tests
    /// hold theirs to as well. The answer goes in as the text the request before the call printed: the case's
    /// `printed` text as it stands, or its `answer` as `serde_json` prints it; none when no request came before it.
    #[test]
    fn every_case_of_what_a_call_takes_from_the_answer_before_it_comes_out_as_the_table_says() {
        #[derive(Deserialize)]
        #[serde(deny_unknown_fields)]
        struct Cases {
            case: Vec<Case>,
        }
        #[derive(Deserialize)]
        #[serde(deny_unknown_fields)]
        struct Case {
            name: String,
            call: Call,
            answer: Option<Value>,
            printed: Option<String>,
            before: Option<String>,
            sent: Option<Value>,
            fails: Option<String>,
        }
        let file = crate::default_corpus().with_file_name("from-answer.toml");
        let cases: Cases = toml::from_str(&std::fs::read_to_string(&file).expect("the table reads")).expect("the table parses");
        assert!(!cases.case.is_empty(), "{} holds no case", file.display());
        let wrong: Vec<String> = cases
            .case
            .iter()
            .filter_map(|case| {
                let Call::Request { method, params, from_answer, .. } = &case.call else { return Some(format!("{}: the call is no request", case.name)) };
                let outcome = match (&case.sent, &case.fails) {
                    (Some(sent), None) => Ok(sent.clone()),
                    (None, Some(fails)) => Err(fails.clone()),
                    _ => return Some(format!("{}: the case names neither or both of `sent` and `fails`", case.name)),
                };
                if case.before.as_deref().is_some_and(|kind| kind != "frame" && kind != "mcp") {
                    return Some(format!("{}: the call before it is a frame or an mcp line, or a request when `before` is not given", case.name));
                }
                // The answer as the plug-in printed it, read as the runner reads every answer. `serde_json` keeps an
                // integer apart from a float, so a reference sent as `7.0` differs from the table's `7`.
                let before = match (&case.answer, &case.printed) {
                    (Some(_), Some(_)) => return Some(format!("{}: the case names both `answer` and `printed`", case.name)),
                    (answer, printed) => printed.clone().or_else(|| answer.as_ref().map(Value::to_string)),
                };
                // The corpus is refused before any call is made, so what its reader refuses is the case's outcome.
                let after_request = before.is_some() && case.before.is_none();
                let before = before.unwrap_or_default();
                let made = crate::corpus::refusal(&case.call, after_request).map_or_else(|| taking(method, params.clone(), from_answer, &before), Err);
                (made != outcome).then(|| format!("{}: {made:?}, where the table says {outcome:?}", case.name))
            })
            .collect();
        assert!(wrong.is_empty(), "{}", wrong.join("\n"));
    }

    #[test]
    fn mcp_answers_each_line_it_is_given_and_no_reply_for_a_notification() {
        let calls = "[[scenario.step.call]]\nkind = \"mcp\"\n";
        let lines = "{\"jsonrpc\":\"2.0\",\"id\":1,\"method\":\"ping\"}\n{\"jsonrpc\":\"2.0\",\"method\":\"notifications/initialized\"}\n";
        let (_scratch, answer) = printed("", calls, lines);
        let documents = crate::documents::stream(&answer.expect("runs")).expect("JSON");
        assert_eq!(documents.len(), 1, "{documents:?}");
        assert_eq!(documents.first().map(|reply| reply["id"].clone()), Some(serde_json::json!(1)));
    }

    #[test]
    fn a_plug_in_folder_the_host_names_turns_plug_ins_on_and_none_leaves_them_off() {
        let load = "[[scenario.step.call]]\nkind = \"request\"\nmethod = \"exec\"\nparams = { command = \"effect.plugins.list\" }\n";
        let scratch = tempfile::tempdir().expect("scratch");
        std::fs::create_dir(scratch.path().join("plug-ins")).expect("made");
        let on = run(&plan("[scenario.step.host]\nplugins = \"plug-ins\"\n", load), "", scratch.path(), scratch.path().join(".config")).expect("runs");
        assert_eq!(serde_json::from_str::<Value>(&on).expect("JSON")["wasm"], true, "{on}");
        let off = run(&plan("", load), "", scratch.path(), scratch.path().join(".config")).expect("runs");
        assert_eq!(serde_json::from_str::<Value>(&off).expect("JSON")["wasm"], false, "{off}");
    }

    /// The app's working folders sit inside the scenario's container, each in a folder of its own so a
    /// scenario's files and the app's never meet, and the plug-in folder is the one the host names inside it.
    #[test]
    fn the_apps_working_folders_sit_inside_the_container_each_apart() {
        let container = Path::new("/scenario");
        let config = PathBuf::from("/settings");
        let named = Host { plugins: Some("plug-ins".to_string()), gpu: false };
        let app = folders(container, config.clone(), &named);
        assert_eq!((app.container.as_path(), app.config.as_path()), (container, config.as_path()));
        assert_eq!(app.plugins, Some(container.join("plug-ins")));
        let inside: Vec<&Path> = app.working().into_iter().map(|(_, folder)| folder).filter(|folder| *folder != config.as_path()).collect();
        assert_eq!(inside.len(), app.working().len() - 1, "every working folder but the configuration one is the host's own: {inside:?}");
        assert!(inside.iter().all(|folder| folder.starts_with(container) && *folder != container), "{inside:?}");
        assert_eq!(inside.iter().collect::<std::collections::BTreeSet<_>>().len(), inside.len(), "each apart: {inside:?}");
        assert_eq!(folders(container, config, &Host::default()).plugins, None);
    }

    /// The step that asks for the GPU renders on it: the app names the device where it says it renders, which
    /// a machine without a GPU cannot do, and the conformance stage needs one for T8 in any case.
    #[test]
    #[cfg_attr(target_os = "linux", ignore = "a hosted Linux runner has no GPU adapter, which this test asks for")]
    fn a_step_that_asks_for_the_gpu_has_it() {
        let (_scratch, answer) = printed("[scenario.step.host]\ngpu = true\n", INFO, "");
        let info: Value = serde_json::from_str(&answer.expect("the machine has a GPU")).expect("JSON");
        assert!(info["gpu"].as_str().is_some_and(|gpu| !gpu.starts_with("headless")), "{info}");
        let (_scratch, cpu) = printed("", INFO, "");
        let cpu: Value = serde_json::from_str(&cpu.expect("runs")).expect("JSON");
        assert!(cpu["gpu"].as_str().is_some_and(|gpu| gpu.starts_with("headless")), "{cpu}");
    }

    /// The calls of a step that makes a composition of `seconds` seconds, 8 by 6 at 10 frames a second, and
    /// exports it to `out` as a PNG sequence, with `progress` as the export's own line of the step.
    fn export_calls(out: &Path, seconds: u32, progress: &str) -> String {
        format!(
            "[[scenario.step.call]]\nkind = \"request\"\nmethod = \"run\"\nparams = {{ steps = [{{ command = \"comp.new\", params = {{ width = 8, height = 6, duration = {seconds}, frameRate = 10 }} }}] }}\n[[scenario.step.call]]\nkind = \"request\"\nmethod = \"export\"\nparams = {{ output = \"{}\", format = \"png\" }}\n{progress}",
            out.display()
        )
    }

    /// `export` runs through the call with progress, which a plain request refuses, and writes what it was
    /// asked for.
    #[test]
    fn a_call_with_progress_runs_export_and_a_plain_request_of_it_is_refused() {
        let scratch = tempfile::tempdir().expect("scratch");
        let out = scratch.path().join("x.png");
        let config = scratch.path().join(".config");
        let plain = run(&plan("", &export_calls(&out, 1, "")), "", scratch.path(), config.clone()).expect("runs");
        let refused: Value = serde_json::from_str(&plain).expect("JSON");
        assert_eq!(refused["kind"], "Unsupported", "{plain}");
        assert!(!out.exists());
        let answer = run(&plan("", &export_calls(&out, 1, "progress = {}\n")), "", scratch.path(), config).expect("runs");
        let rendered: Value = serde_json::from_str(&answer).expect("JSON");
        assert_eq!(rendered["rendered"].as_array().map(Vec::len), Some(1), "{answer}");
        assert!(scratch.path().join("x_00000.png").is_file(), "the export wrote its first frame");
    }

    /// An export this small ends in a few milliseconds, long before the listener's first beat, so it is
    /// stopped only because the call holds it where the listener stops it: a hold that is not set around the
    /// call lets it finish, whatever the machine's speed, and it leaves its frames.
    #[test]
    fn a_call_that_stops_at_a_fraction_stops_an_export_that_would_have_ended_first_and_leaves_no_frame() {
        let scratch = tempfile::tempdir().expect("scratch");
        let out = scratch.path().join("x.png");
        let answer =
            run(&plan("", &export_calls(&out, 2, "progress = { cancel_at = 0.5 }\n")), "", scratch.path(), scratch.path().join(".config")).expect("runs");
        assert_eq!(serde_json::from_str::<Value>(&answer).expect("JSON")["kind"], "Cancelled", "{answer}");
        let left: Vec<String> =
            std::fs::read_dir(scratch.path()).expect("read").flatten().map(|entry| entry.file_name().to_string_lossy().into_owned()).collect();
        assert!(left.iter().all(|name| !name.starts_with("x_")), "the stopped export left its frames: {left:?}");
    }

    /// A fill reports progress but renders through no exporter, so nothing holds it where its listener stops
    /// it, and left alone it ends in a few milliseconds, before the listener's first beat: a step that stops
    /// one at a fraction fails, whatever the fill answered, rather than answer by the machine's speed.
    #[test]
    fn a_call_stopped_at_a_fraction_that_no_export_holds_fails_its_step() {
        let scratch = tempfile::tempdir().expect("scratch");
        let fill = |folder: &str, progress: &str| {
            let calls = format!(
                "[[scenario.step.call]]\nkind = \"request\"\nmethod = \"run\"\nparams = {{ steps = [{{ command = \"comp.new\", params = {{ width = 8, height = 6, duration = 1, frameRate = 10 }} }}, {{ command = \"layer.newSolid\", params = {{ comp = 1 }} }}, {{ command = \"layer.addMask\", params = {{ rect = [2.0, 2.0, 3.0, 2.0], mode = \"subtract\" }} }}] }}\n[[scenario.step.call]]\nkind = \"request\"\nmethod = \"contentFill.generate\"\nparams = {{ layer = 1, outputDir = \"{}\" }}\nprogress = {progress}\n",
                scratch.path().join(folder).display()
            );
            run(&plan("", &calls), "", scratch.path(), scratch.path().join(".config"))
        };
        let alone = fill("alone", "{}").expect("a fill left alone answers");
        assert!(alone.contains("fill_00009.png"), "the fill rendered its frames: {alone}");
        let stopped = fill("stopped", "{ cancel_at = 0.5 }");
        assert_eq!(stopped, Err("the call answered without its export being held at 0.5 of its frames until the plug-in's stop reached it".to_string()));
    }
}
