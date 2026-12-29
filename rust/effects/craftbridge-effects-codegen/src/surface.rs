//! The API surface: every command and tool of the pinned engine, with each command's keys typed by
//! [`crate::types`], each entry marked refused if the confined engine refuses it ([`crate::refused`]),
//! each command marked withheld if the plugin's own door refuses it whatever it is given, and each
//! command marked if the engine's batch refuses a step of it, with the plugin's own methods and doors and
//! the keys each takes, as the JSON `generated/api-surface.json` holds.
//!
//! Everything is read from EffectCraft's own registry through its public functions, never from its
//! sources: `command_specs` for the commands, `params_schema` for the keys a command takes and which of
//! them are required, and the automation crate's tool catalogue. The refusal marks are read the same
//! way — through the refusal itself, which EffectCraft answers publicly for a command or a tool it
//! withholds while confined, or for a step its batch refuses — never from a list of refused names, which
//! EffectCraft keeps private; and
//! the plugin's mark is its door's own answer (`craftbridge_effects::withheld_outright`), never a list
//! kept here. The door withholds no tool by name: it reads the commands a tool call runs. The output is
//! a pure function of the pinned engine, the plugin, the pin and the descriptions of the reads' replies
//! below, so a regeneration is byte for byte the file that was committed.
//!
//! Each tool and command an app reads the document through carries what each form of its reply holds, as
//! the conformance runner describes it from the corpus into the file it writes before the surface is built
//! ([`crate::replies`]), and the surface gives the engine's tick, `ticksPerSecond`, EffectCraft's own
//! `TICKS_PER_SECOND` (`crates/time/src/lib.rs`) as the engine the codegen links defines it, which a pin
//! that moves it changes with no edit here.
//!
//! The same registry is probed before the surface is built ([`build_and_probe`], [`crate::probe`]): in a
//! child process of the codegen's own, each command is run on a confined headless session of two
//! compositions to read whether it acts in the composition `comp` names, in the active one or in
//! neither, whether its steps fold under one `merge` key, and how it reads each key its `params` text
//! names with no forms. The surface takes the verdicts: `comp` and `merge` each join the keys of the
//! commands that read it where their `params` text does not name it ([`keys_of`]), a key read as a
//! reference to a layer or a composition, or a list of them, is typed so, and `ignoresComp` marks each
//! command that acts in the active composition whatever `comp` names. The codegen reports the verdicts
//! with the surface.

use crate::model::{Command, Key, Method, Surface, Tool};
use crate::probe::{COMP, Finding, Fold, MERGE, Probe, Taken, Verdict};
use crate::replies::Entry;
use crate::types::{KeyType, names_no_forms, type_key};
use effectcraft_automation::confine::Confinement;
use effectcraft_automation::tools;
use effectcraft_engine::commands::{accepted_params, params_schema};
use effectcraft_engine::{CommandSpec, command_specs};
use serde_json::Value;
use std::collections::BTreeMap;

/// The file the surface is written to.
pub(crate) const FILE: &str = "api-surface.json";

/// A well-formed pin for the tests: the surface records the pin it is given, so they need not follow the
/// workspace's.
#[cfg(test)]
pub(crate) const TEST_PIN: &str = "0123abcd";

/// The version of the pinned engine, as EffectCraft's own crates were built with it: the constant the
/// surface's `engineVersion` is read from and the plugin's `info` reports, so the two cannot name
/// different versions.
pub(crate) const ENGINE_VERSION: &str = effectcraft_engine::project::APP_VERSION;

/// The surface of the pinned engine, `pin` being the commit the workspace's pin names, with what `probe`
/// read of the same registry and the descriptions of the reads' replies, `reads`: the one reading of the
/// registry that the surface file, and the facades, the facade model and the reference made from that file,
/// all share. A registry that named one command twice is refused here ([`Surface::ensure_unique`]).
pub(crate) fn build(pin: &str, probe: &Probe, reads: Vec<Entry>) -> Result<Surface, String> {
    check_pin(pin)?;
    surface_of(pin, ENGINE_VERSION, command_specs(), tools::catalogue(), probe, reads)
}

/// What the probe reads of the pinned registry ([`crate::probe`]), in a child process of its own, and
/// [`build`] with it.
pub(crate) fn build_and_probe(pin: &str, reads: Vec<Entry>) -> Result<(Surface, Probe), String> {
    let probe = crate::probe::contained(&mut crate::probe::child()?, &std::env::temp_dir())?;
    Ok((build(pin, &probe, reads)?, probe))
}

/// How many words the largest enum key of the pinned registry's commands offers, as the surface types their
/// keys: an enum's words are the ones its key's piece of the `params` text lists ([`named_keys`]), and nothing
/// the probe reads types a key as an enum ([`keys_of`]), so the count is read without the probe and before
/// the surface, which carries the reads' replies whose words the conformance runner holds to it.
pub(crate) fn largest_enum() -> usize {
    command_specs().iter().flat_map(named_keys).filter_map(|key| key.values.map(|words| words.len())).max().unwrap_or(0)
}

/// The descriptions of the reads' replies the repository holds, where the conformance runner writes them.
#[cfg(test)]
pub(crate) fn committed_replies() -> std::path::PathBuf {
    std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../craftbridge-effects-conformance/generated").join(craftbridge_read_replies::FILE_NAME)
}

/// The reads [`committed_replies`] describes.
#[cfg(test)]
pub(crate) fn committed_reads() -> Vec<Entry> {
    crate::replies::parse(&std::fs::read_to_string(committed_replies()).unwrap()).unwrap()
}

/// The generated surface file the repository holds, as its reader reads it.
#[cfg(test)]
pub(crate) fn committed_surface() -> Surface {
    Surface::parse(&std::fs::read_to_string(std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("generated").join(FILE)).unwrap()).unwrap()
}

/// The surface of the pinned engine at [`TEST_PIN`], with the replies the repository describes, and what the
/// probe read of it, built once for every test of the crate: the probe runs the whole registry in a child of
/// its own, which each test that built the surface would otherwise run again.
#[cfg(test)]
pub(crate) fn pinned() -> &'static (Surface, Probe) {
    static PINNED: std::sync::OnceLock<(Surface, Probe)> = std::sync::OnceLock::new();
    PINNED.get_or_init(|| build_and_probe(TEST_PIN, committed_reads()).unwrap())
}

/// The commands of the given registry, by id, each marked as the confined engine and the plugin's door
/// answer it, and keyed and marked by what `probe` read of it, which must hold every one of them.
fn commands_of(specs: &[CommandSpec], probe: &Probe) -> Result<Vec<Command>, String> {
    let confinement = crate::refused::confinement()?;
    let mut batch = crate::refused::Batch::open();
    let mut commands = specs
        .iter()
        .map(|spec| {
            let finding =
                probe.finding(spec.id).ok_or_else(|| format!("the probe read nothing of `{}`, which the surface keys by what the probe read", spec.id))?;
            command_of(spec, finding, &confinement, &mut batch)
        })
        .collect::<Result<Vec<_>, _>>()?;
    commands.sort_by(|left, right| left.id.cmp(&right.id));
    Ok(commands)
}

/// The surface of the given registry: kept apart from [`build`] so a test can hand it a registry, what the
/// probe read of it and descriptions of replies, of its own.
fn surface_of(
    pin: &str,
    engine_version: &str,
    specs: &[CommandSpec],
    catalogue: &[tools::ToolDef],
    probe: &Probe,
    reads: Vec<Entry>,
) -> Result<Surface, String> {
    let mut commands = commands_of(specs, probe)?;
    let mut prober = crate::refused::Tools::open()?;
    let mut tools = catalogue.iter().map(|tool| tool_of(tool, &mut prober)).collect::<Result<Vec<_>, _>>()?;
    tools.sort_by(|left, right| left.name.cmp(&right.name));
    crate::replies::attach(reads, &mut commands, &mut tools)?;
    let (methods, doors) = (methods_of(probe)?, doors_of()?);
    let surface = Surface {
        app: "effectcraft".to_string(),
        engine_version: engine_version.to_string(),
        pin: pin.to_string(),
        ticks_per_second: Some(effectcraft_engine::time::TICKS_PER_SECOND),
        commands,
        tools,
        methods,
        doors,
    };
    surface.ensure_unique()?;
    Ok(surface)
}

/// The pin as the surface's schema states it: eight to forty lowercase hexadecimal digits.
fn check_pin(pin: &str) -> Result<(), String> {
    if (8..=40).contains(&pin.len()) && pin.chars().all(|digit| matches!(digit, '0'..='9' | 'a'..='f')) {
        Ok(())
    } else {
        Err(format!("`{pin}` is no pin: a commit id is eight to forty lowercase hexadecimal digits"))
    }
}

fn command_of(spec: &CommandSpec, finding: &Finding, confinement: &Confinement, batch: &mut crate::refused::Batch) -> Result<Command, String> {
    Ok(Command {
        id: spec.id.to_string(),
        label: spec.label.to_string(),
        params: spec.params.to_string(),
        journal: spec.journal,
        refused_under_confinement: crate::refused::command_refused(confinement, spec.id),
        withheld_by_plugin: craftbridge_effects::withheld_outright(spec.id),
        refused_in_batch: batch.refuses(spec.id)?,
        ignores_comp: finding.verdict == Verdict::Active,
        keys: keys_of(spec, finding),
        replies: Vec::new(),
    })
}

/// A command's keys: the ones its `params` text names ([`named_keys`]), each a key its piece names no forms
/// for typed as the probe read the command reading it ([`read_as`]), then each of the two keys the engine
/// accepts on every command that the probe found the command reads, where its text does not name it:
/// `comp` where it acts in the composition `comp` names, and `merge` where its steps fold under one `merge`
/// key, in the order the engine lists the two (`ALWAYS_OK` in `crates/engine/src/cmd/schema.rs`). A command the
/// probe could not decide keeps the keys its text names. The probe's keys are optional and come last, so a
/// call made before they were listed stays one the facade takes. `comp` is a reference, which the engine's
/// composition resolver reads as an id or a name (`crates/engine/src/cmd/params.rs`, `comp_id`), as the facade
/// model's reference forms read a composition; `merge` is a string, all the engine reads it as (`merge_p` there).
pub(crate) fn keys_of(spec: &CommandSpec, finding: &Finding) -> Vec<Key> {
    let mut keys: Vec<Key> = named_keys(spec).into_iter().map(|key| read_as(key, finding)).collect();
    let found = [
        (finding.verdict == Verdict::Named, COMP, KeyType::Ref, "the composition to act in, by id or name; the active composition when it is left out"),
        (finding.fold == Fold::Folds, MERGE, KeyType::Str, "a word to fold the step under: consecutive edits made under the same word are one undo step"),
    ];
    for (reads, name, key_type, doc) in found {
        if reads && !keys.iter().any(|key| key.name == name) {
            keys.push(Key::typed(name, false, &key_type, doc));
        }
    }
    keys
}

/// `key`, one its piece names no forms for, typed as `finding` says the command reads it: a reference where
/// the probe read it as one, a list of references where it read a list, since the command then reads every
/// form of an `ItemReference` as the facade model says a layer or a composition reads it. Any other key
/// keeps the type its piece gives, which a key the piece types (`layer: id|name`, `time? (s)`) does
/// whatever the probe read.
fn read_as(key: Key, finding: &Finding) -> Key {
    let list = match finding.key(&key.name) {
        Some(Taken::Reference { list, .. }) if names_no_forms(&key.name, &key.doc) => *list,
        _ => return key,
    };
    Key::typed(&key.name, key.required, if list { &KeyType::RefList } else { &KeyType::Ref }, &key.doc)
}

/// The keys a command's `params` text names with no forms in their pieces ([`names_no_forms`]), in its
/// order: the ones the probe reads how the command takes.
pub(crate) fn unformed_keys(spec: &CommandSpec) -> Vec<String> {
    named_keys(spec).into_iter().filter(|key| names_no_forms(&key.name, &key.doc)).map(|key| key.name).collect()
}

/// The keys a command's `params` text names, in its order, which a typed method keeps for its parameters.
/// A key is required when the registry's schema says so. Every key of one piece carries the piece as its
/// description, which is all the rules read.
pub(crate) fn named_keys(spec: &CommandSpec) -> Vec<Key> {
    let schema = params_schema(spec);
    let required: Vec<&str> = schema.get("required").and_then(Value::as_array).into_iter().flatten().filter_map(Value::as_str).collect();
    let properties = schema.get("properties").and_then(Value::as_object);
    let pieces: Vec<(String, &str)> = accepted_params(spec.params)
        .unwrap_or_default()
        .into_iter()
        .map(|key| {
            let piece = properties.and_then(|properties| properties.get(&key)).and_then(|property| property.get("description")).and_then(Value::as_str);
            (key, piece.unwrap_or_default())
        })
        .collect();
    pieces.iter().map(|(key, piece)| Key::typed(key, required.contains(&key.as_str()), &type_key(key, piece), piece)).collect()
}

/// The methods of the plugin's table, `request`'s then `request_with_progress`'s, by name, each with the
/// keys its row lists: read from the table through `craftbridge_effects::methods`, never listed here. A
/// method that hands its call to an engine command takes that command's keys, which are read from the
/// engine's registry as a command's own are, with what `probe` read of that command, whatever registry the
/// surface was built over, after the keys the plugin reads before it hands the call on. A key the plugin
/// reads itself is listed once, as the plugin reads it: the probe can find a command reading `comp`, which
/// the plugin may read first, and a stricter way.
fn methods_of(probe: &Probe) -> Result<Vec<Method>, String> {
    let mut methods = craftbridge_effects::methods()
        .into_iter()
        .map(|described| {
            let keys = match described.takes {
                craftbridge_effects::Takes::Own(params) => params.iter().map(own_key).collect::<Result<Vec<_>, _>>()?,
                craftbridge_effects::Takes::Command(id, before) => {
                    let spec = effectcraft_engine::find_command(id)
                        .ok_or_else(|| format!("the method `{}` takes the keys of `{id}`, which the registry lacks", described.name))?;
                    let mut keys = before.iter().map(own_key).collect::<Result<Vec<_>, _>>()?;
                    let command_keys = match probe.finding(id) {
                        Some(finding) => keys_of(spec, finding),
                        // The probe read the registry the surface was built over, which is the pinned one
                        // but in a test of a registry of its own: a command it read nothing of is one it did
                        // not decide, which keeps the keys its text names.
                        None => named_keys(spec),
                    };
                    let own: Vec<&str> = before.iter().map(|param| param.name).collect();
                    keys.extend(command_keys.into_iter().filter(|key| !own.contains(&key.name.as_str())));
                    keys
                }
            };
            Ok(Method { name: described.name.to_string(), progress: described.progress, changes_document: described.changes_document, keys })
        })
        .collect::<Result<Vec<_>, String>>()?;
    methods.sort_by(|left, right| left.name.cmp(&right.name));
    Ok(methods)
}

/// The plugin's doors, by name, each with the keys of the list its parser refuses every other key by: read
/// from the plugin through `craftbridge_effects::doors`, never listed here.
fn doors_of() -> Result<Vec<crate::model::Door>, String> {
    let door = |door: &craftbridge_effects::Door| {
        let keys = door.keys.iter().map(own_key).collect::<Result<Vec<_>, _>>()?;
        Ok(crate::model::Door { name: door.name.to_string(), call: door.call.to_string(), changes_document: door.changes_document, keys })
    };
    let mut doors = craftbridge_effects::doors().iter().map(door).collect::<Result<Vec<_>, String>>()?;
    doors.sort_by(|left, right| left.name.cmp(&right.name));
    Ok(doors)
}

/// One key of a method's or a door's own list, typed by the name the list gives, which must be one the schema
/// allows.
fn own_key(param: &craftbridge_effects::Param) -> Result<Key, String> {
    let key_type = crate::types::KeyType::named(param.kind.name(), None)?;
    Ok(Key::typed(param.name, param.required, &key_type, param.doc))
}

fn tool_of(tool: &tools::ToolDef, prober: &mut crate::refused::Tools) -> Result<Tool, String> {
    Ok(Tool {
        name: tool.name.to_string(),
        description: tool.description.to_string(),
        bridge_only: tool.bridge_only,
        refused_under_confinement: prober.refused(tool)?,
        changes_document: craftbridge_effects::tool_changes_document(tool),
        input_schema: tool.input_schema(),
        replies: Vec::new(),
    })
}

/// How many keys the surface types each way, for the run's report.
pub(crate) fn type_counts(surface: &Surface) -> BTreeMap<String, usize> {
    let mut counts = BTreeMap::new();
    for key in surface.commands.iter().flat_map(|command| &command.keys) {
        *counts.entry(key.key_type.clone()).or_default() += 1;
    }
    counts
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::facade::ItemKind;
    use crate::model::Shape;
    use crate::probe::{Fold, KeyFinding, Verdict};
    use crate::replies::Door;
    use serde_json::json;
    use std::collections::BTreeSet;

    fn surface() -> Surface {
        pinned().0.clone()
    }

    fn probe() -> &'static Probe {
        &pinned().1
    }

    fn command<'a>(surface: &'a Surface, id: &str) -> &'a Command {
        surface.commands.iter().find(|command| command.id == id).unwrap()
    }

    fn key<'a>(surface: &'a Surface, id: &str, name: &str) -> &'a Key {
        command(surface, id).keys.iter().find(|key| key.name == name).unwrap()
    }

    #[test]
    fn every_command_of_the_registry_is_in_the_surface_once_and_in_order() {
        let surface = surface();
        assert_eq!(surface.commands.len(), command_specs().len());
        assert!(surface.commands.len() > 700, "{} commands", surface.commands.len());
        assert!(surface.commands.windows(2).all(|pair| pair.first().map(|c| &c.id) < pair.get(1).map(|c| &c.id)), "sorted by id, no id twice");
    }

    #[test]
    fn every_tool_of_the_catalogue_is_in_the_surface() {
        let surface = surface();
        assert_eq!(surface.tools.len(), tools::catalogue().len());
        assert!(surface.tools.windows(2).all(|pair| pair.first().map(|t| &t.name) < pair.get(1).map(|t| &t.name)), "sorted by name");
        for tool in &surface.tools {
            assert!(tool.input_schema.is_object(), "{}", tool.name);
        }
    }

    /// Every mark on the surface is the pinned engine's own answer to the same question, asked afresh
    /// here: a mark written from any list of names held here instead of read from the refusals would
    /// part from the engine's answers the moment EffectCraft moved one of its lists. A command is asked
    /// of the confinement's own check, and its step of the batch itself, not through the functions the
    /// surface asks them with, which a list could stand in for; a tool's mark is shown to be the backend's
    /// answer in [`crate::refused`].
    #[test]
    fn every_mark_is_the_engines_own_answer() {
        let surface = surface();
        let confinement = crate::refused::confinement().unwrap();
        for command in &surface.commands {
            let answer = confinement.check_command(&command.id, &json!({})).err().map(|error| error.to_string());
            assert_eq!(command.refused_under_confinement, answer == Some(crate::refused::refusal(&command.id)), "`{}`", command.id);
        }
        let mut session = effectcraft_engine::Session::default();
        for command in &surface.commands {
            let answer =
                session.execute_checked("engine.batch", json!({"steps": [{"command": command.id, "params": "$1"}]})).err().map(|error| error.to_string());
            assert_eq!(command.refused_in_batch, answer == Some(crate::refused::batch_refusal(&command.id)), "`{}`", command.id);
        }
        assert!(command(&surface, "engine.batch").refused_in_batch, "the batch's refusal of a batch as its step is unmarked");
        assert!(!command(&surface, "layer.newText").refused_in_batch, "a step the batch takes is marked refused");
        let mut prober = crate::refused::Tools::open().unwrap();
        for tool in &surface.tools {
            let asked = tools::find(&tool.name).is_some_and(|def| prober.refused(def).unwrap());
            assert_eq!(tool.refused_under_confinement, asked, "`{}`", tool.name);
        }
    }

    /// The plugin's mark is its door's own answer for each command, and the door withholds some command
    /// of the pin outright, so a mark that read nothing fails here; which commands those are is the
    /// door's to pin (`craftbridge_effects`' own tests), never a list kept here.
    #[test]
    fn the_plugin_marks_what_its_door_refuses_whatever_it_is_given() {
        let surface = surface();
        for command in &surface.commands {
            assert_eq!(command.withheld_by_plugin, craftbridge_effects::withheld_outright(&command.id), "`{}`", command.id);
        }
        assert!(surface.commands.iter().any(|command| command.withheld_by_plugin), "the door withholds no command of the pin");
        assert!(!command(&surface, "file.exportTimeline").withheld_by_plugin, "a call that renders nothing passes the door");
    }

    /// At this pin the one tool a headless app could call that the confinement refuses is `script_ui`:
    /// every other refused tool is `bridgeOnly` besides, and a headless engine never lets an app near
    /// one in the first place.
    #[test]
    fn the_surface_marks_script_ui_and_no_other_tool() {
        let surface = surface();
        let marked: Vec<&str> = surface.tools.iter().filter(|tool| tool.refused_under_confinement).map(|tool| tool.name.as_str()).collect();
        assert_eq!(marked, ["script_ui"]);
    }

    /// The commands refused outright while confined are all marked — script runners and code runners
    /// both — and no other command is, not one whose confined check answers an error of its own.
    #[test]
    fn the_surface_marks_the_commands_refused_under_confinement() {
        let surface = surface();
        for refused in ["script.run", "file.installScript", "window.scriptPanel", "library.install", "file.executeFile", "effect.helpers.load"] {
            assert!(command(&surface, refused).refused_under_confinement, "{refused} is refused by the confined engine");
        }
        for callable in ["edit.undo", "comp.new", "help.exportRepro", "file.open"] {
            assert!(!command(&surface, callable).refused_under_confinement, "{callable} is callable under confinement");
        }
    }

    /// The surface's methods are the rows of the plugin's two tables, `request`'s then
    /// `request_with_progress`'s, none left out and none added, each with the keys its row lists: a row
    /// that hands its call to a command lists its own keys, then the command's keys as the surface keys
    /// the command, a key the row reads itself standing once, as the row reads it.
    #[test]
    fn the_surface_lists_the_methods_of_both_tables_with_the_keys_their_rows_list() {
        let surface = surface();
        let mut rows = craftbridge_effects::methods();
        rows.sort_by_key(|row| row.name);
        assert_eq!(surface.methods.len(), rows.len());
        for (method, row) in surface.methods.iter().zip(&rows) {
            assert_eq!((method.name.as_str(), method.progress, method.changes_document), (row.name, row.progress, row.changes_document));
            let listed: Vec<(&str, bool, &str)> = match row.takes {
                craftbridge_effects::Takes::Own(params) => params.iter().map(|param| (param.name, param.required, param.kind.name())).collect(),
                craftbridge_effects::Takes::Command(id, before) => {
                    let spec = effectcraft_engine::find_command(id).unwrap();
                    let own: Vec<&str> = before.iter().map(|param| param.name).collect();
                    let mut listed: Vec<(&str, bool, &str)> = before.iter().map(|param| (param.name, param.required, param.kind.name())).collect();
                    listed.extend(
                        keys_of(spec, probe().finding(id).unwrap())
                            .into_iter()
                            .filter(|key| !own.contains(&key.name.as_str()))
                            .map(|key| (leak(&key.name), key.required, leak(&key.key_type))),
                    );
                    listed
                }
            };
            let written: Vec<(&str, bool, &str)> = method.keys.iter().map(|key| (key.name.as_str(), key.required, key.key_type.as_str())).collect();
            assert_eq!(written, listed, "`{}`", method.name);
        }
        let progress: Vec<&str> = surface.methods.iter().filter(|method| method.progress).map(|method| method.name.as_str()).collect();
        assert_eq!(progress, ["contentFill.generate", "export", "template.render"]);
    }

    /// The surface's doors are the plugin's, each with the keys of the very list its parser refuses every other
    /// key by, as the plugin types and words them, in the surface built here and in the generated file alike:
    /// a key added to such a list is in the next file with nothing else to edit. None is among the methods,
    /// where a generator that writes a `request` for each would find it.
    #[test]
    fn the_surface_and_its_generated_file_list_each_door_with_the_keys_of_the_plugins_own_list() {
        let mut rows = craftbridge_effects::doors().to_vec();
        rows.sort_by_key(|row| row.name);
        for surface in [surface(), committed_surface()] {
            let names = |doors: Vec<&str>| assert_eq!(doors, rows.iter().map(|row| row.name).collect::<Vec<_>>());
            names(surface.doors.iter().map(|door| door.name.as_str()).collect());
            for (door, row) in surface.doors.iter().zip(&rows) {
                assert_eq!((door.call.as_str(), door.changes_document), (row.call, row.changes_document), "`{}`", door.name);
                let written: Vec<_> = door.keys.iter().map(|key| (key.name.as_str(), key.required, key.key_type.as_str(), key.doc.as_str())).collect();
                let listed: Vec<_> = row.keys.iter().map(|param| (param.name, param.required, param.kind.name(), param.doc)).collect();
                assert_eq!(written, listed, "`{}`", door.name);
                assert!(surface.methods.iter().all(|method| method.name != door.name), "`{}` is no method", door.name);
            }
        }
    }

    /// A name for the comparison above, which holds names of two kinds of owner side by side.
    fn leak(text: &str) -> &'static str {
        Box::leak(text.to_string().into_boxed_str())
    }

    /// A method that hands its call to an engine command takes the command's keys as the surface keys the
    /// command, with what the probe read of it, after the keys the plugin reads itself, each once; where the
    /// probe read nothing of the command, as in a test of a registry of its own, the keys its text names.
    #[test]
    fn a_method_that_hands_its_call_on_takes_its_commands_keys_with_what_the_probe_read() {
        let (method, id) = craftbridge_effects::methods()
            .into_iter()
            .find_map(|row| match row.takes {
                craftbridge_effects::Takes::Command(id, _) => Some((row.name, id)),
                craftbridge_effects::Takes::Own(_) => None,
            })
            .unwrap();
        let keys = |probe: &Probe| {
            let surface = surface_of(TEST_PIN, "1.2.3", &[], &[], probe, Vec::new()).unwrap();
            let method = surface.methods.into_iter().find(|each| each.name == method).unwrap();
            method.keys.into_iter().map(|key| (key.name, key.key_type)).collect::<Vec<_>>()
        };
        let mut read = Probe::undecided([id]);
        for finding in &mut read.findings {
            (finding.verdict, finding.fold) = (Verdict::Named, Fold::Folds);
        }
        let (text, probed) = (keys(&Probe::undecided([])), keys(&read));
        assert!(text.iter().any(|(name, _)| name == COMP), "the plugin reads `comp` itself: {text:?}");
        assert_eq!(probed.split_last(), Some((&(MERGE.to_string(), "string".to_string()), text.as_slice())), "`merge` joins, and `comp` stays once");
    }

    /// The marks of the methods and the tools that say a call leaves the document alone: the ones the
    /// issue's acceptance names, and no tool the engine does not call read-only.
    #[test]
    fn the_reads_are_marked_and_every_other_tool_can_change_the_document() {
        let surface = surface();
        let reads: Vec<&str> = surface.methods.iter().filter(|method| !method.changes_document).map(|method| method.name.as_str()).collect();
        assert_eq!(reads, ["commands", "get", "info", "previewRequest", "props", "timings"]);
        for name in ["get_state", "get_project", "get_comp", "get_layer", "get_property"] {
            assert!(!surface.tools.iter().find(|tool| tool.name == name).unwrap().changes_document, "`{name}` only reads");
        }
        for tool in &surface.tools {
            let engine_says_read_only = tools::find(&tool.name).unwrap().descriptor().pointer("/annotations/readOnlyHint") == Some(&json!(true));
            assert_eq!(!tool.changes_document, engine_says_read_only, "`{}`", tool.name);
        }
        for name in ["command_run", "execute_command", "batch", "command_batch", "history", "run_script", "save_project"] {
            assert!(surface.tools.iter().find(|tool| tool.name == name).unwrap().changes_document, "`{name}` can change the document");
        }
    }

    /// Every enum the surface publishes carries every word the engine's own text for the key lists, and no
    /// other, and every spelling that text gives beside a word as its alias: the words are read again here
    /// from the text, apart from the type rules that read them for the surface, so a word a rule dropped,
    /// or made up, fails by command and key. What the engine takes beyond what its text says is the engine's
    /// own to state, which a model that offers these words and passes any other spelling on as written
    /// leaves to it.
    #[test]
    fn every_enum_of_the_surface_lists_the_words_and_aliases_of_the_engines_own_text() {
        let surface = surface();
        let (mut enums, mut aliased) = (0, Vec::new());
        for command in &surface.commands {
            for key in command.keys.iter().filter(|key| key.key_type == "enum") {
                let (_, listed) = key.doc.split_once(':').unwrap_or_else(|| panic!("`{}` `{}`: no words in `{}`", command.id, key.name, key.doc));
                let listed: Vec<&str> = listed.split('|').map(|item| item.split(" (").next().map_or("", str::trim)).collect();
                let words: Vec<&str> = key.values.iter().flatten().map(String::as_str).collect();
                assert_eq!(words, listed, "`{}` `{}`", command.id, key.name);
                let stated = key.doc.matches("alias ").count();
                assert_eq!(key.aliases.len(), stated, "`{}` `{}` states {stated} aliases and the surface holds {:?}", command.id, key.name, key.aliases);
                if stated > 0 {
                    aliased.push(format!("{} {}", command.id, key.name));
                }
                enums += 1;
            }
        }
        assert!(enums > 150, "the surface types {enums} enum keys");
        assert_eq!(aliased, ["camera.dolly mode", "camera.orbit mode", "camera.pan mode"], "the enums whose text states an alias");
        let dolly = key(&surface, "camera.dolly", "mode");
        assert_eq!(dolly.aliases.iter().map(|alias| (alias.name.as_str(), alias.of.as_str())).collect::<Vec<_>>(), [("toCameraTarget", "toCameraPoi")]);
    }

    /// Every command of the pinned registry gets exactly one verdict, in the registry's order by id, and
    /// the probe reads some command of the pin each way, so a probe that read nothing fails here.
    #[test]
    fn the_probe_gives_every_command_of_the_registry_one_verdict() {
        let ids: Vec<&str> = probe().findings.iter().map(|finding| finding.id.as_str()).collect();
        let surface = surface();
        assert_eq!(ids, surface.commands.iter().map(|command| command.id.as_str()).collect::<Vec<_>>());
        let read = |verdict: &dyn Fn(&Verdict) -> bool| probe().findings.iter().filter(|finding| verdict(&finding.verdict)).count();
        assert!(read(&|verdict| *verdict == Verdict::Named) > 0, "no command reads as acting in the named composition");
        assert!(read(&|verdict| *verdict == Verdict::Active) > 0, "no command reads as acting in the active composition");
        assert!(read(&|verdict| *verdict == Verdict::Neither) > 0, "no command reads as acting in neither");
        assert!(probe().findings.iter().any(|finding| finding.fold == Fold::Folds), "no command reads as folding under `merge`");
        for finding in &probe().findings {
            if let Verdict::Undecided(why) = &finding.verdict {
                assert!(!why.is_empty(), "`{}` is undecided with no reason", finding.id);
            }
        }
    }

    /// A command the confined engine refuses outright is never sent, and is undecided for that reason.
    #[test]
    fn every_command_refused_under_confinement_is_undecided_and_unsent() {
        let surface = surface();
        for (command, finding) in surface.commands.iter().zip(&probe().findings) {
            let refused = matches!(&finding.verdict, Verdict::Undecided(why) if why == crate::probe::REFUSED);
            assert_eq!(command.refused_under_confinement, refused, "`{}`", command.id);
        }
    }

    /// Each command whose params text names `merge` is in the report's list of what folds under one
    /// `merge` key or among its undecided commands: the probe never reports that one does not fold.
    #[test]
    fn every_command_that_names_merge_folds_or_is_undecided_in_the_report() {
        let report = probe().report();
        let folds = report.lines().find_map(|line| line.strip_prefix("folds its steps under one `merge` key: ")).unwrap();
        let undecided: Vec<&str> = report.lines().filter_map(|line| line.strip_prefix("  ")?.split(':').next()).collect();
        let named = surface().commands.into_iter().filter(|command| command.keys.iter().any(|key| key.name == "merge")).collect::<Vec<_>>();
        assert!(!named.is_empty(), "no command of the pin names `merge`");
        for command in named {
            assert!(folds.split(", ").any(|id| id == command.id) || undecided.contains(&command.id.as_str()), "`{}`", command.id);
        }
    }

    #[test]
    fn the_header_names_the_app_the_engine_and_the_pin() {
        let surface = surface();
        assert_eq!((surface.app.as_str(), surface.pin.as_str()), ("effectcraft", TEST_PIN));
        assert_eq!(surface.engine_version, effectcraft_engine::project::APP_VERSION);
    }

    /// The tick is EffectCraft's own constant, in the surface built here and in the generated file.
    #[test]
    fn the_tick_is_the_engines_own_constant() {
        let tick = Some(effectcraft_engine::time::TICKS_PER_SECOND);
        assert_eq!((surface().ticks_per_second, committed_surface().ticks_per_second), (tick, tick));
    }

    /// The generated surface file holds a description of each of the eight reads an app makes of the
    /// document, each on the tool or the command it is made through, under the arguments that pick its form,
    /// and each as the descriptions file gives it — one per described read and no other; `get_project`'s
    /// item `type` with its words, and the property tree's `children` as the recursive node, among them.
    /// Both files read through the one shared model ([`craftbridge_read_replies`]), so what the runner wrote
    /// and what the surface carries are the same description, not a copy of it.
    #[test]
    fn the_generated_surface_holds_a_description_for_each_described_read() {
        let described = committed_reads();
        assert_eq!(described.len(), 8, "the reads an app makes of the document");
        let surface = committed_surface();
        let form = |arguments: &serde_json::Map<String, Value>| Value::Object(arguments.clone()).to_string();
        for read in &described {
            let replies = match read.kind {
                Door::Tool => surface.tools.iter().find(|tool| tool.name == read.name).map(|tool| &tool.replies),
                Door::Command => surface.commands.iter().find(|command| command.id == read.name).map(|command| &command.replies),
            }
            .unwrap_or_else(|| panic!("the surface holds no {} `{}`", read.kind.word(), read.name));
            let same: Vec<&crate::model::Reply> = replies.iter().filter(|reply| reply.form() == form(&read.arguments)).collect();
            let [only] = same.as_slice() else {
                panic!("the {} `{}` holds no one description at {}", read.kind.word(), read.name, form(&read.arguments));
            };
            assert_eq!(&only.shape, &read.shape, "the {} `{}` at {} is held as the file gives it", read.kind.word(), read.name, form(&read.arguments));
        }
        let total =
            surface.tools.iter().map(|tool| tool.replies.len()).sum::<usize>() + surface.commands.iter().map(|command| command.replies.len()).sum::<usize>();
        assert_eq!(total, described.len(), "the surface holds the descriptions, and no other");
        let shape_of = |name: &str, at: &str| -> Shape {
            described
                .iter()
                .find(|read| read.name == name && form(&read.arguments) == at)
                .unwrap_or_else(|| panic!("the file describes no `{name}` at {at}"))
                .shape
                .clone()
        };
        let words = shape_of("get_project", "{}")
            .fields
            .get("items")
            .and_then(|items| items.items.as_ref())
            .and_then(|item| item.fields.get("type"))
            .map(|kind| kind.words.clone())
            .unwrap_or_default();
        assert!(words.iter().any(|word| word == "Composition"), "the project's item type: {words:?}");
        let children = shape_of("get_layer", "{}")
            .fields
            .get("properties")
            .and_then(|properties| properties.fields.get("children"))
            .and_then(|children| children.items.clone());
        assert_eq!(children, Some(Box::new(Shape { recursive: true, ..Shape::default() })), "the property tree's children are recursive nodes");
        let layer = surface.tools.iter().find(|tool| tool.name == "get_layer").unwrap();
        assert_eq!(layer.replies.iter().map(crate::model::Reply::form).collect::<Vec<_>>(), ["{}", "{\"flat\":true}"], "in the order the runner wrote them");
    }

    /// The largest enum read from the registry before the surface is built is the most words a key of the
    /// surface offers: nothing the surface adds to the keys a command's text names is an enum.
    #[test]
    fn the_largest_enum_of_the_registry_is_the_most_words_a_key_of_the_surface_offers() {
        let most = surface().commands.iter().flat_map(|command| &command.keys).filter_map(|key| key.values.as_ref().map(Vec::len)).max();
        assert_eq!(Some(largest_enum()), most);
        assert!(largest_enum() > 2, "no enum of the registry offers more than two words");
    }

    /// A read the descriptions give of an entry the registry lacks builds no surface, and says which.
    #[test]
    fn a_description_of_a_read_the_registry_lacks_builds_no_surface() {
        let error = surface_of(TEST_PIN, "1.2.3", &[], &[], &Probe::undecided([]), committed_reads()).unwrap_err();
        assert_eq!(error, "the replies of the tool `get_state` are described, and the engine has no such tool");
    }

    #[test]
    fn the_written_text_carries_every_field_the_schema_requires() {
        let text = surface().render().unwrap();
        let written: Value = serde_json::from_str(&text).unwrap();
        let command = written
            .get("commands")
            .and_then(Value::as_array)
            .and_then(|commands| commands.iter().find(|c| c.get("id") == Some(&json!("layer.newText"))))
            .unwrap();
        for field in ["id", "label", "params", "keys", "journal", "refusedUnderConfinement", "withheldByPlugin", "refusedInBatch", "ignoresComp"] {
            assert!(command.get(field).is_some(), "layer.newText lacks {field}");
        }
        for key in command.get("keys").and_then(Value::as_array).unwrap() {
            for field in ["name", "required", "type", "doc"] {
                assert!(key.get(field).is_some(), "{key} lacks {field}");
            }
        }
        for tool in written.get("tools").and_then(Value::as_array).unwrap() {
            for field in ["name", "description", "bridgeOnly", "refusedUnderConfinement", "changesDocument", "inputSchema"] {
                assert!(tool.get(field).is_some(), "{tool} lacks {field}");
            }
        }
        // The schema leaves nothing of a method or a door optional, so it describes exactly what each one writes.
        let schema = crate::types::plan_schema("api-surface.schema.json");
        for section in ["methods", "doors"] {
            let entry = &schema["properties"][section]["items"];
            let described: Vec<&String> = entry["properties"].as_object().unwrap().keys().collect();
            let mut required: Vec<&str> = entry["required"].as_array().unwrap().iter().filter_map(Value::as_str).collect();
            required.sort_unstable();
            assert_eq!(described, required, "`{section}`");
            for each in written[section].as_array().unwrap() {
                assert_eq!(each.as_object().unwrap().keys().collect::<Vec<_>>(), described, "`{section}`: {each}");
            }
        }
        assert!(written.get("ticksPerSecond").is_some_and(Value::is_i64), "the surface gives the tick as a whole number");
        let jobs = written.get("commands").and_then(Value::as_array).and_then(|commands| commands.iter().find(|c| c.get("id") == Some(&json!("jobs.list"))));
        for reply in jobs.and_then(|jobs| jobs.get("replies")).and_then(Value::as_array).unwrap() {
            assert!(reply.get("arguments").is_some_and(Value::is_object) && reply.get("shape").is_some_and(Value::is_object), "{reply}");
        }
        assert_eq!(Surface::parse(&text).unwrap(), surface());
    }

    #[test]
    fn keys_are_typed_by_the_rules_and_required_as_the_registry_says() {
        let surface = surface();
        let average = key(&surface, "effect.pickColor", "average");
        assert_eq!((average.key_type.as_str(), average.required), ("bool", false));
        let effect = key(&surface, "effect.remove", "effect");
        assert_eq!((effect.key_type.as_str(), effect.required), ("ref", true));
        let tool = key(&surface, "liquify.stroke", "tool");
        assert_eq!(tool.key_type, "enum");
        assert!(tool.values.as_ref().is_some_and(|values| values.iter().any(|value| value == "twirlClockwise")));
        let mode = key(&surface, "layer.mask.motionBlur", "mode");
        assert_eq!(mode.values, Some(vec!["sameAsLayer".to_string(), "on".to_string(), "off".to_string()]));
        let layers = key(&surface, "layer.select", "layers");
        assert_eq!((layers.key_type.as_str(), layers.required), ("refList", true), "a list of references");
        assert_eq!(key(&surface, "layer.setMask", "mask").key_type, "ref", "a reference whose forms include `@uid`");
    }

    #[test]
    fn keys_keep_the_order_of_the_params_text() {
        let surface = surface();
        let names: Vec<&str> = command(&surface, "layer.mask.motionBlur").keys.iter().map(|key| key.name.as_str()).collect();
        assert_eq!(names, ["layer", "mask", "mode"]);
    }

    #[test]
    fn keys_that_share_a_piece_stay_json() {
        let surface = surface();
        for (command_id, name) in [("view.exposure", "stops"), ("view.exposure", "delta"), ("effect.copy", "effect"), ("effect.copy", "effects")] {
            assert_eq!(key(&surface, command_id, name).key_type, "json", "{command_id} {name}");
        }
    }

    #[test]
    fn prose_that_names_a_kind_of_value_or_offers_another_leaves_the_key_json() {
        let surface = surface();
        for (command_id, name) in [
            ("renderQueue.add", "output"),
            ("renderQueue.add", "resolution"),
            ("mask.interpolate", "keyframeRate"),
            ("file.interpretFootage", "startTimecode"),
            ("layer.style.add", "style"),
        ] {
            assert_eq!(key(&surface, command_id, name).key_type, "json", "{command_id} {name}");
        }
        assert_eq!(key(&surface, "layer.newSolid", "color").key_type, "color", "a colour written hex first");
        assert_eq!(key(&surface, "renderQueue.move", "to").key_type, "number", "`n` is a number");
    }

    #[test]
    fn a_command_with_no_key_list_has_no_keys() {
        let surface = surface();
        assert!(command(&surface, "time.forward10").keys.is_empty());
    }

    #[test]
    fn the_surface_is_the_same_every_time_it_is_built() {
        assert_eq!(build(TEST_PIN, probe(), committed_reads()).unwrap().render().unwrap(), surface().render().unwrap());
    }

    #[test]
    fn a_pin_is_eight_to_forty_lowercase_hex_digits() {
        for good in ["10376058", "103760584a60074c9aaeef686d2d05d89f08155e"] {
            assert!(check_pin(good).is_ok(), "{good}");
        }
        for bad in ["", "1037605", "1037605G", "10376058A", "main", &"a".repeat(41)] {
            assert!(check_pin(bad).is_err(), "{bad:?}");
        }
        assert!(build("main", probe(), committed_reads()).is_err());
    }

    fn query(id: &'static str, params: &'static str) -> CommandSpec {
        CommandSpec {
            id,
            label: "A label",
            menu: &[],
            shortcut: None,
            alt_shortcuts: &[],
            params,
            enabled: effectcraft_engine::commands::always,
            run: |_, _| Ok(json!(null)),
            journal: false,
        }
    }

    /// A surface of a registry of the test's own, of which the probe decided nothing.
    fn undecided_surface(specs: &[CommandSpec]) -> Result<Surface, String> {
        surface_of(TEST_PIN, "1.2.3", specs, &[], &Probe::undecided(specs.iter().map(|spec| spec.id)), Vec::new())
    }

    #[test]
    fn a_registry_of_its_own_gives_exactly_the_keys_its_params_texts_list() {
        let specs = [query("b.second", "{layer?: id|name, mode: on|off, time? (s) | frame?}"), query("a.first", "{}"), query("c.third", "free text")];
        let surface = undecided_surface(&specs).unwrap();
        let ids: Vec<&str> = surface.commands.iter().map(|command| command.id.as_str()).collect();
        assert_eq!(ids, ["a.first", "b.second", "c.third"]);
        let keys: Vec<(&str, bool, &str)> =
            command(&surface, "b.second").keys.iter().map(|key| (key.name.as_str(), key.required, key.key_type.as_str())).collect();
        assert_eq!(keys, [("layer", false, "ref"), ("mode", true, "enum"), ("time", false, "json"), ("frame", false, "json")]);
        assert!(command(&surface, "c.third").keys.is_empty());
        assert!(!command(&surface, "a.first").journal);
        assert_eq!(surface.engine_version, "1.2.3");
        assert!(surface.tools.is_empty());
    }

    #[test]
    fn two_commands_of_one_id_are_refused() {
        let error = undecided_surface(&[query("a.first", "{}"), query("a.first", "{x}")]).unwrap_err();
        assert!(error.contains("`a.first`"), "{error}");
    }

    /// What the probe read becomes keys and a mark, on a registry of the test's own: `comp`, a reference,
    /// joins the keys of a command that acts in the composition `comp` names, and `merge`, a string, those
    /// of one whose steps fold, after the keys its text names and only where the text does not name it; a
    /// command that acts in the active composition is marked; one that acts in neither, or that the probe
    /// could not decide, keeps its text's keys and no mark.
    #[test]
    fn what_the_probe_read_adds_comp_merge_and_the_mark_where_the_params_text_does_not_name_them() {
        let specs = [
            query("a.named", "{layer?: id|name}"),
            query("b.named", "{comp?, merge?}"),
            query("c.active", "{}"),
            query("d.neither", "{}"),
            query("e.undecided", "{}"),
        ];
        let mut probe = Probe::undecided(specs.iter().map(|spec| spec.id));
        for (finding, (verdict, fold)) in probe.findings.iter_mut().zip([
            (Verdict::Named, Fold::Folds),
            (Verdict::Named, Fold::Folds),
            (Verdict::Active, Fold::Undecided("a reason".to_string())),
            (Verdict::Neither, Fold::Undecided("a reason".to_string())),
        ]) {
            (finding.verdict, finding.fold) = (verdict, fold);
        }
        let surface = surface_of(TEST_PIN, "1.2.3", &specs, &[], &probe, Vec::new()).unwrap();
        let keys = |id: &str| command(&surface, id).keys.iter().map(|key| (key.name.as_str(), key.key_type.as_str(), key.required)).collect::<Vec<_>>();
        assert_eq!(keys("a.named"), [("layer", "ref", false), ("comp", "ref", false), ("merge", "string", false)]);
        assert_eq!(keys("b.named"), [("comp", "json", false), ("merge", "json", false)], "a key its text names is listed once, as its piece types it");
        for id in ["c.active", "d.neither", "e.undecided"] {
            assert!(keys(id).is_empty(), "{id}");
        }
        let marked: Vec<&str> = surface.commands.iter().filter(|command| command.ignores_comp).map(|command| command.id.as_str()).collect();
        assert_eq!(marked, ["c.active"]);
    }

    /// How the probe read a key becomes its type, on a registry of the test's own: a key its piece names no
    /// forms for, read as a reference, is typed `ref`, and read as a list of them `refList`; one read
    /// otherwise keeps `json`; and a key whose piece types it keeps that type whatever the probe read. The
    /// keys the probe is asked of are exactly those whose piece names no forms.
    #[test]
    fn a_key_read_as_a_reference_is_typed_so_where_its_piece_names_no_forms() {
        let spec = query("a.keys", "{layer?, layers?, comp? (a note), time?, item?: id|name, at? (s)}");
        assert_eq!(unformed_keys(&spec), ["layer", "layers", "comp", "time"]);
        let mut probe = Probe::undecided([spec.id]);
        let reference = |list: bool| Taken::Reference { item: ItemKind::Layer, list };
        let read = [
            ("layer", reference(false)),
            ("layers", reference(true)),
            ("comp", Taken::Reference { item: ItemKind::Composition, list: false }),
            ("time", Taken::Otherwise("a reason".to_string())),
            ("item", reference(true)),
            ("at", reference(false)),
        ];
        for finding in &mut probe.findings {
            finding.keys = read.iter().map(|(name, taken)| KeyFinding { name: name.to_string(), taken: taken.clone() }).collect();
        }
        let surface = surface_of(TEST_PIN, "1.2.3", &[spec], &[], &probe, Vec::new()).unwrap();
        let keys: Vec<(&str, &str)> = command(&surface, "a.keys").keys.iter().map(|key| (key.name.as_str(), key.key_type.as_str())).collect();
        assert_eq!(keys, [("layer", "ref"), ("layers", "refList"), ("comp", "ref"), ("time", "json"), ("item", "ref"), ("at", "number")]);
    }

    /// The surface diff names every signature the probe's reading of the keys changes: the pin's surface
    /// against the one built with no key read, each verdict held, differs in exactly the keys the probe read
    /// as references, each a change of its type from `json`, breaking where an app can call the command, and
    /// in the same keys of each method that hands its call to such a command, and in nothing else.
    #[test]
    fn the_surface_diff_names_every_key_the_probe_reads_as_a_reference() {
        let (surface, probe) = pinned();
        let unread = build(TEST_PIN, &probe.keeping(|read, _| Finding { keys: Vec::new(), ..read }), committed_reads()).unwrap();
        let line = |subject: &str, from: &str, to: &str, breaking: bool| format!("Key Changed {subject} type {from} -> {to} {breaking}");
        let named: BTreeSet<String> = crate::diff::compare(&unread, surface)
            .into_iter()
            .map(|change| format!("{:?} {:?} {} {} {}", change.kind, change.verb, change.subject, change.detail, change.breaking))
            .collect();
        let mut read = BTreeSet::new();
        for (command, finding) in surface.commands.iter().zip(&probe.findings) {
            for key in &finding.keys {
                if let Taken::Reference { list, .. } = key.taken {
                    read.insert(line(&format!("{}:{}", finding.id, key.name), "json", if list { "refList" } else { "ref" }, command.callable()));
                }
            }
        }
        let commands = read.len();
        for (method, was) in surface.methods.iter().zip(&unread.methods) {
            for (key, before) in method.keys.iter().zip(&was.keys).filter(|(key, before)| key.key_type != before.key_type) {
                read.insert(line(&format!("{}:{}", method.name, key.name), &before.key_type, &key.key_type, true));
            }
        }
        assert!(commands >= 4, "the probe reads {commands} keys as references at the pin");
        assert_eq!(named, read);
    }

    #[test]
    fn a_command_the_probe_read_nothing_of_is_refused() {
        let error = surface_of(TEST_PIN, "1.2.3", &[query("a.first", "{}")], &[], &Probe::undecided([]), Vec::new()).unwrap_err();
        assert_eq!(error, "the probe read nothing of `a.first`, which the surface keys by what the probe read");
    }

    #[test]
    fn every_type_the_rules_give_is_one_the_schema_allows() {
        let allowed: Vec<&str> = crate::types::KeyType::EVERY.iter().map(crate::types::KeyType::name).collect();
        let counts = type_counts(&surface());
        assert!(counts.keys().all(|name| allowed.contains(&name.as_str())), "{counts:?}");
        for used in ["bool", "number", "enum", "vec2", "color", "ref", "refList", "json"] {
            assert!(counts.get(used).is_some_and(|count| *count > 0), "no key is typed {used}: {counts:?}");
        }
    }
}
