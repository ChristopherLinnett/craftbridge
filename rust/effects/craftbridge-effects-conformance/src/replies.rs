//! The replies of the reads an app makes of the document — the tools `get_state`, `get_project`,
//! `get_comp`, `get_layer` (its tree and its `flat` form), `get_property` and `history`, and the command
//! `jobs.list` — described from what they answer over the corpus, and written as generated data
//! (`--replies`, which `cargo xtask generate` runs): a [`Shape`] for each read. The model of a description —
//! [`Shape`], [`JsonType`], their file ([`craftbridge_read_replies::Descriptions`]), its reading and its
//! writing — is defined once in `craftbridge-read-replies`, which the effects codegen takes too: neither tool
//! may depend on the other, and they meet in that one definition, so no description can stand two ways.
//!
//! The descriptions are read by running the reads, never from EffectCraft's sources, and the corpus is run
//! for them as it is run to be checked: each scenario that runs on the plug-in goes through
//! [`crate::check::run_steps`] on the plug-in's side, in a folder of its own with its fixtures, each step a
//! process of its own made by [`crate::host::run`], every call made as the step writes it, and each step
//! prints what it prints on any run. A plan that asks for the reads ([`crate::host::Plan::reads`]) also
//! records, beside the step's folder and never in place of its output, what the eight reads answer of the
//! document the step left, the step's calls having ended where they end on any run, with the texts those
//! calls wrote ([`record`]). Each scenario's outputs are then held to what the scenario states of them by
//! the checks the conformance stage makes of a side ([`crate::check::unheld`]): a step that parts from its
//! scenario fails the run, in the checker's words, and no reads of it are described. The reads are asked
//! through the doors an app asks them through, so each reply holds what a door adds to the engine's (the
//! project's identity on `get_state` and `get_project`): a tool through the app's MCP line and `jobs.list`
//! through `exec`, for every composition the project lists, every layer of each, whose tree is read whole and
//! cut at its first groups, and every property the layer's flat form lists ([`walked`]). No read answers an
//! error by design, so a read that fails fails the step. The background tasks a step leaves under way are held
//! so until its reads are recorded ([`crate::under_way`]), so `jobs.list` lists them as running on every run.
//!
//! A step that asks for the GPU needs a machine that gives one: the corpus is described where every step can
//! be made, the hosted macOS job, whose `generated` stage makes `read-replies.json` again and fails on a file
//! that parts from it. On a machine with no GPU, `--replies` writes nothing and ends with its own status
//! ([`lacking_the_gpu`]), and `cargo xtask generate` keeps the file the repository holds.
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
//! choose among the engine's words. How many words that is the effects codegen reads from the engine's
//! registry, typing its keys as the API surface does, and `cargo xtask generate` hands it to `--replies`
//! (`--largest-enum`), before it writes the surface, which carries the descriptions.

use crate::corpus::Scenario;
use crate::host::document;
use crate::oracle::Side;
use craftbridge_core::CraftApp;
use craftbridge_core::gpu::GpuDevice;
use craftbridge_effects::EffectCraftApp;
pub(crate) use craftbridge_read_replies::FILE_NAME;
use craftbridge_read_replies::{Descriptions, Door, Entry, JsonType, Shape};
use serde_json::{Map, Value};
use std::collections::{BTreeMap, BTreeSet};
use std::io::Write;
use std::path::{Path, PathBuf};

/// The flag that makes the runner write the descriptions, given the folder to write them into.
pub(crate) const FLAG: &str = "--replies";

/// The flag that gives the most words an enum key of the engine's registry offers, which [`FLAG`] needs.
pub(crate) const LARGEST_ENUM: &str = "--largest-enum";

/// The flag that holds every reply [`FLAG`] gathers to the descriptions in a file it names ([`held_to`]) before
/// any is written: what a check of the whole corpus asks, the repository's own file being the one it names.
pub(crate) const HOLD: &str = "--hold";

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

/// Every scenario of `scenarios` that runs on the plug-in, run on `side` with each step recording the reads of the
/// document it left, each in a folder of its own that holds its fixtures, read from `fixtures`. A scenario's
/// folder is its place in the corpus, never its id, which names it in a failure alone: an id is any text,
/// `A/../B` and `B` among them, which as paths would share a folder. Each scenario's outputs are held to what it
/// states of them as the conformance stage holds a side's ([`crate::check::unheld`]) before any of its reads is
/// taken: a refusal of another kind than the one stated, a stated refusal that never came, a failure a
/// step answers in its reply, as a replay's report or an MCP reply does, where the scenario states success,
/// and a failure the scenario states nothing of at all, refusal or answered inside the reply, each fails the
/// run, and so does a step whose reads find another number of background tasks running than it says it leaves under
/// way ([`as_many_running`]).
pub(crate) fn gathered<'a>(side: &dyn Side, scenarios: impl IntoIterator<Item = &'a Scenario>, fixtures: &Path) -> Result<Replies, String> {
    let scratch = tempfile::Builder::new().prefix("craftbridge-replies-").tempdir().map_err(|error| format!("cannot make a folder for the corpus: {error}"))?;
    let mut replies = Replies::default();
    for (place, scenario) in scenarios.into_iter().enumerate().filter(|(_, scenario)| scenario.sides.runs_plugin()) {
        let id = &scenario.id;
        let folder = scratch.path().join(place.to_string());
        let ran = crate::check::run_steps(side, false, scenario, &folder, fixtures).map_err(|error| format!("{id}: {error}"))?;
        let unheld = crate::check::unheld(scenario, &ran);
        if !unheld.is_empty() {
            return Err(format!("{id}: {}", unheld.join("; ")));
        }
        let recorded = recorded(&beside(&folder)).map_err(|error| format!("{id}: {error}"))?;
        if recorded.len() != ran.outputs.len() {
            return Err(format!("{id}: each step records the reads once, and {} ran where {} recorded them", ran.outputs.len(), recorded.len()));
        }
        for (step, (line, says)) in recorded.iter().zip(scenario.steps.iter().map(|step| step.under_way)).enumerate() {
            let said = |what: &str| format!("{id}: step {step} {what}: {}", line.trim());
            let answered: Map<String, Value> = serde_json::from_str(line).map_err(|error| said(&format!("recorded no reads ({error})")))?;
            let of = answered.get(REPLIES).and_then(Value::as_object).ok_or_else(|| said("recorded no reads"))?;
            for (label, answers) in of {
                let read = READS.into_iter().find(|read| read.label() == *label).ok_or_else(|| said(&format!("recorded `{label}`, no read")))?;
                let answers = answers.as_array().ok_or_else(|| said(&format!("recorded `{label}` with no list of replies")))?;
                if read == JOBS {
                    answers.iter().try_for_each(|jobs| as_many_running(jobs, says)).map_err(|error| format!("{id}: step {step}: {error}"))?;
                }
                replies.of.entry(read).or_default().extend(answers.iter().cloned());
            }
            let written = answered.get(WRITTEN).and_then(Value::as_array).ok_or_else(|| said("recorded no list of the texts its calls wrote"))?;
            let texts = written
                .iter()
                .map(|text| text.as_str().map(str::to_string).ok_or_else(|| said("recorded a text its calls wrote that is no text")))
                .collect::<Result<Vec<String>, String>>()?;
            replies.written.extend(texts);
        }
    }
    Ok(replies)
}

/// Holds a reply of [`JOBS`] to `says`, how many background tasks its step says it leaves under way: only those were
/// held as the reads were made ([`crate::under_way`]). What another answers of itself while it runs is where the
/// machine's speed left it, and no description may come from that.
fn as_many_running(jobs: &Value, says: usize) -> Result<(), String> {
    let running = list(jobs, JOBS, "running")?.len();
    if running == says {
        return Ok(());
    }
    Err(format!("the step says {says} for the background tasks it leaves under way, and its reads found {running} running: {jobs}"))
}

/// The keys of what a step that asks for the reads records ([`record`]).
const REPLIES: &str = "replies";
const WRITTEN: &str = "written";

/// The file the steps of the scenario run in `folder` record the reads in, one line a step in the order they
/// run: beside the folder and outside it, so no rule of the scenario's folder and no call of a step meets it.
pub(crate) fn beside(folder: &Path) -> PathBuf {
    let mut file = folder.as_os_str().to_owned();
    file.push(".reads");
    PathBuf::from(file)
}

/// What the reads answer of the document `app` holds, added to `file` as a line of its own: each read's replies,
/// under its label, and every text the step's calls wrote, `sent` being what they handed the plug-in. A read that
/// fails fails the step, naming the read and what it was given: no read answers an error by design, so a failed
/// one would otherwise leave its branch of the document undescribed and the description short of what the step
/// left.
pub(crate) fn record(app: &mut EffectCraftApp, sent: &[Value], file: &Path) -> Result<(), String> {
    let mut written = BTreeSet::new();
    sent.iter().for_each(|value| texts(value, &mut written));
    let entries = [(REPLIES, asked(app)?), (WRITTEN, Value::Array(written.into_iter().map(Value::String).collect()))];
    let line = Value::Object(entries.into_iter().map(|(key, value)| (key.to_string(), value)).collect());
    let mut to = std::fs::OpenOptions::new().create(true).append(true).open(file).map_err(|error| format!("cannot open {}: {error}", file.display()))?;
    writeln!(to, "{line}").map_err(|error| format!("cannot write {}: {error}", file.display()))
}

/// The lines the steps of one scenario recorded in `file` ([`record`]): none where no step recorded any.
fn recorded(file: &Path) -> Result<Vec<String>, String> {
    match std::fs::read_to_string(file) {
        Ok(text) => Ok(text.lines().map(str::to_string).collect()),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(Vec::new()),
        Err(error) => Err(format!("cannot read {}: {error}", file.display())),
    }
}

/// The first step of `scenarios` that runs on the plug-in and asks for the GPU, named by its scenario, with the
/// device `gpu` gives when that device holds none: a corpus with such a step cannot be described on this machine,
/// where the step would fail. `gpu` is asked only when a step asks for the GPU.
pub(crate) fn lacking_the_gpu<'a>(scenarios: impl IntoIterator<Item = &'a Scenario>, gpu: impl FnOnce() -> GpuDevice) -> Option<String> {
    let asks = |scenario: &&Scenario| scenario.sides.runs_plugin() && scenario.steps.iter().any(|step| step.host.gpu);
    let scenario = scenarios.into_iter().find(asks)?;
    let gpu = gpu();
    gpu.parts().is_none().then(|| format!("{} asks for the GPU, and this machine gives none ({})", scenario.id, gpu.summary()))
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
/// composition, the items the project lists with their layers, each of its layers in both forms, the tree
/// read again to the depth of its first groups, whose nodes say that they are cut, and each property the flat
/// form lists. The first read that fails ends the walk with its failure, so a branch it would have opened is
/// never taken for an empty one; a list that is empty is a reply like any other.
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
            ask(GET_LAYER, &[("comp", comp), ("layer", layer), ("depth", &Value::from(1))])?;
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
    let file = Descriptions {
        largest_enum: Some(most),
        reads: descriptions
            .iter()
            .map(|(read, shape)| Entry {
                name: read.name.to_string(),
                kind: if read.tool { Door::Tool } else { Door::Command },
                arguments: read.arguments(),
                shape: shape.clone(),
            })
            .collect(),
    };
    craftbridge_read_replies::render(&file).map_err(|error| format!("cannot write the descriptions: {error}"))
}

/// The descriptions a file [`render`] wrote holds, each with its read, and the bound they were written with.
/// The file reads through the shared model ([`craftbridge_read_replies::parse`]), which refuses a key it does
/// not hold and so answers this reader exactly what its writer wrote.
pub(crate) fn parsed(text: &str) -> Result<(Vec<(Read, Shape)>, usize), String> {
    let file = craftbridge_read_replies::parse(text).map_err(|error| format!("the descriptions are no JSON: {error}"))?;
    let most = file.largest_enum.ok_or("no `largestEnum` is given")?;
    let described = file.reads.iter().map(|entry| {
        let read = READS
            .into_iter()
            .find(|read| read.name == entry.name && read.arguments() == entry.arguments)
            .ok_or_else(|| format!("{} `{}` of {} describes no read", entry.kind.word(), entry.name, Value::Object(entry.arguments.clone())))?;
        Ok((read, entry.shape.clone()))
    });
    Ok((described.collect::<Result<Vec<_>, String>>()?, most))
}

/// Hold every reply of `replies` to the descriptions in `file` ([`HOLD`]): how many were held, or the first
/// that parts from its description, naming the read and the place in the reply.
pub(crate) fn held_to(file: &Path, replies: &Replies) -> Result<usize, String> {
    let text = std::fs::read_to_string(file).map_err(|error| format!("cannot read {}: {error}", file.display()))?;
    let (descriptions, _) = parsed(&text).map_err(|error| format!("{}: {error}", file.display()))?;
    hold(&descriptions, replies)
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
        self.types.insert(type_of(value));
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

/// The JSON type a value is, as a description names it.
fn type_of(value: &Value) -> JsonType {
    match value {
        Value::Array(_) => JsonType::Array,
        Value::Bool(_) => JsonType::Boolean,
        Value::Null => JsonType::Null,
        Value::Number(_) => JsonType::Number,
        Value::Object(_) => JsonType::Object,
        Value::String(_) => JsonType::String,
    }
}

/// A JSON type as JSON Schema spells it, quoted as the file spells it.
fn spelt(kind: JsonType) -> String {
    format!("\"{}\"", kind.name())
}

/// Hold every reply of `replies` to the description of its read among `descriptions`; the first that
/// parts from it, naming the read and the place in the reply.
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
fn check(shape: &Shape, holder: &Shape, value: &Value, at: &str) -> Result<(), String> {
    if shape.recursive {
        return match holder.recursive {
            true => Err(format!("`{at}` is described as its holder again, and the holder is itself no object")),
            false => check(holder, holder, value, at),
        };
    }
    let kind = type_of(value);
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
fn pointer(at: &str, name: &str) -> String {
    format!("{at}/{}", crate::pointer::token(name))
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

    /// The repository's file of the descriptions.
    fn committed_file() -> PathBuf {
        Path::new(env!("CARGO_MANIFEST_DIR")).join("generated").join(craftbridge_read_replies::FILE_NAME)
    }

    /// The descriptions as the repository holds them, and the bound they were written with.
    fn committed() -> (Vec<(Read, Shape)>, usize) {
        parsed(&std::fs::read_to_string(committed_file()).unwrap()).unwrap()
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

    /// A call of a command the engine does not have, which it refuses as `InvalidParams`.
    const FAILS: &str = "[[scenario.step.call]]\nkind = \"request\"\nmethod = \"exec\"\nparams = { command = \"no.such\" }\n";

    /// An expectation that the output of `step` holds `equals`, a TOML value, at `pointer`.
    fn stated(step: usize, pointer: &str, equals: &str) -> String {
        format!("[[scenario.expect]]\nstep = {step}\npointer = \"{pointer}\"\nequals = {equals}\n")
    }

    /// A call that fails ends its step's calls where it ends them on any run: the step prints the failure, and the
    /// reads are of the document the calls before it left, whose texts alone are the app's.
    #[test]
    fn a_failed_call_ends_its_step_where_it_ends_on_any_run_and_the_reads_are_of_what_it_left() {
        let calls = format!("{}{FAILS}{}", comp("Made"), comp("Never"));
        let replies = gathered(&InProcess, &one_step(&calls, &stated(0, "/kind", "\"InvalidParams\"")).scenarios, Path::new(".")).unwrap();
        assert_eq!(names(&replies), ["Made"]);
        assert!(replies.written.contains("Made") && replies.written.contains("no.such"), "the texts the calls made wrote are the app's own");
        assert!(!replies.written.contains("Never"), "a call the step never made wrote nothing");
    }

    /// A step that refuses where its scenario states no refusal fails the run that gathers the reads, in the
    /// checker's own words, naming the scenario and the step — and no read of the corpus is described at all.
    /// Generation runs no comparison with the command line, nor with any other side: the step's answer is the
    /// only place a failure shows, so the corpus's silence about it is the defect, not something a later
    /// comparison is left to notice.
    #[test]
    fn an_unstated_refusal_fails_the_run_that_gathers_the_reads() {
        let failed = gathered(&InProcess, &one_step(&format!("{}{FAILS}", comp("Made")), "").scenarios, Path::new(".")).unwrap_err();
        assert!(failed.starts_with("R: step 0: the answer reports a failure the scenario states nothing of: {\"error\":"), "{failed}");
        assert!(failed.contains("\"kind\":\"InvalidParams\""), "{failed}");
        // The same call, stated, is the corpus's own: the run goes on and describes what the step left.
        gathered(&InProcess, &one_step(&format!("{}{FAILS}", comp("Made")), &stated(0, "/kind", "\"InvalidParams\"")).scenarios, Path::new("."))
            .expect("stated");
    }

    /// A call whose answer reports a failure ends its step there, as a refused call does, so the failure is the step's
    /// answer and the corpus's to state at that step: a replay whose script fails, and an MCP refusal, each before an
    /// `info` that would succeed.
    #[test]
    fn a_failure_an_earlier_call_answers_ends_its_step_and_is_the_corpus_s_to_state() {
        let folder = tempfile::tempdir().unwrap();
        std::fs::write(folder.path().join("fails.jsonl"), "{\"command\": \"comp.info\", \"params\": {\"comp\": \"nope\"}}\n").unwrap();
        let info = "[[scenario.step.call]]\nkind = \"request\"\nmethod = \"info\"\n";
        let replay = "[[scenario.step.call]]\nkind = \"request\"\nmethod = \"replay\"\nfiles = { script = \"fails.jsonl\" }\n";
        let fixture = "[[scenario.fixture]]\nfrom = \"fails.jsonl\"\nto = \"fails.jsonl\"\n";
        let corpus = |states: &str| {
            corpus_of(&format!("[[scenario]]\nid = \"R\"\ntitle = \"r\"\nsides = \"plugin\"\n{fixture}[[scenario.step]]\n{replay}{info}{states}"))
        };
        let unstated = gathered(&InProcess, &corpus("").scenarios, folder.path()).unwrap_err();
        assert!(unstated.starts_with("R: step 0: the answer reports a failure the scenario states nothing of: {\"first_failure\":"), "{unstated}");
        gathered(&InProcess, &corpus(&stated(0, "/first_failure/line", "1")).scenarios, folder.path()).expect("the replay's failure, stated at the step");
        let line = r#"{"jsonrpc":"2.0","id":1,"method":"tools/call","params":{"name":"execute_command","arguments":{"command":"no.such"}}}"#;
        let mcp = format!("stdin = ['{line}']\n[[scenario.step.call]]\nkind = \"mcp\"\n{info}");
        let refused = gathered(&InProcess, &one_step(&mcp, "").scenarios, Path::new(".")).unwrap_err();
        assert!(refused.starts_with("R: step 0: the answer reports a failure the scenario states nothing of: {\"id\":1,"), "{refused}");
        gathered(&InProcess, &one_step(&mcp, &stated(0, "/result/isError", "true")).scenarios, Path::new(".")).expect("the refusal, stated at the step");
    }

    /// A batch line's refused member is the corpus's to state, at the member's own fields: the MCP door answers a batch
    /// as one list, member by member.
    #[test]
    fn a_batch_line_s_refused_member_is_the_corpus_s_to_state_at_its_own_fields() {
        let batch = r#"[{"jsonrpc":"2.0","id":1,"method":"tools/call","params":{"name":"execute_command","arguments":{"command":"comp.new","params":{"name":"B"}}}},{"jsonrpc":"2.0","id":2,"method":"tools/call","params":{"name":"execute_command","arguments":{"command":"no.such"}}}]"#;
        let mcp = format!("stdin = ['{batch}']\n[[scenario.step.call]]\nkind = \"mcp\"\n");
        let unstated = gathered(&InProcess, &one_step(&mcp, "").scenarios, Path::new(".")).unwrap_err();
        assert!(unstated.starts_with("R: step 0: the answer reports a failure the scenario states nothing of: [{"), "{unstated}");
        let replies = gathered(&InProcess, &one_step(&mcp, &stated(0, "/1/result/isError", "true")).scenarios, Path::new(".")).unwrap();
        assert_eq!(names(&replies), ["B"], "the batch's first member made its composition");
    }

    /// A step that records the reads prints what it prints on any run, byte for byte, and its reads go beside its
    /// folder, a line for the step.
    #[test]
    fn a_step_that_records_the_reads_prints_what_it_prints_on_any_run() {
        let scratch = tempfile::tempdir().unwrap();
        let folder = scratch.path().join("0");
        std::fs::create_dir(&folder).unwrap();
        let corpus = one_step(&format!("{}{FAILS}", comp("Made")), "");
        let printed = |reads: bool| {
            let plan = crate::plugin::Plugin::plan(&folder, &corpus.scenarios[0].steps[0], reads).unwrap();
            crate::host::run(&plan, "", &folder, crate::oracle::config_folder(&folder)).unwrap()
        };
        let ordinary = printed(false);
        assert!(ordinary.contains("\"kind\":\"InvalidParams\""), "{ordinary}");
        assert_eq!(recorded(&beside(&folder)).unwrap().len(), 0, "a step of any other run records nothing");
        assert_eq!(printed(true), ordinary, "the reads sit beside the output, never in place of it");
        let lines = recorded(&beside(&folder)).unwrap();
        assert_eq!(lines.len(), 1, "{lines:?}");
        assert!(lines[0].starts_with("{\"replies\":{") && lines[0].contains("\"Made\""), "{}", lines[0]);
    }

    /// How the run over `corpus` fails, its fixtures read from `fixtures`.
    fn failure(corpus: &Corpus, fixtures: &Path) -> String {
        gathered(&InProcess, &corpus.scenarios, fixtures).unwrap_err()
    }

    /// A refusal of another kind than the one its scenario states fails the run, in the words of the checks the
    /// conformance stage makes of a side, naming the scenario and the step.
    #[test]
    fn a_refusal_of_another_kind_than_the_one_stated_fails_the_run() {
        let refused = failure(&one_step(FAILS, &stated(0, "/kind", "\"Unsupported\"")), Path::new("."));
        assert_eq!(refused, "R: step 0 /kind: found \"InvalidParams\", expected \"Unsupported\"");
    }

    /// A refusal its scenario states that never came fails the run, in the checks' words.
    #[test]
    fn a_stated_refusal_that_never_came_fails_the_run() {
        let missing = failure(&one_step(&comp("Fine"), &stated(0, "/kind", "\"InvalidParams\"")), Path::new("."));
        assert_eq!(missing, "R: step 0 /kind: the output has no such value");
    }

    /// A replay whose report answers a failure where its scenario states success fails the run, in the checks'
    /// words: the report is the step's output, as on any run.
    #[test]
    fn a_replay_that_reports_a_failure_where_success_is_stated_fails_the_run() {
        let folder = tempfile::tempdir().unwrap();
        std::fs::write(folder.path().join("fails.jsonl"), "{\"command\": \"comp.info\", \"params\": {\"comp\": \"nope\"}}\n").unwrap();
        let replay = "[[scenario.step.call]]\nkind = \"request\"\nmethod = \"replay\"\nfiles = { script = \"fails.jsonl\" }\n";
        let fixture = "[[scenario.fixture]]\nfrom = \"fails.jsonl\"\nto = \"fails.jsonl\"\n";
        let corpus = corpus_of(&format!(
            "[[scenario]]\nid = \"R\"\ntitle = \"r\"\nsides = \"plugin\"\n{fixture}[[scenario.step]]\n{replay}{}",
            stated(0, "/ok", "true")
        ));
        assert_eq!(failure(&corpus, folder.path()), "R: step 0 /ok: found false, expected true");
    }

    /// An MCP reply that answers a failed tool call where its scenario states success fails the run, in the
    /// checks' words: the reply is the step's output, as on any run.
    #[test]
    fn an_mcp_reply_that_reports_a_failure_where_success_is_stated_fails_the_run() {
        let line = r#"{"jsonrpc":"2.0","id":1,"method":"tools/call","params":{"name":"execute_command","arguments":{"command":"no.such"}}}"#;
        let mcp = format!("stdin = ['{line}']\n[[scenario.step.call]]\nkind = \"mcp\"\n");
        let replied = failure(&one_step(&mcp, &stated(0, "/result/isError", "false")), Path::new("."));
        assert_eq!(replied, "R: step 0 /result/isError: found true, expected false");
    }

    /// The failures the corpus records in a reply hold as it states them, and those steps are described: T18's
    /// MCP refusals of a script and T19's failing replay.
    #[test]
    fn the_corpus_s_failures_answered_in_a_reply_hold_and_their_steps_are_described() {
        assert_eq!(of_scenarios(&["T18", "T19"]).of[&GET_PROJECT].len(), 3, "a step of T18 and both of T19");
    }

    /// The scenarios of the repository's corpus named `ids`, each of which it holds.
    fn scenarios(ids: &[&str]) -> Vec<Scenario> {
        let corpus = Corpus::parse(&std::fs::read_to_string(crate::default_corpus()).unwrap()).unwrap();
        let chosen: Vec<Scenario> = corpus.scenarios.into_iter().filter(|scenario| ids.contains(&scenario.id.as_str())).collect();
        assert_eq!(chosen.len(), ids.len());
        chosen
    }

    /// The replies of the scenarios of the repository's corpus named `ids`.
    fn of_scenarios(ids: &[&str]) -> Replies {
        gathered(&InProcess, &scenarios(ids), crate::default_corpus().parent().unwrap()).unwrap()
    }

    /// The tasks T30 leaves under way are running as `jobs.list` is read, each held where it evaluates its first
    /// expression, so what they say of themselves is one thing on every run: the mask track has said how many frames
    /// it takes and done none, and the scene detection has not said.
    #[test]
    fn the_tasks_a_step_leaves_under_way_are_read_as_running_and_say_one_thing_on_every_run() {
        let track = json!({
            "id": "maskTrack", "kind": "maskTrack", "label": "Track Mask", "message": "",
            "done": 0, "total": 1, "fraction": 0.0, "running": true, "cancellable": true,
        });
        let detection = json!({
            "id": "task:1", "kind": "sceneDetect", "label": "Scene Edit Detection: Inner", "message": "",
            "done": 0, "total": 0, "fraction": null, "running": true, "cancellable": true,
        });
        assert_eq!(of_scenarios(&["T30"]).of[&JOBS], [json!({"running": [track, detection], "finished": []})]);
    }

    /// A step whose calls started tasks and whose next call fails, as its scenario states, is refused by what that call
    /// answered, and records nothing: its reads would find the mask track before or after it says how many frames it
    /// takes, by the machine's speed.
    #[test]
    fn a_failed_call_after_tasks_are_started_refuses_its_step_and_records_no_read() {
        let mut failing = one_step(FAILS, &stated(0, "/kind", "\"InvalidParams\"")).scenarios.remove(0);
        let left = scenarios(&["T30"]).remove(0).steps.remove(0);
        failing.steps[0].under_way = left.under_way;
        failing.steps[0].calls.splice(0..0, left.calls);
        let refused = gathered(&InProcess, [&failing], Path::new(".")).unwrap_err();
        let words = "the step says 2 for the background tasks it leaves under way, so none of its calls may fail, and one answered {\"error\":";
        assert!(refused.starts_with(&format!("R: step 0 (`2 calls`): {words}")), "{refused}");
        let scratch = tempfile::tempdir().unwrap();
        let folder = scratch.path().join("0");
        std::fs::create_dir(&folder).unwrap();
        assert!(InProcess.run(&folder, &failing.steps[0]).is_err());
        assert_eq!(recorded(&beside(&folder)).unwrap(), Vec::<String>::new());
    }

    /// The reads of a step are described only where they find as many tasks running as the step says it leaves under
    /// way: one it says nothing of was held nowhere, and one it says of that runs no more was let go too soon.
    #[test]
    fn reads_that_find_another_number_of_tasks_running_than_the_step_says_are_refused() {
        let reads = |jobs: &str| format!("{{\"replies\": {{\"jobs.list\": [{jobs}]}}, \"written\": []}}");
        let (one, none) = (r#"{"finished":[],"running":[{}]}"#, r#"{"finished":[],"running":[]}"#);
        let of = |says: usize, jobs: &str| {
            let mut corpus = one_step("[[scenario.step.call]]\nkind = \"request\"\nmethod = \"info\"\n", "");
            corpus.scenarios[0].steps[0].under_way = says;
            gathered(&Says(Some(&reads(jobs))), &corpus.scenarios, Path::new(".")).map(|replies| replies.of[&JOBS].len())
        };
        let refused = |says: usize, found: usize, jobs: &str| {
            format!("R: step 0: the step says {says} for the background tasks it leaves under way, and its reads found {found} running: {jobs}")
        };
        assert_eq!((of(0, one), of(1, none)), (Err(refused(0, 1, one)), Err(refused(1, 0, none))));
        assert_eq!((of(0, none), of(1, one)), (Ok(1), Ok(1)));
    }

    /// The texts an app wrote are its own whatever carried them, read as the plug-in reads them to run them: a
    /// replay script read from a file, as the replay reads its lines (past a byte order mark, beside a line that is
    /// no JSON), and lines of MCP, as the door reads them, a command's parameters given as JSON text among them.
    /// The script's failing line is stated of the step, as every failure a step answers in its reply is: the run
    /// that gathers the reads holds the step to its scenario, and would refuse the step for a failure it says
    /// nothing of.
    #[test]
    fn the_texts_an_app_writes_through_mcp_and_through_a_file_are_its_own() {
        let folder = tempfile::tempdir().unwrap();
        let script = "\u{feff}{\"command\": \"comp.new\", \"params\": {\"name\": \"Filed\"}}\nnot json\n";
        std::fs::write(folder.path().join("script.jsonl"), script).unwrap();
        let line = r#"{"jsonrpc":"2.0","id":1,"method":"tools/call","params":{"name":"execute_command","arguments":{"command":"comp.new","params":{"name":"Lined"}}}}"#;
        let texted = r#"{"jsonrpc":"2.0","id":2,"method":"tools/call","params":{"name":"execute_command","arguments":{"command":"comp.new","params":"{\"name\": \"Texted\"}"}}}"#;
        let steps = format!(
            "[[scenario.fixture]]\nfrom = \"script.jsonl\"\nto = \"script.jsonl\"\n[[scenario.step]]\n[[scenario.step.call]]\nkind = \"request\"\nmethod = \"replay\"\nfiles = {{ script = \"script.jsonl\" }}\n[[scenario.expect]]\nstep = 0\npointer = \"/first_failure/line\"\nequals = 2\n[[scenario.step]]\nstdin = ['{line}', '{texted}']\n[[scenario.step.call]]\nkind = \"mcp\"\n"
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

    /// A step's outcome that printed `stdout`, having recorded `reads` beside `folder` as a step records them.
    fn recording(folder: &Path, stdout: &str, reads: &str) -> Result<Outcome, String> {
        let mut file = std::fs::OpenOptions::new().create(true).append(true).open(beside(folder)).map_err(|error| error.to_string())?;
        writeln!(file, "{reads}").map_err(|error| error.to_string())?;
        Ok(Outcome { success: true, ended: "an answer".to_string(), stdout: stdout.to_string(), stderr: String::new() })
    }

    /// A side that records the folder of every step it is handed and the reads of nothing.
    struct Records(std::cell::RefCell<Vec<std::path::PathBuf>>);

    impl Side for Records {
        fn run(&self, folder: &Path, _step: &Step) -> Result<Outcome, String> {
            self.0.borrow_mut().push(folder.to_path_buf());
            recording(folder, "{}", &json!({"replies": {}, "written": []}).to_string())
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

    /// A side whose every step prints `{}` and records `reads`, or records nothing, as a step whose app could not
    /// be made does.
    struct Says<'a>(Option<&'a str>);

    impl Side for Says<'_> {
        fn run(&self, folder: &Path, _step: &Step) -> Result<Outcome, String> {
            match self.0 {
                Some(reads) => recording(folder, "{}", reads),
                None => Ok(Outcome { success: true, ended: "an answer".to_string(), stdout: "{}".to_string(), stderr: String::new() }),
            }
        }
    }

    /// A step that records anything but the reads, or records nothing, fails the corpus's run, naming the scenario,
    /// and the step and what it recorded where it recorded something.
    #[test]
    fn a_step_that_records_no_reads_fails_naming_its_scenario() {
        let corpus = one_step("[[scenario.step.call]]\nkind = \"request\"\nmethod = \"info\"\n", "");
        let failed = |reads: Option<&str>| gathered(&Says(reads), &corpus.scenarios, Path::new(".")).unwrap_err();
        assert_eq!(failed(None), "R: each step records the reads once, and 1 ran where 0 recorded them");
        let no_reads = "{\"error\": \"no app\", \"kind\": \"Io\"}";
        assert_eq!(failed(Some(no_reads)), format!("R: step 0 recorded no reads: {no_reads}"));
        let unknown = "{\"replies\": {\"error\": []}, \"written\": []}";
        assert_eq!(failed(Some(unknown)), format!("R: step 0 recorded `error`, no read: {unknown}"));
        let unlisted = "{\"replies\": {\"get_state\": {}}, \"written\": []}";
        assert_eq!(failed(Some(unlisted)), format!("R: step 0 recorded `get_state` with no list of replies: {unlisted}"));
        let unwritten = "{\"replies\": {}}";
        assert_eq!(failed(Some(unwritten)), format!("R: step 0 recorded no list of the texts its calls wrote: {unwritten}"));
        let not_text = "{\"replies\": {}, \"written\": [1]}";
        assert_eq!(failed(Some(not_text)), format!("R: step 0 recorded a text its calls wrote that is no text: {not_text}"));
        let text = failed(Some("not JSON"));
        assert!(text.starts_with("R: step 0 recorded no reads (") && text.ends_with("): not JSON"), "{text}");
    }

    /// A corpus that asks for the GPU is described only where the machine gives one: with the GPU made
    /// unavailable, as a machine with no adapter answers the request, the first scenario that asks for it is
    /// named, and a corpus that asks for none is described without the machine being asked.
    #[test]
    fn a_corpus_that_asks_for_the_gpu_is_described_only_where_the_machine_gives_one() {
        let corpus = Corpus::parse(&std::fs::read_to_string(crate::default_corpus()).unwrap()).unwrap();
        let lacking = lacking_the_gpu(&corpus.scenarios, || GpuDevice::request(craftbridge_core::gpu::GpuChoice::CpuOnly)).unwrap();
        assert!(lacking.starts_with("T8 asks for the GPU, and this machine gives none ("), "{lacking}");
        let asked = std::cell::Cell::new(false);
        let gpu_free = corpus.scenarios.iter().filter(|scenario| made_again_in_one_process(scenario));
        let none = lacking_the_gpu(gpu_free, || {
            asked.set(true);
            GpuDevice::request(craftbridge_core::gpu::GpuChoice::CpuOnly)
        });
        assert_eq!((none, asked.get()), (None, false));
    }

    /// The descriptions read back from the file they were written to are the descriptions written, each with
    /// its read, and the bound.
    #[test]
    fn the_descriptions_read_back_from_their_file_are_those_written() {
        let (descriptions, most) = committed();
        let text = render(&descriptions, most).unwrap();
        assert_eq!(text, std::fs::read_to_string(committed_file()).unwrap(), "the repository's file is as it is written");
        assert_eq!(parsed(&text).unwrap(), (descriptions, most));
        assert_eq!(
            parsed("{\"largestEnum\": 3, \"reads\": [{\"name\": \"get_nothing\", \"kind\": \"tool\", \"shape\": {}}]}").unwrap_err(),
            "tool `get_nothing` of {} describes no read"
        );
    }

    /// What only a document an editor left mid-edit, or a task under way, answers is described as the engine answers
    /// it: each place, as [`left_open`] names one, with the whole of its description.
    #[test]
    fn what_only_an_edited_document_or_a_task_under_way_answers_is_described() {
        let (descriptions, _) = committed();
        let numbers = |names: &[&str]| {
            let fields: Map<String, Value> = names.iter().map(|name| (name.to_string(), json!({"types": ["number"]}))).collect();
            json!({"types": ["object"], "fields": fields})
        };
        let list = |items: &Value| json!({"types": ["array"], "items": items});
        let (number, text, flag) = (json!({"types": ["number"]}), json!({"types": ["string"]}), json!({"types": ["boolean"]}));
        let (property, key, vertex) = (list(&number), numbers(&["layer", "prop", "time"]), numbers(&["layer", "mask", "index"]));
        let matte = json!({"types": ["null", "object"], "fields": {"layer": number, "kind": text}});
        let modes = ["Add", "Darken", "Difference", "Intersect", "Lighten", "None", "Subtract"];
        let expected = [
            (
                JOBS,
                "/running/*",
                json!({"types": ["object"], "fields": {"id": text, "kind": text, "label": text, "message": text, "done": number, "total": number,
                    "fraction": {"types": ["null", "number"]}, "running": flag, "cancellable": flag}}),
            ),
            (GET_COMP, "/layers/*/trackMatte", matte.clone()),
            (GET_LAYER, "/trackMatte", matte.clone()),
            (GET_LAYER_FLAT, "/trackMatte", matte),
            (GET_STATE, "/state/selected_props/*", property.clone()),
            (GET_STATE, "/state/selected_keys/*", key.clone()),
            (GET_STATE, "/state/selected_vertices/*", vertex.clone()),
            (
                GET_STATE,
                "/state/comp_selections/*",
                json!({"types": ["object"], "fields": {"layers": list(&number), "props": list(&property), "keys": list(&key), "vertices": list(&vertex)}}),
            ),
            (GET_STATE, "/state/times/*", number),
            (
                GET_LAYER,
                "/properties/mask",
                json!({"types": ["object"], "optional": true, "fields": {"mode": {"types": ["string"], "words": modes}, "inverted": flag}}),
            ),
            (GET_LAYER, "/properties/truncated", json!({"types": ["boolean"], "optional": true})),
            (GET_PROPERTY, "/expressionError", json!({"types": ["string"], "optional": true})),
            (GET_PROPERTY, "/keys/*/warning", json!({"types": ["string"], "optional": true})),
        ];
        for (read, at, shape) in expected {
            let described = at.split('/').skip(1).try_fold(of(&descriptions, read), |held, name| match name {
                "*" => held.items.as_deref().or(held.entries.as_deref()),
                name => held.fields.get(name),
            });
            assert_eq!(described, Some(&serde_json::from_value(shape).unwrap()), "`{}` {at}", read.label());
        }
    }

    /// The places a description may leave open, each with why no scenario of the corpus fills it: a read, the
    /// places, as [`left_open`] names them, and the reason.
    const LEFT_OPEN: [(Read, &[&str], &str); 2] = [
        (
            GET_STATE,
            &[
                "/state/camera_points/*",
                "/state/content_fill/referenceLayer",
                "/state/content_fill/referenceTime",
                "/state/current_track",
                "/state/footage_panel",
                "/state/last_effect",
                "/state/locked_viewer",
                "/state/mask_interp/keyframeRate",
                "/state/media_browser/favorites/*",
                "/state/media_browser/folder",
                "/state/paint/cloneOffset",
                "/state/paint/clonePoint",
                "/state/paint/cloneSource",
                "/state/paint/preset",
                "/state/region_of_interest",
                "/state/text_edit",
                "/state/views3d",
                "/state/watch_folder",
            ],
            "what the desktop editor's own panels, tools and viewers were last set to, which an app has none of",
        ),
        (GET_COMP, &["/resolutionFactor"], "the resolution the desktop's viewer previews a composition at, which an app gives each frame it asks for"),
    ];

    /// The places of `shape` a reader learns nothing of, each a JSON pointer into a reply with `*` for any item of a
    /// list and any id of an object keyed by ids: a value described with no type or as `null` alone, which no run
    /// saw hold anything, an object with no field and no entry, and a list whose items are not described at all.
    fn left_open(shape: &Shape, at: &str) -> Vec<String> {
        if shape.recursive {
            return Vec::new();
        }
        let takes = |kind: JsonType| shape.types.contains(&kind);
        let nothing_held = shape.types.iter().all(|kind| *kind == JsonType::Null);
        let bare = takes(JsonType::Object) && shape.fields.is_empty() && shape.entries.is_none() || takes(JsonType::Array) && shape.items.is_none();
        let mut open = if nothing_held || bare { vec![at.to_string()] } else { Vec::new() };
        open.extend(shape.fields.iter().flat_map(|(name, field)| left_open(field, &pointer(at, name))));
        open.extend(shape.entries.iter().chain(&shape.items).flat_map(|each| left_open(each, &format!("{at}/*"))));
        open
    }

    /// Every place a description says nothing of is found, wherever it lies, and none that says something is.
    #[test]
    fn a_place_a_description_says_nothing_of_is_named_wherever_it_lies() {
        let shape: Shape = serde_json::from_value(json!({"types": ["object"], "fields": {
            "nothing": {},
            "null": {"types": ["null"], "optional": true},
            "object": {"types": ["null", "object"]},
            "list": {"types": ["array"]},
            "items": {"types": ["array"], "items": {}},
            "entries": {"types": ["object"], "entries": {"types": ["object"], "fields": {"a/b": {"types": ["object"]}}}},
            "text": {"types": ["null", "string"]},
            "keyed": {"types": ["object"], "entries": {"types": ["number"]}},
            "tree": {"types": ["object"], "fields": {"children": {"types": ["array"], "items": {"recursive": true}}}},
        }}))
        .unwrap();
        assert_eq!(left_open(&shape, ""), ["/entries/*/a~1b", "/items/*", "/list", "/nothing", "/null", "/object"]);
        assert_eq!(left_open(&Shape::default(), ""), [""], "a reply with nothing said of it");
    }

    /// No description the repository holds leaves a place open, but those listed with their reason: a scenario that
    /// reaches the place describes it. A place the list names that is open no more is named too.
    #[test]
    fn a_place_no_scenario_reaches_is_listed_with_its_reason() {
        let (descriptions, _) = committed();
        let open: BTreeSet<String> =
            descriptions.iter().flat_map(|(read, shape)| left_open(shape, "").into_iter().map(|at| format!("`{}` {at}", read.label()))).collect();
        let listed: BTreeSet<String> = LEFT_OPEN.iter().flat_map(|(read, places, _)| places.iter().map(|at| format!("`{}` {at}", read.label()))).collect();
        let unlisted: Vec<_> = open.difference(&listed).collect();
        assert!(
            unlisted.is_empty(),
            "no scenario of the corpus says what these hold: give it one that does, or list each with why it stays open: {unlisted:?}"
        );
        let filled: Vec<_> = listed.difference(&open).collect();
        assert!(filled.is_empty(), "these are described now, so the list of the open places names them no more: {filled:?}");
        assert!(LEFT_OPEN.iter().all(|(_, _, reason)| !reason.is_empty()));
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
