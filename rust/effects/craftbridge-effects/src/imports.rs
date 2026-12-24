//! The commands that write beside the file they read (AD22), made to read a copy inside the container
//! when the folder that holds the file may not be written.
//!
//! `file.importLottie` writes each image a Lottie file embeds as `<name>_<asset id>.<ext>` beside the
//! file, `layer.create` with `shapesFromVector` writes each image of a vector file as
//! `<file> Image <n>.png` beside it, and `essential.importTemplate` writes each medium of a template
//! into `<stem> Media/` beside it. Beside a file in the app bundle each is refused, by the session's file
//! service whether or not the disk would take it ([`crate::session::confine`]): the Lottie import drops
//! an image whose write fails without a word, the vector conversion skips it and the template's media
//! come out missing. So the file is copied first, through the one staging a template goes through
//! ([`staging::stage`]), and the call reads the copy, beside which its writes land inside the
//! container.
//!
//! This is the one door on every way a command reaches any of the three: `exec` and each step of `run`
//! ([`staged`], from [`crate::methods::execute`]), and each command of a tool call of `mcp` and each line
//! of a `replay` ([`staged_in_turn`]), and inside any of them each step of an `engine.batch`, read by the
//! one reader of the commands a call reaches that the door withholding commands reads too
//! ([`crate::methods::reached`]). It runs before the command, since the engine runs a batch's steps itself,
//! and hands it the copy of each file it may write beside that lies where the session may not write:
//!
//! - for the Lottie import, the file its `path` names, when the import, run on a scratch session that
//!   refuses every write ([`Probe`]), tries to write beside it: a Lottie file that embeds no image is
//!   read where it is;
//! - for a conversion of vector footage, every vector file a batch that converts names, and of the files
//!   the project's footage shows, those the conversion reads: the footage of the layers it targets, which the
//!   conversion itself tells, run on a scratch session that notes the files it asks for ([`Asked`]). One that
//!   fails there, over a layer that is not there or a file it may not or cannot read, fails on the session too,
//!   and is handed nothing. Which files a conversion reads turns on the layers, the selection and the footage
//!   the earlier steps of a batch may make, which nothing can read before the batch runs, so a conversion after
//!   another step of its batch is handed what copies can be made of all the project's vector footage shows
//!   ([`hand_footage`]);
//! - for the template's import, the file its `path` names, as the command reads it, whatever the
//!   template holds: its media are in its bytes, and no probe is needed to tell that it writes.
//!
//! The command then reads the copy wherever it names the source, and every footage item that shows the
//! source names the copy; footage no conversion was handed a copy of keeps its path. Only a command the door
//! withholding commands and the confinement let run as it came is handed a copy: a write to the source is
//! refused there, so the source is named in such a command only where it is read, and a refused one stays
//! refused in its own words, its source neither read nor copied. Each line of a `replay` and each row of an
//! MCP tool's list is a command of its own, as a call of `exec` is: one that will be refused is left as it
//! came, and the others are handed theirs.
//!
//! The files a line or a row names are copied before the list runs, since the copy's path is written into
//! the script or the tool's arguments the engine is given. The project's own footage waits for the
//! conversion: a list may stop before it, or put another project in the session, so the session asks for
//! the copies as it reaches the conversion ([`handing`]), and one never reached leaves the project, and
//! the disk, as they were. One reached that comes to nothing, over a file that holds no vector document or in a
//! batch that is rolled back, leaves the project so too, and its copy in the staged folder
//! ([`Handed::finish`]). A copy a line names stays when its line is not reached, as when its import
//! fails: it is found again by what it holds ([`staging::stage`]), and nothing names it until then.
//!
//! An image a Lottie file names by a relative path, rather than embedding it, is resolved by the
//! import against the folder of the file it reads, which for a copy is the copy's. The command line
//! names the file beside the source, and the source's folder may be read, so once the import has run, and
//! before a list's next command, each footage item it made that way names that file again
//! ([`Staged::finish`]). Such
//! an image is not copied beside the copy: the copy's folder is named by the Lottie file's bytes alone,
//! so an image that changed would be written over under a project that names it, and an image a `..`
//! leads to lies outside the copy's folder altogether.
//!
//! A batch that converts vector footage after reading into the session a document that shows such a
//! file where it must be read from a copy, a `file.open` step ahead of the conversion, is handed no copy
//! and refused instead, in the words of a capability this build lacks. What that document shows is in no
//! file the batch names and is not in the project before it, the opened document goes on naming the file
//! where it lies, and EffectCraft runs a batch's steps on the session itself, asking nothing between them
//! (AD22). The refusal names the call that works: the open in one call, or one line or row, and the
//! conversion in the next, which is handed a copy as every other conversion is. Whether the document shows
//! such a file is told before the batch by the command that reads it in, run on a scratch session, so a
//! batch whose document needs no copy runs as it came.
//!
//! The imports read a project or an `.aep` too, without a command of the call naming it as one:
//! EffectCraft sends such a path given to `file.import` or `file.importMultiple` to the commands that read
//! one, `file.importRecent` imports a recent file through `file.import`, and `essential.importTemplate`
//! reads a template's own project. So the imports before the conversion are run the same way, as the call
//! runs them: in its order, on one scratch session, each handed the copies the door hands the call. What an
//! import makes of a file the call names then shows the copy, so footage that still needs one is footage
//! read from a file the call does not name, a project's or a folder's, and the call is refused for it. Which path
//! is a project is the engine's to tell, never read from a suffix here.
//!
//! A template's import makes the folders of its media itself, on the disk, past the file service the scratch
//! session refuses every write through. So the probe reads each template it imports through a link in a
//! folder of its own, which goes whole once the probe has run ([`Links`]): a call refused for its conversion
//! leaves no empty media folder behind, beside a template in the bundle, its copy, or one read where it is.

use std::collections::{BTreeMap, BTreeSet};
use std::io;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, PoisonError};

use craftbridge_core::{CraftError, Result};
use effectcraft_automation::Backend;
use effectcraft_automation::confine::{Access, Confinement};
use effectcraft_engine::project::{ItemId, ItemKind, Project};
use effectcraft_engine::{CommandGate, Services, Session, vector};
use serde_json::Value;

use crate::methods::{BATCH, reached, withheld};
use crate::services::{StandIn, Writes};
use crate::session::restate;
use crate::staging;
use crate::templates;

/// The Lottie import (`crates/engine/src/cmd/lottie.rs`:30-53 at the pin), and the parameter that
/// names the file it reads and writes beside.
const LOTTIE: &str = "file.importLottie";
const LOTTIE_PATH: &str = "path";

/// The layer conversion (`crates/engine/src/cmd/create.rs`:98-176, :250-267), the parameter that
/// names what it makes, and the one it makes from vector footage, the only one that writes.
const CONVERT: &str = "layer.create";
const CONVERT_OP: &str = "op";
const FROM_VECTOR: &str = "shapesFromVector";

/// How the session runs a command it is given, so one tried on a scratch session ends there as it will on the
/// session: `exec`, a tool of `mcp` and a batch's steps with `Session::execute_checked`, which refuses a
/// parameter the command does not know, and a `replay` its lines with `Session::execute`, which passes over
/// one (`crates/engine/src/session/dispatch.rs`:11-74, `crates/engine/src/replay.rs`:365-370).
pub(crate) type Runs = fn(&mut Session, &str, Value) -> effectcraft_engine::Result<Value>;

/// How the commands `command` reaches run, where the session runs `command` itself as `runs`: a batch checks
/// each of its steps, whoever runs the batch (`crates/engine/src/cmd/batch.rs`:93).
fn runs_steps(command: &str, runs: Runs) -> Runs {
    if command == BATCH { Session::execute_checked } else { runs }
}

/// What the door leaves for after the import it handed a copy to.
#[derive(Default)]
#[must_use = "a Lottie copy's external images name the files the command line names only once `finish` runs"]
pub(crate) struct Staged {
    /// Whether a parameter of the call now names a copy, so a path that holds the call in a form of
    /// its own writes it out again.
    rewritten: bool,
    /// Each file a Lottie copy's import names beside the copy, with the file the command line names,
    /// in the order the call's imports make them.
    externals: Vec<(String, String)>,
    /// What the conversion the session reached last was handed ([`hand_footage`]).
    handed: Option<Handed>,
}

/// The project of a conversion handed copies, before its footage named them and after.
struct Handed {
    before: Arc<Project>,
    on_copies: Arc<Project>,
}

impl Handed {
    /// Once the conversion has run, put the project back when nothing came of it: a conversion makes an edit,
    /// which leaves the session another project, so one that holds the very project the copies were handed in
    /// made none, or a batch that was rolled back took it back. The footage then names the files it named, and
    /// the engine finds the saved project saved, being the one it holds as saved. A batch that keeps its other
    /// steps' edits keeps the copies.
    fn finish(self, session: &mut Session) {
        if Arc::ptr_eq(&session.project, &self.on_copies) {
            restate(session, self.before);
        }
    }
}

/// What the door leaves for the commands of a list: the gate that is asked of each holds it beside the call,
/// so an import is finished before the command after it runs ([`handing`]), and the last at the call's end.
pub(crate) type StagedInTurn = Arc<Mutex<Staged>>;

impl Staged {
    /// What the door leaves for two commands of one call, `next` the later.
    fn and(mut self, next: Self) -> Self {
        self.rewritten |= next.rewritten;
        self.externals.extend(next.externals);
        self.handed = next.handed.or(self.handed);
        self
    }

    /// Whether a parameter of the call was given a copy in place of its source.
    pub(crate) fn rewritten(&self) -> bool {
        self.rewritten
    }

    /// Once an import has run, have each footage item a Lottie copy's import made, that names a file
    /// beside the copy for an image the Lottie file names, name the file the command line names. The
    /// items are taken in the order the project made them, which is the order the call's imports ran,
    /// so two sources of one name and bytes in two folders, which share one copy, each get their own
    /// folder's file. It is no undo step: the item is the import's, as the command line makes it. What an
    /// import still to run leaves is kept for after it. Once a conversion has run, what it was handed is
    /// finished too ([`Handed::finish`]).
    pub(crate) fn finish(&mut self, session: &mut Session) {
        if let Some(handed) = self.handed.take() {
            handed.finish(session);
        }
        if self.externals.is_empty() {
            return;
        }
        let mut project = Arc::clone(&session.project);
        let mut named = false;
        for item in Arc::make_mut(&mut project).items.values_mut() {
            let ItemKind::Footage(footage) = &mut item.kind else { continue };
            if let Some(at) = self.externals.iter().position(|(on_copy, _)| *on_copy == footage.path) {
                footage.path = self.externals.remove(at).1;
                named = true;
            }
        }
        if named {
            restate(session, project);
        }
    }
}

/// One Lottie import the call reaches whose file must be read from a copy: the parameters it runs
/// with, the file, and what the import of the file itself names for each image it does not embed.
struct Lottie {
    params: Value,
    source: String,
    externals: Vec<String>,
}

/// The door on a command that is the next thing the session runs: what [`staged_in_turn`] hands it, and the
/// copies of the project's own footage it reads at once, for a conversion ([`hand_footage`]).
pub(crate) fn staged(backend: &mut Backend, folder: Option<&Path>, command: &str, params: &mut Value) -> Result<Staged> {
    let mut staged = staged_in_turn(backend, folder, &mut [(command, &mut *params)], Session::execute_checked)?;
    if let (Some(folder), Some(confinement)) = (folder, backend.confinement().cloned())
        && converts(command, params)
        && lets_run(&confinement, command, params)
        && let Some(session) = backend.session()
    {
        staged.handed = hand_footage(session, &confinement, folder, command, params, Session::execute_checked)?;
    }
    Ok(staged)
}

/// The door on the commands of one call, which the session runs in turn, each as `runs`: `folder` is the staged
/// folder of the app whose call this is, where the copies go, and `calls` are the commands the call names, each
/// with the parameters it runs with, which the door rewrites in place where they name a file it copies. Each is
/// handed its copies by itself, as a call of its own would be, but for those of the project's own footage,
/// which the session asks for as it reaches the conversion ([`handing`]). With no folder (a command of the
/// plugin's own, or a server no app holds), and behind a bridge, which has no files of its own to stage,
/// every command goes on as it came.
pub(crate) fn staged_in_turn(backend: &mut Backend, folder: Option<&Path>, calls: &mut [(&str, &mut Value)], runs: Runs) -> Result<Staged> {
    let (Some(folder), Some(confinement)) = (folder, backend.confinement().cloned()) else { return Ok(Staged::default()) };
    calls.iter_mut().try_fold(Staged::default(), |staged, (command, params)| Ok(staged.and(named(backend, folder, &confinement, command, params, runs)?)))
}

/// Whether the door withholding commands and the confinement let `command` run as it came. One either
/// refuses is handed nothing: a refused write to a source would otherwise be handed the copy in its place,
/// and run.
fn lets_run(confinement: &Confinement, command: &str, params: &Value) -> bool {
    withheld(command, params).is_none() && confinement.check_command(command, params).is_ok()
}

/// Whether `command`, or a step of it when it is a batch, is the conversion that writes beside the vector
/// file it reads.
fn converts(command: &str, params: &Value) -> bool {
    reached(command, params).any(|(reached, given)| converting(reached, given))
}

/// Hand `command`, which the session runs as `runs`, the copy of each file its parameters name that it would
/// write beside.
fn named(backend: &mut Backend, folder: &Path, confinement: &Confinement, command: &str, params: &mut Value, runs: Runs) -> Result<Staged> {
    if !reached(command, params).any(|(reached, given)| writes_beside(reached, given)) || !lets_run(confinement, command, params) {
        return Ok(Staged::default());
    }
    let reaches: Vec<(&str, &Value)> = reached(command, params).collect();
    let imports: Vec<Value> = reaches.iter().filter(|(reached, _)| *reached == LOTTIE).map(|(_, given)| (*given).clone()).collect();
    // A conversion of vector footage a document read in by the same batch shows cannot be handed a
    // copy: the door hands copies before the batch, and the document goes on naming the file where it
    // lies, since its paths are written in the file the command reads. EffectCraft runs a batch's steps
    // on the session itself and asks nothing between them (AD22), so such a batch is refused in these
    // words, which name the call that works. Only one whose document shows such footage is: the command
    // itself tells what the document shows, before the batch, and a batch that reads in nothing needing a
    // copy runs as the command line's does. Where the batch's own earlier steps decide what is read in,
    // nothing can tell it before the batch, and it is refused.
    let refused = match opening(&reaches) {
        Opening::Nothing => false,
        Opening::Undecided => true,
        Opening::Reads(opener, given) => reads_in_what_needs_a_copy(backend, confinement, &[(opener, given.clone())]),
    };
    if refused {
        return Err(CraftError::unsupported(opened_and_converted()));
    }
    let runs = runs_steps(command, runs);
    let mut lotties: Vec<Lottie> = Vec::new();
    for params in imports {
        let Some(source) = params.get(LOTTIE_PATH).and_then(Value::as_str).filter(|source| staging::needs_copy(confinement, source).is_some()) else {
            continue;
        };
        let source = source.to_string();
        let (written, externals) = probe(backend, confinement, &params, runs);
        if written.iter().any(|written| Path::new(written).parent() == Path::new(&source).parent()) {
            lotties.push(Lottie { params, source, externals });
        }
    }
    let mut sources: Vec<String> = lotties.iter().map(|lottie| lottie.source.clone()).collect();
    sources.extend(template_files(&reaches));
    if reaches.iter().any(|(reached, given)| converting(reached, given)) {
        vector_files(backend, confinement, params, &mut sources);
    }
    // An import reads a project or an `.aep` it is given as the commands above do, so a conversion after
    // one is refused in the same words when what the imports bring in, given the copies the call is given,
    // still shows such footage.
    let mut copies: Vec<(String, String)> = Vec::new();
    if imports_what_needs_a_copy(backend, folder, confinement, &reaches, &sources, &mut copies)? {
        return Err(CraftError::unsupported(opened_and_converted()));
    }
    let mut staged = Staged::default();
    for source in &sources {
        let Some(copy) = copy_of(backend, folder, &mut copies, source)? else { continue };
        staged.rewritten |= substitute(params, source, &copy);
    }
    for lottie in lotties.into_iter().filter(|lottie| !lottie.externals.is_empty()) {
        let Some((_, copy)) = copies.iter().find(|(source, _)| *source == lottie.source) else { continue };
        let mut params = lottie.params;
        substitute(&mut params, &lottie.source, copy);
        let (written, on_copy) = probe(backend, confinement, &params, runs);
        // The probe on the copy makes the same items in the same order as the probe on the source,
        // since both refuse every write: an image named where the import also writes one is the
        // written image, beside the copy as beside the source on the command line.
        let pairs = on_copy.into_iter().zip(lottie.externals).filter(|(on_copy, beside_source)| on_copy != beside_source && !written.contains(on_copy));
        staged.externals.extend(pairs);
    }
    Ok(staged)
}

/// The template files the call imports: the `path` of each import of one, as the command reads it,
/// whatever string a step holds that is not that. Which of them must be read from a copy is
/// [`staging::stage`]'s to tell, as for every source.
fn template_files(reaches: &[(&str, &Value)]) -> impl Iterator<Item = String> {
    reaches.iter().filter(|(reached, _)| *reached == templates::IMPORT).filter_map(|(_, given)| given.get(templates::IMPORT_PATH)?.as_str()).map(str::to_string)
}

/// Whether a `layer.create` makes shapes from vector footage: its `op` is that one, or a `$`
/// reference to an earlier step's result, which a batch fills in only as it runs. Any other op writes
/// nothing beside its source, and one that is not a string is refused by the command.
fn converts_vector(params: &Value) -> bool {
    params.get(CONVERT_OP).and_then(Value::as_str).is_some_and(|op| op == FROM_VECTOR || op.starts_with('$'))
}

/// Whether the command the call reaches is the conversion that writes beside the vector file it reads.
fn converting(reached: &str, params: &Value) -> bool {
    reached == CONVERT && converts_vector(params)
}

/// Whether the command the call reaches is one of the three that write beside the file they read.
fn writes_beside(reached: &str, params: &Value) -> bool {
    reached == LOTTIE || reached == templates::IMPORT || converting(reached, params)
}

/// The commands that read a project, or another document, into the session from a file: `file.open`
/// the one its `path` names, `file.openRecent` one of the recent projects, `file.revert` the project's
/// own file again, `file.newProject` the template project the settings name, when they name one, and
/// `file.importProject` and `file.importAep` the footage of another document, added to the project that
/// is open. What each shows comes from the file it reads, so none of it is in the project before the call.
const OPENS_A_PROJECT: [&str; 6] = ["file.open", "file.openRecent", "file.revert", "file.newProject", "file.importProject", "file.importAep"];

/// The commands that import files into the project, and so read a project or an `.aep` among them
/// without a command of the call naming it as one: `file.import` and `file.importMultiple` hand each
/// such path to `file.importProject` or `file.importAep`, `file.importRecent` imports a recent file
/// through `file.import`, and `essential.importTemplate` merges a template's project and media. Which
/// path is a project is the engine's to tell, so the import itself is run to see what it shows.
const IMPORTS: [&str; 4] = ["file.import", "file.importMultiple", "file.importRecent", templates::IMPORT];

/// The command that changes the settings, among them the template project `file.newProject` reads.
const SETTINGS: &str = "prefs.set";

/// What the door can tell before the call of a document the call reads into the session ahead of a
/// conversion of vector footage.
#[derive(Debug, PartialEq)]
enum Opening<'a> {
    /// No command reads one in before a conversion: a conversion before such a command converts what
    /// the project showed before the call, which the door reads as it always does.
    Nothing,
    /// The one command that does, with its parameters, which read the same document before the call as
    /// in it.
    Reads(&'a str, &'a Value),
    /// What is read in turns on what the call itself does first, which nothing can read before it runs:
    /// a parameter given as a `$` reference, which a batch fills in as it runs, a change of the
    /// settings, which name the template a new project reads, or a document read in before it, which
    /// changes the recent projects and the project's own file.
    Undecided,
}

/// The document the call reads into the session before its last conversion of vector footage, in the
/// order the call reaches its commands, so a conversion after the open is seen however many come before.
fn opening<'a>(reaches: &[(&'a str, &'a Value)]) -> Opening<'a> {
    let Some(last) = reaches.iter().rposition(|(reached, given)| converting(reached, given)) else { return Opening::Nothing };
    let before = reaches.get(..last).unwrap_or_default();
    let mut openers = before.iter().enumerate().filter(|(_, (reached, _))| OPENS_A_PROJECT.contains(reached));
    let Some((at, &(opener, given))) = openers.next() else { return Opening::Nothing };
    let settled = before.iter().take(at).any(|(reached, _)| *reached == SETTINGS);
    if references(given) || settled || openers.next().is_some() { Opening::Undecided } else { Opening::Reads(opener, given) }
}

/// Whether a string of `given` is a `$` reference to an earlier step's result, which a batch fills in
/// only as it runs, so what the command does cannot be read before the call.
fn references(given: &Value) -> bool {
    any_string(given, &|text| text.starts_with('$'))
}

/// The imports the call makes before its last conversion of vector footage, in the order it reaches its
/// commands, or `None` when what they read in turns on what the call itself does first, which nothing
/// can read before it runs, as for an open ([`Opening::Undecided`]): a parameter given as a `$`
/// reference, or a change of the settings before one, which decide how an import reads its files and
/// whether `file.importRecent` runs at all. An import after the last conversion is not converted.
fn importers<'a>(reaches: &[(&'a str, &'a Value)]) -> Option<Vec<(&'a str, &'a Value)>> {
    let Some(last) = reaches.iter().rposition(|(reached, given)| converting(reached, given)) else { return Some(Vec::new()) };
    let before = reaches.get(..last).unwrap_or_default();
    let imports: Vec<(&str, &Value)> = before.iter().filter(|(reached, _)| IMPORTS.contains(reached)).copied().collect();
    let settled =
        before.iter().rposition(|(reached, _)| IMPORTS.contains(reached)).is_some_and(|at| before.iter().take(at).any(|(reached, _)| *reached == SETTINGS));
    if settled || imports.iter().any(|(_, given)| references(given)) { None } else { Some(imports) }
}

/// Whether the imports the call makes before its last conversion of vector footage bring in vector
/// footage that must be read from a copy, run as the call runs them: each given a copy of every one of
/// `sources` its parameters name, as the door hands the call, made once for the call and kept in
/// `copies`. What an import makes of a file the call names then shows the copy, so what still needs one
/// was read from a file the call does not name, such as a project's, which only a conversion in a call
/// of its own can be handed a copy of. Only what the imports name is copied before the call can be
/// refused, and the call that works copies the same. Imports the call's own earlier steps decide count
/// too, since they cannot be run as the call runs them ([`importers`]).
fn imports_what_needs_a_copy(
    backend: &mut Backend,
    folder: &Path,
    confinement: &Confinement,
    reaches: &[(&str, &Value)],
    sources: &[String],
    copies: &mut Vec<(String, String)>,
) -> Result<bool> {
    let Some(imports) = importers(reaches) else { return Ok(true) };
    let mut handed: Vec<(&str, Value)> = Vec::with_capacity(imports.len());
    for (import, given) in imports {
        let mut given = given.clone();
        for source in sources {
            if any_string(&given, &|text| text == source)
                && let Some(copy) = copy_of(backend, folder, copies, source)?
            {
                substitute(&mut given, source, &copy);
            }
        }
        handed.push((import, given));
    }
    if handed.is_empty() {
        return Ok(false);
    }
    // Held until the probe has run: dropping it takes its folder, and what the probe made there, away.
    let _links = Links::hand(folder, confinement, &mut handed)?;
    Ok(reads_in_what_needs_a_copy(backend, confinement, &handed))
}

/// A folder of the probe's own in the staged folder, where each template the probe imports is read through
/// a link of its own. A template's import makes the folders of its media beside the name it is given, on the
/// disk itself, past the file service the scratch session refuses every write through ([`Probe`]); given the
/// link, it makes them in this folder, which goes whole, with them, once the probe has run. So the probe
/// writes nothing beside a template, whether the call reads it from a copy or where it is, and the media an
/// earlier import wrote beside it are never touched. A process killed while the probe runs leaves the folder,
/// holding links and empty folders alone, inside the container.
struct Links {
    folder: PathBuf,
}

impl Links {
    /// Have each template import of `commands` read the file its `path` names, as the command reads it,
    /// through a link in a new folder of the probe's under `staged`, the app's staged folder. A template the
    /// confinement does not let the session read, or that is no file, keeps its name, since the import
    /// refuses it before it makes any folder. `None` when no import reads one.
    fn hand(staged: &Path, confinement: &Confinement, commands: &mut [(&str, Value)]) -> Result<Option<Self>> {
        let mut links: Option<Self> = None;
        for (index, (command, given)) in commands.iter_mut().enumerate() {
            if *command != templates::IMPORT {
                continue;
            }
            let Some(named) = given.get(templates::IMPORT_PATH).and_then(Value::as_str) else { continue };
            let Some(target) = confinement.check(named, Access::Read).ok().filter(|target| target.is_file()) else { continue };
            let Some(name) = Path::new(named).file_name().map(ToOwned::to_owned) else { continue };
            if links.is_none() {
                links = Some(Self::new(staged, confinement)?);
            }
            let Some(made) = &links else { continue };
            // Each import has a folder of its own, so two templates of one name keep a link each.
            let link = made.folder.join(index.to_string()).join(name);
            link.parent().map_or(Ok(()), std::fs::create_dir).and_then(|()| std::os::unix::fs::symlink(&target, &link)).map_err(|error| cannot_link(&error))?;
            if let Some(slot) = given.get_mut(templates::IMPORT_PATH) {
                *slot = Value::from(link.to_string_lossy().into_owned());
            }
        }
        Ok(links)
    }

    /// A new folder under `staged`, named by this process's id and a count of its own, so no other probe,
    /// another engine's on the same container among them, takes the same one. It is made only where the
    /// confinement lets the session write, as every copy is ([`staging::stage`]).
    fn new(staged: &Path, confinement: &Confinement) -> Result<Self> {
        static MADE: AtomicU64 = AtomicU64::new(0);
        let folder = staged.join(format!(".probe-{}-{}", std::process::id(), MADE.fetch_add(1, Ordering::Relaxed)));
        confinement.check(&folder.to_string_lossy(), Access::Write).map_err(|error| cannot_link(&error))?;
        std::fs::create_dir_all(staged).and_then(|()| std::fs::create_dir(&folder)).map_err(|error| cannot_link(&error))?;
        Ok(Self { folder })
    }
}

impl Drop for Links {
    /// The folder holds what the probe made and links, which the removal takes away without following, so the
    /// templates they lead to stay. A folder the disk will not give up stays as it is.
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.folder);
    }
}

/// The refusal of a call whose probe cannot be given a template through a link, in the disk's words.
fn cannot_link(error: &dyn std::fmt::Display) -> CraftError {
    CraftError::io(format!("cannot make the link a probe of a template's import reads in the container's staged folder: {error}"))
}

/// The copy of `source` in `folder` for this call: made the first time the call asks for it and kept in
/// `copies` after, since [`staging::stage`] writes the copy again each time it is asked.
fn copy_of(backend: &Backend, folder: &Path, copies: &mut Vec<(String, String)>, source: &str) -> Result<Option<String>> {
    if let Some((_, copy)) = copies.iter().find(|(copied, _)| copied == source) {
        return Ok(Some(copy.clone()));
    }
    let copy = staging::stage(backend, folder, source)?;
    if let Some(copy) = &copy {
        copies.push((source.to_string(), copy.clone()));
    }
    Ok(copy)
}

/// Whether what `commands` read into the session shows vector footage that must be read from a copy
/// ([`vector_footage_to_copy`]). What a document shows is EffectCraft's to read, so the commands
/// themselves tell it, run in order on one scratch session ([`scratch`]) that starts from an empty
/// project, so that what it holds after is what they brought in, and that refuses every write made
/// through its file service ([`Probe`]); a template's import makes the folders of its media on the disk
/// itself, in the folder the caller hands it its template from ([`Links`]). One session runs them all, since what one does
/// can turn on an earlier one: `file.importRecent` runs only once there is recent footage, which an
/// import notes. A command the scratch session refuses reads in nothing the door could tell, and the
/// next still runs, since the batch, whose writes are not refused, may run both.
fn reads_in_what_needs_a_copy(backend: &mut Backend, confinement: &Confinement, commands: &[(&str, Value)]) -> bool {
    let Some(session) = backend.session() else { return false };
    let mut scratch = scratch(session, Probe::over(session.services.clone()), Some(confinement), false);
    for (command, given) in commands {
        // The batch itself answers a command refused here, and may run both.
        let _ = scratch.exec(command, given.clone());
    }
    scratch.session().is_some_and(|read| vector_footage_to_copy(&read.project, confinement).next().is_some())
}

/// What the session asks as it reaches each command of a call whose commands it runs in turn, a `replay`'s
/// lines and the rows of an MCP tool's list: a conversion of vector footage is handed the copies of the
/// footage it reads then ([`hand_footage`]), whichever command before it brought the footage in and whether or
/// not it named the file. A copy the disk will not take refuses the conversion, in the disk's words. What the
/// door left for the import before the command, in `staged`, is done first ([`Staged::finish`]): a save would
/// write, and an undo bring back, an image named beside the copy, where none lies.
///
/// A batch is asked about before its first step, so what its own steps bring in from a file they do not
/// name, a folder missing footage is looked for in, has no copy yet when a later step converts it. The
/// session's file service refuses the images that would land beside it ([`crate::session::confine`]), and
/// the conversion makes its shapes without them and names each in the `skipped` of its result; a replay's
/// report holds no command's result, so there the replay names each on the batch's line ([`crate::replay`]).
pub(crate) fn handing(confinement: Confinement, folder: PathBuf, staged: StagedInTurn) -> CommandGate {
    Arc::new(move |session: &mut Session, command: &str, params: &Value| {
        finish(&staged, session);
        if !converts(command, params) {
            return Ok(());
        }
        // The session has checked by now what it checks of the command's parameters, so what is left of its run
        // is `Session::execute`'s, for a line of a replay, whose parameters it does not check, as for a tool's row.
        let handed = hand_footage(session, &confinement, &folder, command, params, Session::execute).map_err(|refused| refused.to_string())?;
        staged.lock().unwrap_or_else(PoisonError::into_inner).handed = handed;
        Ok(())
    })
}

/// [`Staged::finish`] of what the door left for a list's commands.
pub(crate) fn finish(staged: &StagedInTurn, session: &mut Session) {
    staged.lock().unwrap_or_else(PoisonError::into_inner).finish(session);
}

/// Have the footage the conversion `command` is, or is a batch of, reads show copies, made first for all of
/// it, where it is vector footage in a folder the session may not write, and `runs` is how the session runs
/// `command`. The footage of the conversion that is the first command to run is told now ([`read_by`]), and it
/// is refused when the disk will not take a copy of that. When that conversion fails before it converts
/// anything, it and the batch that ends at it are handed nothing, and the session's run says why. Which footage
/// a conversion after another step of its batch reads, nothing tells before the batch runs, so there each file
/// the project shows is copied that the disk takes, and none is a reason to refuse, since the conversion may
/// read no such file: one it does read without a copy, it converts without the images that would land beside
/// the file, and names each in its answer, as [`handing`] says of footage the batch itself brings in.
///
/// It is no undo step, since each item shows the same bytes, but the project is changed, as it should be
/// saved: the footage then lies inside the container with the images made of it. A conversion that comes to
/// nothing leaves no such images, so the project is put back once it has run ([`Handed::finish`]). Other footage
/// of the bundle keeps its path, which an opening follows once an update has moved the bundle
/// ([`crate::open_check`]).
fn hand_footage(session: &mut Session, confinement: &Confinement, folder: &Path, command: &str, params: &Value, runs: Runs) -> Result<Option<Handed>> {
    let shown: BTreeSet<String> = vector_footage_to_copy(&session.project, confinement).map(str::to_string).collect();
    if shown.is_empty() {
        return Ok(None);
    }
    let mut steps = reached(command, params).filter(|(step, _)| *step != BATCH);
    let first = match steps.next().filter(|(step, given)| converting(step, given)) {
        Some((_, given)) => read_by(session, confinement, given, runs_steps(command, runs)),
        None => Some(Vec::new()),
    };
    let Some(first) = first else { return Ok(None) };
    let later = steps.any(|(step, given)| converting(step, given));
    let mut copies: BTreeMap<String, String> = BTreeMap::new();
    for source in shown {
        let read = first.contains(&source);
        if !read && !later {
            continue;
        }
        match staging::stage_confined(confinement, folder, &source) {
            Ok(Some(copy)) => {
                copies.insert(source, copy);
            }
            Err(refused) if read => return Err(refused),
            Ok(None) | Err(_) => {}
        }
    }
    if copies.is_empty() {
        return Ok(None);
    }
    let before = Arc::clone(&session.project);
    let mut project = Arc::clone(&before);
    for item in Arc::make_mut(&mut project).items.values_mut() {
        if let ItemKind::Footage(footage) = &mut item.kind
            && let Some(copy) = copies.get(&footage.path)
        {
            footage.path.clone_from(copy);
        }
    }
    restate(session, Arc::clone(&project));
    Ok(Some(Handed { before, on_copies: project }))
}

/// The vector files a conversion with `params`, run as `runs`, reads on `session` as it stands, found by running
/// it on a scratch session ([`scratch`]) over files that note what they are asked for ([`Asked`]). The conversion
/// finds its layers itself, by an id, a place, a name or the selection, and reads every file they show before it
/// converts any (`crates/engine/src/cmd/create.rs`:134-152), so what it asks for is what it targets. `None` when
/// it fails there, as it then does on the session, whose run gives the words.
fn read_by(session: &Session, confinement: &Confinement, params: &Value, runs: Runs) -> Option<Vec<String>> {
    let asked = Arc::new(Asked { own: Arc::clone(&session.services), files: Mutex::default() });
    let mut scratch = scratch(session, Probe::over(asked.clone()), Some(confinement), true);
    runs(scratch.session()?, CONVERT, params.clone()).ok()?;
    Some(noted(&asked.files))
}

/// The files of a conversion run only to learn what it reads: each file it asks for that `own`, the session's
/// service, has is noted and answered with a vector document that draws nothing, which the engine tells by its
/// bytes whatever the file is called (`crates/engine/src/interchange/vector.rs`:335-354). So no file is read
/// from the disk or converted, however large, and only one that is gone or that the session may not read stops
/// the conversion before it has asked for the last, as it stops it on the session. One that is there and holds
/// no vector document is told by the session's run alone, after the copies are made ([`Handed::finish`]).
struct Asked {
    own: Arc<dyn Services>,
    files: Mutex<Vec<String>>,
}

/// A vector document that draws nothing.
const DRAWS_NOTHING: &[u8] = br#"<svg xmlns="http://www.w3.org/2000/svg" width="1" height="1"/>"#;

// A conversion asks its files for their bytes and writes the images they hold, of which this document has none,
// and it asks a file service nothing else, so no other call has an answer of its own to give here.
#[allow(clippy::missing_trait_methods)]
impl Services for Asked {
    fn read_file(&self, path: &str) -> io::Result<Vec<u8>> {
        if !self.own.exists(path) {
            return Err(io::Error::new(io::ErrorKind::NotFound, format!("{path}: the session has no such file")));
        }
        note(&self.files, path);
        Ok(DRAWS_NOTHING.to_vec())
    }

    fn write_file(&self, path: &str, _: &[u8]) -> io::Result<()> {
        Err(io::Error::new(io::ErrorKind::PermissionDenied, format!("{path}: a conversion run to learn what it reads writes nothing")))
    }
}

/// The refusal of a call that converts vector footage in the same call that opens or imports a project,
/// or imports a folder, whose files it names no more than a project's, in the words of a capability this
/// build was put together without, naming at the end the call that works.
fn opened_and_converted() -> String {
    format!(
        "`{CONVERT}` is not available in this build in a call that opens or imports a project or a folder: what it brings in is not there before the call, so no copy can be handed over of a file it shows in a folder this build may read and never write, beside which its images would land; open or import in one call and convert in the next"
    )
}

/// The file of each footage item of `project` that is vector footage, as the engine tells it
/// ([`vector::is_vector`]), and must be read from a copy ([`staging::needs_copy`]).
fn vector_footage_to_copy<'a>(project: &'a Project, confinement: &'a Confinement) -> impl Iterator<Item = &'a str> {
    project.items.values().filter_map(move |item| match &item.kind {
        ItemKind::Footage(footage) if vector::is_vector(footage) && staging::needs_copy(confinement, &footage.path).is_some() => Some(footage.path.as_str()),
        _ => None,
    })
}

/// Add to `sources` every vector file, as the engine tells one ([`vector::is_vector`]), that must be
/// read from a copy ([`staging::needs_copy`]) and that a string of a batch that converts names: the import
/// the conversion's footage may come from is an earlier step of it.
fn vector_files(backend: &mut Backend, confinement: &Confinement, params: &Value, sources: &mut Vec<String>) {
    let Some(importer) = backend.session().and_then(|session| session.importer.clone()) else { return };
    each_string(params, &mut |text| {
        let names_one = staging::needs_copy(confinement, text).is_some() && importer.probe(text).is_ok_and(|footage| vector::is_vector(&footage));
        if names_one && !sources.iter().any(|known| known == text) {
            sources.push(text.to_string());
        }
    });
}

/// Call `each` with every string `value` holds. The depth is the parse's: every call's parameters
/// come from JSON text, which `serde_json` reads to a bounded depth.
fn each_string(value: &Value, each: &mut dyn FnMut(&str)) {
    match value {
        Value::String(text) => each(text),
        Value::Array(values) => values.iter().for_each(|value| each_string(value, each)),
        Value::Object(fields) => fields.values().for_each(|value| each_string(value, each)),
        _ => {}
    }
}

/// Whether a string `value` holds passes `test`.
fn any_string(value: &Value, test: &dyn Fn(&str) -> bool) -> bool {
    let mut found = false;
    each_string(value, &mut |text| found |= test(text));
    found
}

/// Have every string of `value` that is `source` be `copy`; whether any was.
fn substitute(value: &mut Value, source: &str, copy: &str) -> bool {
    match value {
        Value::String(text) if text == source => {
            *text = copy.to_string();
            true
        }
        Value::Array(values) => values.iter_mut().fold(false, |any, value| substitute(value, source, copy) | any),
        Value::Object(fields) => fields.values_mut().fold(false, |any, value| substitute(value, source, copy) | any),
        _ => false,
    }
}

/// The files the Lottie import with `params`, run as `runs`, tries to write, and the files the footage it
/// makes shows, found by running it once on a scratch session ([`scratch`]). Nothing is written: an embedded
/// image whose write is refused is dropped, so each footage item the probe makes is an image the Lottie
/// file names, in the order the import makes them. The import's own failure is the real run's to answer.
fn probe(backend: &mut Backend, confinement: &Confinement, params: &Value, runs: Runs) -> (Vec<String>, Vec<String>) {
    let Some(session) = backend.session() else { return (Vec::new(), Vec::new()) };
    let probe = Probe::over(session.services.clone());
    let mut scratch = scratch(session, probe.clone(), Some(confinement), true);
    let made = scratch.session().and_then(|scratch| runs(scratch, LOTTIE, params.clone()).ok());
    let ids = made.as_ref().and_then(|made| made.get("items")).and_then(Value::as_array).into_iter().flatten().filter_map(Value::as_u64);
    let project = scratch.session().map(|scratch| scratch.project.clone());
    let shown = ids
        .filter_map(|id| match project.as_ref().and_then(|project| project.items.get(&ItemId(id))).map(|item| &item.kind) {
            Some(ItemKind::Footage(footage)) => Some(footage.path.clone()),
            _ => None,
        })
        .collect();
    (noted(&probe.writes.refused), shown)
}

/// A scratch session that shares the file service of `session`, through `probe`, its project's path,
/// its settings and its importer, which tells the footage of an import what it is, and, `with_project`,
/// its project and editor state, and is confined as `session` is (`confinement`, none for a session
/// that is not), so the confinement checks every command and every read the scratch makes as it checks
/// the real session's, and the probe sees what the session may see and no more. Without the project it
/// starts from an empty one, so what a command reads into it is all it holds.
fn scratch(session: &Session, probe: Arc<StandIn<Probe>>, confinement: Option<&Confinement>, with_project: bool) -> Backend {
    let mut scratch = Session::new();
    scratch.services = probe;
    scratch.path = session.path.clone();
    scratch.prefs = session.prefs.clone();
    scratch.importer = session.importer.clone();
    if with_project {
        scratch.project = session.project.clone();
        scratch.state = session.state.clone();
    }
    let mut scratch = Backend::headless(scratch);
    if let Some(confinement) = confinement {
        scratch.confine(confinement.clone());
    }
    scratch
}

/// A rehearsal of the session `backend` runs: a scratch session ([`scratch`]) holding its project and
/// editor state, confined as it is, on which a change is made first to learn how it ends. A command
/// refused there is refused in the words and kind the session itself would answer, while the session
/// stays as it was and nothing is written: the probe beneath refuses every write ([`Probe`]).
pub(crate) fn rehearsal(backend: &mut Backend) -> Result<Backend> {
    let confinement = backend.confinement().cloned();
    let session = crate::runner::session(backend)?;
    Ok(scratch(session, Probe::over(session.services.clone()), confinement.as_ref(), true))
}

/// How the scratch session's file service, beneath its confinement, writes: both ways a command writes are
/// noted and refused, as a folder the session may not write refuses them, keeping a file among them, whose
/// own way makes the file's folder first. Every other call is the real session's own service's
/// ([`StandIn`]), none left to the trait's answer: whatever a command asks of a file short of writing it,
/// the scratch session must be told what the session would be, or the two end differently.
#[derive(Default)]
struct Probe {
    refused: Mutex<Vec<String>>,
}

impl Probe {
    /// A probe that has noted no write yet, standing in for the service `own`.
    fn over(own: Arc<dyn Services>) -> Arc<StandIn<Self>> {
        Arc::new(StandIn { own, writes: Self::default() })
    }

    fn refuse(&self, path: &str) -> io::Error {
        note(&self.refused, path);
        io::Error::new(io::ErrorKind::PermissionDenied, "a probe writes nothing")
    }
}

/// Add `path` to a list, one whose lock a panic poisoned too.
fn note(list: &Mutex<Vec<String>>, path: &str) {
    list.lock().unwrap_or_else(PoisonError::into_inner).push(path.to_string());
}

/// What a list holds now; a list whose lock a panic poisoned holds what was noted before it.
fn noted(list: &Mutex<Vec<String>>) -> Vec<String> {
    list.lock().map_or_else(|poisoned| poisoned.into_inner().clone(), |held| held.clone())
}

impl Writes for Probe {
    fn write_file(&self, _: &dyn Services, path: &str, _: &[u8]) -> io::Result<()> {
        Err(self.refuse(path))
    }

    fn store_file(&self, _: &dyn Services, path: &str, _: &[u8]) -> io::Result<()> {
        Err(self.refuse(path))
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::services::tests::passes_every_read_on;

    /// A file service that answers every read as no file at all and keeps what it is asked to write,
    /// so a probe over it shows whether a write reached it.
    #[derive(Default)]
    struct Nothing {
        written: Mutex<Vec<String>>,
    }

    impl Services for Nothing {
        fn read_file(&self, _: &str) -> io::Result<Vec<u8>> {
            Err(io::Error::new(io::ErrorKind::NotFound, "nothing"))
        }

        fn write_file(&self, path: &str, _: &[u8]) -> io::Result<()> {
            self.written.lock().expect("the list").push(path.to_string());
            Ok(())
        }
    }

    /// The scratch session reads a file through the service beneath and sees only what the
    /// confinement lets the session see, and its probe refuses both ways a command writes without the
    /// service or the disk seeing them: no folder is made for a file it is asked to keep.
    #[test]
    fn the_scratch_session_reads_as_the_session_may_and_writes_nothing() {
        let dir = tempfile::tempdir().expect("a scratch folder");
        let real = dir.path().canonicalize().expect("the folder resolves");
        let (inside, outside) = (real.join("inside"), real.join("outside"));
        for folder in [&inside, &outside] {
            std::fs::create_dir_all(folder).expect("a folder");
            std::fs::write(folder.join("there.txt"), b"there").expect("a file");
        }
        let confinement = Confinement::new(std::slice::from_ref(&inside), &[]).expect("the confinement");
        let beneath = Arc::new(Nothing::default());
        let probe = Probe::over(beneath.clone());
        let mut scratch = scratch(&Session::new(), probe.clone(), Some(&confinement), true);
        let services = scratch.session().expect("a session").services.clone();
        let file = |folder: &Path| folder.join("there.txt").display().to_string();
        assert!(services.read_file(&file(&inside)).is_err(), "a file is read by the service beneath");
        assert!(services.exists(&file(&inside)) && services.is_dir(&inside.display().to_string()), "what the session may read is seen");
        assert!(!services.exists(&file(&outside)) && services.list_dir(&outside.display().to_string()).is_empty(), "nothing else is");
        let kept = inside.join("made").join("kept.png").display().to_string();
        assert!(services.write_file(&file(&inside), b"x").is_err() && services.store_file(&kept, b"x").is_err());
        assert_eq!(noted(&probe.writes.refused), vec![file(&inside), kept], "each write is noted");
        assert!(noted(&beneath.written).is_empty(), "no write reached the service");
        assert!(!inside.join("made").exists(), "no folder was made");
    }

    /// Every call a scratch session makes of its file service, but for a write, is answered by the session's
    /// own service: none is left to the trait's own answer.
    #[test]
    fn every_call_of_the_probes_service_but_a_write_reaches_the_sessions_own() {
        passes_every_read_on(Probe::default());
    }

    /// A relink tried on a scratch session finds what the session itself finds: the file it opens inside the
    /// session's folders is vouched for by every service beneath the scratch session's confinement, down to
    /// the disk's.
    #[test]
    fn a_relink_on_the_scratch_session_finds_what_the_session_finds() {
        let (_dir, [container, ..], confinement) = roots();
        let (here, moved) = (container.join("here"), container.join("moved"));
        std::fs::create_dir(&here).expect("a folder");
        let picture = here.join("still.png");
        image::RgbImage::from_pixel(2, 2, image::Rgb([200, 30, 30])).save(&picture).expect("the picture is written");
        let mut backend = crate::session::tests::backend_running([]);
        crate::session::confine(&mut backend, confinement);
        backend.exec("file.import", serde_json::json!({"paths": [picture]})).expect("the picture imports");
        std::fs::rename(&here, &moved).expect("the folder moves");
        let mut scratch = rehearsal(&mut backend).expect("a scratch session");
        let found = |backend: &mut Backend| backend.exec("file.relinkFootage", serde_json::json!({"folder": moved, "dryRun": true, "wait": true}));
        let on_scratch = found(&mut scratch).expect("the scratch session looks for the file");
        assert_eq!(on_scratch.get("matched"), Some(&Value::from(1)), "{on_scratch}");
        assert_eq!(on_scratch, found(&mut backend).expect("the session looks for the file"));
    }

    /// A container the session may write, a bundle it may only read and a folder outside both, inside a
    /// scratch folder of their own, with the confinement over them.
    pub(crate) fn roots() -> (tempfile::TempDir, [PathBuf; 3], Confinement) {
        let dir = tempfile::tempdir().expect("a scratch folder");
        let real = dir.path().canonicalize().expect("the folder resolves");
        let roots = [real.join("container"), real.join("bundle"), real.join("outside")];
        for folder in &roots {
            std::fs::create_dir_all(folder).expect("a folder");
        }
        let [container, bundle, _] = &roots;
        let confinement = Confinement::new(&[container.clone(), bundle.clone()], std::slice::from_ref(container)).expect("the confinement");
        (dir, roots, confinement)
    }

    /// The parameters of a template's import of `path`.
    fn import_of(path: &Path) -> Value {
        serde_json::json!({"path": path.display().to_string(), "addToComp": false})
    }

    /// Each template import the probe runs reads the file its `path` names through a link of its own, two of
    /// one name included, in a new folder under the staged folder, and the folder goes whole once the probe
    /// is done with it, the files the links led to staying. A template the session may not read, a path that
    /// is no file, a link in the container that leads out of it, another command and a call with no template import are handed no link, and a call with no
    /// link makes no folder.
    #[test]
    fn the_probe_reads_each_template_through_a_link_in_a_folder_it_takes_away() {
        let (_dir, [container, bundle, outside], confinement) = roots();
        let staged = container.join("staged");
        let templates = [bundle.join("a").join("card.ectemplate"), bundle.join("b").join("card.ectemplate"), container.join("docs").join("card.ectemplate")];
        for template in templates.iter().chain([&outside.join("card.ectemplate")]) {
            std::fs::create_dir_all(template.parent().expect("a folder")).expect("its folder");
            std::fs::write(template, b"a template").expect("the file");
        }
        let escape = container.join("docs").join("escape.ectemplate");
        std::os::unix::fs::symlink(outside.join("card.ectemplate"), &escape).expect("a link out of the container");
        let others = [import_of(&outside.join("card.ectemplate")), import_of(&bundle.join("a")), import_of(&templates[0]), import_of(&escape)];
        let mut commands: Vec<(&str, Value)> = templates.iter().map(|template| (templates::IMPORT, import_of(template))).collect();
        commands.extend([
            (templates::IMPORT, others[0].clone()),
            (templates::IMPORT, others[1].clone()),
            ("file.importRecent", others[2].clone()),
            (templates::IMPORT, others[3].clone()),
        ]);
        let links = Links::hand(&staged, &confinement, &mut commands).expect("the links are made").expect("a folder for them");
        assert_eq!(links.folder.parent(), Some(staged.as_path()), "the folder is the probe's own, in the staged folder");
        let read: Vec<PathBuf> = commands.iter().take(3).map(|(_, given)| PathBuf::from(given["path"].as_str().expect("a path"))).collect();
        for (link, template) in read.iter().zip(&templates) {
            assert!(link.starts_with(&links.folder), "{} is read in the probe's folder", template.display());
            assert_eq!(link.file_name(), template.file_name(), "the link has the template's name");
            assert_eq!(std::fs::read_link(link).expect("a link"), *template, "the link leads to the file the import names");
        }
        assert_ne!(read[0].parent(), read[1].parent(), "two templates of one name each keep a link");
        let kept: Vec<Value> = commands.iter().skip(3).map(|(_, given)| given.clone()).collect();
        assert_eq!(
            kept, others,
            "a template the session may not read, one a link leads out of the container to, a folder and another command keep their names"
        );
        drop(links);
        assert_eq!(std::fs::read_dir(&staged).expect("the staged folder reads").count(), 0, "the probe's folder is gone");
        assert!(templates.iter().all(|template| template.is_file()), "the templates the links led to stay");
        let mut nothing: Vec<(&str, Value)> = vec![("file.import", serde_json::json!({"paths": [templates[0].display().to_string()]}))];
        assert!(Links::hand(&container.join("unmade"), &confinement, &mut nothing).expect("nothing to make").is_none());
        assert!(!container.join("unmade").exists(), "no folder is made for a call with no link");
    }

    /// The probe's folder is made only where the session may write: a staged folder that is a link out of
    /// the container refuses the call in the confinement's words, and nothing is made outside.
    #[test]
    fn no_folder_is_made_for_the_probe_outside_the_write_root() {
        let (_dir, [container, bundle, outside], confinement) = roots();
        let staged = container.join("staged");
        std::os::unix::fs::symlink(&outside, &staged).expect("a link out of the container in the staged folder's place");
        let template = bundle.join("card.ectemplate");
        std::fs::write(&template, b"a template").expect("the file");
        let refused = Links::hand(&staged, &confinement, &mut [(templates::IMPORT, import_of(&template))]).err().expect("the folder is refused");
        let words = refused.to_string();
        assert!(
            matches!(refused, CraftError::Io { .. })
                && words.contains("cannot make the link a probe of a template's import reads in the container's staged folder: cannot write")
                && words.contains("it is outside the automation roots"),
            "{words}"
        );
        assert_eq!(std::fs::read_dir(&outside).expect("the folder reads").count(), 0, "nothing was made outside the container");
    }

    /// Every string the parameters hold that is the source, at any depth, becomes the copy, and no
    /// other string changes, not one that only starts with the source's name.
    #[test]
    fn the_copy_takes_the_place_of_every_string_that_is_the_source() {
        let mut params = serde_json::json!({"path": "/b/a.pdf", "steps": [{"params": {"paths": ["/b/a.pdf", "/b/a.pdf.png"]}}], "name": "/b/a"});
        assert!(substitute(&mut params, "/b/a.pdf", "/s/1/a.pdf"));
        assert_eq!(params, serde_json::json!({"path": "/s/1/a.pdf", "steps": [{"params": {"paths": ["/s/1/a.pdf", "/b/a.pdf.png"]}}], "name": "/b/a"}));
        assert!(!substitute(&mut params, "/b/other.pdf", "/s/2/other.pdf"), "nothing names another file");
    }

    /// A conversion writes beside its source only under `shapesFromVector`, or when a batch fills its
    /// op in as it runs; every other op, and one that is missing or not a string, writes nothing.
    #[test]
    fn only_a_conversion_from_vector_footage_counts_as_one() {
        for op in [serde_json::json!("shapesFromVector"), serde_json::json!("$1.op")] {
            assert!(converts_vector(&serde_json::json!({ "op": op })), "{op}");
        }
        for params in
            [serde_json::json!({"op": "editableText"}), serde_json::json!({"op": "ShapesFromVector"}), serde_json::json!({"op": 1}), serde_json::json!({})]
        {
            assert!(!converts_vector(&params), "{params}");
        }
        let convert = serde_json::json!({"op": "shapesFromVector"});
        assert!(converting(CONVERT, &convert), "the conversion is the layer command's own");
        assert!(!converting("layer.addItem", &convert), "the same `op` on another command converts nothing");
    }

    /// A conversion after a command that reads a document into the session may convert what it brings in,
    /// which is read from the command and its parameters, unless the call itself decides it first; a
    /// conversion of what the project showed before the call, and a call missing either, reads nothing in.
    #[test]
    fn only_a_conversion_after_an_open_converts_what_the_call_reads_in() {
        let open = serde_json::json!({"path": "/b/shows.ecproj"});
        let none = serde_json::json!({});
        let convert = serde_json::json!({"op": "shapesFromVector"});
        let text = serde_json::json!({"op": "editableText"});
        for opener in ["file.open", "file.openRecent", "file.revert", "file.newProject", "file.importProject", "file.importAep"] {
            assert_eq!(opening(&[(opener, &open), (CONVERT, &convert)]), Opening::Reads(opener, &open), "the conversion converts what `{opener}` brings in");
        }
        assert_eq!(
            opening(&[(LOTTIE, &open), ("file.open", &open), (CONVERT, &convert)]),
            Opening::Reads("file.open", &open),
            "a command before them both changes nothing of the order"
        );
        assert_eq!(
            opening(&[(CONVERT, &convert), ("file.open", &open), (CONVERT, &convert)]),
            Opening::Reads("file.open", &open),
            "a conversion before the open leaves the one after it to convert what the open brought in"
        );
        let decided = [
            [(SETTINGS, &open), ("file.newProject", &none), (CONVERT, &convert)],
            [("file.open", &open), ("file.openRecent", &none), (CONVERT, &convert)],
            [("comp.new", &none), ("file.importAep", &serde_json::json!({"path": "/b/a.aep", "allowLosses": "$1.comp"})), (CONVERT, &convert)],
        ];
        for call in &decided {
            assert_eq!(opening(call), Opening::Undecided, "what is read in turns on the call itself: {call:?}");
        }
        assert_eq!(opening(&[(CONVERT, &convert), ("file.open", &open)]), Opening::Nothing, "the conversion converts what the project already showed");
        assert_eq!(opening(&[(SETTINGS, &open), (CONVERT, &convert), ("file.newProject", &none)]), Opening::Nothing, "nothing is read in before it");
        assert_eq!(opening(&[("file.importProject", &open), (CONVERT, &text)]), Opening::Nothing, "a conversion of another kind is handed its copy");
        assert_eq!(opening(&[("file.open", &open)]), Opening::Nothing, "no conversion at all");
        assert_eq!(opening(&[(CONVERT, &convert)]), Opening::Nothing, "no open at all");
        assert_eq!(opening(&[]), Opening::Nothing, "nothing at all");
    }

    /// Every import before the last conversion is read, however many there are and wherever among the
    /// call's other commands; one after it, another command, and a call with no conversion are not.
    /// What the call decides first is not read at all: a `$` reference anywhere in an import's
    /// parameters, or a change of the settings before an import, though not one after the last.
    #[test]
    fn only_an_import_before_the_conversion_is_read() {
        let given = serde_json::json!({"paths": ["/b/a.ecproj"]});
        let none = serde_json::json!({});
        let convert = serde_json::json!({"op": "shapesFromVector"});
        for importer in ["file.import", "file.importMultiple", "file.importRecent", "essential.importTemplate"] {
            assert_eq!(
                importers(&[(importer, &given), (CONVERT, &convert)]),
                Some(vec![(importer, &given)]),
                "`{importer}` brings in what the conversion converts"
            );
        }
        assert_eq!(
            importers(&[("file.import", &given), ("comp.new", &none), ("file.importMultiple", &none), (CONVERT, &convert), ("file.import", &none)]),
            Some(vec![("file.import", &given), ("file.importMultiple", &none)]),
            "each import before the last conversion, and none after it"
        );
        assert_eq!(importers(&[("file.import", &given)]), Some(Vec::new()), "no conversion at all");
        assert_eq!(importers(&[("file.importLottie", &given), ("file.open", &given), (CONVERT, &convert)]), Some(Vec::new()), "no other command is an import");
        let referenced = serde_json::json!({"paths": ["/b/a.pdf"], "page": {"n": ["$1.page"]}});
        assert_eq!(importers(&[("file.import", &given), ("file.import", &referenced), (CONVERT, &convert)]), None, "a `$` reference in one import");
        assert_eq!(importers(&[("file.import", &given), (SETTINGS, &none), ("file.importRecent", &given), (CONVERT, &convert)]), None, "settings before one");
        assert_eq!(
            importers(&[("file.import", &given), (SETTINGS, &none), (CONVERT, &convert)]),
            Some(vec![("file.import", &given)]),
            "settings after the last import"
        );
    }
}
