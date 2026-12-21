//! The keys each method of the table takes, as the API surface describes them, held to what the methods
//! do: the list read back from the refusal of a key a method does not take, the flags of the required
//! keys read from the command or tool the method hands its call to, and every key of a valid call left
//! out in turn and given a value of another kind, so a description that parts from its parser fails. A
//! method no valid call reaches is left out of a well-shaped call one required key at a time instead.

mod fixtures;
mod scratch;

use craftbridge_core::{CraftApp, CraftError};
use craftbridge_effects::{Contract, Described, EffectCraftApp, Kind, Param, Takes};
use effectcraft_automation::tools;
use effectcraft_engine::commands::params_schema;
use fixtures::Made;
use scratch::Scratch;
use serde_json::{Map, Value, json};
use std::collections::BTreeSet;

/// A key no method takes.
const UNKNOWN: &str = "noSuchKey";

/// A key whose omission a method refuses though it is not required of every call: a call must give
/// `output` or ask to render the project's own `queue`.
const CONDITIONAL: [(&str, &str); 1] = [("export", "output")];

/// Call `method` the way its row says to call it, which reaches the progress door for a method that
/// reports progress.
fn call(app: &mut EffectCraftApp, method: &Described, params: Value) -> Result<Value, CraftError> {
    if method.progress { app.request_with_progress(method.name, params, &mut |_, _, _| true, &mut |_| Ok(())) } else { app.request(method.name, params) }
}

/// The words of the refusal a call must give. A call that answered otherwise comes back in words, so the
/// `#[test]` function, where the lint rules let stopping the run stand, shows what it got instead.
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

/// The keys the method's description lists itself, which its parser refuses every other key by.
fn own(method: &Described) -> Option<&'static [Param]> {
    match method.takes {
        Takes::Own(params) => Some(params),
        Takes::Command(..) => None,
    }
}

/// Every key the method's description lists, the plugin's own and the command's.
fn declared(method: &Described) -> Vec<Param> {
    match method.takes {
        Takes::Own(params) | Takes::Command(_, params) => params.to_vec(),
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
        let message = refusal(&mut app, &method, json!({ UNKNOWN: 1 })).unwrap();
        assert!(message.starts_with(&format!("`{}`: unknown parameter(s) `{UNKNOWN}`", method.name)), "{message}");
        let described: Vec<&str> = params.iter().map(|param| param.name).collect();
        assert_eq!(recited(&message).unwrap_or_else(|| panic!("{message}")), described, "`{}`", method.name);
    }
}

/// A method that hands its call to an engine command takes that command's keys, which the engine's own
/// refusal of a key it does not take recites, after the keys the plugin reads itself.
#[test]
fn a_method_that_hands_its_call_to_a_command_takes_the_commands_keys() {
    let scratch = Scratch::new().unwrap();
    let mut app = scratch.app().unwrap();
    for method in craftbridge_effects::methods() {
        let Takes::Command(id, before) = method.takes else { continue };
        let spec = effectcraft_engine::find_command(id).expect("the command is in the registry");
        let accepted = effectcraft_engine::commands::accepted_params(spec.params).expect("the command lists its keys");
        let message = refusal(&mut app, &method, json!({ UNKNOWN: 1 })).unwrap();
        for key in accepted {
            assert!(message.contains(&format!("accepted: {key}")) || message.contains(&format!(", {key}")), "the refusal of `{id}` names `{key}`: {message}");
        }
        assert_eq!(before.iter().map(|param| param.name).collect::<Vec<_>>(), ["comp"], "the plugin reads the composition the layer is looked for in");
    }
}

/// The names a method's keys must give, as the command or the tool it hands its call to says, read from the
/// parameter schema of the command or the input schema of the tool.
fn required_by_contract(contract: Contract) -> Result<Option<BTreeSet<String>>, String> {
    let schema = match contract {
        Contract::Command(id) => params_schema(effectcraft_engine::find_command(id).ok_or_else(|| format!("no command `{id}`"))?),
        Contract::Tool(name) => tools::find(name).ok_or_else(|| format!("no tool `{name}`"))?.input_schema(),
        Contract::Plugin => return Ok(None),
    };
    Ok(Some(schema.get("required").and_then(Value::as_array).into_iter().flatten().filter_map(Value::as_str).map(str::to_string).collect()))
}

/// A method that hands its call to a command or a tool requires exactly what that command's parameter schema
/// or that tool's input schema requires, so no generated signature can leave out a key the call needs or
/// ask for one it does not.
#[test]
fn a_methods_required_keys_are_the_ones_its_command_or_tool_requires() {
    let mut read = 0;
    for method in craftbridge_effects::methods() {
        let Some(wanted) = required_by_contract(method.contract).unwrap() else { continue };
        let given: BTreeSet<String> = declared(&method).iter().filter(|param| param.required).map(|param| param.name.to_string()).collect();
        // `commands` names the tool's `enabled_only` as `enabledOnly`, and requires nothing either way.
        assert_eq!(given, wanted, "`{}` and {:?}", method.name, method.contract);
        read += 1;
    }
    assert!(read >= 8, "the contracts of the file methods, `new`, the three property methods and `contentFill.generate`: {read}");
}

/// The full set of parameters of a method the fixtures give no runnable call for: it need only reach the
/// method's parser, since no session would answer it. A method joining `NO_CALL` names its set here.
fn call_shape(method: &str, scratch: &Scratch) -> Option<Value> {
    Some(match method {
        "template.setMedia" => json!({"comp": 1, "layer": 1, "control": "Photo", "path": fixtures::file(scratch, "photo.png")}),
        _ => return None,
    })
}

/// The required flags of a method no valid call shows — its call needs the session its own test builds —
/// are held the way the plugin's own requirements are held everywhere else: a well-shaped call left
/// without each key in turn is refused exactly when the key is declared required.
#[test]
fn the_required_flags_of_a_method_without_a_valid_call_are_refused_one_by_one() {
    let scratch = Scratch::new().unwrap();
    for name in fixtures::NO_CALL {
        let method = craftbridge_effects::methods().into_iter().find(|method| method.name == name).expect("a method without a valid call is in the table");
        let shape = call_shape(name, &scratch)
            .unwrap_or_else(|| panic!("`{name}` gives the parameters its parser reads in `call_shape`, so its required keys can be refused one by one"));
        for param in declared(&method) {
            let left_out = on_fresh_session(&scratch, &method, without(&shape, param.name)).unwrap();
            assert_eq!(left_out.is_err(), param.required, "`{}` without `{}` (required: {}): {left_out:?}", method.name, param.name, param.required);
            // A value of another kind is refused by the key's name, a composition or a layer that is neither
            // an id nor text included: the engine would read it as none and work on the active one.
            for wrong in wrong_for(param.kind) {
                let refused = on_fresh_session(&scratch, &method, with(&shape, param.name, wrong.clone())).unwrap();
                match refused {
                    Err(CraftError::InvalidParams { message }) => {
                        assert!(message.contains(&format!("`{}` must be", param.name)), "`{}` `{}` given {wrong}: {message}", method.name, param.name)
                    }
                    other => panic!("`{}` `{}` given {wrong} must be refused as a value of another kind, got {other:?}", method.name, param.name),
                }
            }
        }
    }
}

/// What a value of `kind` is.
fn is_of(kind: Kind, value: &Value) -> bool {
    match kind {
        Kind::Bool => value.is_boolean(),
        Kind::Number => value.is_number(),
        Kind::Str => value.is_string(),
        Kind::Ref => value.is_number() || value.is_string(),
        Kind::Json => true,
    }
}

/// Values no key of `kind` takes, each of a kind its parser tells from the key's own.
fn wrong_for(kind: Kind) -> Vec<Value> {
    match kind {
        Kind::Bool => vec![json!(5), json!("x")],
        Kind::Number => vec![json!("x"), json!(true)],
        Kind::Str => vec![json!(5), json!(true)],
        Kind::Ref => vec![json!(true)],
        Kind::Json => Vec::new(),
    }
}

/// `params` with the key `name` left out.
fn without(params: &Value, name: &str) -> Value {
    let mut left: Map<String, Value> = params.as_object().cloned().unwrap_or_default();
    left.remove(name);
    Value::Object(left)
}

/// `params` with the key `name` given `value`.
fn with(params: &Value, name: &str, value: Value) -> Value {
    let mut given: Map<String, Value> = params.as_object().cloned().unwrap_or_default();
    given.insert(name.to_string(), value);
    Value::Object(given)
}

/// One call of `method` on a session of its own, which holds the document and the file it saves to.
fn on_fresh_session(scratch: &Scratch, method: &Described, params: Value) -> Result<Result<Value, CraftError>, String> {
    let mut app = fixtures::saved_document(scratch)?;
    Ok(call(&mut app, method, params))
}

/// Each method is held to a call that is valid by what the method does, not by what its description says:
/// the call is answered; every key it gives is of the kind the description names; a key left out is refused
/// exactly when the description says it is required; and a value of another kind in any key is refused.
/// `Kind::Json` has no other kind to refuse, so its requiredness is all that holds it.
#[test]
fn each_methods_flags_and_kinds_are_the_ones_a_valid_call_shows() {
    let scratch = Scratch::new().unwrap();
    let made: Made = fixtures::made(&scratch).unwrap();
    let mut without_call = Vec::new();
    for method in craftbridge_effects::methods() {
        let Some(valid) = fixtures::valid_call(method.name, &scratch, &made).unwrap() else {
            without_call.push(method.name);
            continue;
        };
        let answered = on_fresh_session(&scratch, &method, valid.clone()).unwrap();
        assert!(answered.is_ok(), "the valid call of `{}` is refused: {answered:?}", method.name);
        let given = valid.as_object().expect("a call is an object");
        for param in declared(&method) {
            if param.required {
                assert!(given.contains_key(param.name), "the valid call of `{}` gives its required `{}`", method.name, param.name);
            }
            let Some(value) = given.get(param.name) else { continue };
            assert!(is_of(param.kind, value), "`{}` `{}` is described as {} and the valid call gives {value}", method.name, param.name, param.kind.name());
            let left_out = on_fresh_session(&scratch, &method, without(&valid, param.name)).unwrap();
            let needed = param.required || CONDITIONAL.contains(&(method.name, param.name));
            assert_eq!(left_out.is_err(), needed, "`{}` without `{}` (required: {}): {left_out:?}", method.name, param.name, param.required);
            for wrong in wrong_for(param.kind) {
                let refused = on_fresh_session(&scratch, &method, with(&valid, param.name, wrong.clone())).unwrap();
                match (&refused, param.kind) {
                    (Err(_), Kind::Ref) => {}
                    (Err(CraftError::InvalidParams { message }), _) => {
                        assert!(message.contains(&format!("`{}` must be", param.name)), "`{}` `{}` given {wrong}: {message}", method.name, param.name)
                    }
                    other => panic!("`{}` `{}` given {wrong} must be refused as a value of another kind, got {other:?}", method.name, param.name),
                }
            }
        }
    }
    assert_eq!(without_call, fixtures::NO_CALL, "a method of the table has a valid call or is named in the fixtures with its reason");
}

/// The methods the table answers are the ones the description lists: each call's refusal of a name it
/// lacks recites the names it answers.
fn answered_by(refusal: &str) -> Option<Vec<String>> {
    let (_, answered) = refusal.split_once(", which answers ")?;
    Some(answered.replace(" and ", ", ").split(", ").map(|name| name.trim_matches('`').to_string()).collect())
}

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
    assert_eq!(answered_by(&plain), Some(names(false)));
    assert_eq!(answered_by(&reporting), Some(names(true)));
}
