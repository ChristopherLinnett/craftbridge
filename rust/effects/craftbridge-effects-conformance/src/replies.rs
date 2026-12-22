//! The replies of the reads an app makes of the document — the tools `get_state`, `get_project`,
//! `get_comp`, `get_layer` (its tree and its `flat` form), `get_property` and `history`, and the command
//! `jobs.list` — described from what they answer over the corpus, and written as generated data
//! (`--replies`, which `cargo xtask generate` runs): a [`Shape`] for each read.
//!
//! The descriptions are read by running the reads, never from EffectCraft's sources, and the corpus is run
//! for them as it is run to be checked: each scenario that runs on the plug-in goes through
//! [`crate::check::run_steps`] on the plug-in's side, in a folder of its own with its fixtures, each step a
//! process of its own made by [`crate::host::run`], every call made as the step writes it. The one
//! difference is what a step prints: a plan that asks for the reads ([`crate::host::Plan::reads`]) prints,
//! in place of its last call's answer, what the eight reads answer of the document the step left, the
//! step's calls having ended where they end on any run. The reads are asked through the doors an app asks
//! them through, so each reply holds what a door adds to the engine's (the project's identity on
//! `get_state` and `get_project`): a tool through the app's MCP line and `jobs.list` through `exec`, for
//! every composition the project lists, every layer of each, and every property the layer's flat form
//! lists. A read that answers an error, as `get_comp` of an item that is no composition does, gives no
//! reply.
//!
//! A description gives each field the replies hold, the JSON types it takes and whether some reply leaves
//! it out; an object keyed by ids (the editor's playhead of each composition) is described by its values,
//! and a field whose items hold the field again, as a property group's `children` do, is the recursive
//! node of a tree. Numbers are numbers, with no split into integers and reals, as the API surface types
//! keys. A field the corpus never reaches is not described: a scenario that reaches it adds it.
//!
//! A field of text is described with its words when every value it takes over the corpus is one word, a
//! letter and then letters and digits, and none of these tells against it: a value a call of the corpus
//! wrote, which is the app's own name or text; values that differ in every list that holds the field twice
//! or more, which identify the items of the list (the ids of the history's states); or more words than any
//! key of the engine's registry offers, which name things (the match names of the properties) rather than
//! choose among the engine's words. How many words that is the effects codegen reads from the registry as
//! it types the keys, and `cargo xtask generate` hands it to `--replies` (`--largest-enum`).

use crate::corpus::{Call, Corpus};
use crate::host::document;
use crate::oracle::Side;
use craftbridge_core::CraftApp;
use craftbridge_effects::EffectCraftApp;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

/// The file `--replies` writes the descriptions to, in the folder it is given.
pub(crate) const FILE: &str = "read-replies.json";

/// The flag that makes the runner write the descriptions, given the folder to write them into.
pub(crate) const FLAG: &str = "--replies";

/// The flag that gives the most words an enum key of the engine's registry offers, which [`FLAG`] needs.
pub(crate) const LARGEST_ENUM: &str = "--largest-enum";

/// A reply, or one value inside it, as the replies over the corpus held it.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub(crate) struct Shape {
    /// The JSON types it takes, `null` among them when some reply answers it `null`; none for a value
    /// that is [`Shape::recursive`].
    #[serde(default, skip_serializing_if = "BTreeSet::is_empty")]
    pub(crate) types: BTreeSet<JsonType>,
    /// For a field: some reply leaves it out.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub(crate) optional: bool,
    /// For text: the fixed words it is one of.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub(crate) words: Vec<String>,
    /// For an object: each field, by its name.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub(crate) fields: BTreeMap<String, Shape>,
    /// For an object keyed by ids rather than by the names of fields: each value.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) entries: Option<Box<Shape>>,
    /// For an array: each item.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) items: Option<Box<Shape>>,
    /// The value is the object that holds the field it lies under, again: the recursive node of a tree.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub(crate) recursive: bool,
}

/// A JSON type, as JSON Schema names it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub(crate) enum JsonType {
    Array,
    Boolean,
    Null,
    Number,
    Object,
    String,
}

impl JsonType {
    fn of(value: &Value) -> Self {
        match value {
            Value::Array(_) => JsonType::Array,
            Value::Bool(_) => JsonType::Boolean,
            Value::Null => JsonType::Null,
            Value::Number(_) => JsonType::Number,
            Value::Object(_) => JsonType::Object,
            Value::String(_) => JsonType::String,
        }
    }
}

/// One read an app makes of the document: a tool or a command, and the argument that picks a form of its
/// reply, set `true`, when the read is that form.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) struct Read {
    pub(crate) name: &'static str,
    pub(crate) tool: bool,
    pub(crate) form: Option<&'static str>,
}

impl Read {
    const fn tool(name: &'static str) -> Self {
        Read { name, tool: true, form: None }
    }

    /// The arguments that pick this form of the reply, beside those that name what is read.
    pub(crate) fn arguments(self) -> Map<String, Value> {
        self.form.into_iter().map(|flag| (flag.to_string(), Value::Bool(true))).collect()
    }

    /// The read as a failure names it.
    pub(crate) fn label(self) -> String {
        self.form.map_or_else(|| self.name.to_string(), |flag| format!("{} ({flag})", self.name))
    }
}

const GET_STATE: Read = Read::tool("get_state");
const GET_PROJECT: Read = Read::tool("get_project");
const GET_COMP: Read = Read::tool("get_comp");
const GET_LAYER: Read = Read::tool("get_layer");
const GET_LAYER_FLAT: Read = Read { form: Some("flat"), ..GET_LAYER };
const GET_PROPERTY: Read = Read::tool("get_property");
const HISTORY: Read = Read::tool("history");
const JOBS: Read = Read { name: "jobs.list", tool: false, form: None };

/// Every read whose replies are described, in the order the file lists them.
pub(crate) const READS: [Read; 8] = [GET_STATE, GET_PROJECT, GET_COMP, GET_LAYER, GET_LAYER_FLAT, GET_PROPERTY, HISTORY, JOBS];

/// What the corpus made: every reply of each read, and every text a call of the corpus wrote.
#[derive(Clone, Debug, Default)]
pub(crate) struct Replies {
    pub(crate) of: BTreeMap<Read, Vec<Value>>,
    pub(crate) written: BTreeSet<String>,
}

/// Every scenario of `corpus` that runs on the plug-in, run on `side` to answer the reads after each step,
/// each in a folder of its own that holds its fixtures, read from `fixtures`; and every text its calls
/// write, with each scenario's folder where the corpus says `<container>`.
pub(crate) fn gathered(side: &dyn Side, corpus: &Corpus, fixtures: &Path) -> Result<Replies, String> {
    let scratch = tempfile::Builder::new().prefix("craftbridge-replies-").tempdir().map_err(|error| format!("cannot make a folder for the corpus: {error}"))?;
    let mut replies = Replies::default();
    for scenario in corpus.scenarios.iter().filter(|scenario| scenario.sides.runs_plugin()) {
        let ran = crate::check::run_steps(side, false, scenario, &scratch.path().join(&scenario.id), fixtures)
            .map_err(|error| format!("{}: {error}", scenario.id))?;
        for call in scenario.steps.iter().flat_map(|step| &step.calls) {
            match call.in_folder(&ran.folder) {
                Call::Request { params, .. } | Call::Frame { params, .. } => texts(&params, &mut replies.written),
                Call::Mcp {} => {}
            }
        }
        for outcome in &ran.outputs {
            let answered: Map<String, Value> = serde_json::from_str(&outcome.stdout)
                .map_err(|error| format!("{}: a step answered no reads ({error}): {}", scenario.id, outcome.stdout.trim()))?;
            for (label, answers) in answered {
                let read =
                    READS.into_iter().find(|read| read.label() == label).ok_or_else(|| format!("{}: a step answered `{label}`, no read", scenario.id))?;
                let answers = answers.as_array().ok_or_else(|| format!("{}: a step answered `{label}` with no list of replies", scenario.id))?;
                replies.of.entry(read).or_default().extend(answers.iter().cloned());
            }
        }
    }
    Ok(replies)
}

/// Every text `value` holds, into `written`.
fn texts(value: &Value, written: &mut BTreeSet<String>) {
    match value {
        Value::String(text) => {
            written.insert(text.clone());
        }
        Value::Array(items) => items.iter().for_each(|item| texts(item, written)),
        Value::Object(fields) => fields.values().for_each(|item| texts(item, written)),
        _ => {}
    }
}

/// What every read answers of the document `app` holds, as the step that asks for them prints it: each
/// read's replies under its label.
pub(crate) fn asked(app: &mut EffectCraftApp) -> Value {
    let mut of: BTreeMap<Read, Vec<Value>> = BTreeMap::new();
    let mut ask = |read: Read, named: &[(&str, &Value)]| {
        let reply = answer(app, read, named);
        of.entry(read).or_default().extend(reply.clone());
        reply
    };
    let project = ask(GET_PROJECT, &[]);
    for read in [GET_STATE, HISTORY, JOBS] {
        ask(read, &[]);
    }
    for comp in ids(project.as_ref(), "items") {
        let layers = ask(GET_COMP, &[("comp", &comp)]);
        for layer in ids(layers.as_ref(), "layers") {
            ask(GET_LAYER, &[("comp", &comp), ("layer", &layer)]);
            let flat = ask(GET_LAYER_FLAT, &[("comp", &comp), ("layer", &layer)]);
            for path in list(flat.as_ref().unwrap_or(&Value::Null), "properties").iter().filter_map(|property| property.get("path")) {
                ask(GET_PROPERTY, &[("comp", &comp), ("layer", &layer), ("path", path)]);
            }
        }
    }
    Value::Object(of.into_iter().map(|(read, replies)| (read.label(), Value::Array(replies))).collect())
}

/// The entries of the list under `key`, none where there is none.
fn list<'a>(reply: &'a Value, key: &str) -> &'a [Value] {
    reply.get(key).and_then(Value::as_array).map_or(&[], Vec::as_slice)
}

/// The `id` of each entry of the list under `key` in a reply.
fn ids(reply: Option<&Value>, key: &str) -> Vec<Value> {
    reply.map(|reply| list(reply, key).iter().filter_map(|entry| entry.get("id").cloned()).collect()).unwrap_or_default()
}

/// What `read` answers given the arguments `named` and those of its form, through the door an app asks it
/// through; nothing for an error.
fn answer(app: &mut EffectCraftApp, read: Read, named: &[(&str, &Value)]) -> Option<Value> {
    let mut arguments = read.arguments();
    arguments.extend(named.iter().map(|(name, value)| ((*name).to_string(), (*value).clone())));
    if !read.tool {
        return app.request("exec", document([("command", Value::from(read.name)), ("params", Value::Object(arguments))])).ok();
    }
    let call = document([("name", Value::from(read.name)), ("arguments", Value::Object(arguments))]);
    let line = document([("jsonrpc", Value::from("2.0")), ("id", Value::from(1)), ("method", Value::from("tools/call")), ("params", call)]);
    let reply: Value = serde_json::from_str(&app.mcp(&line.to_string())?).ok()?;
    if reply.pointer("/result/isError") != Some(&Value::Bool(false)) {
        return None;
    }
    serde_json::from_str(reply.pointer("/result/content/0/text")?.as_str()?).ok()
}

/// The description of each read's replies, in the order of [`READS`]; no field is of more words than
/// `most`, the most an enum key of the engine's registry offers.
pub(crate) fn described(replies: &Replies, most: usize) -> Result<Vec<(Read, Shape)>, String> {
    let words = Words { written: &replies.written, most };
    READS
        .into_iter()
        .map(|read| {
            let mut tally = Tally::default();
            replies.of.get(&read).into_iter().flatten().for_each(|reply| tally.observe(reply));
            match tally.types.is_empty() {
                true => Err(format!("no scenario of the corpus answers `{}`, so it has no description", read.label())),
                false => Ok((read, tally.shape(0, &words))),
            }
        })
        .collect()
}

/// The file's text: each read by its name, whether it is a tool or a command, the arguments that pick its
/// form and its description, in the order of [`READS`], and `most`, the bound the words were held to;
/// pretty-printed, keys in sorted order, one newline at the end, so a regeneration at the same pin and
/// corpus is byte for byte the same.
pub(crate) fn render(descriptions: &[(Read, Shape)], most: usize) -> Result<String, String> {
    let reads = descriptions
        .iter()
        .map(|(read, shape)| {
            let shape = serde_json::to_value(shape).map_err(|error| format!("`{}`: cannot write its description: {error}", read.label()))?;
            let kind = if read.tool { "tool" } else { "command" };
            Ok(document([("name", Value::from(read.name)), ("kind", Value::from(kind)), ("arguments", Value::Object(read.arguments())), ("shape", shape)]))
        })
        .collect::<Result<Vec<_>, String>>()?;
    let file = document([("largestEnum", Value::from(most)), ("reads", Value::Array(reads))]);
    let text = serde_json::to_string_pretty(&file).map_err(|error| format!("cannot write the descriptions: {error}"))?;
    Ok(format!("{text}\n"))
}

/// What tells a field of words from one of names: the texts the corpus wrote, and how many words the
/// largest enum of the engine's registry offers.
struct Words<'a> {
    written: &'a BTreeSet<String>,
    most: usize,
}

/// What the replies held at one place, as the description of it is gathered.
#[derive(Default)]
struct Tally {
    types: BTreeSet<JsonType>,
    texts: BTreeSet<String>,
    /// The objects seen here.
    objects: usize,
    /// For a field: how many of its holder's objects held it.
    held: usize,
    /// For a field of a list's items: some list held it in two items or more, and some such list held
    /// one value twice.
    listed: bool,
    repeated: bool,
    fields: BTreeMap<String, Tally>,
    entries: Option<Box<Tally>>,
    items: Option<Box<Tally>>,
    recursive: bool,
}

impl Tally {
    fn observe(&mut self, value: &Value) {
        self.types.insert(JsonType::of(value));
        match value {
            Value::String(text) => {
                self.texts.insert(text.clone());
            }
            Value::Array(items) => {
                let tally = self.items.get_or_insert_default();
                items.iter().for_each(|item| tally.observe(item));
                tally.list(items);
            }
            Value::Object(fields) => {
                self.objects += 1;
                let mut nested = Vec::new();
                for (name, value) in fields {
                    if is_id(name) {
                        self.entries.get_or_insert_default().observe(value);
                        continue;
                    }
                    let field = self.fields.entry(name.clone()).or_default();
                    field.held += 1;
                    field.recursive |= nests(name, value);
                    match value.as_array().filter(|_| field.recursive) {
                        Some(items) => {
                            field.types.insert(JsonType::Array);
                            nested.push(items);
                        }
                        None => field.observe(value),
                    }
                }
                for items in nested {
                    items.iter().for_each(|item| self.observe(item));
                    self.list(items);
                }
            }
            _ => {}
        }
    }

    /// Note, for each field of the objects of one list, whether the list holds it twice or more, and
    /// whether one of its texts twice.
    fn list(&mut self, items: &[Value]) {
        for (name, field) in &mut self.fields {
            let texts: Vec<&str> = items.iter().filter_map(|item| item.get(name).and_then(Value::as_str)).collect();
            if texts.len() > 1 {
                field.listed = true;
                field.repeated |= texts.iter().collect::<BTreeSet<_>>().len() < texts.len();
            }
        }
    }

    /// The description of what was seen here, a field of a holder that saw `holders` objects.
    fn shape(&self, holders: usize, words: &Words) -> Shape {
        let of_words = self.types.iter().all(|kind| matches!(kind, JsonType::String | JsonType::Null))
            && !self.texts.is_empty()
            && self.texts.len() <= words.most
            && !(self.listed && !self.repeated)
            && self.texts.iter().all(|text| is_word(text) && !words.written.contains(text));
        Shape {
            types: self.types.clone(),
            optional: self.held < holders,
            words: if of_words { self.texts.iter().cloned().collect() } else { Vec::new() },
            fields: self.fields.iter().map(|(name, field)| (name.clone(), field.shape(self.objects, words))).collect(),
            entries: self.entries.as_ref().map(|entries| Box::new(entries.shape(0, words))),
            items: match self.recursive {
                true => Some(Box::new(Shape { recursive: true, ..Shape::default() })),
                false => self.items.as_ref().map(|items| Box::new(items.shape(0, words))),
            },
            recursive: false,
        }
    }
}

/// Whether a field's items hold the field again: the recursive node of a tree.
fn nests(name: &str, value: &Value) -> bool {
    value.as_array().is_some_and(|items| items.iter().any(|item| item.get(name).is_some_and(Value::is_array)))
}

/// Whether an object's key is an id, as a map by composition is keyed, rather than a field's name.
fn is_id(name: &str) -> bool {
    !name.is_empty() && name.bytes().all(|byte| byte.is_ascii_digit())
}

/// Whether a text is one word: a letter, then letters and digits.
fn is_word(text: &str) -> bool {
    text.chars().next().is_some_and(|first| first.is_ascii_alphabetic()) && text.chars().all(|letter| letter.is_ascii_alphanumeric())
}

/// A JSON type as JSON Schema spells it.
#[cfg(test)]
fn spelt(kind: JsonType) -> String {
    serde_json::to_string(&kind).unwrap_or_default()
}

/// Hold every reply of `replies` to the description of its read among `descriptions`; the first that
/// parts from it, naming the read and the place in the reply.
#[cfg(test)]
fn hold(descriptions: &[(Read, Shape)], replies: &Replies) -> Result<usize, String> {
    let mut held = 0;
    for read in READS {
        let shape = descriptions.iter().find(|(described, _)| *described == read).map(|(_, shape)| shape);
        let shape = shape.ok_or_else(|| format!("`{}` has no description", read.label()))?;
        for reply in replies.of.get(&read).into_iter().flatten() {
            check(shape, shape, reply, "").map_err(|why| format!("`{}`: {why}", read.label()))?;
            held += 1;
        }
    }
    Ok(held)
}

/// Hold `value` to `shape`, as a field of `holder` when it is one: the first place it parts from it, as a
/// JSON pointer into the reply, and how.
#[cfg(test)]
fn check(shape: &Shape, holder: &Shape, value: &Value, at: &str) -> Result<(), String> {
    if shape.recursive {
        return match holder.recursive {
            true => Err(format!("`{at}` is described as its holder again, and the holder is itself no object")),
            false => check(holder, holder, value, at),
        };
    }
    let kind = JsonType::of(value);
    if !shape.types.contains(&kind) {
        return Err(format!("`{at}` is {}, which its description does not take", spelt(kind)));
    }
    match value {
        Value::String(text) if !shape.words.is_empty() && !shape.words.contains(text) => Err(format!("`{at}` is `{text}`, none of its words")),
        Value::Array(items) => items.iter().enumerate().try_for_each(|(index, item)| match &shape.items {
            Some(items) => check(items, holder, item, &format!("{at}/{index}")),
            None => Err(format!("`{at}/{index}` is an item its description does not describe")),
        }),
        Value::Object(fields) => {
            for (name, item) in fields {
                let path = pointer(at, name);
                match (shape.fields.get(name), &shape.entries) {
                    (Some(field), _) => check(field, shape, item, &path)?,
                    (None, Some(entries)) if is_id(name) => check(entries, shape, item, &path)?,
                    _ => return Err(format!("`{path}` is a field its description does not hold")),
                }
            }
            match shape.fields.iter().find(|(name, field)| !field.optional && !fields.contains_key(*name)) {
                Some((name, _)) => Err(format!("`{}` is missing, and every reply of the corpus holds it", pointer(at, name))),
                None => Ok(()),
            }
        }
        _ => Ok(()),
    }
}

/// The JSON pointer to the field `name` of the object at `at`.
#[cfg(test)]
fn pointer(at: &str, name: &str) -> String {
    format!("{at}/{}", name.replace('~', "~0").replace('/', "~1"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::corpus::Step;
    use crate::oracle::Outcome;
    use serde_json::json;

    /// The description of `replies` alone, none of whose texts a call wrote but `written`, beside an
    /// engine whose largest enum offers `most` words.
    fn shape_of(replies: &[Value], written: &[&str], most: usize) -> Shape {
        let mut tally = Tally::default();
        replies.iter().for_each(|reply| tally.observe(reply));
        tally.shape(0, &Words { written: &written.iter().map(|text| (*text).to_string()).collect(), most })
    }

    /// A step made in this process, as a plan that asks for the reads makes it in the step's own:
    /// the same plan, input and folders, through [`crate::host::run`].
    struct InProcess;

    impl Side for InProcess {
        fn run(&self, folder: &Path, step: &Step) -> Result<Outcome, String> {
            let plan = crate::plugin::Plugin::plan(folder, step, true)?;
            let stdout = crate::host::run(&plan, &crate::oracle::stdin_text(&step.stdin, folder), folder, crate::oracle::config_folder(folder))?;
            Ok(Outcome { success: true, ended: "an answer".to_string(), stdout, stderr: String::new() })
        }
    }

    /// The repository's corpus, run once in this process for every test that reads it.
    fn over_the_corpus() -> &'static Replies {
        static MADE: std::sync::OnceLock<Replies> = std::sync::OnceLock::new();
        MADE.get_or_init(|| run_corpus().unwrap())
    }

    fn run_corpus() -> Result<Replies, String> {
        let file = crate::default_corpus();
        let corpus = Corpus::parse(&std::fs::read_to_string(&file).map_err(|error| error.to_string())?)?;
        gathered(&InProcess, &corpus, file.parent().unwrap())
    }

    /// The descriptions as the repository holds them, and the bound they were written with.
    fn committed() -> (Vec<(Read, Shape)>, usize) {
        let file = Path::new(env!("CARGO_MANIFEST_DIR")).join("generated").join(FILE);
        let text: Value = serde_json::from_str(&std::fs::read_to_string(file).unwrap()).unwrap();
        let reads = text["reads"].as_array().unwrap().iter().map(|entry| {
            let read = READS.into_iter().find(|read| read.name == entry["name"] && Value::Object(read.arguments()) == entry["arguments"]).unwrap();
            (read, serde_json::from_value(entry["shape"].clone()).unwrap())
        });
        (reads.collect(), usize::try_from(text["largestEnum"].as_u64().unwrap()).unwrap())
    }

    /// The description of `read` among `descriptions`.
    fn of(descriptions: &[(Read, Shape)], read: Read) -> &Shape {
        descriptions.iter().find(|(described, _)| *described == read).map(|(_, shape)| shape).unwrap()
    }

    /// Each field with its types and whether a reply left it out or answered `null`; an object keyed by
    /// ids by its values; a list by its items; and the words of a field of words, but not of a field one of
    /// whose texts a call wrote, nor of one whose values are not all text, nor of one with a text that is
    /// not one word (two words, a mark, a digit first), nor of one with more words than the engine's
    /// largest enum, nor of one whose values differ in every list that holds it twice.
    #[test]
    fn a_description_holds_each_field_its_types_whether_it_can_be_missing_and_its_words() {
        let shape = shape_of(
            &[
                json!({"id": 1, "name": "Bg", "kind": "Solid", "parent": null, "size": [4, 2], "times": {"1": 5}, "note": "two words", "many": "a",
                       "path": "a/b", "lead": "3d", "mixed": "Yes", "states": [{"id": "s0", "mode": "on"}, {"id": "s1", "mode": "on"}]}),
                json!({"id": 2.5, "name": "Card", "kind": "Text", "parent": 1, "times": {"2": 0.5}, "note": "Word", "many": "b",
                       "path": "a", "lead": "d", "mixed": 7, "states": [{"id": "s0", "mode": "off"}]}),
                json!({"id": 3, "name": "Card", "kind": "Text", "parent": 2, "times": {}, "note": "Word", "many": "c", "path": "a", "lead": "d",
                       "mixed": "Yes", "states": []}),
            ],
            &["Bg"],
            2,
        );
        let expected = json!({"types": ["object"], "fields": {
            "id": {"types": ["number"]},
            "kind": {"types": ["string"], "words": ["Solid", "Text"]},
            "lead": {"types": ["string"]},
            "many": {"types": ["string"]},
            "mixed": {"types": ["number", "string"]},
            "name": {"types": ["string"]},
            "note": {"types": ["string"]},
            "parent": {"types": ["null", "number"]},
            "path": {"types": ["string"]},
            "size": {"types": ["array"], "optional": true, "items": {"types": ["number"]}},
            "states": {"types": ["array"], "items": {"types": ["object"], "fields": {
                "id": {"types": ["string"]},
                "mode": {"types": ["string"], "words": ["off", "on"]}}}},
            "times": {"types": ["object"], "entries": {"types": ["number"]}},
        }});
        assert_eq!(serde_json::to_value(&shape).unwrap(), expected);
    }

    /// A field whose items hold the field again is the recursive node, to the depth the replies went and
    /// past it, each field of the node optional where some node lacks it.
    #[test]
    fn a_field_whose_items_hold_it_again_is_the_recursive_node() {
        let tree = json!({"properties": {"path": "", "children": [{"path": "a", "value": 1}, {"path": "b", "children": [{"path": "b/c", "value": [1, 2]}]}]}});
        let shape = shape_of(std::slice::from_ref(&tree), &[], 32);
        let node = &shape.fields["properties"];
        assert_eq!(node.fields["children"].items.as_deref(), Some(&Shape { recursive: true, ..Shape::default() }));
        assert_eq!((node.fields["path"].optional, node.fields["value"].optional, node.fields["children"].optional), (false, true, true));
        assert_eq!(check(&shape, &shape, &tree, ""), Ok(()));
        let deeper =
            json!({"properties": {"path": "", "children": [{"path": "b", "children": [{"path": "b/c", "children": [{"path": "b/c/d", "value": 3}]}]}]}});
        assert_eq!(check(&shape, &shape, &deeper, ""), Ok(()), "a tree deeper than the corpus's is the same node");
        let wrong = json!({"properties": {"path": "", "children": [{"path": "b", "children": [{"path": 7}]}]}});
        assert_eq!(
            check(&shape, &shape, &wrong, ""),
            Err("`/properties/children/0/children/0/path` is \"number\", which its description does not take".to_string())
        );
    }

    /// A reply is held to its description at the first place it parts from it, which is named.
    #[test]
    fn a_reply_that_parts_from_its_description_is_refused_where_it_parts() {
        let shape =
            shape_of(&[json!({"kind": "Solid", "a/b": [1], "times": {"1": 2}, "maybe": true}), json!({"kind": "Text", "a/b": [], "times": {}})], &[], 32);
        let refused = |reply: Value| check(&shape, &shape, &reply, "").unwrap_err();
        assert_eq!(refused(json!({"kind": "Light", "a/b": [], "times": {}})), "`/kind` is `Light`, none of its words");
        assert_eq!(refused(json!({"kind": "Text", "a/b": [], "times": {}, "new": 1})), "`/new` is a field its description does not hold");
        assert_eq!(refused(json!({"kind": "Text", "times": {}})), "`/a~1b` is missing, and every reply of the corpus holds it");
        assert_eq!(refused(json!({"kind": "Text", "a/b": ["x"], "times": {}})), "`/a~1b/0` is \"string\", which its description does not take");
        assert_eq!(refused(json!({"kind": "Text", "a/b": [], "times": {"3": "x"}})), "`/times/3` is \"string\", which its description does not take");
        assert_eq!(check(&shape, &shape, &json!({"kind": "Text", "a/b": [2], "times": {"9": 1}}), ""), Ok(()), "a field left out somewhere may be missing");
        let looped = Shape { recursive: true, ..Shape::default() };
        assert!(check(&looped, &looped, &json!({}), "").unwrap_err().contains("its holder again"), "a description that names only itself ends");
        let bare = Shape { types: [JsonType::Array].into_iter().collect(), ..Shape::default() };
        assert_eq!(
            check(&bare, &bare, &json!([1]), ""),
            Err("`/0` is an item its description does not describe".to_string()),
            "a description that leaves an array without its items parts at the first item"
        );
    }

    /// A read the corpus never answered has no description, and the derivation fails naming it.
    #[test]
    fn a_read_the_corpus_never_answered_fails_by_name() {
        let replies = Replies { of: [(GET_STATE, vec![json!({})])].into_iter().collect(), written: BTreeSet::new() };
        assert_eq!(described(&replies, 32).unwrap_err(), "no scenario of the corpus answers `get_project`, so it has no description");
    }

    /// A step that asks for the reads answers them of the document its calls left, where its calls end:
    /// at the first that fails, as on any run, so a call after it makes nothing.
    #[test]
    fn a_step_that_asks_for_the_reads_answers_them_of_the_document_it_left() {
        let comp = |name: &str| {
            format!(
                "[[scenario.step.call]]\nkind = \"request\"\nmethod = \"run\"\nparams = {{ steps = [{{ command = \"comp.new\", params = {{ name = \"{name}\" }} }}] }}\n"
            )
        };
        let fails = "[[scenario.step.call]]\nkind = \"request\"\nmethod = \"exec\"\nparams = { command = \"no.such\" }\n";
        let text = format!("[[scenario]]\nid = \"R\"\ntitle = \"r\"\nsides = \"plugin\"\n[[scenario.step]]\n{}{fails}{}", comp("Made"), comp("Never"));
        let corpus = Corpus::parse(&text).unwrap();
        let replies = gathered(&InProcess, &corpus, Path::new(".")).unwrap();
        let names: Vec<&str> = replies.of[&GET_PROJECT].iter().flat_map(|project| list(project, "items")).filter_map(|item| item["name"].as_str()).collect();
        assert_eq!(names, ["Made"]);
        assert!(replies.written.contains("Made") && replies.written.contains("Never"), "every text the calls write is the app's own");
    }

    /// A side that prints `said` for every step, as a step that answers no reads would.
    struct Says(&'static str);

    impl Side for Says {
        fn run(&self, _folder: &Path, _step: &Step) -> Result<Outcome, String> {
            Ok(Outcome { success: true, ended: "an answer".to_string(), stdout: self.0.to_string(), stderr: String::new() })
        }
    }

    /// A step that answers anything but the reads, such as a failure to start its app, fails the corpus's
    /// run, naming the scenario and what it answered.
    #[test]
    fn a_step_that_answers_no_reads_fails_naming_its_scenario() {
        let step = "[[scenario.step]]\n[[scenario.step.call]]\nkind = \"request\"\nmethod = \"info\"\n";
        let corpus = Corpus::parse(&format!("[[scenario]]\nid = \"R\"\ntitle = \"r\"\nsides = \"plugin\"\n{step}")).unwrap();
        let failed = gathered(&Says("{\"error\": \"no app\", \"kind\": \"Io\"}"), &corpus, Path::new(".")).unwrap_err();
        assert_eq!(failed, "R: a step answered `error`, no read");
        let failed = gathered(&Says("{\"get_state\": {}}"), &corpus, Path::new(".")).unwrap_err();
        assert_eq!(failed, "R: a step answered `get_state` with no list of replies");
        let failed = gathered(&Says("not JSON"), &corpus, Path::new(".")).unwrap_err();
        assert!(failed.starts_with("R: a step answered no reads (") && failed.ends_with("): not JSON"), "{failed}");
    }

    /// Every reply every read answered over the corpus fits the description the repository holds of it, and
    /// a recorded reply with a field renamed does not, naming the read and the field.
    #[test]
    fn every_reply_over_the_corpus_fits_its_description_and_a_renamed_field_does_not() {
        let replies = over_the_corpus();
        let (descriptions, _) = committed();
        let held = hold(&descriptions, replies).unwrap();
        assert!(held > 1000, "{held} replies held");
        let mut renamed = replies.clone();
        let reply = renamed.of.get_mut(&GET_LAYER).and_then(|answered| answered.first_mut()).and_then(Value::as_object_mut).unwrap();
        let properties = reply.remove("properties").unwrap();
        reply.insert("props".to_string(), properties);
        assert_eq!(hold(&descriptions, &renamed), Err("`get_layer`: `/props` is a field its description does not hold".to_string()));
    }

    /// Every read is described, in order; `get_project`'s items name their type in the corpus's words,
    /// `Composition` among them; `get_layer`'s tree is a recursive node, which its flat form is not; and the
    /// ids of the history's states and the match names of the properties are no words.
    #[test]
    fn every_read_is_described_with_the_words_of_an_item_and_the_tree() {
        let (descriptions, _) = committed();
        assert_eq!(descriptions.iter().map(|(read, _)| *read).collect::<Vec<_>>(), READS);
        let items = of(&descriptions, GET_PROJECT).fields["items"].items.as_deref().unwrap();
        assert!(items.fields["type"].words.iter().any(|word| word == "Composition"), "{:?}", items.fields["type"]);
        let tree = &of(&descriptions, GET_LAYER).fields["properties"];
        assert_eq!(tree.fields["children"].items.as_deref(), Some(&Shape { recursive: true, ..Shape::default() }));
        let flat = of(&descriptions, GET_LAYER_FLAT).fields["properties"].items.as_deref().unwrap();
        assert!(!flat.fields.contains_key("children") && !flat.recursive);
        let history = of(&descriptions, HISTORY).fields["states"].items.as_deref().unwrap();
        assert_eq!((history.fields["id"].words.len(), of(&descriptions, GET_PROPERTY).fields["match"].words.len()), (0, 0), "ids and names are no words");
    }

    /// The corpus run again describes the replies word for word as the repository's file does, with the
    /// bound it was written with: a description is a function of the pin, the corpus and the registry.
    #[test]
    fn the_corpus_run_again_describes_the_replies_as_the_repository_holds_them() {
        let (_, most) = committed();
        let file = Path::new(env!("CARGO_MANIFEST_DIR")).join("generated").join(FILE);
        let written = |replies: &Replies| render(&described(replies, most).unwrap(), most).unwrap();
        let again = written(&run_corpus().unwrap());
        assert!(again == written(over_the_corpus()), "two runs of the corpus describe the replies apart");
        assert!(again == std::fs::read_to_string(file).unwrap(), "the corpus describes the replies apart from the repository's file");
    }
}
