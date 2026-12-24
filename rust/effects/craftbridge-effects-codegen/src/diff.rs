//! The diff of two API surfaces: which commands, keys, tools, methods and doors were added, removed or
//! changed, and whether any change breaks an app written against the old facade.
//!
//! # What breaks an app
//!
//! A change is breaking when an app written against the old surface's facade can fail to compile, or to
//! run, once built against the new one: an app builds the facade it ships with, so what is judged is its
//! source. Where the rule leaves a case open it is decided the way that protects apps: a doubtful change
//! breaks. Every rule is a function below, named for the change it judges.
//!
//! - A removed command or tool an app can call (below), or a removed key of one: the app calls what is
//!   gone.
//! - A key that is new and required, or that became required: the app's call omits it.
//! - A key whose type changed, in either direction: the facade's parameter has another type, so a call
//!   written for the old one no longer compiles (`json` to `bool` narrows what is accepted; `bool` to
//!   `json` changes the parameter's type).
//! - An enum key that lost a word: the app passes it. So too when a key's whole word list appears or
//!   goes while its type stays: that is a shape the rules do not read, and doubtful changes break.
//! - Keys of one command in another order: the facade keeps the `params` text's order for its
//!   parameters, and Swift takes arguments only in their declared order. A new key, wherever it stands,
//!   is judged on its own (above): a Swift call leaves out a defaulted parameter wherever it stands, and
//!   the Kotlin facade takes every argument by name, so no call hands a value to a key that took another's
//!   place.
//! - A tool an app can call whose input schema changed other than by a new optional property, an
//!   optional property that was required, or a description: the app's input is no longer one the tool
//!   takes.
//! - A command or tool that became refused under confinement (`refusedUnderConfinement`), a command the
//!   plugin's door came to withhold (`withheldByPlugin`), or a tool that became `bridgeOnly`: CraftBridge
//!   runs the engine headless, always confined and behind the plugin's door, so it can call neither what
//!   a headless engine hides nor what the confinement or the door refuses — yet an app written against
//!   the old surface could call the entry until it was taken away.
//! - A command whose step the engine's batch came to refuse (`refusedInBatch`): an app's batch that holds
//!   the step is refused where it ran before. The call itself is untouched.
//!
//! An entry so marked in the old surface is none an app can call ([`Command::callable`],
//! [`Tool::callable`]): neither facade gives it a method, so an app written against the old facade wrote
//! no call to it, and nothing that becomes of it breaks an app — its removal, a change to its keys or its
//! input, its release, or another mark. Its changes are still listed.
//!
//! - A method or a tool that came to change the document (`changesDocument`), or a method that came to
//!   report progress: a caller that kept a view of the document without a re-read, or that waits on the
//!   call as a plain one, is wrong. A method's keys are judged as a command's are.
//!
//! - A door, a request with keys that a call of its own takes (`doors`), is judged as a method is: one that
//!   is gone or that came to change the document breaks, a new one does not, and its keys are judged as a
//!   command's are. One that moved to another call breaks too: the app sends it where it is no longer read.
//!
//! - An alias the engine's text stated beside an enum word that it stops stating: an app may pass it as
//!   written. One that keeps its spelling and selects another word makes the same request do something
//!   else. One it comes to state is compatible.
//!
//! - A reply of a read that a reader written against the old description of it would misread (`replies`,
//!   which each tool and command an app reads the document through carries for each form of its reply): a
//!   value of a type or a word the old description did not give it; any text where it gave words; a field it
//!   gave every reply that is gone, or that a reply may now leave out; items of a list, or entries of an
//!   object keyed by ids, it described none of; and a form of the reply it described that is described no
//!   more. A reader counts on what the description says and on nothing else. A recursive node is judged as
//!   the object it stands for, read in its item's place without the presence of the field that holds it, since
//!   no list leaves an item out. Words, fields, entries and items are judged only while the new reply can still
//!   be text, an object or a list: once it cannot, the types' narrowing alone is judged, and breaks no reader.
//!   Between two surfaces of one pin, a reply's new description that still allows every reply the old one allowed
//!   breaks no reader, whatever more it says: one engine answers both, so the corpus reached further. One that
//!   allows less anywhere (a type, a word, any text, a field, or a reply without a field) says something else, not
//!   something more, and every change of it is judged as between two engines. The pin names the engine and not the
//!   CraftBridge around it, so what the plugin itself puts in a reply, the project's identity, is always judged so.
//!   Whether another value's gain is CraftBridge's own change or the corpus's reach, two descriptions cannot show.
//! - The engine's tick (`ticksPerSecond`) changed or gone: a reader counts the replies' times in it.
//!
//! Everything else is compatible and still listed: a new command, a new optional key wherever it stands, a
//! new enum word, a key that became optional, a new tool, a changed label, `journal` flag, `params` text or
//! description, a refusal or a withholding that was lifted, a step the batch came to take, an `ignoresComp`
//! mark set or lifted, a reply that gains a field or narrows (a type or a word it no longer takes, words
//! where it took any text, a field it can no longer leave out or that a reply could always leave out and is
//! gone, items or entries it holds no more), a form of a reply newly described, and a tick the old surface
//! did not give — a changed `params` text is not listed beside a command whose keys changed, since it
//! is the very text those changes came from. The changed words of a method's or a door's key (`doc`) are
//! listed with the key and break nothing, since neither carries a `params` text that would show them, and so
//! are those of a property of a tool's input (`description`) that takes what it took. The `ignoresComp` mark
//! says a command acts in the active composition whatever `comp` names, as the probe read it, and changes no
//! parameter; unset, it says nothing of where a command acts, since one the probe could not decide is unset
//! too, so neither way does it show an app losing what it relied on, and a `comp` key the probe listed goes,
//! and breaks as any key that goes does, when the command stops acting in the composition `comp` names. A new
//! enum word stays compatible only while the facades give an enum key a type no Swift `switch` or Kotlin
//! `when` covers exhaustively, and a new optional key before another only while every Kotlin call names its
//! arguments.

use crate::model::{Alias, Command, Door, JsonType, Key, Method, Reply, Shape, Surface, Tool};
use serde_json::{Map, Value};
use std::collections::{BTreeMap, BTreeSet};

/// What happened to the thing.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) enum Verb {
    Added,
    Removed,
    Changed,
}

/// What kind of thing it is.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) enum Kind {
    Command,
    Key,
    Tool,
    Method,
    Door,
    /// A constant of the engine the surface gives: its tick.
    Engine,
}

/// One difference between two surfaces. The field order is the report's sort order.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) struct Change {
    pub(crate) kind: Kind,
    /// A command's id, a tool's, a method's or a door's name, a key as `<the id or name of what takes it>:<key
    /// name>`, the engine's constant's name.
    pub(crate) subject: String,
    pub(crate) verb: Verb,
    /// What changed, for a changed thing, with the surface's text in it escaped; empty otherwise.
    pub(crate) detail: String,
    pub(crate) breaking: bool,
}

impl Change {
    fn new(kind: Kind, subject: &str, verb: Verb, detail: String, breaking: bool) -> Self {
        Self { kind, subject: subject.to_string(), verb, detail, breaking }
    }

    /// A thing that is there in one surface only; it breaks when the app loses it, or must now supply it.
    fn presence(kind: Kind, subject: &str, verb: Verb, breaking: bool) -> Self {
        Self::new(kind, subject, verb, String::new(), breaking)
    }

    fn changed(kind: Kind, subject: &str, detail: String, breaking: bool) -> Self {
        Self::new(kind, subject, Verb::Changed, detail, breaking)
    }
}

/// Every difference between `old` and `new`, sorted, so the same two surfaces always give the same list.
pub(crate) fn compare(old: &Surface, new: &Surface) -> Vec<Change> {
    // Each struct of the surface is taken apart whole here and in the functions below, never with `..`:
    // a field the surface gains then stops the build until the diff judges it. The header (the app, the
    // engine's version, the pin) names the two surfaces, not their API, so it is no change an app sees; the
    // pin tells one thing more, whether one engine answers the replies both describe.
    let Surface { app: _, engine_version: _, pin: _, ticks_per_second: _, commands: _, tools: _, methods: _, doors: _ } = old;
    let one_engine = old.pin == new.pin;
    let command = |old: &Command, new: &Command| compare_command(old, new, one_engine);
    let tool = |old: &Tool, new: &Tool| compare_tool(old, new, one_engine);
    let commands = Entries::<Command> { kind: Kind::Command, name: |command| &command.id, callable: Command::callable, compare: &command };
    let tools = Entries::<Tool> { kind: Kind::Tool, name: |tool| &tool.name, callable: Tool::callable, compare: &tool };
    let methods = Entries::<Method> { kind: Kind::Method, name: |method| &method.name, callable: |_| true, compare: &compare_method };
    let doors = Entries::<Door> { kind: Kind::Door, name: |door| &door.name, callable: |_| true, compare: &compare_door };
    let mut changes = commands.changes(&old.commands, &new.commands);
    changes.extend(tools.changes(&old.tools, &new.tools));
    changes.extend(methods.changes(&old.methods, &new.methods));
    changes.extend(doors.changes(&old.doors, &new.doors));
    changes.extend(compare_tick(old.ticks_per_second, new.ticks_per_second));
    changes.sort();
    changes
}

/// How the diff reads one kind of entry, a command, a tool, a method or a door: its name, whether an app can call it, and
/// what changed between its two sides.
struct Entries<'a, T> {
    kind: Kind,
    name: fn(&T) -> &String,
    callable: fn(&T) -> bool,
    compare: &'a dyn Fn(&T, &T) -> Vec<Change>,
}

impl<T> Entries<'_, T> {
    /// Every entry either side has that was added, removed or changed, each change judged on its own and
    /// then for an app written against the old surface: an entry no app could call there breaks no app,
    /// whatever becomes of it (module docs), and each of its changes is still listed.
    fn changes(&self, old: &[T], new: &[T]) -> Vec<Change> {
        let (old, new) = (by(old, self.name), by(new, self.name));
        let mut changes = Vec::new();
        for (subject, pair) in pairs(&old, &new) {
            let found = match pair {
                (Some(_), None) => vec![Change::presence(self.kind, subject, Verb::Removed, true)],
                (None, Some(_)) => vec![Change::presence(self.kind, subject, Verb::Added, false)],
                (Some(before), Some(after)) => (self.compare)(before, after),
                (None, None) => Vec::new(),
            };
            // An entry only the new surface has breaks nothing of its own, so it is judged as one an app
            // could call: nothing is taken from what it says.
            let called = pair.0.is_none_or(self.callable);
            changes.extend(found.into_iter().map(|change| Change { breaking: called && change.breaking, ..change }));
        }
        changes
    }
}

/// Does any change break an app?
pub(crate) fn is_breaking(changes: &[Change]) -> bool {
    changes.iter().any(|change| change.breaking)
}

/// The things of one list by name.
fn by<'a, T>(items: &'a [T], name: impl Fn(&'a T) -> &'a String) -> BTreeMap<&'a str, &'a T> {
    items.iter().map(|item| (name(item).as_str(), item)).collect()
}

/// Every name either side has, with what each side has under it.
fn pairs<'a, T>(old: &BTreeMap<&'a str, &'a T>, new: &BTreeMap<&'a str, &'a T>) -> Vec<(&'a str, (Option<&'a T>, Option<&'a T>))> {
    let names: BTreeSet<&str> = old.keys().chain(new.keys()).copied().collect();
    names.into_iter().map(|name| (name, (old.get(name).copied(), new.get(name).copied()))).collect()
}

/// What changed of a command both surfaces have, each change judged as it breaks an app that calls it.
fn compare_command(old: &Command, new: &Command, one_engine: bool) -> Vec<Change> {
    let Command {
        id: _,
        label: _,
        params: _,
        journal: _,
        refused_under_confinement: _,
        withheld_by_plugin: _,
        refused_in_batch: _,
        ignores_comp: _,
        keys: _,
        replies: _,
    } = old;
    let mut changes = compare_keys(Kind::Command, &old.id, &old.keys, &new.keys);
    let keys_changed = !changes.is_empty();
    for (what, was, is) in [("label", &old.label, &new.label), ("params", &old.params, &new.params)] {
        // The `params` text is where the keys come from, so it changes whenever they do.
        if was != is && !(what == "params" && keys_changed) {
            changes.push(Change::changed(Kind::Command, &old.id, format!("{what} {} -> {}", quoted(was), quoted(is)), false));
        }
    }
    changes.extend(flipped(Kind::Command, &old.id, "journal", (old.journal, new.journal), false));
    changes.extend(flipped(Kind::Command, &old.id, "ignoresComp", (old.ignores_comp, new.ignores_comp), false));
    changes.extend(flipped(Kind::Command, &old.id, "refusedUnderConfinement", (old.refused_under_confinement, new.refused_under_confinement), true));
    changes.extend(flipped(Kind::Command, &old.id, "withheldByPlugin", (old.withheld_by_plugin, new.withheld_by_plugin), true));
    // The command stays callable either way, so only the step's refusal takes something away.
    changes.extend(flipped(Kind::Command, &old.id, "refusedInBatch", (old.refused_in_batch, new.refused_in_batch), new.refused_in_batch));
    changes.extend(compare_replies(Kind::Command, &old.id, &old.replies, &new.replies, one_engine));
    changes
}

/// What changed of the keys of one command, method or door, each judged as it breaks a call written for the old
/// ones: the keys that came or went, those that changed, and their order.
fn compare_keys(kind: Kind, id: &str, old: &[Key], new: &[Key]) -> Vec<Change> {
    let mut changes = Vec::new();
    let (old_keys, new_keys) = (by(old, |key| &key.name), by(new, |key| &key.name));
    for (name, pair) in pairs(&old_keys, &new_keys) {
        let subject = format!("{id}:{name}");
        match pair {
            (Some(_), None) => changes.push(Change::presence(Kind::Key, &subject, Verb::Removed, true)),
            (None, Some(key)) => changes.push(Change::presence(Kind::Key, &subject, Verb::Added, key.required)),
            (Some(before), Some(after)) => compare_key(kind, &subject, before, after, &mut changes),
            (None, None) => {}
        }
    }
    if let Some(detail) = reordered(old, new) {
        changes.push(Change::changed(kind, id, detail, true));
    }
    changes
}

/// What changed of a method both surfaces have: its keys as a command's are judged, whether it reports
/// progress (a caller that waits on it differently), and whether it can change the document.
fn compare_method(old: &Method, new: &Method) -> Vec<Change> {
    let Method { name: _, progress: _, changes_document: _, keys: _ } = old;
    let mut changes = compare_keys(Kind::Method, &old.name, &old.keys, &new.keys);
    changes.extend(flipped(Kind::Method, &old.name, "progress", (old.progress, new.progress), true));
    changes.extend(document_mark(Kind::Method, &old.name, old.changes_document, new.changes_document));
    changes
}

/// What changed of a door both surfaces have: its keys as a command's are judged, the call it is sent
/// through, and whether it can change the document.
fn compare_door(old: &Door, new: &Door) -> Vec<Change> {
    let Door { name: _, call: _, changes_document: _, keys: _ } = old;
    let mut changes = compare_keys(Kind::Door, &old.name, &old.keys, &new.keys);
    if old.call != new.call {
        changes.push(Change::changed(Kind::Door, &old.name, format!("call {} -> {}", quoted(&old.call), quoted(&new.call)), true));
    }
    changes.extend(document_mark(Kind::Door, &old.name, old.changes_document, new.changes_document));
    changes
}

/// The mark that a call can change the document, which breaks only as it becomes set: a caller that made the
/// call and kept its view of the document would then hold an old one.
fn document_mark(kind: Kind, subject: &str, was: bool, is: bool) -> Option<Change> {
    flipped(kind, subject, "changesDocument", (was, is), is)
}

/// The word each alias of a key selects, by its spelling.
fn target(aliases: &[Alias]) -> BTreeMap<&str, &str> {
    aliases.iter().map(|alias| (alias.name.as_str(), alias.of.as_str())).collect()
}

/// What changed of one key both sides have, of an entry of `kind`, whose name is the key's identity.
fn compare_key(kind: Kind, subject: &str, old: &Key, new: &Key, changes: &mut Vec<Change>) {
    let Key { name: _, required: _, key_type: _, values: _, doc: _, aliases: _ } = old;
    if !old.required && new.required {
        changes.push(Change::changed(Kind::Key, subject, "required false -> true".to_string(), true));
    }
    if old.required && !new.required {
        changes.push(Change::changed(Kind::Key, subject, "required true -> false".to_string(), false));
    }
    if old.key_type != new.key_type {
        changes.push(Change::changed(Kind::Key, subject, format!("type {} -> {}", escaped(&old.key_type), escaped(&new.key_type)), true));
    } else {
        // A word list can come or go on its own, without the type moving: the schema leaves `values`
        // optional, so the rules must judge its whole shape, not only one list against another.
        match (old.values.as_ref(), new.values.as_ref()) {
            (Some(was), Some(is)) => {
                let (was, is): (BTreeSet<&String>, BTreeSet<&String>) = (was.iter().collect(), is.iter().collect());
                let (lost, gained): (Vec<&String>, Vec<&String>) = (was.difference(&is).copied().collect(), is.difference(&was).copied().collect());
                if !lost.is_empty() || !gained.is_empty() {
                    changes.push(Change::changed(Kind::Key, subject, format!("values{}{}", signed('-', &lost), signed('+', &gained)), !lost.is_empty()));
                }
            }
            (None, None) => {}
            (was, is) => {
                let words = |list: Option<&Vec<String>>| list.map_or_else(|| "none".to_string(), listed);
                changes.push(Change::changed(Kind::Key, subject, format!("values {} -> {}", words(was), words(is)), true));
            }
        }
    }
    // An alias is a spelling and the word it selects. One the engine's text stops stating is one an app may
    // pass as written and the engine may no longer take; one that keeps its spelling and selects another
    // word makes the same request do something else; one it comes to state is compatible.
    let (was, is) = (target(&old.aliases), target(&new.aliases));
    let mut parts = Vec::new();
    let mut breaks = false;
    for (name, of) in &was {
        match is.get(name) {
            None => {
                parts.push(format!(" -{}", escaped(name)));
                breaks = true;
            }
            Some(now) if now != of => {
                parts.push(format!(" ~{} {} -> {}", escaped(name), escaped(of), escaped(now)));
                breaks = true;
            }
            Some(_) => {}
        }
    }
    parts.extend(is.keys().filter(|name| !was.contains_key(*name)).map(|name| format!(" +{}", escaped(name))));
    if !parts.is_empty() {
        changes.push(Change::changed(Kind::Key, subject, format!("aliases{}", parts.concat()), breaks));
    }
    // A command's key holds its piece of the `params` text, which is judged with the command. A method and a
    // door carry no such text, and a key's words alone say what a call without it gets.
    if kind != Kind::Command && old.doc != new.doc {
        changes.push(Change::changed(Kind::Key, subject, format!("doc {} -> {}", quoted(&old.doc), quoted(&new.doc)), false));
    }
}

/// The old and the new order of a command's keys, when the keys the command keeps are in another order
/// among themselves: a Swift call passes its arguments in the order the parameters are declared. A key
/// that is gone or new is judged on its own, wherever it stood or stands.
fn reordered(old: &[Key], new: &[Key]) -> Option<String> {
    let (was, is) = (names_of(old), names_of(new));
    let kept_then: Vec<&str> = was.iter().copied().filter(|name| is.contains(name)).collect();
    let kept_now: Vec<&str> = is.iter().copied().filter(|name| was.contains(name)).collect();
    let list = |names: &[&str]| names.iter().map(|name| escaped(name)).collect::<Vec<_>>().join(",");
    (kept_then != kept_now).then(|| format!("key order {} -> {}", list(&was), list(&is)))
}

fn names_of(keys: &[Key]) -> Vec<&str> {
    keys.iter().map(|key| key.name.as_str()).collect()
}

/// A flag of a command or tool, named as the surface spells it, if it flipped, breaking an app as
/// `breaking` says. A flag that keeps the entry from apps (`bridgeOnly`, `refusedUnderConfinement`,
/// `withheldByPlugin`) breaks: on an entry an app could call it can only become set, which takes away
/// the call, and an entry no app could call breaks nothing whatever its flags do ([`Entries::changes`]).
/// `refusedInBatch` takes away only the step's place in a batch, and `changesDocument` a caller's kept view
/// of the document ([`document_mark`]), so each breaks when it becomes set alone; a method's `progress` breaks
/// either way.
/// Any other flag (`journal`, `ignoresComp`) changes nothing a call is typed by (module docs).
fn flipped(kind: Kind, subject: &str, flag: &str, (was, is): (bool, bool), breaking: bool) -> Option<Change> {
    (was != is).then(|| Change::changed(kind, subject, format!("{flag} {was} -> {is}"), breaking))
}

/// What changed of a tool both surfaces have, each change judged as it breaks an app that calls it.
fn compare_tool(old: &Tool, new: &Tool, one_engine: bool) -> Vec<Change> {
    let Tool { name: _, description: _, bridge_only: _, refused_under_confinement: _, changes_document: _, input_schema: _, replies: _ } = old;
    let subject = old.name.as_str();
    let mut changes = Vec::new();
    if old.description != new.description {
        changes.push(Change::changed(Kind::Tool, subject, "description".to_string(), false));
    }
    changes.extend(flipped(Kind::Tool, subject, "bridgeOnly", (old.bridge_only, new.bridge_only), true));
    changes.extend(flipped(Kind::Tool, subject, "refusedUnderConfinement", (old.refused_under_confinement, new.refused_under_confinement), true));
    // A tool that came to change the document breaks a caller that kept its view of it without a re-read.
    changes.extend(document_mark(Kind::Tool, subject, old.changes_document, new.changes_document));
    for (detail, breaking) in schema_changes(&old.input_schema, &new.input_schema) {
        changes.push(Change::changed(Kind::Tool, subject, format!("input {detail}"), breaking));
    }
    changes.extend(compare_replies(Kind::Tool, subject, &old.replies, &new.replies, one_engine));
    changes
}

/// The engine's tick as each surface gives it: a reader counts the replies' times in it, so one that changed or
/// is gone breaks it, and one the old surface did not give takes nothing from a reader of that surface.
fn compare_tick(old: Option<i64>, new: Option<i64>) -> Option<Change> {
    match (old, new) {
        (Some(was), Some(is)) => (was != is).then(|| Change::changed(Kind::Engine, TICK, format!("{was} -> {is}"), true)),
        (Some(_), None) => Some(Change::presence(Kind::Engine, TICK, Verb::Removed, true)),
        (None, Some(_)) => Some(Change::presence(Kind::Engine, TICK, Verb::Added, false)),
        (None, None) => None,
    }
}

/// The tick's name in the surface, the subject of its change.
const TICK: &str = "ticksPerSecond";

/// What changed of the replies of one tool or command, each change judged for a reader written against the old
/// descriptions (module docs): a form of the reply described on one side only, by the arguments that pick it,
/// and how each form both sides describe changed. Where `one_engine` answers both sides, a form's new description
/// that refuses no reply the old one allowed breaks no reader, but for what the plugin itself puts in the reply.
fn compare_replies(kind: Kind, subject: &str, old: &[Reply], new: &[Reply], one_engine: bool) -> Vec<Change> {
    fn by_form(replies: &[Reply]) -> BTreeMap<String, &Reply> {
        replies.iter().map(|reply| (reply.form(), reply)).collect()
    }
    let (was, is) = (by_form(old), by_form(new));
    let forms: BTreeSet<&String> = was.keys().chain(is.keys()).collect();
    let mut changes = Vec::new();
    for form in forms {
        let shown = escaped(form);
        match (was.get(form), is.get(form)) {
            (Some(_), None) => changes.push(Change::changed(kind, subject, format!("reply {shown} removed"), true)),
            (None, Some(_)) => changes.push(Change::changed(kind, subject, format!("reply {shown} added"), false)),
            (Some(before), Some(after)) => {
                let mut found = Vec::new();
                shape_changes(Place::root(&before.shape), Place::root(&after.shape), "", &mut found);
                let says_more = one_engine && !found.iter().any(|change| change.refuses);
                changes.extend(found.into_iter().map(|ShapeChange { at, what, breaks, refuses: _ }| {
                    let breaking = breaks && (!says_more || put_by_the_plugin(&at));
                    let at = if at.is_empty() { String::new() } else { format!(" {}", escaped(&at)) };
                    Change::changed(kind, subject, format!("reply {shown}{at}: {what}"), breaking)
                }));
            }
            (None, None) => {}
        }
    }
    changes
}

/// Whether the value at `at`, a pointer into a reply's description, is the plugin's own, or lies in it: the
/// project's identity, the one thing the plugin puts in a reply of the engine's.
fn put_by_the_plugin(at: &str) -> bool {
    at.strip_prefix("/fields/").and_then(|name| name.split('/').next()) == Some(craftbridge_effects::PROJECT_EPOCH_KEY)
}

/// What changed at one place of a reply between its two descriptions, judged as two engines' are.
struct ShapeChange {
    /// The place, as a JSON pointer into the old description, or the new one where only it holds the place.
    at: String,
    what: String,
    /// Whether it breaks a reader of the old description.
    breaks: bool,
    /// Whether the new description refuses here a reply the old one allowed, which no description of the same
    /// answers and more beside them does.
    refuses: bool,
}

impl ShapeChange {
    fn new(at: &str, what: String, breaks: bool, refuses: bool) -> Self {
        Self { at: at.to_string(), what, breaks, refuses }
    }
}

/// A place in a description of a reply: the description there, and the object that holds the field it lies in,
/// which a [`Shape::recursive`] description stands for.
#[derive(Clone, Copy)]
struct Place<'a> {
    shape: &'a Shape,
    holder: &'a Shape,
}

impl<'a> Place<'a> {
    /// A reply's whole description, which holds itself.
    fn root(shape: &'a Shape) -> Self {
        Place { shape, holder: shape }
    }

    /// The description a reader reads here: the holder, where this one stands for it, which then holds itself
    /// as the conformance runner holds a reply to it.
    fn read(self) -> Self {
        if self.shape.recursive { Place::root(self.holder) } else { self }
    }
}

/// What changed between two descriptions of one place of a reply, `at` being the place ([`ShapeChange::at`]). The
/// recursion goes one level into a description each time, or to a holder where one side stands for it and the
/// other does not, and stops where both stand for theirs, which are compared where they stand; so it goes no
/// deeper than the two descriptions, which their reader bounds.
fn shape_changes(old: Place, new: Place, at: &str, changes: &mut Vec<ShapeChange>) {
    if old.shape.recursive && new.shape.recursive {
        return;
    }
    let (old, new) = (old.read(), new.read());
    let (was, is) = (old.shape, new.shape);
    if was.recursive || is.recursive {
        // Only a description that is recursive at its root stands for its holder still: there is nothing in it a
        // reader can read, so the rules cannot judge it, and a doubtful change breaks.
        if was != is {
            changes.push(ShapeChange::new(at, "changed".to_string(), true, true));
        }
        return;
    }
    // The names the file spells the types by, as the description's own set gives them: the set and the sorted
    // list of its names agree, so the change reads the same however a type set came.
    let (was_types, is_types): (BTreeSet<String>, BTreeSet<String>) =
        (was.types.iter().map(|kind| kind.name().to_string()).collect(), is.types.iter().map(|kind| kind.name().to_string()).collect());
    let (lost, gained): (Vec<&String>, Vec<&String>) = (was_types.difference(&is_types).collect(), is_types.difference(&was_types).collect());
    if !lost.is_empty() || !gained.is_empty() {
        changes.push(ShapeChange::new(at, format!("types{}{}", signed('-', &lost), signed('+', &gained)), !gained.is_empty(), !lost.is_empty()));
    }
    // A part of a description that describes one kind of value (a text's words, an object's fields and entries, a
    // list's items) asks nothing of a reader once the new reply can no longer be a value of that kind: the types
    // say all that changed, and taking a type away breaks no reader.
    let (took, takes) = (|kind: JsonType| was.types.contains(&kind), |kind: JsonType| is.types.contains(&kind));
    if takes(JsonType::String) && was.words != is.words {
        let (lost, gained): (Vec<&String>, Vec<&String>) =
            (was.words.iter().filter(|word| !is.words.contains(word)).collect(), is.words.iter().filter(|word| !was.words.contains(word)).collect());
        // Words that only came in another order are the same words: a reader that took one of them takes it
        // still, and nothing of the description its reader reads has become.
        if !lost.is_empty() || !gained.is_empty() {
            match (was.words.is_empty(), is.words.is_empty()) {
                (false, false) => {
                    changes.push(ShapeChange::new(at, format!("words{}{}", signed('-', &lost), signed('+', &gained)), !gained.is_empty(), !lost.is_empty()))
                }
                // Any text where it took only words breaks a reader that took one of them.
                (false, true) => changes.push(ShapeChange::new(at, format!("words {} -> none", listed(&was.words)), true, false)),
                (true, _) => changes.push(ShapeChange::new(at, format!("words none -> {}", listed(&is.words)), false, took(JsonType::String))),
            }
        }
    }
    if takes(JsonType::Object) {
        let names: BTreeSet<&String> = was.fields.keys().chain(is.fields.keys()).collect();
        for name in names {
            let place = format!("{at}/fields/{}", craftbridge_read_replies::token(name));
            match (was.fields.get(name), is.fields.get(name)) {
                (Some(field), None) => changes.push(ShapeChange::new(&place, "removed".to_string(), !field.optional, true)),
                // A new field every reply holds refuses an object the old description knew without it: the corpus that
                // reached further would still see the old replies answer without it, so the replies are others.
                (None, Some(field)) => changes.push(ShapeChange::new(&place, "added".to_string(), false, !field.optional && took(JsonType::Object))),
                (Some(before), Some(after)) => {
                    // Whether a reply may leave a field out is the field's own word, judged here, where it is a
                    // field: the object a recursive node stands for is read in an item's place, which no list
                    // leaves out, so the presence of the field that holds it is no part of it.
                    if before.optional != after.optional {
                        let said = if after.optional { "optional" } else { "required" };
                        changes.push(ShapeChange::new(&place, said.to_string(), after.optional, !after.optional));
                    }
                    shape_changes(Place { shape: before, holder: was }, Place { shape: after, holder: is }, &place, changes);
                }
                (None, None) => {}
            }
        }
    }
    // An object's entries are held by the object, a list's items by what holds the list, as the runner reads them.
    let parts = [(JsonType::Object, "entries", &was.entries, &is.entries, was, is), (JsonType::Array, "items", &was.items, &is.items, old.holder, new.holder)];
    for (_, part, before, after, held_then, held_now) in parts.into_iter().filter(|part| takes(part.0)) {
        let place = format!("{at}/{part}");
        match (before, after) {
            // A reader of the old description knows nothing of what the new one's holds.
            (None, Some(_)) => changes.push(ShapeChange::new(&place, "added".to_string(), true, false)),
            (Some(_), None) => changes.push(ShapeChange::new(&place, "removed".to_string(), false, true)),
            (Some(before), Some(after)) => shape_changes(Place { shape: before, holder: held_then }, Place { shape: after, holder: held_now }, &place, changes),
            (None, None) => {}
        }
    }
}

/// How a tool's input schema changed, each change with whether it breaks a caller. A property or the
/// required list is judged by its own rule; whatever else differs (`type`, `additionalProperties`, a bound)
/// is a change the rule cannot judge, so it breaks. Prose (`description`) is no part of what a schema
/// accepts, so it is judged by neither and breaks nothing. It alone says what a call without the property
/// gets, so it is listed for a property that takes what it took, one that came to be required or optional
/// among them, and for the rest of the schema where that takes what it took.
fn schema_changes(worded_old: &Value, worded_new: &Value) -> Vec<(String, bool)> {
    let (old, new) = (without_prose(worded_old), without_prose(worded_new));
    let mut changes = Vec::new();
    let none = Map::new();
    let reworded = |name: &str| {
        let property = |schema| properties_of(schema).and_then(|properties| properties.get(name));
        property(worded_old) != property(worded_new)
    };
    let (old_properties, new_properties) = (properties_of(&old).unwrap_or(&none), properties_of(&new).unwrap_or(&none));
    let (old_required, new_required) = (required_of(&old).unwrap_or_default(), required_of(&new).unwrap_or_default());
    let names: BTreeSet<&str> = old_properties
        .keys()
        .chain(new_properties.keys())
        .map(String::as_str)
        .chain(old_required.iter().copied())
        .chain(new_required.iter().copied())
        .collect();
    for name in names {
        let (was, is) = (old_properties.get(name), new_properties.get(name));
        let shown = escaped(name);
        match (was, is) {
            (Some(_), None) => changes.push((format!("`{shown}` removed"), true)),
            (None, Some(_)) => changes.push((format!("`{shown}` added"), new_required.contains(name))),
            (Some(before), Some(after)) if before != after => changes.push((format!("`{shown}` changed"), true)),
            _ if reworded(name) => changes.push((format!("`{shown}` description"), false)),
            _ => {}
        }
        // A property that came or went is judged above; a name the list requires with no property behind it
        // still asks the caller for it.
        if was.is_some() == is.is_some() {
            match (old_required.contains(name), new_required.contains(name)) {
                (false, true) => changes.push((format!("`{shown}` required"), true)),
                (true, false) => changes.push((format!("`{shown}` optional"), false)),
                _ => {}
            }
        }
    }
    if rest_of(&old) != rest_of(&new) {
        changes.push(("schema changed".to_string(), true));
    } else if rest_of(worded_old) != rest_of(worded_new) {
        changes.push(("schema description".to_string(), false));
    }
    changes
}

/// A schema without its `description`, nor that of any schema in it. A schema also holds names and values,
/// and a `description` there is no prose: a property may have that name, and a value the input may be, or is
/// where it is left out, may hold a text under it that is part of what the tool takes.
fn without_prose(schema: &Value) -> Value {
    let field = |name: &str, value: &Value| match (name, value) {
        ("const" | "default" | "enum", _) => value.clone(),
        ("properties" | "patternProperties" | "dependencies" | "dependentSchemas" | "$defs" | "definitions", Value::Object(named)) => {
            Value::Object(named.iter().map(|(name, schema)| (name.clone(), without_prose(schema))).collect())
        }
        _ => without_prose(value),
    };
    match schema {
        Value::Object(fields) => Value::Object(
            fields
                .iter()
                .filter(|(name, value)| !(*name == "description" && value.is_string()))
                .map(|(name, value)| (name.clone(), field(name, value)))
                .collect(),
        ),
        Value::Array(items) => Value::Array(items.iter().map(without_prose).collect()),
        other => other.clone(),
    }
}

/// The schema's properties, when it gives them in the shape their rule reads: an object.
fn properties_of(schema: &Value) -> Option<&Map<String, Value>> {
    schema.get("properties")?.as_object()
}

/// The names the schema requires, when it gives them in the shape their rule reads: an array of strings.
fn required_of(schema: &Value) -> Option<BTreeSet<&str>> {
    schema.get("required")?.as_array()?.iter().map(Value::as_str).collect()
}

/// The schema without the two fields judged by their own rules, each left out only where it has the shape
/// its rule reads, so that every other difference, one in a schema that is no object too, is seen here.
fn rest_of(schema: &Value) -> Value {
    let judged = |name: &str| match name {
        "properties" => properties_of(schema).is_some(),
        "required" => required_of(schema).is_some(),
        _ => false,
    };
    match schema {
        Value::Object(fields) => Value::Object(fields.iter().filter(|(name, _)| !judged(name)).map(|(name, value)| (name.clone(), value.clone())).collect()),
        other => other.clone(),
    }
}

/// Text from a surface for a report line: escaped, so that no character of it can end the line or the
/// field.
fn escaped(text: &str) -> String {
    text.escape_debug().to_string()
}

fn quoted(text: &str) -> String {
    format!("\"{}\"", escaped(text))
}

/// Words of a surface that came or went, each with `sign` before it, escaped: ` -a -b`.
fn signed(sign: char, words: &[&String]) -> String {
    words.iter().map(|word| format!(" {sign}{}", escaped(word))).collect()
}

/// A list of words of a surface, escaped and in brackets: `[a,b]`.
fn listed<'a>(words: impl IntoIterator<Item = &'a String>) -> String {
    format!("[{}]", words.into_iter().map(|word| escaped(word)).collect::<Vec<_>>().join(","))
}

/// The report: one line per change, then one line that counts them. Fields are separated by a tab, in the
/// order `breaking` or `compatible`, `added`, `removed` or `changed`, `command`, `key`, `tool`, `method`,
/// `door` or `engine`, the subject (a key as `<the id or name of what takes it>:<key name>`) and the detail,
/// which is empty unless the thing changed.
/// A line that starts with `#` is a comment, the count; every other line is a change.
pub(crate) fn report(changes: &[Change]) -> String {
    let mut text = String::new();
    for change in changes {
        let severity = if change.breaking { "breaking" } else { "compatible" };
        let verb = match change.verb {
            Verb::Added => "added",
            Verb::Removed => "removed",
            Verb::Changed => "changed",
        };
        let kind = match change.kind {
            Kind::Command => "command",
            Kind::Key => "key",
            Kind::Tool => "tool",
            Kind::Method => "method",
            Kind::Door => "door",
            Kind::Engine => "engine",
        };
        // The detail is escaped where it is made: it quotes text of its own (`label "…"`).
        text.push_str(&format!("{severity}\t{verb}\t{kind}\t{}\t{}\n", escaped(&change.subject), change.detail));
    }
    let count = |verb: Verb| changes.iter().filter(|change| change.verb == verb).count();
    let breaking = changes.iter().filter(|change| change.breaking).count();
    text.push_str(&format!("# {} added, {} removed, {} changed, {breaking} breaking\n", count(Verb::Added), count(Verb::Removed), count(Verb::Changed)));
    text
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    /// The one command the command tests split apart: three keys, one required, one with a word list.
    fn sample_command() -> Command {
        Command::of(
            "a.b",
            "A label",
            vec![Key::raw("one", false, "bool", None), Key::raw("two", true, "string", None), Key::raw("mode", false, "enum", Some(&["on", "off"]))],
        )
    }

    /// The changes between a surface of one command and the same surface with `edit` applied to it.
    fn one_command(edit: impl FnOnce(&mut Command)) -> Vec<Change> {
        command_changes(|_| {}, edit)
    }

    /// A surface of [`sample_command`] alone, with `mark` set on it.
    fn sample_surface(mark: fn(&mut Command)) -> Surface {
        let mut command = sample_command();
        mark(&mut command);
        Surface::of(vec![command], vec![])
    }

    /// [`one_command`] with `mark` set on the command on both sides.
    fn command_changes(mark: fn(&mut Command), edit: impl FnOnce(&mut Command)) -> Vec<Change> {
        let old = sample_surface(mark);
        let mut new = old.clone();
        edit(new.commands.first_mut().unwrap());
        compare(&old, &new)
    }

    /// Each mark that keeps a command from apps, alone and both together: the confinement's refusal, the
    /// plugin's withholding.
    const COMMAND_MARKS: [fn(&mut Command); 3] =
        [|c| c.refused_under_confinement = true, |c| c.withheld_by_plugin = true, |c| (c.refused_under_confinement, c.withheld_by_plugin) = (true, true)];

    /// The key at `at` of the command being edited.
    fn key_at(command: &mut Command, at: usize) -> &mut Key {
        command.keys.get_mut(at).unwrap()
    }

    /// The one tool the tool tests split apart, open to apps: two properties, one required.
    fn sample_tool() -> Tool {
        Tool::of("t", json!({"type": "object", "properties": {"x": {"type": "integer", "description": "d"}, "y": {"type": "string"}}, "required": ["x"]}))
    }

    fn one_tool(edit: impl FnOnce(&mut Tool)) -> Vec<Change> {
        let old = Surface::of(vec![], vec![sample_tool()]);
        let mut new = old.clone();
        edit(new.tools.first_mut().unwrap());
        compare(&old, &new)
    }

    /// The changes when the one tool's input schema has `value` at the JSON pointer `at`.
    fn input_set(at: &str, value: Value) -> Vec<Change> {
        one_tool(|t| {
            let (parent, last) = at.rsplit_once('/').unwrap();
            let slot = if parent.is_empty() { Some(&mut t.input_schema) } else { t.input_schema.pointer_mut(parent) };
            slot.unwrap().as_object_mut().unwrap().insert(last.to_string(), value);
        })
    }

    fn only(changes: &[Change]) -> (&str, Verb, &str, bool) {
        assert_eq!(changes.len(), 1, "{changes:?}");
        let change = changes.first().unwrap();
        (change.subject.as_str(), change.verb, change.detail.as_str(), change.breaking)
    }

    #[test]
    fn the_same_surface_has_no_change() {
        let same = Surface::of(vec![Command::of("a", "A label", vec![Key::raw("k", true, "bool", None)])], vec![Tool::of("t", json!({}))]);
        assert!(compare(&same, &same).is_empty());
        assert!(!is_breaking(&[]));
    }

    #[test]
    fn a_surface_whose_header_moved_has_no_change() {
        // `Surface::of` gives every test the same header, so this test moves it on purpose: the app, the
        // engine's version and the pin name the two surfaces, not the API an app calls.
        let old = Surface::of(vec![Command::of("a", "A label", vec![Key::raw("k", true, "bool", None)])], vec![Tool::of("t", json!({}))]);
        let mut moved = old.clone();
        moved.app = "othercraft".to_string();
        moved.engine_version = "9.9.9".to_string();
        moved.pin = "fedcba98".to_string();
        assert!(compare(&old, &moved).is_empty());
    }

    #[test]
    fn a_removed_command_or_tool_breaks_and_an_added_one_does_not() {
        let both = Surface::of(
            vec![Command::of("a", "A label", vec![]), Command::of("b", "A label", vec![])],
            vec![Tool::of("t", json!({})), Tool::of("u", json!({}))],
        );
        let fewer = Surface::of(vec![Command::of("a", "A label", vec![])], vec![Tool::of("t", json!({}))]);
        let removed = compare(&both, &fewer);
        assert_eq!(
            removed.iter().map(|c| (c.kind, c.subject.as_str(), c.verb, c.breaking)).collect::<Vec<_>>(),
            [(Kind::Command, "b", Verb::Removed, true), (Kind::Tool, "u", Verb::Removed, true)]
        );
        let added = compare(&fewer, &both);
        assert_eq!(
            added.iter().map(|c| (c.kind, c.subject.as_str(), c.verb, c.breaking)).collect::<Vec<_>>(),
            [(Kind::Command, "b", Verb::Added, false), (Kind::Tool, "u", Verb::Added, false)]
        );
        assert!(is_breaking(&removed) && !is_breaking(&added));
    }

    #[test]
    fn a_key_that_is_gone_breaks_and_a_new_one_breaks_only_when_required() {
        assert_eq!(only(&one_command(|c| drop(c.keys.remove(0)))), ("a.b:one", Verb::Removed, "", true));
        assert_eq!(only(&one_command(|c| c.keys.push(Key::raw("three", false, "bool", None)))), ("a.b:three", Verb::Added, "", false));
        assert_eq!(only(&one_command(|c| c.keys.push(Key::raw("three", true, "bool", None)))), ("a.b:three", Verb::Added, "", true));
    }

    #[test]
    fn a_key_that_became_required_breaks_and_one_that_became_optional_does_not() {
        assert_eq!(only(&one_command(|c| key_at(c, 0).required = true)), ("a.b:one", Verb::Changed, "required false -> true", true));
        assert_eq!(only(&one_command(|c| key_at(c, 1).required = false)), ("a.b:two", Verb::Changed, "required true -> false", false));
    }

    #[test]
    fn a_key_whose_type_changed_breaks_in_either_direction() {
        assert_eq!(only(&one_command(|c| key_at(c, 0).key_type = "json".to_string())), ("a.b:one", Verb::Changed, "type bool -> json", true));
        assert_eq!(only(&one_command(|c| key_at(c, 1).key_type = "number".to_string())), ("a.b:two", Verb::Changed, "type string -> number", true));
    }

    #[test]
    fn an_enum_word_that_is_gone_breaks_and_one_that_is_new_does_not() {
        assert_eq!(only(&one_command(|c| *key_at(c, 2) = Key::raw("mode", false, "enum", Some(&["on"])))), ("a.b:mode", Verb::Changed, "values -off", true));
        assert_eq!(
            only(&one_command(|c| *key_at(c, 2) = Key::raw("mode", false, "enum", Some(&["on", "off", "auto"])))),
            ("a.b:mode", Verb::Changed, "values +auto", false)
        );
        assert_eq!(
            only(&one_command(|c| *key_at(c, 2) = Key::raw("mode", false, "enum", Some(&["on", "auto"])))),
            ("a.b:mode", Verb::Changed, "values -off +auto", true)
        );
        assert!(one_command(|c| *key_at(c, 2) = Key::raw("mode", false, "enum", Some(&["off", "on"]))).is_empty(), "the order of the words is no change");
    }

    /// The changes of the one key `mode` of a command whose aliases were `old` and are `new`, through the
    /// comparison a command's keys and a method's keys share.
    fn alias_changes(old: &[(&str, &str)], new: &[(&str, &str)]) -> Vec<Change> {
        let command = |aliases: &[(&str, &str)]| {
            let aliases = aliases.iter().map(|(name, of)| Alias { name: (*name).to_string(), of: (*of).to_string() }).collect();
            vec![Key { aliases, ..Key::raw("mode", false, "enum", Some(&["on", "off"])) }]
        };
        compare_keys(Kind::Command, "a.b", &command(old), &command(new))
    }

    #[test]
    fn an_alias_that_is_no_longer_stated_breaks_and_one_that_is_new_does_not() {
        assert_eq!(only(&alias_changes(&[("disable", "off")], &[])), ("a.b:mode", Verb::Changed, "aliases -disable", true));
        assert_eq!(only(&alias_changes(&[], &[("disable", "off")])), ("a.b:mode", Verb::Changed, "aliases +disable", false));
        assert!(alias_changes(&[("disable", "off")], &[("disable", "off")]).is_empty());
    }

    #[test]
    fn an_alias_that_selects_another_word_breaks() {
        assert_eq!(only(&alias_changes(&[("disable", "off")], &[("disable", "on")])), ("a.b:mode", Verb::Changed, "aliases ~disable off -> on", true));
        // A retarget beside a new alias is one change, and breaks because of the retarget.
        assert_eq!(
            only(&alias_changes(&[("disable", "off")], &[("disable", "on"), ("stop", "off")])),
            ("a.b:mode", Verb::Changed, "aliases ~disable off -> on +stop", true)
        );
    }

    /// The module docs are where the diff states what breaks an app, so they state the alias rule whole
    /// and inside that list: a stated alias the engine stops stating breaks, one that keeps its spelling
    /// and selects another word makes the same request do something else, and one the text comes to
    /// state is compatible. A judgement dropped from the docs, reworded, or moved out of the list fails here.
    #[test]
    fn the_module_docs_state_the_alias_rule() {
        let doc = include_str!("diff.rs").split("#[cfg(test)]").next().unwrap();
        let breaks = doc.split("Everything else is compatible").next().unwrap();
        for words in [
            "An alias the engine's text stated beside an enum word that it stops stating",
            "keeps its spelling and selects another word makes the same request do something",
            "One it comes to state is compatible.",
        ] {
            assert!(breaks.contains(words), "the module docs' list of what breaks says: {words}");
        }
    }

    #[test]
    fn a_key_that_gains_or_loses_its_whole_word_list_breaks() {
        // The schema leaves `values` optional, so a file may list no words for a key at all:
        // then the rules read no shape there, and such a change breaks.
        assert_eq!(only(&one_command(|c| key_at(c, 2).values = None)), ("a.b:mode", Verb::Changed, "values [on,off] -> none", true));
        let bare = Surface::of(vec![Command::of("a.b", "A label", vec![Key::raw("mode", false, "enum", None)])], vec![]);
        let with_words = Surface::of(vec![Command::of("a.b", "A label", vec![Key::raw("mode", false, "enum", Some(&["on", "off"]))])], vec![]);
        assert_eq!(only(&compare(&bare, &with_words)), ("a.b:mode", Verb::Changed, "values none -> [on,off]", true));
        let plain = Surface::of(vec![Command::of("a.b", "A label", vec![Key::raw("mode", false, "json", None)])], vec![]);
        let mut on_json = plain.clone();
        on_json.commands.first_mut().unwrap().keys.first_mut().unwrap().values = Some(vec!["x".to_string()]);
        assert_eq!(only(&compare(&plain, &on_json)), ("a.b:mode", Verb::Changed, "values none -> [x]", true));
        assert!(compare(&plain, &plain).is_empty(), "no word list on either side is no change");
    }

    #[test]
    fn keys_in_another_order_break_and_a_new_optional_key_anywhere_does_not() {
        assert_eq!(only(&one_command(|c| c.keys.swap(0, 1))), ("a.b", Verb::Changed, "key order one,two,mode -> two,one,mode", true));
        // Every call names its arguments, so a new optional key takes no other's place wherever it goes:
        // first, between two, or after all of them.
        for at in [0, 2, 3] {
            let added = one_command(|c| c.keys.insert(at, Key::raw("new", false, "bool", None)));
            assert_eq!(only(&added), ("a.b:new", Verb::Added, "", false), "a new key at {at}");
        }
        // The keys the command keeps are weighed among themselves, a new key between them or not.
        let both = one_command(|c| {
            c.keys.swap(0, 1);
            c.keys.insert(1, Key::raw("new", false, "bool", None));
        });
        assert_eq!(
            both.iter().map(|change| (change.subject.as_str(), change.detail.as_str(), change.breaking)).collect::<Vec<_>>(),
            [("a.b", "key order one,two,mode -> two,new,one,mode", true), ("a.b:new", "", false)]
        );
        assert!(one_command(|c| drop(c.keys.remove(0))).iter().all(|change| change.kind == Kind::Key), "a key that is gone is judged on its own");
    }

    #[test]
    fn a_new_label_journal_flag_ignores_comp_mark_or_params_text_is_compatible() {
        assert_eq!(only(&one_command(|c| c.label = "Another".to_string())), ("a.b", Verb::Changed, "label \"A label\" -> \"Another\"", false));
        assert_eq!(only(&one_command(|c| c.journal = false)), ("a.b", Verb::Changed, "journal true -> false", false));
        assert_eq!(only(&one_command(|c| c.ignores_comp = true)), ("a.b", Verb::Changed, "ignoresComp false -> true", false));
        assert_eq!(only(&command_changes(|c| c.ignores_comp = true, |c| c.ignores_comp = false)), ("a.b", Verb::Changed, "ignoresComp true -> false", false));
        assert_eq!(only(&one_command(|c| c.params = "{x}\ttext\n".to_string())), ("a.b", Verb::Changed, "params \"{}\" -> \"{x}\\ttext\\n\"", false));
    }

    /// The method table's judgements (module docs): a method or a tool that came to change the document
    /// breaks and one that came to leave it alone does not, a method whose progress flipped breaks either
    /// way, a method that is gone breaks and a new one does not, and a method's keys are judged as a
    /// command's are.
    #[test]
    fn a_method_or_tool_that_came_to_change_the_document_or_a_method_whose_progress_flipped_breaks() {
        let get =
            |changes_document, progress| Method { name: "get".to_string(), progress, changes_document, keys: vec![Key::raw("layer", false, "ref", None)] };
        let with = |method: Method| Surface::of(vec![], vec![]).with_methods(vec![method]);
        let reads = with(get(false, false));
        assert_eq!(only(&compare(&reads, &with(get(true, false)))), ("get", Verb::Changed, "changesDocument false -> true", true));
        assert_eq!(only(&compare(&with(get(true, false)), &reads)), ("get", Verb::Changed, "changesDocument true -> false", false));
        assert_eq!(only(&compare(&reads, &with(get(false, true)))), ("get", Verb::Changed, "progress false -> true", true));
        assert_eq!(only(&compare(&with(get(false, true)), &reads)), ("get", Verb::Changed, "progress true -> false", true));
        let required = Method { keys: vec![Key::raw("layer", true, "ref", None)], ..get(false, false) };
        assert_eq!(only(&compare(&reads, &with(required))), ("get:layer", Verb::Changed, "required false -> true", true));
        let none = Surface::of(vec![], vec![]);
        assert_eq!(only(&compare(&reads, &none)), ("get", Verb::Removed, "", true));
        assert_eq!(only(&compare(&none, &reads)), ("get", Verb::Added, "", false));
        let read_only = Surface::of(vec![], vec![Tool { changes_document: false, ..sample_tool() }]);
        assert_eq!(only(&compare(&read_only, &Surface::of(vec![], vec![sample_tool()]))), ("t", Verb::Changed, "changesDocument false -> true", true));
        assert_eq!(only(&one_tool(|t| t.changes_document = false)), ("t", Verb::Changed, "changesDocument true -> false", false));
    }

    /// The changes between a surface of one door, a `frame` that takes `scale` and reads the document alone,
    /// and the same surface with `edit` applied to its doors.
    fn one_door(edit: impl FnOnce(&mut Vec<Door>)) -> Vec<Change> {
        let keys = vec![Key::raw("scale", false, "number", None)];
        let door = Door { name: "frame".to_string(), call: "frame".to_string(), changes_document: false, keys };
        let old = Surface::of(vec![], vec![]).with_doors(vec![door]);
        let mut new = old.clone();
        edit(&mut new.doors);
        compare(&old, &new)
    }

    #[test]
    fn a_door_that_is_gone_breaks() {
        let changes = one_door(Vec::clear);
        assert_eq!(only(&changes), ("frame", Verb::Removed, "", true));
        assert_eq!(report(&changes), "breaking\tremoved\tdoor\tframe\t\n# 0 added, 1 removed, 0 changed, 1 breaking\n");
    }

    #[test]
    fn a_new_door_does_not_break() {
        assert_eq!(only(&one_door(|doors| doors.push(Door { name: "present".to_string(), ..doors[0].clone() }))), ("present", Verb::Added, "", false));
    }

    #[test]
    fn a_doors_key_that_is_gone_breaks() {
        assert_eq!(only(&one_door(|doors| doors[0].keys.clear())), ("frame:scale", Verb::Removed, "", true));
    }

    #[test]
    fn a_doors_key_under_another_name_breaks() {
        let changes = one_door(|doors| doors[0].keys[0].name = "factor".to_string());
        assert_eq!(
            changes.iter().map(|change| (change.subject.as_str(), change.verb, change.breaking)).collect::<Vec<_>>(),
            [("frame:factor", Verb::Added, false), ("frame:scale", Verb::Removed, true)]
        );
    }

    #[test]
    fn a_doors_key_that_became_required_or_is_new_and_required_breaks() {
        assert_eq!(only(&one_door(|doors| doors[0].keys[0].required = true)), ("frame:scale", Verb::Changed, "required false -> true", true));
        assert_eq!(only(&one_door(|doors| doors[0].keys.push(Key::raw("comp", true, "ref", None)))), ("frame:comp", Verb::Added, "", true));
    }

    #[test]
    fn a_doors_new_optional_key_does_not_break() {
        assert_eq!(only(&one_door(|doors| doors[0].keys.push(Key::raw("comp", false, "ref", None)))), ("frame:comp", Verb::Added, "", false));
    }

    /// The words of a door's or a method's key are the one place that says what a call without it gets, and no
    /// `params` text carries them, so the key's own line shows them: a default that moved is read there.
    #[test]
    fn the_changed_words_of_a_doors_or_a_methods_key_are_listed_and_do_not_break() {
        let default = |key: &mut Key| key.doc = "left out, half\tsize".to_string();
        let expected = ("frame:scale", Verb::Changed, "doc \"\" -> \"left out, half\\tsize\"", false);
        assert_eq!(only(&one_door(|doors| default(&mut doors[0].keys[0]))), expected);
        let method = Method { name: "frame".to_string(), progress: false, changes_document: false, keys: vec![Key::raw("scale", false, "number", None)] };
        let old = Surface::of(vec![], vec![]).with_methods(vec![method]);
        let mut new = old.clone();
        default(&mut new.methods[0].keys[0]);
        assert_eq!(only(&compare(&old, &new)), expected);
    }

    #[test]
    fn a_door_sent_through_another_call_breaks() {
        assert_eq!(only(&one_door(|doors| doors[0].call = "present".to_string())), ("frame", Verb::Changed, "call \"frame\" -> \"present\"", true));
    }

    #[test]
    fn a_door_that_came_to_change_the_document_breaks_and_one_that_stopped_does_not() {
        let mut changes = one_door(|doors| doors[0].changes_document = true);
        assert_eq!(only(&changes), ("frame", Verb::Changed, "changesDocument false -> true", true));
        let changing =
            Surface::of(vec![], vec![]).with_doors(vec![Door { name: "f".to_string(), call: "f".to_string(), changes_document: true, keys: vec![] }]);
        let mut reading = changing.clone();
        reading.doors[0].changes_document = false;
        changes = compare(&changing, &reading);
        assert_eq!(only(&changes), ("f", Verb::Changed, "changesDocument true -> false", false));
    }

    #[test]
    fn the_params_text_is_not_listed_again_beside_the_key_change_it_carries() {
        let changes = one_command(|c| {
            c.keys.remove(0);
            c.params = "{two, mode}".to_string();
        });
        assert_eq!(only(&changes).0, "a.b:one");
    }

    #[test]
    fn a_key_whose_doc_moved_has_no_change_of_its_own() {
        // A key's `doc` is its piece of the command's `params` text, judged with the command and never as
        // a change of its own. Every test builder fixes the piece the same on both sides, so this is the
        // one test that moves it: a piece that moved while its text stands is no change an app sees.
        let changes = one_command(|c| key_at(c, 0).doc = "another piece".to_string());
        assert!(changes.is_empty(), "{changes:?}");
    }

    #[test]
    fn a_tool_that_became_bridge_only_breaks_and_one_that_stopped_does_not() {
        assert_eq!(only(&one_tool(|t| t.bridge_only = true)), ("t", Verb::Changed, "bridgeOnly false -> true", true));
        let mut only_bridge = Surface::of(vec![], vec![Tool::of("t", json!({}))]);
        only_bridge.tools.first_mut().unwrap().bridge_only = true;
        let open = Surface::of(vec![], vec![Tool::of("t", json!({}))]);
        assert_eq!(only(&compare(&only_bridge, &open)), ("t", Verb::Changed, "bridgeOnly true -> false", false));
    }

    /// Nothing that becomes of a tool no app can call breaks, whether it hides behind the bridge or the
    /// refusal: its changes stay listed, and none of them takes a call away, the other mark it gains
    /// included. `mark` sets on [`sample_tool`] the mark that keeps apps from it, before anything else
    /// becomes of it.
    fn nothing_is_lost_from_an_uncallable_tool(mark: fn(&mut Tool)) {
        let mut tool = sample_tool();
        mark(&mut tool);
        let old = Surface::of(vec![], vec![tool]);
        assert_eq!(only(&compare(&old, &Surface::of(vec![], vec![]))), ("t", Verb::Removed, "", false));
        let mut changed = old.clone();
        changed.tools.first_mut().unwrap().input_schema = json!({"type": "object", "properties": {}, "required": ["y"], "additionalProperties": false});
        let changes = compare(&old, &changed);
        assert_eq!(changes.len(), 3, "each change is still listed: {changes:?}");
        assert!(!is_breaking(&changes), "{changes:?}");
        let mut both = old.clone();
        let tool = both.tools.first_mut().unwrap();
        (tool.bridge_only, tool.refused_under_confinement) = (true, true);
        let gained = compare(&old, &both);
        assert_eq!(gained.len(), 1, "the one mark it lacked: {gained:?}");
        assert!(!is_breaking(&gained), "{gained:?}");
        let mut described = old.clone();
        described.tools.first_mut().unwrap().replies = vec![Reply { arguments: Map::new(), shape: Shape::default() }];
        assert_eq!(only(&compare(&described, &old)), ("t", Verb::Changed, "reply {} removed", false), "a reply no app can ask for");
    }

    #[test]
    fn nothing_that_becomes_of_a_tool_no_app_can_call_breaks() {
        nothing_is_lost_from_an_uncallable_tool(|tool| tool.bridge_only = true);
    }

    #[test]
    fn a_command_or_tool_that_became_refused_or_withheld_breaks_and_one_released_does_not() {
        // Becoming refused or withheld takes away a call the app made, as becoming `bridgeOnly` does:
        // each flip is judged on what the app could call before, both ways, for both kinds of entry.
        assert_eq!(only(&one_command(|c| c.refused_under_confinement = true)), ("a.b", Verb::Changed, "refusedUnderConfinement false -> true", true));
        assert_eq!(only(&one_command(|c| c.withheld_by_plugin = true)), ("a.b", Verb::Changed, "withheldByPlugin false -> true", true));
        assert_eq!(only(&one_tool(|t| t.refused_under_confinement = true)), ("t", Verb::Changed, "refusedUnderConfinement false -> true", true));
        let old = Surface::of(vec![Command::of("a.b", "A label", vec![]), Command::of("a.c", "A label", vec![])], vec![Tool::of("t", json!({}))]);
        let mut refused = old.clone();
        refused.commands.first_mut().unwrap().refused_under_confinement = true;
        refused.commands.last_mut().unwrap().withheld_by_plugin = true;
        refused.tools.first_mut().unwrap().refused_under_confinement = true;
        let released = compare(&refused, &old);
        assert_eq!(
            released.iter().map(|change| (change.subject.as_str(), change.detail.as_str(), change.breaking)).collect::<Vec<_>>(),
            [
                ("a.b", "refusedUnderConfinement true -> false", false),
                ("a.c", "withheldByPlugin true -> false", false),
                ("t", "refusedUnderConfinement true -> false", false)
            ],
            "ceasing to be refused or withheld only frees a call"
        );
    }

    #[test]
    fn a_step_the_batch_came_to_refuse_breaks_and_one_it_came_to_take_does_not() {
        // The command keeps its call either way: what an app loses is the step it put in a batch.
        assert_eq!(only(&one_command(|c| c.refused_in_batch = true)), ("a.b", Verb::Changed, "refusedInBatch false -> true", true));
        let old = Surface::of(vec![Command { refused_in_batch: true, ..Command::of("a.b", "A label", vec![]) }], vec![]);
        assert_eq!(
            only(&compare(&old, &Surface::of(vec![Command::of("a.b", "A label", vec![])], vec![]))),
            ("a.b", Verb::Changed, "refusedInBatch true -> false", false)
        );
    }

    /// Neither facade gives a command no app can call a method, so nothing that becomes of it breaks an
    /// app, whichever mark keeps it from apps: each edit that breaks a command an app can call, and the
    /// command's removal, is still listed for it, in the same words, and breaks nothing. So does the
    /// other mark, which takes away no call it had.
    #[test]
    fn nothing_that_becomes_of_a_command_no_app_can_call_breaks() {
        type Edit = fn(&mut Command);
        let edits: [(Edit, bool); 9] = [
            (|c| drop(c.keys.remove(0)), true),
            (|c| c.keys.push(Key::raw("three", true, "bool", None)), true),
            (|c| key_at(c, 0).required = true, true),
            (|c| key_at(c, 0).key_type = "json".to_string(), true),
            (|c| *key_at(c, 2) = Key::raw("mode", false, "enum", Some(&["on"])), true),
            (|c| key_at(c, 2).values = None, true),
            (|c| c.keys.swap(0, 1), true),
            (|c| key_at(c, 2).values = Some(vec!["on".to_string(), "off".to_string(), "auto".to_string()]), false),
            (|c| c.label = "Another label".to_string(), false),
        ];
        let listed =
            |changes: &[Change]| changes.iter().map(|change| (change.kind, change.subject.clone(), change.verb, change.detail.clone())).collect::<Vec<_>>();
        for (edit, breaking) in edits {
            let callable = one_command(edit);
            assert_eq!(is_breaking(&callable), breaking, "{callable:?}");
            for mark in COMMAND_MARKS {
                let uncallable = command_changes(mark, edit);
                assert!(!callable.is_empty() && listed(&uncallable) == listed(&callable), "{uncallable:?} lists {callable:?}");
                assert!(!is_breaking(&uncallable), "{uncallable:?}");
            }
        }
        let gone = Surface::of(vec![], vec![]);
        assert_eq!(only(&compare(&sample_surface(|_| {}), &gone)), ("a.b", Verb::Removed, "", true), "a command an app can call");
        for mark in COMMAND_MARKS {
            assert_eq!(only(&compare(&sample_surface(mark), &gone)), ("a.b", Verb::Removed, "", false), "it had no method to lose");
            for other in COMMAND_MARKS {
                assert!(!is_breaking(&command_changes(mark, other)), "another mark takes no call away");
            }
        }
    }

    #[test]
    fn nothing_that_becomes_of_a_refused_tool_breaks() {
        nothing_is_lost_from_an_uncallable_tool(|tool| tool.refused_under_confinement = true);
    }

    #[test]
    fn a_tool_input_that_it_no_longer_takes_breaks() {
        let removed = one_tool(|t| {
            t.input_schema.pointer_mut("/properties").unwrap().as_object_mut().unwrap().remove("y");
        });
        assert_eq!(only(&removed), ("t", Verb::Changed, "input `y` removed", true));
        assert_eq!(only(&input_set("/properties/x/type", json!("string"))), ("t", Verb::Changed, "input `x` changed", true));
        assert_eq!(only(&input_set("/required", json!(["x", "y"]))), ("t", Verb::Changed, "input `y` required", true));
        assert_eq!(
            only(&input_set("/required", json!(["x", "w"]))),
            ("t", Verb::Changed, "input `w` required", true),
            "a required name with no property still asks for it"
        );
        let required_new = one_tool(|t| {
            t.input_schema.pointer_mut("/properties").unwrap().as_object_mut().unwrap().insert("z".to_string(), json!({"type": "boolean"}));
            t.input_schema.as_object_mut().unwrap().insert("required".to_string(), json!(["x", "z"]));
        });
        assert_eq!(only(&required_new), ("t", Verb::Changed, "input `z` added", true));
        assert_eq!(only(&input_set("/additionalProperties", json!(false))), ("t", Verb::Changed, "input schema changed", true));
    }

    #[test]
    fn a_schema_in_a_shape_the_rules_do_not_read_is_compared_whole() {
        for (was, is) in [
            (json!({}), json!(false)),
            (json!({"required": ["x"]}), json!({"required": "x"})),
            (json!({"required": ["x"]}), json!({"required": ["x", 1]})),
            (json!({"properties": {}}), json!({"properties": true})),
            (json!({"dependentRequired": {"description": ["x"]}}), json!({"dependentRequired": {"description": ["y"]}})),
        ] {
            let changes = compare(&Surface::of(vec![], vec![Tool::of("t", was.clone())]), &Surface::of(vec![], vec![Tool::of("t", is.clone())]));
            assert!(is_breaking(&changes), "{was} -> {is}: {changes:?}");
        }
    }

    #[test]
    fn a_tool_input_that_it_takes_more_freely_or_describes_differently_does_not_break() {
        assert_eq!(only(&input_set("/required", json!([]))), ("t", Verb::Changed, "input `x` optional", false));
        assert_eq!(only(&input_set("/properties/z", json!({"type": "boolean"}))), ("t", Verb::Changed, "input `z` added", false));
        assert_eq!(only(&one_tool(|t| t.description = "Other.".to_string())), ("t", Verb::Changed, "description", false));
    }

    /// The words of a tool's input are listed, since a default that moved shows in them alone, and once: a
    /// property that came to take something else is listed for that.
    #[test]
    fn the_changed_words_of_a_tools_input_are_listed_once_and_do_not_break() {
        assert_eq!(only(&input_set("/properties/x/description", json!("another"))), ("t", Verb::Changed, "input `x` description", false));
        assert_eq!(only(&input_set("/properties/x", json!({"type": "string", "description": "another"}))), ("t", Verb::Changed, "input `x` changed", true));
        assert_eq!(only(&input_set("/description", json!("The whole input."))), ("t", Verb::Changed, "input schema description", false));
        let nested = |words: &str| Surface::of(vec![], vec![Tool::of("t", json!({"properties": {"keys": {"items": {"oneOf": [{"description": words}]}}}}))]);
        assert_eq!(only(&compare(&nested("d"), &nested("another"))), ("t", Verb::Changed, "input `keys` description", false));
        let optional_and_reworded = one_tool(|t| {
            t.input_schema =
                json!({"type": "object", "properties": {"x": {"type": "integer", "description": "another"}, "y": {"type": "string"}}, "required": []});
        });
        assert_eq!(
            optional_and_reworded.iter().map(|change| (change.detail.as_str(), change.breaking)).collect::<Vec<_>>(),
            [("input `x` description", false), ("input `x` optional", false)],
            "what a call without it now gets is in the words"
        );
        let required_and_reworded = one_tool(|t| {
            t.input_schema = json!({"type": "object", "properties": {"x": {"type": "integer", "description": "d"}, "y": {"type": "string", "description": "new"}}, "required": ["x", "y"]});
        });
        assert_eq!(
            required_and_reworded.iter().map(|change| (change.detail.as_str(), change.breaking)).collect::<Vec<_>>(),
            [("input `y` description", false), ("input `y` required", true)],
            "the words stand beside a property that came to be required too"
        );
    }

    /// Only a schema's own `description` is words. A property of that name, or of the name of a field that holds
    /// a value, is a property like any other, and a text under `description` in such a value is part of what the
    /// tool takes.
    #[test]
    fn a_name_or_a_value_in_a_tools_input_is_not_taken_for_its_words() {
        let change = |was: Value, is: Value| {
            let with = |property: Value| Surface::of(vec![], vec![Tool::of("t", json!({"properties": property}))]);
            let changes = compare(&with(was), &with(is));
            let (_, _, detail, breaking) = only(&changes);
            (detail.to_string(), breaking)
        };
        for name in ["description", "const", "default", "enum", "properties"] {
            let named = |kind: &str, words: &str| json!({ name: {"type": kind, "description": words} });
            assert_eq!(change(named("string", "d"), named("string", "another")), (format!("input `{name}` description"), false));
            assert_eq!(change(named("string", "d"), named("number", "d")), (format!("input `{name}` changed"), true));
            assert_eq!(change(named("string", "d"), named("number", "another")), (format!("input `{name}` changed"), true));
        }
        for value in ["const", "default", "enum"] {
            let holding = |text: &str| json!({"x": {value: [{"description": text}]}});
            assert_eq!(change(holding("a"), holding("b")), ("input `x` changed".to_string(), true), "{value}");
        }
        for names in ["patternProperties", "dependencies", "dependentSchemas", "$defs", "definitions"] {
            let holding = |words: &str, required: &str| json!({"x": {names: {"default": {"description": words, "required": [required]}}}});
            assert_eq!(change(holding("a", "k"), holding("b", "k")), ("input `x` description".to_string(), false), "{names}");
            assert_eq!(change(holding("a", "k"), holding("a", "l")), ("input `x` changed".to_string(), true), "{names}");
        }
    }

    #[test]
    fn the_report_is_sorted_one_line_per_change_and_ends_in_a_count() {
        let old = Surface::of(
            vec![Command::of("b", "A label", vec![]), Command::of("a", "A label", vec![Key::raw("k", false, "bool", None)])],
            vec![Tool::of("t", json!({}))],
        );
        let new = Surface::of(vec![Command::of("c", "A label", vec![]), Command::of("a", "A label", vec![Key::raw("k", true, "bool", None)])], vec![]);
        let text = report(&compare(&old, &new));
        assert_eq!(
            text,
            "breaking\tremoved\tcommand\tb\t\ncompatible\tadded\tcommand\tc\t\nbreaking\tchanged\tkey\ta:k\trequired false -> true\nbreaking\tremoved\ttool\tt\t\n# 1 added, 2 removed, 1 changed, 3 breaking\n"
        );
        assert_eq!(report(&[]), "# 0 added, 0 removed, 0 changed, 0 breaking\n");
        assert_eq!(text, report(&compare(&old, &new)), "the same surfaces, the same report");
    }

    #[test]
    fn text_from_a_surface_is_escaped_so_each_change_is_one_line_of_five_fields() {
        let odd = "a\tb\nc\rd";
        let old = Surface::of(
            vec![
                Command::of(
                    odd,
                    "A label",
                    vec![Key::raw(odd, false, odd, None), Key::raw("w", false, "enum", Some(&[odd, "v"])), Key::raw("k", false, "bool", None)],
                ),
                Command::of("gone", "A label", vec![]),
            ],
            vec![Tool::of(odd, json!({"properties": {odd: {}}, "required": []}))],
        );
        let mut new = old.clone();
        let edited = new.commands.first_mut().unwrap();
        edited.label = odd.to_string();
        edited.keys = vec![Key::raw("k", false, "bool", None), Key::raw(odd, false, "json", None), Key::raw("w", false, "enum", Some(&["v"]))];
        new.commands.pop();
        new.tools = vec![Tool::of(odd, json!({"properties": {odd: {}}, "required": [odd]}))];
        let changes = compare(&old, &new);
        let text = report(&changes);
        let lines: Vec<&str> = text.lines().collect();
        assert_eq!(lines.len(), changes.len() + 1, "{text}");
        assert!(lines.iter().filter(|line| !line.starts_with('#')).all(|line| line.split('\t').count() == 5), "{text}");
        for kind in ["key order", "type ", "values -", "label ", "required"] {
            assert!(changes.iter().any(|change| change.detail.contains(kind)), "{kind} is among them: {text}");
        }
    }

    /// The changes when the one tool's reply of no arguments, described as `old` at one pin, comes to be described
    /// as `new` at the next, each written as the descriptions' file writes one.
    fn reply_changes(old: Value, new: Value) -> Vec<Change> {
        reply_changes_at("4567cdef", old, new)
    }

    /// [`reply_changes`], the new description being the engine's at `pin`, where the old one is at
    /// [`Surface::of`]'s.
    fn reply_changes_at(pin: &str, old: Value, new: Value) -> Vec<Change> {
        let with = |shape: Value| {
            Surface::of(vec![], vec![Tool { replies: vec![Reply { arguments: Map::new(), shape: serde_json::from_value(shape).unwrap() }], ..sample_tool() }])
        };
        compare(&with(old), &Surface { pin: pin.to_string(), ..with(new) })
    }

    /// A reply of an object with a field `kind` of two words, an optional field `note` of text, a list `items` of
    /// numbers and a list `children` of the object again.
    fn sample_reply() -> Value {
        json!({"types": ["object"], "fields": {
            "kind": {"types": ["string"], "words": ["Solid", "Text"]},
            "note": {"types": ["string"], "optional": true},
            "items": {"types": ["array"], "items": {"types": ["number"]}},
            "children": {"types": ["array"], "items": {"recursive": true}},
        }})
    }

    /// The changes when `edit` is made to [`sample_reply`].
    fn sample_reply_edited(edit: impl FnOnce(&mut Value)) -> Vec<Change> {
        let mut new = sample_reply();
        edit(&mut new);
        reply_changes(sample_reply(), new)
    }

    #[test]
    fn a_reply_of_a_type_or_a_word_its_old_description_did_not_give_breaks_and_one_that_narrows_does_not() {
        assert_eq!(
            only(&sample_reply_edited(|r| r["fields"]["kind"]["types"] = json!(["null", "string"]))),
            ("t", Verb::Changed, "reply {} /fields/kind: types +null", true)
        );
        assert_eq!(
            only(&sample_reply_edited(|r| r["fields"]["note"]["types"] = json!([]))),
            ("t", Verb::Changed, "reply {} /fields/note: types -string", false)
        );
        assert_eq!(
            only(&sample_reply_edited(|r| r["fields"]["kind"]["words"] = json!(["Image", "Solid", "Text"]))),
            ("t", Verb::Changed, "reply {} /fields/kind: words +Image", true)
        );
        assert_eq!(
            only(&sample_reply_edited(|r| r["fields"]["kind"]["words"] = json!(["Solid"]))),
            ("t", Verb::Changed, "reply {} /fields/kind: words -Text", false)
        );
    }

    /// Words that only came in another order are the same words: a reader that took one of them takes it
    /// still. The order of the words of a reply is no change, not even one the diff reports.
    #[test]
    fn words_of_a_reply_that_only_came_in_another_order_are_no_change() {
        assert!(sample_reply_edited(|r| r["fields"]["kind"]["words"] = json!(["Text", "Solid"])).is_empty(), "the order of the words is no change");
    }

    #[test]
    fn any_text_where_words_were_breaks_and_words_where_any_text_was_do_not() {
        assert_eq!(
            only(&sample_reply_edited(|r| drop(r["fields"]["kind"].as_object_mut().unwrap().remove("words")))),
            ("t", Verb::Changed, "reply {} /fields/kind: words [Solid,Text] -> none", true)
        );
        assert_eq!(
            only(&sample_reply_edited(|r| r["fields"]["note"]["words"] = json!(["Draft"]))),
            ("t", Verb::Changed, "reply {} /fields/note: words none -> [Draft]", false)
        );
        // A field that takes no text any more takes none of its words either: its types say what changed.
        assert_eq!(
            only(&sample_reply_edited(|r| r["fields"]["kind"] = json!({"types": ["number"]}))),
            ("t", Verb::Changed, "reply {} /fields/kind: types -string +number", true)
        );
    }

    #[test]
    fn a_field_every_reply_held_that_is_gone_or_may_be_left_out_breaks_and_a_new_field_does_not() {
        assert_eq!(
            only(&sample_reply_edited(|r| drop(r["fields"].as_object_mut().unwrap().remove("kind")))),
            ("t", Verb::Changed, "reply {} /fields/kind: removed", true)
        );
        assert_eq!(
            only(&sample_reply_edited(|r| r["fields"]["kind"]["optional"] = json!(true))),
            ("t", Verb::Changed, "reply {} /fields/kind: optional", true)
        );
        assert_eq!(
            only(&sample_reply_edited(|r| drop(r["fields"].as_object_mut().unwrap().remove("note")))),
            ("t", Verb::Changed, "reply {} /fields/note: removed", false)
        );
        assert_eq!(
            only(&sample_reply_edited(|r| drop(r["fields"]["note"].as_object_mut().unwrap().remove("optional")))),
            ("t", Verb::Changed, "reply {} /fields/note: required", false)
        );
        for new in [json!({"types": ["string"]}), json!({"types": ["number"], "optional": true})] {
            assert_eq!(
                only(&sample_reply_edited(|r| r["fields"]["added/~\t"] = new)),
                ("t", Verb::Changed, "reply {} /fields/added~1~0\\t: added", false),
                "a new field, its name a token of the pointer and escaped for the report's line"
            );
        }
    }

    #[test]
    fn items_or_entries_the_old_description_held_none_of_break_and_none_held_any_more_do_not() {
        let bare = json!({"types": ["object"], "fields": {"list": {"types": ["array"]}}});
        let listed = json!({"types": ["object"], "fields": {"list": {"types": ["array"], "items": {"types": ["number"]}}}});
        assert_eq!(only(&reply_changes(bare.clone(), listed.clone())), ("t", Verb::Changed, "reply {} /fields/list/items: added", true));
        assert_eq!(only(&reply_changes(listed, bare.clone())), ("t", Verb::Changed, "reply {} /fields/list/items: removed", false));
        let keyed = json!({"types": ["object"], "fields": {"list": {"types": ["array"]}}, "entries": {"types": ["number"]}});
        assert_eq!(only(&reply_changes(bare.clone(), keyed.clone())), ("t", Verb::Changed, "reply {} /entries: added", true));
        assert_eq!(only(&reply_changes(keyed.clone(), bare)), ("t", Verb::Changed, "reply {} /entries: removed", false));
        let mut wider = keyed.clone();
        wider["entries"]["types"] = json!(["null", "number"]);
        assert_eq!(only(&reply_changes(keyed, wider)), ("t", Verb::Changed, "reply {} /entries: types +null", true), "entries are judged as any value");
    }

    /// At one pin the one engine answers both, so a description that says more of a reply is the corpus reaching
    /// further, and breaks no reader, where the same change between two pins does; a command's replies are judged so
    /// as a tool's are.
    #[test]
    fn a_description_that_says_more_breaks_between_two_pins_and_never_at_one() {
        let one_pin = Surface::of(vec![], vec![]).pin;
        let old = json!({"types": ["object"], "fields": {
            "kind": {"types": ["string"], "words": ["Solid"]},
            "matte": {"types": ["null"]},
            "keys": {"types": ["array"], "items": {}},
            "times": {"types": ["object"]},
            "value": {"types": ["array"]},
            "label": {"types": ["string"], "words": ["Red"]},
        }});
        let mut new = old.clone();
        new["fields"]["kind"] = json!({"types": ["string"], "words": ["Solid", "Text"], "optional": true});
        new["fields"]["matte"] = json!({"types": ["null", "object"], "fields": {"layer": {"types": ["number"]}}});
        new["fields"]["keys"]["items"] = json!({"types": ["number"]});
        new["fields"]["times"]["entries"] = json!({"types": ["number"]});
        new["fields"]["value"]["items"] = json!({"types": ["number"]});
        new["fields"]["label"] = json!({"types": ["string"]});
        let judged = |changes: Vec<Change>| changes.into_iter().map(|change| (change.detail, change.breaking)).collect::<Vec<_>>();
        let between = [
            ("reply {} /fields/keys/items: types +number", true),
            ("reply {} /fields/kind: optional", true),
            ("reply {} /fields/kind: words +Text", true),
            ("reply {} /fields/label: words [Red] -> none", true),
            ("reply {} /fields/matte/fields/layer: added", false),
            ("reply {} /fields/matte: types +object", true),
            ("reply {} /fields/times/entries: added", true),
            ("reply {} /fields/value/items: added", true),
        ];
        assert_eq!(judged(reply_changes(old.clone(), new.clone())), between.map(|(what, breaking)| (what.to_string(), breaking)));
        assert_eq!(judged(reply_changes_at(&one_pin, old.clone(), new)), between.map(|(what, _)| (what.to_string(), false)), "at one pin");
        let command = |shape: &Value| {
            let replies = vec![Reply { arguments: Map::new(), shape: serde_json::from_value(shape.clone()).unwrap() }];
            Surface::of(vec![Command { replies, ..Command::of("jobs.list", "Jobs", vec![]) }], vec![])
        };
        let (open, filled) = (json!({"types": ["array"], "items": {}}), json!({"types": ["array"], "items": {"types": ["object"]}}));
        assert_eq!(only(&compare(&command(&open), &command(&filled))), ("jobs.list", Verb::Changed, "reply {} /items: types +object", false));
    }

    /// At one pin a new description that refuses a reply the old one allowed says something else, not something more:
    /// each change of it is judged as between two pins, whether the reply lost what the gain stands in for, at the
    /// same place, or something elsewhere in it.
    #[test]
    fn a_description_that_refuses_what_the_old_one_allowed_breaks_at_one_pin_as_between_two() {
        let old = json!({"types": ["object"], "fields": {
            "kind": {"types": ["string"], "words": ["Solid", "Text"]},
            "name": {"types": ["string"]},
            "note": {"types": ["string"], "optional": true},
            "keys": {"types": ["array"], "items": {"types": ["number"]}},
            "times": {"types": ["object"], "entries": {"types": ["number"]}},
        }});
        let at_both = |edit: &dyn Fn(&mut Value)| {
            let mut new = old.clone();
            edit(&mut new["fields"]);
            let judged = |pin: &str| {
                let changes = reply_changes_at(pin, old.clone(), new.clone());
                changes.into_iter().map(|change| (change.detail, change.breaking)).collect::<Vec<_>>()
            };
            let (one, two) = (judged(&Surface::of(vec![], vec![]).pin), judged("4567cdef"));
            assert_eq!(one, two, "one pin, then two");
            one.into_iter().filter(|(_, breaking)| *breaking).map(|(what, _)| what.trim_start_matches("reply {} /fields/").to_string()).collect::<Vec<_>>()
        };
        // What stands in the place of what is gone: a type, a word, an item's type, an entry's type, a field of an object.
        assert_eq!(at_both(&|fields| fields["name"]["types"] = json!(["number"])), ["name: types -string +number"]);
        assert_eq!(at_both(&|fields| fields["kind"]["words"] = json!(["Image", "Solid"])), ["kind: words -Text +Image"]);
        assert_eq!(at_both(&|fields| fields["keys"]["items"]["types"] = json!(["string"])), ["keys/items: types -number +string"]);
        assert_eq!(at_both(&|fields| fields["times"]["entries"]["types"] = json!(["null"])), ["times/entries: types -number +null"]);
        assert_eq!(at_both(&|fields| drop(fields.as_object_mut().unwrap().remove("name"))), ["name: removed"]);
        // Each thing a description can allow no more makes a gain elsewhere in the reply break.
        let gained = ["name: types +null"];
        let less: [(&str, &dyn Fn(&mut Value)); 9] = [
            ("a word", &|fields| fields["kind"]["words"] = json!(["Solid"])),
            ("any text", &|fields| fields["note"]["words"] = json!(["Draft"])),
            ("a type", &|fields| fields["note"]["types"] = json!([])),
            ("a field a reply could leave out", &|fields| drop(fields.as_object_mut().unwrap().remove("note"))),
            ("a reply without the field", &|fields| drop(fields["note"].as_object_mut().unwrap().remove("optional"))),
            ("a reply without a field every one holds now", &|fields| fields["new"] = json!({"types": ["number"]})),
            ("items", &|fields| drop(fields["keys"].as_object_mut().unwrap().remove("items"))),
            ("entries", &|fields| drop(fields["times"].as_object_mut().unwrap().remove("entries"))),
            ("an object", &|fields| fields["times"] = json!({"types": ["null"]})),
        ];
        for (what, edit) in less {
            let broken = at_both(&|fields| {
                fields["name"]["types"] = json!(["null", "string"]);
                edit(fields);
            });
            let object = ["name: types +null", "times: types -object +null"];
            assert_eq!(broken, if what == "an object" { &object[..] } else { &gained[..] }, "{what}");
        }
    }

    /// What allows less of nothing the old description allowed is no such change: a new field a reply may leave out,
    /// or one every reply holds in an object the old description knew nothing of, and words of a text it knew none of.
    #[test]
    fn a_field_or_words_of_what_the_old_description_never_allowed_refuse_no_reply_of_it() {
        let old = json!({"types": ["object"], "fields": {"matte": {"types": ["null"]}, "mode": {"types": ["null"]}, "name": {"types": ["string"]}}});
        let mut new = old.clone();
        new["fields"]["matte"] = json!({"types": ["null", "object"], "fields": {"layer": {"types": ["number"]}}});
        new["fields"]["mode"] = json!({"types": ["null", "string"], "words": ["Add", "None"]});
        new["fields"]["note"] = json!({"types": ["string"], "optional": true});
        new["fields"]["name"]["types"] = json!(["null", "string"]);
        let changes = reply_changes_at(&Surface::of(vec![], vec![]).pin, old, new);
        assert_eq!(changes.len(), 6, "{changes:?}");
        assert!(!is_breaking(&changes), "{changes:?}");
    }

    /// One pin names one engine, never one CraftBridge: the project's identity, which the plugin itself puts in a
    /// reply, is judged at one pin as between two, and the engine's own values beside it as the engine's.
    #[test]
    fn what_the_plugin_puts_in_a_reply_is_judged_at_one_pin_as_between_two() {
        let old = json!({"types": ["object"], "fields": {craftbridge_effects::PROJECT_EPOCH_KEY: {"types": ["number"]}, "state": {"types": ["number"]}}});
        let mut new = old.clone();
        for name in [craftbridge_effects::PROJECT_EPOCH_KEY, "state"] {
            new["fields"][name]["types"] = json!(["null", "number"]);
        }
        let changes = reply_changes_at(&Surface::of(vec![], vec![]).pin, old, new);
        let judged: Vec<(&str, bool)> = changes.iter().map(|change| (change.detail.as_str(), change.breaking)).collect();
        assert_eq!(judged, [("reply {} /fields/projectEpoch: types +null", true), ("reply {} /fields/state: types +null", false)]);
    }

    /// The recursive node stands for the object that holds the list it lies in: a description that spells that
    /// object out where the other stands for it is judged against the object, and two that both stand for theirs
    /// are judged where those objects stand.
    /// An item of a list is no field and is never left out of its list, so the object a recursive node stands for
    /// is read without the presence its own field has: spelling that object out as the list's item, an object no
    /// reply leaves out, is no change, under an optional field as under any.
    #[test]
    fn a_recursive_node_under_an_optional_field_is_read_without_the_field_s_presence() {
        let node = |children: Value| {
            json!({"types": ["object"], "fields": {
                "name": {"types": ["string"]},
                "children": {"types": ["array"], "optional": true, "items": children},
            }})
        };
        let held = |node: Value| {
            let mut field = node;
            field["optional"] = json!(true);
            json!({"types": ["object"], "fields": {"properties": field}})
        };
        let (recursive, spelt_out) = (held(node(json!({"recursive": true}))), held(node(node(json!({"recursive": true})))));
        assert_eq!(reply_changes(recursive.clone(), spelt_out.clone()), Vec::<Change>::new(), "the node spelt out as an item");
        assert_eq!(reply_changes(spelt_out, recursive), Vec::<Change>::new(), "the item read as the node again");
    }

    /// The parts of a description that describe a kind of value (an object's fields and entries, a list's items, a
    /// text's words) ask nothing of a reader once the new reply can no longer be a value of that kind: the types say
    /// all that changed, and a narrowing breaks no reader. While the reply can still be one, they are judged.
    #[test]
    fn a_reply_that_can_no_longer_be_an_object_a_list_or_text_is_judged_by_its_types_alone() {
        let object = json!({"types": ["object", "null"], "fields": {"x": {"types": ["number"]}}, "entries": {"types": ["number"]}});
        assert_eq!(only(&reply_changes(object.clone(), json!({"types": ["null"]}))), ("t", Verb::Changed, "reply {}: types -object", false));
        assert_eq!(
            only(&reply_changes(object, json!({"types": ["object", "null"], "entries": {"types": ["number"]}}))),
            ("t", Verb::Changed, "reply {} /fields/x: removed", true),
            "a field every reply held is still required while the reply can be an object"
        );
        let list = json!({"types": ["array", "null"], "items": {"types": ["number"]}});
        assert_eq!(
            only(&reply_changes(list, json!({"types": ["null"], "items": {"types": ["string"]}}))),
            ("t", Verb::Changed, "reply {}: types -array", false)
        );
        let text = json!({"types": ["null", "string"], "words": ["A", "B"]});
        assert_eq!(only(&reply_changes(text, json!({"types": ["null"]}))), ("t", Verb::Changed, "reply {}: types -string", false));
    }

    #[test]
    fn a_recursive_node_is_judged_as_the_object_it_stands_for() {
        let spelt_out = |edit: fn(&mut Value)| {
            let mut node = sample_reply();
            edit(&mut node);
            let mut reply = sample_reply();
            reply["fields"]["children"]["items"] = node;
            reply
        };
        assert!(reply_changes(sample_reply(), spelt_out(|_| {})).is_empty(), "the node spelt out once is the same description");
        assert!(reply_changes(spelt_out(|_| {}), sample_reply()).is_empty());
        let widened = spelt_out(|node| node["fields"]["kind"]["words"] = json!(["Image", "Solid", "Text"]));
        assert_eq!(only(&reply_changes(sample_reply(), widened)), ("t", Verb::Changed, "reply {} /fields/children/items/fields/kind: words +Image", true));
        let mut both = sample_reply();
        both["fields"]["kind"]["words"] = json!(["Solid"]);
        assert_eq!(
            only(&reply_changes(sample_reply(), both)),
            ("t", Verb::Changed, "reply {} /fields/kind: words -Text", false),
            "judged once, where the node stands"
        );
        // A description recursive at its root stands for nothing a reader can read, so any change to it breaks.
        let nothing = json!({"recursive": true});
        assert_eq!(only(&reply_changes(nothing.clone(), sample_reply())), ("t", Verb::Changed, "reply {}: changed", true));
        assert!(reply_changes(nothing.clone(), nothing).is_empty());
    }

    #[test]
    fn a_form_of_a_reply_described_no_more_breaks_and_one_newly_described_does_not() {
        let flat: Map<String, Value> = [("flat".to_string(), json!(true))].into_iter().collect();
        let tree = Reply { arguments: Map::new(), shape: serde_json::from_value(sample_reply()).unwrap() };
        let both = Surface::of(vec![], vec![Tool { replies: vec![tree.clone(), Reply { arguments: flat, ..tree.clone() }], ..sample_tool() }]);
        let one = Surface::of(vec![], vec![Tool { replies: vec![tree], ..sample_tool() }]);
        assert_eq!(only(&compare(&both, &one)), ("t", Verb::Changed, r#"reply {\"flat\":true} removed"#, true));
        assert_eq!(only(&compare(&one, &both)), ("t", Verb::Changed, r#"reply {\"flat\":true} added"#, false));
        let jobs = |replies: Vec<Reply>| Surface::of(vec![Command { replies, ..Command::of("jobs.list", "Jobs", vec![]) }], vec![]);
        assert_eq!(
            only(&compare(&jobs(one.tools.first().unwrap().replies.clone()), &jobs(vec![]))),
            ("jobs.list", Verb::Changed, "reply {} removed", true),
            "a command's replies are judged as a tool's"
        );
    }

    #[test]
    fn a_tick_that_changed_or_is_gone_breaks_and_one_newly_given_does_not() {
        let at = |ticks: Option<i64>| Surface { ticks_per_second: ticks, ..Surface::of(vec![], vec![]) };
        let judged = |old, new| {
            compare(&at(old), &at(new)).into_iter().map(|change| (change.kind, change.subject, change.verb, change.detail, change.breaking)).collect::<Vec<_>>()
        };
        let tick = |verb: Verb, detail: &str, breaking: bool| [(Kind::Engine, "ticksPerSecond".to_string(), verb, detail.to_string(), breaking)];
        assert_eq!(judged(Some(254_016_000_000), Some(705_600_000)), tick(Verb::Changed, "254016000000 -> 705600000", true));
        assert_eq!(judged(Some(254_016_000_000), None), tick(Verb::Removed, "", true));
        assert_eq!(judged(None, Some(254_016_000_000)), tick(Verb::Added, "", false));
        assert!(judged(Some(1), Some(1)).is_empty());
        assert_eq!(
            report(&compare(&at(Some(2)), &at(Some(1)))),
            "breaking\tchanged\tengine\tticksPerSecond\t2 -> 1\n# 0 added, 0 removed, 1 changed, 1 breaking\n"
        );
    }
}
