//! The EffectCraft plugin: everything the EffectCraft command line does, as the method table the
//! universal core serves.
//!
//! The plugin builds its own EffectCraft session (AD1): it fills the session's public fields from
//! the app's [`Folders`](craftbridge_core::folders::Folders) — the models folder, the media pool,
//! the importer, the expression engine, EffectCraft's own script-runner install, and the plug-in
//! loader only where the app names a plug-in folder (PD13) — and runs it headless, confined before its first command to
//! the container as the write root with the container and bundle as read roots (L5, AD9). No helper
//! hooks exist: a helper is a separate process, and a phone starts none, so the commands that need
//! one answer `Unsupported`, as do the model downloads, which would start the system `curl` (AD11), and the renders and fills no one has
//! listed the files of for the pending-export journal (AD3, AD20, §19).
//!
//! Every call reaches the session through the MCP server built at construction, so the `mcp` call's
//! line transport and the method table act on one session. The methods the plugin answers are the
//! plan's §14 rows its method lists name — one for `request`, `replay` and `timings` among them, and
//! one for `request_with_progress`, which answers `export` through the render runner (AD3),
//! `template.render` through the template runner (AD5) and `contentFill.generate` through the fill
//! runner (AD20) — each
//! with the result shape and failure words of the EffectCraft command line at the pin (AD10); `mcp`
//! is a call of its own, not a row of either list, and `script` is not a method of the phone build
//! (PD13): a script's commands reach the session past the confinement, so an app runs the engine's
//! calls in succession instead; any other name either call is given answers
//! `Unsupported`, naming what was asked and the methods that call answers. The binary `frame` is
//! answered only through [`CraftApp::frame`](craftbridge_core::CraftApp::frame), since pixels cannot
//! come back through `request`'s JSON; its request is resolved as the command line's `render-frame`
//! resolves its flags (AD4), or, when its parameters name a `template`, of that template's instance
//! (AD5).
//!
//! At engine start the plugin registers the phone's font folders with EffectCraft and takes the
//! font listing every app-facing call answers from the platform's own answer (AD2), and takes back
//! the temporary files a killed write left in the engine's folders, which no journal could list
//! (AD21). A call that opens a project checks the project's media before it answers (AD25).

// EffectCraft's traits gain methods with bodies of their own, so an implementation that leaves one out
// compiles and answers the trait's words, a refusal or a cost, in place of the session's. This names each
// method an implementation leaves to its trait, on every implementation the crate ships, one of a trait
// CraftBridge has yet to implement included: the method is written out, and where the trait's answer is the
// right one, written as that with why. The tests' doubles answer only what their test asks, so it reads
// none of them; a double that must answer every method takes the lint on itself.
#![cfg_attr(not(test), deny(clippy::missing_trait_methods))]

#[cfg(test)]
mod allow_missing_tests;
mod app;
#[cfg(test)]
#[path = "../tests/before_export/mod.rs"]
mod before_export;
mod clock;
#[cfg(test)]
#[path = "../tests/corpus/mod.rs"]
mod corpus;
mod exporter;
mod files;
mod fill;
mod fonts;
mod frame_need;
mod gate;
mod hardware;
mod imports;
/// What the generator writes, one file to a module under `src/generated/`.
mod generated {
    pub(crate) mod version;
}
mod info;
mod mcp;
mod methods;
mod open_check;
mod orphans;
mod outputs;
mod own_folder;
mod plugins;
#[cfg(test)]
#[path = "../tests/preview_target/mod.rs"]
mod preview_target;
mod previews;
mod properties;
mod reference;
#[cfg(test)]
mod relink_tests;
mod replay;
mod requests;
mod runner;
mod services;
mod session;
mod shape;
mod staging;
mod strict_footage;
mod templates;
#[cfg(test)]
mod test_plugin;
mod timings;

pub use app::EffectCraftApp;
// The API surface's generator asks the door through this, so the surface marks what the door refuses on
// every path from the door's own answer and never from a list of its own.
pub use methods::withheld_outright;
// A host that records what an app's calls sent reads an MCP line and a replay's script through these, as the door
// and the replay read them to run them, so neither is read a second way.
pub use mcp::sent_on_line;
pub use replay::sent_in_script;
// The diff of two API surfaces judges what the plugin itself puts in a read's reply by this key, never by a second
// spelling of it.
pub use requests::{CompRef, RenderRequest, Resolution};
pub use session::PROJECT_EPOCH_KEY;
pub use shape::{Contract, Described, Door, Kind, Param, Takes, doors, methods, tool_changes_document};
