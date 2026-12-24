//! The keys each method of the table and each door beside it takes, as the API surface describes them, held
//! to what they do: the list read back from the refusal of a key a method does not take, the flags of the required
//! keys read from the command or tool the method hands its call to, and every key of a valid call left
//! out in turn and given a value of another kind, so a description that parts from its parser fails. A
//! method no valid call reaches is left out of a well-shaped call one required key at a time instead.

mod corpus;
mod fixtures;
mod media_template;
mod scratch;
mod window;

use craftbridge_core::{CraftApp, CraftError};
use craftbridge_effects::{Contract, Described, Door, EffectCraftApp, Kind, Param, Takes, doors};
use effectcraft_automation::tools;
use effectcraft_engine::commands::params_schema;
use fixtures::Made;
use scratch::Scratch;
use serde_json::{Map, Value, json};
use std::collections::BTreeSet;

/// A key no method takes.
const UNKNOWN: &str = "noSuchKey";

/// A key whose omission a method refuses though it is not required of every call: an `export` must give an
/// `output` or ask to render the project's own `queue`.
const CONDITIONAL: [(&str, &str); 2] = [("export", "output"), ("export", "queue")];

/// The keys of a command the engine reads without checking their kind: a value of another kind is read as
/// the key left out, or as its text, and the call is answered. The key is the engine's, which the plugin
/// hands the call to as it came, so the plugin has no refusal to hold it to; the test holds the list both
/// ways, failing when the engine refuses a value of another kind here or accepts one in a key not named.
const ENGINE_ACCEPTS_ANY_KIND: [(&str, &str); 4] = [
    ("contentFill.generate", "alphaExpansion"),
    ("contentFill.generate", "referenceTime"),
    ("contentFill.generate", "outputDir"),
    ("contentFill.generate", "wait"),
];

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

/// A door's keys are the ones its refusal of another recites. The request is a valid one with that key more,
/// since a `frame` call is a template's only when it names a template. The refusal opens with the name the
/// command line's words give the call, not with the door's, so only the list is read.
#[test]
fn each_doors_keys_are_the_list_its_refusal_recites() {
    let scratch = Scratch::new().unwrap();
    let made = fixtures::made(&scratch).unwrap();
    for door in doors() {
        let mut prepared = fixtures::prepared(door.name, &scratch, &made).unwrap();
        let valid = prepared.calls.first().unwrap();
        let message = match fixtures::through(&mut prepared.app, door, with(valid, UNKNOWN, json!(1))) {
            Err(CraftError::InvalidParams { message }) => message,
            other => panic!("`{}` must refuse a key it does not take, got {other:?}", door.name),
        };
        assert!(message.contains(&format!("unknown parameter(s) `{UNKNOWN}`")), "{message}");
        let described: Vec<&str> = door.keys.iter().map(|param| param.name).collect();
        assert_eq!(recited(&message).unwrap_or_else(|| panic!("{message}")), described, "`{}`", door.name);
    }
}

/// No door is a method: neither `request` nor `request_with_progress` answers one's name, so nothing that
/// writes a call for each method may write one for a door.
#[test]
fn each_door_has_a_name_of_its_own_that_no_request_answers() {
    let scratch = Scratch::new().unwrap();
    let mut app = scratch.app().unwrap();
    assert_eq!(doors().iter().map(|door| door.name).collect::<Vec<_>>(), ["frame", "present", "template.frame"]);
    for door in doors() {
        let plain = app.request(door.name, json!({}));
        let reporting = app.request_with_progress(door.name, json!({}), &mut |_, _, _| true, &mut |_| Ok(()));
        for refused in [plain, reporting] {
            assert!(matches!(refused, Err(CraftError::Unsupported { .. })), "`{}`: {refused:?}", door.name);
        }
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

/// One key of a method or a door as this test holds it: its name, its kind where the plugin types it (the engine
/// types the keys of a command it hands the call to), and whether a call must give it.
struct Key {
    name: String,
    kind: Option<Kind>,
    required: bool,
}

/// The keys of a list of the plugin's own.
fn own_keys(params: &[Param]) -> Vec<Key> {
    params.iter().map(|param| Key { name: param.name.to_string(), kind: Some(param.kind), required: param.required }).collect()
}

/// Every key the method takes: the plugin's own, and for a method that hands its call to an engine command
/// that command's, with the flags its parameter schema gives them.
fn keys_of(method: &Described) -> Result<Vec<Key>, String> {
    match method.takes {
        Takes::Own(params) => Ok(own_keys(params)),
        Takes::Command(id, before) => {
            let spec = effectcraft_engine::find_command(id).ok_or_else(|| format!("no command `{id}`"))?;
            let required = required_by_contract(Contract::Command(id))?.unwrap_or_default();
            let mut keys = own_keys(before);
            for name in effectcraft_engine::commands::accepted_params(spec.params).unwrap_or_default() {
                keys.push(Key { required: required.contains(&name), name, kind: None });
            }
            Ok(keys)
        }
    }
}

/// What an app calls with keys: a method of the table, or a door beside it.
enum Called {
    Method(Described),
    Door(&'static Door),
}

impl Called {
    /// Every method, then every door.
    fn every() -> Vec<Self> {
        craftbridge_effects::methods().into_iter().map(Called::Method).chain(doors().iter().map(Called::Door)).collect()
    }

    fn name(&self) -> &'static str {
        match self {
            Called::Method(method) => method.name,
            Called::Door(door) => door.name,
        }
    }

    fn keys(&self) -> Result<Vec<Key>, String> {
        match self {
            Called::Method(method) => keys_of(method),
            Called::Door(door) => Ok(own_keys(door.keys)),
        }
    }

    /// How it answers `params`.
    fn call(&self, app: &mut EffectCraftApp, params: Value) -> Result<(), CraftError> {
        match self {
            Called::Method(method) => call(app, method, params).map(drop),
            Called::Door(door) => fixtures::through(app, door, params),
        }
    }
}

/// What a test did with a key of a method or a door.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
enum Exercise {
    /// Gave it a value a call is answered with.
    Given,
    /// Left it out of a call that gives it.
    LeftOut,
    /// Gave it a value of another kind.
    WrongKind,
}

/// A value the engine refuses in a key of a command the plugin hands its call to, which the plugin does
/// not type: the engine's own words for the key (`params` text of the command) say whether it takes an id
/// or a name, a number, text, a flag or one of a few words, and this is a value of none of those that
/// the key takes. The engine reads some of its keys loosely, so the key is exercised when the engine
/// refuses one of the values here, and the test fails naming the key when it refuses none.
fn wrong_for_engine_key(method: &str, key: &str) -> Result<Vec<Value>, String> {
    Ok(match (method, key) {
        ("contentFill.generate", "layer" | "referenceLayer") => vec![json!(true)],
        ("contentFill.generate", "method" | "range" | "lightingCorrection") => vec![json!("noSuchWord")],
        ("contentFill.generate", "alphaExpansion" | "referenceTime") => vec![json!("x"), json!(true), json!([1])],
        ("contentFill.generate", "outputDir") => vec![json!(5), json!(true), json!([1])],
        ("contentFill.generate", "wait") => vec![json!("x"), json!(5), json!([1])],
        _ => return Err(format!("`{method}` `{key}`: the engine's own key has no value this test knows it refuses: give it one")),
    })
}

/// One call of `called` on a session of its own, prepared as its fixtures say, with `params`.
fn on_fresh_session(scratch: &Scratch, made: &Made, called: &Called, params: Value) -> Result<Result<(), CraftError>, String> {
    let mut prepared = fixtures::prepared(called.name(), scratch, made)?;
    Ok(called.call(&mut prepared.app, params))
}

/// Each method and each door is held to calls that are valid by what it does, not by what its description says,
/// and every key it takes is exercised in all three ways, which the test asserts of itself and fails
/// naming each key it did not: the key is given in a call that is answered, in a value of the kind the
/// description names; it is left out of that call, which is refused exactly when the description says the
/// key is required (or, for `export`, when the call then names neither an `output` nor a `queue`); and it is
/// given a value of another kind, which is refused by the key's name. A `Kind::Json` key has no other kind
/// to refuse, so only the first two hold it.
#[test]
fn the_flags_and_kinds_of_each_method_and_door_are_the_ones_a_valid_call_shows() {
    let scratch = Scratch::new().unwrap();
    let made: Made = fixtures::made(&scratch).unwrap();
    let mut exercised: BTreeSet<(String, String, Exercise)> = BTreeSet::new();
    let mut expected: BTreeSet<(String, String, Exercise)> = BTreeSet::new();
    for called in Called::every() {
        let method = called.name();
        let calls = fixtures::prepared(method, &scratch, &made).unwrap().calls;
        let keys = called.keys().unwrap();
        fixtures::on_own_sessions(method, &scratch, &made, |app, valid| {
            let answered = called.call(app, valid.clone());
            assert!(answered.is_ok(), "a valid call of `{method}` is refused: {valid}: {answered:?}");
            // A key declared required is in every call that is answered, whatever the conditional cases below
            // say of leaving one out: a key some answered call lacks is not required of every call.
            for key in keys.iter().filter(|key| key.required) {
                assert!(valid.get(&key.name).is_some(), "`{}` declares `{}` required and a valid call lacks it: {valid}", method, key.name);
            }
        })
        .unwrap();
        for key in keys {
            let mut note = |exercise: Exercise| exercised.insert((method.to_string(), key.name.clone(), exercise));
            for exercise in [Exercise::Given, Exercise::LeftOut].into_iter().chain((key.kind != Some(Kind::Json)).then_some(Exercise::WrongKind)) {
                expected.insert((method.to_string(), key.name.clone(), exercise));
            }
            let Some(valid) = calls.iter().find(|call| call.get(&key.name).is_some()) else { continue };
            let value = &valid[key.name.as_str()];
            if let Some(kind) = key.kind {
                assert!(is_of(kind, value), "`{}` `{}` is described as {} and a valid call gives {value}", method, key.name, kind.name());
            }
            note(Exercise::Given);
            let left_out = on_fresh_session(&scratch, &made, &called, without(valid, &key.name)).unwrap();
            let needed = key.required || CONDITIONAL.contains(&(method, key.name.as_str()));
            assert_eq!(left_out.is_err(), needed, "`{}` without `{}` (required: {}): {left_out:?}", method, key.name, key.required);
            note(Exercise::LeftOut);
            let wrong = match key.kind {
                Some(kind) => wrong_for(kind),
                None => wrong_for_engine_key(method, &key.name).unwrap(),
            };
            let mut engine_refused = false;
            let loose = ENGINE_ACCEPTS_ANY_KIND.contains(&(method, key.name.as_str()));
            for wrong in &wrong {
                let refused = on_fresh_session(&scratch, &made, &called, with(valid, &key.name, wrong.clone())).unwrap();
                match (&refused, key.kind) {
                    (Err(CraftError::InvalidParams { message }), Some(_)) => {
                        assert!(message.contains(&format!("`{}` must be", key.name)), "`{}` `{}` given {wrong}: {message}", method, key.name);
                        note(Exercise::WrongKind);
                    }
                    (Err(_), None) => engine_refused = true,
                    (Ok(_), None) if loose => {}
                    other => panic!("`{}` `{}` given {wrong} must be refused as a value of another kind, got {other:?}", method, key.name),
                }
            }
            if key.kind.is_none() {
                assert_eq!(
                    engine_refused, !loose,
                    "`{}` `{}`: the engine's reading of a value of another kind is not the one ENGINE_ACCEPTS_ANY_KIND says",
                    method, key.name
                );
                note(Exercise::WrongKind);
            }
        }
    }
    let never: Vec<String> = expected.difference(&exercised).map(|(method, key, how)| format!("`{method}` `{key}` {how:?}")).collect();
    assert!(never.is_empty(), "keys the fixtures never exercised: {never:?}");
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
