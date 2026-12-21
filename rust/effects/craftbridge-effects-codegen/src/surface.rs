//! The API surface: every command and tool of the pinned engine, with each command's keys typed by
//! [`crate::types`], each entry marked refused if the confined engine refuses it ([`crate::refused`]),
//! each command marked withheld if the plugin's own door refuses it whatever it is given, and each
//! command marked if the engine's batch refuses a step of it, as the JSON `generated/api-surface.json`
//! holds.
//!
//! Everything is read from EffectCraft's own registry through its public functions, never from its
//! sources: `command_specs` for the commands, `params_schema` for the keys a command takes and which of
//! them are required, and the automation crate's tool catalogue. The refusal marks are read the same
//! way — through the refusal itself, which EffectCraft answers publicly for a command or a tool it
//! withholds while confined, or for a step its batch refuses — never from a list of refused names, which
//! EffectCraft keeps private; and
//! the plugin's mark is its door's own answer (`craftbridge_effects::withheld_outright`), never a list
//! kept here. The door withholds no tool by name: it reads the commands a tool call runs. The output is
//! a pure function of the pinned engine, the plugin and the pin, so a regeneration is byte for byte the
//! file that was committed.
//!
//! The same registry is probed before the surface is built ([`build_and_probe`], [`crate::probe`]): in a
//! child process of the codegen's own, each command is run on a confined headless session of two
//! compositions to read whether it acts in the composition `comp` names, in the active one or in
//! neither, and whether its steps fold under one `merge` key. The surface takes the verdicts: `comp` and
//! `merge` each join the keys of the commands that read it where their `params` text does not name it
//! ([`keys_of`]), and `ignoresComp` marks each command that acts in the active composition whatever
//! `comp` names. The codegen reports the verdicts with the surface.

use crate::model::{Command, Key, Surface, Tool};
use crate::probe::{COMP, Finding, Fold, MERGE, Probe, Verdict};
use crate::types::{KeyType, type_key};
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

/// The version of the pinned engine, as EffectCraft's own crates were built with it: the one reading of
/// it, which the surface's `engineVersion` and the plugin's version constant share, so the two cannot
/// name different versions.
pub(crate) const ENGINE_VERSION: &str = effectcraft_engine::project::APP_VERSION;

/// The surface of the pinned engine, `pin` being the commit the workspace's pin names, with what `probe`
/// read of the same registry: the one reading of the registry that the surface file, and the facades,
/// the facade model and the reference made from that file, all share. A registry that named one command
/// twice is refused here ([`Surface::ensure_unique`]).
pub(crate) fn build(pin: &str, probe: &Probe) -> Result<Surface, String> {
    check_pin(pin)?;
    surface_of(pin, ENGINE_VERSION, command_specs(), tools::catalogue(), probe)
}

/// What the probe reads of the pinned registry ([`crate::probe`]), in a child process of its own, and
/// [`build`] with it.
pub(crate) fn build_and_probe(pin: &str) -> Result<(Surface, Probe), String> {
    let probe = crate::probe::contained(&mut crate::probe::child()?, &std::env::temp_dir())?;
    Ok((build(pin, &probe)?, probe))
}

/// The surface of the pinned engine at [`TEST_PIN`] and what the probe read of it, built once for every
/// test of the crate: the probe runs the whole registry in a child of its own, which each test that built
/// the surface would otherwise run again.
#[cfg(test)]
pub(crate) fn pinned() -> &'static (Surface, Probe) {
    static PINNED: std::sync::OnceLock<(Surface, Probe)> = std::sync::OnceLock::new();
    PINNED.get_or_init(|| build_and_probe(TEST_PIN).unwrap())
}

/// The commands of the given registry, by id, each marked as the confined engine and the plugin's door
/// answer it, and keyed and marked by what `probe` read of it, which must hold every one of them.
fn commands_of(specs: &[CommandSpec], probe: &Probe) -> Result<Vec<Command>, String> {
    let confinement = crate::refused::confinement()?;
    let mut batch = crate::refused::Batch::open();
    let findings: BTreeMap<&str, &Finding> = probe.findings.iter().map(|finding| (finding.id.as_str(), finding)).collect();
    let mut commands = specs
        .iter()
        .map(|spec| {
            let finding =
                findings.get(spec.id).ok_or_else(|| format!("the probe read nothing of `{}`, which the surface keys by what the probe read", spec.id))?;
            command_of(spec, finding, &confinement, &mut batch)
        })
        .collect::<Result<Vec<_>, _>>()?;
    commands.sort_by(|left, right| left.id.cmp(&right.id));
    Ok(commands)
}

/// The surface of the given registry: kept apart from [`build`] so a test can hand it a registry, and what
/// the probe read of it, of its own.
fn surface_of(pin: &str, engine_version: &str, specs: &[CommandSpec], catalogue: &[tools::ToolDef], probe: &Probe) -> Result<Surface, String> {
    let commands = commands_of(specs, probe)?;
    let mut prober = crate::refused::Tools::open()?;
    let mut tools = catalogue.iter().map(|tool| tool_of(tool, &mut prober)).collect::<Result<Vec<_>, _>>()?;
    tools.sort_by(|left, right| left.name.cmp(&right.name));
    let surface = Surface { app: "effectcraft".to_string(), engine_version: engine_version.to_string(), pin: pin.to_string(), commands, tools };
    surface.ensure_unique()?;
    Ok(surface)
}

/// The pin as the surface's schema states it: eight to forty lowercase hexadecimal digits.
pub(crate) fn check_pin(pin: &str) -> Result<(), String> {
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
    })
}

/// A command's keys: the ones its `params` text names ([`named_keys`]), then each of the two keys the
/// engine accepts on every command that the probe found the command reads, where its text does not name
/// it: `comp` where it acts in the composition `comp` names, and `merge` where its steps fold under one
/// `merge` key, in the order the engine lists the two (`crates/engine/src/cmd/schema.rs`:101-119). A
/// command the probe could not decide keeps the keys its text names. The probe's keys are optional and come
/// last, so a call made before they were listed stays one the facade takes. `comp` is a reference, which the
/// engine's composition resolver reads as an id or a name (`crates/engine/src/cmd/params.rs`:89-106), as
/// the facade model's reference forms read a composition; `merge` is a string, all the engine reads it as
/// (`:85-87`). A key the text names keeps the type its piece gives, since a type that moved would break
/// a call written for the old one.
pub(crate) fn keys_of(spec: &CommandSpec, finding: &Finding) -> Vec<Key> {
    let mut keys = named_keys(spec);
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

fn tool_of(tool: &tools::ToolDef, prober: &mut crate::refused::Tools) -> Result<Tool, String> {
    Ok(Tool {
        name: tool.name.to_string(),
        description: tool.description.to_string(),
        bridge_only: tool.bridge_only,
        refused_under_confinement: prober.refused(tool)?,
        input_schema: tool.input_schema(),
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
    use crate::probe::{Fold, Verdict};
    use serde_json::json;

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
            for field in ["name", "description", "bridgeOnly", "refusedUnderConfinement", "inputSchema"] {
                assert!(tool.get(field).is_some(), "{tool} lacks {field}");
            }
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
        assert_eq!(build(TEST_PIN, probe()).unwrap().render().unwrap(), surface().render().unwrap());
    }

    #[test]
    fn a_pin_is_eight_to_forty_lowercase_hex_digits() {
        for good in ["10376058", "103760584a60074c9aaeef686d2d05d89f08155e"] {
            assert!(check_pin(good).is_ok(), "{good}");
        }
        for bad in ["", "1037605", "1037605G", "10376058A", "main", &"a".repeat(41)] {
            assert!(check_pin(bad).is_err(), "{bad:?}");
        }
        assert!(build("main", probe()).is_err());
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
        surface_of(TEST_PIN, "1.2.3", specs, &[], &Probe::undecided(specs.iter().map(|spec| spec.id)))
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
        let surface = surface_of(TEST_PIN, "1.2.3", &specs, &[], &probe).unwrap();
        let keys = |id: &str| command(&surface, id).keys.iter().map(|key| (key.name.as_str(), key.key_type.as_str(), key.required)).collect::<Vec<_>>();
        assert_eq!(keys("a.named"), [("layer", "ref", false), ("comp", "ref", false), ("merge", "string", false)]);
        assert_eq!(keys("b.named"), [("comp", "json", false), ("merge", "json", false)], "a key its text names is listed once, as its piece types it");
        for id in ["c.active", "d.neither", "e.undecided"] {
            assert!(keys(id).is_empty(), "{id}");
        }
        let marked: Vec<&str> = surface.commands.iter().filter(|command| command.ignores_comp).map(|command| command.id.as_str()).collect();
        assert_eq!(marked, ["c.active"]);
    }

    #[test]
    fn a_command_the_probe_read_nothing_of_is_refused() {
        let error = surface_of(TEST_PIN, "1.2.3", &[query("a.first", "{}")], &[], &Probe::undecided([])).unwrap_err();
        assert_eq!(error, "the probe read nothing of `a.first`, which the surface keys by what the probe read");
    }

    #[test]
    fn every_type_the_rules_give_is_one_the_schema_allows() {
        let allowed = ["bool", "number", "string", "enum", "vec2", "vec3", "color", "ref", "json"];
        let counts = type_counts(&surface());
        assert!(counts.keys().all(|name| allowed.contains(&name.as_str())), "{counts:?}");
        for used in ["bool", "number", "enum", "vec2", "color", "ref", "json"] {
            assert!(counts.get(used).is_some_and(|count| *count > 0), "no key is typed {used}: {counts:?}");
        }
    }
}
