//! The shape of the API surface file, defined once: the generator builds a [`Surface`] and writes it, the
//! diff reads two back into the same types, so the shape the schema
//! (`plan/contracts/api-surface.schema.json`) describes is written in code here and nowhere else.
//!
//! A field the schema marks optional defaults when absent, so an older file still reads; a field the
//! schema requires is required here too, and a file without it is refused with the field named. A
//! surface whose `replacesProjectDerived` is true gives every command its `replacesProject`, which the
//! schema requires there too.

use crate::types::KeyType;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::BTreeSet;

/// The whole surface of one pinned engine.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Surface {
    pub(crate) app: String,
    pub(crate) engine_version: String,
    pub(crate) pin: String,
    pub(crate) commands: Vec<Command>,
    pub(crate) tools: Vec<Tool>,
    /// Whether the commands' `replacesProject` marks were derived from the linked engine's sources
    /// ([`crate::replacing`]). A surface written before the marks existed reads as underived, so its
    /// `false` on every command is no answer, and the facade model refuses to republish it as one.
    #[serde(default)]
    pub(crate) replaces_project_derived: bool,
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
    /// Whether calling this command through the surface can end in the replacement of the session it
    /// ran on, so the caller holds a different project afterwards — as [`crate::replacing`] reads it
    /// from the engine's own sources, following what the handler and every command it runs do with the
    /// caller's session. Only a callable command ever carries the mark: one the confined engine refuses
    /// or the plugin withholds is unmarked whatever its handler does, since a mark on an entry no caller
    /// can run would name a replacement no caller can cause.
    #[serde(rename = "replacesProject", default)]
    pub(crate) replaces_project: bool,
    /// In the order the `params` text lists them, which a typed method keeps for its parameters.
    pub(crate) keys: Vec<Key>,
}

impl Command {
    /// Can an app call the command? CraftBridge runs the engine always confined and behind the plugin's
    /// door, so every call of a command the confinement or the door refuses outright is answered with
    /// that refusal: neither facade offers it a method, and nothing that becomes of it breaks an app.
    pub(crate) fn callable(&self) -> bool {
        !(self.refused_under_confinement || self.withheld_by_plugin)
    }
}

/// One key a command takes.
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
        Key { name: name.to_string(), required, key_type: key_type.name().to_string(), values, doc: doc.to_string() }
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
    pub(crate) input_schema: Value,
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
    /// Read the text of a surface file. In a surface whose marks were derived, a command with no
    /// `replacesProject` is one the derivation never answered, and the default `false` would publish it
    /// as the answer, so the file is refused with the command named.
    pub(crate) fn parse(text: &str) -> Result<Self, String> {
        let refused = |error: serde_json::Error| format!("not an API surface: {error}");
        let surface: Self = serde_json::from_str(text).map_err(refused)?;
        surface.ensure_unique()?;
        if surface.replaces_project_derived {
            let value: Value = serde_json::from_str(text).map_err(refused)?;
            let written = value.get("commands").and_then(Value::as_array).map(Vec::as_slice).unwrap_or_default();
            if let Some((command, _)) = surface.commands.iter().zip(written).find(|(_, written)| written.get("replacesProject").is_none()) {
                return Err(format!("`{}` has no `replacesProject`, which a surface whose marks were derived gives every command", command.id));
            }
        }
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

    /// Every command id, every tool name and every key name of a command is there once: a surface is
    /// compared and typed by those names, and a name twice would leave one of its two entries unread.
    pub(crate) fn ensure_unique(&self) -> Result<(), String> {
        first_repeat(self.commands.iter().map(|command| command.id.as_str()))
            .map_or(Ok(()), |id| Err(format!("two commands are named `{id}`: the surface needs every id once")))?;
        first_repeat(self.tools.iter().map(|tool| tool.name.as_str()))
            .map_or(Ok(()), |name| Err(format!("two tools are named `{name}`: the surface needs every name once")))?;
        for command in &self.commands {
            if let Some(name) = first_repeat(command.keys.iter().map(|key| key.name.as_str())) {
                return Err(format!("`{}` has two keys named `{name}`: a command needs every key name once", command.id));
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
            replaces_project: false,
            keys,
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
        Key { name: name.to_string(), required, key_type: key_type.to_string(), values: words, doc: String::new() }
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
            commands,
            tools,
            replaces_project_derived: true,
        }
    }
}

#[cfg(test)]
impl Tool {
    /// A tool as a test writes one: no description of its own, and open to apps, which is the tool the
    /// diff's rules on what an app loses judge; a test whose rule needs a `bridgeOnly` tool or one the
    /// confinement refuses says so on the tool it built. Every test module builds its tools here, so a
    /// field the surface gains is given its test value once, as [`Command::of`] does for commands.
    pub(crate) fn of(name: &str, input_schema: Value) -> Self {
        Tool { name: name.to_string(), description: String::new(), bridge_only: false, refused_under_confinement: false, input_schema }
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
            read.commands.first().map(|command| (command.refused_under_confinement, command.withheld_by_plugin)),
            Some((false, false)),
            "a file written before the refusal marks still reads"
        );
        assert_eq!(read.tools.first().map(|tool| (tool.description.as_str(), tool.bridge_only, tool.refused_under_confinement)), Some(("", false, false)));
        for missing in ["engineVersion", "pin", "commands", "tools", "app"] {
            let mut value: Value = serde_json::from_str(text).unwrap();
            value.as_object_mut().unwrap().remove(missing);
            let error = Surface::parse(&value.to_string()).unwrap_err();
            assert!(error.contains(missing), "{error}");
        }
    }

    #[test]
    fn a_derived_surface_gives_every_command_its_mark_and_an_older_one_keeps_the_default() {
        let surface = |derived: &str, mark: &str| {
            format!(
                r#"{{"app":"effectcraft","engineVersion":"1","pin":"0123abcd",{derived}"tools":[],"commands":[{{"id":"a.marked","label":"l","params":"","journal":false,"replacesProject":true,"keys":[]}},{{"id":"a.other","label":"l","params":"","journal":false,{mark}"keys":[]}}]}}"#
            )
        };
        let error = Surface::parse(&surface(r#""replacesProjectDerived":true,"#, "")).unwrap_err();
        assert!(error.contains("`a.other` has no `replacesProject`"), "{error}");
        let read = Surface::parse(&surface(r#""replacesProjectDerived":true,"#, r#""replacesProject":false,"#)).unwrap();
        assert_eq!(read.commands.iter().map(|command| command.replaces_project).collect::<Vec<_>>(), [true, false]);
        for older in ["", r#""replacesProjectDerived":false,"#] {
            let read = Surface::parse(&surface(older, "")).unwrap();
            assert_eq!(read.commands.iter().map(|command| command.replaces_project).collect::<Vec<_>>(), [true, false], "{older}");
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
        assert!(Surface::parse(&twice.render().unwrap()).is_err(), "a file is checked as it is read");
        let apart = Surface::of(
            vec![Command::of("a", "A label", vec![json.clone()]), Command::of("b", "A label", vec![json])],
            vec![Tool::of("t", json!({"type": "object"}))],
        );
        assert!(apart.ensure_unique().is_ok());
    }
}
