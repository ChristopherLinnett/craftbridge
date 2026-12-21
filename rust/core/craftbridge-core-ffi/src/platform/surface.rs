//! What every attach of the app's own object to the engine's preview needs, written once for the platforms
//! that have such objects: the engine call each attach crosses on ([`Engine::attach_surface`]), and, for a
//! layer or a window, the object under the wgpu surface made of it ([`Held`]) and that surface
//! ([`OnSurface`]). Those platforms are Apple's, whose layer and pixel buffer `ios.rs` attaches, and Android,
//! whose window `android.rs` attaches, so only their builds compile this module: on any other, a host tool's
//! build on Linux among them, every attach answers `Unsupported` before it could reach any of it, and the
//! compiler would find all of it unused.

use crate::engine::{AttachInto, Engine, PreviewTurn};
use crate::error::CraftError;
use craftbridge_core::Attaching;
use craftbridge_core::surface::Swapchain;

/// The app's own object underneath a preview surface: what the wgpu surface was made from, and where its
/// live pixel size is read from — the layer's or window's size now, which wgpu's surface cannot answer
/// (§17).
pub(crate) trait Held {
    /// The object's size in pixels now; zero on an axis with no pixels yet, which previews nothing into.
    fn pixel_size(&self) -> (u32, u32);

    /// Whether the object is gone, as the core's `Swapchain::gone` asks. An object whose life the surface's
    /// holder keeps is never gone, which this default answers.
    fn gone(&self) -> bool {
        false
    }
}

/// One of the platform's preview surfaces: the wgpu surface made from the app's object, and the object
/// itself — held so the pointer the surface was made from names the live object for as long as the
/// surface lives, and so the object ends only when the engine's preview of it does (§20 L6). The
/// surface's work is the same on every platform, so it is written once here; each platform says only
/// what its object is and how it is sized.
pub(crate) struct OnSurface<T: Held> {
    /// Declared before `holder`, so it is dropped first: wgpu asks that what a surface was made from
    /// stay valid until after the surface is dropped, and fields drop in the order they are declared.
    pub(crate) surface: wgpu::Surface<'static>,
    pub(crate) holder: T,
}

impl<T: Held> Swapchain for OnSurface<T> {
    fn capabilities(&self, adapter: &wgpu::Adapter) -> wgpu::SurfaceCapabilities {
        self.surface.get_capabilities(adapter)
    }

    fn configure(&self, device: &wgpu::Device, configuration: &wgpu::SurfaceConfiguration) {
        self.surface.configure(device, configuration);
    }

    fn acquire(&self) -> wgpu::CurrentSurfaceTexture {
        self.surface.get_current_texture()
    }

    fn current_size(&self) -> (u32, u32) {
        self.holder.pixel_size()
    }

    fn gone(&self) -> bool {
        self.holder.gone()
    }
}

impl Engine {
    /// Hand the attach the platform modules made to the engine thread (plan §20), into the slot `into`
    /// names, to take its turn as `turn` says: the surface is the platform's own kind, made of the object
    /// `attaching` names, but the call it crosses on is this one, and it is made there, where the engine's
    /// device lives.
    pub(crate) async fn attach_surface<T>(&self, attaching: Attaching, turn: PreviewTurn, into: AttachInto<T>) -> Result<T, CraftError> {
        into(&self.core, attaching, turn)?.answered().await
    }
}
