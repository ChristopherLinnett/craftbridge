//! The gate the plugin has a session ask of each command of a call, as the session reaches it
//! (`Session::command_gate`).
//!
//! EffectCraft runs the lines of a replay and the rows of an MCP tool's list one after another on the
//! session itself, with no call between two of them that the plugin could stand in. The gate is where
//! it can: it is asked on the session as the commands before have left it, and never of a command that
//! will not be reached, so what belongs to one command of a call is decided there and not from how the
//! call ended. The session asks it of the commands a call names, not of those a command runs in turn,
//! a batch's steps among them, which are part of the command asked about.

use std::sync::Arc;

use effectcraft_automation::{Backend, McpServer};
use effectcraft_engine::guard::guarded;
use effectcraft_engine::{CommandGate, EngineError, Session};
use serde_json::Value;

/// What a call runs on, and the session in it: none for a backend that drives a window.
pub(crate) trait OnSession {
    /// The session, while nothing else holds it.
    fn on_session(&mut self) -> Option<&mut Session>;
}

impl OnSession for Session {
    fn on_session(&mut self) -> Option<&mut Session> {
        Some(self)
    }
}

impl OnSession for Backend {
    fn on_session(&mut self) -> Option<&mut Session> {
        self.session()
    }
}

impl OnSession for McpServer {
    fn on_session(&mut self) -> Option<&mut Session> {
        self.backend().session()
    }
}

/// A session whose commands a gate checks for as long as this lives, and which is given back the gate
/// it had when this goes. The gate goes back on the drop, not after the call, so a panic that ends the
/// call leaves the session, which the engine thread keeps, with the gate it came with.
pub(crate) struct Gated<'a, H: OnSession> {
    /// What the call runs on.
    pub(crate) host: &'a mut H,
    before: Option<CommandGate>,
}

impl<'a, H: OnSession> Gated<'a, H> {
    /// Set `gate` in the place of the session's own, which is not asked while this lives. A panic inside
    /// `gate` is answered as a refusal: the session holds its gate out while it asks it, and a panic that
    /// went through would leave the lines after it, which a replay that keeps going runs, checked by none.
    /// It is caught by the engine's own guard, which logs it and counts it, so the report still marks the
    /// line as one that panicked: a fault of ours never reads as a plain refusal.
    pub(crate) fn set(host: &'a mut H, gate: CommandGate) -> Self {
        let closed: CommandGate = Arc::new(move |session: &mut Session, command: &str, params: &Value| {
            let check = || gate(session, command, params).map_err(EngineError::Other);
            guarded(&format!("the check of `{command}`"), check).map_err(|refused| refused.to_string())
        });
        let before = host.on_session().and_then(|session| session.command_gate.replace(closed));
        Self { host, before }
    }
}

impl<H: OnSession> Drop for Gated<'_, H> {
    fn drop(&mut self) {
        if let Some(session) = self.host.on_session() {
            session.command_gate = self.before.take();
        }
    }
}
