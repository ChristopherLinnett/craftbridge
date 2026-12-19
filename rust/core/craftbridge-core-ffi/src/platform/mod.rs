//! The surface the app gives the engine to preview on: its Metal layer or its Android window, each made
//! into the core's preview surface and driven by the same rules there — a surface that is lost or outdated
//! answers `Gpu` with the session kept (plan §17, §20) — or its pixel buffer, made into the core's texture
//! target.
//!
//! The engine has a default slot, which every attach but a `_slot` one takes over and every call that names
//! no handle acts on, and a slot of its own for each `_slot` attach, which only the calls naming its
//! [`PreviewHandle`] reach, as the core's doc of the handle says. The default slot has one owner: an SDK's
//! preview calls, which remember what they attached (Swift's `PreviewTarget`, Kotlin's `Engine`), or else a
//! caller of these exports alone, never both on one engine; [`attach_pixel_buffer`] says what mixing them
//! does. A handled slot is its own caller's.
//!
//! Every attach, into either, names its object to the engine, as the core's `Attaching` says: the layer by
//! its address, the pixel buffer by its IOSurface's, since two buffers over one surface write one memory, and
//! the window by its address, as [`window_address`] answers it. So an object one slot holds is refused
//! another, and an Android window whose consumer is gone answers so through [`Held`], which a handle's
//! holding check reads.
//!
//! The boundary's hand-written `unsafe` lives here and nowhere else in the crate: the layer and pixel
//! buffer pointers the app hands over, the JNI call that takes Android's window in, and the wgpu surfaces
//! and textures made from them.
//! The id table that carries a window between that call and `attach_window` is plain code. The tests
//! that drive a call through UniFFI's own future, as the generated bindings do, are here too: its calls
//! are `unsafe`.
//!
//! Every attach call, and the window's address, is exported from every build, each answering
//! `Unsupported` where its platform's object does not exist. The Swift and Kotlin bindings are generated once, from the host's build of the
//! library (§20), and each binding names every call that build exports: a call compiled for one platform
//! alone would be missing from the bindings generated on another host, or named in bindings whose
//! library lacks it, and UniFFI's Kotlin binds every call it names as the library loads.

use crate::engine::{AttachInto, DEFAULT_SLOT, Engine, NEW_SLOT, PreviewHandle, PreviewTurn};
use crate::error::CraftError;
use craftbridge_core::surface::Swapchain;
use std::sync::Arc;

/// How an attach asks the preview to write the composition's alpha. Exported as the core defines it,
/// as the GPU choice is (see `gpu.rs`): the boundary keeps no second enum to keep in step with the first.
pub use craftbridge_core::PreviewAlpha;

// Exported as the core defines it, as the error and the GPU choice are (see `error.rs`, `gpu.rs`).
#[uniffi::remote(Enum)]
pub enum PreviewAlpha {
    Opaque,
    Premultiplied,
}

// The id table is the Android window's, but it is plain code: it stays compiled, and tested, everywhere.
#[cfg(any(test, target_os = "android"))]
mod ids;

#[cfg(test)]
mod foreign_futures;

#[cfg(any(target_os = "ios", target_os = "macos"))]
mod ios;

/// The layer's and the pixel buffer's attaches on a build with no Core Animation and no Core Video.
#[cfg(not(any(target_os = "ios", target_os = "macos")))]
mod ios {
    use crate::engine::Engine;
    use crate::error::CraftError;

    pub(super) async fn attach<T>(_: &Engine, _: u64, _: super::PreviewTurn, _: super::AttachInto<T>) -> Result<T, CraftError> {
        Err(super::absent("CAMetalLayer"))
    }

    pub(super) async fn attach_buffer<T>(_: &Engine, _: u64, _: super::PreviewTurn, _: super::AttachInto<T>) -> Result<T, CraftError> {
        Err(super::absent("CVPixelBuffer"))
    }
}

#[cfg(target_os = "android")]
mod android;

/// The window's attach on a build with no Android window.
#[cfg(not(target_os = "android"))]
mod android {
    use crate::engine::Engine;
    use crate::error::CraftError;

    pub(super) async fn attach<T>(_: &Engine, _: i64, _: super::PreviewAlpha, _: super::PreviewTurn, _: super::AttachInto<T>) -> Result<T, CraftError> {
        Err(super::absent("Android window"))
    }

    pub(super) fn address(_: i64) -> Result<i64, CraftError> {
        Err(super::absent("Android window"))
    }
}

/// What an attach answers on a build whose platform has no such object: the app called the other
/// platform's attach.
fn absent(object: &str) -> CraftError {
    CraftError::unsupported(format!("this platform has no {object} to preview on"))
}

/// Attach the app's `CAMetalLayer` as the engine's preview surface (plan §20): Swift passes
/// `Unmanaged.passUnretained(layer).toOpaque()` as an integer, this takes a retain of its own for as long
/// as the layer is attached, and the engine draws every later frame onto the layer for Core Animation to
/// show (see [`Engine::present`]). It takes the engine's default slot, replacing whatever surface the slot
/// held; [`Engine::detach_preview`] gives this one up.
///
/// A null pointer is refused with `InvalidParams`, and so is a layer another slot of the engine holds,
/// naming that slot. Any other address must name a live `CAMetalLayer`, which the caller keeps alive until
/// the call answers: the address alone keeps nothing, and a stale one cannot be told from a live one. On a
/// platform with no Core Animation every call answers `Unsupported`.
///
/// [`Engine::present`]: crate::Engine::present
#[uniffi::export]
pub async fn attach_metal_layer(engine: Arc<Engine>, layer: u64) -> Result<(), CraftError> {
    attach_metal_layer_with_turn(engine, layer, PreviewTurn::default()).await
}

/// [`attach_metal_layer`], taking its turn behind a long job as `turn` says ([`PreviewTurn`]).
#[uniffi::export]
pub async fn attach_metal_layer_with_turn(engine: Arc<Engine>, layer: u64, turn: PreviewTurn) -> Result<(), CraftError> {
    ios::attach(&engine, layer, turn, DEFAULT_SLOT).await
}

/// [`attach_metal_layer_with_turn`] into a new preview slot of the layer's own, beside the default slot: it
/// answers the slot's [`PreviewHandle`], which [`Engine::present_into`], [`Engine::detach_preview_slot`] and
/// [`Engine::holds_preview_slot`] name. Every refusal and platform answer of that call is this one's, and a
/// refused one makes no slot. The layer is held, as the default slot holds it, until its slot lets the
/// surface go.
#[uniffi::export]
pub async fn attach_metal_layer_slot(engine: Arc<Engine>, layer: u64, turn: PreviewTurn) -> Result<PreviewHandle, CraftError> {
    ios::attach(&engine, layer, turn, NEW_SLOT).await
}

/// Attach the app's `CVPixelBuffer` as the engine's preview target: Swift passes
/// `Unmanaged.passUnretained(buffer).toOpaque()` as an integer, this takes one retain of its own, and
/// every later present draws the frame into the buffer's memory through a Metal texture over its
/// IOSurface, made on the engine's own device, as the core's `PreviewTexture` draws into a texture the
/// app owns (see [`Engine::present`]). The retain goes back when the target lets the buffer's memory
/// go, as `PreviewTexture` says, once [`Engine::detach_preview`], another attach, `suspend_gpu` or a lost
/// device has dropped it.
///
/// A null pointer, a buffer that is not `kCVPixelFormatType_32BGRA` and one with no IOSurface are refused
/// with `InvalidParams` before the engine is asked, each naming what it lacks, and a buffer whose IOSurface
/// another slot of the engine holds is refused with `InvalidParams` naming that slot. One whose IOSurface
/// Metal cannot draw into — a side longer than the device draws, or rows Metal cannot address — is refused
/// once the engine runs the attach and reads its device, with `Gpu` naming why, whose reason is
/// `SurfaceRefused`: the engine has let go of the surface it held by then, as every attach it runs does,
/// so `InvalidParams` always means the attach ran nothing. Any other address must name a live
/// `CVPixelBuffer`, which the caller keeps alive until the call answers: the address alone keeps nothing,
/// and a stale one cannot be told from a live one. An engine with no device answers `Gpu`, as every attach
/// does, and on a platform with no Core Video every call answers `Unsupported`.
///
/// It takes the engine's default slot, which has one owner. Where an app previews through the SDK's preview
/// target, that target owns the default slot and remembers what it attached, so this export is not called
/// beside it on the same engine: the buffer would take the slot the target believes it holds, and the
/// target's next preview of the layer it remembers would draw into this buffer instead. A caller beside the
/// target attaches into a slot of its own, with [`attach_pixel_buffer_slot`].
///
/// [`Engine::present`]: crate::Engine::present
/// [`Engine::detach_preview`]: crate::Engine::detach_preview
#[uniffi::export]
pub async fn attach_pixel_buffer(engine: Arc<Engine>, buffer: u64) -> Result<(), CraftError> {
    attach_pixel_buffer_with_turn(engine, buffer, PreviewTurn::default()).await
}

/// [`attach_pixel_buffer`], taking its turn behind a long job as `turn` says ([`PreviewTurn`]).
#[uniffi::export]
pub async fn attach_pixel_buffer_with_turn(engine: Arc<Engine>, buffer: u64, turn: PreviewTurn) -> Result<(), CraftError> {
    ios::attach_buffer(&engine, buffer, turn, DEFAULT_SLOT).await
}

/// [`attach_pixel_buffer_with_turn`] into a new preview slot of the buffer's own, beside the default slot: it
/// answers the slot's [`PreviewHandle`], which [`Engine::present_into`], [`Engine::detach_preview_slot`] and
/// [`Engine::holds_preview_slot`] name. Every refusal and platform answer of that call is this one's, and a
/// refused one makes no slot. The buffer is held, as the default slot holds it, until its slot lets the
/// target go.
#[uniffi::export]
pub async fn attach_pixel_buffer_slot(engine: Arc<Engine>, buffer: u64, turn: PreviewTurn) -> Result<PreviewHandle, CraftError> {
    ios::attach_buffer(&engine, buffer, turn, NEW_SLOT).await
}

#[uniffi::export]
impl Engine {
    /// Attach as the preview surface the window the `id` names — the id the JNI call handed out for the
    /// app's `Surface` (plan §20). The window leaves the table when the attach begins: after a failed one
    /// it is back under its own id, so a retry and a release both still hold; after a successful one its
    /// keep passes to the engine's surface, in the engine's default slot, and [`Self::detach_preview`]
    /// gives it up. An id the table does not hold is `NotFound`, a window another slot of the engine holds
    /// is refused with `InvalidParams` naming that slot, and on a platform with no Android window every call
    /// answers `Unsupported`.
    pub async fn attach_window(&self, id: i64) -> Result<(), CraftError> {
        self.attach_window_with_alpha(id, PreviewAlpha::default()).await
    }

    /// Attach the window the `id` names as the engine's preview surface, as [`Self::attach_window`]
    /// does, and write the composition's alpha into it as `alpha` asks. `Premultiplied` writes the
    /// frame's own alpha, premultiplied, and clears the letterbox bars transparent, so a compositor
    /// that reads premultiplied alpha — a Flutter `Texture` over the app's own content — shows the
    /// composition's transparency. It is written only through a mode of the surface that carries it,
    /// `PreMultiplied` or else Android's `Inherit`: a surface that offers neither is refused as `Gpu`,
    /// naming those modes, never drawn over black or in straight colour in its place, and the app
    /// attaches it with `Opaque` instead. `Opaque` is exactly [`Self::attach_window`]: the frame over
    /// black. The choice is made with the attach and kept with the surface until it is detached or
    /// another is attached. Every refusal and platform answer of [`Self::attach_window`] is this
    /// call's too: on a platform with no Android window it answers `Unsupported` whichever is asked.
    pub async fn attach_window_with_alpha(&self, id: i64, alpha: PreviewAlpha) -> Result<(), CraftError> {
        self.attach_window_with_turn(id, alpha, PreviewTurn::default()).await
    }

    /// [`Self::attach_window_with_alpha`], taking its turn behind a long job as `turn` says
    /// ([`PreviewTurn`]). A busy refusal leaves the window under its `id`, as every failed attach does.
    pub async fn attach_window_with_turn(&self, id: i64, alpha: PreviewAlpha, turn: PreviewTurn) -> Result<(), CraftError> {
        android::attach(self, id, alpha, turn, DEFAULT_SLOT).await
    }

    /// [`Self::attach_window_with_turn`] into a new preview slot of the window's own, beside the default
    /// slot: it answers the slot's [`PreviewHandle`], which [`Self::present_into`],
    /// [`Self::detach_preview_slot`] and [`Self::holds_preview_slot`] name. Every refusal and platform answer
    /// of that call is this one's, and a refused one makes no slot. Its holding check answers no once the
    /// window is gone, its consumer let go by the app.
    pub async fn attach_window_slot(&self, id: i64, alpha: PreviewAlpha, turn: PreviewTurn) -> Result<PreviewHandle, CraftError> {
        android::attach(self, id, alpha, turn, NEW_SLOT).await
    }
}

/// The address of the window the `id` names — an id the JNI call handed out for the app's `Surface` —
/// which no other live window shares (plan §20): the Kotlin SDK keeps the address of the window it
/// attached last and compares it with this one's, to tell whether the engine previews into the window a
/// `Surface` names now. The window stays under its id, for the attach or the release after. An id the
/// table does not hold is `NotFound`, and on a platform with no Android window every call answers
/// `Unsupported`.
#[uniffi::export]
pub fn window_address(id: i64) -> Result<i64, CraftError> {
    android::address(id)
}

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

#[cfg(test)]
mod tests {
    use crate::CraftError;
    use crate::surface_tests::engine;

    /// The window's attach and address are in every build, so the bindings generated on any host name
    /// them, and a build with no Android window answers both `Unsupported` with the engine answering on.
    #[cfg(not(target_os = "android"))]
    #[test]
    fn a_window_where_there_are_none_is_unsupported() {
        let engine = engine();
        let absent = CraftError::unsupported("this platform has no Android window to preview on");
        assert_eq!(pollster::block_on(engine.attach_window(1)), Err(absent.clone()));
        assert_eq!(super::window_address(1), Err(absent), "and so is the address of one");
        assert_eq!(pollster::block_on(engine.request("echo".into(), "3".into())), Ok("3".to_string()));
    }

    /// The layer's and the pixel buffer's attaches are in every build too, and a build with no Core
    /// Animation and no Core Video answers each `Unsupported`, naming its object, with the engine
    /// answering on.
    #[cfg(not(any(target_os = "ios", target_os = "macos")))]
    #[test]
    fn a_layer_or_a_pixel_buffer_where_there_are_none_is_unsupported() {
        let engine = engine();
        let answer = pollster::block_on(super::attach_metal_layer(engine.clone(), 8));
        assert_eq!(answer, Err(CraftError::unsupported("this platform has no CAMetalLayer to preview on")));
        let answer = pollster::block_on(super::attach_pixel_buffer(engine.clone(), 8));
        assert_eq!(answer, Err(CraftError::unsupported("this platform has no CVPixelBuffer to preview on")));
        assert_eq!(pollster::block_on(engine.request("echo".into(), "3".into())), Ok("3".to_string()));
    }

    /// The alpha's attach is in every build with it, answers `Unsupported` where there is no window
    /// to attach whichever the ask, and carries the ask past a refusal: the engine answers on.
    #[cfg(not(target_os = "android"))]
    #[test]
    fn the_alpha_attach_where_there_are_no_windows_is_unsupported() {
        use super::PreviewAlpha;
        let engine = engine();
        let absent = CraftError::unsupported("this platform has no Android window to preview on");
        assert_eq!(pollster::block_on(engine.attach_window_with_alpha(1, PreviewAlpha::Opaque)), Err(absent.clone()), "the default asks nothing");
        assert_eq!(pollster::block_on(engine.attach_window_with_alpha(1, PreviewAlpha::Premultiplied)), Err(absent), "and so does the one that asks");
        assert_eq!(pollster::block_on(engine.request("echo".into(), "4".into())), Ok("4".to_string()));
    }

    /// The window's attach into a slot of its own is in every build too, and answers `Unsupported` where
    /// there is no window, whatever it asks.
    #[cfg(not(target_os = "android"))]
    #[test]
    fn a_window_slot_where_there_are_none_is_unsupported() {
        use super::{PreviewAlpha, PreviewTurn};
        let absent = Err(CraftError::unsupported("this platform has no Android window to preview on"));
        assert_eq!(pollster::block_on(engine().attach_window_slot(1, PreviewAlpha::Premultiplied, PreviewTurn::UnlessBusy)), absent);
    }

    /// So are the layer's and the pixel buffer's attaches into a slot of their own, each answering
    /// `Unsupported` naming its object where there is none.
    #[cfg(not(any(target_os = "ios", target_os = "macos")))]
    #[test]
    fn a_layer_or_a_pixel_buffer_slot_where_there_are_none_is_unsupported() {
        use super::PreviewTurn;
        let engine = engine();
        let layer = pollster::block_on(super::attach_metal_layer_slot(engine.clone(), 8, PreviewTurn::InOrder));
        assert_eq!(layer, Err(CraftError::unsupported("this platform has no CAMetalLayer to preview on")));
        let buffer = pollster::block_on(super::attach_pixel_buffer_slot(engine, 8, PreviewTurn::InOrder));
        assert_eq!(buffer, Err(CraftError::unsupported("this platform has no CVPixelBuffer to preview on")));
    }
}
