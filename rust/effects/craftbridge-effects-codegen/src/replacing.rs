//! Which commands replace the session's project, derived from the linked engine's own sources.
//!
//! A command that ends in `Session::replace_project` — directly, or through a command it runs —
//! leaves the caller holding a different project than before it ran, ids counting again from the
//! first composition. Every command needs that answer, so it cannot be a list kept by hand: a
//! hand-written list outlives its truth the moment the pin moves. This reads the answer off the
//! engine instead, as the rest of the surface is read from the engine, and a regeneration at a new
//! pin answers anew.
//!
//! The registry cannot answer it: a command spec names its handler, and the answer lives in what
//! handlers do. So this reads the sources of the very commit the generator's engine was built from
//! ([`source`]), as its build compiles them: the files its module tree declares, the code its `cfg`
//! gates keep, every name resolved through the module it is written in ([`index`]). Then it follows,
//! for every command, what happens to *the caller's own session* ([`reading`], [`marks`]):
//!
//! * `s.replace_project(..)` on that session is a replacement;
//! * a call that hands the session on carries the question into the callee, for the argument the
//!   session lands on — a sibling handler, a module's helper, a method of the session itself, or a
//!   closure the callee calls with it — unless the type the callee's signature writes there cannot
//!   take the session mutably, which replacing it and running a command on it both need;
//! * `s.execute("id", ..)`, a command's id written in the code (in the call, on a branch the id may
//!   take, or handed down to the helper that runs it), reaches what that command reaches;
//! * a runner — the dispatch of an id that came from data — runs what that data holds: an entry the
//!   engine's runner of its tutorial lists takes from them by data (by a predicate, by an index the
//!   session hands back as it keeps it), lists this reads through the engine's own public function,
//!   may be any entry, so it replaces when an entry holds a replacing command; an id from the caller
//!   (a batch's steps, a script's text) runs only what it is handed;
//! * a call of a function value the session holds runs work handed in before, so by the same rule it
//!   marks nothing: a script hook the embedding app installs in the session's own fields runs the
//!   script its caller hands in, and a task's stored work is what an earlier command left for the
//!   session to apply when the caller asks for the task's result. That is the contract for such a
//!   call, not a reading of the work: what a hook or a stored task runs is not followed. A field the
//!   command's own code assigns holds what that code put there, no earlier work. Any other function
//!   value handed the session stops generation, naming it, but for a struct's field whose every
//!   written type cannot take the session mutably.
//!
//! Whose session a replacement lands on is what makes it the caller's, so a session a function makes
//! itself — a thumbnail's throwaway, a worker's own — never counts: only a value that *is* the
//! caller's session is followed, as names hold it from scope to scope. A command the confined engine
//! refuses, or the plugin's door withholds, carries no mark in the file: no app can call one.
//!
//! A mark is published only when it is proven from that code. Where the walk meets a shape it cannot
//! settle — the session stored in a value, handed outside the crate, behind a `cfg` it cannot
//! evaluate, a registration it cannot bind, a name that resolves to no one definition, or a command
//! run by an id that a shape it does not read made (a fixed entry of the lists, a macro it does not
//! expand, a method of a value whose type it cannot tell) — and no proven replacement marks the
//! command anyway, generation stops naming the command and the shape: unread must never publish as
//! unmarked.

mod expand;
mod index;
mod marks;
mod reading;
mod source;
#[cfg(test)]
mod tests;

use crate::model::Surface;
use std::collections::{BTreeMap, BTreeSet};

/// The tests write the surface for the commit `cargo xtask generate` passes, read where it reads it.
#[cfg(test)]
pub(crate) use source::LINKED_COMMIT;

/// The session methods a handler runs another command through, each on the same session it was
/// given: an id written beside them is a run of that command, and one from data makes a runner.
const DISPATCH: [&str; 3] = ["execute", "execute_checked", "execute_for_script"];
/// The one function every replacement of a project goes through; its owner is the session's type.
const REPLACER: &str = "replace_project";
/// The engine's own reader of its tutorial lists, by its path from the crate's root (the path the
/// generator reads the lists through): a runner whose id comes from it runs those lists.
const LIST_READER: [&str; 2] = ["learn", "tutorials"];
/// The engine's lookup of a registered command's spec by its id, by its path from the crate's root,
/// through which its dispatch runs a command: the `run` of the spec it hands out for a written id is
/// that command's handler.
const LOOKUP: [&str; 2] = ["commands", "find"];
/// The engine's wrapper of a task's stored result, by its path from the crate's root: what the session
/// holds stays held through a call of it, and through no other function.
const TASK_RESULT: [&str; 2] = ["tracking", "lock"];
/// The shape a registered command answers as, whether the macros build it or a local helper does.
const SPEC_TYPE: &str = "CommandSpec";
/// The field of a spec that holds the function its command runs.
const HANDLER_FIELD: &str = "run";

/// Mark the surface's commands with what the engine at `pin` says: `replacesProject` names a command
/// whose run ends in the replacement of the session it ran on, carried only by entries an app can
/// actually call. Nothing is marked unless every command was read: a failure leaves the surface as it
/// was, its marks underived.
pub(crate) fn apply(surface: &mut Surface, pin: &str) -> Result<(), String> {
    let registered: Vec<String> = surface.commands.iter().map(|command| command.id.clone()).collect();
    let marked = replacing_at(pin, &registered)?;
    for command in &mut surface.commands {
        command.replaces_project = marked.contains(command.id.as_str()) && command.callable();
    }
    surface.replaces_project_derived = true;
    Ok(())
}

/// Every command id that replaces its session's project at `pin`, before the intersection with what
/// an app can call at all — the engine's own answer, refused entries included. `registered` is the
/// registry's every id: each must be bound to a handler in the sources, or the answer is refused.
pub(crate) fn replacing_at(pin: &str, registered: &[String]) -> Result<BTreeSet<String>, String> {
    source::check_linked(pin, source::LINKED_COMMIT)?;
    replacing_in(&source::engine_files(source::LINKED_COMMIT)?, &shown_commands(), registered)
}

/// The ids the engine's tutorial lists name in their steps' show lists, read through the engine's
/// public function rather than read out of its source.
fn shown_commands() -> Vec<String> {
    effectcraft_engine::learn::tutorials()
        .iter()
        .flat_map(|tutorial| tutorial.steps.iter())
        .flat_map(|step| step.show.iter())
        .map(|(id, _)| id.clone())
        .collect()
}

/// Mark every command the sources say replaces its session's project, given the files of the
/// engine's source folder by path and the ids the tutorial lists hold. The public door reads the
/// linked commit and the engine's own lists together; tests hand these to it directly.
fn replacing_in(files: &BTreeMap<String, String>, shown: &[String], registered: &[String]) -> Result<BTreeSet<String>, String> {
    let krate = index::Crate::read(files, registered)?;
    marks::marks(&krate, shown)
}
