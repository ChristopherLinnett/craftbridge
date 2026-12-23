//! The descriptions of the replies to the reads an app makes of the document — what the tools `get_state`,
//! `get_project`, `get_comp`, `get_layer` (its tree and its `flat` form), `get_property` and `history`, and
//! the command `jobs.list` answer — defined once: the types ([`Shape`], [`JsonType`]), the file that holds
//! them ([`Descriptions`], [`Entry`], [`Door`]), their writing ([`render`]) and their reading ([`parse`]),
//! and how a place in a reply or in its description is named ([`token`]).
//!
//! Two host tools meet in the file named [`FILE_NAME`]: the conformance runner gathers each description by
//! running the reads over the corpus and writes the file; the effects codegen reads it back and carries each
//! description onto the API surface, on the tool or the command the read is made through. Neither may depend
//! on the other — nothing depends on a tool (AGENTS.md §2) — so the model of a reply's description stands
//! here, in a host-only support crate (AGENTS.md §2, named as §9 says) that both take: were each tool to hold its own copy,
//! the two could drift apart silently, and the file they meet in would answer its writer one way and its
//! reader another. Nothing else reads the file, and the crate depends on no CraftBridge crate and on
//! nothing but serde.
//!
//! The file is text a run makes again byte for byte from the same corpus and pin ([`render`]), and a reader
//! refuses a key the format does not hold ([`parse`]), so a description no tool was changed to carry stops
//! its generation naming the key rather than pass into generated files unread.

#![forbid(unsafe_code)]

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use std::collections::{BTreeMap, BTreeSet};

/// The file the two tools meet in, in the conformance runner's generated folder, where the runner writes it
/// and from where the codegen reads it.
pub const FILE_NAME: &str = "read-replies.json";

/// The whole file: the bound the writer held a field's words to, and each read it describes.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Descriptions {
    /// The most words an enum key of the engine's commands offers: why a field of more words than this names
    /// things rather than choosing among the engine's words. The runner records the bound it wrote under, and
    /// holds every reply to it; a reader of descriptions that came without one reads none of it.
    #[serde(rename = "largestEnum", default)]
    pub largest_enum: Option<usize>,
    /// Each read the file describes, in the writer's order.
    pub reads: Vec<Entry>,
}

/// One read's description: the door it is made through, the arguments that pick its form, and the shape its
/// replies take.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Entry {
    /// The tool name or the command id the read is made through.
    pub name: String,
    /// The door the read is made through.
    pub kind: Door,
    /// The arguments that pick this form of the reply, beside those that name what the read reads.
    #[serde(default)]
    pub arguments: Map<String, Value>,
    /// What a reply of the read holds.
    pub shape: Shape,
}

/// What a read is made through: a tool of the engine's catalogue, or one of its commands.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Door {
    /// A read made as the tool named by the entry.
    Tool,
    /// A read made as the command named by the entry.
    Command,
}

impl Door {
    /// The door as the file spells it and a message names it.
    pub fn word(self) -> &'static str {
        match self {
            Door::Tool => "tool",
            Door::Command => "command",
        }
    }
}

/// A reply, or one value inside it, as its description holds it.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Shape {
    /// The JSON types it takes, `null` among them when some reply answers it `null`; none for a value
    /// that is [`Shape::recursive`].
    #[serde(default, skip_serializing_if = "BTreeSet::is_empty")]
    pub types: BTreeSet<JsonType>,
    /// For a field: some reply leaves it out.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub optional: bool,
    /// For text: the fixed words it is one of. A writer gives them sorted, so the file a run writes is
    /// byte for byte the file of the run before it.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub words: Vec<String>,
    /// For an object: each field, by its name.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub fields: BTreeMap<String, Shape>,
    /// For an object keyed by ids rather than by the names of fields: each value.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub entries: Option<Box<Shape>>,
    /// For an array: each item.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub items: Option<Box<Shape>>,
    /// The value is the object that holds the field it lies under, again: the recursive node of a tree, as
    /// each of a property group's `children` is. A description that says this says nothing else; a reader
    /// reads the holder's description in its place.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub recursive: bool,
}

/// A JSON type, as JSON Schema names it. The order the enum derives is the alphabetical order of the names
/// [`JsonType::name`] spells, so a set of types the file writes and a sorted list of the names it holds sort
/// alike.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum JsonType {
    Array,
    Boolean,
    Null,
    Number,
    Object,
    String,
}

impl JsonType {
    /// The name JSON Schema gives the type, as the file spells it, without the quotes.
    pub fn name(self) -> &'static str {
        match self {
            JsonType::Array => "array",
            JsonType::Boolean => "boolean",
            JsonType::Null => "null",
            JsonType::Number => "number",
            JsonType::Object => "object",
            JsonType::String => "string",
        }
    }
}

/// The text of the file: the descriptions pretty-printed, objects with their keys in sorted order (what
/// `serde_json` writes unless a build turns on its `preserve_order` feature), and ending in one newline —
/// so a run that describes what the run before it described writes the file the run before it wrote, byte
/// for byte. A struct would write its fields in the order it declares them, so the text goes through a
/// [`Value`] first.
pub fn render(descriptions: &Descriptions) -> Result<String, serde_json::Error> {
    let value = serde_json::to_value(descriptions)?;
    let mut text = serde_json::to_string_pretty(&value)?;
    text.push('\n');
    Ok(text)
}

/// `key` as one token of a JSON pointer (RFC 6901): the tilde escaped first, so the slash's escape is not
/// escaped again. The places of a reply the runner holds to its description, and the places of a description
/// the codegen's diff names, are both written so.
pub fn token(key: &str) -> String {
    key.replace('~', "~0").replace('/', "~1")
}

/// The [`Descriptions`] a file's text holds. Every key the format does not hold, every key it does that is
/// missing, and every door it does not name is refused here, with the reason serde gives: a file one of the
/// tools came to write otherwise answers its other tool no part of it.
pub fn parse(text: &str) -> Result<Descriptions, serde_json::Error> {
    serde_json::from_str(text)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A file of one read: the tool `get_state` answering an object.
    fn one_read() -> Descriptions {
        Descriptions {
            largest_enum: Some(3),
            reads: vec![Entry {
                name: "get_state".to_string(),
                kind: Door::Tool,
                arguments: Map::new(),
                shape: Shape { types: [JsonType::Object].into_iter().collect(), ..Shape::default() },
            }],
        }
    }

    /// The text a run writes is fixed: pretty-printed, keys sorted, one newline at the end — and it reads
    /// back as the file it came from, so the tools' shared definition is the one the file answers.
    #[test]
    fn the_file_text_is_fixed_and_reads_back_as_it_was_written() {
        let written = render(&one_read()).unwrap();
        assert_eq!(
            written,
            "{\n  \"largestEnum\": 3,\n  \"reads\": [\n    {\n      \"arguments\": {},\n      \"kind\": \"tool\",\n      \"name\": \"get_state\",\
             \n      \"shape\": {\n        \"types\": [\n          \"object\"\n        ]\n      }\n    }\n  ]\n}\n"
        );
        assert_eq!(parse(&written).unwrap(), one_read());
    }

    /// A key the format does not hold is refused at every level of the file, naming itself: a description
    /// no tool was changed to carry stops where it is written down, not in what it turns up in.
    #[test]
    fn a_key_the_format_does_not_hold_is_refused_naming_itself() {
        for (text, key) in [
            (r#"{"largestEnum": 3, "reads": [], "spare": 1}"#, "spare"),
            (r#"{"largestEnum": 3, "reads": [{"name": "a", "kind": "tool", "shape": {}, "spare": 1}]}"#, "spare"),
            (r#"{"largestEnum": 3, "reads": [{"name": "a", "kind": "tool", "shape": {"nullable": true}}]}"#, "nullable"),
        ] {
            let error = parse(text).unwrap_err().to_string();
            assert!(error.contains(&format!("unknown field `{key}`")), "{text}: {error}");
        }
    }

    /// Each type and each door is named as the file spells it, so a message that names one says what the file
    /// holds; and the order the types derive is the order of their names, which the file's sets keep.
    #[test]
    fn each_type_and_door_is_named_as_the_file_spells_it() {
        // A type or a door the enums gain stops this build here until it is listed.
        let listed = |kind: JsonType| match kind {
            JsonType::Array | JsonType::Boolean | JsonType::Null | JsonType::Number | JsonType::Object | JsonType::String => kind,
        };
        let types = [JsonType::Array, JsonType::Boolean, JsonType::Null, JsonType::Number, JsonType::Object, JsonType::String].map(listed);
        for kind in types {
            assert_eq!(serde_json::to_value(kind).unwrap(), Value::from(kind.name()), "{kind:?}");
        }
        // The derived order is the order a `BTreeSet` of the types takes, which is what the file's sets are:
        // reading the order through the set reads the enums' own order, not the order this test lists them in.
        let names: Vec<&str> = types.into_iter().collect::<BTreeSet<_>>().iter().map(|kind| kind.name()).collect();
        let mut sorted = names.clone();
        sorted.sort_unstable();
        assert_eq!(names, sorted, "the order the types derive is the order of their names");
        let door = |door: Door| match door {
            Door::Tool | Door::Command => door,
        };
        for door in [Door::Tool, Door::Command].map(door) {
            assert_eq!(serde_json::to_value(door).unwrap(), Value::from(door.word()), "{door:?}");
        }
    }

    /// A key is written as one token of a JSON pointer: a tilde as `~0` and a slash as `~1`, the tilde first, so
    /// the token reads back as the key.
    #[test]
    fn a_key_is_written_as_one_token_of_a_json_pointer() {
        assert_eq!(token("a/b~c"), "a~1b~0c");
        assert_eq!(token("~1"), "~01", "a key that looks like an escape is escaped again");
        assert_eq!(token("plain"), "plain");
    }

    /// Text that is no file at all is refused, and a file may stand without the writer's bound: the bound
    /// rides beside the descriptions and is none of them.
    #[test]
    fn text_that_is_no_file_is_refused_and_a_file_may_stand_without_the_bound() {
        for text in ["", "[]", "{}", r#"{"largestEnum": 3}"#] {
            assert!(parse(text).is_err(), "{text}");
        }
        let without = r#"{"reads": [{"name": "a", "kind": "tool", "shape": {}}]}"#;
        assert_eq!(parse(without).unwrap().largest_enum, None);
        assert_eq!(parse(&render(&parse(without).unwrap()).unwrap()).unwrap(), parse(without).unwrap());
    }
}
