//! The universal runtime that hosts one Craft app session on a phone.
//!
//! It knows nothing about any particular Craft app: an app plugin implements its interface and the
//! core runs it on its own thread, with the GPU device, folders, progress and cancellation.

pub mod app;
pub mod blit;
pub mod cancel;
mod config_file;
pub mod engine;
pub mod error;
pub mod export;
pub mod folders;
pub mod former_roots;
pub mod frames;
pub mod gpu;
mod gpu_lifecycle;
pub mod gpu_refusal;
pub mod gpu_start;
pub mod journal;
mod own_folders;
pub mod preview;
pub mod surface;
mod tasks;
#[cfg(test)]
mod testing;

/// The platform's own calls, the one place hand-written `unsafe` may sit in this crate (AGENTS.md §4):
/// how much memory the app may still allocate, and how much there is in all, on every target, on Android
/// arm64 the kernel's capability bits every engine start checks first (plan §16, PD11), and on iOS the
/// faces CoreText offers an app (plan §19, AD2, AD7) and the allocator of the library it links.
#[allow(unsafe_code)]
pub mod platform;

pub use app::CraftApp;
pub use cancel::CancelToken;
/// The device's codec list an Android app hands over before it starts an engine, which the start registers the
/// hardware decoders from and an export's hardware encoder is chosen from (plan §18).
pub use craftbridge_media::{CodecInfo, set_device_codecs};
pub use engine::{Answer, Engine, PreviewHandle, PreviewTurn, Receipt};
pub use error::CraftError;
pub use export::{Finished, FinishedFiles, PROGRESS_INTERVAL};
pub use frames::{FrameBytes, PixelFormat};
pub use gpu::{GpuChoice, GpuDevice, GpuFailure, Platform};
pub use gpu_refusal::GpuRefusal;
pub use gpu_start::{GPU_STARTING, GpuBuild};
pub use journal::{JOURNAL_FILE, Recovery};
#[cfg(all(target_vendor = "apple", target_arch = "aarch64"))]
pub use platform::allocator::ReturningAllocator;
pub use platform::memory::{BesideTheAllocator, FREED_MEMORY_SHOWS_WITHIN, TotalMemory, available_memory, give_back_freed_memory, total_memory};
pub use preview::{Attaching, Surface, SurfaceMaker};
pub use surface::{Presented, PreviewAlpha, PreviewSurface, PreviewTexture};
pub use tasks::{TaskEvent, TaskListener};

/// The result of a runtime call: what the call answers, or the [`CraftError`] it failed with. The
/// error has a default so a signature can name just its answer, as the plan's runtime sketches write it.
pub type Result<T, E = CraftError> = std::result::Result<T, E>;
