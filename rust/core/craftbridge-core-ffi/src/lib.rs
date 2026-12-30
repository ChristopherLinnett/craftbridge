//! The universal core's foreign-function boundary, exported to Swift and Kotlin through UniFFI.
//!
//! It is a plain library: an app's distribution crate links it into the one native library.
//!
//! Every call of an [`Engine`] — `request`, `request_to_native`, `present`, `present_shown`, `detach_preview`,
//! `has_preview_surface`, the `_with_turn` form of each of those six, `request_with_progress`, `frame`, `mcp`,
//! `suspend_gpu`, `resume_gpu`, `present_into`, `detach_preview_slot`, `holds_preview_slot`,
//! `attach_window`, `attach_window_with_alpha`, `attach_window_with_turn`, `attach_window_slot`,
//! `listen_for_tasks` and `shut_down` — and `attach_metal_layer`, `attach_pixel_buffer` and the
//! `_with_turn` and `_slot` form of each, which take the engine, is an `async` function that fails by
//! throwing [`CraftError`], never by answering with one: a closed engine and a panic the engine caught
//! throw as `request` does, so a reply the app never wrote is never read as one, and an `mcp` line that
//! needs no reply answers `None`. A [`CancelToken`]'s `keep_files` and `take_back_files` are such calls too,
//! though of no engine: they settle the files of a call that finished.
//!
//! `retire_gpu` takes no turn and answers at once, whatever the engine runs, since its caller stands in a callback
//! of the system's that nothing may hold up, and it has nothing to fail with.
//! `recovery` answers at once with what the start cleaned up after an export the system killed,
//! [`craft_error_message`] with the words a [`CraftError`] shows the app's user, and
//! [`craft_error_gpu_refusal`] with the [`GpuRefusal`] a GPU preview's refusal carries.
//!
//! No value crosses without a copy: only an object crosses as a handle. UniFFI serialises every
//! record, a [`FrameBytes`] with its `data` included, into a buffer it hands to the foreign side,
//! and Kotlin's `ByteArray` lives on the JVM heap and Swift's `Data` in memory Swift owns, so a
//! frame's bytes are copied at least once on the way out of Rust. A reply answered into a
//! [`NativeReply`] does not cross at all: the object the caller holds keeps it, and the caller reads it
//! where it lies. Nor does a slot a `_slot` attach fills: the [`SlotClaim`] the caller holds keeps it, and
//! lets it go when the caller's last handle to it goes. A value UniFFI cannot carry, a frame or an answer of about `i32::MAX` bytes, is refused
//! with `InvalidParams` before it is lowered or held (see [`MAX_FRAME_BYTES`], [`MAX_ANSWER_BYTES`] and
//! [`MAX_MCP_LINE_BYTES`]).

// The scaffolding UniFFI generates needs `unsafe`, which the workspace's lints otherwise deny. What
// unsafe this crate writes of its own — taking in the app's layer, pixel buffer and window, the JNI
// call that hands a window over, and the wgpu surfaces and textures made from them — sits under
// `platform` alone, each block carried by a `// SAFETY:` reason (plan §20).
#![allow(unsafe_code)]

mod blocking;
mod cancel;
mod codecs;
mod crossing;
mod engine;
mod error;
mod folders;
mod frames;
mod gpu;
mod native_reply;
mod one_call;
mod platform;
mod progress;
mod recovery;
mod slot_claim;
#[cfg(test)]
mod surface_tests;
mod tasks;

pub use cancel::CancelToken;
pub use codecs::{CodecInfo, set_device_codecs};
pub use crossing::{MAX_ANSWER_BYTES, MAX_FRAME_BYTES, MAX_MCP_LINE_BYTES};
pub use engine::{Engine, Presented, PreviewHandle, PreviewTurn};
pub use error::{CraftError, GpuRefusal, craft_error_gpu_refusal, craft_error_message};
pub use folders::Folders;
pub use frames::{FrameBytes, PixelFormat};
pub use gpu::GpuChoice;
pub use native_reply::NativeReply;
pub use platform::PreviewAlpha;
pub use progress::ProgressListener;
pub use recovery::{Recovery, RecoveryNote};
pub use slot_claim::SlotClaim;
pub use tasks::{TaskEvent, TaskListener};

uniffi::setup_scaffolding!();
