//! Host-only process support, shared by every host tool that starts a process and must leave nothing of it
//! behind, the conformance runner's oracle steps among them — and by the core's tests,
//! which reach no host tool even in their tests (AGENTS.md §2) and so take this crate instead.
//!
//! A process started in a process group of its own takes everything it starts into that group. Stopping
//! only the process leaves its children running, so the group is what gets signalled, and what is waited
//! on. A group of its own is also out of reach of the terminal's Ctrl-C, which goes to the terminal's
//! group, so a [`Group`] is led by a guard, and watched from outside by a sweeper, which end it when the
//! program that started it ends first; [`guarded_output_of`] runs a program to its end in such a group, led by
//! its guard alone, and keeps what it printed. A [`rerun`] runs one ignored test of the current test binary again
//! in a child started with a changed environment, the only way a test can meet variables its own process
//! must not carry while other tests run beside it, or see how a process of tests ends: the status it ends with,
//! and what it says after its own exit has set that status. The code lives here once, so a fix reaches every tool
//! that stops a group and every test that starts a child. The crate depends on no CraftBridge crate and
//! holds no `unsafe`: the shell's own `kill` does the signalling, as a shell does, and the platform's own record
//! of its processes, `/proc` on Linux and `pgrep` elsewhere, says which of a group's are alive.

#![forbid(unsafe_code)]

mod command;
mod group;
mod live;
mod poll;
mod rerun;

pub use command::{guarded_output_of, output_of};
pub use group::{Group, group_has_live_process, signal_group, stop_group};
pub use poll::poll_until;
pub use rerun::{RerunError, rerun, rerun_refusing};
