//! The item references the conformance corpus writes, each with the form of `ItemReference` that writes it
//! (`corpus-references`): every value a call of `conformance/effects/corpus.toml` gives a key that names an
//! item, with the form whose first writing makes that value ([`facade::written_form`]) and what the form
//! names. Each SDK's test makes every one with its own form and holds the JSON text it writes to the
//! corpus's, so both SDKs write each reference as the corpus runs it on the command line and the plug-in.
//!
//! A key names an item where the SDKs take an `ItemReference` for it: in a call of an engine command, a step
//! of `run` or an `exec`, a key the API surface types as a reference for that command, as both facades type
//! it, and, for a key it types as a list of references, each item of its array or, where its value is no
//! array, that value, since the engine reads some such keys as one reference too (`layer.select`'s `layers`); in
//! a request of one of the plug-in's own methods and in a frame, `comp` and `layer`, which those methods
//! read as references (`craftbridge-effects`' `reference.rs`). A line of MCP is the protocol's own
//! text, which no form writes. A value no form writes, such as an object a scenario sends to be refused, is
//! no reference. The list holds each reference once, in the order of the forms and then of the text, so it
//! changes only when the corpus gains a reference or loses its last use of one.
//!
//! The corpus holds every form the facade model lists: a form it held no reference of would go unwritten by
//! both SDKs' tests, so such a corpus is refused, naming the form, and nothing is written.

use crate::facade::{self, REFERENCE_FORMS};
use crate::model::Surface;
use crate::types::KeyType;
use serde::Serialize;
use serde_json::Value;
use std::collections::BTreeMap;

/// The subcommand that writes the list.
pub(crate) const COMMAND: &str = "corpus-references";

/// The file the list is written to.
pub(crate) const FILE: &str = "references.json";

/// The keys by which the plug-in's own methods and a frame name an item: a composition and a layer.
const OWN_KEYS: [&str; 2] = ["comp", "layer"];

/// One reference of the corpus: the word of the form that writes it, what that form names, and the JSON text
/// the corpus writes.
#[derive(Serialize)]
struct Reference {
    form: &'static str,
    argument: Value,
    text: String,
}

/// The file: its one key, so a reader finds the list by name.
#[derive(Serialize)]
struct File<'a> {
    references: Vec<&'a Reference>,
}

/// The list's file for the corpus whose TOML is `corpus`, its keys typed by `surface`, with the number of
/// references it holds; or why none can be written.
pub(crate) fn render(surface: &Surface, corpus: &str) -> Result<(String, usize), String> {
    let corpus: Value = toml::from_str(corpus).map_err(|error| format!("the corpus does not parse: {error}"))?;
    let found = references(surface, &corpus);
    if let Some(missing) = REFERENCE_FORMS.iter().find(|form| !found.values().any(|reference| reference.form == form.word)) {
        return Err(format!(
            "the corpus holds no reference of the form `{}`, so a test that writes the corpus's references would leave that form unwritten",
            missing.word
        ));
    }
    let file = File { references: found.values().collect() };
    let mut text = serde_json::to_string_pretty(&file).map_err(|error| format!("cannot write the references as JSON: {error}"))?;
    text.push('\n');
    Ok((text, found.len()))
}

/// Every reference of the corpus once, by the place of its form among [`REFERENCE_FORMS`] and its text.
fn references(surface: &Surface, corpus: &Value) -> BTreeMap<(usize, String), Reference> {
    let mut found = BTreeMap::new();
    let mut add = |value: &Value| {
        let Some((form, argument)) = facade::written_form(value) else { return };
        let place = REFERENCE_FORMS.iter().position(|each| each.word == form).unwrap_or(REFERENCE_FORMS.len());
        let text = value.to_string();
        found.entry((place, text.clone())).or_insert(Reference { form, argument, text });
    };
    for call in items(corpus, "scenario").flat_map(|scenario| items(scenario, "step")).flat_map(|step| items(step, "call")) {
        let params = call.get("params");
        match (call.get("kind").and_then(Value::as_str), call.get("method").and_then(Value::as_str)) {
            (Some("request"), Some("run")) => {
                for step in params.into_iter().flat_map(|params| items(params, "steps")) {
                    command_references(surface, step, &mut add);
                }
            }
            (Some("request"), Some("exec")) => {
                if let Some(params) = params {
                    command_references(surface, params, &mut add);
                }
            }
            (Some("request"), Some(_)) | (Some("frame"), _) => {
                OWN_KEYS.iter().filter_map(|key| params.and_then(|params| params.get(key))).for_each(&mut add);
            }
            _ => {}
        }
    }
    found
}

/// The items of the array `parent` holds under `key`, or none where it holds no array there.
fn items<'a>(parent: &'a Value, key: &str) -> impl Iterator<Item = &'a Value> {
    parent.get(key).and_then(Value::as_array).into_iter().flatten()
}

/// The references of one call of an engine command, `{command, params}` as a step of `run` and an `exec`
/// write it: the value of each key the surface types as a reference for that command, and, for a key it
/// types as a list of references, each item of its array or, where the value is no array, that value, since
/// the engine reads some such keys as one reference too. A command the surface does not list has no key
/// typed, and so no reference.
fn command_references(surface: &Surface, call: &Value, add: &mut impl FnMut(&Value)) {
    let Some(command) = call.get("command").and_then(Value::as_str).and_then(|id| surface.commands.iter().find(|command| command.id == id)) else {
        return;
    };
    let (reference, list) = (KeyType::Ref.name(), KeyType::RefList.name());
    for key in &command.keys {
        let Some(value) = call.get("params").and_then(|params| params.get(&key.name)) else { continue };
        match key.key_type.as_str() {
            typed if typed == reference => add(value),
            // The engine reads some lists of references as one reference too: `layer.select`'s `select` hands
            // `layers` whole to `resolve_layers_skipping` (EffectCraft's `cmd/params.rs`), which takes an
            // array or a single value, while the project commands read `items` as an array alone. So a value
            // that is no array is listed as the reference it is; `add` lets go of a value no form writes, as
            // it does under a `ref` key.
            typed if typed == list => match value.as_array() {
                Some(items) => items.iter().for_each(&mut *add),
                None => add(value),
            },
            _ => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{Command, Key};

    /// A surface of three commands: `a.find`, whose `item` is a reference and whose `size` is not, `a.make`,
    /// whose `item` is not one, and `a.pick`, whose `items` is a list of references.
    fn surface() -> Surface {
        Surface::of(
            vec![
                Command::of("a.find", "Find", vec![Key::of("item", false, KeyType::Ref), Key::of("size", false, KeyType::Json)]),
                Command::of("a.make", "Make", vec![Key::of("item", false, KeyType::Json)]),
                Command::of("a.pick", "Pick", vec![Key::of("items", false, KeyType::RefList)]),
            ],
            vec![],
        )
    }

    /// A corpus of one scenario holding `calls`, each a `[[scenario.step.call]]` table's lines.
    fn corpus(calls: &[&str]) -> String {
        let calls: String = calls.iter().map(|call| format!("[[scenario.step.call]]\n{call}\n")).collect();
        format!("[[scenario]]\nid = \"X\"\ntitle = \"x\"\n[[scenario.step]]\n{calls}")
    }

    /// One call of every kind that holds a reference, and one of every form: the list `render` writes from it.
    const EVERY_FORM: [&str; 4] = [
        "kind = \"request\"\nmethod = \"run\"\nparams = { steps = [{ command = \"a.find\", params = { item = 7, size = \"#9\" } }] }",
        "kind = \"request\"\nmethod = \"exec\"\nparams = { command = \"a.find\", params = { item = \"Title\" } }",
        "kind = \"request\"\nmethod = \"props\"\nparams = { comp = \"#2\", layer = \"@5\", path = \"#8\" }",
        "kind = \"frame\"\nparams = { comp = 7 }\nformat = \"png\"\nout = \"f.png\"",
    ];

    #[test]
    fn each_reference_is_listed_once_with_its_form_in_the_order_of_the_forms() {
        let (text, count) = render(&surface(), &corpus(&EVERY_FORM)).unwrap();
        let file: Value = serde_json::from_str(&text).unwrap();
        let listed: Vec<(&str, Value, &str)> = file["references"]
            .as_array()
            .unwrap()
            .iter()
            .map(|reference| (reference["form"].as_str().unwrap(), reference["argument"].clone(), reference["text"].as_str().unwrap()))
            .collect();
        assert_eq!(
            listed,
            [
                ("number", Value::from(7), "7"),
                ("place", Value::from(2), "\"#2\""),
                ("name", Value::from("Title"), "\"Title\""),
                ("id", Value::from(5), "\"@5\""),
            ],
            "the frame's 7 is the run's 7, listed once"
        );
        assert_eq!(count, 4);
        assert!(text.ends_with("}\n"), "{text}");
    }

    /// A key the surface types as no reference, a key of the plug-in's methods that names no item, a value no
    /// form writes and a command the surface does not list give no reference, and neither does a call of MCP.
    #[test]
    fn only_the_keys_that_take_a_reference_give_one() {
        let others = [
            "kind = \"request\"\nmethod = \"run\"\nparams = { steps = [{ command = \"a.make\", params = { item = \"#4\" } }, { command = \"a.lost\", params = { item = \"#4\" } }] }",
            "kind = \"request\"\nmethod = \"exec\"\nparams = { command = \"a.find\", params = { item = { name = \"#4\" } } }",
            "kind = \"request\"\nmethod = \"set\"\nparams = { path = \"#4\", layer = 1.5 }",
            "kind = \"mcp\"",
        ];
        let calls: Vec<&str> = EVERY_FORM.iter().chain(&others).copied().collect();
        let (text, count) = render(&surface(), &corpus(&calls)).unwrap();
        assert_eq!((text, count), render(&surface(), &corpus(&EVERY_FORM)).unwrap());
    }

    /// Each item of a list of references is a reference of its own, listed with its form as a key of one
    /// reference's value is. The engine reads some such keys as one reference too, so a value that is no array
    /// is a reference of its own as well; a value no form writes gives none, array or not.
    #[test]
    fn each_item_of_a_list_of_references_is_a_reference() {
        let lists = [
            "kind = \"request\"\nmethod = \"exec\"\nparams = { command = \"a.pick\", params = { items = [\"#3\", \"Logo\", 11] } }",
            "kind = \"request\"\nmethod = \"run\"\nparams = { steps = [{ command = \"a.pick\", params = { items = \"#4\" } }] }",
            "kind = \"request\"\nmethod = \"run\"\nparams = { steps = [{ command = \"a.pick\", params = { items = { name = \"Sub\" } } }] }",
        ];
        let calls: Vec<&str> = EVERY_FORM.iter().chain(&lists).copied().collect();
        let (text, count) = render(&surface(), &corpus(&calls)).unwrap();
        let file: Value = serde_json::from_str(&text).unwrap();
        let listed: Vec<(&str, &str)> =
            file["references"].as_array().unwrap().iter().map(|reference| (reference["form"].as_str().unwrap(), reference["text"].as_str().unwrap())).collect();
        assert_eq!(
            listed,
            [
                ("number", "11"),
                ("number", "7"),
                ("place", "\"#2\""),
                ("place", "\"#3\""),
                ("place", "\"#4\""),
                ("name", "\"Logo\""),
                ("name", "\"Title\""),
                ("id", "\"@5\"")
            ]
        );
        assert_eq!(count, 8);
    }

    /// A corpus that holds no reference of one form is refused naming the form, whichever form it lacks.
    #[test]
    fn a_corpus_that_lacks_a_form_is_refused_naming_it() {
        for lacking in REFERENCE_FORMS.map(|form| form.word) {
            let calls: Vec<String> = EVERY_FORM
                .iter()
                .map(|call| match lacking {
                    "number" => call.replace("item = 7", "item = \"Seven\"").replace("comp = 7", "comp = \"Seven\""),
                    "place" => call.replace("\"#2\"", "\"Two\""),
                    "name" => call.replace("\"Title\"", "8"),
                    _ => call.replace("\"@5\"", "\"#5\""),
                })
                .collect();
            let calls: Vec<&str> = calls.iter().map(String::as_str).collect();
            let refused = render(&surface(), &corpus(&calls)).unwrap_err();
            assert_eq!(
                refused,
                format!("the corpus holds no reference of the form `{lacking}`, so a test that writes the corpus's references would leave that form unwritten")
            );
        }
    }

    #[test]
    fn a_corpus_that_is_no_toml_is_refused() {
        assert!(render(&surface(), "[[scenario").unwrap_err().starts_with("the corpus does not parse: "));
    }
}
