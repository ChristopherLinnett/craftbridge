//! The `props`, `get` and `set` methods of the plan's §14 table: a layer's property tree, one
//! property, and a property after a change.
//!
//! Each goes through the same EffectCraft automation tool the command line's command of that name
//! goes through (`get_layer`, `get_property`, `set_property`), with the arguments the command line
//! builds from its own: a comp or layer is an id or a name, `-` or nothing is the active comp, and a
//! time is the decimal the command line parses. A depth goes over as the number it was given: the engine
//! takes `2` and `2.0` alike, and refuses a fraction or a negative in its own words.

use craftbridge_core::{CraftError, Result};
use effectcraft_automation::Backend;
use serde_json::Value;
use serde_json::map::Map;

use crate::methods::{bool_param, object, object_params, reject_unknown, string_param, tool_json};
use crate::reference::reference;
use crate::session::with_project_identity;
use crate::shape::{COMP_PARAM, Kind, LAYER_PARAM, PATH_PARAM, Param, TIME_PARAM, names};

/// What `props` takes. `get_layer` requires `layer`, so a call that leaves it out is refused.
pub(crate) const PROPS: [Param; 5] = [COMP_PARAM, LAYER_PARAM.required(), Param::new("flat", Kind::Bool), TIME_PARAM, Param::new("depth", Kind::Number)];

/// What `get` takes. `get_property` requires `layer` and `path`.
pub(crate) const GET: [Param; 4] = [COMP_PARAM, LAYER_PARAM.required(), PATH_PARAM.required(), TIME_PARAM];

/// What `set` takes. `set_property` requires `layer` and `path`; a call gives the `value`, the
/// `expression` or both, and the tool refuses one that gives neither.
pub(crate) const SET: [Param; 6] =
    [COMP_PARAM, LAYER_PARAM.required(), PATH_PARAM.required(), Param::new("value", Kind::Json), TIME_PARAM, Param::new("expression", Kind::Str)];

/// `props`: the layer's property tree, as a flat list of leaf properties when `flat` is set,
/// answered with the project's identity (`projectEpoch`).
pub(crate) fn props(backend: &mut Backend, params: &Value) -> Result<Value> {
    let obj = object_params(params, "props")?;
    reject_unknown(&obj, "props", &names(&PROPS))?;
    let arguments = object([
        ("comp", reference(&obj, "comp", "props")?),
        ("layer", reference(&obj, "layer", "props")?),
        ("flat", Value::Bool(bool_param(&obj, "flat", "props")?.unwrap_or(false))),
        ("time", number(&obj, "time", "props")?),
        ("depth", as_given(&obj, "depth", "props")?),
    ]);
    tool_json(backend, "get_layer", &arguments).map(|tree| with_project_identity(backend, tree))
}

/// `get`: one property, at `time` when it is given, answered with the project's identity
/// (`projectEpoch`).
pub(crate) fn get(backend: &mut Backend, params: &Value) -> Result<Value> {
    let obj = object_params(params, "get")?;
    reject_unknown(&obj, "get", &names(&GET))?;
    let arguments = object([
        ("comp", reference(&obj, "comp", "get")?),
        ("layer", reference(&obj, "layer", "get")?),
        ("path", text(&obj, "path", "get")?),
        ("time", number(&obj, "time", "get")?),
    ]);
    tool_json(backend, "get_property", &arguments).map(|property| with_project_identity(backend, property))
}

/// `set`: a value and/or an expression on one property, answered as `get` answers it. The value is
/// the JSON the command line would have parsed from its text, so it goes to the tool as it came.
pub(crate) fn set(backend: &mut Backend, params: &Value) -> Result<Value> {
    let obj = object_params(params, "set")?;
    reject_unknown(&obj, "set", &names(&SET))?;
    let arguments = object([
        ("comp", reference(&obj, "comp", "set")?),
        ("layer", reference(&obj, "layer", "set")?),
        ("path", text(&obj, "path", "set")?),
        ("value", obj.get("value").cloned().unwrap_or(Value::Null)),
        ("time", number(&obj, "time", "set")?),
        ("expression", text(&obj, "expression", "set")?),
    ]);
    tool_json(backend, "set_property", &arguments)
}

/// A string parameter, as the value the tool reads it in: absent is none.
fn text(obj: &Map<String, Value>, key: &str, method: &str) -> Result<Value> {
    Ok(string_param(obj, key, method)?.map_or(Value::Null, Value::from))
}

/// A number, as it was given: absent is none.
fn as_given(obj: &Map<String, Value>, key: &str, method: &str) -> Result<Value> {
    match obj.get(key) {
        None | Some(Value::Null) => Ok(Value::Null),
        Some(number @ Value::Number(_)) => Ok(number.clone()),
        Some(_) => Err(CraftError::invalid_params(format!("`{method}`: `{key}` must be a number"))),
    }
}

/// A time, which the command line parses as a decimal and hands the tool as one, a whole number
/// included.
fn number(obj: &Map<String, Value>, key: &str, method: &str) -> Result<Value> {
    Ok(as_given(obj, key, method)?.as_f64().map_or(Value::Null, Value::from))
}
