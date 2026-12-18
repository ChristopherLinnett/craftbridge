//! What each row of the method table takes and whether it can change the document, written once beside
//! the row and read by every parser that refuses another key, so the description of a method and its
//! refusal cannot differ.
//!
//! A parser hands [`names`] of its own list to `reject_unknown`, which recites that list in its refusal,
//! so a caller that sends a method a key it does not take reads the keys it does take from the refusal.
//! [`methods`] reads the table's rows back, `request`'s and `request_with_progress`'s, for the API
//! surface's generator.

use effectcraft_automation::tools::ToolDef;
use serde_json::Value;

/// What a key's value is, in the words the API surface types a command's keys in.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    /// A JSON boolean.
    Bool,
    /// A JSON number.
    Number,
    /// A JSON string.
    Str,
    /// A composition or layer: an id, or a name.
    Ref,
    /// Any other JSON value, the shape of which the method's own documentation gives.
    Json,
}

impl Kind {
    /// The name the API surface gives this type of key.
    pub const fn name(self) -> &'static str {
        match self {
            Kind::Bool => "bool",
            Kind::Number => "number",
            Kind::Str => "string",
            Kind::Ref => "ref",
            Kind::Json => "json",
        }
    }
}

/// One key a method takes. It is `required` only when every call without it is refused; a key that is
/// refused only beside others, as `export`'s `output` is unless the call queues, is not.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Param {
    /// The key's name.
    pub name: &'static str,
    /// What its value is.
    pub kind: Kind,
    /// Whether a call must give it.
    pub required: bool,
}

impl Param {
    /// A key a call may leave out.
    pub(crate) const fn new(name: &'static str, kind: Kind) -> Self {
        Self { name, kind, required: false }
    }

    /// The same key, which a call must give.
    pub(crate) const fn required(self) -> Self {
        Self { required: true, ..self }
    }
}

/// The names of `params`, in the order the list gives them: the list a parser refuses every other key by.
pub(crate) fn names(params: &[Param]) -> Vec<&'static str> {
    params.iter().map(|param| param.name).collect()
}

/// Where a method's keys are listed.
#[derive(Clone, Copy, Debug)]
pub enum Takes {
    /// The method's own list, which its parser refuses every other key by.
    Own(&'static [Param]),
    /// The keys of the engine command of this id, which the method hands its call to as it came and
    /// which refuses what it does not take.
    Command(&'static str),
}

/// What a row of the table says of its method besides the function that answers it.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Shape {
    pub(crate) takes: Takes,
    pub(crate) changes_document: bool,
}

impl Shape {
    /// A method that can change the document, which is every method no test has proved otherwise.
    pub(crate) const fn changes(takes: Takes) -> Self {
        Self { takes, changes_document: true }
    }

    /// A method that, on any session and with any arguments, leaves the history and the state of the
    /// document as they were. `tests/leaves_the_document.rs` runs it to hold the claim.
    pub(crate) const fn reads(takes: Takes) -> Self {
        Self { takes, changes_document: false }
    }
}

/// One method of the table as the API surface describes it.
#[derive(Clone, Copy, Debug)]
pub struct Described {
    /// The method's name.
    pub name: &'static str,
    /// Whether it is answered by `request_with_progress`, and so reports progress, rather than `request`.
    pub progress: bool,
    /// Whether a call can change the history or the state of the document.
    pub changes_document: bool,
    /// The keys it takes.
    pub takes: Takes,
}

/// Every method the app answers, `request`'s then `request_with_progress`'s, each in the order of its
/// table.
pub fn methods() -> Vec<Described> {
    crate::app::described()
}

/// Whether a call of the MCP tool can change the document: false only where EffectCraft's own
/// descriptor of the tool says it only reads. A tool it says nothing of can change it, which costs a
/// caller a re-read and nothing worse; `tests/leaves_the_document.rs` runs every tool the descriptor
/// calls read-only to hold the word.
pub fn tool_changes_document(tool: &ToolDef) -> bool {
    tool.descriptor().pointer("/annotations/readOnlyHint").and_then(Value::as_bool) != Some(true)
}
