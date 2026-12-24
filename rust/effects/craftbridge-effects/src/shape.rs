//! What each row of the method table takes and whether it can change the document, written once beside
//! the row and read by every parser that refuses another key, so the description of a method and its
//! refusal cannot differ.
//!
//! A parser hands [`names`] of its own list to `reject_unknown`, which recites that list in its refusal,
//! so a caller that sends a method a key it does not take reads the keys it does take from the refusal.
//! [`methods`] reads the table's rows back, `request`'s and `request_with_progress`'s, for the API
//! surface's generator, and [`doors`] the calls beside the table that take keys of their own.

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

/// One key a method or a door takes. It is `required` only when every call without it is refused; a key that is
/// refused only beside others, as `export`'s `output` is unless the call queues, is not.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Param {
    /// The key's name.
    pub name: &'static str,
    /// What its value is.
    pub kind: Kind,
    /// Whether a call must give it.
    pub required: bool,
    /// What the key means where its name does not say, and what a call that leaves it out gets; empty when
    /// the name says it.
    pub doc: &'static str,
}

impl Param {
    /// A key a call may leave out.
    pub(crate) const fn new(name: &'static str, kind: Kind) -> Self {
        Self { name, kind, required: false, doc: "" }
    }

    /// The same key with its words.
    pub(crate) const fn with_doc(self, doc: &'static str) -> Self {
        Self { doc, ..self }
    }

    /// The same key, which a call must give.
    pub(crate) const fn required(self) -> Self {
        Self { required: true, ..self }
    }
}

/// The composition a call names, by id or by name. Every method that takes it declares this one, or
/// `required` of it where it cannot do without.
pub(crate) const COMP_PARAM: Param = Param::new("comp", Kind::Ref).with_doc("The composition, by id or name; left out, the active composition.");

/// A layer, by id, name or `#n`; each method says whether it may leave it out.
pub(crate) const LAYER_PARAM: Param = Param::new("layer", Kind::Ref);

/// A time in seconds; each method says what it is the time of.
pub(crate) const TIME_PARAM: Param = Param::new("time", Kind::Number);

/// A path, to a file or to a property; each method says whether it may leave it out.
pub(crate) const PATH_PARAM: Param = Param::new("path", Kind::Str);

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
    /// which refuses what it does not take, after the keys the plugin reads before it hands the call on.
    Command(&'static str, &'static [Param]),
}

/// Where what a method's keys must give is read from, which a test holds the flags of its `required`
/// keys to without a copy of its own.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Contract {
    /// The method hands its call to this engine command, whose parameter schema says what it requires.
    Command(&'static str),
    /// The method hands its call to this MCP tool, whose input schema says what it requires.
    Tool(&'static str),
    /// The requirement is the plugin's own, in the method's parser; a test sends the call without each
    /// required key and sees it refused.
    Plugin,
}

/// What a row of the table says of its method besides the function that answers it.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Shape {
    pub(crate) takes: Takes,
    pub(crate) changes_document: bool,
    pub(crate) contract: Contract,
}

impl Shape {
    /// A method that can change the document, which is every method no test has proved otherwise.
    pub(crate) const fn changes(takes: Takes) -> Self {
        Self { takes, changes_document: true, contract: Contract::Plugin }
    }

    /// A method that, on any session and with any arguments, leaves the history and the state of the
    /// document as they were. `tests/leaves_the_document.rs` runs it to hold the claim.
    pub(crate) const fn reads(takes: Takes) -> Self {
        Self { takes, changes_document: false, contract: Contract::Plugin }
    }

    /// The same row, whose requirements are the command's or the tool's it hands its call to.
    pub(crate) const fn by(self, contract: Contract) -> Self {
        Self { contract, ..self }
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
    /// Where its requirements are read from.
    pub contract: Contract,
}

/// Every method the app answers, `request`'s then `request_with_progress`'s, each in the order of its
/// table.
pub fn methods() -> Vec<Described> {
    crate::app::described()
}

/// A request the app answers through a call of its own rather than by a method's name: a rendered picture
/// comes back as pixels or on a surface, which `request`'s JSON cannot carry.
#[derive(Clone, Copy, Debug)]
pub struct Door {
    /// The name the API surface lists the request under, which no method has. `request` refuses it.
    pub name: &'static str,
    /// The call of [`CraftApp`](craftbridge_core::CraftApp) the request is handed to.
    pub call: &'static str,
    /// Whether a call can change the history or the state of the document.
    pub changes_document: bool,
    /// The keys it takes, which its parser refuses every other key by.
    pub keys: &'static [Param],
}

/// Every request the app takes keys in outside the method table.
pub fn doors() -> &'static [Door] {
    &crate::app::DOORS
}

/// Whether a call of the MCP tool can change the document: false only where EffectCraft's own
/// descriptor of the tool says it only reads. A tool it says nothing of can change it, which costs a
/// caller a re-read and nothing worse; `tests/leaves_the_document.rs` runs every tool the descriptor
/// calls read-only to hold the word.
pub fn tool_changes_document(tool: &ToolDef) -> bool {
    tool.descriptor().pointer("/annotations/readOnlyHint").and_then(Value::as_bool) != Some(true)
}
