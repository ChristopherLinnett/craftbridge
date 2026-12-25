//! Host-only process support, shared by every host tool that starts a process and must leave nothing of it
//! behind, the conformance runner's oracle steps among them — and by the core's tests,
//! which reach no host tool even in their tests (AGENTS.md §2) and so take this crate instead.
//!
//! A process started in a process group of its own takes everything it starts into that group. Stopping
//! only the process leaves its children running, so the group is what gets signalled, and what is waited
//! on. A group of its own is also out of reach of the terminal's Ctrl-C, which goes to the terminal's
//! group, so a [`Group`] is led by a guard, which ends it when the program that started it ends first;
//! [`guarded_output_of`] runs a program to its end in such a group and keeps what it printed. [`Group`]'s
//! doc says when a group is signalled, what a stop can know of its end on each platform ([`Killed`]), and
//! what the guard's one kill can miss on macOS. Nothing here lists the machine's processes, and a
//! [`Witness`] lets a test learn that the processes it watched have ended from their own ends alike. A
//! [`rerun`] runs one ignored test of the current test binary again in a child started with a changed
//! environment, the only way a test can meet variables its own process must not carry while other tests
//! run beside it, or see how a process of tests ends: the status it ends with, and what it says after its
//! own exit has set that status. [`as_from_a_terminal`] starts a program that takes a Ctrl-C and a hang-up
//! even where the tests themselves were started ignoring them. [`write_program`] writes a program a test
//! runs next, which a test binary that wrote it itself would now and then find Linux refusing to run. The
//! code lives here once, so a fix reaches every tool that stops a group and every test that starts a child.
//! The crate depends on no CraftBridge crate and holds no `unsafe`: the shell's own `kill` does the
//! signalling, as a shell does.

#![forbid(unsafe_code)]

mod command;
mod group;
mod poll;
mod program;
mod rerun;
mod witness;

pub use command::{as_from_a_terminal, guarded_output_of, output_of};
pub use group::{Group, Killed};
pub use poll::poll_until;
pub use program::write_program;
pub use rerun::{RerunError, rerun, rerun_command, rerun_refusing};
pub use witness::Witness;
