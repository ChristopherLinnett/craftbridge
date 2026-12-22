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
//! step's calls having ended where they end on any run, with the texts those calls wrote and the failure
//! that ended them, if one did ([`answered`]). A failure ends a step only where the corpus states that
//! refusal, and anywhere else fails the run. The reads are asked through the doors an app asks them
//! through, so each reply holds what a door adds to the engine's (the project's identity on `get_state`
//! and `get_project`): a tool through the app's MCP line and `jobs.list` through `exec`, for every
//! composition the project lists, every layer of each, and every property the layer's flat form lists
//! ([`walked`]). No read answers an error by design, so a read that fails fails the step.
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
//! key of the engine's commands offers, which name things (the match names of the properties) rather than
//! choose among the engine's words. How many words that is the effects codegen reads from the API surface,
//! which types the keys, and `cargo xtask generate` hands it to `--replies` (`--largest-enum`).

use crate::corpus::Scenario;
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

/// Every scenario of `scenarios` that runs on the plug-in, run on `side` to answer the reads after each step, each
/// in a folder of its own that holds its fixtures, read from `fixtures`. A scenario's folder is its place in the
/// corpus, never its id, which names it in a failure alone: an id is any text, `A/../B` and `B` among them, which
/// as paths would share a folder. A step whose call fails where the corpus states no refusal at that step fails
/// the run, as a read that fails does in the step itself ([`answered`]).
pub(crate) fn gathered<'a>(side: &dyn Side, scenarios: impl IntoIterator<Item = &'a Scenario>, fixtures: &Path) -> Result<Replies, String> {
    let scratch = tempfile::Builder::new().prefix("craftbridge-replies-").tempdir().map_err(|error| format!("cannot make a folder for the corpus: {error}"))?;
    let mut replies = Replies::default();
    for (place, scenario) in scenarios.into_iter().enumerate().filter(|(_, scenario)| scenario.sides.runs_plugin()) {
        let id = &scenario.id;
        let ran =
            crate::check::run_steps(side, false, scenario, &scratch.path().join(place.to_string()), fixtures).map_err(|error| format!("{id}: {error}"))?;
        let refusals = scenario.expected(crate::corpus::KIND);
        for (step, outcome) in ran.outputs.iter().enumerate() {
            let said = |what: &str| format!("{id}: step {step} {what}: {}", outcome.stdout.trim());
            let answered: Map<String, Value> = serde_json::from_str(&outcome.stdout).map_err(|error| said(&format!("answered no reads ({error})")))?;
            if let Some(refused) = answered.get(REFUSED).filter(|_| !refusals.contains_key(&step)) {
                return Err(format!("{id}: step {step}: a call failed where the corpus states no refusal: {refused}"));
            }
            let of = answered.get(REPLIES).and_then(Value::as_object).ok_or_else(|| said("answered no reads"))?;
            for (label, answers) in of {
                let read = READS.into_iter().find(|read| read.label() == *label).ok_or_else(|| said(&format!("answered `{label}`, no read")))?;
                let answers = answers.as_array().ok_or_else(|| said(&format!("answered `{label}` with no list of replies")))?;
                replies.of.entry(read).or_default().extend(answers.iter().cloned());
            }
            let written = answered.get(WRITTEN).and_then(Value::as_array).ok_or_else(|| said("answered no list of the texts its calls wrote"))?;
            let texts = written
                .iter()
                .map(|text| text.as_str().map(str::to_string).ok_or_else(|| said("answered a text its calls wrote that is no text")))
                .collect::<Result<Vec<String>, String>>()?;
            replies.written.extend(texts);
        }
    }
    Ok(replies)
}

/// The keys of what a step that asks for the reads prints ([`answered`]).
const REPLIES: &str = "replies";
const WRITTEN: &str = "written";
const REFUSED: &str = "refused";

/// What a step that asks for the reads prints: each read's replies of the document `app` holds, under its label;
/// every text the step's calls wrote, `sent` being what they handed the plug-in; and, when a call failed and
/// ended the step's calls there, as it does on any run, the failure. A read that fails fails the step, naming
/// the read and what it was given: no read answers an error by design, so a failed one would otherwise leave its
/// branch of the document undescribed and the description short of what the step left.
pub(crate) fn answered(app: &mut EffectCraftApp, sent: &[Value], refused: Option<Value>) -> Result<Value, String> {
    let mut written = BTreeSet::new();
    sent.iter().for_each(|value| texts(value, &mut written));
    let mut entries = vec![(REPLIES, asked(app)?), (WRITTEN, Value::Array(written.into_iter().map(Value::String).collect()))];
    entries.extend(refused.map(|refused| (REFUSED, refused)));
    Ok(Value::Object(entries.into_iter().map(|(key, value)| (key.to_string(), value)).collect()))
}

/// Every text `value` holds, into `written`, each as it was written: the step recorded what its calls sent as the
/// structured values the plug-in reads, a replay's commands and an MCP line's arguments among them, so no text is
/// read again as JSON. An object's keys are left out: they name parameters (`text`, `name`), which the engine's
/// registry gives, and as words of the app's they would strip those words from a reply's field.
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

/// What every read answers of the document `app` holds, through the door an app asks it through ([`walked`]).
fn asked(app: &mut EffectCraftApp) -> Result<Value, String> {
    walked(&mut |read, named| answer(app, read, named))
}

/// Every read of one document, each asked through `door` with what the reads before it answered, and each
/// read's replies under its label: the project, the editor's state, the history and the jobs, then each
/// composition, the items the project lists with their layers, each of its layers in both forms, and each
/// property the flat form lists. The first read that fails ends the walk with its failure, so a branch it
/// would have opened is never taken for an empty one; a list that is empty is a reply like any other.
fn walked(door: &mut dyn FnMut(Read, &[(&str, &Value)]) -> Result<Value, String>) -> Result<Value, String> {
    let mut of: BTreeMap<Read, Vec<Value>> = BTreeMap::new();
    let mut ask = |read: Read, named: &[(&str, &Value)]| -> Result<Value, String> {
        let reply = door(read, named)?;
        of.entry(read).or_default().push(reply.clone());
        Ok(reply)
    };
    let project = ask(GET_PROJECT, &[])?;
    for read in [GET_STATE, HISTORY, JOBS] {
        ask(read, &[])?;
    }
    for item in list(&project, GET_PROJECT, "items")?.iter().filter(|item| item.get("layers").is_some()) {
        let comp = member(item, GET_PROJECT, "id")?;
        let layers = ask(GET_COMP, &[("comp", comp)])?;
        for layer in list(&layers, GET_COMP, "layers")? {
            let layer = member(layer, GET_COMP, "id")?;
            ask(GET_LAYER, &[("comp", comp), ("layer", layer)])?;
            let flat = ask(GET_LAYER_FLAT, &[("comp", comp), ("layer", layer)])?;
            for property in list(&flat, GET_LAYER_FLAT, "properties")? {
                ask(GET_PROPERTY, &[("comp", comp), ("layer", layer), ("path", member(property, GET_LAYER_FLAT, "path")?)])?;
            }
        }
    }
    Ok(Value::Object(of.into_iter().map(|(read, replies)| (read.label(), Value::Array(replies))).collect()))
}

/// The entries of the list under `key` in a reply of `read`, which the walk goes on through: a reply without
/// it fails the walk, since taking it for an empty list would leave what lies under it unread.
fn list<'a>(reply: &'a Value, read: Read, key: &str) -> Result<&'a [Value], String> {
    reply.get(key).and_then(Value::as_array).map(Vec::as_slice).ok_or_else(|| format!("a reply of `{}` holds no list `{key}`: {reply}", read.label()))
}

/// The `key` of an entry of a list a reply of `read` holds, which names what the walk reads next.
fn member<'a>(entry: &'a Value, read: Read, key: &str) -> Result<&'a Value, String> {
    entry.get(key).ok_or_else(|| format!("an entry of a reply of `{}` holds no `{key}`: {entry}", read.label()))
}

/// What `read` answers given the arguments `named` and those of its form, through the door an app asks it
/// through; its failure names the read and the arguments.
fn answer(app: &mut EffectCraftApp, read: Read, named: &[(&str, &Value)]) -> Result<Value, String> {
    let mut arguments = read.arguments();
    arguments.extend(named.iter().map(|(name, value)| ((*name).to_string(), (*value).clone())));
    let arguments = Value::Object(arguments);
    let failed = |why: String| format!("the read `{}` of {arguments} failed: {why}", read.label());
    if !read.tool {
        return app.request("exec", document([("command", Value::from(read.name)), ("params", arguments.clone())])).map_err(|error| failed(error.to_string()));
    }
    let call = document([("name", Value::from(read.name)), ("arguments", arguments.clone())]);
    let line = document([("jsonrpc", Value::from("2.0")), ("id", Value::from(1)), ("method", Value::from("tools/call")), ("params", call)]);
    let reply = app.mcp(&line.to_string()).ok_or_else(|| failed("the MCP line answered nothing".to_string()))?;
    let reply: Value = serde_json::from_str(&reply).map_err(|error| failed(format!("its answer is no JSON ({error}): {reply}")))?;
    let text = reply.pointer("/result/content/0/text").and_then(Value::as_str).ok_or_else(|| failed(format!("its answer holds no text: {reply}")))?;
    if reply.pointer("/result/isError") != Some(&Value::Bool(false)) {
        return Err(failed(text.to_string()));
    }
    serde_json::from_str(text).map_err(|error| failed(format!("its text is no JSON ({error}): {text}")))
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
                let (mut nested, mut earlier) = (Vec::new(), Vec::new());
                for (name, value) in fields {
                    if is_id(name) {
                        self.entries.get_or_insert_default().observe(value);
                        continue;
                    }
                    let field = self.fields.entry(name.clone()).or_default();
                    field.held += 1;
                    if !field.recursive && nests(name, value) {
                        // The items the field held before it was seen to nest are nodes of the tree as much as
                        // every item after, which this tally takes as its own: they join it, whatever the order
                        // the replies came in.
                        field.recursive = true;
                        earlier.extend(field.items.take());
                    }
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
                earlier.into_iter().for_each(|tally| self.absorb(*tally));
            }
            _ => {}
        }
    }

    /// Take in what `other` saw at a place this tally stands for: the items a field held before it was seen to
    /// nest, each a node of the tree this tally describes.
    fn absorb(&mut self, other: Tally) {
        self.types.extend(other.types);
        self.texts.extend(other.texts);
        self.objects += other.objects;
        self.held += other.held;
        self.listed |= other.listed;
        self.repeated |= other.repeated;
        self.recursive |= other.recursive;
        for (name, field) in other.fields {
            self.fields.entry(name).or_default().absorb(field);
        }
        for (mine, theirs) in [(&mut self.entries, other.entries), (&mut self.items, other.items)] {
            if let Some(theirs) = theirs {
                mine.get_or_insert_default().absorb(*theirs);
            }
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
    use crate::corpus::{Corpus, Step};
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

    /// The repository's corpus, the scenarios one process can make again, run once in this process for every test
    /// that reads it.
    fn over_the_corpus() -> &'static Replies {
        static MADE: std::sync::OnceLock<Replies> = std::sync::OnceLock::new();
        MADE.get_or_init(|| run_corpus().unwrap())
    }

    /// Whether every step of `scenario` can be made in this process, on any machine, as often as the tests make
    /// it: none asks for the GPU, which a machine with no GPU adapter cannot give, and none hands the app a
    /// plug-in folder, whose plug-ins stay registered in the process that loaded them. The whole corpus runs in
    /// `tests/replies.rs`, each step a process of its own, as `--replies` runs it.
    fn made_again_in_one_process(scenario: &Scenario) -> bool {
        scenario.steps.iter().all(|step| !step.host.gpu && step.host.plugins.is_none())
    }

    /// The replies of the repository's corpus, the scenarios one process can make again.
    fn run_corpus() -> Result<Replies, String> {
        let file = crate::default_corpus();
        let corpus = Corpus::parse(&std::fs::read_to_string(&file).map_err(|error| error.to_string())?)?;
        gathered(&InProcess, corpus.scenarios.iter().filter(|scenario| made_again_in_one_process(scenario)), file.parent().unwrap())
    }

    /// The corpus a test writes, which must parse.
    fn corpus_of(text: &str) -> Corpus {
        Corpus::parse(text).unwrap()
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

    /// A field that is a plain list in an early reply and the recursive node in a later one keeps the items it
    /// held before: they are nodes of the tree, and a reply like the early one fits the description.
    #[test]
    fn a_list_seen_before_it_nests_keeps_its_items_in_the_node() {
        let shallow = json!({"properties": {"children": [{"kind": "leaf", "only": 1}]}});
        let deep = json!({"properties": {"children": [{"kind": "group", "children": [{"kind": "leaf"}]}]}});
        let shape = shape_of(&[shallow.clone(), deep.clone()], &[], 32);
        let node = &shape.fields["properties"];
        assert_eq!(node.fields["children"].items.as_deref(), Some(&Shape { recursive: true, ..Shape::default() }));
        assert_eq!(node.fields.get("only").map(|only| (only.types.clone(), only.optional)), Some(([JsonType::Number].into(), true)), "{node:?}");
        for reply in [&shallow, &deep] {
            assert_eq!(check(&shape, &shape, reply, ""), Ok(()), "{reply}");
        }
        assert_eq!(shape, shape_of(&[deep, shallow], &[], 32), "the order of the replies changes nothing");
    }

    /// The corpus with one scenario whose one step makes `calls`, and `expects` after it.
    fn one_step(calls: &str, expects: &str) -> Corpus {
        corpus_of(&format!("[[scenario]]\nid = \"R\"\ntitle = \"r\"\nsides = \"plugin\"\n[[scenario.step]]\n{calls}{expects}"))
    }

    /// A call of `run` that makes a composition named `name`.
    fn comp(name: &str) -> String {
        format!(
            "[[scenario.step.call]]\nkind = \"request\"\nmethod = \"run\"\nparams = {{ steps = [{{ command = \"comp.new\", params = {{ name = \"{name}\" }} }}] }}\n"
        )
    }

    /// The names of the items each `get_project` reply lists.
    fn names(replies: &Replies) -> Vec<&str> {
        replies.of[&GET_PROJECT].iter().flat_map(|project| list(project, GET_PROJECT, "items").unwrap()).filter_map(|item| item["name"].as_str()).collect()
    }

    /// A step whose call fails where the corpus states that refusal (an expectation of `/kind` at the step)
    /// answers the reads of the document its calls left, which end at the failure as on any run; where the
    /// corpus states none, the failure fails the run, naming the scenario, the step and the failure.
    #[test]
    fn a_failed_call_ends_a_reads_step_where_the_corpus_states_it_and_fails_the_run_where_not() {
        let fails = "[[scenario.step.call]]\nkind = \"request\"\nmethod = \"exec\"\nparams = { command = \"no.such\" }\n";
        let calls = format!("{}{fails}{}", comp("Made"), comp("Never"));
        let stated = "[[scenario.expect]]\nstep = 0\npointer = \"/kind\"\nequals = \"InvalidParams\"\n";
        let replies = gathered(&InProcess, &one_step(&calls, stated).scenarios, Path::new(".")).unwrap();
        assert_eq!(names(&replies), ["Made"]);
        assert!(replies.written.contains("Made") && replies.written.contains("no.such"), "the texts the calls made wrote are the app's own");
        assert!(!replies.written.contains("Never"), "a call the step never made wrote nothing");
        let failed = gathered(&InProcess, &one_step(&calls, "").scenarios, Path::new(".")).unwrap_err();
        assert!(failed.starts_with("R: step 0: a call failed where the corpus states no refusal: {\"error\":"), "{failed}");
        // A refusal the corpus states at another step vouches for that step alone: the failed step states none,
        // however many refusals the scenario states elsewhere.
        let apart = corpus_of(&format!(
            "[[scenario]]\nid = \"R\"\ntitle = \"r\"\nsides = \"plugin\"\n[[scenario.step]]\n{calls}\n[[scenario.step]]\n{}[[scenario.expect]]\nstep = 1\npointer = \"/kind\"\nequals = \"InvalidParams\"\n",
            comp("Second")
        ));
        let elsewhere = gathered(&InProcess, &apart.scenarios, Path::new(".")).unwrap_err();
        assert!(elsewhere.starts_with("R: step 0: a call failed where the corpus states no refusal:"), "{elsewhere}");
    }

    /// The texts an app wrote are its own whatever carried them, read as the plug-in reads them to run them: a
    /// replay script read from a file, as the replay reads its lines (past a byte order mark, beside a line that is
    /// no JSON), and lines of MCP, as the door reads them, a command's parameters given as JSON text among them.
    #[test]
    fn the_texts_an_app_writes_through_mcp_and_through_a_file_are_its_own() {
        let folder = tempfile::tempdir().unwrap();
        let script = "\u{feff}{\"command\": \"comp.new\", \"params\": {\"name\": \"Filed\"}}\nnot json\n";
        std::fs::write(folder.path().join("script.jsonl"), script).unwrap();
        let line = r#"{"jsonrpc":"2.0","id":1,"method":"tools/call","params":{"name":"execute_command","arguments":{"command":"comp.new","params":{"name":"Lined"}}}}"#;
        let texted = r#"{"jsonrpc":"2.0","id":2,"method":"tools/call","params":{"name":"execute_command","arguments":{"command":"comp.new","params":"{\"name\": \"Texted\"}"}}}"#;
        let steps = format!(
            "[[scenario.fixture]]\nfrom = \"script.jsonl\"\nto = \"script.jsonl\"\n[[scenario.step]]\n[[scenario.step.call]]\nkind = \"request\"\nmethod = \"replay\"\nfiles = {{ script = \"script.jsonl\" }}\n[[scenario.step]]\nstdin = ['{line}', '{texted}']\n[[scenario.step.call]]\nkind = \"mcp\"\n"
        );
        let corpus = corpus_of(&format!("[[scenario]]\nid = \"R\"\ntitle = \"r\"\nsides = \"plugin\"\n{steps}"));
        let replies = gathered(&InProcess, &corpus.scenarios, folder.path()).unwrap();
        assert_eq!(names(&replies), ["Filed", "Lined", "Texted"], "each step made its compositions");
        for kept in ["Filed", "Lined", "Texted"] {
            assert!(replies.written.contains(kept), "`{kept}` is the app's text: {:?}", replies.written);
        }
    }

    /// A text counts as it was written, and is never read again as JSON: what the plug-in reads out of a text it
    /// is handed, the step records as the values the plug-in reads. An object's keys name parameters and are no
    /// text an app wrote.
    #[test]
    fn a_text_counts_as_it_was_written_and_is_never_read_again_as_json() {
        let mut written = BTreeSet::new();
        texts(&json!(["{\"name\": \"Inside\"}", {"text": "Hello", "params": {"name": "Deep"}}]), &mut written);
        assert_eq!(written, BTreeSet::from(["{\"name\": \"Inside\"}", "Hello", "Deep"].map(String::from)));
    }

    /// The reads go from the project down to each property: a list that is empty is a reply, and a read that
    /// fails ends the walk with its own failure, so the composition it would have opened is never read as one
    /// with no layers.
    #[test]
    fn a_read_that_fails_ends_the_walk_and_an_empty_list_is_a_reply() {
        let project = json!({"items": [{"id": 1, "layers": 0}, {"id": 2}]});
        let walk = |comp: Result<Value, String>| {
            let mut asked = Vec::new();
            let walk = walked(&mut |read, _| {
                asked.push(read.label());
                match read {
                    GET_PROJECT => Ok(project.clone()),
                    GET_COMP => comp.clone(),
                    _ => Ok(json!({})),
                }
            });
            (walk, asked)
        };
        let (empty, asked) = walk(Ok(json!({"layers": []})));
        assert_eq!(empty.unwrap()["get_comp"], json!([{"layers": []}]), "the composition alone: an item with no layers is no composition");
        assert_eq!(asked, ["get_project", "get_state", "history", "jobs.list", "get_comp"]);
        let (failed, asked) = walk(Err("no composition 1".to_string()));
        assert_eq!(failed, Err("no composition 1".to_string()));
        assert_eq!(asked.last().map(String::as_str), Some("get_comp"), "nothing is read past the read that failed");
        let (unlisted, _) = walk(Ok(json!({"layer": []})));
        assert_eq!(unlisted, Err("a reply of `get_comp` holds no list `layers`: {\"layer\":[]}".to_string()), "a list gone is no empty list");
        let (unnamed, _) = walk(Ok(json!({"layers": [{"name": "Bg"}]})));
        assert_eq!(unnamed, Err("an entry of a reply of `get_comp` holds no `id`: {\"name\":\"Bg\"}".to_string()));
    }

    /// A read the door refuses fails with the door's words, naming the read and what it was given.
    #[test]
    fn a_read_the_door_refuses_names_the_read_and_what_it_was_given() {
        let folder = tempfile::tempdir().unwrap();
        let folders = crate::host::folders(folder.path(), folder.path().join(".config"), &crate::corpus::Host::default());
        let mut app = EffectCraftApp::new(&folders).unwrap();
        let failed = answer(&mut app, GET_COMP, &[("comp", &Value::from(9))]).unwrap_err();
        assert_eq!(failed, "the read `get_comp` of {\"comp\":9} failed: no composition 9", "the door's own words");
        assert!(answer(&mut app, JOBS, &[]).is_ok_and(|jobs| jobs.get("running").is_some()), "a command's read through `exec`");
    }

    /// A side that records the folder of every step it is handed and answers the reads of nothing.
    struct Records(std::cell::RefCell<Vec<std::path::PathBuf>>);

    impl Side for Records {
        fn run(&self, folder: &Path, _step: &Step) -> Result<Outcome, String> {
            self.0.borrow_mut().push(folder.to_path_buf());
            let stdout = json!({"replies": {}, "written": []}).to_string();
            Ok(Outcome { success: true, ended: "an answer".to_string(), stdout, stderr: String::new() })
        }
    }

    /// A scenario's folder is its place in the corpus, never its id: `A/../B` and `B` would share one as
    /// paths, and an absolute id would leave the run's own folder.
    #[test]
    fn each_scenario_runs_in_a_folder_of_its_own_whatever_its_id() {
        let scenario = |id: &str| format!("[[scenario]]\nid = \"{id}\"\ntitle = \"t\"\nsides = \"plugin\"\n[[scenario.step]]\n{}", comp("C"));
        let corpus = corpus_of(&["A/../B", "B", "/abs"].map(scenario).concat());
        let side = Records(std::cell::RefCell::new(Vec::new()));
        gathered(&side, &corpus.scenarios, Path::new(".")).unwrap();
        let folders = side.0.into_inner();
        let parent = folders.first().and_then(|folder| folder.parent()).unwrap();
        assert_eq!(folders.iter().collect::<BTreeSet<_>>().len(), 3, "{folders:?}");
        assert!(folders.iter().all(|folder| folder.parent() == Some(parent) && !folder.starts_with("/abs")), "{folders:?}");
    }

    /// A side that prints `said` for every step, as a step that answers no reads would.
    struct Says(&'static str);

    impl Side for Says {
        fn run(&self, _folder: &Path, _step: &Step) -> Result<Outcome, String> {
            Ok(Outcome { success: true, ended: "an answer".to_string(), stdout: self.0.to_string(), stderr: String::new() })
        }
    }

    /// A step that answers anything but the reads, such as a failure to start its app, fails the corpus's
    /// run, naming the scenario, the step and what it answered.
    #[test]
    fn a_step_that_answers_no_reads_fails_naming_its_scenario() {
        let corpus = one_step("[[scenario.step.call]]\nkind = \"request\"\nmethod = \"info\"\n", "");
        let failed = |said: &'static str| gathered(&Says(said), &corpus.scenarios, Path::new(".")).unwrap_err();
        let no_app = "{\"error\": \"no app\", \"kind\": \"Io\"}";
        assert_eq!(failed(no_app), format!("R: step 0 answered no reads: {no_app}"));
        let unknown = "{\"replies\": {\"error\": []}, \"written\": []}";
        assert_eq!(failed(unknown), format!("R: step 0 answered `error`, no read: {unknown}"));
        let unlisted = "{\"replies\": {\"get_state\": {}}, \"written\": []}";
        assert_eq!(failed(unlisted), format!("R: step 0 answered `get_state` with no list of replies: {unlisted}"));
        let unwritten = "{\"replies\": {}}";
        assert_eq!(failed(unwritten), format!("R: step 0 answered no list of the texts its calls wrote: {unwritten}"));
        let not_text = "{\"replies\": {}, \"written\": [1]}";
        assert_eq!(failed(not_text), format!("R: step 0 answered a text its calls wrote that is no text: {not_text}"));
        let text = failed("not JSON");
        assert!(text.starts_with("R: step 0 answered no reads (") && text.ends_with("): not JSON"), "{text}");
    }

    /// Every reply every read answered over the corpus, of the scenarios one process can make again, fits the
    /// description the repository holds of it, and a recorded reply with a field renamed does not, naming the
    /// read and the field: what every machine can check, a hosted Linux runner's among them.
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
}
