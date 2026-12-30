//! What the crate's tests share: how long a test waits for what the engine must do in the end,
//! the small handshakes every test that races the engine needs, and the host GPU and textures the
//! tests that draw use.

use crate::Result;
use crate::engine::{Engine, Message, PreviewTurn};
use crate::gpu::{GpuChoice, GpuDevice};
use crate::gpu_refusal::GpuRefusal;
use crate::preview::{Attaching, Surface, SurfaceMaker};
use serde_json::Value;
use std::collections::VecDeque;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc;
use std::sync::{Arc, Mutex};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

/// How long a test waits for anything the engine must eventually deliver, so a broken engine fails
/// with a message instead of hanging the suite. No behaviour of the engine is measured against it:
/// every promise is proven by what arrives, and by what does not arrive until the test lets it,
/// never by how long something took, so a loaded machine slows the tests without failing them.
pub(crate) const DEADLINE: Duration = Duration::from_secs(10);

/// Whether `done` came true within [`DEADLINE`], asked again every millisecond until it does.
pub(crate) fn eventually(mut done: impl FnMut() -> bool) -> bool {
    let until = Instant::now() + DEADLINE;
    while !done() {
        if Instant::now() > until {
            return false;
        }
        thread::sleep(Duration::from_millis(1));
    }
    true
}

/// A gate one side of a test opens and the other waits at: a fake app's call or drop held until
/// the test lets it go, or the test held until the app has got somewhere. Nothing opens on a timer,
/// so what a test checks while a gate is shut holds however slowly the machine runs.
#[derive(Default)]
pub(crate) struct Gate {
    open: AtomicBool,
}

impl Gate {
    /// Let whoever waits at the gate go on.
    pub(crate) fn open(&self) {
        self.open.store(true, Ordering::SeqCst);
    }

    /// Whether the gate opened within [`DEADLINE`]: false means it never did, which the waiter
    /// answers as a failure rather than waiting for ever.
    pub(crate) fn wait(&self) -> bool {
        eventually(|| self.is_open())
    }

    /// Whether the gate is open by now.
    pub(crate) fn is_open(&self) -> bool {
        self.open.load(Ordering::SeqCst)
    }
}

/// Hand one plain call to `engine` from the test's own thread and take the channel its answer
/// comes on: the inbox is first in, first out, so calls handed over one after another from one
/// thread reach the engine in that order, with no thread to schedule.
pub(crate) fn queue_call(engine: &Engine, method: &str, params: Value) -> oneshot::Receiver<Result<Value>> {
    engine.submit(Message::request(method, params, PreviewTurn::InOrder)).unwrap()
}

/// What a test waits on for an answer: the oneshot channel the engine answers a call on, or a channel
/// of the test's own that a thread making the call answers on.
pub(crate) trait Arrives<T> {
    /// The answer, or none if it did not arrive within `timeout`.
    fn within(&self, timeout: Duration) -> Option<T>;
}

impl<T> Arrives<T> for oneshot::Receiver<T> {
    fn within(&self, timeout: Duration) -> Option<T> {
        self.recv_timeout(timeout).ok()
    }
}

impl<T> Arrives<T> for mpsc::Receiver<T> {
    fn within(&self, timeout: Duration) -> Option<T> {
        self.recv_timeout(timeout).ok()
    }
}

/// Take the answer that arrives on `rx`, failing the test at the deadline if none ever does: an
/// engine that stops answering is a test failure with a message, never a hung suite.
pub(crate) fn recv<T>(rx: &impl Arrives<T>) -> T {
    rx.within(DEADLINE).unwrap_or_else(|| panic!("the call was never answered"))
}

/// Close `engine` from a thread of its own and return once the close has begun, so `Close` is
/// queued and every export has been asked to stop. The close runs apart from the test because it
/// joins the engine thread, which may still be inside a call only the test can let go.
pub(crate) fn close_begun(engine: &Arc<Engine>) -> JoinHandle<Result<()>> {
    let closing = engine.clone();
    let closer = thread::spawn(move || closing.close());
    assert!(eventually(|| engine.is_closing()), "the close never began");
    closer
}

/// The GPU of the machine the tests run on, which the tests that draw run on.
pub(crate) struct Rig {
    pub(crate) adapter: wgpu::Adapter,
    pub(crate) device: wgpu::Device,
    pub(crate) queue: wgpu::Queue,
}

/// The GPU of the machine the tests run on, the host's or, in a device run, the phone's or the
/// emulator's, asked as the engine asks for it. The machines the gate runs on have one (Metal), so a
/// machine without one fails the tests that draw instead of passing what they never proved.
pub(crate) fn rig() -> Rig {
    gpu_and_rig().1
}

/// The GPU of the machine the tests run on as the engine holds it — what a platform's maker is handed,
/// its instance with it — beside the same device as a [`Rig`], which the tests draw and read back on: a
/// surface's frames must be made on the device the surface was.
pub(crate) fn gpu_and_rig() -> (GpuDevice, Rig) {
    let gpu = GpuDevice::request(GpuChoice::Preferred);
    let Some((adapter, device, queue)) = gpu.parts() else {
        panic!("this machine must answer a GPU for this test to mean anything: {}", gpu.summary());
    };
    let rig = Rig { adapter: adapter.clone(), device: device.clone(), queue: queue.clone() };
    (gpu, rig)
}

/// A 2D texture of `levels` mip levels, its first `size` pixels across.
pub(crate) fn texture(
    device: &wgpu::Device,
    (width, height): (u32, u32),
    levels: u32,
    format: wgpu::TextureFormat,
    usage: wgpu::TextureUsages,
) -> wgpu::Texture {
    device.create_texture(&wgpu::TextureDescriptor {
        label: Some("test texture"),
        size: wgpu::Extent3d { width, height, depth_or_array_layers: 1 },
        mip_level_count: levels,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format,
        usage,
        view_formats: &[],
    })
}

/// Read the first level of `texture`, made with `COPY_SRC` in an 8-bit four-channel format, back as
/// straight RGBA bytes, row by row, whatever channel order the format stores.
pub(crate) fn read_back(rig: &Rig, texture: &wgpu::Texture) -> Vec<[u8; 4]> {
    let (width, height) = (texture.width(), texture.height());
    let row = (width * 4).next_multiple_of(wgpu::COPY_BYTES_PER_ROW_ALIGNMENT);
    let readback = rig.device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("test readback"),
        size: u64::from(row) * u64::from(height),
        usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
        mapped_at_creation: false,
    });
    let mut encoder = rig.device.create_command_encoder(&Default::default());
    encoder.copy_texture_to_buffer(
        wgpu::TexelCopyTextureInfo { texture, mip_level: 0, origin: wgpu::Origin3d::ZERO, aspect: wgpu::TextureAspect::All },
        wgpu::TexelCopyBufferInfo {
            buffer: &readback,
            layout: wgpu::TexelCopyBufferLayout { offset: 0, bytes_per_row: Some(row), rows_per_image: Some(height) },
        },
        wgpu::Extent3d { width, height, depth_or_array_layers: 1 },
    );
    rig.queue.submit([encoder.finish()]);
    let (sender, receiver) = mpsc::channel();
    readback.slice(..).map_async(wgpu::MapMode::Read, move |result| {
        let _ = sender.send(result);
    });
    rig.device.poll(wgpu::PollType::wait_indefinitely()).expect("the device finishes the readback");
    receiver.recv().expect("the map answers").expect("the readback maps");
    let bytes = readback.slice(..).get_mapped_range().expect("the mapped range");
    let bgra = texture.format() == wgpu::TextureFormat::Bgra8Unorm;
    let mut pixels = Vec::new();
    for y in 0..height as usize {
        for x in 0..width as usize {
            let at = y * row as usize + x * 4;
            let px = &bytes[at..at + 4];
            pixels.push(if bgra { [px[2], px[1], px[0], px[3]] } else { [px[0], px[1], px[2], px[3]] });
        }
    }
    pixels
}

/// Raise a validation error on `device`, as wgpu does on a refused acquire or present: a texture
/// with no width.
pub(crate) fn refuse(device: &wgpu::Device) {
    let _ = texture(device, (0, 4), 1, wgpu::TextureFormat::Rgba8Unorm, wgpu::TextureUsages::TEXTURE_BINDING);
}

/// The reason a preview call's refusal carries, as a caller reads it from the error, or none for an
/// answer that refused nothing.
pub(crate) fn refusal<T>(answer: Result<T>) -> Option<GpuRefusal> {
    answer.err().and_then(|refused| refused.gpu_refusal())
}

/// What a surface reports, written out: formats, present modes, alpha modes.
pub(crate) fn caps(formats: &[wgpu::TextureFormat], modes: &[wgpu::PresentMode], alpha: &[wgpu::CompositeAlphaMode]) -> wgpu::SurfaceCapabilities {
    wgpu::SurfaceCapabilities { formats: formats.to_vec(), present_modes: modes.to_vec(), alpha_modes: alpha.to_vec(), ..Default::default() }
}

pub(crate) const EVERYTHING: [wgpu::CompositeAlphaMode; 4] =
    [wgpu::CompositeAlphaMode::Opaque, wgpu::CompositeAlphaMode::PostMultiplied, wgpu::CompositeAlphaMode::PreMultiplied, wgpu::CompositeAlphaMode::Inherit];
pub(crate) const MODES: [wgpu::PresentMode; 2] = [wgpu::PresentMode::Immediate, wgpu::PresentMode::Fifo];
pub(crate) const BOTH: [wgpu::TextureFormat; 4] =
    [wgpu::TextureFormat::Rgba8UnormSrgb, wgpu::TextureFormat::Rgba8Unorm, wgpu::TextureFormat::Bgra8UnormSrgb, wgpu::TextureFormat::Bgra8Unorm];

/// A surface that is a script: it reports what it is told, records every configuration it has taken
/// and whether the device still had work in flight as each began, and answers acquisitions from a
/// queue. When told to, it raises a device error while it acquires or configures, or holds every
/// configure as a platform that does not answer. Shared and movable, so a test can hand it in a
/// preview maker across the engine thread just as a platform hands its real surface there.
#[derive(Clone)]
pub(crate) struct Scripted(Arc<Mutex<ScriptState>>);

struct ScriptState {
    size: (u32, u32),
    capabilities: wgpu::SurfaceCapabilities,
    configured: Vec<(u32, u32)>,
    busy_at_configure: Vec<bool>,
    acquisitions: VecDeque<wgpu::CurrentSurfaceTexture>,
    acquired: u32,
    refuse: Option<wgpu::Device>,
    refuse_configures: Option<wgpu::Device>,
    hold: Option<Arc<Gate>>,
    panic_when_dropped: bool,
    /// What the surface answers asked whether its object is gone, and whether it panics instead.
    gone: bool,
    panic_when_asked_gone: bool,
}

impl Drop for ScriptState {
    fn drop(&mut self) {
        if self.panic_when_dropped {
            panic!("the scripted surface panicked as it was dropped");
        }
    }
}

impl Scripted {
    pub(crate) fn new(size: (u32, u32), acquisitions: impl IntoIterator<Item = wgpu::CurrentSurfaceTexture>) -> Self {
        Self(Arc::new(Mutex::new(ScriptState {
            size,
            capabilities: caps(&BOTH, &MODES, &EVERYTHING),
            configured: Vec::new(),
            busy_at_configure: Vec::new(),
            acquisitions: acquisitions.into_iter().collect(),
            acquired: 0,
            refuse: None,
            refuse_configures: None,
            hold: None,
            panic_when_dropped: false,
            gone: false,
            panic_when_asked_gone: false,
        })))
    }

    /// Hold every configure from now on at `platform` until the test opens it, as a platform that does
    /// not answer: the configuration is taken, and recorded, only once the gate opens, and a gate never
    /// opened lets the configure end at its own deadline.
    pub(crate) fn hold_configures(&self, platform: Arc<Gate>) {
        self.0.lock().unwrap().hold = Some(platform);
    }

    /// The size the surface reports from now on.
    pub(crate) fn set_size(&self, size: (u32, u32)) {
        self.0.lock().unwrap().size = size;
    }

    /// Replace what the surface reports it supports.
    pub(crate) fn set_caps(&self, capabilities: wgpu::SurfaceCapabilities) {
        self.0.lock().unwrap().capabilities = capabilities;
    }

    /// Panic as the last holder lets go of the script, as a platform's surface that fails in its drop.
    pub(crate) fn panic_when_dropped(&self) {
        self.0.lock().unwrap().panic_when_dropped = true;
    }

    /// Answer from now on that the object behind the surface is gone, as a window whose consumer let it go.
    pub(crate) fn set_gone(&self) {
        self.0.lock().unwrap().gone = true;
    }

    /// Panic when asked whether the object behind the surface is gone, as a platform's query that fails.
    pub(crate) fn panic_when_asked_gone(&self) {
        self.0.lock().unwrap().panic_when_asked_gone = true;
    }

    /// Raise a device error on every acquire from now on, as wgpu does on a refused one.
    pub(crate) fn refuse(&self, device: wgpu::Device) {
        self.0.lock().unwrap().refuse = Some(device);
    }

    /// Raise a device error on `device` on every configure the platform takes from now on, as wgpu does on a
    /// refused one, or, with none, take every configure as before.
    pub(crate) fn refuse_configures(&self, device: Option<wgpu::Device>) {
        self.0.lock().unwrap().refuse_configures = device;
    }

    /// The sizes every configuration so far named.
    pub(crate) fn configured(&self) -> Vec<(u32, u32)> {
        self.0.lock().unwrap().configured.clone()
    }

    /// Whether the device still had work in flight as each configure so far began, in order.
    pub(crate) fn busy_at_configure(&self) -> Vec<bool> {
        self.0.lock().unwrap().busy_at_configure.clone()
    }

    /// How many acquisitions the surface has been asked for.
    pub(crate) fn acquired(&self) -> u32 {
        self.0.lock().unwrap().acquired
    }

    /// How many holders the script has, this one included: a test sees through it whether the engine
    /// still holds the surface it was handed.
    pub(crate) fn holders(&self) -> usize {
        Arc::strong_count(&self.0)
    }

    /// The call that makes this script a preview surface on the engine's device, as a platform hands
    /// its real surface over in an attach: it takes this holder, so a test that reads the script after
    /// hands over a clone.
    pub(crate) fn maker(self) -> SurfaceMaker {
        Box::new(move |gpu| Surface::new(Box::new(self), gpu))
    }

    /// The attach of this script as the object `identity` names, as a platform names its window's.
    pub(crate) fn maker_of(self, identity: u64) -> Attaching {
        Attaching::of(identity, self.maker())
    }
}

/// What something the app handed in panics with as it is let go.
pub(crate) const HANDED_IN_PANIC: &str = "what the app handed in panicked as it was let go";

/// What the app's code can hold, a maker's or a listener's: something that panics as it is let go.
pub(crate) struct PanicsAsItGoes;

impl Drop for PanicsAsItGoes {
    fn drop(&mut self) {
        panic!("{HANDED_IN_PANIC}");
    }
}

/// A platform's call to make a surface that holds what panics as it is let go: let go unrun, or run,
/// the maker panics with [`HANDED_IN_PANIC`].
pub(crate) fn maker_that_panics_as_it_goes() -> SurfaceMaker {
    let held = PanicsAsItGoes;
    Box::new(move |_| {
        let _held = held;
        Err(crate::error::CraftError::gpu("this maker makes no surface"))
    })
}

impl crate::surface::Swapchain for Scripted {
    fn capabilities(&self, _: &wgpu::Adapter) -> wgpu::SurfaceCapabilities {
        let state = self.0.lock().unwrap();
        caps(&state.capabilities.formats, &state.capabilities.present_modes, &state.capabilities.alpha_modes)
    }

    fn configure(&self, device: &wgpu::Device, configuration: &wgpu::SurfaceConfiguration) {
        let busy = !device.poll(wgpu::PollType::Poll).is_ok_and(|status| status.is_queue_empty());
        // Waited at with the script let go, so the test reads it while the configure is held.
        let hold = {
            let mut state = self.0.lock().unwrap();
            state.busy_at_configure.push(busy);
            state.hold.clone()
        };
        if let Some(platform) = hold {
            platform.wait();
        }
        let mut state = self.0.lock().unwrap();
        if let Some(device) = &state.refuse_configures {
            refuse(device);
        }
        state.configured.push((configuration.width, configuration.height));
    }

    fn current_size(&self) -> (u32, u32) {
        self.0.lock().unwrap().size
    }

    fn gone(&self) -> bool {
        let (gone, panics) = {
            let state = self.0.lock().unwrap();
            (state.gone, state.panic_when_asked_gone)
        };
        assert!(!panics, "the scripted surface panicked asked whether it is gone");
        gone
    }

    fn acquire(&self) -> wgpu::CurrentSurfaceTexture {
        let mut state = self.0.lock().unwrap();
        state.acquired += 1;
        if let Some(device) = &state.refuse {
            refuse(device);
        }
        state.acquisitions.pop_front().unwrap_or(wgpu::CurrentSurfaceTexture::Lost)
    }
}
