//! The figures of the pinned EffectCraft that the conformance corpus names (`figures`): the version of its
//! engine, how many commands its registry holds and how many tools its catalogue offers off the desktop's
//! bridge, which is how many an MCP client of the plug-in is listed. A corpus that names a figure holds no
//! number a pin move changes, and its three runners read the number from this one file.
//!
//! They are the API surface's own values, read here from the registry it is built from rather than from its
//! file: the surface carries the descriptions of the read tools' replies, which the conformance runner makes by
//! running the corpus, and the corpus needs the figures first.

use crate::surface::ENGINE_VERSION;
use effectcraft_automation::tools;
use effectcraft_engine::command_specs;
use serde::Serialize;

/// The subcommand that writes the figures.
pub(crate) const COMMAND: &str = "figures";

/// The file they are written to.
pub(crate) const FILE: &str = "pin-figures.json";

/// The file: each key is the name the corpus gives the figure.
#[derive(Serialize)]
struct Figures<'a> {
    commands: usize,
    tools: usize,
    version: &'a str,
}

/// The figures' file for the EffectCraft this binary links.
pub(crate) fn render() -> Result<String, String> {
    written(ENGINE_VERSION, command_specs().len(), tools::catalogue().iter().map(|tool| tool.bridge_only))
}

/// The figures' file for an engine of this version and number of commands, with a tool for each item of
/// `bridge_only`, which says whether the desktop's bridge alone offers it.
fn written(version: &str, commands: usize, bridge_only: impl Iterator<Item = bool>) -> Result<String, String> {
    let figures = Figures { commands, tools: bridge_only.filter(|only| !only).count(), version };
    let text = serde_json::to_string_pretty(&figures).map_err(|error| format!("cannot write the figures as JSON: {error}"))?;
    Ok(text + "\n")
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The figures' file the repository holds is byte for byte the one its generated surface gives, and the one
    /// this binary writes: the corpus's numbers and the surface are of one EffectCraft. A surface with other
    /// figures gives another file, each figure following its own value.
    #[test]
    fn the_generated_figures_are_the_generated_surfaces_own() {
        let of = |surface: &crate::model::Surface| {
            written(&surface.engine_version, surface.commands.len(), surface.tools.iter().map(|tool| tool.bridge_only)).unwrap()
        };
        let folder = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../conformance/effects/figures/generated");
        let held = std::fs::read_to_string(folder.join(FILE)).unwrap();
        let mut surface = crate::surface::committed_surface();
        assert_eq!(held, of(&surface));
        assert_eq!(held, render().unwrap());
        surface.engine_version = "9.9.9".to_string();
        surface.commands.truncate(5);
        surface.tools.retain(|tool| tool.bridge_only || tool.name == "get_project");
        assert_eq!(of(&surface), "{\n  \"commands\": 5,\n  \"tools\": 1,\n  \"version\": \"9.9.9\"\n}\n");
    }
}
