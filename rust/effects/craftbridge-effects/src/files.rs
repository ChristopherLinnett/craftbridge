//! The `open`, `save`, `saveAs` and `new` methods of the plan's §14 table: the project file commands
//! the command line's `--project`, `--save`, `--save-as` and `--empty` run, answered as the commands
//! answer them.
//!
//! Each goes through the one door every command goes through, so a path outside the confinement's
//! roots is refused by the confinement's own check and by nothing of this crate's, and the engine
//! alone says what a missing `path` is.

use craftbridge_core::Result;
use effectcraft_automation::Backend;
use serde_json::Value;

use crate::app::Kept;
use crate::methods::{empty_params, execute, object, object_params, reject_unknown, string_param};
use crate::shape::{PATH_PARAM, Param, names};

/// What `open` takes: the project to open, which `file.open` cannot do without.
pub(crate) const OPEN_PARAMS: [Param; 1] = [PATH_PARAM.required()];

/// What `save` takes: `file.save` writes to the file the project was opened from or last saved to when
/// it is given no path.
pub(crate) const SAVE_PARAMS: [Param; 1] = [PATH_PARAM];

/// What `saveAs` takes: where to write, which `file.saveAs` cannot do without.
pub(crate) const SAVE_AS_PARAMS: [Param; 1] = [PATH_PARAM.required()];

/// `open`: the project at `path`, which replaces the session's.
pub(crate) fn open(backend: &mut Backend, kept: &Kept, params: &Value) -> Result<Value> {
    file_command(backend, kept, params, "open", "file.open", &OPEN_PARAMS)
}

/// `save`: the project to the file it was opened from or last saved to, or to `path`, which is the
/// file it saves to from then on, as after `saveAs`.
pub(crate) fn save(backend: &mut Backend, kept: &Kept, params: &Value) -> Result<Value> {
    file_command(backend, kept, params, "save", "file.save", &SAVE_PARAMS)
}

/// `saveAs`: the project to `path`, which becomes the file it saves to from then on.
pub(crate) fn save_as(backend: &mut Backend, kept: &Kept, params: &Value) -> Result<Value> {
    file_command(backend, kept, params, "saveAs", "file.saveAs", &SAVE_AS_PARAMS)
}

/// `new`: an empty project in place of the session's, or the project template the settings name.
pub(crate) fn new(backend: &mut Backend, kept: &Kept, params: &Value) -> Result<Value> {
    file_command(backend, kept, params, "new", "file.newProject", &crate::methods::NONE)
}

/// One method answered by one file command: the parameters the method takes, each handed over as it
/// came, and the command's own result, once an opening has checked the project's media
/// ([`crate::open_check`]).
fn file_command(backend: &mut Backend, kept: &Kept, params: &Value, method: &str, command: &str, known: &[Param]) -> Result<Value> {
    let obj = object_params(params, method)?;
    reject_unknown(&obj, method, &names(known))?;
    let arguments = string_param(&obj, "path", method)?.map_or_else(empty_params, |path| object([("path", Value::from(path))]));
    let answered = execute(backend, None, command, arguments.clone(), None);
    crate::open_check::after_call(backend, Some(&kept.former), answered.is_ok(), &[(command, arguments)]);
    answered
}
