//! Why a GPU preview refused an attach or a present (plan §17): one reason of a closed set, on which a
//! caller decides what to do next — draw again, attach a new surface, attach once the GPU is back, or
//! draw frames instead — with no second attach made only to find out.
//!
//! A refusal keeps the kind and the words it always had, `Gpu` and the core's sentence, and the
//! generated bindings carry `Gpu` with its words alone: a field of its own beside them would change the
//! case a caller's exhaustive Swift `switch` names. So the words carry the reason. Every refusal of a
//! preview is written from the words below, and [`CraftError::gpu_refusal`] reads the reason back from
//! the same words wherever the error has been, a binding's copy of it lowered back included: nothing
//! else reads them.

use crate::error::CraftError;

/// Why a GPU preview refused an attach or a present: every [`CraftError::Gpu`] such a call answers
/// reads exactly one of these through [`CraftError::gpu_refusal`]. What a caller does next for each is
/// in the integration guides.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum GpuRefusal {
    /// The surface changed size or format, and the present that found it configured it again: the next
    /// present draws.
    SurfaceChanged,
    /// The surface is gone, and every present answers so until another is attached.
    SurfaceLost,
    /// No surface is attached: none was, it was detached, its attach failed, or it went with the device,
    /// given up (`suspend_gpu`) or lost.
    NoSurface,
    /// The engine renders on the CPU, with no device to preview on: it was started so, found no adapter,
    /// or gave its device up or lost it.
    NoDevice,
    /// The surface cannot be previewed on: the platform cannot make a surface of it, or it offers no
    /// format, present mode or alpha mode the attach needs.
    SurfaceRefused,
    /// The device reported an error while the surface was set up or a frame was acquired, drawn or shown:
    /// the reason of every `Gpu` refusal the words of no other reason name.
    DeviceError,
}

/// What a present answers that found its surface a new size or format, and configured it again.
pub(crate) const SURFACE_CHANGED: &str = "the preview surface changed size or format; it is configured again, so the next frame draws";

/// What every present answers once the surface is lost.
pub(crate) const SURFACE_LOST: &str = "the preview surface was lost; attach a new surface to preview again";

/// What a present answers with no surface attached.
pub(crate) const NO_SURFACE: &str = "no surface";

/// What an attach answers with no device to make its surface on; a platform's maker that reads the device
/// itself answers in these words too.
pub const NO_DEVICE: &str = "there is no device to preview on";

/// How the refusal of a surface that offers none of the platform's formats begins; the formats wanted
/// and those offered follow.
pub(crate) const NO_FORMAT: &str = "the preview surface offers none of the formats ";

/// How the refusal of a surface that does not offer `Fifo` begins; the modes offered follow.
pub(crate) const NO_FIFO: &str = "the preview surface does not offer Fifo, only ";

/// How the refusal of a surface that offers none of the alpha modes the attach asked for begins; the
/// modes wanted and those offered follow.
pub(crate) const NO_ALPHA_MODE: &str = "the preview surface offers none of the alpha modes ";

/// How the refusal of an app's layer the platform cannot make a surface of begins; wgpu's words follow.
pub const LAYER_UNMADE: &str = "the layer cannot become a preview surface: ";

/// How the refusal of an app's window the platform cannot make a surface of begins; wgpu's words follow.
pub const WINDOW_UNMADE: &str = "the window cannot become a preview surface: ";

/// How every [`GpuRefusal::SurfaceRefused`] begins.
const SURFACE_REFUSED: [&str; 5] = [NO_FORMAT, NO_FIFO, NO_ALPHA_MODE, LAYER_UNMADE, WINDOW_UNMADE];

impl GpuRefusal {
    /// The reason a `Gpu` refusal in `words` carries: the reason whose words they are, and
    /// [`GpuRefusal::DeviceError`] for the words of none, which a device error's own are.
    fn of(words: &str) -> Self {
        match words {
            SURFACE_CHANGED => Self::SurfaceChanged,
            SURFACE_LOST => Self::SurfaceLost,
            NO_SURFACE => Self::NoSurface,
            NO_DEVICE => Self::NoDevice,
            _ if SURFACE_REFUSED.iter().any(|lead| words.starts_with(lead)) => Self::SurfaceRefused,
            _ => Self::DeviceError,
        }
    }
}

impl CraftError {
    /// Why a GPU preview refused the call this error answered: the [`GpuRefusal`] a [`CraftError::Gpu`]'s
    /// words carry, and none for any other kind. A `Gpu` refusal of a call that is neither an attach nor a
    /// present, such as a `resume_gpu` whose device the app cannot take, reads
    /// [`GpuRefusal::DeviceError`].
    #[must_use]
    pub fn gpu_refusal(&self) -> Option<GpuRefusal> {
        match self {
            Self::Gpu { message } => Some(GpuRefusal::of(message)),
            _ => None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The words of a platform's layer or window that cannot become a surface read `SurfaceRefused`, as the
    /// attach on the device writes them; words of no reason read `DeviceError`, a device's own words among
    /// them; and an error of any other kind carries no reason, whatever its words.
    #[test]
    fn the_words_carry_the_reason_and_other_kinds_carry_none() {
        for unmade in [LAYER_UNMADE, WINDOW_UNMADE] {
            let refused = CraftError::gpu(format!("{unmade}AndroidSurface failed: ERROR_NATIVE_WINDOW_IN_USE_KHR"));
            assert_eq!(refused.gpu_refusal(), Some(GpuRefusal::SurfaceRefused), "{refused}");
        }
        assert_eq!(CraftError::gpu("acquiring the preview frame: Validation Error").gpu_refusal(), Some(GpuRefusal::DeviceError));
        assert_eq!(CraftError::invalid_params(NO_SURFACE).gpu_refusal(), None, "only a `Gpu` refusal carries a reason");
    }
}
