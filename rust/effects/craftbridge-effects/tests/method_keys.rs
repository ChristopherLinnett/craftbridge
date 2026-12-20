//! The keys each method of the table takes, as the API surface describes them: read back from the
//! refusal of a key the method does not take, which recites the list its parser refuses by, so the
//! description and the parser cannot differ.

mod scratch;

use craftbridge_core::{CraftApp, CraftError};
use craftbridge_effects::{Described, EffectCraftApp, Kind, Takes};
use scratch::Scratch;
use serde_json::{Value, json};

/// A key no method takes.
const UNKNOWN: &str = "noSuchKey";

/// Call `method` the way its row says to call it, which reaches the progress door for a method that
/// reports progress.
fn call(app: &mut EffectCraftApp, method: &Described, params: Value) -> Result<Value, CraftError> {
    if method.progress { app.request_with_progress(method.name, params, &mut |_, _, _| true, &mut |_| Ok(())) } else { app.request(method.name, params) }
}

/// The words of the refusal a call must give. A call that answered otherwise comes back in words, so the
/// `#[test]` function, where the lint rules let stopping the run stands, shows what it got instead.
fn refusal(app: &mut EffectCraftApp, method: &Described, params: Value) -> Result<String, String> {
    match call(app, method, params) {
        Err(CraftError::InvalidParams { message }) => Ok(message),
        other => Err(format!("`{}` must refuse the call as invalid parameters, got {other:?}", method.name)),
    }
}

/// The names a refusal recites after "it takes": none, or each between backquotes; nothing at all when
/// the words hold no such list, which the `#[test]` function that asked shows.
fn recited(message: &str) -> Option<Vec<String>> {
    let (_, takes) = message.split_once("; it takes ")?;
    if takes == "none" {
        return Some(Vec::new());
    }
    Some(takes.trim_matches('`').split("`, `").map(str::to_string).collect())
}

fn own(method: &Described) -> Option<&'static [craftbridge_effects::Param]> {
    match method.takes {
        Takes::Own(params) => Some(params),
        Takes::Command(_) => None,
    }
}

#[test]
fn the_table_lists_every_method_once_and_the_three_that_report_progress() {
    let methods = craftbridge_effects::methods();
    let mut names: Vec<&str> = methods.iter().map(|method| method.name).collect();
    let progress: Vec<&str> = methods.iter().filter(|method| method.progress).map(|method| method.name).collect();
    assert_eq!(progress, ["export", "template.render", "contentFill.generate"]);
    assert_eq!(methods.len(), 19);
    names.sort_unstable();
    names.dedup();
    assert_eq!(names.len(), methods.len(), "no method twice");
}

#[test]
fn each_methods_keys_are_the_list_its_refusal_recites() {
    let scratch = Scratch::new().unwrap();
    let mut app = scratch.app().unwrap();
    for method in craftbridge_effects::methods() {
        let Some(params) = own(&method) else { continue };
        let message = refusal(&mut app, &method, json!({ UNKNOWN: 1 })).unwrap_or_else(|why| panic!("{why}"));
        assert!(message.starts_with(&format!("`{}`: unknown parameter(s) `{UNKNOWN}`", method.name)), "{message}");
        let described: Vec<&str> = params.iter().map(|param| param.name).collect();
        let recited = recited(&message).unwrap_or_else(|| panic!("the refusal recites no list: {message}"));
        assert_eq!(recited, described, "`{}`", method.name);
    }
}

/// A method that hands its call to an engine command takes that command's keys, which the engine's
/// own refusal of a key it does not take recites.
#[test]
fn a_method_that_hands_its_call_to_a_command_takes_the_commands_keys() {
    let scratch = Scratch::new().unwrap();
    let mut app = scratch.app().unwrap();
    for method in craftbridge_effects::methods() {
        let Takes::Command(id) = method.takes else { continue };
        let spec = effectcraft_engine::find_command(id).expect("the command is in the registry");
        let accepted = effectcraft_engine::commands::accepted_params(spec.params).expect("the command lists its keys");
        let message = refusal(&mut app, &method, json!({ UNKNOWN: 1 })).unwrap_or_else(|why| panic!("{why}"));
        for key in accepted {
            assert!(message.contains(&format!("accepted: {key}")) || message.contains(&format!(", {key}")), "the refusal of `{id}` names `{key}`: {message}");
        }
    }
}

/// A key the description says is required is one a call cannot leave out, and a key it types as a
/// string, a bool, a number or a reference is refused by name when given an array.
#[test]
fn each_required_key_is_needed_and_each_typed_key_is_refused_by_name_for_a_wrong_value() {
    let scratch = Scratch::new().unwrap();
    let mut app = scratch.app().unwrap();
    for method in craftbridge_effects::methods() {
        let Some(params) = own(&method) else { continue };
        if params.iter().any(|param| param.required) {
            let left_out = call(&mut app, &method, json!({}));
            assert!(left_out.is_err(), "`{}` answered a call that leaves out a required key: {left_out:?}", method.name);
        }
        // Every required key is given a value of its kind, so the refusal under test is the wrong key's.
        let given: serde_json::Map<String, Value> =
            params.iter().filter(|param| param.required).map(|param| (param.name.to_string(), placeholder(param.kind))).collect();
        for param in params.iter().filter(|param| !matches!(param.kind, Kind::Json)) {
            let mut probe = given.clone();
            probe.insert(param.name.to_string(), json!([1]));
            // A comp or a layer reaches the engine as it was given, where it is refused in the engine's
            // own words, so the plugin's own refusal by name is for the other kinds.
            if matches!(param.kind, Kind::Ref) {
                assert!(call(&mut app, &method, Value::Object(probe)).is_err(), "`{}` `{}` answered an array", method.name, param.name);
                continue;
            }
            let message = refusal(&mut app, &method, Value::Object(probe)).unwrap_or_else(|why| panic!("{why}"));
            assert!(message.contains(&format!("`{}`", param.name)) && !message.contains("unknown parameter"), "`{}` `{}`: {message}", method.name, param.name);
        }
    }
}

/// A value of `kind` that its parser reads without a refusal.
fn placeholder(kind: Kind) -> Value {
    match kind {
        Kind::Bool => json!(true),
        Kind::Number | Kind::Ref => json!(1),
        Kind::Str => json!("x"),
        Kind::Json => json!({}),
    }
}

/// The names a refusal of an unknown method gives for the methods the call answers; nothing at all when
/// the words name none, which the `#[test]` function that asked shows.
fn answered_by(refusal: &str) -> Option<Vec<String>> {
    let (_, answered) = refusal.split_once(", which answers ")?;
    Some(answered.replace(" and ", ", ").split(", ").map(|name| name.trim_matches('`').to_string()).collect())
}

/// The methods the description lists are the methods each call answers: the tables' own refusal of a
/// name they lack recites them, so a row left out of the description, or added to it, shows here.
#[test]
fn the_methods_described_are_the_ones_each_call_answers() {
    let scratch = Scratch::new().unwrap();
    let mut app = scratch.app().unwrap();
    let words = |error: CraftError| match error {
        CraftError::Unsupported { message } => message,
        other => panic!("an unknown method is `Unsupported`, got {other:?}"),
    };
    let plain = words(app.request("noSuchMethod", json!({})).unwrap_err());
    let reporting = words(app.request_with_progress("noSuchMethod", json!({}), &mut |_, _, _| true, &mut |_| Ok(())).unwrap_err());
    let described = craftbridge_effects::methods();
    let names = |progress: bool| described.iter().filter(|method| method.progress == progress).map(|method| method.name.to_string()).collect::<Vec<_>>();
    let answered = |reply: &str| answered_by(reply).unwrap_or_else(|| panic!("the refusal names what the call answers: {reply}"));
    assert_eq!(answered(&plain), names(false));
    assert_eq!(answered(&reporting), names(true));
}
