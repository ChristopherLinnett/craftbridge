//! The shape of the API surface file, defined once: the generator builds a [`Surface`] and writes it, the
//! diff reads two back into the same types, so the shape the schema
//! (`plan/contracts/api-surface.schema.json`) describes is written in code here and nowhere else.
//!
//! A field the schema marks optional defaults when absent, so an older file still reads; a field the
//! schema requires is required here too, and a file without it is refused with the field named.
//!
//! The descriptions of the reads' replies the surface carries ([`Shape`]) are the conformance runner's: it
//! writes them into a file of its own, and the surface takes each as that file gives it
//! ([`crate::replies`]). Neither tool may depend on the other, so the model of a description — its types,
//! its reading and its writing — is defined once in `craftbridge-read-replies`, which both take: a key the
//! runner comes to write that the model does not read fails the regeneration, naming it, rather than reach
//! the surface in part.

pub(crate) use craftbridge_read_replies::{JsonType, Shape};

use crate::types::KeyType;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use std::collections::BTreeSet;

/// The whole surface of one pinned engine.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Surface {
    pub(crate) app: String,
    pub(crate) engine_version: String,
    pub(crate) pin: String,
    /// How many ticks the engine counts in a second, the unit some of its replies count time in: EffectCraft's
    /// own constant, as the engine the codegen links defines it. A file written before the field existed
    /// lacks it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) ticks_per_second: Option<i64>,
    pub(crate) commands: Vec<Command>,
    pub(crate) tools: Vec<Tool>,
    /// The methods the plugin's `request` and `request_with_progress` answer, which a file written before
    /// the section existed lacks.
    #[serde(default)]
    pub(crate) methods: Vec<Method>,
    /// The requests an app sends through a call other than those two, which a file written before the section
    /// existed lacks. They are a section of their own, not marked entries of `methods`, so a generator that
    /// knows nothing of them writes no method for a name `request` refuses.
    #[serde(default)]
    pub(crate) doors: Vec<Door>,
}

/// One method of the plugin's table: what a caller of the generic doors sends, as the table itself says.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Method {
    pub(crate) name: String,
    /// Whether it is answered by `request_with_progress`, so it reports progress and can be stopped.
    pub(crate) progress: bool,
    /// Whether a call can change the history or the state of the document ([`Tool::changes_document`]).
    pub(crate) changes_document: bool,
    /// The keys the method takes, as its parser refuses every other key by; for a method that hands its
    /// call to an engine command, that command's own keys.
    pub(crate) keys: Vec<Key>,
}

/// One request with keys that the plugin answers through a call of its own, as a rendered frame is, since
/// `request`'s JSON cannot carry one: what a caller of that call sends, as the plugin's own list says.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Door {
    /// The name the request is listed under, which is no method's.
    pub(crate) name: String,
    /// The call the request is sent through: two doors can share one, told apart by the keys they require.
    pub(crate) call: String,
    /// Whether a call can change the history or the state of the document ([`Tool::changes_document`]).
    pub(crate) changes_document: bool,
    /// The keys the door takes, as its parser refuses every other key by.
    pub(crate) keys: Vec<Key>,
}

/// One command of the registry.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub(crate) struct Command {
    pub(crate) id: String,
    pub(crate) label: String,
    pub(crate) params: String,
    pub(crate) journal: bool,
    /// Whether the engine refuses this command outright while file access is confined, as
    /// [`crate::refused`] reads it from the engine: an app's calls all go through the confinement, so
    /// the engine answers every call of a refused command with its refusal ([`Command::callable`]).
    #[serde(rename = "refusedUnderConfinement", default)]
    pub(crate) refused_under_confinement: bool,
    /// Whether the plugin's own door refuses this command whatever it is given, as
    /// `craftbridge_effects::withheld_outright` answers: every path an app's call takes passes that door
    /// before the engine, so every call of a withheld command is refused there ([`Command::callable`]).
    #[serde(rename = "withheldByPlugin", default)]
    pub(crate) withheld_by_plugin: bool,
    /// Whether the engine's batch command refuses a step of this command whatever the step holds, as
    /// [`crate::refused`] reads it from the batch: such a step runs in `run` alone, while a call of the
    /// command is answered as any other.
    #[serde(rename = "refusedInBatch", default)]
    pub(crate) refused_in_batch: bool,
    /// Whether the command acts in the active composition whatever `comp` names, as the codegen's probe
    /// reads it ([`crate::probe`]): the engine accepts `comp` on every command and leaves it to the command
    /// to read it, so a call of this one that names another composition acts in the active one all the
    /// same. Unset says nothing of where a command acts: one the probe could not decide is unset too.
    #[serde(rename = "ignoresComp", default)]
    pub(crate) ignores_comp: bool,
    /// The keys the `params` text lists, in its order, which a typed method keeps for its parameters, then
    /// the ones the probe found the command reads beyond them ([`crate::surface::keys_of`]).
    pub(crate) keys: Vec<Key>,
    /// What each form of the command's reply holds, where an app reads the document through it ([`Reply`]).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub(crate) replies: Vec<Reply>,
}

impl Command {
    /// Can an app call the command? CraftBridge runs the engine always confined and behind the plugin's
    /// door, so every call of a command the confinement or the door refuses outright is answered with
    /// that refusal: neither facade offers it a method, and nothing that becomes of it breaks an app.
    pub(crate) fn callable(&self) -> bool {
        !(self.refused_under_confinement || self.withheld_by_plugin)
    }
}

/// One key a command, a method or a door takes.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub(crate) struct Key {
    pub(crate) name: String,
    pub(crate) required: bool,
    /// The name of the key's [`crate::types::KeyType`].
    #[serde(rename = "type")]
    pub(crate) key_type: String,
    /// The words of an `enum`; no other type has any.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) values: Option<Vec<String>>,
    #[serde(default)]
    pub(crate) doc: String,
    /// The spellings the engine's own text states beside an `enum`'s words, each with the word it stands
    /// for: the words are the canonical spellings, and an alias is passed on as written. A key whose text
    /// states none has none, which says nothing of what the engine takes beyond its text.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub(crate) aliases: Vec<Alias>,
}

/// A spelling of an enum word that the engine's text gives beside it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct Alias {
    /// The alias as the engine takes it.
    pub(crate) name: String,
    /// The canonical word it stands for.
    pub(crate) of: String,
}

impl Key {
    /// The key that carries the typed `key_type`: the file names the type as [`KeyType::name`] spells it
    /// and holds an `enum`'s words in `values`, so every reader of a surface — the diff, a facade — finds
    /// the type and its words the same one way, and a typed rule and its file shape cannot drift apart.
    pub(crate) fn typed(name: &str, required: bool, key_type: &KeyType, doc: &str) -> Self {
        let values = match key_type {
            KeyType::Enum(words) => Some(words.clone()),
            _ => None,
        };
        let aliases = match key_type {
            KeyType::Enum(words) => crate::types::enum_aliases(doc, words).into_iter().map(|(name, of)| Alias { name, of }).collect(),
            _ => Vec::new(),
        };
        Key { name: name.to_string(), required, key_type: key_type.name().to_string(), values, doc: doc.to_string(), aliases }
    }
}

/// One tool of the catalogue.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Tool {
    pub(crate) name: String,
    #[serde(default)]
    pub(crate) description: String,
    #[serde(default)]
    pub(crate) bridge_only: bool,
    /// Whether the confinement refuses this tool outright on the headless engine CraftBridge runs, as
    /// [`crate::refused`] reads it from the engine: CraftBridge runs confined, so a refused tool is
    /// none an app can call. A `bridgeOnly` tool is never marked, though a bridged engine's
    /// confinement may refuse it too: the headless engine refuses it as bridge-only first.
    #[serde(default)]
    pub(crate) refused_under_confinement: bool,
    /// Whether a call of the tool can change the history or the state of the document. `false` is
    /// given only where the engine says the tool only reads, and a test runs every such tool over a
    /// document and compares both before and after; a file written before the mark existed says `true`,
    /// which asks a caller for a re-read and nothing worse.
    #[serde(default = "can_change")]
    pub(crate) changes_document: bool,
    pub(crate) input_schema: Value,
    /// What each form of the tool's reply holds, where an app reads the document through it ([`Reply`]).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub(crate) replies: Vec<Reply>,
}

/// One form of the reply of a read an app makes of the document, described: the arguments that pick the form,
/// beside those that name what is read (none for a read of one form, `{"flat": true}` for `get_layer`'s flat
/// one), and what its replies hold. Only those reads carry any, and a file written before them carries none.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Reply {
    pub(crate) arguments: Map<String, Value>,
    pub(crate) shape: Shape,
}

impl Reply {
    /// The form's arguments as compact JSON, its keys in order: what tells two forms of one read apart.
    pub(crate) fn form(&self) -> String {
        Value::Object(self.arguments.clone()).to_string()
    }
}

/// The mark of a tool no file says anything of: it can change the document.
fn can_change() -> bool {
    true
}

impl Tool {
    /// Can an app call the tool? CraftBridge runs the engine headless and always confined: a headless
    /// engine hides and refuses every `bridgeOnly` tool, which needs the desktop app's control channel,
    /// and the confinement answers every refused tool with its refusal before the tool runs.
    pub(crate) fn callable(&self) -> bool {
        !(self.bridge_only || self.refused_under_confinement)
    }
}

impl Surface {
    /// Read the text of a surface file.
    pub(crate) fn parse(text: &str) -> Result<Self, String> {
        let surface: Self = serde_json::from_str(text).map_err(|error| format!("not an API surface: {error}"))?;
        surface.ensure_unique()?;
        Ok(surface)
    }

    /// The surface as the text of its file: pretty-printed, objects with their keys in sorted order (what
    /// `serde_json` writes unless a build turns on its `preserve_order` feature, which the test of this
    /// text would then fail on), and ending in one newline. A struct would write its fields in the order
    /// it declares them, so the text goes through a [`Value`] first.
    pub(crate) fn render(&self) -> Result<String, String> {
        let value = serde_json::to_value(self).map_err(|error| format!("cannot write the surface as JSON: {error}"))?;
        let mut text = serde_json::to_string_pretty(&value).map_err(|error| format!("cannot write the surface as JSON: {error}"))?;
        text.push('\n');
        Ok(text)
    }

    /// Every command id, every tool, method and door name, and every key name of a command, a method or a door
    /// is there once: a surface is compared and typed by those names, and a name twice would leave one of its
    /// two entries unread.
    pub(crate) fn ensure_unique(&self) -> Result<(), String> {
        first_repeat(self.commands.iter().map(|command| command.id.as_str()))
            .map_or(Ok(()), |id| Err(format!("two commands are named `{id}`: the surface needs every id once")))?;
        first_repeat(self.tools.iter().map(|tool| tool.name.as_str()))
            .map_or(Ok(()), |name| Err(format!("two tools are named `{name}`: the surface needs every name once")))?;
        first_repeat(self.methods.iter().map(|method| method.name.as_str()))
            .map_or(Ok(()), |name| Err(format!("two methods are named `{name}`: the surface needs every name once")))?;
        first_repeat(self.doors.iter().map(|door| door.name.as_str()))
            .map_or(Ok(()), |name| Err(format!("two doors are named `{name}`: the surface needs every name once")))?;
        let methods = self.methods.iter().map(|method| ("method", &method.name, &method.keys));
        for (kind, name, keys) in methods.chain(self.doors.iter().map(|door| ("door", &door.name, &door.keys))) {
            if let Some(key) = first_repeat(keys.iter().map(|key| key.name.as_str())) {
                return Err(format!("{kind} `{name}` has two keys named `{key}`: a {kind} needs every key name once"));
            }
        }
        for command in &self.commands {
            if let Some(name) = first_repeat(command.keys.iter().map(|key| key.name.as_str())) {
                return Err(format!("`{}` has two keys named `{name}`: a command needs every key name once", command.id));
            }
        }
        let tools = self.tools.iter().map(|tool| ("tool", &tool.name, &tool.replies));
        for (kind, name, replies) in tools.chain(self.commands.iter().map(|command| ("command", &command.id, &command.replies))) {
            let forms: Vec<String> = replies.iter().map(Reply::form).collect();
            if let Some(form) = first_repeat(forms.iter().map(String::as_str)) {
                return Err(format!("the {kind} `{name}` describes two replies of the arguments {form}: a read needs every form described once"));
            }
        }
        Ok(())
    }
}

/// The first name that has already come by, if any does.
fn first_repeat<'a>(names: impl Iterator<Item = &'a str>) -> Option<&'a str> {
    let mut seen = BTreeSet::new();
    names.into_iter().find(|name| !seen.insert(*name))
}

#[cfg(test)]
impl Command {
    /// A command as a test writes one, journalled and with no `params` text of its own: every test module
    /// builds its commands here, so a field the surface gains is given its test value once.
    pub(crate) fn of(id: &str, label: &str, keys: Vec<Key>) -> Self {
        Command {
            id: id.to_string(),
            label: label.to_string(),
            params: "{}".to_string(),
            journal: true,
            refused_under_confinement: false,
            withheld_by_plugin: false,
            refused_in_batch: false,
            ignores_comp: false,
            keys,
            replies: Vec::new(),
        }
    }
}

#[cfg(test)]
impl Key {
    /// A key as a test writes one: its piece of the `params` text is its name and whether it may be left
    /// out, which is all the type rules and the facade read from a piece.
    pub(crate) fn of(name: &str, required: bool, key_type: KeyType) -> Self {
        Key::typed(name, required, &key_type, &format!("{name}{}", if required { "" } else { "?" }))
    }

    /// A key as its file spells it: its type a string, its words as given and no piece of `params` text.
    /// It is what the diff's tests compare, and the only way to write the shapes [`Key::typed`] cannot
    /// build: an `enum` with no words, a type string no rule reads, words beside a type that has none.
    /// This is the one place a test writes a key's fields, so a field the surface gains is given its test
    /// value once here, as [`Command::of`] does for commands.
    pub(crate) fn raw(name: &str, required: bool, key_type: &str, values: Option<&[&str]>) -> Self {
        let words = values.map(|list| list.iter().map(|word| (*word).to_string()).collect());
        Key { name: name.to_string(), required, key_type: key_type.to_string(), values: words, doc: String::new(), aliases: Vec::new() }
    }
}

#[cfg(test)]
impl Surface {
    /// A surface as a test writes one: the app, the version and the pin, which no diff rule reads, stand
    /// here, and the test writes only the commands and tools. Every test module builds its surfaces here,
    /// so a field the surface gains is given its test value once, as [`Command::of`] does for commands.
    pub(crate) fn of(commands: Vec<Command>, tools: Vec<Tool>) -> Self {
        Surface {
            app: "effectcraft".to_string(),
            engine_version: "1.2.3".to_string(),
            pin: "0123abcd".to_string(),
            ticks_per_second: None,
            commands,
            tools,
            methods: Vec::new(),
            doors: Vec::new(),
        }
    }

    /// The same surface with `methods` in it.
    pub(crate) fn with_methods(self, methods: Vec<Method>) -> Self {
        Surface { methods, ..self }
    }

    /// The same surface with `doors` in it.
    pub(crate) fn with_doors(self, doors: Vec<Door>) -> Self {
        Surface { doors, ..self }
    }
}

#[cfg(test)]
impl Tool {
    /// A tool as a test writes one: no description of its own, and open to apps, which is the tool the
    /// diff's rules on what an app loses judge; a test whose rule needs a `bridgeOnly` tool or one the
    /// confinement refuses says so on the tool it built. Every test module builds its tools here, so a
    /// field the surface gains is given its test value once, as [`Command::of`] does for commands.
    pub(crate) fn of(name: &str, input_schema: Value) -> Self {
        Tool {
            name: name.to_string(),
            description: String::new(),
            bridge_only: false,
            refused_under_confinement: false,
            changes_document: true,
            input_schema,
            replies: Vec::new(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn a_surface_is_written_with_its_keys_sorted_and_read_back_whole() {
        let mode = Key::typed("mode", false, &KeyType::Enum(vec!["on".to_string(), "off".to_string()]), "");
        let original = Surface::of(
            vec![Command::of("a.first", "A label", vec![mode, Key::typed("plain", false, &KeyType::Json, "")])],
            vec![Tool::of("undo", json!({"type": "object"}))],
        );
        let text = original.render().unwrap();
        assert!(text.starts_with("{\n  \"app\": \"effectcraft\",\n  \"commands\": ["), "{text}");
        assert!(text.ends_with("}\n") && !text.ends_with("\n\n"));
        assert!(text.find("\"doc\"") < text.find("\"name\"") && text.find("\"name\"") < text.find("\"required\""), "keys are sorted: {text}");
        assert!(!text.contains("\"values\": null"), "a key with no words writes none: {text}");
        assert_eq!(Surface::parse(&text).unwrap(), original);
    }

    #[test]
    fn what_the_schema_leaves_optional_defaults_and_what_it_requires_is_required() {
        let text = r#"{"app":"effectcraft","engineVersion":"1","pin":"0123abcd","commands":[{"id":"a","label":"l","params":"{}","journal":false,"keys":[{"name":"k","required":true,"type":"bool"}]}],"tools":[{"name":"t","inputSchema":{}}]}"#;
        let read = Surface::parse(text).unwrap();
        assert_eq!(read.commands.first().and_then(|command| command.keys.first()).map(|key| key.doc.as_str()), Some(""));
        assert_eq!(
            read.commands.first().map(|command| (
                command.refused_under_confinement,
                command.withheld_by_plugin,
                command.refused_in_batch,
                command.ignores_comp
            )),
            Some((false, false, false, false)),
            "a file written before the marks still reads"
        );
        assert_eq!(read.tools.first().map(|tool| (tool.description.as_str(), tool.bridge_only, tool.refused_under_confinement)), Some(("", false, false)));
        assert_eq!(
            (read.tools.first().map(|tool| tool.changes_document), read.methods.len(), read.doors.len()),
            (Some(true), 0, 0),
            "a file written before the marks, the methods and the doors reads a tool that can change the document, no methods and no doors"
        );
        assert_eq!(
            (read.ticks_per_second, read.tools.first().map(|tool| tool.replies.len()), read.commands.first().map(|command| command.replies.len())),
            (None, Some(0), Some(0)),
            "a file written before the tick and the replies reads as giving neither"
        );
        for missing in ["engineVersion", "pin", "commands", "tools", "app"] {
            let mut value: Value = serde_json::from_str(text).unwrap();
            value.as_object_mut().unwrap().remove(missing);
            let error = Surface::parse(&value.to_string()).unwrap_err();
            assert!(error.contains(missing), "{error}");
        }
    }

    #[test]
    fn text_that_is_no_surface_is_refused_with_a_reason() {
        for text in ["", "not json", "[]", "{}", "{\"app\": 1}"] {
            assert!(Surface::parse(text).unwrap_err().starts_with("not an API surface"), "{text:?}");
        }
    }

    #[test]
    fn a_name_twice_is_refused() {
        let twice = Surface::of(vec![Command::of("a", "A label", vec![]), Command::of("a", "A label", vec![])], vec![]);
        assert!(twice.ensure_unique().unwrap_err().contains("`a`"));
        let tools = Surface::of(vec![], vec![Tool::of("t", json!({"type": "object"})), Tool::of("t", json!({"type": "object"}))]);
        assert!(tools.ensure_unique().unwrap_err().contains("two tools are named `t`"));
        let json = Key::typed("k", false, &KeyType::Json, "");
        let keys = Surface::of(vec![Command::of("a", "A label", vec![json.clone(), json.clone()])], vec![]);
        assert!(keys.ensure_unique().unwrap_err().contains("two keys named `k`"));
        let door = |name: &str, keys: &[&str]| Door {
            name: name.to_string(),
            call: "frame".to_string(),
            changes_document: false,
            keys: keys.iter().map(|key| Key::raw(key, false, "number", None)).collect(),
        };
        let doors = |doors: Vec<Door>| Surface::of(vec![], vec![]).with_doors(doors).ensure_unique();
        assert!(doors(vec![door("frame", &[]), door("frame", &[])]).unwrap_err().contains("two doors are named `frame`"));
        assert!(doors(vec![door("frame", &["scale", "scale"])]).unwrap_err().contains("door `frame` has two keys named `scale`"));
        assert_eq!(doors(vec![door("frame", &["scale"]), door("template.frame", &["scale"])]), Ok(()));
        assert!(Surface::parse(&twice.render().unwrap()).is_err(), "a file is checked as it is read");
        let apart = Surface::of(
            vec![Command::of("a", "A label", vec![json.clone()]), Command::of("b", "A label", vec![json])],
            vec![Tool::of("t", json!({"type": "object"}))],
        );
        assert!(apart.ensure_unique().is_ok());
    }

    /// A read is compared form by form, by the arguments that pick each, so a form described twice is refused,
    /// as it is read, naming the tool or the command and the arguments; two forms of one read, and one form of
    /// two reads, are not.
    #[test]
    fn a_form_of_a_reply_described_twice_is_refused() {
        let reply = |arguments: Value| Reply { arguments: serde_json::from_value(arguments).unwrap(), shape: Shape::default() };
        let tool = |replies: Vec<Reply>| Tool { replies, ..Tool::of("get_layer", json!({})) };
        let command = |replies: Vec<Reply>| Command { replies, ..Command::of("jobs.list", "Jobs", vec![]) };
        let twice = Surface::of(vec![], vec![tool(vec![reply(json!({"flat": true})), reply(json!({"flat": true}))])]);
        let error = Surface::parse(&twice.render().unwrap()).unwrap_err();
        assert!(error.contains("the tool `get_layer` describes two replies of the arguments {\"flat\":true}"), "{error}");
        let twice = Surface::of(vec![command(vec![reply(json!({})), reply(json!({}))])], vec![]);
        assert!(twice.ensure_unique().unwrap_err().contains("the command `jobs.list` describes two replies of the arguments {}"));
        let apart = Surface::of(vec![command(vec![reply(json!({}))])], vec![tool(vec![reply(json!({})), reply(json!({"flat": true}))])]);
        assert_eq!(Surface::parse(&apart.render().unwrap()), Ok(apart));
    }

    /// A description is taken whole or not at all: a key no field of [`Shape`] or [`Reply`] reads is refused,
    /// naming it, wherever it stands in the description.
    #[test]
    fn a_description_of_a_reply_with_a_key_the_surface_does_not_read_is_refused_naming_it() {
        let surface = |reply: Value| json!({"app": "effectcraft", "engineVersion": "1", "pin": "0123abcd", "commands": [], "tools": [{"name": "t", "inputSchema": {}, "replies": [reply]}]});
        let whole = json!({"arguments": {}, "shape": {"types": ["object"], "fields": {"kind": {"types": ["string"], "words": ["A"]}}}});
        assert!(Surface::parse(&surface(whole.clone()).to_string()).is_ok());
        for (at, key) in [("/shape/fields/kind", "kinds"), ("/shape", "nullable"), ("", "form")] {
            let mut more = whole.clone();
            more.pointer_mut(at).unwrap().as_object_mut().unwrap().insert(key.to_string(), json!(true));
            let error = Surface::parse(&surface(more).to_string()).unwrap_err();
            assert!(error.contains(&format!("unknown field `{key}`")), "{at}: {error}");
        }
    }
}
