//! What a frame of a composition holds as it is drawn past what a plain frame does, read from the composition (AD7).
//!
//! The exporter counts a plain frame, which shows one layer of its own size, by copies measured once
//! ([`crate::exporter`]). A blur grows the layer it blurs and works in several buffers of the grown size, a nested
//! composition has a canvas of its own, a text or a shape that changes while the shutter is open is drawn once for every
//! sample of its motion blur, and a GPU keeps what every layer uploaded until the frame is done, and some of it for the
//! frames after. A shape that moves has its effects work in buffers of another size on every frame, for which nothing that
//! was kept serves. What effects make of a layer that stands still is read back once and kept, and the GPU has given the
//! textures back before the next layer; one that changes with every frame is drawn from where they left it, and nothing is
//! given back before the frame is done. Such a frame holds many times what a plain one does, and an export that counts them
//! alike outgrows the app's memory.
//!
//! The GPU hands an effect it has no kernel for to the CPU, and so it does where the kernel declines a value the effect has. It
//! reads the layer back for that and uploads what the CPU made of it, beside all it holds still. What the effects of a layer that
//! changes leave is counted as it is on the GPU where the kernel of each was read ([`STAY`]). Where one was not, it is counted as
//! if it were read back as well, and the larger of the two counts. A layer that effects read is drawn as the others are, and
//! each of those effects is handed a copy of it.
//!
//! So the composition is read as EffectCraft's renderer reads it, through the renderer's own public pieces, at the time
//! of every frame the job writes ([`Reader`]), and what the frame shows is walked as each compositor draws it, noting the
//! buffers each step takes and gives back ([`Walk`], [`Ledger`]). Nothing is drawn and nothing decoded. The largest frame
//! is the one that counts, and none is passed over: a count that is too low has the system end the app. An export may
//! have hundreds of thousands of them, so what is the same on every frame is read once, and whoever waits for the count
//! can stop it between two layers.
//!
//! A few compositions, each of which shows the next one many times, come to more layers than any memory holds. So a
//! composition is walked by itself as soon as it is read, and only what it came to is kept ([`Walked`]): that is added for
//! every layer of the frame that shows it alike ([`Showing`]). Of those that show it each in a way of its own a frame has no
//! more than are read in some seconds ([`Asked`]).
//!
//! Some of what a frame holds has no bound that can be read without drawing it, and is left out: what a plugin's
//! effect allocates itself ([`PLUGIN`]), the pictures a decoder has in hand beside its layer's, and a text or a shape
//! with no effects that is drawn larger than its composition. Of the effects that grow a layer, the blurs, the glow and
//! the drop shadow count at the size they grow it to, and the others at the size they are given.

use std::borrow::Cow;
use std::cell::{Cell, OnceCell, RefCell};
use std::collections::{BTreeMap, BTreeSet, HashMap, VecDeque};
use std::hash::Hash;
use std::rc::Rc;

use effectcraft_engine::color::BlendMode;
use effectcraft_engine::effects::catalog::gpu_supported;
use effectcraft_engine::effects::{self, Buf, EffectCtx, EffectEnv, Params};
use effectcraft_engine::geom::{Mat3, Vec2, vec2};
use effectcraft_engine::keyframe::Value;
use effectcraft_engine::project::essential::with_overrides;
use effectcraft_engine::project::render_queue::{CurrentOrOff, EffectsMode, FrameSample, RenderQuality, RenderSettings, SwitchOverride};
use effectcraft_engine::project::{
    Comp, FootageKind, FrameBlend, GroupKind, ItemId, ItemKind, Layer, LayerId, LayerSource, Node, Project, PropGroup, Property, styles::GROUP as STYLE_GROUP,
};
use effectcraft_engine::raster::gaussian_is_exact;
use effectcraft_engine::render_queue::ExportJob;
use effectcraft_engine::time::Tick;
use effectcraft_render::{
    Collapsed, EvalCtx, Image, LayerCache, MAX_COLLAPSE_DEPTH, RenderOpts, Renderer, adaptive_samples, cache, content_bounds, continuously_rasterised,
    essential_overrides, frame_position, is_vector_footage, masks, styles,
};

use crate::exporter::{BYTES_PER_PIXEL, CPU_COPIES, GPU_COPIES, cache_budget, largest_layer};

/// The bytes of the largest buffer the app's allocator keeps when it is given it back, for the next of the same size: a
/// buffer of another size has none of it, so the sizes a frame works in add up. A Mac's keeps one longer than a frame takes
/// ([`craftbridge_core::give_back_freed_memory`]), and its source has the limit for a machine of less than 32 GiB. Android's
/// gives each back as it is freed. The library an iOS app links has an allocator of its own, which gives back what it keeps
/// as the app runs short, so a frame that needs the memory has it ([`craftbridge_core::ReturningAllocator`]). A Rust app on
/// iOS must take that one too: the system's there keeps the last 16 large buffers, whatever their sizes and whoever needs the
/// memory.
const KEPT: u64 = if cfg!(target_os = "macos") { 128 << 20 } else { 0 };

/// The buffers of its own size a plain frame holds on the CPU as it is drawn: the canvas and the layer drawn onto it.
const PLAIN_ON_THE_CPU: u64 = 2;

/// The same on the GPU, past the canvases, which its count has already: the layer, the staging buffer it is uploaded
/// through and its texture.
const PLAIN_ON_THE_GPU: u64 = 3;

/// The pixels of the textures the GPU's compositor keeps once it is done with them, for the next of their size, whichever
/// frame asks for it. It keeps as much again of the buffers it reads back through.
const POOLED: u64 = (256 << 20) / BYTES_PER_PIXEL;

/// The same of the buffers it uploads through.
const STAGED: u64 = (192 << 20) / BYTES_PER_PIXEL;

/// The bytes of all that together: the most the GPU's compositor has kept of its frames as others are drawn on the CPU.
pub(crate) const KEPT_BY_THE_GPU: u64 = (POOLED * 2 + STAGED) * BYTES_PER_PIXEL;

/// The same of frames that work in buffers of so many `pixels`. It keeps whole ones, and no more than two of those it reads back
/// through (`crates/gpu/src/context.rs`, `Pool::make_free` and `Enc::read_texture_with`; `crates/gpu/src/upload.rs`, `Staging`).
pub(crate) fn kept_by_the_gpu(pixels: u64) -> u64 {
    let whole = |within: u64| within - within % pixels.max(1);
    (whole(POOLED) + whole(POOLED).min(pixels.saturating_mul(2)) + whole(STAGED)) * BYTES_PER_PIXEL
}

/// The canvases' worth of textures a plain frame's count has on the GPU of the frame before it: a texture's memory is
/// there again only once the GPU is done with it and was waited for.
const UNRETURNED: u64 = 2;

/// The textures the GPU has at the least of a layer that its effects grow: the copy that is grown, what an effect makes of
/// it, and that in the steps of the project's depth.
const COVERED: u64 = 3;

/// The buffers a layer with styles holds beside one for each of them: the layer, the grown copy the styles are read from,
/// the body they are drawn into, that body in the blending space, and two of planes, of its alpha and of distances to it.
const STYLED: u64 = 6;

/// The most styles that have a buffer each: those drawn outside the layer, and what the largest of the others works in.
const STYLES: u64 = 4;

/// The buffers a plugin's effect holds that EffectCraft allocates for it: the layer, which is kept in case the effect
/// fails, the copy it works on, the bytes that copy crosses into the effect's own memory as, and the frame there. What it
/// allocates past the frame is its own affair, and may be anything up to the gigabyte EffectCraft allows it: counting
/// that much would refuse every plugin's effect on a phone, the smallest too.
const PLUGIN: u64 = 4;

/// Effects that hold more than the layer they are given and one buffer beside it, by the buffers they hold on the CPU and
/// the textures they work in on the GPU past the one they are given, in the layer's size. The numbers are measured, at the
/// values each effect has when it is added. An effect in no list of this file works in the layer's own buffer or in one
/// more, for which a plain frame's count has the room.
const SEVERAL: &[(u64, u64, &str)] = &[
    // Without the layer as it was, which is counted for all of the stack ([`MIXES`]).
    (2, 3, MIXES),
    (2, 4, "ec.color.shadowhighlight"),
    (3, 0, "ec.blur.reduceflicker ec.blur.sharpen ec.blur.unsharp ec.distort.ccpowerpin ec.distort.offset ec.key.differencematte"),
    (3, 0, "ec.noise.dustscratches ec.perspective.radialshadow ec.sim.caustics ec.sim.ccbubbles ec.sim.ccrainfall ec.sim.ccsnowfall"),
    (3, 0, "ec.sim.particleplayground ec.stylize.ccmrsmoothie ec.vr.colorgradients ec.vr.fractalnoise"),
    (3, 1, "ec.color.colorlink ec.color.colorstabilizer ec.distort.displacementmap ec.generate.vegas ec.keying.keylight ec.noise.addgrain"),
    (3, 1, "ec.noise.curlnoise ec.sim.carddance ec.sim.shatter ec.stylize.ccglass ec.stylize.ccplastic"),
    (5, 0, "ec.noise.medianlegacy ec.perspective.3dglasses ec.sim.ccmrmercury ec.sim.waveworld ec.vr.blur ec.vr.sharpen"),
    (5, 1, "ec.blur.ccvector ec.distort.ccblobbylize ec.distort.rollingshutterrepair"),
    (5, 3, "ec.key.keycleaner ec.perspective.ccenvironment ec.sim.cchair ec.sim.ccstarburst"),
    (5, 6, "ec.matte.mattechoker"),
    (7, 1, "ec.blur.camerashakedeblur ec.vr.glow"),
    (7, 6, "ec.time.posterizetime ec.time.timedifference"),
    (9, 10, "ec.matte.refinehard ec.matte.refinesoft ec.time.timedisplacement ec.time.timewarp"),
    (10, 10, "ec.matte.objectmatte"),
    (11, 18, "ec.noise.removegrain ec.stylize.cartoon ec.vr.denoise"),
];

/// Effects of which the kernel on the GPU was read (`crates/gpu/src/effects.rs`, `apply`): it leaves the layer there but for the
/// values [`gpu_supported`] and [`declines`] know, and works in no more textures than [`holds`] has for it. An effect in this
/// list and the controls, which draw nothing, are all that a layer is counted nearer for as it changes ([`Way`]).
const STAY: &[&str] = &[
    "ec.blur.gaussian ec.blur.fastbox ec.blur.directional ec.blur.channel ec.blur.cccross ec.blur.ccradialfast ec.obsolete.gaussianlegacy",
    "ec.channel.cccomposite ec.channel.invert ec.color.blackwhite ec.color.brightnesscontrast ec.color.channelmixer ec.color.colorbalance ec.color.curves",
    "ec.color.exposure ec.color.huesaturation ec.color.levels ec.color.selectivecolor ec.color.tint ec.color.tritone ec.color.vibrance",
    "ec.distort.bulge ec.generate.fill ec.generate.gradientramp ec.noise.fractal ec.perspective.dropshadow ec.stylize.glow",
];

/// The one effect that is given the layer as it was before the first of its effects.
const MIXES: &str = "ec.channel.cccomposite";

/// Effects that a layer is named to for its sound alone.
const HEARD: [&str; 2] = ["ec.generate.audiospectrum", "ec.generate.audiowaveform"];

/// How many layers and compositions deep an effect reads another layer yet.
const READ_DEEPEST: usize = 8;

/// The most pixels of a solid, and of the buffer a shape is placed into for its effects, together with the composition
/// where that is larger, and the most to a side of the latter: what is larger is drawn smaller.
const PLACED: f64 = 16.0e6;
const PLACED_SIDE: f64 = 16_380.0;

/// The most pixels a vector is drawn at, and the most of any other still that is read: EffectCraft has no picture of a
/// larger one, and tells of either only as it draws or reads it.
const VECTOR: u64 = (512 << 20) / BYTES_PER_PIXEL;
const READ: u64 = 1 << 28;

/// The longest side of a vector that is drawn as large as it stands on the canvas: a longer one is cut there.
const VECTOR_SIDE: u32 = 16_384;

/// The planes of a quarter of a frame's bytes that the motion between two is searched for in: one of each, and one for the
/// smaller copies of both and the motion found.
const MOTION: u64 = 3;

/// The scale of an export below which what was read is made as small before anything else is done to it.
const REDUCED: f64 = 0.75;

/// The most layers whose effects are remembered, each once for every buffer it was drawn into, and the most compositions of
/// a frame and layers that effects read of it.
const STILL: usize = 1024;

/// The most layers of a frame that are read, a composition that several show alike once. That takes a few seconds, and
/// EffectCraft takes longer to draw so many, however small they are.
const READ_A_FRAME: u64 = 1 << 20;

/// How many compositions deep in the frame's EffectCraft draws the last one: of one that is deeper it has an empty canvas.
const DEEPEST: usize = 16;

/// The pixels left free at two edges of a buffer together that a text or a shape is drawn or placed into. With them one
/// that fills the canvas is of a size of its own, and is no use to a canvas once it is given back.
const EDGES: u32 = 4;

/// What an effect holds of the buffer it is given or, where it grows that, of the grown one.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Held {
    /// The pixels it adds on every side.
    margin: f64,
    /// The buffers it holds at once on the CPU, the one it hands on among them.
    cpu: u64,
    /// The textures it works in on the GPU. `None` for an effect the GPU's compositor hands to the CPU.
    gpu: Option<u64>,
}

/// The points of an open shutter EffectCraft measures the way of a layer at.
const PROBES: u32 = 8;

/// Where an effect works on a layer that the GPU has, as one that changes with every frame, a nested composition and what is
/// below an adjustment layer are had.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Way {
    /// There ([`STAY`]).
    Stays,
    /// On the CPU, which reads the layer back for that and uploads what it makes of it. The GPU is given a run of effects it has
    /// kernels for at once, and where one of them declines the layer, those before it are the CPU's as well. Each of those is
    /// `tried` there first, with the ones after it.
    Crosses { tried: bool },
    /// There or on the CPU: its kernel was not read, and may decline the layer for a value nobody here knows of. The layer is
    /// counted as it is where it stays, and as one that is read back after its effects.
    Unread,
}

/// One of the effects of a layer.
struct Step {
    /// The size of the buffer it hands on.
    after: (u32, u32),
    held: Held,
    way: Way,
    /// The other layers it is given to read, each with that one's own effects or without.
    reads: Vec<(LayerId, bool)>,
    /// Whether it mixes the layer with what that was before the first of its effects.
    mixes: bool,
}

impl Step {
    fn crosses(&self) -> bool {
        matches!(self.way, Way::Crosses { .. })
    }

    /// Whether the GPU is never given it, or none of its layer's effects before that was read back.
    fn is_the_cpus(&self) -> bool {
        self.mixes || self.way == (Way::Crosses { tried: false })
    }
}

/// The effects of a layer, in turn.
type Steps = Rc<[Step]>;

/// The same as one frame has them.
#[derive(Default)]
struct Stack {
    steps: Steps,
    read: Vec<Read>,
}

/// Another layer that an effect reads.
struct Read {
    /// The place of the effect among those of its layer.
    by: usize,
    other: Rc<Other>,
    /// Whether the caches have it already of another effect of the frame.
    again: bool,
}

/// A layer as the effects of others read it.
struct Other {
    /// The size of the copy they are handed.
    size: (u32, u32),
    walked: Walked,
}

/// All that tells what an effect sees of another layer from what the next one does: the layer and its composition, with its own
/// effects or without, the time, the scale, how deep it is read, and whether its motion is blurred.
type Seeing = (ItemId, LayerId, bool, Tick, u64, usize, bool);

/// Whether the kernel of the effect `id` declines the layer it is given, `drawn` into such a buffer, for one of its values, past
/// what [`gpu_supported`] knows.
fn declines(id: &str, asked: &EffectCtx, drawn: &Buf) -> bool {
    let (params, scale) = (asked.params, drawn.scale);
    let of = |name: &str| (params.f(name) * scale).max(0.0);
    match id {
        // The CPU blends two whole radii.
        "ec.blur.fastbox" => of("radius").fract() >= 1e-4,
        "ec.blur.cccross" => params.b("repeatEdge"),
        "ec.obsolete.gaussianlegacy" => of("blurriness") > 0.0 && gaussian_is_exact(of("blurriness") / 2.0, of("blurriness") / 2.0),
        "ec.perspective.dropshadow" => {
            let (width, height) = size_of(drawn);
            let margin = effects::drop_shadow_pad(params.f("distance") * scale, of("softness"));
            !asked.adjustment && of("softness") > 0.0 && effects::pad_within_budget(width, height, margin) < margin
        }
        "ec.generate.fill" => effects::fill_uses_masks(asked),
        "ec.distort.bulge" | "ec.distort.turbulentdisplace" | "ec.distort.wavewarp" => params.e("antialiasing") == 1,
        MIXES => params.get("topLayer").and_then(Value::as_layer).is_some(),
        _ => false,
    }
}

/// The other layers the effect `id` is given to read, each with that one's own effects or without.
fn reads(id: &str, params: &Params) -> Vec<(LayerId, bool)> {
    if HEARD.contains(&id) {
        return Vec::new();
    }
    let read = |(name, value): (&String, &Value)| {
        let whole = params.get(&effects::layer_source_id(name)).is_none_or(|seen| seen.as_enum() > 1);
        value.as_layer().map(|layer| (LayerId(layer), whole))
    };
    let mut read: Vec<_> = params.values.iter().filter_map(read).collect();
    read.sort_unstable_by_key(|(layer, whole)| (layer.0, *whole));
    read
}

/// What the effect `id` holds of a layer of `size` drawn at `scale`. The margins are EffectCraft's own rules, read at the
/// pin.
fn holds(id: &str, params: &Params, scale: f64, size: (u32, u32)) -> Held {
    let in_place = Held { margin: 0.0, cpu: 1, gpu: effects::find(id).filter(|spec| spec.gpu).map(|_| 0) };
    let of = |name: &str| params.f(name).max(0.0);
    let most = |names: &[&str]| names.iter().map(|name| of(name)).fold(0.0, f64::max);
    // A blur of no radius hands on the layer untouched, and one that repeats the layer's edge has no margin.
    let blur = |radius: f64, margin: f64, cpu, gpu| {
        if radius > 0.0 { Held { margin: if params.b("repeatEdge") { 0.0 } else { margin }, cpu, gpu } } else { in_place }
    };
    // A gaussian of sigma half the blurriness reaches three of them.
    let gaussian = |blurriness: f64| (blurriness * scale * 1.5).ceil();
    match id {
        "ec.blur.gaussian" | "ec.obsolete.gaussianlegacy" => blur(of("blurriness"), gaussian(of("blurriness")), 3, Some(3)),
        "ec.blur.fastbox" => {
            let reach = (of("radius") * scale).ceil();
            blur(reach, reach * params.f("iterations").round().clamp(1.0, 50.0) + 1.0, 4, Some(3))
        }
        "ec.blur.directional" => blur(of("length"), (of("length") * scale).ceil() + 1.0, 2, Some(2)),
        "ec.blur.channel" => {
            let widest = most(&["redBlurriness", "greenBlurriness", "blueBlurriness", "alphaBlurriness"]);
            blur(widest, gaussian(widest) + 1.0, 4, Some(5))
        }
        "ec.blur.compound" => blur(of("maximumBlur"), gaussian(of("maximumBlur")) + 1.0, 9, None),
        "ec.blur.cameralens" => {
            blur(of("blurRadius"), (of("blurRadius") * scale * params.f("irisProperties/irisAspectRatio").max(1.0)).ceil() + 1.0, 5, Some(3))
        }
        "ec.blur.cccross" => {
            let widest = (most(&["radiusX", "radiusY"]) * scale).round();
            blur(widest, widest * 3.0 + 1.0, 4, Some(4))
        }
        "ec.blur.ccradialfast" => {
            let (width, height) = (f64::from(size.0), f64::from(size.1));
            let [x, y] = params.v2("center").map(|at| at * scale);
            let farthest = x.abs().max((width - x).abs()).hypot(y.abs().max((height - y).abs()));
            let smear = (of("amount") / 100.0).min(1.0) * 0.5;
            blur(smear, ((farthest * smear / (1.0 - smear)).ceil() + 1.0).min(4096.0), 2, Some(3))
        }
        "ec.stylize.glow" => Held { margin: (of("radius") * scale * 1.5).ceil() + 2.0, cpu: 4, gpu: Some(4) },
        "ec.perspective.dropshadow" => Held { margin: ((params.f("distance") + of("softness") * 1.5) * scale).ceil() + 2.0, cpu: 4, gpu: Some(4) },
        "ec.time.echo" => seen_at(params.f("numberOfEchoes") + 1.0, 6),
        "ec.time.ccwidetime" => seen_at(params.f("forwardSteps") + params.f("backwardSteps") + 1.0, 6),
        "ec.time.ccforcemotionblur" => seen_at(params.f("motionBlurLevels"), 6),
        // Each sample lies between two pictures of the source, whose motion is a map more on the GPU.
        "ec.time.pixelmotionblur" => seen_at(params.f("shutterSamples") + 1.0, 7),
        _ if effects::plugin::plugin(id).is_some() => Held { cpu: PLUGIN, ..in_place },
        _ => SEVERAL.iter().find(|(.., ids)| ids.split(' ').any(|named| named == id)).map_or(in_place, |&(cpu, gpu, _)| Held {
            cpu,
            gpu: in_place.gpu.map(|_| gpu),
            ..in_place
        }),
    }
}

/// What a time effect holds that sees its layer at so many `times`: the picture at each, as it is fetched, as it is placed
/// and as the effect reads it, and the two buffers it adds them up in. Its kernels on the GPU work on copies of all of
/// those beside them, `on_the_gpu` buffers a time between the two. EffectCraft allows an effect no more than 256 times.
fn seen_at(times: f64, on_the_gpu: u64) -> Held {
    let times = times.round().clamp(1.0, 256.0) as u64;
    Held { margin: 0.0, cpu: times * 3 + 2, gpu: Some(times * on_the_gpu + 2) }
}

/// `buffer` with `margin` pixels more on every side, within what EffectCraft lets a buffer grow to.
fn grow(buffer: &mut Buf, margin: f64) {
    let (width, height) = size_of(buffer);
    let margin = buffer.img.effective_pad(effects::pad_within_budget(width, height, margin as u32));
    let side = |side: u32| side.saturating_add(margin.saturating_mul(2));
    *buffer = drawn_into((side(width), side(height)), buffer.offset.map(|before| before + f64::from(margin)), buffer.scale);
}

/// A buffer as EffectCraft has it, with no pixels in it: its size, where the point its effects count from lies in it, and
/// the scale it is drawn at.
fn drawn_into((width, height): (u32, u32), offset: [f64; 2], scale: f64) -> Buf {
    Buf { img: Image { width, height, data: Vec::new() }, offset, scale }
}

/// The pixels of a buffer.
fn pixels((width, height): (u32, u32)) -> u64 {
    u64::from(width).saturating_mul(u64::from(height))
}

/// The size of so many layer pixels at `scale`.
fn scaled((width, height): (u32, u32), scale: f64) -> (u32, u32) {
    let side = |pixels: u32| (f64::from(pixels) * scale).ceil() as u32;
    (side(width), side(height))
}

/// The size one buffer or one texture serves again for: a buffer goes by its pixels alone, and a texture is no use to one
/// that is turned on its side.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord)]
struct Area {
    pixels: u64,
    /// The width of a texture.
    width: u32,
}

impl From<u64> for Area {
    fn from(pixels: u64) -> Self {
        Self { pixels, width: 0 }
    }
}

impl From<(u32, u32)> for Area {
    fn from(size: (u32, u32)) -> Self {
        Self { pixels: pixels(size), width: size.0 }
    }
}

/// Buffers of one kind.
#[derive(Default)]
struct Buffers {
    /// How many of each size are held, and how many were at once at the most.
    sizes: BTreeMap<Area, (u64, u64)>,
    /// The pixels of all of them where each stays held once it was taken, for the next of its size.
    kept: u64,
    /// The pixels held in all, and the most there were at once.
    held: u64,
    most: u64,
}

impl Buffers {
    fn take(&mut self, size: impl Into<Area>, buffers: u64) {
        let size = size.into();
        let (now, most) = self.sizes.entry(size).or_default();
        *now = now.saturating_add(buffers);
        self.kept = self.kept.saturating_add(size.pixels.saturating_mul(now.saturating_sub(*most)));
        *most = (*most).max(*now);
        self.held = self.held.saturating_add(size.pixels.saturating_mul(buffers));
        self.most = self.most.max(self.held);
    }

    fn give(&mut self, size: impl Into<Area>, buffers: u64) {
        let size = size.into();
        if let Some((now, _)) = self.sizes.get_mut(&size) {
            *now = now.saturating_sub(buffers);
        }
        self.held = self.held.saturating_sub(size.pixels.saturating_mul(buffers));
    }

    /// What `others` are and were beside these.
    fn add(&mut self, others: &Self) {
        for (&size, &(held, most)) in &others.sizes {
            let (now, before) = self.sizes.entry(size).or_default();
            let at_once = now.saturating_add(most);
            self.kept = self.kept.saturating_add(size.pixels.saturating_mul(at_once.saturating_sub(*before)));
            *before = at_once.max(*before);
            *now = now.saturating_add(held);
        }
        self.most = self.most.max(self.held.saturating_add(others.most));
        self.held = self.held.saturating_add(others.held);
    }

    /// The pixels of those given back that are kept for the next of their size beside the most held at once, where no
    /// more than `within` are kept.
    fn spare(&self, within: u64) -> u64 {
        self.kept.saturating_sub(self.most).min(within)
    }

    /// What the next frame finds of them, all given back, where no more than `within` pixels are kept.
    fn left(&self, within: u64) -> Self {
        let mut left = Self::default();
        for (&size, &(_, most)) in &self.sizes {
            let buffers = most.min(within.saturating_sub(left.kept) / size.pixels.max(1));
            // A size there is no place for is forgotten, or a long export would have one more to look at on every frame.
            if buffers > 0 {
                left.kept = left.kept.saturating_add(size.pixels.saturating_mul(buffers));
                left.sizes.insert(size, (0, buffers));
            }
        }
        left
    }
}

/// What a frame holds, as the walk takes it and gives it back.
#[derive(Default)]
struct Ledger {
    /// The buffers of the app's memory that its allocator keeps when it is given them back ([`KEPT`]).
    kept: Buffers,
    /// The GPU's textures, and the buffers it is uploaded to and read back through.
    textures: Buffers,
    staged: Buffers,
    read_back: Buffers,
    /// The pixels held at once in the textures, the buffers uploaded through and those of the app's memory not kept, and
    /// the most there were.
    held: u64,
    most: u64,
}

impl Ledger {
    fn hold(&mut self, pixels: u64) {
        self.held = self.held.saturating_add(pixels);
        self.most = self.most.max(self.held);
    }

    fn release(&mut self, pixels: u64) {
        self.held = self.held.saturating_sub(pixels);
    }

    /// What another holds beside this one.
    fn add(&mut self, other: &Self) {
        self.kept.add(&other.kept);
        self.textures.add(&other.textures);
        self.staged.add(&other.staged);
        self.read_back.add(&other.read_back);
        self.most = self.most.max(self.held.saturating_add(other.most));
        self.held = self.held.saturating_add(other.held);
    }

    fn borrow(&mut self, size: Area, textures: u64) {
        self.textures.take(size, textures);
        self.hold(size.pixels.saturating_mul(textures));
    }

    fn give_back(&mut self, size: Area, textures: u64) {
        self.textures.give(size, textures);
        self.release(size.pixels.saturating_mul(textures));
    }

    /// A buffer to upload through, which its texture is made beside.
    fn stage(&mut self, size: u64, buffers: u64) {
        self.staged.take(size, buffers);
        self.hold(size.saturating_mul(buffers));
    }

    fn unstage(&mut self, size: u64, buffers: u64) {
        self.staged.give(size, buffers);
        self.release(size.saturating_mul(buffers));
    }
}

/// The layers of a composition as one frame shows them, in the order they are drawn, as far as their memory goes. What
/// they show in turn is walked already.
type Layers = Vec<Shown>;

/// A layer as one frame shows it.
struct Shown {
    in_3d: bool,
    drawn: Drawing,
}

/// How a layer gets onto the canvas.
enum Drawing {
    /// It adjusts what is below it, a canvas of this size, by these effects.
    Adjusts((u32, u32), Stack),
    Placed(Box<Placed>),
}

/// A layer that is placed onto the canvas.
struct Placed {
    /// The times it is drawn whole ([`Shutter::drawings`]), and how many of them have a size of their own.
    drawings: u64,
    sizes: u64,
    /// The pixels of the picture all of several drawings place.
    picture: u64,
    /// Whether it is drawn onto a canvas of its own first, which takes the matte or the blending before the composition
    /// does.
    apart: bool,
    source: Source,
    matte: Option<Buffer>,
}

/// What a layer that is placed has to place.
enum Source {
    /// The layers of the composition it shows, drawn straight onto the canvas it is on, if it shows any.
    Collapsed(Option<Box<Walked>>),
    /// A buffer of its own, and whether that is drawn at every sample of the layer's motion.
    Buffer(Buffer, bool),
}

/// The buffer a layer is drawn from.
struct Buffer {
    /// The pictures averaged into it ([`Shutter::pictures`]) and the pixels of each.
    pictures: u64,
    picture: u64,
    /// The buffers its styles hold.
    styled: u64,
    /// The composition the layer shows.
    nested: Option<Rc<Nested>>,
    /// Its size before the layer's effects.
    size: (u32, u32),
    stack: Stack,
    /// Whether what its effects make of it is another than a frame earlier. No cache keeps that, and the GPU's compositor draws
    /// the layer from where they left it, but for one in a 3D scene (`crates/gpu/src/walk.rs`, `draw_resident_fx`).
    changes: bool,
    /// Whether the GPU does so in vain first: of a layer that is drawn apart, one of whose effects declines it, nothing is kept
    /// there. What is done to it instead was measured to take no more than of one that is not drawn apart.
    tried: bool,
    names: Names,
    /// The pixels of a text or a shape that stands still and has no effects, which is counted at the size of its composition.
    painted: Option<u64>,
}

/// What the caches know the buffers of a layer by, where they keep them.
#[derive(Clone, Copy, Default)]
struct Names {
    /// The picture of some footage that it is made from, and the pixels of that.
    read: Option<(Name, u64)>,
    /// What its effects leave, with its styles.
    left: Option<Name>,
}

/// What the caches know a buffer by: however many frames show one of that name, they have it once.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Name {
    /// A layer that is finished, by the key EffectCraft has for it.
    Layer(u64),
    /// The picture of some footage at a time in it, which every layer that shows it has from the footage's own cache.
    Picture(ItemId, Tick),
}

/// What is seen of a layer where it is drawn from a buffer.
#[derive(Clone, Copy, PartialEq)]
enum Seen {
    /// All of it: its source, its effects and its styles.
    Whole,
    /// Its source with its effects, or without, as an effect of another layer reads it.
    Read { effects: bool },
}

/// The composition a layer shows, flattened onto a canvas of its own.
struct Nested {
    canvas: Area,
    /// Whether nothing is drawn onto it: the GPU's compositor has the clear one of its size for all of those.
    blank: bool,
    walked: Walked,
}

/// What a composition came to as it was walked by itself: as the CPU's compositor draws it and, for a job on the GPU, as that
/// one does.
struct Walked {
    on_the_cpu: Walk,
    on_the_gpu: Option<[Walk; 2]>,
}

/// What a composition is drawn onto.
#[derive(Clone, Copy)]
struct Onto {
    canvas: Area,
    /// Whether the GPU has it where the job renders there: its compositor draws some compositions on the CPU too.
    resident: bool,
    /// How many compositions deep the one drawn is nested in the frame's.
    depth: usize,
}

/// All that tells what one layer of a frame shows of a composition from what another does.
#[derive(PartialEq, Eq, Hash)]
struct Showing {
    item: ItemId,
    at: Tick,
    /// The scale it is drawn at.
    scale: u64,
    resident: bool,
    depth: usize,
    /// How its frames are blended.
    blend: u8,
    /// The values its layer gives it, in the words EffectCraft has them in.
    values: String,
}

/// What an export is refused with that has a frame of more than [`READ_A_FRAME`] layers.
fn too_many() -> String {
    format!("a frame shows more than {READ_A_FRAME} layers through the compositions nested in it and what effects read, which are more than can be counted")
}

/// Whoever waits for the count, who is asked at every layer whether it goes on.
struct Asked<'g> {
    goes_on: RefCell<&'g mut dyn FnMut() -> Result<(), String>>,
    /// The layers read of the frame so far.
    read: Cell<u64>,
    /// Why the count ended before it was done, if it did.
    ended: RefCell<Option<String>>,
}

impl<'g> Asked<'g> {
    fn new(goes_on: &'g mut dyn FnMut() -> Result<(), String>) -> Self {
        Self { goes_on: RefCell::new(goes_on), read: Cell::new(0), ended: RefCell::default() }
    }

    /// Whether another layer is to be read.
    fn another(&self) -> bool {
        let mut ended = self.ended.borrow_mut();
        if ended.is_none() {
            let read = self.read.get().saturating_add(1);
            self.read.set(read);
            *ended = if read > READ_A_FRAME { Some(too_many()) } else { (self.goes_on.borrow_mut())().err() };
        }
        ended.is_none()
    }

    /// Another frame begins, unless the count has ended.
    fn next(&self) -> Result<(), String> {
        self.read.set(0);
        self.another();
        self.ended.borrow().clone().map_or(Ok(()), Err)
    }
}

/// The shutter the layers of a composition are blurred by.
struct Shutter<'s> {
    /// The composition it is set in: the one drawn or, for one that is collapsed, the outermost it is collapsed into.
    comp: &'s Comp,
    /// Whether the composition drawn has motion blur on.
    on: bool,
    /// Where the composition drawn stands in the one it is collapsed into as the frame has it, if it is.
    collapsed: Option<Mat3>,
    /// So many seconds after the frame, the time the composition drawn shows and where it stands in the one the shutter is
    /// set in. EffectCraft reads the layers it is collapsed through with the property overrides of the context it asks
    /// with.
    at: &'s dyn Fn(f64, &EvalCtx) -> (Mat3, Tick),
    /// The same at so many moments of the open shutter, for all the layers that ask.
    moments: RefCell<HashMap<u32, Rc<[(Mat3, Tick)]>>>,
}

impl<'s> Shutter<'s> {
    fn new(comp: &'s Comp, on: bool, collapsed: Option<Mat3>, at: &'s dyn Fn(f64, &EvalCtx) -> (Mat3, Tick)) -> Self {
        Self { comp, on, collapsed, at, moments: RefCell::default() }
    }

    /// Whether motion blur is on in `comp`, drawn as a layer of the composition this shutter is of.
    fn on_within(&self, renderer: &Renderer, comp: &Comp) -> bool {
        if renderer.opts.nested_switches { self.on } else { renderer.opts.motion_blur && comp.enable_motion_blur }
    }

    /// The samples a blurred layer has at the least.
    fn samples(&self, renderer: &Renderer) -> u32 {
        if renderer.opts.draft { 4 } else { self.comp.motion_blur_samples.clamp(2, 64) }
    }

    /// `count` moments, two at the least, from the shutter's opening to its closing. `ctx` is of the composition drawn.
    fn moments(&self, count: u32, ctx: &EvalCtx) -> Rc<[(Mat3, Tick)]> {
        let (angle, phase) = (self.comp.shutter_angle / 360.0, self.comp.shutter_phase / 360.0);
        let frame = self.comp.frame_duration().seconds();
        let moment = |sample: u32| (self.at)((phase + angle * (f64::from(sample) / f64::from(count - 1))) * frame, ctx);
        Rc::clone(self.moments.borrow_mut().entry(count).or_insert_with(|| (0..count).map(moment).collect()))
    }

    /// The pictures of a text or a shape that are averaged into the one it is drawn from, all held at once. None where
    /// it shows the same while the shutter is open, which EffectCraft tells by the first sample, the middle one and the
    /// last.
    fn pictures(&self, visit: &Visit) -> u64 {
        if !(visit.content.is_some() && self.on && visit.layer.switches.motion_blur) {
            return 0;
        }
        let samples = self.samples(visit.renderer);
        let moments = self.moments(samples, visit.ctx);
        let mut times = [0, samples / 2, samples - 1].into_iter().filter_map(|sample| moments.get(sample as usize)).map(|moment| moment.1);
        let changes = times.next().is_some_and(|first| visit.changes(first, times));
        if changes { u64::from(samples) } else { 0 }
    }

    /// The times a layer is drawn whole where its own motion and that of the composition it is collapsed into are averaged
    /// together, as EffectCraft does with a shape that has effects. Once for any other. And how many of those times it is of
    /// a size of its own: its buffer has another for every pixel its own motion takes it on.
    fn drawings(&self, visit: &Visit) -> (u64, u64) {
        let Visit { renderer, ctx, layer, .. } = *visit;
        let blurred = self.on && layer.switches.motion_blur && self.comp.shutter_angle > 0.0;
        if !(self.collapsed.is_some() && blurred && ctx.effects_in_comp(layer)) {
            return (1, 1);
        }
        let outer = |moment: &(Mat3, Tick)| moment.0;
        let own = |moment: &(Mat3, Tick)| ctx.at(moment.1).layer_to_comp(layer).0;
        let least = self.samples(renderer);
        let probed = self.moments(least.max(PROBES), ctx);
        // Not `own` first: `outer` is known already for all the layers of the composition but one.
        if !(differ(probed.iter().map(outer)) && differ(probed.iter().map(own))) {
            return (1, 1);
        }
        // There is a sample a pixel for the longest of the ways EffectCraft measures: the two motions' together, each one's, and
        // the layer's own as every scale and turn its composition has meanwhile would have it. No one of them bounds the
        // others: in a composition that is shown small, the layer's own is the longest.
        let places: Vec<(Mat3, Mat3)> = self.moments(PROBES, ctx).iter().map(|moment| (outer(moment), own(moment))).collect();
        let way = |place: &dyn Fn(&(Mat3, Mat3)) -> Mat3| farthest(visit.painted(), places.iter().map(place));
        let alone = way(&|(_, own)| *own);
        let sizes = |samples: u64| (samples, samples.min(((alone * renderer.opts.scale).ceil() as u64).saturating_add(1)));
        if renderer.opts.draft {
            return sizes(u64::from(least));
        }
        let mut longest = way(&|(outer, own)| *outer * *own).max(way(&|(outer, _)| *outer)).max(alone);
        let mut before = None;
        for (outer, _) in &places {
            let [[a, b, _], [c, d, _], last] = outer.0;
            // Where it only moves, the way is as long.
            if before.replace((a, b, c, d, last)) != Some((a, b, c, d, last)) {
                longest = longest.max(way(&|(_, own)| *outer * *own));
            }
        }
        sizes(adaptive_samples(longest * renderer.opts.scale, self.comp.motion_blur_samples, self.comp.motion_blur_adaptive_limit) as u64)
    }
}

/// Whether any of `places` is another than the first.
fn differ(mut places: impl Iterator<Item = Mat3>) -> bool {
    places.next().is_some_and(|first| places.any(|place| place != first))
}

/// The corners of `picture` and its middle, in the layer it is of.
fn points_of(picture: &Buf) -> [Vec2; 5] {
    let (width, height) = (f64::from(picture.img.width), f64::from(picture.img.height));
    let [left, top] = picture.offset;
    [(0.0, 0.0), (width, 0.0), (0.0, height), (width, height), (width * 0.5, height * 0.5)]
        .map(|(x, y)| vec2((x - left) / picture.scale, (y - top) / picture.scale))
}

/// The longest way a corner of `picture` or its middle goes through `places`, one after the other.
fn farthest(picture: &Buf, places: impl Iterator<Item = Mat3>) -> f64 {
    let points = points_of(picture);
    let (mut ways, mut before) = ([0.0; 5], None);
    for place in places {
        let now = points.map(|point| place.apply(point));
        for ((way, from), to) in ways.iter_mut().zip(before.unwrap_or(now)).zip(now) {
            *way += (to.x - from.x).hypot(to.y - from.y);
        }
        before = Some(now);
    }
    ways.into_iter().fold(0.0, f64::max)
}

/// What a text or a shape is made of, as far as a time can change it.
#[derive(Default)]
struct Content<'a> {
    /// The properties whose values may change, where nothing else about it does but its place.
    animated: Option<Vec<&'a Property>>,
    /// The bounds of what it paints, once they are known, where no value changes.
    bounds: OnceCell<[f64; 4]>,
    /// The scale it was last drawn at, and the size it stood at then ([`Visit::scale`]).
    scale: Cell<Option<([u64; 5], f64)>>,
}

impl<'a> Content<'a> {
    /// `layer`'s, read as EffectCraft's cache key of a layer reads it: every value but those of its transform and its
    /// styles, which are applied to what it shows.
    fn of(layer: &'a Layer) -> Self {
        let mut animated = Vec::new();
        let blurred = layer.masks().is_some_and(PropGroup::any_animated);
        let told = !layer.switches.adjustment
            && !blurred
            && layer.props.children.iter().all(|child| match child {
                Node::Group(group) if group.match_id != "transform" && group.match_id != STYLE_GROUP => told_by_values(group, &mut animated),
                _ => true,
            });
        Self { animated: told.then_some(animated), ..Self::default() }
    }
}

/// Whether the values in `group` tell all that a time changes about it. Those that may change are added to `animated`.
fn told_by_values<'a>(group: &'a PropGroup, animated: &mut Vec<&'a Property>) -> bool {
    let by_itself = match &group.kind {
        GroupKind::Effect { effect } => !reads_values_alone(effect),
        _ => ["wiggle", "wiggler", "wigglySelector", "expressionSelector"].contains(&group.match_id.as_str()),
    };
    !by_itself
        && group.children.iter().all(|child| match child {
            Node::Prop(prop) => {
                let changes = !prop.keys.is_empty() || prop.has_expression();
                if changes {
                    animated.push(prop);
                }
                // Another layer, which has values of its own.
                !matches!(prop.value, Value::Layer(other) if changes || other.is_some())
            }
            Node::Group(group) => told_by_values(group, animated),
        })
}

/// Whether the effect `id` makes the same of a layer at every time its own values are the same: it reads no clock, no
/// other frame, and neither the camera nor the lights. What a plugin's effect reads is its own affair.
fn reads_values_alone(id: &str) -> bool {
    let apart = id == effects::paint::ID || effects::READS_COMP_SCENE.contains(&id);
    id.starts_with("ec.") && !apart && !effects::is_time_dependent(id)
}

/// A layer as it is read for one frame.
struct Visit<'v, 'a> {
    renderer: &'v Renderer<'a>,
    ctx: &'v EvalCtx<'a>,
    layer: &'v Layer,
    /// What a text or a shape is made of. No other layer has any.
    content: Option<Rc<Content<'v>>>,
    /// Where its composition stands in the one that is collapsed into, if it is.
    collapsed: Option<Mat3>,
    painted: OnceCell<Buf>,
}

impl Visit<'_, '_> {
    /// Whether a text or a shape shows something else at one of the `later` times than at the `first`, but for where it is
    /// placed. EffectCraft tells by its cache key, which has every property of the layer in it. What a time can change of
    /// that is compared here alone, and only a layer that may change by more than its values is asked the key of.
    fn changes(&self, first: Tick, mut later: impl Iterator<Item = Tick>) -> bool {
        let layer = self.layer;
        let animated = self.content.as_ref().and_then(|content| content.animated.as_ref());
        let Some(animated) = animated.filter(|_| self.ctx.property_overrides.is_empty()) else {
            let key = |at: Tick| cache::layer_key(&self.ctx.at(at), layer, 1.0, false, false);
            let shown = key(first);
            return shown.is_some() && later.any(|at| key(at) != shown);
        };
        // A shape that has effects is placed before them, so its key has its place.
        let placed = self.ctx.effects_in_comp(layer);
        let shown = |at: Tick| {
            let ctx = self.ctx.at(at);
            let place = placed.then(|| ctx.world_matrix(layer).0.map(|row| row.map(f64::to_bits)));
            // In the words the key has them in, which tell a zero from a negative one.
            (place, animated.iter().map(|prop| format!("{:?}", ctx.value(layer, prop))).collect::<Vec<_>>())
        };
        let before = shown(first);
        later.any(|at| shown(at) != before)
    }

    /// What the layer is made of where that is the same at every time.
    fn still(&self) -> Option<&Content<'_>> {
        let still = |content: &&Rc<Content>| content.animated.as_ref().is_some_and(Vec::is_empty) && self.ctx.property_overrides.is_empty();
        self.content.as_ref().filter(still).map(|content| &**content)
    }

    /// The scale a text or a shape is drawn at. EffectCraft lays all of it out to tell, and goes by how large it stands on
    /// the canvas but, of a 2D layer, not by where. So one that is the same at every time is asked for again only once it
    /// stands at another size.
    fn scale(&self) -> f64 {
        let read = || self.renderer.raster_scale(self.ctx, self.layer);
        let Some(content) = self.still().filter(|_| !self.layer.is_3d()) else { return read() };
        let place = self.ctx.layer_to_comp(self.layer).0;
        let place = self.collapsed.map_or(place, |outer| outer * place);
        if !place.is_affine() {
            return read();
        }
        let [[a, b, _], [c, d, _], _] = place.0;
        let size = [a, b, c, d, self.renderer.opts.scale].map(f64::to_bits);
        let scale = content.scale.get().filter(|(before, _)| *before == size).map_or_else(read, |(_, scale)| scale);
        content.scale.set(Some((size, scale)));
        scale
    }

    /// What a text or a shape paints, as the buffer it is drawn into before it is placed, with no pixels in it.
    fn painted(&self) -> &Buf {
        self.painted.get_or_init(|| {
            let read = || content_bounds(self.ctx, self.layer).unwrap_or_default();
            let [left, top, right, bottom] = self.still().map_or_else(read, |content| *content.bounds.get_or_init(read));
            let scale = self.scale();
            // What its edges are smoothed over is within its buffer.
            let smoothed = if matches!(self.layer.source, LayerSource::Text) { 2.0 } else { 1.0 };
            let side = |from: f64, to: f64| (((to - from + smoothed * 2.0) * scale).ceil().max(0.0) as u32).saturating_add(EDGES);
            let start = |from: f64| f64::from(EDGES) / 2.0 - (from - smoothed) * scale;
            let img = Image { width: side(left, right), height: side(top, bottom), data: Vec::new() };
            Buf { img, offset: [start(left), start(top)], scale }
        })
    }

    /// The size and the scale EffectCraft has the picture of the layer's source at, and none where it has no picture.
    fn source(&self) -> Option<((u32, u32), f64)> {
        let Self { renderer, ctx, layer, .. } = *self;
        let (source, scale) = (ctx.source_size(layer), renderer.opts.scale);
        let at = |scale| Some((scaled(source, scale), scale));
        if source.0 == 0 {
            return at(scale);
        }
        // A proxy is read in the place of what it is of, where the job uses that, and keeps its own size where it is the smaller.
        let read = match layer.source {
            // It is all of one colour, so one that is too large is made smaller.
            LayerSource::Solid { .. } => return at(scale.min((PLACED / pixels(source) as f64).sqrt())),
            LayerSource::Comp { item } => {
                let comp = renderer.project.comp(item)?;
                if renderer.project.comp_contains(item, ctx.comp_id) || !comp.covers(ctx.nested_time(layer)) {
                    return None;
                }
                let Some(proxy) = renderer.proxy_for(item) else {
                    // One that keeps its resolution is as large in a smaller export.
                    return at(if comp.preserve_resolution { scale.max(1.0) } else { scale });
                };
                proxy
            }
            LayerSource::Footage { item } => {
                let item = ctx.media_item(layer, item);
                let ItemKind::Footage(footage) = &renderer.project.item(item)?.kind else { return at(scale) };
                if !footage.missing && continuously_rasterised(layer, footage) {
                    // As large as it stands on the canvas, whatever size it says it has.
                    let scale = renderer.raster_scale(ctx, layer);
                    let (width, height) = scaled(source, scale);
                    let drawn = (width.min(VECTOR_SIDE), height.min(VECTOR_SIDE));
                    if pixels(drawn) <= VECTOR {
                        return Some((drawn, scale));
                    }
                }
                renderer.proxy_for(item).unwrap_or(footage)
            }
            _ => return at(scale),
        };
        let own = (read.width, read.height);
        let most = match read.kind {
            _ if is_vector_footage(read) => VECTOR,
            FootageKind::Still | FootageKind::Sequence => READ,
            _ => u64::MAX,
        };
        if read.missing || pixels(own) > most {
            None
        } else if scale < REDUCED && own.0 >= source.0 {
            at(scale)
        } else {
            Some((own, f64::from(own.0) / f64::from(source.0)))
        }
    }

    /// The buffer a layer is drawn into before its effects, as they have it, and none where there is nothing to draw. A text
    /// or a shape with effects or styles counts at what it paints, and one without at the composition's size, the plain
    /// frame's, so that nothing is laid out for it.
    fn drawn_at(&self, styled: bool, shutter: &Shutter) -> Option<Buf> {
        let Self { ctx, layer, .. } = *self;
        let (source, scale) = self.source()?;
        if source.0 > 0 {
            return Some(drawn_into(source, [0.0; 2], scale));
        }
        let effects = layer.switches.effects && layer.effects().is_some_and(|effects| effects.groups().any(|effect| effect.enabled));
        if !(effects || styled) {
            return Some(drawn_into(scaled((ctx.comp.width, ctx.comp.height), scale), [0.0; 2], scale));
        }
        if ctx.effects_in_comp(layer) {
            return Some(self.placed(shutter));
        }
        let picture = self.painted();
        let mut drawn = drawn_into(size_of(picture), picture.offset, picture.scale);
        drawn.rebase(ctx.effect_bounds(layer).1);
        Some(drawn)
    }

    /// The buffer a shape is placed into for its effects: where it stands in the composition, all the way it goes while the
    /// shutter is open. So it is of another size on every frame of a shape that moves.
    fn placed(&self, shutter: &Shutter) -> Buf {
        let Self { renderer, ctx, layer, .. } = *self;
        let points = points_of(self.painted());
        let bounds = |places: &mut dyn Iterator<Item = Mat3>| {
            places.fold([f64::INFINITY, f64::INFINITY, f64::NEG_INFINITY, f64::NEG_INFINITY], |bounds, place| {
                points
                    .map(|point| place.apply(point))
                    .iter()
                    .fold(bounds, |[left, top, right, bottom], at| [left.min(at.x), top.min(at.y), right.max(at.x), bottom.max(at.y)])
            })
        };
        let place = |ctx: &EvalCtx| ctx.layer_to_comp(layer).0;
        let [left, top, right, bottom] = if shutter.on && layer.switches.motion_blur {
            let moments = shutter.moments(shutter.samples(renderer).max(PROBES), ctx);
            bounds(&mut moments.iter().map(|moment| place(&ctx.at(moment.1))))
        } else {
            bounds(&mut std::iter::once(place(ctx)))
        };
        // It is drawn no larger than has room for the composition beside it, whether an effect needs that or not.
        let [across, down] = ctx.effect_bounds(layer).0;
        let (width, height) = (right.max(across) - left.min(0.0), bottom.max(down) - top.min(0.0));
        let fit = renderer.opts.scale.min(PLACED_SIDE / width).min(PLACED_SIDE / height);
        let scale = fit * (PLACED / (width * height * fit * fit)).sqrt().min(1.0);
        if !(scale.is_finite() && scale > 0.0) {
            return drawn_into((1, 1), [0.0; 2], renderer.opts.scale);
        }
        // On the composition's own pixels, in EffectCraft's own steps: another way to round may be a pixel less.
        let [first, last] = [|from: f64, scale: f64| (from * scale).floor() / scale, |to: f64, scale: f64| (to * scale).ceil() / scale];
        let side = |from: f64, to: f64| (((last(to, scale) - first(from, scale)) * scale).ceil().max(0.0) as u32).saturating_add(EDGES);
        let start = |from: f64| f64::from(EDGES) / 2.0 - first(from, scale) * scale;
        drawn_into((side(left, right), side(top, bottom)), [start(left), start(top)], scale)
    }

    /// The picture of its footage that the layer is made from, if it is, with the pixels it takes.
    fn read(&self) -> Option<(Name, u64)> {
        let Self { renderer, ctx, layer, .. } = *self;
        let LayerSource::Footage { item } = layer.source else { return None };
        let item = ctx.media_item(layer, item);
        let ItemKind::Footage(footage) = &renderer.project.item(item)?.kind else { return None };
        if continuously_rasterised(layer, footage) {
            return None;
        }
        let read = renderer.proxy_for(item).unwrap_or(footage);
        let at = if read.kind == FootageKind::Still { Tick::ZERO } else { ctx.source_time(layer) };
        // EffectCraft keeps some frames of a movie in a byte a channel, but not of one whose file has ten bits, as a phone's camera records
        // them. The project does not say how many a file has.
        Some((Name::Picture(item, at), pixels(self.source()?.0)))
    }

    /// What the caches know the layer by after its effects, with its styles where it is `styled`.
    fn left(&self, shutter: &Shutter, styled: bool) -> Option<Name> {
        let Self { renderer, ctx, layer, .. } = *self;
        let scale = if self.content.is_some() { self.scale() } else { renderer.raster_scale(ctx, layer) };
        let key = cache::layer_key(ctx, layer, scale, renderer.opts.draft, shutter.on && layer.switches.motion_blur)?;
        Some(Name::Layer(if styled { cache::styles_key(ctx, layer, key) } else { key }))
    }

    /// Whether the layer stands elsewhere a frame later.
    fn moves(&self) -> bool {
        let later = self.ctx.at(self.ctx.time + self.ctx.comp.frame_rate.frame_duration());
        self.ctx.layer_to_comp(self.layer).0 != later.layer_to_comp(self.layer).0
    }
}

/// Adds `what` to those `kept`, which begin anew once there are [`STILL`].
fn remember<K: Eq + Hash, V: ?Sized>(kept: &mut HashMap<K, Rc<V>>, key: K, what: &Rc<V>) {
    if kept.len() >= STILL {
        kept.clear();
    }
    kept.insert(key, Rc::clone(what));
}

/// Reads what the frames of a job show, and keeps what is the same on every one of them.
struct Reader<'a, 'g> {
    project: &'a Project,
    asked: &'g Asked<'g>,
    /// How a job is walked on its own compositor.
    terms: Terms,
    /// What the frame has shown of each composition so far.
    shown: HashMap<Showing, Rc<Nested>>,
    /// The layers that effects have read of it so far.
    read: HashMap<Seeing, Rc<Other>>,
    /// What the texts and the shapes are made of.
    contents: HashMap<(ItemId, LayerId), Rc<Content<'a>>>,
    /// What the effects of a layer hold where nothing about them is animated, by the layer, the size of the buffer it is
    /// drawn into, where the effects count from in that, and the scale.
    still: HashMap<(ItemId, LayerId, (u32, u32), [u64; 3]), Steps>,
}

impl<'a, 'g> Reader<'a, 'g> {
    fn new(project: &'a Project, asked: &'g Asked<'g>, terms: Terms) -> Self {
        Self { project, asked, terms, shown: HashMap::new(), read: HashMap::new(), contents: HashMap::new(), still: HashMap::new() }
    }

    /// What the frame at `ctx` shows of the composition a job renders.
    fn frame(&mut self, renderer: &Renderer<'a>, ctx: &EvalCtx<'a>) -> Layers {
        let on = renderer.opts.motion_blur && ctx.comp.enable_motion_blur;
        let onto = Onto { canvas: self.terms.frame, resident: self.terms.on_the_gpu, depth: 0 };
        self.shown.clear();
        self.read.clear();
        self.composition(renderer, ctx, &Shutter::new(ctx.comp, on, None, &|later, _| (Mat3::IDENTITY, ctx.time + Tick::from_seconds_f64(later))), onto)
    }

    fn composition<'c>(&mut self, renderer: &Renderer<'c>, ctx: &EvalCtx<'c>, shutter: &Shutter, onto: Onto) -> Layers {
        let asked = self.asked;
        let shown = |layer: &'c Layer| self.layer(renderer, ctx, layer, shutter, onto).map(|drawn| Shown { in_3d: layer.is_3d(), drawn });
        renderer.visible_layers(ctx).into_iter().take_while(|_| asked.another()).filter_map(shown).collect()
    }

    /// What `walk` takes, by itself, of a composition that is drawn onto a canvas the GPU has or, if it is not `resident`,
    /// the app's memory.
    fn walked(&self, resident: bool, walk: impl Fn(&mut Walk)) -> Walked {
        let by = |mut walked: Walk| {
            walk(&mut walked);
            walked
        };
        Walked { on_the_cpu: by(Walk::new(self.terms.on_the_cpu())), on_the_gpu: Terms { resident, ..self.terms }.on_the_gpu().map(|walks| walks.map(by)) }
    }

    fn visit<'v, 'c>(&mut self, renderer: &'v Renderer<'c>, ctx: &'v EvalCtx<'c>, layer: &'v Layer, collapsed: Option<Mat3>) -> Visit<'v, 'c>
    where
        'a: 'v,
    {
        let project = self.project;
        let content = matches!(layer.source, LayerSource::Text | LayerSource::Shape).then(|| {
            let of = || project.comp(ctx.comp_id).and_then(|comp| comp.layer(layer.id)).map(Content::of);
            let content = self.contents.entry((ctx.comp_id, layer.id)).or_insert_with(|| Rc::new(of().unwrap_or_default()));
            Rc::clone(content) as Rc<Content<'v>>
        });
        Visit { renderer, ctx, layer, content, collapsed, painted: OnceCell::new() }
    }

    /// How `layer` gets onto the canvas, if it has anything to place there.
    fn layer<'c>(&mut self, renderer: &Renderer<'c>, ctx: &EvalCtx<'c>, layer: &'c Layer, shutter: &Shutter, onto: Onto) -> Option<Drawing> {
        if layer.switches.adjustment {
            let size = scaled((ctx.comp.width, ctx.comp.height), renderer.opts.scale);
            let drawn = drawn_into(size, [0.0; 2], renderer.opts.scale);
            return Some(Drawing::Adjusts(size, self.stack(renderer, ctx, layer, drawn, shutter, onto)));
        }
        let visit = self.visit(renderer, ctx, layer, shutter.collapsed);
        let matte = renderer.track_matte(ctx, layer).map(|(matte, _)| matte);
        let apart = matte.is_some() || layer.preserve_transparency;
        let (drawings, sizes) = shutter.drawings(&visit);
        let picture = if drawings > 1 { pixels(size_of(visit.painted())) } else { 0 };
        let (source, apart) = if let Some(collapsed) = renderer.collapsed(ctx, layer).filter(|_| onto.depth <= MAX_COLLAPSE_DEPTH) {
            let layers = self.collapsed(renderer, ctx, layer, &collapsed, shutter, onto);
            let walked = layers.map(|layers| Box::new(self.walked(onto.resident, |walk| walk.composition(&layers, onto.canvas, false))));
            (Source::Collapsed(walked), apart || layer.blend_mode != BlendMode::Normal)
        } else {
            let blurred = drawings == 1 && shutter.on && layer.switches.motion_blur && visit.moves();
            let buffer = self.buffer(&visit, layer, Seen::Whole, shutter, onto)?;
            // Of a layer without effects the caches keep the picture itself.
            let steps = &buffer.stack.steps;
            let changes = self.terms.on_the_gpu && !steps.is_empty() && !layer.is_3d() && !renderer.layer_is_static(ctx, layer);
            let tried = changes && apart && steps.iter().any(Step::crosses) && !steps.iter().any(Step::is_the_cpus);
            (Source::Buffer(Buffer { changes, tried, ..buffer }, blurred), apart)
        };
        let matte = matte.and_then(|matte| {
            let visit = self.visit(renderer, ctx, matte, shutter.collapsed);
            self.buffer(&visit, matte, Seen::Whole, shutter, onto)
        });
        Some(Drawing::Placed(Box::new(Placed { drawings, sizes, picture, apart, source, matte })))
    }

    /// The layers of the composition that `layer` shows `collapsed`, drawn onto what the layer itself is.
    fn collapsed<'c>(
        &mut self,
        renderer: &Renderer<'c>,
        ctx: &EvalCtx<'c>,
        layer: &'c Layer,
        collapsed: &Collapsed,
        shutter: &Shutter,
        onto: Onto,
    ) -> Option<Layers> {
        let (inner, within) = renderer.collapse_into(ctx, layer, collapsed, 1.0)?;
        let blurred = shutter.on && layer.switches.motion_blur;
        let place = ctx.layer_to_comp(layer).0;
        let stands = shutter.collapsed.map_or(place, |outer| outer * place);
        let at = |later: f64, read: &EvalCtx| {
            let (outer, time) = (shutter.at)(later, read);
            let then = EvalCtx { time, property_overrides: read.property_overrides, media_overrides: read.media_overrides, ..*ctx };
            let place = if blurred { then } else { then.at(ctx.time) }.layer_to_comp(layer).0;
            (outer * place, then.nested_time(layer))
        };
        let shutter = Shutter::new(shutter.comp, shutter.on_within(renderer, within.comp), Some(stands), &at);
        Some(self.composition(&inner, &within, &shutter, Onto { depth: onto.depth + 1, ..onto }))
    }

    /// The buffer of the `layer` that `visit` is of, as far as it is `seen`, if it has one.
    fn buffer<'c>(&mut self, visit: &Visit<'_, 'c>, layer: &'c Layer, seen: Seen, shutter: &Shutter, onto: Onto) -> Option<Buffer> {
        let Visit { renderer, ctx, .. } = *visit;
        let pictures = shutter.pictures(visit);
        let picture = if pictures > 0 { pixels(size_of(visit.painted())) } else { 0 };
        let styled = if seen == Seen::Whole && styles::active(ctx, layer) {
            STYLED + layer.layer_styles().map_or(0, |styles| styles.groups().filter(|style| style.enabled).count() as u64).min(STYLES)
        } else {
            0
        };
        let drawn = visit.drawn_at(styled > 0, shutter)?;
        let size = size_of(&drawn);
        let nested = match layer.source {
            LayerSource::Comp { item } if renderer.proxy_for(item).is_none() => Some(self.nested(visit, layer, item, &drawn, shutter, onto)),
            _ => None,
        };
        let stack = if seen == (Seen::Read { effects: false }) { Stack::default() } else { self.stack(renderer, ctx, layer, drawn, shutter, onto) };
        let names = Names { read: visit.read(), left: visit.left(shutter, styled > 0) };
        let painted = visit.still().filter(|_| styled == 0 && stack.steps.is_empty()).map(|_| pixels(size_of(visit.painted())));
        Some(Buffer { pictures, picture, styled, nested, size, stack, changes: false, tried: false, names, painted })
    }

    /// The effects of a layer that is `drawn` into such a buffer, with the other layers they read. One that reads its own layer
    /// sees none of its effects.
    fn stack<'c>(&mut self, renderer: &Renderer<'c>, ctx: &EvalCtx<'c>, layer: &'c Layer, drawn: Buf, shutter: &Shutter, onto: Onto) -> Stack {
        let steps = self.steps(ctx, layer, drawn);
        let mut read = Vec::new();
        for (by, &(other, effects)) in steps.iter().enumerate().flat_map(|(by, step)| step.reads.iter().map(move |other| (by, other))) {
            let other = ctx.layer(other).filter(|other| onto.depth <= READ_DEEPEST && !(effects && other.id == layer.id));
            read.extend(other.and_then(|other| self.other(renderer, ctx, other, effects, shutter, onto)).map(|(other, again)| Read { by, other, again }));
        }
        Stack { steps, read }
    }

    /// The layer `other` as an effect of another reads it, with its own `effects` or without, and whether the caches have it already.
    /// EffectCraft draws it on the CPU, as it does one that stands still.
    fn other<'c>(
        &mut self,
        renderer: &Renderer<'c>,
        ctx: &EvalCtx<'c>,
        other: &'c Layer,
        effects: bool,
        shutter: &Shutter,
        onto: Onto,
    ) -> Option<(Rc<Other>, bool)> {
        let onto = Onto { resident: false, depth: onto.depth + 1, ..onto };
        let seeing = (ctx.comp_id, other.id, effects, ctx.time, renderer.opts.scale.to_bits(), onto.depth, shutter.on);
        // With values its composition is given it may be another each time.
        let alike = ctx.property_overrides.is_empty();
        if let Some(before) = self.read.get(&seeing).filter(|_| alike) {
            return Some((Rc::clone(before), true));
        }
        if !self.asked.another() {
            return None;
        }
        let visit = self.visit(renderer, ctx, other, None);
        let buffer = self.buffer(&visit, other, Seen::Read { effects }, shutter, onto)?;
        let size = buffer.stack.steps.last().map_or(buffer.size, |last| last.after);
        let other = Rc::new(Other { size, walked: self.walked(false, |walk| walk.handed_out(&buffer)) });
        if alike {
            remember(&mut self.read, seeing, &other);
        }
        Some((other, false))
    }

    /// The composition `item` as `layer` shows it on what that is drawn `onto`: `drawn` into such a buffer, at its scale.
    fn nested<'c>(&mut self, visit: &Visit<'_, 'c>, layer: &'c Layer, item: ItemId, drawn: &Buf, shutter: &Shutter, onto: Onto) -> Rc<Nested> {
        let Visit { renderer, ctx, .. } = *visit;
        let comp = renderer.project.comp(item);
        let on = comp.is_some_and(|comp| shutter.on_within(renderer, comp));
        // The GPU's compositor has what it cannot draw in one go drawn on the CPU: a composition of more than one frame or with
        // values its layer gives it, and one its layer has masks or styles for.
        let alone = renderer.precomp_source(ctx, layer).map(|(inner, ..)| inner);
        let values = if alone.is_some() { Vec::new() } else { essential_overrides(ctx, layer) };
        let blend = if alone.is_none() && ctx.comp.enable_frame_blending { layer.switches.frame_blend } else { FrameBlend::Off };
        let masked = layer.masks().is_some_and(|masks| !masks.children.is_empty()) || styles::active(ctx, layer);
        let onto = Onto { canvas: size_of(drawn).into(), resident: onto.resident && alone.is_some() && !masked, depth: onto.depth + 1 };
        let at = ctx.nested_time(layer);
        let showing = Showing {
            item,
            at,
            scale: drawn.scale.to_bits(),
            resident: onto.resident,
            depth: onto.depth,
            blend: blend as u8,
            values: if values.is_empty() { String::new() } else { format!("{values:?}") },
        };
        if let Some(nested) = self.shown.get(&showing) {
            return Rc::clone(nested);
        }
        let times = match comp.map(|comp| (comp.frame_rate, frame_position(at, comp.frame_rate))) {
            Some((rate, (frame, past))) if blend != FrameBlend::Off && past > 1e-6 => vec![rate.tick_of(frame), rate.tick_of(frame.saturating_add(1))],
            _ => vec![at],
        };
        let read = |reader: &mut Reader, renderer: &Renderer| times.iter().map(|at| reader.alone(renderer, item, *at, on, onto)).collect::<Vec<_>>();
        let frames = if let Some(inner) = alone {
            read(self, &inner)
        } else {
            let given = if values.is_empty() { None } else { with_overrides(renderer.project, item, &values) };
            let opts = RenderOpts { scale: drawn.scale, guides: false, ..renderer.opts };
            let mut inner = Renderer::new(given.as_ref().unwrap_or(renderer.project), renderer.footage, opts);
            (inner.expr, inner.cache) = (renderer.expr, renderer.cache);
            // What is kept of its layers is of the values they have themselves.
            match &given {
                Some(project) => read(&mut Reader::new(project, self.asked, self.terms), &inner),
                None => read(self, &inner),
            }
        };
        let walked = self.walked(onto.resident, |walk| walk.flattened(&frames, onto.canvas, blend == FrameBlend::PixelMotion));
        let nested = Rc::new(Nested { canvas: onto.canvas, blank: frames.iter().all(Vec::is_empty), walked });
        remember(&mut self.shown, showing, &nested);
        nested
    }

    /// The layers of the composition `item`, drawn on its own `at` a time.
    fn alone(&mut self, renderer: &Renderer, item: ItemId, at: Tick, on: bool, onto: Onto) -> Layers {
        let Some(ctx) = renderer.eval_ctx(item, at).filter(|_| onto.depth <= DEEPEST) else { return Layers::default() };
        let at = |later: f64, _: &EvalCtx| (Mat3::IDENTITY, at + Tick::from_seconds_f64(later));
        self.composition(renderer, &ctx, &Shutter::new(ctx.comp, on, None, &at), onto)
    }

    /// What the effects of a layer that is `drawn` into such a buffer do to the memory. A layer that adjusts the canvas grows
    /// none of it.
    fn steps(&mut self, ctx: &EvalCtx, layer: &Layer, mut drawn: Buf) -> Steps {
        let Some(effects) = layer.effects().filter(|_| layer.switches.effects) else { return Steps::default() };
        let [left, top] = drawn.offset;
        let key = (ctx.comp_id, layer.id, size_of(&drawn), [left, top, drawn.scale].map(f64::to_bits));
        if let Some(steps) = self.still.get(&key) {
            return Rc::clone(steps);
        }
        // What an effect that needs all of a layer has in its buffer: of a text or a shape, the whole composition.
        let all = ctx.effect_bounds(layer).0;
        let grown = |drawn: &Buf, (left, top): (u32, u32), size| {
            let [across, down] = drawn.offset;
            drawn_into(size, [across + f64::from(left), down + f64::from(top)], drawn.scale)
        };
        let covering = |drawn: Buf| {
            let (width, height) = size_of(&drawn);
            match effects::cover_plan(drawn.offset, drawn.scale, all, width, height) {
                Some((left, top, width, height)) => grown(&drawn, (left, top), (width, height)),
                None => drawn,
            }
        };
        let mut needs_all = false;
        let stack: Vec<(&str, Params)> = effects
            .groups()
            .filter(|group| group.enabled)
            .filter_map(|group| {
                let GroupKind::Effect { effect } = &group.kind else { return None };
                if effects::audio_fx::is_audio_effect(effect) {
                    return None;
                }
                let params = effects::flatten_params(group, &mut |param| ctx.value(layer, param));
                needs_all |= !effects::find(effect).is_some_and(|spec| spec.skips_cover_for(|| params.clone()));
                Some((effect.as_str(), params))
            })
            .collect();
        if needs_all && !layer.switches.adjustment {
            // It has that before the first of them, whichever needs it, and what they grow it by comes on top.
            drawn = covering(drawn);
        } else if !layer.switches.adjustment {
            // EffectCraft lays the others on the composition's own grid, with what that takes at their left and top.
            let (width, height) = size_of(&drawn);
            if let Some((left, top)) = effects::align_plan(drawn.offset, drawn.scale, all, width, height) {
                drawn = grown(&drawn, (left, top), (width.saturating_add(left), height.saturating_add(top)));
            }
        }
        // The effects so far, and how many of them are before the run that the GPU is given at once.
        let (mut steps, mut run) = (Vec::<Step>::new(), 0);
        let (width, height) = ctx.source_size(layer);
        let shutter = ctx.comp.enable_motion_blur && layer.switches.motion_blur;
        let masks = masks::shapes(ctx, layer);
        let shutter = shutter.then_some((ctx.comp.shutter_angle, ctx.comp.shutter_phase, ctx.comp.motion_blur_samples));
        let env = EffectEnv { masks: &masks, shutter, ..EffectEnv::default() };
        for (effect, params) in stack {
            let mut held = holds(effect, &params, drawn.scale, size_of(&drawn));
            let asked = EffectCtx {
                params: &params,
                time: 0.0,
                layer_size: [f64::from(width), f64::from(height)],
                seed: 0,
                adjustment: layer.switches.adjustment,
                env,
            };
            // With some values an effect that the GPU has is the CPU's.
            held.gpu = held.gpu.filter(|_| gpu_supported(effect, &asked) && !declines(effect, &asked, &drawn));
            let kernel = effects::find(effect).is_some_and(|spec| spec.gpu);
            let way = if held.gpu.is_none() {
                Way::Crosses { tried: kernel }
            } else if effect.starts_with("ec.control.") || STAY.iter().any(|ids| ids.split(' ').any(|named| named == effect)) {
                Way::Stays
            } else {
                Way::Unread
            };
            if held.gpu.is_none() {
                let declined = if kernel { run } else { steps.len() };
                steps.iter_mut().skip(declined).for_each(|before| before.way = Way::Crosses { tried: true });
                run = steps.len() + 1;
            }
            if !layer.switches.adjustment {
                if params.b("repeatEdge") {
                    drawn = covering(drawn);
                }
                grow(&mut drawn, held.margin);
            }
            steps.push(Step { after: size_of(&drawn), held, way, reads: reads(effect, &params), mixes: effect == MIXES });
        }
        let steps: Steps = steps.into();
        if !effects.any_animated() && ctx.property_overrides.is_empty() {
            // A shape that moves or turns has another buffer on every frame.
            remember(&mut self.still, key, &steps);
        }
        steps
    }
}

/// What a layer is drawn from, in pixels, held until it is on the canvas: a buffer in the app's memory, or a texture that
/// never was in it.
#[derive(Clone, Copy, Default)]
struct Drawn {
    memory: u64,
    texture: Area,
}

/// Where the effects of a layer find it.
#[derive(Clone, Copy, PartialEq)]
enum Given {
    /// In the app's memory, where they leave it as well: it is uploaded for them and read back.
    Memory,
    /// On a canvas the GPU has.
    Canvas,
    /// On the GPU, which draws the layer from where they leave it.
    Uploaded,
}

/// The effects of a layer as the GPU has them.
struct Run {
    given: Given,
    /// How many textures of each size they work in.
    textures: BTreeMap<(u32, u32), u64>,
    /// The size of the one the last effect on the CPU was uploaded into.
    handed: Option<Area>,
}

/// What a frame hands to the GPU, in pixels, and what is still there of it as the next one begins.
#[derive(Clone, Copy, Default)]
struct Uploads {
    /// All that was handed over before the GPU was first waited for, once it was.
    unwaited: Option<u64>,
    /// The textures the canvas is drawn from, which are let go of as the next frame uploads.
    textures: u64,
    /// The buffers uploaded through since the GPU was last waited for.
    staged: u64,
    /// The largest of those buffers, which a buffer of the app's memory is copied into.
    largest: u64,
}

/// What a walk goes by, all through a job but for `resident`.
#[derive(Clone, Copy, Default)]
struct Terms {
    /// The size of the frame's own canvas.
    frame: Area,
    /// The pixels of the largest buffer the app's allocator keeps when it is given it back ([`KEPT`]).
    keeps: u64,
    /// Whether the job renders on the GPU, where the effects run then.
    on_the_gpu: bool,
    /// Whether what is walked is drawn there too, onto canvases it has: its compositor draws some compositions on the CPU.
    resident: bool,
    /// Whether an effect whose kernel was not read is taken to leave a layer that changes there ([`Way::Unread`]).
    stays: bool,
}

impl Walked {
    /// What it came to on the compositor of a walk that goes by such `terms`.
    fn on(&self, terms: Terms) -> &Walk {
        let on_the_gpu = self.on_the_gpu.as_ref().filter(|_| terms.on_the_gpu);
        on_the_gpu.map_or(&self.on_the_cpu, |[read_back, stays]| if terms.stays { stays } else { read_back })
    }
}

impl Terms {
    /// The same for a job, or a part of one, that the CPU draws.
    fn on_the_cpu(self) -> Self {
        Self { on_the_gpu: false, resident: false, ..self }
    }

    /// Both walks of a job that the GPU draws: what its effects make of a layer that changes is read back where one of them was
    /// not read, or stays there. Either may be the most.
    fn on_the_gpu(self) -> Option<[Walk; 2]> {
        self.on_the_gpu.then(|| [false, true].map(|stays| Walk::new(Self { stays, ..self })))
    }
}

/// The walk through the frames of a job as one compositor draws them, or through a composition by itself, which is
/// [`Walk::add`]ed to that of what shows it.
#[derive(Default)]
struct Walk {
    terms: Terms,
    /// The app's memory, and the GPU's textures beside it: on a phone they are the same memory.
    memory: Ledger,
    /// The most a frame on the GPU held before it gave the GPU its first work, once it has: what is drawn on the CPU, and
    /// the buffers to upload through that are kept from the frames before.
    drawn: Option<u64>,
    /// The most it held before it first waited for the GPU, once it has.
    unwaited: Option<u64>,
    /// The pixels it uploads.
    uploaded: u64,
    uploads: Uploads,
    /// The same of the frame before it, and the pixels of the buffers it uploaded through that this one has again.
    uploads_before: Uploads,
    staged_before: u64,
    /// Those of them that stay on the GPU while their layer changes, as all of its effects run there: such a layer is read
    /// back and uploaded again only on a frame it stands still on.
    stays: u64,
    /// Whether another is read back after its effects.
    returns: bool,
    /// The textures its runs of effects worked in, one after the other.
    runs: Buffers,
    /// The textures the runs of the frame before it worked in, and the pixels that frame uploaded as its layers changed.
    runs_before: Buffers,
    uploaded_before: u64,
    /// The pixels of those textures that layers were drawn from, which nothing was read back from, and the same of the frame before.
    unread: u64,
    unread_before: u64,
    /// Those of the last layer that is counted as if it were read back, which are there beside the layers after it all the same.
    drawn_from: u64,
    /// Whether an effect was handed another layer.
    hands_out: bool,
    /// The pixels the pool keeps in textures of sizes that only frames before those two worked in.
    useless: u64,
    /// Whether a layer is drawn at several sizes in one frame, so that the pool has none of them.
    apart: bool,
    /// The textures of nested compositions of another size than the frame's: their canvases, and what the effects of the layer
    /// that shows one leave. And the pixels of those of the frame before.
    canvases: Buffers,
    canvases_before: u64,
    /// The sizes of those canvases. For each the GPU's compositor has a clear one from then on, which every other begins as.
    clear: BTreeSet<Area>,
    /// The pixels its layers take in the caches, which take in each as it is drawn.
    layers: u64,
    /// The layers of those that the caches keep.
    shown: Shows,
}

/// What the caches have of a frame, each by its name.
type Shows = BTreeMap<Name, Kept>;

/// What the caches have by one name.
#[derive(Clone, Copy, PartialEq)]
struct Kept {
    /// So many buffers, and the pixels of one.
    buffers: u64,
    pixels: u64,
    /// The picture of some footage that a layer is made from.
    from: Option<Name>,
}

impl Kept {
    fn taken(&self) -> u64 {
        self.buffers.saturating_mul(self.pixels)
    }
}

impl Walk {
    fn new(terms: Terms) -> Self {
        Self { terms, ..Self::default() }
    }

    /// The composition `walked` drawn now: all it holds comes on top of what is held.
    fn add(&mut self, walked: &Walk) {
        let held = self.memory.held;
        if let Some(drawn) = walked.drawn {
            let most = self.memory.most.max(held.saturating_add(drawn));
            self.drawn.get_or_insert(most.saturating_add(self.memory.staged.kept));
        }
        if let Some(unwaited) = walked.unwaited {
            let most = self.memory.most.max(held.saturating_add(unwaited));
            // What is held after the first wait counts by itself.
            self.memory.most = if self.unwaited.is_some() { most } else { 0 };
            self.unwaited.get_or_insert(most);
        }
        self.memory.add(&walked.memory);
        let Uploads { unwaited, textures, staged, largest } = walked.uploads;
        self.uploads = Uploads {
            unwaited: self.uploads.unwaited.or(unwaited.map(|before| self.uploaded.saturating_add(before))),
            textures: self.uploads.textures.saturating_add(textures),
            staged: if unwaited.is_some() { staged } else { self.uploads.staged.saturating_add(staged) },
            largest: self.uploads.largest.max(largest),
        };
        self.uploaded = self.uploaded.saturating_add(walked.uploaded);
        self.stays = self.stays.saturating_add(walked.stays);
        self.returns |= walked.returns;
        self.unread = self.unread.saturating_add(walked.unread);
        self.drawn_from = self.drawn_from.saturating_add(walked.drawn_from);
        self.hands_out |= walked.hands_out;
        self.apart |= walked.apart;
        self.runs.add(&walked.runs);
        self.canvases.add(&walked.canvases);
        self.clear.extend(&walked.clear);
        self.layers = self.layers.saturating_add(walked.layers);
        self.shown.extend(&walked.shown);
    }

    /// The caches have these buffers, where they know them by a `name`.
    fn shows(&mut self, name: Option<Name>, kept: Kept) {
        self.shown.extend(name.map(|name| (name, kept)));
    }

    /// The walk as the next frame begins: with nothing held but the buffers the GPU's compositor keeps from the frames
    /// before.
    fn next(self) -> Self {
        let Ledger { staged, read_back, .. } = self.memory;
        let memory = Ledger { staged: staged.left(STAGED), read_back: read_back.left(POOLED), ..Ledger::default() };
        // A texture of a size no later frame asks for stays in the pool until it has no room for another, and so does what
        // was uploaded into one.
        let changed = self.runs.sizes != self.runs_before.sizes;
        let older = if changed { self.runs_before.kept.saturating_add(self.uploaded_before) } else { 0 };
        let useless = self.useless.saturating_add(older).min(POOLED);
        let staged_before = memory.staged.kept;
        Self {
            terms: self.terms,
            memory,
            useless,
            uploaded_before: self.uploaded.saturating_sub(self.stays),
            uploads_before: self.uploads,
            staged_before,
            runs_before: self.runs,
            canvases_before: self.canvases.kept,
            unread_before: self.unread,
            clear: self.clear,
            ..Self::default()
        }
    }

    /// The pixels a frame that shows `layers` holds past a plain frame of its size.
    fn past_a_plain_frame(&mut self, layers: &[Shown]) -> u64 {
        *self = std::mem::take(self).next();
        let Terms { frame, on_the_gpu, .. } = self.terms;
        let canvas = frame.pixels;
        // The GPU's own canvas is in the count of its plain frame.
        self.take(canvas, u64::from(!on_the_gpu));
        self.composition(layers, frame, false);
        let (held, plain) = if on_the_gpu { (self.held_on_the_gpu(canvas), PLAIN_ON_THE_GPU) } else { (self.memory.most, PLAIN_ON_THE_CPU) };
        self.memory.kept.kept.saturating_add(held).saturating_sub(canvas.saturating_mul(plain))
    }

    /// The most a frame drawn on the GPU held at once past what a plain frame's count has beside its layer, once it is
    /// walked: before it first waited for the GPU, or after that.
    fn held_on_the_gpu(&self, canvas: u64) -> u64 {
        let unreturned = canvas.saturating_mul(UNRETURNED);
        // What the frame before uploaded and its canvas, which a frame that uploads no more finds in its count.
        let uploaded_before = if self.uploaded > canvas { self.uploaded.saturating_add(canvas).min(POOLED) } else { 0 };
        // The textures its effects worked in serve this frame's where they are of the same sizes. The others are there
        // beside them: in the pool, with those of the sizes before them that it has a place for, or dropped by it, which gives
        // their memory back only once the GPU is waited for.
        let others = if self.runs.sizes == self.runs_before.sizes { 0 } else { self.runs_before.kept };
        let before = match others {
            // Of the same sizes it drops what it has no place for as well, where no layer was waited for after it was drawn. No
            // more than the pool holds was still there as the next frame began.
            0 => {
                let dropped = self.runs_before.kept.saturating_sub(self.runs_before.left(POOLED).kept).min(self.unread_before);
                uploaded_before.saturating_add(dropped.saturating_sub(unreturned).min(POOLED))
            }
            1..=POOLED => uploaded_before.max(others.saturating_add(self.useless).min(POOLED)),
            _ => uploaded_before.max(others.saturating_sub(unreturned)),
        };
        let first = self.unwaited.unwrap_or(self.memory.most).saturating_add(before);
        let later = self.unwaited.map_or(0, |_| {
            // The first wait has the GPU return them, but for those there is still a place for in the pool. A frame that has a layer
            // drawn from where its effects left it, or another that they read, was measured to hold as much as if none came back.
            let none = self.unread > 0 || self.hands_out;
            let returned = if none { 0 } else { unreturned.saturating_sub(POOLED.saturating_sub(self.runs.most)) };
            // Where every sample has a size of its own, what the pool has kept of others is there beside them.
            let older = if self.apart { self.useless } else { 0 };
            let pooled = self.memory.textures.spare(POOLED).saturating_add(older).min(POOLED);
            let spare = pooled.saturating_add(self.memory.staged.spare(STAGED));
            self.memory.most.saturating_add(spare).saturating_add(others).saturating_sub(returned)
        });
        // What the frame before dropped is there until the GPU has work again, while this one is drawn on the CPU: a text's or
        // a shape's pictures are, which may be the most a frame holds. The pool is full of the sizes before those by then.
        let read_back = self.memory.read_back.kept.min(self.memory.read_back.most.max(POOLED));
        let undone = self.drawn.filter(|_| others > 0).map_or(0, |drawn| {
            let dropped = others.saturating_add(self.uploaded_before).saturating_add(self.useless);
            let read_back = if self.returns { read_back } else { read_back.min(self.stays) };
            drawn.saturating_add(dropped.saturating_sub(unreturned)).saturating_add(read_back)
        });
        // The system takes back what a frame let go of a while after it. The next one may have copied all it uploads by then,
        // and has only the buffers it uploads through again. Its textures take nothing before the GPU begins with it.
        let Uploads { textures, staged, .. } = self.uploads_before;
        let copied = self.uploads.unwaited.unwrap_or(self.uploaded).saturating_sub(self.staged_before);
        let canvases = self.canvases.kept.saturating_add(self.canvases_before);
        let resumed = textures.saturating_add(staged).saturating_add(copied).saturating_add(self.uploads.largest).saturating_add(canvases);
        // The canvases it had serve again only where the pool had a place for them beside what the effects worked in.
        let canvases_before = self.canvases_before.saturating_sub(POOLED.saturating_sub(self.runs_before.kept));
        let clear = self.clear.iter().fold(0, |clear: u64, size| clear.saturating_add(size.pixels));
        let held = first.max(later).saturating_add(read_back).saturating_add(canvases_before);
        held.max(undone).max(resumed.saturating_sub(unreturned)).saturating_add(clear)
    }

    /// Buffers of the app's memory. Those its allocator keeps when it is given them back are counted by their sizes.
    fn take(&mut self, size: u64, buffers: u64) {
        if size > self.terms.keeps { self.memory.hold(size.saturating_mul(buffers)) } else { self.memory.kept.take(size, buffers) }
    }

    fn give(&mut self, size: u64, buffers: u64) {
        if size > self.terms.keeps { self.memory.release(size.saturating_mul(buffers)) } else { self.memory.kept.give(size, buffers) }
    }

    /// Canvases of such a size, taken where the compositor has its canvases.
    fn take_canvases(&mut self, size: Area, canvases: u64) {
        if !self.terms.resident {
            return self.take(size.pixels, canvases);
        }
        self.memory.borrow(size, canvases);
        if canvases > 0 && size != self.terms.frame {
            self.canvases.take(size, canvases);
            self.clear.insert(size);
        }
    }

    fn give_canvases(&mut self, size: Area, canvases: u64) {
        if !self.terms.resident {
            return self.give(size.pixels, canvases);
        }
        self.memory.give_back(size, canvases);
        if size != self.terms.frame {
            self.canvases.give(size, canvases);
        }
    }

    /// A buffer of such a size handed to the GPU, so many `times`: its texture and the buffer it is uploaded through,
    /// which stay with the GPU until the frame's commands are done.
    fn upload(&mut self, size: Area, times: u64) {
        self.works(times);
        self.memory.borrow(size, times);
        self.memory.stage(size.pixels, times);
        let uploaded = size.pixels.saturating_mul(times);
        self.uploaded = self.uploaded.saturating_add(uploaded);
        let Uploads { unwaited, textures, staged, largest } = self.uploads;
        let largest = if times > 0 { largest.max(size.pixels) } else { largest };
        self.uploads = Uploads { unwaited, textures: textures.saturating_add(uploaded), staged: staged.saturating_add(uploaded), largest };
    }

    /// The GPU is given work, so many `times`.
    fn works(&mut self, times: u64) {
        if times > 0 && self.terms.on_the_gpu {
            self.drawn.get_or_insert(self.memory.most.saturating_add(self.memory.staged.kept));
        }
    }

    /// The GPU is waited for: what is held from then on counts by itself.
    fn waits(&mut self) {
        self.uploads.unwaited.get_or_insert(self.uploaded);
        self.uploads.staged = 0;
        if self.unwaited.is_none() {
            self.unwaited = Some(std::mem::replace(&mut self.memory.most, self.memory.held));
        }
    }

    /// What a layer was drawn from, let go of.
    fn let_go(&mut self, drawn: Drawn) {
        self.give(drawn.memory, 1);
        self.memory.give_back(drawn.texture, 1);
    }

    /// The layers of a composition, each drawn onto a `canvas` of that size and let go of before the next. 3D layers
    /// next to each other are drawn as one scene, which holds the buffers of all of them at once. The GPU makes a nested
    /// composition its canvas only once there is a layer to draw onto it, which is after that layer's own: such a canvas
    /// is `awaited`.
    fn composition(&mut self, layers: &[Shown], canvas: Area, awaited: bool) {
        let mut awaited = awaited;
        // The GPU draws each layer onto a canvas made of the one before. For another of the frame's size its count has the room.
        let another = u64::from(self.terms.resident && canvas != self.terms.frame);
        for run in layers.chunk_by(|one, next| one.in_3d && next.in_3d) {
            let drawn: Vec<Drawn> = run.iter().map(|layer| self.layer(&layer.drawn, canvas)).collect();
            if std::mem::take(&mut awaited) {
                self.take_canvases(canvas, 1);
            } else {
                self.take_canvases(canvas, another);
                self.give_canvases(canvas, another);
            }
            if self.terms.resident && run.iter().any(|layer| layer.in_3d) {
                // The scene reads its layers from one texture they are packed into on shelves, the last of which they
                // may leave empty, and which stays with the GPU as what is uploaded does. It is drawn onto a canvas of
                // its own, which takes the other's place.
                let sizes = || drawn.iter().map(|drawn| drawn.memory.max(drawn.texture.pixels));
                self.memory.borrow(sizes().fold(sizes().skip(1).max().unwrap_or(0), u64::saturating_add).into(), 1);
                self.memory.borrow(canvas, 1);
                self.memory.give_back(canvas, 1);
            }
            drawn.into_iter().for_each(|drawn| self.let_go(drawn));
        }
    }

    /// One layer drawn onto the canvas, and what it was drawn from, which is still held.
    fn layer(&mut self, layer: &Drawing, canvas: Area) -> Drawn {
        let placed = match layer {
            Drawing::Adjusts(size, stack) => {
                self.adjustment(*size, stack, canvas);
                return Drawn::default();
            }
            Drawing::Placed(placed) => placed,
        };
        // Each of several drawings is made on a copy of the canvas and added to a sum, beside the canvas as it was and the
        // picture of the layer that all of them place.
        let summed = u64::from(placed.drawings > 1);
        self.take_canvases(canvas, summed * 3);
        self.take(placed.picture, summed);
        let apart = u64::from(placed.apart);
        let drawn = match &placed.source {
            Source::Collapsed(walked) => {
                self.take_canvases(canvas, apart);
                if let Some(walked) = walked {
                    self.add(walked.on(self.terms));
                }
                Drawn::default()
            }
            Source::Buffer(buffer, blurred) => {
                let drawn = self.buffer(buffer, placed.drawings, placed.sizes);
                // The samples of its motion are added up in a canvas.
                self.take_canvases(canvas, u64::from(*blurred));
                self.give_canvases(canvas, u64::from(*blurred));
                self.take_canvases(canvas, apart);
                drawn
            }
        };
        if let Some(matte) = &placed.matte {
            self.take_canvases(canvas, 1);
            let matte = self.buffer(matte, 1, 1);
            self.let_go(matte);
            self.give_canvases(canvas, 1);
        }
        self.give_canvases(canvas, apart);
        self.give(placed.picture, summed);
        self.give_canvases(canvas, summed * 3);
        drawn
    }

    /// An adjustment layer: its shape, the matte made of that, and a copy of the canvas its effects work on, which none of
    /// them grows.
    fn adjustment(&mut self, size: (u32, u32), stack: &Stack, canvas: Area) {
        let resident = self.terms.resident;
        self.upload(canvas, u64::from(resident));
        self.take(canvas.pixels, 1);
        self.take_canvases(canvas, 2);
        self.effects(stack, size, if resident { Given::Canvas } else { Given::Memory });
        self.give_canvases(canvas, 2);
        self.give(canvas.pixels, 1);
    }

    /// What a layer is drawn from, with its effects and its styles, so many times, of so many sizes.
    fn buffer(&mut self, buffer: &Buffer, drawings: u64, sizes: u64) -> Drawn {
        let &Buffer { pictures, picture, styled, ref nested, size, ref stack, changes, tried, names, painted } = buffer;
        let steps = &stack.steps;
        if let Some((picture, pixels)) = names.read {
            self.shows(Some(picture), Kept { buffers: 1, pixels, from: None });
        }
        let drawn_from = std::mem::take(&mut self.drawn_from);
        self.memory.hold(drawn_from);
        if pictures > 0 {
            let averaged = pictures + u64::from(drawings == 1);
            self.take(picture, averaged);
            self.give(picture, averaged);
        }
        let once = styled == 0 && drawings == 1;
        match nested.as_deref().map(|nested| self.nested(nested)) {
            Some(canvas) if canvas.texture.pixels > 0 && steps.is_empty() && styled == 0 => return canvas,
            // The GPU's compositor has the canvas, and what is done to it is done there.
            Some(canvas) if canvas.texture.pixels > 0 && once => {
                let done = Area::from(self.effects(stack, size, Given::Canvas));
                self.layers = self.layers.saturating_add(done.pixels);
                self.memory.borrow(done, 1);
                self.canvases.take(done, 1);
                self.canvases.give(done, 1);
                self.let_go(canvas);
                return Drawn { memory: 0, texture: done };
            }
            // The canvas is the layer's buffer. One the GPU has is counted as if it were read back before anything is done to it.
            Some(canvas) if canvas.memory > 0 => {}
            nested => {
                self.take(pixels(size), 1);
                self.let_go(nested.unwrap_or_default());
            }
        }
        self.upload(size.into(), u64::from(self.terms.resident && once && tried));
        let unread = self.terms.resident && once && changes;
        // What is averaged on the CPU for every frame came to as much as if it were read back too, and is counted so. So is one
        // whose effects may leave the GPU for all that is known of them, in one of the two walks.
        let known = pictures == 0 && steps.iter().all(|step| step.way == Way::Stays || self.terms.stays && step.way == Way::Unread);
        if unread && (known || steps.iter().any(Step::crosses)) {
            // The caches keep what its effects are given.
            self.upload(size.into(), 1);
            self.layers = self.layers.saturating_add(pixels(size));
            let done = pixels(self.effects(stack, size, Given::Uploaded));
            self.give(pixels(size), 1);
            // The frame it last stood still on read it back, through a buffer that the GPU's compositor keeps and into one
            // that a Mac's allocator has since.
            let kept = u64::from(done <= self.terms.keeps);
            self.take(done, kept);
            self.give(done, kept);
            let through = u64::from(self.memory.read_back.kept == 0);
            self.memory.read_back.take(done, through);
            self.memory.read_back.give(done, through);
            return Drawn::default();
        }
        let before = self.runs.kept;
        let after = self.effects(stack, size, Given::Memory);
        let done = pixels(after);
        if styled == 0 && steps.iter().all(|step| step.held.gpu.is_some()) {
            self.stays = self.stays.saturating_add(if steps.is_empty() { 0 } else { done });
        } else {
            self.returns = true;
        }
        // The caches take in what its effects leave and, of a styled layer, its body and what falls outside that, which is a
        // buffer for each group of its styles at the most.
        let kept = styled.checked_sub(STYLED).map_or(1, |styles| 2 + styles);
        let kept = kept.saturating_mul(drawings);
        self.layers = self.layers.saturating_add(done.saturating_mul(kept));
        self.shows(names.left, Kept { buffers: kept, pixels: painted.unwrap_or(done), from: names.read.map(|(picture, _)| picture) });
        self.take(done, styled.saturating_sub(1));
        self.give(done, styled.saturating_sub(1));
        // The body of a styled layer is one, and what of its styles falls outside it another.
        self.upload(after.into(), if self.terms.resident { 1 + u64::from(styled > 0) } else { 0 });
        if self.terms.resident && drawings > 1 {
            // Every other time it is uploaded again, and for each size its effects hand on there are a copy of what they
            // were given and what they made of it, which stay until the GPU is waited for. What else they work in serves
            // the next time it is drawn, but only one of the same size.
            self.upload(size.into(), drawings - 1);
            let own = sizes.min(drawings - 1);
            self.apart |= own > 1;
            steps.chunk_by(|one, next| one.after == next.after).for_each(|same| {
                let all = same.iter().filter_map(|step| step.held.gpu).fold(COVERED, u64::max);
                let textures = own.saturating_mul(all).saturating_add((drawings - 1 - own).saturating_mul(2));
                self.memory.borrow(same.first().map_or(Area::default(), |step| step.after.into()), textures);
            });
        }
        if unread {
            self.drawn_from = self.runs.kept.saturating_sub(before);
        }
        Drawn { memory: done, texture: Area::default() }
    }

    /// The composition a layer shows, drawn onto a canvas of its own, which is handed on.
    fn nested(&mut self, nested: &Nested) -> Drawn {
        let walked = nested.walked.on(self.terms);
        self.add(walked);
        match (walked.terms.resident, nested.blank) {
            (false, _) => Drawn { memory: nested.canvas.pixels, texture: Area::default() },
            (true, false) => Drawn { memory: 0, texture: nested.canvas },
            (true, true) => Drawn::default(),
        }
    }

    /// The `frames` of a composition that a layer is drawn from, one or the two it blends, each drawn onto a `canvas` of that
    /// size, of which one is held after: the frame's or, of two, what they are blended into, `by_motion` or not.
    fn flattened(&mut self, frames: &[Layers], canvas: Area, by_motion: bool) {
        let pixels = canvas.pixels;
        for layers in frames {
            self.take(pixels, u64::from(!self.terms.resident));
            self.composition(layers, canvas, self.terms.resident);
        }
        if frames.len() > 1 {
            let planes = if by_motion { MOTION } else { 0 };
            self.take(pixels / 4, planes);
            self.give(pixels / 4, planes);
            self.take(pixels, 1);
            self.give(pixels, frames.len() as u64);
        }
    }

    /// The effects of a layer, in turn, over what of `size` they are `given`, and the size of what they leave.
    fn effects(&mut self, stack: &Stack, size: (u32, u32), given: Given) -> (u32, u32) {
        let uploads = given == Given::Memory;
        let mut before = size;
        let mut run = Run { given, textures: BTreeMap::new(), handed: None };
        // One that mixes the layer with what it was has that kept from before the first of them, which reads it back as well.
        let original = u64::from(stack.steps.iter().any(|step| step.mixes));
        if original > 0 && !uploads {
            self.cross(&mut run, pixels(size), size.into(), 1);
        }
        self.take(pixels(size), original);
        for (at, step) in stack.steps.iter().enumerate() {
            let &Step { after, held, way, .. } = step;
            let (from, to) = (pixels(before), pixels(after));
            if from != to && uploads {
                self.take(to, 1);
                self.give(from, 1);
            }
            let textures = held.gpu.filter(|_| self.terms.on_the_gpu);
            let crosses = !uploads && step.crosses();
            if uploads && self.terms.on_the_gpu && way == (Way::Crosses { tried: true }) {
                // It is uploaded for each try, and nobody waits for one that is declined. The caches have what comes of it, so no
                // frame after this one does so again.
                let uploads = self.uploads;
                self.upload(from.into(), 1);
                self.uploads = uploads;
            }
            // The layers it reads are handed to it as copies, one after the other where the GPU makes its own of them, and it makes
            // another of each, of the size it works in.
            let (mut copies, mut fitted) = (Vec::new(), 0);
            // One that is the CPU's for another after it is tried with each that is before it.
            let before_it = || stack.steps.iter().take(at).rev().take_while(|before| before.crosses()).count() as u64;
            let tries = if step.crosses() { 1 + before_it() } else { 1 };
            for read in stack.read.iter().filter(|read| read.by == at) {
                if textures.is_some() && !crosses {
                    copies.drain(..).for_each(|copy| self.give(copy, 1));
                }
                copies.push(self.reads(read, textures.map_or(0, |_| tries)));
                fitted += 1;
            }
            if step.mixes && textures.is_some() {
                // So it does of the layer as it was, which is uploaded for it.
                self.take(to, 1);
                self.upload(after.into(), 1);
                self.give(to, 1);
            }
            if let Some(textures) = textures {
                // One that is given a larger buffer than the last handed on has the copy of it and its own.
                self.works_in(&mut run, after, textures.max(if from == to { 0 } else { 2 }).saturating_add(fitted));
            }
            let beside = (held.cpu - 1).saturating_add(fitted);
            if crosses {
                self.cross(&mut run, from, after.into(), beside);
            } else if !self.terms.on_the_gpu || textures.is_none() && to <= self.terms.keeps {
                self.take(to, beside);
                self.give(to, beside);
            }
            // The GPU has given everything back and nothing is written while an effect works on the CPU on what the memory has, so
            // in a frame on the GPU what that gives back again takes no more than it does of a frame on the CPU, which is counted
            // beside this one.
            copies.into_iter().for_each(|copy| self.give(copy, 1));
            before = after;
        }
        self.give(pixels(size), original);
        if given == Given::Uploaded && !stack.steps.last().is_some_and(Step::crosses) {
            // What they leave is a texture as well, also of one that needs no other.
            self.works_in(&mut run, before, 1);
        }
        self.ends(run, size, before, stack.steps.iter().all(Step::crosses));
        before
    }

    /// Another layer drawn for an effect, which is handed a copy of it, of so many pixels, that is held after. It is uploaded as
    /// often as the GPU tries the effect, and all of that is there until the frame is done.
    fn reads(&mut self, read: &Read, tries: u64) -> u64 {
        let layers = self.layers;
        self.add(read.other.walked.on(self.terms));
        self.layers = if read.again { layers } else { self.layers };
        self.hands_out = true;
        self.upload(read.other.size.into(), tries);
        pixels(read.other.size)
    }

    /// The effects have made of a layer of `size` what is as large as `after`: it is read back, if the memory had the layer and not
    /// `all` of them were the CPU's, or stays where it is.
    fn ends(&mut self, run: Run, size: (u32, u32), after: (u32, u32), all: bool) {
        let Run { given, textures: mut run, handed } = run;
        if given != Given::Memory {
            run.iter().for_each(|(size, textures)| self.runs.give(*size, *textures));
            if given == Given::Canvas {
                run.iter().for_each(|(size, textures)| self.memory.give_back((*size).into(), *textures));
                handed.into_iter().for_each(|handed| self.memory.give_back(handed, 1));
            }
            return;
        }
        run.iter().for_each(|(size, textures)| self.runs.take(*size, *textures));
        run.iter().for_each(|(size, textures)| self.runs.give(*size, *textures));
        if run.is_empty() {
            return;
        }
        self.works(1);
        // The layer as it was is there until what the GPU made of it is read back. The plain frame's count has the room for one
        // of its own size.
        let beside = if all { 0 } else { pixels(size).saturating_sub(self.terms.frame.pixels) };
        self.memory.hold(beside);
        if !all {
            // Uploaded before the first of them, and read back after the last, which waits for the GPU.
            *run.entry(size).or_default() += 1;
            self.memory.stage(pixels(size), 1);
            self.memory.read_back.take(pixels(after), 1);
            self.uploaded = self.uploaded.saturating_add(pixels(size));
        }
        run.iter().for_each(|(size, textures)| self.memory.borrow((*size).into(), *textures));
        run.iter().for_each(|(size, textures)| self.memory.give_back((*size).into(), *textures));
        if all {
            return;
        }
        self.memory.unstage(pixels(size), 1);
        self.memory.read_back.give(pixels(after), 1);
        self.memory.release(beside);
        self.waits();
    }

    /// The textures of such a `size` an effect works in. Those there are in the `run` serve again; they are all held until what the
    /// effects make is read back or, of a layer that is drawn from there, until the frame is done.
    fn works_in(&mut self, run: &mut Run, size: (u32, u32), textures: u64) {
        let there = run.textures.entry(size).or_default();
        let more = textures.saturating_sub(*there);
        *there = there.saturating_add(more);
        if run.given == Given::Memory {
            return;
        }
        self.works(1);
        let kept = self.runs.kept;
        self.runs.take(size, more);
        if run.given == Given::Uploaded {
            // They serve the layers after it that have their size.
            let unread = self.runs.kept.saturating_sub(kept);
            self.memory.hold(unread);
            self.unread = self.unread.saturating_add(unread);
        } else {
            self.memory.borrow(size.into(), more);
        }
    }

    /// An effect that the CPU does to a layer the GPU has, in so many buffers `beside` its own: the layer is read back for it,
    /// which waits for the GPU, and what it makes of the layer is uploaded, while all that the effects before it worked in is there.
    fn cross(&mut self, run: &mut Run, from: u64, to: Area, beside: u64) {
        self.works(1);
        self.memory.read_back.take(from, 1);
        self.waits();
        if let Some(handed) = run.handed {
            self.memory.unstage(handed.pixels, 1);
        }
        self.take(from, 1);
        self.memory.read_back.give(from, 1);
        if from != to.pixels {
            self.take(to.pixels, 1);
            self.give(from, 1);
        }
        // An effect that is in no list may work in one more.
        let beside = beside.max(1);
        self.take(to.pixels, beside);
        self.give(to.pixels, beside);
        self.upload(to, 1);
        self.give(to.pixels, 1);
        if let Some(handed) = run.handed.replace(to) {
            self.memory.give_back(handed, 1);
            self.uploads.textures = self.uploads.textures.saturating_sub(handed.pixels);
        }
        self.returns = true;
    }

    /// A layer that an effect of another reads, which is handed a copy of what the caches keep: that is held after.
    fn handed_out(&mut self, buffer: &Buffer) {
        let drawn = self.buffer(buffer, 1, 1);
        self.take(drawn.memory, 1);
        self.let_go(drawn);
    }
}

fn size_of(buffer: &Buf) -> (u32, u32) {
    (buffer.img.width, buffer.img.height)
}

/// The project as a job's render settings have it drawn: with the effects, the solo switches and the motion blur they turn
/// on or off for all of its layers.
fn as_rendered<'a>(project: &'a Project, settings: &RenderSettings) -> Cow<'a, Project> {
    let (effects, solo, blur) = (settings.effects, settings.solo, settings.motion_blur_override());
    if (effects, solo, blur) == (EffectsMode::Current, CurrentOrOff::Current, SwitchOverride::Current) {
        return Cow::Borrowed(project);
    }
    let mut project = project.clone();
    let comps: Vec<ItemId> = project.comps().map(|(id, _)| *id).collect();
    for id in comps {
        let Some(comp) = project.comp_mut(id) else { continue };
        if blur != SwitchOverride::Current {
            comp.enable_motion_blur = blur == SwitchOverride::OnForChecked;
        }
        for layer in comp.layers.iter_mut() {
            if effects != EffectsMode::Current {
                layer.switches.effects = effects == EffectsMode::AllOn;
            }
            layer.switches.solo &= solo == CurrentOrOff::Current;
        }
    }
    Cow::Owned(project)
}

/// What the heaviest frame of a job holds past a plain frame of its size, in pixels.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(crate) struct Past {
    /// On the compositor the job renders on.
    pub(crate) held: u64,
    /// On the CPU, whose plain frame has fewer copies counted for it.
    pub(crate) on_the_cpu: u64,
    /// What the layers of a frame take in the caches at the most.
    pub(crate) layers: u64,
    /// What the caches have of its frames as the CPU draws them, as it does some of a job on the GPU.
    pub(crate) cached: Cached,
}

/// So many frames in flight the layers are counted for, as many as a phone has cores. Each past them counts as if it showed no layer
/// of another.
const IN_TURN: usize = 8;

/// What one frame, two in turn and so on have in the caches between them at the most.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(crate) struct InTurn([u64; IN_TURN]);

impl InTurn {
    /// What so many `frames` in flight have there at the most.
    pub(crate) fn in_flight(&self, frames: usize) -> u64 {
        let [one, .., most] = self.0;
        let past = u64::try_from(frames.saturating_sub(IN_TURN)).unwrap_or(u64::MAX);
        frames.checked_sub(1).map_or(0, |before| self.0.get(before).copied().unwrap_or_else(|| most.saturating_add(one.saturating_mul(past))))
    }
}

/// What the caches have of a job's frames. What looks the same on all frames is there once, and a layer that is larger than its cache takes
/// in never.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(crate) struct Cached {
    /// Their layers, finished, which are in the export's own caches.
    pub(crate) layers: InTurn,
    /// The pictures of footage that those are made from, which are in the footage's.
    pub(crate) pictures: InTurn,
    /// What the layers of a frame take that the frame before it showed too, with the pictures they are made from. The caches let go of what
    /// is used no more before they let go of these.
    pub(crate) still: u64,
}

impl Cached {
    /// The same of pixels that take so many `bytes` each.
    pub(crate) fn of_pixels(self, bytes: u64) -> Self {
        let [layers, pictures] = [self.layers, self.pictures].map(|in_turn| InTurn(in_turn.0.map(|pixels| pixels.saturating_mul(bytes))));
        Self { layers, pictures, still: self.still.saturating_mul(bytes) }
    }

    /// Finished layers of so many bytes that stand `still`, and others of so many that `change` with every frame.
    #[cfg(test)]
    pub(crate) fn of(still: u64, change: u64) -> Self {
        let layers = InTurn(std::array::from_fn(|before| still.saturating_add(change.saturating_mul(before as u64 + 1))));
        Self { layers, pictures: InTurn::default(), still }
    }
}

/// The last frames of a job, the latest first, and what the caches have of all there were. They take in no layer of more pixels than
/// `takes`.
struct Turn {
    takes: u64,
    frames: VecDeque<Rc<Shows>>,
    cached: Cached,
}

impl Turn {
    /// The next frame shows these.
    fn goes_on(&mut self, mut shows: Shows) {
        // The footage's own cache has pictures of any size.
        shows.retain(|name, kept| kept.pixels <= self.takes || matches!(name, Name::Picture(..)));
        let before = self.frames.front().map(Rc::clone);
        let stands_still = |name: &Name| matches!(name, Name::Layer(_)) && before.as_ref().is_some_and(|before| before.contains_key(name));
        let still: Vec<_> = shows.iter().filter(|(name, _)| stands_still(name)).map(|(_, kept)| kept).collect();
        let pictures: BTreeSet<_> = still.iter().filter_map(|kept| kept.from).collect();
        let still = still.into_iter().chain(pictures.iter().filter_map(|name| shows.get(name)));
        self.cached.still = self.cached.still.max(still.map(Kept::taken).fold(0, u64::saturating_add));
        // One that shows the same as the one before it takes no more than that did, whatever came earlier.
        let same = before.filter(|before| **before == shows);
        let is_the_same = same.is_some();
        self.frames.push_front(same.unwrap_or_else(|| Rc::new(shows)));
        self.frames.truncate(IN_TURN);
        if is_the_same {
            return;
        }
        let (mut counted, mut layers, mut pictures) = (BTreeSet::new(), 0_u64, 0_u64);
        for (before, most) in self.cached.layers.0.iter_mut().zip(&mut self.cached.pictures.0).enumerate() {
            // A job of fewer frames has no more in flight.
            let shown = self.frames.get(before).into_iter().flat_map(|shows| shows.iter());
            for (name, kept) in shown.filter(|(name, _)| counted.insert(**name)) {
                let all = if matches!(name, Name::Layer(_)) { &mut layers } else { &mut pictures };
                *all = all.saturating_add(kept.taken());
            }
            *most.0 = (*most.0).max(layers);
            *most.1 = (*most.1).max(pictures);
        }
    }
}

/// What a frame of `job` holds past a plain frame of its size at the most, on the CPU or on the GPU's compositor. Every
/// frame the job writes is looked at, since any one of them may be the largest, or those drawn at the times `at` in turn.
/// `goes_on` is asked at every layer: what it fails with ends the count, and so does a frame of more layers than can be
/// counted ([`READ_A_FRAME`]).
pub(crate) fn past_a_plain_frame(
    job: &ExportJob,
    on_the_gpu: bool,
    at: Option<&[Tick]>,
    goes_on: &mut dyn FnMut() -> Result<(), String>,
) -> Result<Past, String> {
    walked(job, on_the_gpu, KEPT / BYTES_PER_PIXEL, at, goes_on)
}

/// [`past_a_plain_frame`] with an allocator that keeps buffers of up to `keeps` pixels when it is given them back.
fn walked(job: &ExportJob, on_the_gpu: bool, keeps: u64, at: Option<&[Tick]>, goes_on: &mut dyn FnMut() -> Result<(), String>) -> Result<Past, String> {
    let settings = &job.item.settings;
    let project = as_rendered(job.project, settings);
    let Some(comp) = project.comp(job.item.comp) else { return Ok(Past::default()) };
    let opts = RenderOpts {
        scale: settings.effective_scale(comp),
        motion_blur: settings.motion_blur_override() != SwitchOverride::OffForAll,
        guides: settings.guide_layers == CurrentOrOff::Current,
        draft: settings.quality == RenderQuality::Draft,
        nested_switches: job.nested_switches,
        proxy: settings.proxy_use,
        ..RenderOpts::default()
    };
    // It keeps nothing, and a renderer that has one tells which layers stand still.
    let cache = LayerCache::new(0);
    let mut renderer = Renderer::new(&project, job.footage, opts);
    (renderer.expr, renderer.cache) = (job.expr, Some(&cache));
    let canvas = Area::from(scaled((comp.width, comp.height), opts.scale));
    // A frame the GPU draws has what it cannot do there done on the CPU, and has this much more counted for a plain one.
    let more = canvas.pixels.saturating_mul(if on_the_gpu { GPU_COPIES - CPU_COPIES } else { 0 });
    let terms = Terms { frame: canvas, keeps, on_the_gpu, resident: on_the_gpu, stays: false };
    let asked = Asked::new(goes_on);
    let (mut reader, mut cpu, mut gpu) = (Reader::new(&project, &asked, terms), Walk::new(terms.on_the_cpu()), terms.on_the_gpu());
    let takes = largest_layer(cache_budget(job)) / BYTES_PER_PIXEL;
    let (mut past, mut turn) = (Past::default(), Turn { takes, frames: VecDeque::new(), cached: Cached::default() });
    let written = (0..settings.frame_count(comp)).map(|frame| match settings.sample(comp, frame) {
        FrameSample::Progressive(at) => (at, None),
        FrameSample::Fields { first, second, .. } => (first, Some(second)),
    });
    let frames: Box<dyn Iterator<Item = (Tick, Option<Tick>)>> = match at {
        Some(at) => Box::new(at.iter().map(|at| (*at, None))),
        None => Box::new(written),
    };
    for (first, second) in frames {
        let mut shown = Shows::new();
        for ctx in std::iter::once(first).chain(second).filter_map(|at| renderer.eval_ctx(job.item.comp, at)) {
            let layers = reader.frame(&renderer, &ctx);
            let on_the_gpu = gpu.iter_mut().flatten().map(|gpu| gpu.past_a_plain_frame(&layers)).max().unwrap_or(0);
            let on_the_cpu = cpu.past_a_plain_frame(&layers);
            past.held = past.held.max(on_the_gpu).max(on_the_cpu.saturating_sub(more));
            past.on_the_cpu = past.on_the_cpu.max(on_the_cpu);
            past.layers = gpu.iter().flatten().chain([&cpu]).map(|walk| walk.layers).fold(past.layers, u64::max);
            shown.append(&mut cpu.shown);
        }
        turn.goes_on(shown);
        asked.next()?;
    }
    Ok(Past { cached: turn.cached, ..past })
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::exporter::PREVIEW_COPIES;
    use crate::exporter::tests::{Step, project_of, run, with_job};
    use crate::test_plugin;
    use effectcraft_automation::Backend;
    use effectcraft_engine::effects::{EffectCtx, EffectEnv};
    use effectcraft_engine::project::render_queue::{ProxyUse, RenderQueueItem, TimeSpan};
    use effectcraft_media::MediaPool;
    use serde_json::{Value, json};
    use std::sync::Arc;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::time::Duration;

    const FULL_HD: (u32, u32) = (1920, 1080);
    const FOUR_K: (u32, u32) = (3840, 2160);

    fn comp(name: &str, (width, height): (u32, u32)) -> Step {
        ("comp.new", json!({"name": name, "width": width, "height": height, "duration": 2, "frameRate": 10}))
    }

    fn solid(comp: &str, name: &str, (width, height): (u32, u32)) -> Step {
        ("layer.newSolid", json!({"comp": comp, "name": name, "color": "#ff8040", "width": width, "height": height}))
    }

    /// An effect and the values it has.
    type Effect<'e> = (&'e str, &'e [(&'e str, f64)]);

    fn effect(comp: &str, layer: &str, effect: &str, values: &[(&str, f64)]) -> Vec<Step> {
        after(comp, layer, 0, &[(effect, values)])
    }

    /// `layer` given `effects` after so many it has.
    fn after(comp: &str, layer: &str, has: usize, effects: &[Effect]) -> Vec<Step> {
        let apply = |(n, (effect, values)): (usize, &Effect)| {
            let set = |&(path, value): &(&str, f64)| {
                let path = format!("effects/#{}/{path}", has + n + 1);
                ("prop.set", json!({"comp": comp, "layer": layer, "path": path, "value": value}))
            };
            std::iter::once(("effect.apply", json!({"comp": comp, "layers": [layer], "effect": effect}))).chain(values.iter().map(set)).collect::<Vec<_>>()
        };
        effects.iter().enumerate().flat_map(apply).collect()
    }

    /// `layer` inverted, by another part on every frame.
    fn fading(layer: &str) -> Vec<Step> {
        let part = |(time, value)| key_of(layer, "effects/#1/blend", time, json!(value));
        effect("Main", layer, INVERT[0], &[]).into_iter().chain([(0.0, 0), (2.0, 100)].map(part)).collect()
    }

    /// `Main` with a solid as large for each of `names`, which has such `effects`.
    fn solids(names: &[&str], effects: &dyn Fn(&str) -> Vec<Step>) -> Vec<Step> {
        let layer = |name: &&str| [vec![solid("Main", name, FOUR_K)], effects(name)].concat();
        [vec![comp("Main", FOUR_K)], names.iter().flat_map(layer).collect()].concat()
    }

    /// The copies a preview's frame of `steps` is counted at, with the frame before it. A plain one holds less than an export's.
    fn previewed(steps: Vec<Step>) -> f64 {
        let mut project = project_of(steps);
        project.1.settings.time_span = TimeSpan::Custom { start: Tick::from_seconds_f64(1.0), end: Tick::from_seconds_f64(1.2) };
        copies(&project, 0)[1] - (GPU_COPIES - PREVIEW_COPIES) as f64
    }

    fn key(path: &str, time: f64, value: impl Into<Value>) -> Step {
        key_of("A", path, time, value.into())
    }

    fn key_of(layer: &str, path: &str, time: f64, value: Value) -> Step {
        ("prop.addKey", json!({"comp": "Main", "layer": layer, "path": path, "time": time, "value": value}))
    }

    /// `layer` with its `edge`, which is `in` or `out`, so many seconds on.
    fn cut(layer: &str, edge: &str, seconds: f64) -> Step {
        ("layer.timing", json!({"comp": "Main", "layers": [layer], edge: seconds}))
    }

    /// `layer` keyed to stand at `place` at `time`.
    fn at(comp: &str, layer: &str, time: f64, place: [f64; 2]) -> Step {
        ("prop.addKey", json!({"comp": comp, "layer": layer, "path": "transform/position", "time": time, "value": place}))
    }

    /// `layer` moved by so many pixels a second from the middle of the composition, with motion blur on.
    fn moving(comp: &str, (width, height): (u32, u32), layer: &str, [across, down]: [f64; 2]) -> Vec<Step> {
        let from = [f64::from(width) / 2.0, f64::from(height) / 2.0];
        vec![
            at(comp, layer, 0.0, from),
            at(comp, layer, 1.0, [from[0] + across, from[1] + down]),
            ("layer.setSwitch", json!({"comp": comp, "layers": [layer], "switch": "motionBlur", "value": true})),
            ("comp.setSwitch", json!({"comp": comp, "switch": "motionBlur", "value": true})),
        ]
    }

    /// A shape of `shape` pixels with `effects` that moves `across` so many pixels a second in a composition of `size`, and
    /// that composition collapsed into `Main`, where it moves `down` so many. `samples` are those a frame and at the most.
    fn collapsing(size: (u32, u32), shape: (u32, u32), effects: &[&str], [across, down]: [f64; 2], samples: [u32; 2]) -> Vec<Step> {
        let settings = |comp: &str| ("comp.settings", json!({"comp": comp, "motionBlurSamples": samples[0], "adaptiveSampleLimit": samples[1]}));
        let middle = [f64::from(size.0) / 2.0, f64::from(size.1) / 2.0];
        let rect = json!({"comp": "N0", "name": "A", "kind": "rect", "size": [shape.0, shape.1], "position": middle});
        let mut steps = vec![comp("N0", size), settings("N0"), ("layer.newShape", rect)];
        steps.extend(effects.iter().flat_map(|id| effect("N0", "A", id, &[])));
        steps.extend(moving("N0", size, "A", [across, 0.0]));
        steps.extend([comp("Main", size), settings("Main"), ("layer.addItem", json!({"comp": "Main", "item": "N0", "time": 0.0}))]);
        steps.push(("layer.setSwitch", json!({"comp": "Main", "layers": ["N0"], "switch": "collapse", "value": true})));
        steps.extend(moving("Main", size, "N0", [0.0, down]));
        steps
    }

    /// A composition `Main` of `size` that shows as many layers of that size, each with an effect of its own.
    pub(crate) fn layers(size: (u32, u32), effects: &[(&str, &[(&str, f64)])]) -> Vec<Step> {
        let names = ["A", "B", "C", "D", "E", "F", "G", "H"];
        let layer = |(name, (id, values)): (&&str, &(&str, &[(&str, f64)]))| [vec![solid("Main", name, size)], effect("Main", name, id, values)].concat();
        [vec![comp("Main", size)], names.iter().zip(effects).flat_map(layer).collect()].concat()
    }

    /// A composition of `size` that shows as many solids of that size, the first of them `blurred`.
    fn filled(name: &str, size: (u32, u32), solids: usize, blurred: bool) -> Vec<Step> {
        let mut steps = vec![comp(name, size)];
        steps.extend((0..solids).map(|layer| solid(name, &format!("A{layer}"), size)));
        steps.extend(if blurred { effect(name, "A0", "ec.blur.gaussian", LARGE) } else { Vec::new() });
        steps
    }

    /// So many `deep` compositions, each of which shows the one before it alone, over one that shows a blurred solid.
    fn chain(prefix: &str, deep: usize, collapsed: bool) -> Vec<Step> {
        let name = |level: usize| format!("{prefix}{level}");
        let mut steps = filled(&name(0), (64, 36), 1, true);
        for level in 1..=deep {
            steps.extend(showing(&name(level), (64, 36), &[&name(level - 1)]));
            steps.push(("layer.setSwitch", json!({"comp": name(level), "layers": [1], "switch": "collapse", "value": collapsed})));
        }
        steps
    }

    /// A composition of `size` that shows each of `items`.
    fn showing(name: &str, size: (u32, u32), items: &[&str]) -> Vec<Step> {
        let shown = items.iter().map(|item| ("layer.addItem", json!({"comp": name, "item": item, "time": 0.0})));
        std::iter::once(comp(name, size)).chain(shown).collect()
    }

    /// Compositions nested so many `deep` under `Main`, the innermost of which shows a solid, blurred as `blurred` says.
    /// With `filled` each of the others shows one below the composition it holds.
    fn nest(deep: usize, filled: bool, blurred: bool) -> Vec<Step> {
        let mut steps = vec![comp("N0", FOUR_K), solid("N0", "A", FOUR_K)];
        if blurred {
            steps.extend(effect("N0", "A", "ec.blur.gaussian", LARGE));
        }
        for level in 1..=deep {
            let name = if level == deep { "Main".to_string() } else { format!("N{level}") };
            steps.push(comp(&name, FOUR_K));
            steps.extend(filled.then(|| solid(&name, "A", FOUR_K)));
            steps.push(("layer.addItem", json!({"comp": name, "item": format!("N{}", level - 1), "time": 0.0})));
        }
        steps
    }

    const LARGE: &[(&str, f64)] = &[("blurriness", 200.0)];

    const INVERT: &[&str] = &["ec.channel.invert"];

    /// The samples of a new composition's motion blur, a frame and at the most.
    const DEFAULT: [u32; 2] = [16, 128];

    /// [`walked`] for a caller that never stops it.
    pub(crate) fn most_past(job: &ExportJob, on_the_gpu: bool, keeps: u64) -> Past {
        walked(job, on_the_gpu, keeps, None, &mut || Ok(())).expect("nothing stops the count")
    }

    /// The copies of its bytes a frame of the job is counted at, on the CPU and on the GPU, where the allocator keeps
    /// what it is given back up to `keeps` pixels.
    fn copies((project, item): &(Arc<Project>, RenderQueueItem), keeps: u64) -> [f64; 2] {
        let comp = project.comp(item.comp).expect("the composition");
        let frame = pixels(scaled((comp.width, comp.height), item.settings.effective_scale(comp))) as f64;
        let past = |on_the_gpu| with_job(project, item, |job| most_past(job, on_the_gpu, keeps)).held as f64 / frame;
        [CPU_COPIES as f64 + past(false), GPU_COPIES as f64 + past(true)]
    }

    const A_MAC: u64 = (128 << 20) / BYTES_PER_PIXEL;

    /// A reader that nobody stops.
    fn reader_of(project: &Project) -> Reader<'_, 'static> {
        let asked = Asked::new(Box::leak(Box::new(|| Ok(()))));
        Reader::new(project, Box::leak(Box::new(asked)), Terms::default())
    }

    /// No less than was measured, so an export that is let in has its memory; and not much more, so none is refused that
    /// has room.
    #[test]
    fn every_kind_of_frame_is_counted_at_no_less_than_it_was_measured_to_take_and_not_much_more() {
        let one = |id, values| layers(FOUR_K, &[(id, values)]);
        let channel: &[_] = &[("redBlurriness", 200.0), ("greenBlurriness", 200.0), ("blueBlurriness", 200.0), ("alphaBlurriness", 200.0)];
        let gaussian = ("ec.blur.gaussian", LARGE);
        let switch = |layer: &str, switch: &str| ("layer.setSwitch", json!({"comp": "Main", "layers": [layer], "switch": switch, "value": true}));
        let collapse = switch("N0", "collapse");
        let multiply = ("layer.setBlendMode", json!({"comp": "Main", "layers": ["N0"], "mode": "Multiply"}));
        let matte = ("layer.trackMatte", json!({"comp": "Main", "layers": ["A"], "op": "alpha"}));
        let plain = || vec![comp("Main", FOUR_K), solid("Main", "A", FOUR_K)];
        let adjusted = [vec![solid("Main", "J", FOUR_K), switch("J", "adjustment")], effect("Main", "J", "ec.blur.gaussian", LARGE)].concat();
        let shadowed = ("layer.style.add", json!({"comp": "Main", "layer": "A", "style": "dropShadow"}));
        let map = ("prop.set", json!({"comp": "Main", "layer": "A", "path": "effects/#1/blurLayer", "value": 1}));
        let kinds = [
            ("one layer", plain(), 2.45, 7.49),
            ("a small gaussian blur", one("ec.blur.gaussian", &[("blurriness", 10.0)]), 5.51, 11.70),
            ("a large one", one("ec.blur.gaussian", LARGE), 6.89, 16.26),
            ("three layers of it", layers(FOUR_K, &[gaussian; 3]), 6.89, 18.51),
            ("a fast box blur", one("ec.blur.fastbox", &[("radius", 100.0)]), 6.90, 16.52),
            ("a directional blur", one("ec.blur.directional", &[("length", 500.0)]), 6.15, 16.31),
            ("a channel blur", one("ec.blur.channel", channel), 7.58, 19.18),
            ("a compound blur", [one("ec.blur.compound", &[("maximumBlur", 200.0)]), vec![map.clone()]].concat(), 14.43, 15.33),
            ("a camera lens blur", one("ec.blur.cameralens", &[("blurRadius", 200.0)]), 9.23, 15.31),
            ("a cross blur", one("ec.blur.cccross", &[("radiusX", 100.0), ("radiusY", 100.0)]), 8.38, 18.01),
            ("a fast radial blur", one("ec.blur.ccradialfast", &[("amount", 100.0)]), 10.44, 29.66),
            ("a glow", one("ec.stylize.glow", &[("radius", 200.0)]), 8.39, 18.09),
            ("a drop shadow", one("ec.perspective.dropshadow", &[("softness", 200.0)]), 8.40, 18.24),
            ("a nest two deep", nest(2, false, false), 4.46, 8.51),
            ("four deep", nest(4, false, false), 6.46, 8.51),
            ("four deep, each with a layer, and a blur", nest(4, true, true), 10.90, 24.33),
            ("collapsed transformations", [nest(1, false, false), vec![collapse.clone()]].concat(), 2.45, 7.49),
            ("collapsed and multiplied", [nest(1, false, false), vec![collapse, multiply]].concat(), 3.46, 8.51),
            ("motion blur", [plain(), moving("Main", FOUR_K, "A", [3840.0, 2160.0])].concat(), 3.46, 8.55),
            ("motion blur of a shape that has an effect", collapsing(FOUR_K, FOUR_K, INVERT, [8.0, 0.0], DEFAULT), 20.61, 29.45),
            ("a track matte", [plain(), vec![solid("Main", "M", FOUR_K), matte.clone()]].concat(), 5.46, 12.78),
            ("a track matte of two blurs", [layers(FOUR_K, &[gaussian; 2]), vec![matte]].concat(), 9.85, 20.92),
            (
                "a layer that keeps the transparency below it",
                [plain(), vec![solid("Main", "B", FOUR_K), switch("B", "preserveTransparency")]].concat(),
                3.45,
                12.06,
            ),
            ("a blur on an adjustment layer", [plain(), adjusted].concat(), 6.45, 13.93),
            ("three blurs in one scene", [layers(FOUR_K, &[gaussian; 3]), ["A", "B", "C"].map(|layer| switch(layer, "threeD")).to_vec()].concat(), 9.84, 27.34),
            ("a layer style", vec![comp("Main", FOUR_K), solid("Main", "A", (3072, 1728)), shadowed], 6.60, 13.52),
            ("five echoes", one("ec.time.echo", &[("numberOfEchoes", 5.0)]), 21.46, 45.75),
        ];
        // The other formats write in up to this much more than the PNGs these were measured with.
        const FORMAT: f64 = 0.9;
        for (kind, steps, cpu, gpu) in kinds {
            let [on_the_cpu, on_the_gpu] = copies(&project_of(steps), A_MAC);
            assert!((cpu + FORMAT..cpu + 3.5).contains(&on_the_cpu), "{kind} took {cpu} on the CPU and is counted at {on_the_cpu}");
            assert!((gpu + FORMAT..gpu + 6.5).contains(&on_the_gpu), "{kind} took {gpu} on the GPU and is counted at {on_the_gpu}");
        }
        let compound = ("ec.blur.compound", [("maximumBlur", 100.0)]);
        let heaviest = [compound, ("ec.stylize.glow", [("radius", 100.0)]), ("ec.blur.cameralens", [("blurRadius", 100.0)])];
        let heaviest = layers(FULL_HD, &heaviest.each_ref().map(|(id, values)| (*id, values.as_slice())));
        let animate = |layer: &str, from: f64, to: f64| {
            [(0.0, from), (1.0, to)].map(|(time, radius)| {
                let key = json!({"comp": "Main", "layer": layer, "path": "effects/#1/blurriness", "time": time, "value": radius});
                ("prop.addKey", key)
            })
        };
        let four = [animate("A", 60.0, 160.0), animate("B", 80.0, 180.0), animate("C", 100.0, 200.0), animate("D", 120.0, 220.0)].concat();
        let one = animate("A", 200.0, 60.0).to_vec();
        let mixed = [
            ("the three heaviest together at 1080p", [heaviest, vec![map]].concat(), 25.02, 32.80),
            ("four radii that are animated", [layers(FOUR_K, &[gaussian; 4]), four].concat(), 5.05, 37.37),
            ("one, at 1080p", [layers(FULL_HD, &[gaussian]), one].concat(), 6.13, 26.60),
        ];
        for (kind, steps, cpu, gpu) in mixed {
            let [on_the_cpu, on_the_gpu] = copies(&project_of(steps), A_MAC);
            assert!(on_the_cpu > cpu + FORMAT && on_the_gpu > gpu + FORMAT, "{kind} took {cpu} and {gpu}, and are counted at {on_the_cpu} and {on_the_gpu}");
        }
    }

    /// A composition that keeps its resolution is drawn whole in an export at half the size, so such a frame holds as much as
    /// one of half the size that shows it. Each was measured over one frame and over four, as an export at half the size.
    #[test]
    fn a_composition_that_keeps_its_resolution_is_counted_at_no_less_than_it_was_measured_to_take() {
        const HALF: f64 = 0.5;
        let blended = |mode: &str| {
            let switch = ("comp.setSwitch", json!({"comp": "Main", "switch": "frameBlending", "value": true}));
            vec![switch, ("layer.frameBlending", json!({"comp": "Main", "layers": ["N0"], "mode": mode}))]
        };
        let given = || vec![("essential.set", json!({"comp": "Main", "layer": 1, "control": "Seen", "value": 60}))];
        let blurred = || effect("Main", "N0", "ec.blur.gaussian", LARGE);
        let kinds = [
            ("one layer", false, vec![], 9.46, 28.68),
            ("one layer, blurred", true, vec![], 27.20, 64.63),
            ("blurred by the layer that shows it", false, blurred(), 27.20, 47.40),
            ("both blurred", true, blurred(), 27.21, 64.62),
            ("given a value", false, given(), 9.46, 25.16),
            ("given a value, and blurred by the layer that gives it", false, [given(), blurred()].concat(), 27.20, 44.78),
            ("one layer, blurred, given a value", true, given(), 27.20, 54.65),
            ("two frames mixed", false, blended("frameMix"), 13.46, 29.99),
            ("two blurred ones mixed", true, blended("frameMix"), 27.20, 62.19),
            ("two with a value mixed", false, [given(), blended("frameMix")].concat(), 13.47, 28.62),
            ("two blended by their motion", false, blended("pixelMotion"), 16.62, 30.92),
            ("two blurred ones blended by their motion", true, blended("pixelMotion"), 30.32, 62.10),
        ];
        for (kind, blurs, more, cpu, gpu) in kinds {
            // Its frames are 0.4 s apart, so those of `Main` lie between two of them.
            let scene = |keeps: bool, main: (u32, u32)| {
                let mut steps = filled("N0", FOUR_K, 1, blurs);
                steps[0].1["preserveResolution"] = json!(keeps);
                steps[0].1["frameRate"] = json!(4);
                steps.push(("essential.addProperty", json!({"comp": "N0", "layer": "A0", "path": "transform/opacity", "name": "Seen"})));
                [steps, showing("Main", main, &["N0"]), more.clone()].concat()
            };
            let mut halved = project_of(scene(true, FOUR_K));
            halved.1.settings.resolution = HALF;
            let counted = copies(&halved, A_MAC);
            for (took, counted) in [cpu, gpu].into_iter().zip(counted) {
                assert!((took + 0.9..took * 1.65).contains(&counted), "{kind} took {took} and is counted at {counted}");
            }
            // The layer that shows it is drawn from it as it is, and so are the layer's own effects.
            assert_eq!(counted, copies(&project_of(scene(false, FULL_HD)), A_MAC), "{kind}, and the same in a frame of half the size");
        }
    }

    /// The GPU's compositor has canvases, clear ones and textures to work in for every size there is, and nothing of the frame
    /// before serves for another. Each was measured over one frame and over eight, with the allocator keeping what it is given
    /// back and with it keeping nothing.
    #[test]
    fn compositions_of_other_sizes_than_the_frame_are_counted_at_no_less_than_they_took_on_the_gpu() {
        const SMALLER: (u32, u32) = (1440, 810);
        const LARGER: (u32, u32) = (2880, 1620);
        const TURNED: (u32, u32) = (1080, 1920);
        let one = |size: (u32, u32), solids: usize, blurs: bool, over: Vec<Step>| {
            [filled("N0", size, solids, blurs), showing("Main", FULL_HD, &["N0"]), over].concat()
        };
        let beside = |sizes: &[(u32, u32)], solids: usize, blurs: bool| {
            let names = ["N0", "N1", "N2"];
            let each = names.iter().zip(sizes).flat_map(|(name, size)| filled(name, *size, solids, blurs));
            each.chain(showing("Main", FULL_HD, &names[..sizes.len()])).collect::<Vec<_>>()
        };
        let within = |outer: (u32, u32), inner: (u32, u32), blurs: bool| {
            [filled("N0", inner, 1, blurs), showing("N1", outer, &["N0"]), showing("Main", FULL_HD, &["N1"])].concat()
        };
        let over = |id: &str, values: &[(&str, f64)]| effect("Main", "N0", id, values);
        let blur = || over("ec.blur.gaussian", LARGE);
        let kinds = [
            ("one", one(FOUR_K, 1, false, vec![]), 28.67, 27.23),
            ("one of two layers", one(FOUR_K, 2, false, vec![]), 41.31, 39.36),
            ("one of seven", one(FOUR_K, 7, false, vec![]), 105.18, 83.67),
            ("one of a blurred layer", one(FOUR_K, 1, true, vec![]), 64.64, 57.69),
            ("one of seven, one of which is blurred", one(FOUR_K, 7, true, vec![]), 100.92, 93.58),
            ("a smaller one of a blurred layer", one(SMALLER, 1, true, vec![]), 15.76, 15.30),
            ("one, turned on its side, of a blurred layer", one(TURNED, 1, true, vec![]), 22.77, 21.62),
            ("one that is blurred", one(FOUR_K, 1, false, blur()), 46.95, 45.51),
            ("one that is inverted", one(FOUR_K, 1, false, over(INVERT[0], &[])), 36.87, 35.37),
            ("one that glows", one(FOUR_K, 1, false, over("ec.stylize.glow", &[("radius", 200.0)])), 52.97, 51.45),
            ("one of the frame's size that is blurred", one(FULL_HD, 1, false, blur()), 13.82, 13.81),
            ("two alike", beside(&[FOUR_K; 2], 1, false), 38.22, 36.31),
            ("two sizes", beside(&[FOUR_K, LARGER], 1, false), 39.35, 37.35),
            ("two sizes, blurred", beside(&[FOUR_K, LARGER], 1, true), 77.43, 69.15),
            ("three sizes", beside(&[LARGER, FOUR_K, SMALLER], 1, false), 45.23, 39.66),
            ("two, one of which is turned on its side", beside(&[TURNED, FULL_HD], 1, false), 14.58, 14.57),
            ("the same of two layers each, one of them blurred", beside(&[TURNED, FULL_HD], 2, true), 33.66, 31.19),
            ("one in another", within(LARGER, FOUR_K, false), 33.26, 31.81),
            ("one in a larger one", within(FOUR_K, LARGER, false), 26.22, 24.78),
            ("one in another, blurred", within(LARGER, FOUR_K, true), 69.22, 62.69),
        ];
        for (kind, steps, kept, dropped) in kinds {
            let project = project_of(steps);
            for (took, keeps) in [(kept, A_MAC), (dropped, 0)] {
                let counted = copies(&project, keeps)[1];
                assert!((took + 0.9..took * 1.65).contains(&counted), "{kind} took {took} and is counted at {counted}");
            }
        }
    }

    /// Twenty compositions that each show the next one twenty times come to more layers than any memory holds. A composition is
    /// read once for all the layers that show it alike, and the walk of it is added for each.
    #[test]
    fn a_composition_that_many_layers_show_is_read_once() {
        const TIMES: usize = 20;
        let deep = |levels: usize, collapsed: bool| {
            let mut steps = filled("N0", (64, 36), TIMES, false);
            for level in 1..levels {
                let name = if level + 1 == levels { "Main".to_string() } else { format!("N{level}") };
                let shown = format!("N{}", level - 1);
                steps.extend(showing(&name, (64, 36), &[shown.as_str(); TIMES]));
                let layers = (1..=TIMES).collect::<Vec<_>>();
                steps.push(("layer.setSwitch", json!({"comp": name, "layers": layers, "switch": "collapse", "value": collapsed})));
            }
            let (project, mut item) = project_of(steps);
            item.settings.time_span = TimeSpan::Custom { start: Tick::ZERO, end: Tick::from_seconds_f64(0.1) };
            (project, item)
        };
        let read = |(project, item): &(Arc<Project>, RenderQueueItem), on_the_gpu: bool, most: usize| {
            let mut asked = 0;
            let mut goes_on = || {
                asked += 1;
                if asked < most { Ok(()) } else { Err("stopped".to_string()) }
            };
            let counted = with_job(project, item, |job| walked(job, on_the_gpu, 0, None, &mut goes_on));
            (counted, asked)
        };
        let small = pixels((64, 36));
        for (levels, on_the_gpu) in [(3, false), (4, false), (4, true)] {
            let project = deep(levels, false);
            let (counted, asked) = read(&project, on_the_gpu, 1000);
            let past = counted.expect("a layer is read once for all that show it");
            assert_eq!(asked, TIMES * levels + 1, "each layer of each composition is read, and the frame is one more");
            // As much as each of them read by itself comes to: a canvas for each level, and all of the layers in the caches.
            assert_eq!((past.on_the_cpu, past.layers), (small * (levels as u64 - 1), small * layers_of(TIMES, levels)));
        }
        // Compositions that are collapsed are each read where they stand, so whoever waits is asked at each of their layers.
        let (counted, asked) = read(&deep(4, true), false, 100);
        assert_eq!((counted, asked), (Err("stopped".into()), 100), "a frame is stopped while it is read");
    }

    /// The layers that so many levels of compositions come to which each show `times` layers.
    fn layers_of(times: usize, levels: usize) -> u64 {
        (1..=levels as u32).map(|level| (times as u64).pow(level)).sum()
    }

    #[test]
    fn a_frame_with_more_layers_than_can_be_counted_ends_the_count_in_words() {
        let (project, item) = project_of(filled("Main", (64, 36), 20, false));
        let renderer = Renderer::new(&project, &effectcraft_render::NoFootage, RenderOpts::default());
        let ctx = renderer.eval_ctx(item.comp, Tick::ZERO).expect("the composition");
        let mut goes_on = || Ok(());
        let asked = Asked::new(&mut goes_on);
        let mut reader = Reader::new(&project, &asked, Terms::default());
        asked.read.set(READ_A_FRAME - 20);
        assert_eq!(reader.frame(&renderer, &ctx).len(), 20, "as many as there may be");
        asked.next().expect("the next frame begins with none read");
        asked.read.set(READ_A_FRAME - 5);
        assert_eq!(reader.frame(&renderer, &ctx).len(), 5);
        assert_eq!(asked.next(), Err(too_many()));
        assert_eq!(asked.next(), Err(too_many()), "it ends once");
    }

    /// One reading serves only the layers that show a composition alike: two that show it each in its own way count as two
    /// compositions with the same in them do.
    #[test]
    fn a_composition_shown_in_two_ways_counts_as_two_of_them_do() {
        let blurred = |name: &str| {
            let mut steps = filled(name, FULL_HD, 1, true);
            steps[0].1["frameRate"] = json!(4);
            let radius = |(time, value): (f64, f64)| {
                ("prop.addKey", json!({"comp": name, "layer": "A0", "path": "effects/#1/blurriness", "time": time, "value": value}))
            };
            steps.extend([(0.0, 200.0), (1.0, 0.0)].map(radius));
            steps.push(("essential.addProperty", json!({"comp": name, "layer": "A0", "path": "effects/#1/blurriness", "name": "Blur"})));
            steps
        };
        let of_the_first = |command, mut params: Value| {
            params["comp"] = json!("Main");
            params["layer"] = json!(1);
            params["layers"] = json!([1]);
            vec![(command, params)]
        };
        let ways = [
            ("alike", vec![]),
            ("one of them later", vec![]),
            ("one with a value", of_the_first("essential.set", json!({"control": "Blur", "value": 20}))),
            ("one of blended frames", of_the_first("layer.frameBlending", json!({"mode": "frameMix"}))),
            ("one with a style", of_the_first("layer.style.add", json!({"style": "dropShadow"}))),
            ("one that is blurred itself", of_the_first("effect.apply", json!({"effect": "ec.blur.gaussian"}))),
            ("one that is collapsed", of_the_first("layer.setSwitch", json!({"switch": "collapse", "value": true}))),
        ];
        for (way, steps) in ways {
            let blending = ("comp.setSwitch", json!({"comp": "Main", "switch": "frameBlending", "value": true}));
            let shows = |items: [&str; 2]| {
                let mut main = showing("Main", FULL_HD, &items);
                main[2].1["time"] = json!(if way == "one of them later" { 0.5 } else { 0.0 });
                project_of([blurred("N0"), blurred("N1"), main, vec![blending.clone()], steps.clone()].concat())
            };
            let [same, two] = [["N0", "N0"], ["N0", "N1"]].map(|items| copies(&shows(items), 0));
            assert_eq!(same, two, "{way}");
        }
    }

    /// A precomp layer with masks or layer styles is drawn on the CPU, not on the GPU, as EffectCraft's own compositor
    /// has it (`crates/gpu/src/walk.rs`, `draw_precomp`). So its composition is counted as the CPU draws it, and not with
    /// the textures a GPU keeps of a composition it draws itself: fewer of them are alive together, at any size the
    /// composition has. A mask of the precomp layer says it on its own: a style adds a canvas of its own over the same
    /// rule, more at the size of the layer that has it than the rule takes away.
    #[test]
    fn a_masked_precomp_layer_is_counted_as_the_cpu_draws_it() {
        let shown = |extra: &[Step]| copies(&project_of([filled("N0", FOUR_K, 1, false), showing("Main", (64, 36), &["N0"]), extra.to_vec()].concat()), 0)[1];
        let plain = shown(&[]);
        let masked = shown(&[("mask.new", json!({"comp": "Main", "layer": 1, "vertices": [[0, 0], [60, 0], [60, 60]], "closed": true}))]);
        assert!(masked < plain - 1000.0, "{plain} without the mask and {masked} with it, where the composition behind should be counted as the CPU draws it");
    }

    /// The same of what the compositions make of it that show it: the scale it is drawn at, and whether it is drawn at all.
    #[test]
    fn a_composition_shown_in_two_compositions_counts_as_two_of_them_do() {
        let at_two_scales = |inner: &str| {
            let mut keeping = showing("K", FULL_HD, &[inner]);
            keeping[0].1["preserveResolution"] = json!(true);
            [filled("N0", FULL_HD, 1, true), filled("M0", FULL_HD, 1, true), keeping, showing("L", FULL_HD, &["N0"])].concat()
        };
        let chains = || [chain("N", DEEPEST, false), chain("M", DEEPEST, false)].concat();
        let (last, deeper, other) = (format!("N{}", DEEPEST - 1), format!("N{DEEPEST}"), format!("M{DEEPEST}"));
        for (way, same, two) in [
            ("at two scales", (at_two_scales("N0"), ["L", "K"]), (at_two_scales("M0"), ["L", "K"])),
            ("the larger first", (at_two_scales("N0"), ["K", "L"]), (at_two_scales("M0"), ["K", "L"])),
            ("too deep for one", (chains(), [&last, &deeper]), (chains(), [&last, &other])),
            ("too deep for the first", (chains(), [&deeper, &last]), (chains(), [&other, &last])),
        ] {
            let [same, two] = [same, two].map(|(steps, items)| {
                let mut project = project_of([steps, showing("Main", (64, 36), &items)].concat());
                project.1.settings.resolution = 0.5;
                copies(&project, 0)
            });
            assert_eq!(same, two, "{way}");
        }
    }

    /// EffectCraft has an empty canvas of a composition that is nested deeper than it draws any.
    #[test]
    fn a_composition_nested_deeper_than_any_is_drawn_counts_its_canvas_alone() {
        let [last, deeper, deepest] = [DEEPEST, DEEPEST + 1, DEEPEST + 9].map(|deep| {
            let (project, item) = project_of(chain("N", deep, false));
            let drawn = Renderer::new(&project, &effectcraft_render::NoFootage, RenderOpts::default()).comp_frame(item.comp, Tick::ZERO);
            (drawn.data.iter().any(|pixel| *pixel != [0.0; 4]), copies(&(project, item), 0))
        });
        assert_eq!((last.0, deeper.0), (true, false), "how deep EffectCraft draws one");
        assert_eq!(deeper.1, deepest.1);
        assert!(last.1[0] > deeper.1[0] + 1.0, "{last:?} for one whose blur is drawn, and {deeper:?} for one whose blur is not");
        // A collapsed one has a canvas of its own where EffectCraft no longer draws it straight onto the one it is on, whichever
        // way the outermost of them is shown.
        for blended in [false, true] {
            let [flat, last, deeper] = [1, MAX_COLLAPSE_DEPTH + 1, MAX_COLLAPSE_DEPTH + 2].map(|deep| {
                let outermost = format!("N{deep}");
                let ways = vec![
                    ("comp.setSwitch", json!({"comp": outermost, "switch": "frameBlending", "value": true})),
                    ("layer.frameBlending", json!({"comp": outermost, "layers": [1], "mode": "frameMix"})),
                    ("layer.setSwitch", json!({"comp": outermost, "layers": [1], "switch": "collapse", "value": false})),
                ];
                copies(&project_of([chain("N", deep, true), if blended { ways } else { vec![] }].concat()), 0)[0]
            });
            assert_eq!((last, deeper), (flat, flat + 1.0), "the outermost blends its frames: {blended}");
        }
    }

    /// A project may say any number of where a layer is.
    #[test]
    fn a_layer_that_moves_past_every_number_is_counted() {
        for far in [1e19, 1e25, 1e300, -1e300] {
            let steps = collapsing((640, 360), (320, 180), INVERT, [far, far], [16, 16]);
            assert!(copies(&project_of(steps), 0)[0] > 4.0, "{far} pixels a second");
        }
        // One larger than any number of pixels is not small again.
        let [large, larger] = [1 << 20, u32::MAX].map(|side| copies(&project_of(collapsing((640, 360), (side, 360), INVERT, [8.0, 8.0], [16, 16])), 0)[0]);
        assert!(larger > large * 4000.0, "{large} and {larger}");
    }

    /// What was alive at once in such an export on the CPU, where nothing is kept of what is given back: a picture of the
    /// shape for every sample a frame, the one they are averaged into, and the canvas. Where the composition moves too
    /// there are three canvases more.
    #[test]
    fn a_layer_that_changes_while_the_shutter_is_open_holds_all_it_shows_meanwhile() {
        let quarter = (960, 540);
        let text = ("layer.newText", json!({"comp": "Main", "name": "A", "text": "MOVING", "size": 960, "position": [0, 1080]}));
        let animated = [
            vec![comp("Main", FOUR_K), text, ("layer.addTextAnimator", json!({"comp": "Main", "layer": "A", "properties": ["position"]}))],
            vec![key("text/animators/#1/properties/position", 0.0, vec![0, 0]), key("text/animators/#1/properties/position", 1.0, vec![960, 0])],
            moving("Main", FOUR_K, "A", [0.0, 0.0]),
        ];
        // The one frame that is written opens its shutter a frame early, and shows `N0` a frame after that starts.
        let excursion = |places: [f64; 3], shutter: u32| {
            let from = json!({"comp": "Main", "shutterAngle": shutter, "shutterPhase": -360});
            let mut steps = collapsing(FULL_HD, FULL_HD, INVERT, [0.0, 0.0], DEFAULT);
            steps.retain(|(command, _)| *command != "prop.addKey");
            steps.iter_mut().filter(|(command, _)| *command == "layer.addItem").for_each(|(_, params)| params["time"] = json!(-0.1));
            steps.extend([0.0, 0.1, 0.2].into_iter().zip(places).map(|(time, x)| at("N0", "A", time, [x, 540.0])));
            steps.extend([("comp.settings", from), ("comp.workArea", json!({"comp": "Main", "start": 0.0, "end": 0.1}))]);
            steps
        };
        let half = ("prop.set", json!({"comp": "N0", "layer": "A", "path": "transform/scale", "value": [50, 50]}));
        // `N0` starts after its shape has come to rest by the time of `Main`, so what that shows is told by `N0`'s own time.
        let later = |flat: bool| {
            let mut steps = collapsing(FULL_HD, FULL_HD, INVERT, [8.0, 0.0], DEFAULT);
            for (command, params) in &mut steps {
                match *command {
                    "layer.addItem" => params["time"] = json!(1.5),
                    "prop.addKey" if params["comp"] == "N0" && params["time"] == 0.0 => params["time"] = json!(0.3),
                    "layer.setSwitch" if params["switch"] == "collapse" => params["value"] = json!(!flat),
                    _ => {}
                }
            }
            steps
        };
        let kinds = [
            ("a shape that moves", collapsing(FOUR_K, FOUR_K, INVERT, [8.0, 0.0], DEFAULT), 18.07),
            ("both", collapsing(FOUR_K, FOUR_K, INVERT, [8.0, 8.0], DEFAULT), 21.07),
            ("both, however far", collapsing(FOUR_K, FOUR_K, INVERT, [4800.0, 4800.0], [16, 16]), 21.07),
            ("both, of two effects", collapsing(FULL_HD, FULL_HD, &["ec.channel.invert", "ec.stylize.glow"], [2400.0, 2400.0], [16, 16]), 21.15),
            ("both, of 64 samples a frame", collapsing(FULL_HD, FULL_HD, INVERT, [8.0, 8.0], [64, 128]), 69.57),
            ("both, of a quarter of the frame", collapsing(FULL_HD, quarter, INVERT, [8.0, 8.0], DEFAULT), 8.33),
            ("a text moved by its animator", animated.concat(), 6.72),
            ("a shape back where it was before the shutter closes", excursion([960.0, 1000.0, 960.0], 720), 18.15),
            ("one that sets out late", excursion([960.0, 960.0, 1000.0], 400), 18.15),
            ("one at half its size", [collapsing(FULL_HD, FULL_HD, INVERT, [8.0, 0.0], DEFAULT), vec![half]].concat(), 5.31),
            ("one whose composition starts later", later(false), 18.15),
            ("the same with that composition not collapsed", later(true), 19.15),
        ];
        // The count has two copies for what writes the frame, and measured was a frame alone.
        for (kind, steps, alive) in kinds {
            let counted = copies(&project_of(steps), 0)[0] - 2.0;
            assert!((counted - alive).abs() < 0.1, "{kind} had {alive} alive and is counted at {counted}");
        }
        // Past that an allocator has kept the shape as it was placed and as its effect had it, grown to all of the
        // composition, and no canvas of ordinary motion blur.
        let both = project_of(collapsing(FOUR_K, FOUR_K, INVERT, [8.0, 8.0], DEFAULT));
        let kept = copies(&both, A_MAC)[0] - copies(&both, 0)[0];
        assert!((1.9..2.1).contains(&kept), "{kept} copies kept");
    }

    /// An expression of the time alone, which counts how often it is asked and may take so long to answer.
    #[derive(Default)]
    pub(crate) struct Clock {
        asked: AtomicUsize,
        takes: Duration,
    }

    impl Clock {
        pub(crate) fn that_takes(takes: Duration) -> Self {
            Self { takes, ..Self::default() }
        }

        pub(crate) fn asked(&self) -> usize {
            self.asked.load(Ordering::SeqCst)
        }
    }

    impl effectcraft_render::ExprHost for Clock {
        fn eval(&self, ctx: &EvalCtx, _: &Layer, _: &Property, _: &super::Value) -> Result<super::Value, String> {
            self.asked.fetch_add(1, Ordering::SeqCst);
            std::thread::sleep(self.takes);
            Ok(super::Value::Scalar(ctx.time.seconds() * 10.0))
        }
    }

    /// EffectCraft tells that a text or a shape shows something else by a key with all of the layer in it, which takes
    /// longer to make than the rest of a frame takes to count. What a time can change of it is all that is looked at here,
    /// and that is right only while it says what the key says: of every effect there is, as it is added and with a value
    /// animated, and of what moves by itself.
    #[test]
    fn a_text_or_a_shape_changes_when_its_cache_key_does() {
        let clock = Clock::default();
        // The layers move for the first of these times, their contents for the second, and nothing does at the third.
        let compared = |backend: &mut Backend, what: &str| {
            let project = backend.session().expect("a session").project.clone();
            let mut renderer = Renderer::new(&project, &effectcraft_render::NoFootage, RenderOpts::default());
            renderer.expr = Some(&clock);
            let (id, shown) = project.comps().next().expect("a composition");
            let mut reader = reader_of(&project);
            let drawn = shown.layers.iter().filter(|layer| matches!(layer.source, LayerSource::Text | LayerSource::Shape));
            let mut told = Vec::new();
            for (layer, seconds) in drawn.flat_map(|layer| [0.1, 0.6, 1.5].map(|seconds| (layer, seconds))) {
                let [first, later] = [seconds, seconds + 0.02].map(Tick::from_seconds_f64);
                let ctx = renderer.eval_ctx(*id, first).expect("the composition");
                let key = |at: Tick| cache::layer_key(&ctx.at(at), layer, 1.0, false, false);
                let visit = reader.visit(&renderer, &ctx, layer, None);
                let changes = visit.changes(first, std::iter::once(later));
                assert_eq!(changes, key(first).is_some() && key(first) != key(later), "{what}, on {} at {seconds}", layer.name);
                told.push((visit.content.is_some_and(|content| content.animated.is_some()), changes));
            }
            told
        };
        let place = |layer: &str| [(0.0, [0, 0]), (0.4, [40, 0])].map(|(time, value)| key_of(layer, "transform/position", time, json!(value)));
        let shape = ("layer.newShape", json!({"comp": "Main", "name": "S", "kind": "rect", "size": [200, 100], "position": [320, 180]}));
        let text = ("layer.newText", json!({"comp": "Main", "name": "T", "text": "A line", "size": 60}));
        let scene = || {
            let mut backend = Backend::headless(effectcraft_engine::Session::default());
            run(&mut backend, [vec![comp("Main", (640, 360)), shape.clone(), text.clone()], place("S").to_vec(), place("T").to_vec()].concat());
            backend
        };
        // A plugin's effect says nothing of what it reads.
        effectcraft_plugin::load_wasm(&test_plugin::module("craftbridge.test.changes"), "changes.wasm").expect("the module loads");
        let mut by_values = 0;
        for spec in effects::all() {
            let mut backend = scene();
            run(&mut backend, vec![("effect.apply", json!({"comp": "Main", "layers": ["S", "T"], "effect": spec.id}))]);
            let told = compared(&mut backend, spec.id);
            let alone = told.iter().all(|(by_values, _)| *by_values);
            assert!(!alone || spec.id.starts_with("ec."), "{} is a plugin's", spec.id);
            by_values += usize::from(alone);
            let Some(value) = spec.params.iter().find(|param| matches!(param.default, super::Value::Scalar(_))) else { continue };
            let path = format!("effects/#1/{}", value.id);
            run(&mut backend, ["S", "T"].iter().flat_map(|layer| [(0.5, 1), (1.0, 9)].map(|(time, value)| key_of(layer, &path, time, json!(value)))));
            compared(&mut backend, &format!("{} with {} animated", spec.id, value.id));
        }
        assert!(by_values > 200, "{by_values} effects are told by their values, and the others by the whole key");
        let animator = ("layer.addTextAnimator", json!({"comp": "Main", "layer": "T", "properties": ["position"]}));
        let selector = |kind: &str| vec![animator.clone(), ("text.addSelector", json!({"comp": "Main", "layer": "T", "animator": 1, "kind": kind}))];
        let item = |kind: &str| vec![("layer.addShapeItem", json!({"comp": "Main", "layer": "S", "kind": kind}))];
        let moved = |path: &str, layer: &str| vec![key_of(layer, path, 0.5, json!([0, 0])), key_of(layer, path, 1.0, json!([90, 0]))];
        let corners = json!([[0, 0], [90, 0], [90, 90]]);
        let masked = |mode: &str| {
            vec![
                ("mask.new", json!({"comp": "Main", "layer": "S", "vertices": corners, "closed": true})),
                ("layer.mask.motionBlur", json!({"comp": "Main", "layer": "S", "mask": 1, "mode": mode})),
                key_of("S", "masks/#1/feather", 0.5, json!([0, 0])),
                key_of("S", "masks/#1/feather", 1.0, json!([9, 9])),
            ]
        };
        let expression = |layer: &str, param: &str| {
            ("prop.setExpression", json!({"comp": "Main", "layer": layer, "path": format!("effects/#1/{param}"), "expression": "time * 10"}))
        };
        let with = |layer: &str, id: &str| ("effect.apply", json!({"comp": "Main", "layers": [layer], "effect": id}));
        let cloned = json!({"comp": "Main", "layer": "T", "kind": "clone", "points": [[0, 0], [90, 0]], "cloneTimeShift": 0.5});
        let by_another = ("prop.set", json!({"comp": "Main", "layer": "S", "path": "effects/#1/blurLayer", "value": 2}));
        let contents = [
            ("nothing of its own", vec![], true),
            ("a text moved by its animator", [vec![animator.clone()], moved("text/animators/#1/properties/position", "T")].concat(), true),
            ("a wiggly selector", selector("wiggly"), false),
            ("an expression selector", selector("expression"), false),
            ("wiggled paths", item("wiggle"), false),
            ("a wiggled transform", item("wiggler"), false),
            ("a mask that is blurred", masked("on"), false),
            ("a mask that is not", masked("off"), false),
            ("an expression", vec![with("S", "ec.blur.gaussian"), expression("S", "blurriness")], true),
            ("a blur by another layer", vec![with("S", "ec.blur.compound"), by_another], false),
            // What it echoes has no key where an expression says when, and is taken to be the same.
            ("an echo by an expression", vec![with("S", "ec.blur.gaussian"), with("T", "ec.time.echo"), expression("T", "echoTime")], false),
            ("a stroke that clones another time", vec![("paint.stroke", cloned)], false),
        ];
        for (what, steps, by_values) in contents {
            let mut backend = scene();
            run(&mut backend, steps);
            let told = compared(&mut backend, what);
            assert_eq!(told.iter().all(|(by_values, _)| *by_values), by_values, "whether its values tell all of {what}");
            assert!(what == "nothing of its own" || told.iter().any(|(_, changes)| *changes), "{what} never changes");
        }
    }

    /// A composition may be shown by several layers, each of which gives it values of its own, so what is read of its layers
    /// once is not what every one of them shows.
    #[test]
    fn a_composition_counts_with_the_values_that_each_layer_showing_it_gives_it() {
        let shown = |times: usize, collapsed: bool| {
            let instance = ("layer.addItem", json!({"comp": "Main", "item": "N0", "time": 0.0}));
            let text = ("layer.newText", json!({"comp": "N0", "name": "A", "text": "-", "size": 600, "position": [0, 540]}));
            let blurred = |comp: &str| ("comp.setSwitch", json!({"comp": comp, "switch": "motionBlur", "value": true}));
            let mut steps = vec![comp("N0", FULL_HD), text, comp("Main", FULL_HD), blurred("N0"), blurred("Main")];
            steps.extend(effect("N0", "A", "ec.blur.gaussian", &[]));
            steps.push(("layer.setSwitch", json!({"comp": "N0", "layers": ["A"], "switch": "motionBlur", "value": true})));
            steps.extend(
                [("Words", "text/sourceText"), ("Blur", "effects/#1/blurriness")]
                    .map(|(name, path)| ("essential.addProperty", json!({"comp": "N0", "layer": "A", "path": path, "name": name}))),
            );
            steps.extend(vec![instance; times]);
            steps.push(("layer.setSwitch", json!({"comp": "Main", "layers": (1..=times).collect::<Vec<_>>(), "switch": "collapse", "value": collapsed})));
            steps
        };
        let given = |layer: usize, control: &str, value: &str| ("essential.set", json!({"comp": "Main", "layer": layer, "control": control, "value": value}));
        let counted = |steps: Vec<Step>, more: Vec<Step>| copies(&project_of([steps, more].concat()), 0);
        let blur = |comp: &str, layer: &str, path: &str| {
            [(0.0, 0.0), (1.0, 50.0)]
                .map(|(time, value)| ("prop.addKey", json!({"comp": comp, "layer": layer, "path": path, "time": time, "value": value})))
                .to_vec()
        };
        let long_text = "MMMMMMMMMMMMMMMM";
        for collapsed in [false, true] {
            let blurred = |keys: Vec<Step>| counted(shown(1, collapsed), [vec![given(1, "Words", long_text)], keys].concat());
            let [inside, outside] =
                [("N0", "A", "effects/#1/blurriness"), ("Main", "N0", "essential/Blur")].map(|(comp, layer, path)| blurred(blur(comp, layer, path)));
            assert_eq!(outside, inside, "a blur that is animated from outside, and one that is inside, of a collapsed one: {collapsed}");
            let [short, long] = ["-", long_text].map(|words| counted(shown(1, collapsed), vec![given(1, "Words", words)]));
            assert!(long[0] > short[0] + 0.5, "the longer text counts at {long:?}, and the shorter at {short:?}, of a collapsed one: {collapsed}");
            for [first, second] in [["-", long_text], [long_text, "-"]] {
                let both = counted(shown(2, collapsed), vec![given(1, "Words", first), given(2, "Words", second)]);
                assert!(both[0] >= long[0], "one of each counts at {both:?}, and the longer alone at {long:?}, of collapsed ones: {collapsed}");
            }
        }
    }

    /// A guide layer is drawn in the composition of the frame alone, whichever way another is shown in that.
    #[test]
    fn a_guide_layer_counts_only_where_its_composition_is_the_one_drawn() {
        let guided = |guides: bool, more: Vec<Step>| {
            let mut steps = [filled("N0", FULL_HD, 1, true), vec![solid("N0", "B", FULL_HD)]].concat();
            steps.push(("essential.addProperty", json!({"comp": "N0", "layer": "B", "path": "transform/opacity", "name": "Seen"})));
            let switch = if guides { ("guide", true) } else { ("video", false) };
            steps.push(("layer.setSwitch", json!({"comp": "N0", "layers": ["A0"], "switch": switch.0, "value": switch.1})));
            let mut project = project_of([steps, more].concat());
            project.1.settings.guide_layers = CurrentOrOff::Current;
            copies(&project, 0)
        };
        let shown = |more: Vec<Step>| [showing("Main", FULL_HD, &["N0"]), more].concat();
        let given = ("essential.set", json!({"comp": "Main", "layer": 1, "control": "Seen", "value": 60}));
        let collapse = ("layer.setSwitch", json!({"comp": "Main", "layers": [1], "switch": "collapse", "value": true}));
        for (way, steps) in [("as it is", shown(vec![])), ("given a value", shown(vec![given])), ("collapsed", shown(vec![collapse]))] {
            assert_eq!(guided(true, steps.clone()), guided(false, steps), "{way}");
        }
        let mut drawn = project_of(
            [filled("Main", FULL_HD, 1, true), vec![("layer.setSwitch", json!({"comp": "Main", "layers": ["A0"], "switch": "guide", "value": true}))]].concat(),
        );
        drawn.1.settings.guide_layers = CurrentOrOff::Current;
        assert!(copies(&drawn, 0)[0] > 6.0, "{:?}", copies(&drawn, 0));
    }

    #[test]
    fn a_text_that_grows_counts_at_the_longest_it_becomes() {
        let text = |words: &str| {
            vec![comp("Main", FULL_HD), ("layer.newText", json!({"comp": "Main", "name": "A", "text": words, "size": 600, "position": [0, 540]}))]
        };
        let counted = |steps: Vec<Step>| copies(&project_of([steps, effect("Main", "A", "ec.blur.gaussian", &[])].concat()), 0);
        let grows = [text("-"), vec![key("text/sourceText", 0.0, "-"), key("text/sourceText", 1.0, "MMMMMMMMMMMMMMMM")]].concat();
        let long = counted(text("MMMMMMMMMMMMMMMM"));
        // The GPU keeps a texture of the size before too.
        let grown = counted(grows);
        assert!(grown[0] == long[0] && (long[1]..long[1] + 0.1).contains(&grown[1]), "it counts at {grown:?}, and the longest alone at {long:?}");
        assert!(long[0] > counted(text("-"))[0] + 0.5, "the longest counts at {long:?}, as the shortest does");
    }

    /// How many samples there are of two motions is EffectCraft's to say, which it does only as it draws them. So the count is
    /// held to the ones it draws, however either moves. What such a layer paints is held to the scale EffectCraft has for
    /// it, as it is kept from frame to frame.
    #[test]
    fn a_layer_moved_by_two_compositions_is_drawn_as_often_as_effectcraft_draws_it() {
        const SMALL: (u32, u32) = (320, 180);
        let motion = |across: f64, down: f64, samples| collapsing(SMALL, (160, 90), INVERT, [across, down], samples);
        let keyed = |comp: &str, layer: &str, path: &str, values: [Value; 2]| {
            let key = |(time, value)| ("prop.addKey", json!({"comp": comp, "layer": layer, "path": format!("transform/{path}"), "time": time, "value": value}));
            [0.0, 1.0].into_iter().zip(values).map(key).collect::<Vec<_>>()
        };
        let grows = |comp: &str, layer: &str| keyed(comp, layer, "scale", [json!([100, 100]), json!([20, 300])]);
        let turns = |comp: &str, layer: &str| keyed(comp, layer, "rotation", [json!(0), json!(720)]);
        let shown = |percent: u32| vec![("prop.set", json!({"comp": "Main", "layer": "N0", "path": "transform/scale", "value": [percent, percent]}))];
        let scenes = [
            ("slow", motion(8.0, 8.0, DEFAULT), false),
            ("one way and back", motion(900.0, -900.0, DEFAULT), false),
            ("fast", motion(9000.0, 9000.0, [16, 64]), false),
            ("sixty-four samples", motion(30.0, 600.0, [64, 128]), false),
            ("as few as there may be", motion(300.0, 600.0, [2, 16]), false),
            ("only the shape", motion(300.0, 0.0, DEFAULT), false),
            ("only its composition", motion(0.0, 300.0, DEFAULT), false),
            ("in a composition shown small", [motion(1500.0, 8.0, DEFAULT), shown(25)].concat(), false),
            ("in one shown large", [motion(300.0, 8.0, DEFAULT), shown(400)].concat(), false),
            ("in one that grows", [motion(900.0, 8.0, DEFAULT), grows("Main", "N0")].concat(), false),
            ("a shape that turns in one that grows", [motion(30.0, 30.0, DEFAULT), turns("N0", "A"), grows("Main", "N0")].concat(), false),
            ("one that grows in one that turns", [motion(0.0, 0.0, DEFAULT), grows("N0", "A"), turns("Main", "N0")].concat(), false),
            ("a draft", motion(900.0, 900.0, DEFAULT), true),
        ];
        let mut several = 0;
        for (kind, steps, draft) in scenes {
            let (project, item) = project_of(steps);
            let renderer = Renderer::new(&project, &effectcraft_render::NoFootage, RenderOpts { draft, ..RenderOpts::default() });
            let mut reader = reader_of(&project);
            for tenth in 0..12 {
                let ctx = renderer.eval_ctx(item.comp, Tick::from_seconds_f64(f64::from(tenth) / 10.0)).expect("the composition");
                let holder = &ctx.comp.layers[0];
                let collapsed = renderer.collapsed(&ctx, holder).expect("it is collapsed");
                let (inner, within) = renderer.collapse_into(&ctx, holder, &collapsed, 1.0).expect("it is shown");
                let layer = &within.comp.layers[0];
                let alone = Visit { renderer: &inner, ctx: &within, layer, content: None, collapsed: None, painted: OnceCell::new() };
                let kept = reader.visit(&inner, &within, layer, Some(ctx.layer_to_comp(holder).0));
                let of = |visit: &Visit| (size_of(visit.painted()), visit.painted().offset, visit.painted().scale);
                assert_eq!(of(&kept), of(&alone), "{kind}: what is painted in frame {tenth}");
                let mut drawn = 0;
                if inner.paired_effect_motion(&within, layer) {
                    let drawing = |_: &Renderer, _: &EvalCtx, _: f32| {
                        drawn += 1;
                        Some(())
                    };
                    inner.sample_paired_effect_motion(&within, layer, drawing).expect("it is drawn");
                }
                let at = |later: f64, _: &EvalCtx| (Mat3::IDENTITY, ctx.time + Tick::from_seconds_f64(later));
                let shutter = Shutter::new(ctx.comp, ctx.comp.enable_motion_blur, None, &at);
                let onto = Onto { canvas: Area::default(), resident: false, depth: 0 };
                let layers = reader.collapsed(&renderer, &ctx, holder, &collapsed, &shutter, onto).expect("it is shown");
                let Drawing::Placed(placed) = &layers[0].drawn else { panic!("{kind}: a shape is placed") };
                // The buffer the corners are measured of is counted with its edges, so a turn takes them a little farther.
                let expected = drawn.max(1)..=drawn.max(1) + drawn / 16;
                assert!(expected.contains(&placed.drawings), "{kind}: {} drawings in frame {tenth}, and EffectCraft makes {drawn}", placed.drawings);
                several += u64::from(drawn > 16);
            }
        }
        assert!(several > 40, "{several} frames have more samples than the fewest");
    }

    #[test]
    fn a_draft_has_four_samples_whatever_its_composition_says() {
        let scene = |samples: u32| project_of(collapsing(FULL_HD, FULL_HD, INVERT, [8.0, 8.0], [samples, 128]));
        let mut draft = scene(16);
        draft.1.settings.quality = RenderQuality::Draft;
        assert_eq!(copies(&draft, A_MAC), copies(&scene(4), A_MAC));
    }

    /// A project may have a composition follow the motion blur switch of the one it is shown in, however deep, or its own.
    #[test]
    fn a_nested_composition_is_blurred_by_the_switch_that_is_in_effect_for_it() {
        let steps = |effects: &[&str], collapsed: bool| {
            let own = ("comp.setSwitch", json!({"comp": "N0", "switch": "motionBlur", "value": false}));
            let flat = ("layer.setSwitch", json!({"comp": "Main", "layers": ["N0"], "switch": "collapse", "value": collapsed}));
            [collapsing(FULL_HD, FULL_HD, effects, [8.0, 0.0], DEFAULT), vec![own, flat]].concat()
        };
        // Without an effect a shape is one picture, and its motion is added up in a canvas.
        for (effects, more) in [(INVERT, 15.0), (&[], 1.0)] {
            for collapsed in [true, false] {
                let (project, item) = project_of(steps(effects, collapsed));
                let past = |nested_switches| {
                    with_job(&project, &item, |job| most_past(&ExportJob { nested_switches, label: job.label.clone(), ..*job }, false, 0)).held
                };
                let held = (past(true) - past(false)) as f64 / f64::from(FULL_HD.0 * FULL_HD.1);
                assert!(held >= more, "{held} copies more where the composition it is shown in decides, collapsed: {collapsed}, {effects:?}");
            }
        }
    }

    /// On the GPU every sample of the two motions is uploaded and drawn on its own, as many as the farther of them needs. The
    /// faster ones were measured over all of the way: the farther the shape has gone, the larger its buffers are.
    #[test]
    fn a_shape_whose_composition_moves_with_it_is_counted_at_no_less_than_it_took_on_the_gpu() {
        let [slow, fast] = [8.0, 2400.0].map(|by| [by, by]);
        let quarter = (960, 540);
        let two: &[&str] = &["ec.channel.invert", "ec.stylize.glow"];
        let kinds = [
            ("two samples", collapsing(FOUR_K, FOUR_K, INVERT, slow, [2, 128]), 18.16),
            ("sixteen", collapsing(FOUR_K, FOUR_K, INVERT, slow, DEFAULT), 59.64),
            ("thirty-two", collapsing(FOUR_K, FOUR_K, INVERT, slow, [32, 128]), 108.19),
            ("sixteen of a faster motion", collapsing(FULL_HD, FULL_HD, INVERT, fast, [16, 16]), 141.26),
            ("thirty-two of it", collapsing(FULL_HD, FULL_HD, INVERT, fast, [16, 32]), 268.16),
            ("sixty-four", collapsing(quarter, quarter, INVERT, [1200.0, 1200.0], [16, 64]), 518.40),
            ("two effects", collapsing(FULL_HD, FULL_HD, two, fast, [16, 16]), 284.18),
            // The pool's limit is 73 frames of this size, and it is full of what the samples before these had.
            ("a small one", collapsing((640, 360), (320, 180), INVERT, [800.0, 800.0], [16, 16]), 190.00),
        ];
        for (kind, steps, gpu) in kinds {
            let counted = copies(&project_of(steps), A_MAC)[1];
            assert!((gpu + 0.9..gpu * 1.65).contains(&counted), "{kind} took {gpu} and is counted at {counted}");
        }
        // A composition may ask for as many as 256 samples a frame, which EffectCraft itself allows up to: the samples
        // past the 64 one motion already needs count too, and the count grows as far as the composition may ask.
        let of = |limit: u32| copies(&project_of(collapsing(FULL_HD, FULL_HD, INVERT, fast, [16, limit])), A_MAC)[1];
        assert!(of(256) > of(64), "the samples past 64 that a composition may ask for count too");
    }

    /// What a frame dropped is there for a while yet, and a layer that is of another size on every frame has nothing of it
    /// serve again. Each was measured over ten frames or more, with the allocator keeping what it is given back, and with
    /// it keeping nothing. Where the first is missing it keeps more than [`KEPT`] tells of, as it does on the CPU.
    #[test]
    fn a_layer_of_another_size_on_every_frame_counts_what_the_frame_before_it_dropped() {
        let channel: &[_] = &[("redBlurriness", 200.0), ("greenBlurriness", 200.0), ("blueBlurriness", 200.0), ("alphaBlurriness", 200.0)];
        let of = |(width, height): (u32, u32), by: [f64; 2], first: Vec<Step>, blurs: bool| {
            let rect = json!({"comp": "Main", "name": "A", "kind": "rect", "size": [width, height], "position": [width / 2, height / 2]});
            let switch = ("comp.setSwitch", json!({"comp": "Main", "switch": "motionBlur", "value": blurs}));
            let canvas = (width, height);
            [vec![comp("Main", canvas), ("layer.newShape", rect)], first, moving("Main", canvas, "A", by), vec![switch]].concat()
        };
        let shape = |across: f64, first: Vec<Step>, blurs: bool| of(FULL_HD, [across, 0.0], first, blurs);
        let invert = || effect("Main", "A", INVERT[0], &[]);
        let gaussian = || effect("Main", "A", "ec.blur.gaussian", LARGE);
        let channel = || effect("Main", "A", "ec.blur.channel", channel);
        // This one runs on the CPU alone, so what the first made is read back for it on every frame.
        let returned = || [invert(), effect("Main", "A", "ec.noise.matchgrain", &[])].concat();
        let breathing = (0..=2).map(|second| key("effects/#1/blurriness", f64::from(second), if second == 1 { 60.0 } else { 100.0 })).collect();
        let kinds = [
            ("8 pixels a frame", shape(80.0, invert(), true), Some(37.68), 33.90),
            ("8, blurred", shape(80.0, gaussian(), true), Some(44.80), 40.30),
            ("8, blurred by channel", shape(80.0, channel(), true), Some(49.80), 44.05),
            ("960", shape(9600.0, invert(), true), Some(51.60), 45.70),
            ("960, blurred by channel", shape(9600.0, channel(), true), Some(100.20), 75.10),
            ("less than one, without motion blur", shape(8.0, invert(), false), None, 17.15),
            ("960, without it", shape(9600.0, invert(), false), Some(33.94), 31.83),
            ("8, read back", shape(80.0, returned(), true), None, 39.21),
            ("960, read back", shape(9600.0, returned(), true), None, 59.37),
            ("a blur that changes", [layers(FULL_HD, &[("ec.blur.gaussian", LARGE)]), breathing].concat(), Some(22.91), 21.89),
            ("a small one", of((640, 360), [320.0, 180.0], invert(), true), None, 77.71),
        ];
        for (kind, steps, kept, dropped) in kinds {
            let project = project_of(steps);
            for (took, keeps) in [(kept, A_MAC), (Some(dropped), 0)] {
                let (Some(took), counted) = (took, copies(&project, keeps)[1]) else { continue };
                assert!((took + 0.9..took * 1.65).contains(&counted), "{kind} took {took} and is counted at {counted}");
            }
        }
        // While it changes, a layer whose effects all run on the GPU is not read back, nor uploaded again as they left it: this
        // one took 22.27, and what the frame before it dropped is no part of the most it holds.
        let radius = |(second, radius): (f64, f64)| key("effects/#1/blurriness", second, radius);
        let steps = [(0.0, 200.0), (1.0, 60.0)].map(radius).to_vec();
        let counted = copies(&project_of([layers(FULL_HD, &[("ec.blur.gaussian", LARGE)]), steps].concat()), 0)[1];
        assert!((23.2..27.5).contains(&counted), "a blur that changes is counted at {counted}");
    }

    /// Nothing waits for the GPU between two layers that change, so the textures of all of them are there at once. Each was
    /// measured in an export on an iPhone 12 Pro.
    #[test]
    fn layers_that_change_are_counted_as_the_gpu_has_them_beside_each_other() {
        fn blurred(layer: &str, has: usize, radius: f64) -> Vec<Step> {
            after("Main", layer, has, &[("ec.blur.gaussian", &[("blurriness", radius)])])
        }
        let breathing = |radius: f64| {
            move |layer: &str| {
                let key = |(time, value): (f64, f64)| key_of(layer, "effects/#1/blurriness", time, json!(value));
                [blurred(layer, 0, radius), [(0.0, radius * 0.75), (2.0, radius)].map(key).to_vec()].concat()
            }
        };
        let faded = |radius: f64| move |layer: &str| faded(layer, &[("ec.blur.gaussian", &[("blurriness", radius)])]);
        let counted = |steps: Vec<Step>| copies(&project_of(steps), 0)[1];
        let kinds = [
            ("a blur of 10 pixels that moves", solids(&["A"], &breathing(10.0)), [13.3, 10.97], 17.1),
            ("of 60", solids(&["A"], &breathing(60.0)), [12.3, 11.57], 17.5),
            ("of 200", solids(&["A"], &breathing(200.0)), [14.1, 13.4], 19.2),
            ("two of them", solids(&["A", "B"], &breathing(200.0)), [15.0, 16.86], 23.1),
            ("a layer that changes below a blur of 200", solids(&["A"], &faded(200.0)), [14.0, 13.69], 19.4),
            ("two of them", solids(&["A", "B"], &faded(200.0)), [18.0, 18.16], 22.0),
        ];
        for (kind, steps, took, less_than) in kinds {
            let counted = [counted(steps.clone()), previewed(steps)];
            assert!((took[0] + 0.9..less_than).contains(&counted[0]) && counted[1] > took[1] + 0.5, "{kind} took {took:?} and is counted at {counted:?}");
        }
        let each = [&["A"][..], &["A", "B"], &["A", "B", "C"], &["A", "B", "C", "D"]].map(|names| counted(solids(names, &faded(60.0))));
        assert!(each.windows(2).all(|more| more[1] > more[0] + 1.0), "one to four layers are counted at {each:?}");
        // What an effect that needs no other texture leaves of a layer is one, beside that which the layer was uploaded into.
        let names = ["A", "B"];
        assert!(counted(solids(&names, &fading)) >= counted(solids(&names, &|_| Vec::new())) + names.len() as f64);
        // In a 3D scene they are read back and kept as those that stand still are, and uploaded again.
        let in_3d = |effects: &dyn Fn(&str) -> Vec<Step>| {
            let switch = ("layer.setSwitch", json!({"comp": "Main", "layers": names, "switch": "threeD", "value": true}));
            counted([solids(&names, effects), vec![switch]].concat())
        };
        assert_eq!(in_3d(&faded(200.0)), in_3d(&|layer| [effect("Main", layer, INVERT[0], &[]), blurred(layer, 1, 200.0)].concat()));
        assert!(in_3d(&breathing(200.0)) > counted(solids(&names, &breathing(200.0))) + 4.0);
    }

    /// The next layer finds the textures a shape was drawn from, and has no use for them where it is of another size.
    #[test]
    fn shapes_of_several_sizes_whose_motion_is_blurred_are_counted_beside_each_other() {
        let of = |widths: &[u32]| {
            let shape = |(name, width): (&&str, &u32)| {
                let rect = json!({"comp": "Main", "name": name, "kind": "rect", "size": [width, 1600], "position": [1920, 1080]});
                [vec![("layer.newShape", rect)], effect("Main", name, INVERT[0], &[]), moving("Main", FOUR_K, name, [80.0, 0.0])].concat()
            };
            copies(&project_of([vec![comp("Main", FOUR_K)], ["A", "B", "C"].iter().zip(widths).flat_map(shape).collect()].concat()), 0)[1]
        };
        // Its two textures, and what is uploaded of it before and after its effect with the buffers for that.
        const EACH: f64 = 6.0;
        let counted = [&[4000][..], &[4000, 4200], &[4000, 4200, 4400]].map(of);
        assert!(counted.windows(2).all(|more| more[1] > more[0] + EACH), "one to three shapes are counted at {counted:?}");
    }

    /// What a Mac took more than an iPhone 12 Pro of three pictures that both drew, at the least, in copies of the frame.
    const MORE_ON_A_MAC: f64 = 2.5;

    /// Each of `kinds` as a preview is counted at no less than the copies `took` on a Mac, which has an iPhone's allocator for it,
    /// come to on an iPhone, and at not much more.
    fn a_preview_holds_what_it_took(kinds: Vec<(&str, Vec<Step>, f64)>) {
        for (kind, steps, took) in kinds {
            let (counted, took) = (previewed(steps), took - MORE_ON_A_MAC);
            assert!((took..took + 6.0).contains(&counted), "{kind} took {took} and is counted at {counted}");
        }
    }

    const SMOOTH: &[(&str, f64)] = &[("antialiasing", 1.0)];
    const BULGE: Effect = ("ec.distort.bulge", SMOOTH);
    const SMALL: Effect = ("ec.blur.gaussian", &[("blurriness", 60.0)]);
    const BLUR: Effect = ("ec.blur.gaussian", &[("blurriness", 200.0)]);

    /// `layer` inverted, by another part on every frame, before such `effects`.
    fn faded(layer: &str, effects: &[Effect]) -> Vec<Step> {
        [fading(layer), after("Main", layer, 1, effects)].concat()
    }

    /// EffectCraft's GPU declines some values of an effect it has, and the CPU does that then: over a layer that changes the GPU
    /// has what is before it and after it at the same time.
    #[test]
    fn what_goes_back_to_the_cpu_is_counted_there_with_all_the_gpu_has_meanwhile() {
        const TURBULENT: Effect = ("ec.distort.turbulentdisplace", &[("pinning", 8.0)]);
        const FRACTAL: Effect = ("ec.generate.fractal", &[]);
        const BOX: Effect = ("ec.blur.fastbox", &[("radius", 40.5)]);
        const ORIGINAL: Effect = ("ec.channel.cccomposite", &[]);
        let with = |names: &[&str], effects: &[Effect]| solids(names, &|layer| faded(layer, effects));
        let one = |effects: &[Effect]| with(&["A"], effects);
        a_preview_holds_what_it_took(vec![
            ("a bulge", one(&[BULGE]), 13.1),
            ("after a blur", one(&[SMALL, BULGE]), 20.6),
            ("after a large one", one(&[BLUR, BULGE]), 24.2),
            ("a wave after it", one(&[BLUR, ("ec.distort.wavewarp", SMOOTH)]), 22.2),
            ("a turbulence", one(&[BLUR, ("ec.distort.turbulentdisplace", SMOOTH)]), 22.7),
            ("a blur of a radius and a half", one(&[BOX]), 16.4),
            ("after another", one(&[SMALL, BOX]), 24.0),
            ("a matte choked", one(&[("ec.matte.mattechoker", &[])]), 16.6),
            ("shadows and highlights", one(&[("ec.color.shadowhighlight", &[])]), 15.3),
            ("an effect that only the CPU has", one(&[FRACTAL]), 12.2),
            ("between two blurs", one(&[BLUR, FRACTAL, BLUR]), 23.9),
            ("three blurs before a turbulence", one(&[SMALL, SMALL, SMALL, TURBULENT]), 32.0),
            ("two layers", with(&["A", "B"], &[BULGE]), 17.5),
            ("two of a blur as well", with(&["A", "B"], &[BLUR, BULGE]), 26.2),
            ("the original over a blur", one(&[BLUR, ORIGINAL]), 20.1),
        ]);
        // The GPU tries to keep one with a matte before anything is read back, but not where it is never given one of the effects.
        let cut = |effects: &[Effect]| {
            let matte = ("layer.trackMatte", json!({"comp": "Main", "layers": ["A"], "op": "alpha"}));
            [solids(&["A", "M"], &|layer| if layer == "A" { faded(layer, effects) } else { Vec::new() }), vec![matte]].concat()
        };
        a_preview_holds_what_it_took(vec![
            ("a blur under a matte", cut(&[BLUR]), 18.6),
            ("a bulge under it", cut(&[BULGE]), 17.7),
            ("after a blur", cut(&[BLUR, BULGE]), 26.7),
            ("an effect that only the CPU has", cut(&[BLUR, FRACTAL]), 20.2),
        ]);
        // The try has a texture and the buffer it is uploaded through.
        let more = |last: Effect| previewed(cut(&[BULGE, last])) - previewed(cut(&[FRACTAL, last]));
        assert_eq!([BULGE, ORIGINAL].map(more), [2.0, 0.0]);
        // What nobody read is counted both ways: it may leave the layer there, or have it read back, as one that stands still is.
        let below = |last: &str| previewed(one(&[BLUR, (last, &[])]));
        let [read, unread] = ["ec.color.tint", "ec.stylize.roughenedges"].map(below);
        assert!(unread > read + 1.0, "{read} with one that was read and {unread} with one that was not");
        // The layer as it was is read back before the first of them, and held until it is uploaded as large as the blur left it.
        let grown = f64::from(4440 * 2760) / f64::from(3840 * 2160);
        let more = previewed(one(&[BLUR, BULGE, ORIGINAL])) - previewed(one(&[BLUR, BULGE]));
        assert!((more - 2.0 - grown).abs() < 1e-3, "{more} copies more for the original");
        a_preview_holds_what_it_took(vec![("two of an effect that was not read", with(&["A", "B"], &[("ec.stylize.roughenedges", &[])]), 15.7)]);
        // While it stands still, the GPU is given all of its effects, for which the layer is uploaded, up to the one it declines.
        // Nothing waits for that, so the uploads of one layer after the other are there at once.
        let still = |names: &[&str], effects: &[Effect]| solids(names, &|layer| after("Main", layer, 0, effects));
        a_preview_holds_what_it_took(vec![
            ("two still layers", still(&["A", "B"], &[BULGE]), 14.5),
            ("three", still(&["A", "B", "C"], &[BULGE]), 18.5),
            ("four", still(&["A", "B", "C", "D"], &[BULGE]), 22.5),
            ("two after a blur", still(&["A", "B"], &[BLUR, BULGE]), 22.4),
            ("three", still(&["A", "B", "C"], &[BLUR, BULGE]), 30.4),
            ("the original over a blur", still(&["A"], &[BLUR, ORIGINAL]), 20.1),
        ]);
        let counted = |effects: &[Effect]| copies(&project_of(still(&["A"], effects)), 0)[1];
        assert_eq!(counted(&[FRACTAL]), GPU_COPIES as f64, "one the GPU is never given is uploaded once, as a plain layer");
        assert!(counted(&[TURBULENT]) >= GPU_COPIES as f64 + 2.0, "one it declines is uploaded for the try as well");
    }

    /// Another layer that an effect reads is drawn for it, with its own effects, and handed to it.
    #[test]
    fn a_layer_that_an_effect_reads_is_counted_as_one_that_is_held() {
        const MATTE: Effect = ("ec.channel.setmatte", &[]);
        const CHANNELS: Effect = ("ec.channel.setchannels", &[]);
        let hidden = |layer: &str| ("layer.setSwitch", json!({"comp": "Main", "layers": [layer], "switch": "video", "value": false}));
        // Each layer with its effects, and which of these reads which layer through what parameter. All but `A` are hidden.
        let shown = |names: &[&str], effects: &dyn Fn(&str) -> Vec<Step>, reading: &[(&str, usize, &str, &str)]| {
            let hide = names.iter().filter(|name| **name != "A").map(|name| hidden(name));
            let steps = [solids(names, effects), hide.collect()].concat();
            let (project, item) = project_of(steps.clone());
            let layers = &project.comp(item.comp).expect("the composition").layers;
            let id = |name: &str| layers.iter().find(|layer| layer.name == name).expect("the layer").id.0;
            let read = |&(layer, n, parameter, other): &(&str, usize, &str, &str)| {
                ("prop.set", json!({"comp": "Main", "layer": layer, "path": format!("effects/#{n}/{parameter}"), "value": id(other)}))
            };
            [steps, reading.iter().map(read).collect()].concat()
        };
        let one = |effects: &[Effect], reading: &[(&str, usize, &str, &str)]| {
            shown(&["M", "A"], &|layer| if layer == "A" { faded(layer, effects) } else { fading(layer) }, reading)
        };
        let sources = ["sourceLayer1", "sourceLayer2", "sourceLayer3", "sourceLayer4"].map(|source| ("A", 2, source, "M"));
        let still = |layer: &str| if layer == "A" { faded(layer, &[CHANNELS]) } else { Vec::new() };
        let blurred = |layer: &str| faded(layer, &[if layer == "A" { CHANNELS } else { BLUR }]);
        let mapped = |layer: &str| if layer == "N" { fading(layer) } else { faded(layer, &[MATTE]) };
        const FROM: &str = "takeMatteFromLayer";
        a_preview_holds_what_it_took(vec![
            ("one that changes", one(&[CHANNELS], &sources[..1]), 15.6),
            ("twice", one(&[CHANNELS], &sources[..2]), 18.0),
            ("four times", one(&[CHANNELS], &sources), 24.1),
            ("one that stands still", shown(&["M", "A"], &still, &sources[..1]), 15.5),
            ("one that is blurred", shown(&["M", "A"], &blurred, &sources[..1]), 21.6),
            ("read after a blur", one(&[BLUR, MATTE], &[("A", 3, FROM, "M")]), 20.4),
            ("read before the CPU has the layer", one(&[SMALL, MATTE, BULGE], &[("A", 3, FROM, "M")]), 24.0),
        ]);
        // Of what the GPU had before it was first waited for nothing was back by the time the layer was drawn, though it stood still.
        let blurred = |layer: &str| after("Main", layer, 0, &[if layer == "A" { CHANNELS } else { BLUR }]);
        let first = sources.map(|(layer, _, source, other)| (layer, 1, source, other));
        for (reading, took) in [(&first[..2], 20.3), (&first, 27.3)] {
            let counted = previewed(shown(&["M", "A"], &blurred, reading));
            assert!((took..took + 1.0).contains(&counted), "one that stands still took {took} on a Mac and is counted at {counted}");
        }
        // What it reads itself is drawn as well, and one that changes is drawn once for all of its readers.
        let chain = [("M", 2, FROM, "N"), ("A", 2, FROM, "M")];
        let [none, both] = [&chain[1..], &chain].map(|reading| previewed(shown(&["N", "M", "A"], &mapped, reading)));
        assert!(both > none, "{none} without what it reads, and {both}");
        let (project, item) = project_of(one(&[CHANNELS], &sources));
        let in_the_caches = with_job(&project, &item, |job| most_past(job, true, 0)).layers;
        assert_eq!(in_the_caches, 2 * pixels(FOUR_K), "its own and the one it reads four times");
        // Two that read each other are drawn as deep as EffectCraft draws them.
        let (project, item) = project_of(shown(&["M", "A"], &mapped, &[("M", 2, FROM, "A"), ("A", 2, FROM, "M")]));
        assert_eq!(with_job(&project, &item, |job| most_past(job, true, 0)).layers, (READ_DEEPEST as u64 + 2) * pixels(FOUR_K));
        // One that reads itself is given what it was before its effects, and a layer that is read for its sound is not drawn.
        let of = |effect: Effect, parameter, other| previewed(one(&[effect], &[("A", 2, parameter, other)]));
        assert!(of(MATTE, FROM, "A") < of(MATTE, FROM, "M"));
        const SPECTRUM: Effect = ("ec.generate.audiospectrum", &[]);
        assert_eq!(of(SPECTRUM, "audioLayer", "M"), previewed(one(&[SPECTRUM], &[])));
    }

    /// The system takes back what a frame let go of a while after it, so one of many layers copies them to the GPU beside the
    /// textures and the buffers of the frame before. Seven were measured on a Mac, and the others on an iPhone 12 Pro, where
    /// the system ended the app that had seven.
    #[test]
    fn a_frame_of_many_layers_is_counted_beside_those_of_the_frame_before_it() {
        let of = |layers: usize| [vec![comp("Main", FOUR_K)], (0..layers).map(|layer| solid("Main", &format!("L{layer}"), FOUR_K)).collect()].concat();
        let counted = |steps: Vec<Step>| copies(&project_of(steps), 0)[1];
        for (layers, took) in [(4, 17.21), (5, 19.53), (6, 22.54), (7, 25.10)] {
            let counted = counted(of(layers));
            assert!((took + 0.4..took + 1.0).contains(&counted), "{layers} layers took {took} and are counted at {counted}");
        }
        // One that waits for the GPU at its first layer or its last has the memory back of what was before.
        for (layers, inverted, took) in [(6, "L0", 19.12), (8, "L7", 23.13)] {
            let counted = counted([of(layers), effect("Main", inverted, INVERT[0], &[])].concat());
            assert!((took + 0.4..took + 4.0).contains(&counted), "{layers} layers, {inverted} inverted, took {took} and are counted at {counted}");
        }
    }

    #[test]
    fn a_frame_with_nothing_heavy_in_it_is_counted_as_a_plain_one() {
        let blurred = || layers(FULL_HD, &[("ec.blur.gaussian", LARGE)]);
        let hidden = ("layer.setSwitch", json!({"comp": "Main", "layers": ["A"], "switch": "video", "value": false}));
        let small = vec![comp("Main", FULL_HD), solid("Main", "A", (640, 360)), solid("Main", "B", FULL_HD)];
        let text = vec![comp("Main", FULL_HD), ("layer.newText", json!({"comp": "Main", "name": "A", "text": "A line of text"}))];
        let mut without_effects = project_of(blurred());
        without_effects.1.settings.effects = EffectsMode::AllOff;
        let of = |steps| copies(&project_of(steps), A_MAC)[0];
        assert_eq!(of(vec![comp("Main", FULL_HD)]), 4.0, "one with no layer");
        assert_eq!(of(vec![comp("Main", FULL_HD), solid("Main", "A", FULL_HD)]), 4.0);
        assert_eq!(of(vec![comp("Main", FULL_HD), solid("Main", "A", (640, 360))]), 4.0);
        assert_eq!(copies(&project_of(small), 0)[0], 4.0, "layers are let go of one after the other");
        assert_eq!(of(text), 4.0);
        assert_eq!(of([blurred(), vec![hidden]].concat()), 4.0, "a layer that is not shown");
        assert_eq!(copies(&without_effects, A_MAC), [4.0, 10.0], "effects the render settings turn off");
        // A shape is drawn once where it stands still or its motion blur is off. Its edges are what it has past the frame, and
        // where it has moved, the copy its effect needs that reaches over all of the composition.
        let mut unblurred = project_of(collapsing(FULL_HD, FULL_HD, INVERT, [8.0, 8.0], DEFAULT));
        unblurred.1.settings.motion_blur = false;
        let own = ("layer.setSwitch", json!({"comp": "N0", "layers": ["A"], "switch": "motionBlur", "value": false}));
        let sharp = [collapsing(FULL_HD, FULL_HD, INVERT, [8.0, 0.0], DEFAULT), vec![own]].concat();
        let still = project_of(collapsing(FULL_HD, FULL_HD, INVERT, [0.0, 8.0], DEFAULT));
        for (project, plain) in [(unblurred, 5.0), (project_of(sharp), 5.0), (still, 4.0)] {
            assert!((plain..plain + 0.1).contains(&copies(&project, A_MAC)[0]), "{:?}", copies(&project, A_MAC));
        }
        // The switch of the composition being drawn, off, is the decision for what is collapsed into it too, where its
        // layers follow the outermost composition's shutter: a shape that moves and changes holds no picture of a sample.
        let comp_off = ("comp.setSwitch", json!({"comp": "Main", "switch": "motionBlur", "value": false}));
        let off_at_root = [collapsing(FULL_HD, FULL_HD, INVERT, [8.0, 8.0], DEFAULT), vec![comp_off]].concat();
        let (project, item) = project_of(off_at_root);
        let held = with_job(&project, &item, |job| most_past(&ExportJob { nested_switches: true, label: job.label.clone(), ..*job }, false, 0)).held;
        let past = held as f64 / f64::from(FULL_HD.0 * FULL_HD.1);
        assert!((1.0..1.1).contains(&past), "the composition being drawn says no to motion blur, so the shape is as one that moves without it: {held}");
    }

    #[test]
    fn a_frame_rendered_at_half_the_size_holds_what_one_of_that_size_does() {
        let past = |(project, item): &(Arc<Project>, RenderQueueItem)| [false, true].map(|gpu| with_job(project, item, |job| most_past(job, gpu, A_MAC)));
        let mut halved = project_of(layers(FULL_HD, &[("ec.blur.gaussian", LARGE)]));
        halved.1.settings.resolution = 0.5;
        assert_eq!(past(&halved), past(&project_of(layers((960, 540), &[("ec.blur.gaussian", &[("blurriness", 100.0)])]))));
    }

    /// An SVG that says it is of `size`, with nothing in it.
    pub(crate) fn vector((width, height): (u32, u32)) -> Vec<u8> {
        format!(r#"<svg xmlns="http://www.w3.org/2000/svg" width="{width}" height="{height}"/>"#).into_bytes()
    }

    /// A black bitmap of `size`, a bit for each pixel.
    fn bitmap((width, height): (u32, u32)) -> Vec<u8> {
        let row = width.div_ceil(32) * 4;
        let header = [62 + row * height, 0, 62, 40, width, height, 1 | 1 << 16, 0, row * height, 0, 0, 2, 0, 0, 0x00ff_ffff];
        let mut file = b"BM".to_vec();
        file.extend(header.into_iter().flat_map(u32::to_le_bytes));
        file.resize(62 + (row * height) as usize, 0);
        file
    }

    /// EffectCraft tells how large a picture it has of a source, or that it has none, only by drawing it: what is counted for
    /// each is held to that here, so that no limit of its own changes without this.
    #[test]
    fn a_source_counts_at_the_size_effectcraft_has_its_picture_at_and_at_nothing_where_it_has_none() {
        const HUGE: (u32, u32) = (30_000, 30_000);
        const SMALL: (u32, u32) = (300, 200);
        // One pixel a side more than EffectCraft draws of a vector, and a column more than it reads of a still.
        const VECTOR_TOO_LARGE: (u32, u32) = (5793, 5793);
        const STILL_TOO_LARGE: (u32, u32) = (16_385, 16_384);
        let scratch = tempfile::tempdir().expect("a scratch folder");
        let files = Cell::new(0);
        let file = |name: &str, bytes: Vec<u8>| {
            files.set(files.get() + 1);
            let path = scratch.path().join(files.get().to_string()).join(name);
            std::fs::create_dir(path.parent().expect("a folder of its own")).and_then(|()| std::fs::write(&path, bytes)).expect("a file");
            json!(path.display().to_string())
        };
        let import =
            |name: &str, bytes: Vec<u8>| vec![("file.import", json!({"paths": [file(name, bytes)]})), ("layer.addItem", json!({"comp": "Main", "item": name}))];
        // Drawn as large as it stands on the canvas.
        let standing = |size: (u32, u32), percent: f64| {
            let switch = json!({"comp": "Main", "layers": ["art.svg"], "switch": "collapse", "value": true});
            let place = json!({"comp": "Main", "layer": "art.svg", "path": "transform/scale", "value": [percent, percent]});
            [import("art.svg", vector(size)), vec![("layer.setSwitch", switch), ("prop.set", place)]].concat()
        };
        let proxied = |size: (u32, u32), proxy: (u32, u32)| {
            [import("art.svg", vector(size)), vec![("file.setProxy", json!({"path": file("proxy.bmp", bitmap(proxy)), "item": "art.svg"}))]].concat()
        };
        let from = |start: f64, keeps: bool| {
            let mut steps = filled("N0", SMALL, 1, false);
            steps[0].1["preserveResolution"] = json!(keeps);
            [steps, vec![("layer.addItem", json!({"comp": "Main", "item": "N0", "time": start}))]].concat()
        };
        let nested = |keeps: bool| from(0.0, keeps);
        let stood_for =
            |keeps: bool, proxy: (u32, u32)| [nested(keeps), vec![("file.setProxy", json!({"path": file("proxy.bmp", bitmap(proxy)), "item": "N0"}))]].concat();
        for (name, steps, scale, drawn) in [
            ("a vector", import("art.svg", vector(SMALL)), 1.0, Some(SMALL)),
            ("one that is too large", import("art.svg", vector(HUGE)), 1.0, None),
            ("one that is a little too large", import("art.svg", vector(VECTOR_TOO_LARGE)), 0.5, None),
            ("a huge one that stands small", standing(HUGE, 10.0), 1.0, Some((3154, 3154))),
            ("a small one that stands large", standing(SMALL, 400.0), 1.0, Some((1200, 800))),
            ("one that is cut", standing((20_000, 100), 100.0), 1.0, Some((16_384, 100))),
            ("one that is too large however it is drawn", standing(VECTOR_TOO_LARGE, 100.0), 1.0, None),
            ("a proxy of one that is too large", proxied(HUGE, (40, 30)), 1.0, Some((40, 30))),
            ("a larger proxy", proxied(SMALL, (600, 400)), 0.5, Some((150, 100))),
            ("a smaller proxy", proxied(SMALL, (40, 30)), 0.5, Some((40, 30))),
            ("a proxy that is too large", proxied(SMALL, STILL_TOO_LARGE), 1.0, None),
            ("a still", import("still.bmp", bitmap(SMALL)), 0.5, Some((150, 100))),
            ("a still made little smaller", import("still.bmp", bitmap(SMALL)), 0.75, Some(SMALL)),
            ("a still that is too large", import("still.bmp", bitmap(STILL_TOO_LARGE)), 1.0, None),
            ("a solid", vec![solid("Main", "A", SMALL)], 0.5, Some((150, 100))),
            ("a composition", nested(false), 0.5, Some((150, 100))),
            ("one that keeps its resolution", nested(true), 0.5, Some(SMALL)),
            ("the same in a larger export", nested(true), 2.0, Some((600, 400))),
            ("one that has ended", from(-5.0, false), 1.0, None),
            ("a larger proxy of a composition", stood_for(false, (600, 400)), 0.5, Some((150, 100))),
            ("a smaller proxy of one that keeps its resolution", stood_for(true, (40, 30)), 0.5, Some((40, 30))),
        ] {
            let project = project_of([vec![comp("Main", FULL_HD)], steps].concat()).0;
            let footage = MediaPool::new();
            let renderer = Renderer::new(&project, &footage, RenderOpts { scale, ..RenderOpts::default() });
            let (id, main) = project.comps().next().expect("a composition");
            let (ctx, layer) = (renderer.eval_ctx(*id, Tick::ZERO).expect("the composition"), &main.layers[0]);
            let effectcrafts = renderer.layer_buf(&ctx, layer).map(|buffer| (size_of(&buffer), buffer.scale));
            let counted = reader_of(&project).visit(&renderer, &ctx, layer, None).source();
            assert_eq!(counted.map(|(size, _)| size), drawn, "{name}");
            assert_eq!(effectcrafts.map(|(size, _)| size), drawn, "{name}, as EffectCraft has it");
            let scales = [counted, effectcrafts].map(|buffer| buffer.map_or(0.0, |(_, scale)| scale));
            assert!((scales[0] - scales[1]).abs() < 1e-3, "{name}: {scales:?}");
        }
    }

    /// The largest pictures there are take a computer's memory.
    #[cfg(not(any(target_os = "ios", target_os = "android")))]
    #[test]
    fn a_solid_is_no_larger_than_effectcraft_has_one_and_the_largest_vector_it_draws_counts() {
        use effectcraft_render::FootageSource;

        let project = project_of([comp("Main", FULL_HD), solid("Main", "A", (30_000, 1000))]).0;
        let renderer = Renderer::new(&project, &effectcraft_render::NoFootage, RenderOpts::default());
        let (id, main) = project.comps().next().expect("a composition");
        let (ctx, layer) = (renderer.eval_ctx(*id, Tick::ZERO).expect("the composition"), &main.layers[0]);
        let drawn = size_of(&renderer.layer_buf(&ctx, layer).expect("the solid"));
        let (counted, _) = reader_of(&project).visit(&renderer, &ctx, layer, None).source().expect("the solid");
        // EffectCraft takes one that is still too large once it is rounded a little smaller.
        let near = |counted: u32, drawn: u32| (drawn..=drawn + drawn / 50).contains(&counted);
        assert!(counted.0 < 30_000 && near(counted.0, drawn.0) && near(counted.1, drawn.1), "{counted:?}, and drawn {drawn:?}");

        let largest = (5792, 5793);
        let (path, bytes, pool): (_, std::sync::Arc<[u8]>, _) = ("largest.svg", vector(largest).into(), MediaPool::new());
        pool.add_bytes(path, bytes.clone());
        let footage = effectcraft_media::probe_bytes(path, bytes).expect("a vector");
        let drawn = pool.frame(ItemId(1), &footage, Tick::ZERO).expect("EffectCraft draws it");
        assert_eq!((drawn.width, drawn.height), largest);
        assert!(pixels(largest) <= VECTOR && pixels((5793, 5793)) > VECTOR);
    }

    /// What EffectCraft has no picture of holds nothing, whatever size it says it has and whatever is done to it.
    #[test]
    fn a_layer_with_no_picture_counts_as_if_it_were_not_there() {
        let scratch = tempfile::tempdir().expect("a scratch folder");
        let path = scratch.path().join("art.svg");
        std::fs::write(&path, vector((30_000, 30_000))).expect("a file");
        let shown = |matte: bool| {
            let mut steps = vec![comp("Main", FULL_HD), solid("Main", "A", FULL_HD), ("file.import", json!({"paths": [path.display().to_string()]}))];
            steps.push(("layer.addItem", json!({"comp": "Main", "item": "art.svg"})));
            steps.extend(effect("Main", "art.svg", "ec.blur.gaussian", LARGE));
            steps.extend(matte.then(|| ("layer.trackMatte", json!({"comp": "Main", "layers": ["A"], "op": "alpha"}))));
            project_of(steps)
        };
        let alone = project_of([comp("Main", FULL_HD), solid("Main", "A", FULL_HD)]);
        assert_eq!(copies(&shown(false), 0), copies(&alone, 0));
        // What it would cut out has a canvas of its own to be cut out on.
        assert_eq!(copies(&shown(true), 0), copies(&alone, 0).map(|copies| copies + 1.0));

        // The same of one whose file is gone, which any size may be drawn of.
        let gone = |missing: bool| {
            std::fs::write(&path, vector(FOUR_K)).expect("a file");
            let (mut project, item) = shown(false);
            for shown in Arc::make_mut(&mut project).items.values_mut() {
                if let ItemKind::Footage(footage) = &mut shown.kind {
                    footage.missing = missing;
                }
            }
            copies(&(project, item), 0)
        };
        assert_eq!(gone(true), copies(&alone, 0));
        assert!(gone(false)[0] > 10.0, "{:?} for the blurred vector", gone(false));
    }

    /// Of a composition that a proxy stands for EffectCraft draws the proxy, and nothing of what is in it.
    #[test]
    fn a_composition_that_a_proxy_stands_for_counts_as_the_proxy_alone() {
        let scratch = tempfile::tempdir().expect("a scratch folder");
        let path = scratch.path().join("proxy.bmp");
        std::fs::write(&path, bitmap((64, 36))).expect("a file");
        let path = path.display().to_string();
        let blurred = || effect("Main", "N0", "ec.blur.gaussian", &[("blurriness", 4.0)]);
        let [heavy, light] =
            [(3, true), (1, false)].map(|(solids, blurs)| [filled("N0", FOUR_K, solids, blurs), showing("Main", (64, 36), &["N0"]), blurred()].concat());
        let proxied = |steps: &[Step], uses: ProxyUse| {
            let mut project = project_of([steps, &[("file.setProxy", json!({"path": path, "item": "N0"}))]].concat());
            project.1.settings.proxy_use = uses;
            copies(&project, 0)
        };
        for uses in [ProxyUse::CurrentSettings, ProxyUse::UseAll, ProxyUse::UseCompOnly] {
            let counted = proxied(&heavy, uses);
            assert_eq!(counted, proxied(&light, uses), "whatever the composition holds");
            assert!(counted.into_iter().all(|copies| copies < 30.0), "{counted:?}");
        }
        // The render settings may have every source drawn itself.
        assert_eq!(proxied(&heavy, ProxyUse::UseNone), copies(&project_of(heavy), 0));
    }

    #[test]
    fn the_largest_frame_the_job_writes_is_the_one_that_counts() {
        let radius = "effects/#1/blurriness";
        let blurred = layers(FULL_HD, &[("ec.blur.gaussian", &[("blurriness", 0.0)])]);
        let mut keyed = project_of([blurred, vec![key(radius, 0.0, 0.0), key(radius, 1.0, 200.0), key(radius, 1.9, 0.0)]].concat());
        let peak = copies(&project_of(layers(FULL_HD, &[("ec.blur.gaussian", LARGE)])), A_MAC);
        let counted = copies(&keyed, A_MAC);
        assert_eq!(counted[0], peak[0], "a radius that is largest in the middle");
        // Its layer has another size on each frame, so the textures of the frame before serve none of it. Four such layers
        // at 4K were measured to take 37.4 copies, and four that stand still 21.2.
        assert!(counted[1] > peak[1], "{counted:?} for frames of other sizes, {peak:?} for those of one");
        keyed.1.settings.time_span = TimeSpan::Custom { start: Tick::ZERO, end: Tick::from_seconds_f64(0.5) };
        let before = copies(&keyed, A_MAC);
        assert!(before[0] < counted[0] && before[1] < counted[1], "{before:?} for the frames before the largest, of {counted:?}");
        assert!(before[0] > 4.0 && before[1] > 10.0, "{before:?} for frames that are blurred");
    }

    /// The caches take in a layer as its effects leave it, and of one with styles the body and what falls outside that as well.
    #[test]
    fn what_the_layers_of_a_frame_take_in_the_caches_is_counted() {
        let shadowed = ("layer.style.add", json!({"comp": "Main", "layer": "A", "style": "dropShadow"}));
        let blur = ("ec.blur.gaussian", LARGE);
        let (frame, blurred) = (pixels(FULL_HD), pixels((1920 + 600, 1080 + 600)));
        for (name, steps, takes) in [
            ("a solid", vec![comp("Main", FULL_HD), solid("Main", "A", FULL_HD)], frame),
            ("two blurs", layers(FULL_HD, &[blur, blur]), 2 * blurred),
            // Its blending options are a group as well.
            ("a layer with a style", vec![comp("Main", FULL_HD), solid("Main", "A", FULL_HD), shadowed], 4 * frame),
            ("a composition and the one it is in", nest(1, true, false), 3 * pixels(FOUR_K)),
            ("a shape drawn at 16 moments", collapsing(FULL_HD, (200, 100), INVERT, [100.0, 300.0], [16, 16]), 16 * frame),
        ] {
            let (project, item) = project_of(steps);
            for on_the_gpu in [false, true] {
                let layers = with_job(&project, &item, |job| most_past(job, on_the_gpu, 0)).layers;
                assert_eq!(layers, takes, "{name}, {on_the_gpu}");
            }
        }
    }

    /// However many frames are in flight, the caches have a layer once that looks the same on all of them, and one that changes once for
    /// each. They have the picture of some footage beside what was made of it.
    #[test]
    fn the_caches_have_what_stands_still_once_for_all_frames_in_flight() {
        let scratch = tempfile::tempdir().expect("a scratch folder");
        let photo = scratch.path().join("photo.bmp");
        std::fs::write(&photo, bitmap(FULL_HD)).expect("a photo");
        let still = |layer: &str| effect("Main", layer, "ec.blur.gaussian", &[("blurriness", if layer == "A" { 20.0 } else { 40.0 })]);
        let blurs = || project_of(solids(&["A", "B"], &still));
        let one_after_the_other = [solids(&["A", "B"], &still), vec![cut("A", "out", 1.0), cut("B", "in", 1.0)]].concat();
        let shown = |kind: FootageKind, title: Option<(u32, u32)>| {
            let import = ("file.import", json!({"paths": [photo.display().to_string()]}));
            let steps = vec![comp("Main", FULL_HD), import, ("layer.addItem", json!({"comp": "Main", "item": "photo.bmp"}))];
            let title = title.into_iter().flat_map(|size| [vec![solid("Main", "T", size)], effect("Main", "T", INVERT[0], &[])].concat());
            let (mut project, item) = project_of(steps.into_iter().chain(title));
            for shown in Arc::make_mut(&mut project).items.values_mut() {
                if let ItemKind::Footage(footage) = &mut shown.kind {
                    footage.kind = kind;
                }
            }
            (project, item)
        };
        let (frame, read, title) = (pixels(FOUR_K), pixels(FULL_HD), pixels((100, 100)));
        let (a, b) = (pixels((3840 + 60, 2160 + 60)), pixels((3840 + 120, 2160 + 120)));
        // A blur is just within a quarter of this budget, which is the largest layer that EffectCraft's cache takes in.
        let quarter = usize::try_from(a * 4 * BYTES_PER_PIXEL).expect("a budget");
        let (ample, small) = (1 << 30, 1 << 20);
        // What one frame shows, what three in turn do, what stands still on two in turn with the pictures it is made from, and the pictures
        // alone that one shows.
        for (name, (project, item), budget, expected) in [
            ("two blurs that stand still", blurs(), ample, [a + b, a + b, a + b, 0]),
            ("the same, one just small enough for the cache", blurs(), quarter, [a, a, a, 0]),
            ("the same, and that a byte too large", blurs(), quarter - 4, [0; 4]),
            ("a solid that changes", project_of(solids(&["A"], &fading)), ample, [frame, 3 * frame, 0, 0]),
            ("one that stands still, and another after it", project_of(one_after_the_other), ample, [b, a + b, b, 0]),
            ("a photo", shown(FootageKind::Still, None), ample, [2 * read, 2 * read, 2 * read, read]),
            ("one too large for the layers' cache", shown(FootageKind::Still, None), small, [read, read, 0, read]),
            ("the same below a layer that is not", shown(FootageKind::Still, Some((100, 100))), small, [read + title, read + title, title, read]),
            // The picture is all they have of it.
            ("a movie", shown(FootageKind::Video, None), ample, [read, 3 * read, 0, read]),
        ] {
            for on_the_gpu in [false, true] {
                let Cached { layers, pictures, still } =
                    with_job(&project, &item, |job| most_past(&ExportJob { cache_budget: Some(budget), label: job.label.clone(), ..*job }, on_the_gpu, 0))
                        .cached;
                let all = |frames| layers.in_flight(frames) + pictures.in_flight(frames);
                assert_eq!([all(1), all(3), still, pictures.in_flight(1)], expected, "{name}, on the GPU: {on_the_gpu}");
            }
        }
        let words = vec![comp("Main", FOUR_K), ("layer.newText", json!({"comp": "Main", "name": "A", "text": "Words", "size": 100}))];
        let (project, item) = project_of(words);
        let cached = with_job(&project, &item, |job| most_past(job, true, 0)).cached;
        assert!((1..frame / 10).contains(&cached.layers.in_flight(1)), "a few words take {:?} pixels", cached.layers);
        let (none, many) = (InTurn::default(), Cached::of(0, 7).layers);
        assert_eq!([none.in_flight(0), none.in_flight(3), many.in_flight(0), many.in_flight(8), many.in_flight(11)], [0, 0, 0, 56, 77]);
    }

    /// Eight blurs of a radius of their own at 1080p were measured to take 33.7 copies on the CPU and 53.4 on the GPU, on
    /// a Mac, whose allocator keeps what it is given back.
    #[test]
    fn sizes_add_up_where_the_allocator_keeps_a_buffer_it_is_given_back() {
        let radii = [30.0, 40.0, 50.0, 60.0, 70.0, 80.0, 90.0, 100.0].map(|radius| [("blurriness", radius)]);
        let effects = radii.each_ref().map(|radius| ("ec.blur.gaussian", radius.as_slice()));
        let (one, eight) = (project_of(layers(FULL_HD, &effects[7..])), project_of(layers(FULL_HD, &effects)));
        assert_eq!(copies(&eight, 0)[0], copies(&one, 0)[0], "one layer after the other, in memory that is there again");
        let (keeps, (project, item)) = (if cfg!(target_os = "macos") { A_MAC } else { 0 }, &eight);
        assert_eq!(
            with_job(project, item, |job| past_a_plain_frame(job, false, None, &mut || Ok(()))),
            Ok(with_job(project, item, |job| most_past(job, false, keeps)))
        );
        let kept = copies(&eight, A_MAC);
        assert!(kept[0] > 33.74 && kept[1] > 53.42, "{kept:?}");
        // A buffer past the size it keeps is there again.
        let four_k = copies(&project_of(layers(FOUR_K, &effects)), A_MAC)[0];
        assert_eq!(four_k, copies(&project_of(layers(FOUR_K, &effects[7..])), A_MAC)[0]);
    }

    /// An hour of frames that each have a size of their own would otherwise take longer to count with every frame.
    #[test]
    fn the_sizes_kept_from_frame_to_frame_are_no_more_than_there_is_a_place_for() {
        let mut buffers = Buffers::default();
        for size in 1..=1000_u64 {
            buffers.take(size, 1);
            buffers = buffers.left(3000);
        }
        assert!(buffers.kept <= 3000 && buffers.sizes.len() < 100, "{} sizes of {} pixels", buffers.sizes.len(), buffers.kept);
    }

    #[test]
    fn a_shape_is_as_large_for_its_effects_as_it_stands_in_the_composition() {
        let mut steps =
            vec![comp("N0", FULL_HD), ("layer.newShape", json!({"comp": "N0", "name": "A", "kind": "rect", "size": [600, 200], "position": [960, 540]}))];
        steps.extend(effect("N0", "A", "ec.blur.gaussian", &[("blurriness", 10.0)]));
        steps.extend(
            [("rotation", json!(60)), ("scale", json!([50, 150]))]
                .map(|(path, value)| ("prop.set", json!({"comp": "N0", "layer": "A", "path": format!("transform/{path}"), "value": value}))),
        );
        let project = project_of([steps, vec![comp("Main", FULL_HD)]].concat()).0;
        let (id, shown) = project.comps().find(|(_, comp)| !comp.layers.is_empty()).expect("the composition of the shape");
        let renderer = Renderer::new(&project, &effectcraft_render::NoFootage, RenderOpts::default());
        let (ctx, layer) = (renderer.eval_ctx(*id, Tick::ZERO).expect("the composition"), &shown.layers[0]);
        let mut reader = reader_of(ctx.project);
        let at = |_: f64, _: &EvalCtx| (Mat3::IDENTITY, ctx.time);
        let shutter = Shutter::new(ctx.comp, false, None, &at);
        let buffer = reader.visit(&renderer, &ctx, layer, None).drawn_at(false, &shutter).expect("a buffer");
        let counted = reader.steps(&ctx, layer, buffer)[0].after;
        let drawn = renderer.layer_buf(&ctx, layer).expect("the shape");
        // The grid may take up to all of the room there is for it.
        let near = |counted: u32, drawn: u32| (drawn..drawn + effects::GRID_ALIGN + 8).contains(&counted);
        assert!(near(counted.0, drawn.img.width) && near(counted.1, drawn.img.height), "{counted:?}, and drawn {:?}", size_of(&drawn));
    }

    /// The buffer a shape's effects work in reaches as far as the shape goes while the shutter is open, and to all of the
    /// composition where one of them needs that.
    #[test]
    fn a_shape_that_moves_has_a_buffer_as_large_as_effectcraft_draws_it_into() {
        let blur: &[&str] = &["ec.blur.gaussian"];
        let blurred = ("prop.set", json!({"comp": "Main", "layer": "A", "path": "effects/#1/blurriness", "value": 30.0}));
        let (small, large, middle) = ([200, 100], [1920, 1080], [960.0, 540.0]);
        let cases: [(&[&str], [u32; 2], [[f64; 2]; 2], bool); 13] = [
            (INVERT, large, [middle, middle], true),
            (INVERT, large, [middle, [1040.0, 540.0]], true),
            (INVERT, large, [middle, [10560.0, 540.0]], true),
            (INVERT, large, [middle, [10560.0, 540.0]], false),
            (&["ec.blur.channel"], large, [middle, [-3000.0, -1000.0]], true),
            // It needs no more than the shape itself has, which the way it goes has a part in.
            (blur, small, [middle, [10560.0, 540.0]], true),
            // It is laid on the composition's grid, which takes more at its left the further it goes, up to the grid's step.
            (blur, large, [middle, [1040.0, 540.0]], true),
            (blur, small, [[9000.0, 540.0], [9000.0, 700.0]], true),
            // One that needs all of the composition has it before the first of them.
            (&["ec.blur.gaussian", "ec.channel.invert"], small, [middle, [1500.0, 900.0]], true),
            (&["ec.channel.invert", "ec.stylize.glow"], small, [[40.0, 20.0], [1900.0, 1060.0]], true),
            (INVERT, small, [[9000.0, 540.0], [9000.0, 700.0]], true),
            // Past what a side may have, and past the pixels a buffer may have.
            (INVERT, small, [[60000.0, 540.0], [60000.0, 640.0]], true),
            (INVERT, small, [[9000.0, 9000.0], [9000.0, 9100.0]], false),
        ];
        for (stack, size, way, blurs) in cases {
            let shape = ("layer.newShape", json!({"comp": "Main", "name": "A", "kind": "rect", "size": size, "position": middle}));
            let mut steps = vec![comp("Main", FULL_HD), shape];
            stack.iter().for_each(|id| steps.extend(effect("Main", "A", id, &[])));
            steps.extend((stack[0] == blur[0]).then(|| blurred.clone()));
            steps.extend([at("Main", "A", 0.0, way[0]), at("Main", "A", 1.0, way[1])]);
            let project = project_of(steps).0;
            let mut project = Project::clone(&project);
            let id = *project.comps().next().expect("the composition").0;
            let shown = project.comp_mut(id).expect("the composition");
            shown.enable_motion_blur = blurs;
            shown.layers[0].switches.motion_blur = true;
            let renderer = Renderer::new(&project, &effectcraft_render::NoFootage, RenderOpts { motion_blur: true, ..RenderOpts::default() });
            let time = Tick::from_seconds_f64(0.5);
            let ctx = renderer.eval_ctx(id, time).expect("the composition");
            let layer = &ctx.comp.layers[0];
            let then = |later: f64, _: &EvalCtx| (Mat3::IDENTITY, time + Tick::from_seconds_f64(later));
            let mut reader = reader_of(&project);
            let buffer = reader.visit(&renderer, &ctx, layer, None).drawn_at(false, &Shutter::new(ctx.comp, blurs, None, &then)).expect("a buffer");
            let counted = reader.steps(&ctx, layer, buffer).last().expect("its effects").after;
            let drawn = size_of(&renderer.layer_buf(&ctx, layer).expect("the shape"));
            // One that is drawn smaller has its size rounded.
            let near = |counted: u32, drawn: u32| (drawn..=drawn + drawn / 500 + 8).contains(&counted);
            let what = format!("{stack:?} on {size:?} along {way:?}, blurred: {blurs}");
            assert!(near(counted.0, drawn.0) && near(counted.1, drawn.1), "{what}: counted {counted:?}, and drawn {drawn:?}");
        }
    }

    #[test]
    fn the_effects_remembered_are_no_more_than_so_many_however_often_a_layer_changes_its_size() {
        let (project, item) = project_of(layers(FULL_HD, &[("ec.blur.gaussian", LARGE)]));
        let still = with_job(&project, &item, |job| {
            let renderer = Renderer::new(&project, job.footage, RenderOpts::default());
            let ctx = renderer.eval_ctx(item.comp, Tick::ZERO).expect("the composition");
            let mut reader = reader_of(ctx.project);
            (1..=STILL as u32 * 2).for_each(|width| drop(reader.steps(&ctx, &ctx.comp.layers[0], drawn_into((width, 1), [0.0; 2], 1.0))));
            reader.still.len()
        });
        assert!((1..=STILL).contains(&still), "{still} remembered");
    }

    /// The margins are EffectCraft's own, so what its effects hand on is what they are compared with.
    #[test]
    fn an_effect_grows_a_layer_as_much_as_effectcraft_has_it_grow() {
        let growing: [(&str, &[(&str, f64)]); 10] = [
            ("ec.blur.gaussian", &[("blurriness", 13.0)]),
            ("ec.obsolete.gaussianlegacy", &[("blurriness", 13.0)]),
            ("ec.blur.fastbox", &[("radius", 5.0), ("iterations", 4.0)]),
            ("ec.blur.directional", &[("length", 17.0)]),
            ("ec.blur.channel", &[("redBlurriness", 7.0), ("alphaBlurriness", 11.0)]),
            ("ec.blur.cameralens", &[("blurRadius", 9.0)]),
            ("ec.blur.cccross", &[("radiusX", 6.0), ("radiusY", 3.0)]),
            ("ec.blur.ccradialfast", &[("amount", 40.0)]),
            ("ec.stylize.glow", &[("radius", 12.0)]),
            ("ec.perspective.dropshadow", &[("softness", 8.0), ("distance", 6.0)]),
        ];
        for (id, values) in growing {
            let project = project_of(layers((64, 48), &[(id, values)])).0;
            let layer = project.comps().flat_map(|(_, comp)| comp.layers.iter()).next().expect("the layer");
            let group = layer.effects().and_then(|effects| effects.groups().next()).expect("its effect");
            let params = effects::flatten_params(group, &mut |param| param.value_at(Tick::ZERO));
            let mut img = Image::new(64, 48);
            img.data.fill([1.0; 4]);
            let ctx = EffectCtx { params: &params, time: 0.0, layer_size: [64.0, 48.0], seed: 1, adjustment: false, env: EffectEnv::default() };
            let spec = effects::find(id).expect("the effect");
            let drawn = effects::apply(spec, &ctx, Buf { img, offset: [0.0; 2], scale: 1.0 }).img;
            let mut counted = drawn_into((64, 48), [0.0; 2], 1.0);
            grow(&mut counted, holds(id, &params, 1.0, (64, 48)).margin);
            let counted = size_of(&counted);
            assert!(counted.0 > 64 && counted.1 > 48, "{id} grows a layer");
            assert!(counted.0 >= drawn.width && counted.1 >= drawn.height, "{id}: {counted:?}, and drawn {}x{}", drawn.width, drawn.height);
            assert!(counted.0 <= drawn.width + 8 && counted.1 <= drawn.height + 8, "{id}: {counted:?}, and drawn {}x{}", drawn.width, drawn.height);
        }
    }

    #[test]
    fn a_kernel_that_was_read_leaves_a_layer_on_the_gpu_but_for_the_values_it_declines() {
        // With a mask, or as an adjustment layer.
        let ways_of = |also: Vec<Step>, effects: &[Effect]| {
            let project = project_of([solids(&["A"], &|layer| after("Main", layer, 0, effects)), also].concat()).0;
            let renderer = Renderer::new(&project, &effectcraft_render::NoFootage, RenderOpts::default());
            let (comp, item) = project.comps().map(|(item, comp)| (comp, item)).next().expect("the composition");
            let ctx = renderer.eval_ctx(*item, Tick::ZERO).expect("its first frame");
            let steps = reader_of(&project).steps(&ctx, &comp.layers[0], drawn_into(FOUR_K, [0.0; 2], 1.0));
            steps.iter().map(|step| step.way).collect::<Vec<_>>()
        };
        let ways = |effects: &[Effect]| ways_of(Vec::new(), effects);
        const TRIED: Way = Way::Crosses { tried: true };
        for id in STAY.iter().flat_map(|ids| ids.split(' ')) {
            assert_eq!(ways(&[(id, &[])]), [Way::Stays], "{id} with the values it is added with");
        }
        const SHADOW: Effect = ("ec.perspective.dropshadow", &[("softness", 1000.0)]);
        let declined: [Effect; 8] = [
            BULGE,
            ("ec.distort.turbulentdisplace", SMOOTH),
            ("ec.distort.wavewarp", SMOOTH),
            ("ec.blur.fastbox", &[("radius", 40.5)]),
            ("ec.blur.cccross", &[("repeatEdge", 1.0)]),
            ("ec.obsolete.gaussianlegacy", &[("blurriness", 5.9)]),
            SHADOW,
            ("ec.distort.turbulentdisplace", &[("pinning", 8.0)]),
        ];
        for effect in declined {
            assert_eq!(ways(&[effect]), [TRIED], "{effect:?}");
        }
        assert_eq!(ways(&[("ec.stylize.roughenedges", &[])]), [Way::Unread]);
        // Those before one that is declined go with it, back to one that the GPU is never given.
        const FRACTAL: Effect = ("ec.generate.fractal", &[]);
        assert_eq!(ways(&[SMALL, FRACTAL, SMALL, BULGE, SMALL]), [Way::Stays, Way::Crosses { tried: false }, TRIED, TRIED, Way::Stays]);
        // What an effect does to a sound is nothing to the picture.
        assert_eq!(ways(&[("ec.audio.tone", &[]), SMALL]), [Way::Stays]);
        // Only a mask there is keeps one off the GPU, and a shadow that is cut to the budget only where it grows the layer.
        let mask = || vec![("mask.new", json!({"comp": "Main", "layer": "A", "vertices": [[0, 0], [60, 0], [60, 60]], "closed": true}))];
        for by in ["allMasks", "fillMask"] {
            let fill: &[Effect] = &[("ec.generate.fill", &[(by, 1.0)])];
            assert_eq!((ways(fill), ways_of(mask(), fill)), (vec![Way::Stays], vec![TRIED]), "{by}");
        }
        let adjusts = ("layer.setSwitch", json!({"comp": "Main", "layers": ["A"], "switch": "adjustment", "value": true}));
        assert_eq!((ways(&[SHADOW]), ways_of(vec![adjusts], &[SHADOW])), (vec![TRIED], vec![Way::Stays]));
    }

    #[test]
    fn every_effect_with_a_count_of_its_own_is_one_effectcraft_has_and_is_named_once() {
        for id in STAY.iter().flat_map(|ids| ids.split(' ')).chain(HEARD) {
            assert!(effects::find(id).is_some_and(|spec| spec.gpu || HEARD.contains(&id)), "{id}");
        }
        let mut named: Vec<&str> = SEVERAL.iter().flat_map(|(.., ids)| ids.split(' ')).collect();
        for id in &named {
            assert!(effects::find(id).is_some(), "{id}");
        }
        let all = named.len();
        named.sort_unstable();
        named.dedup();
        assert_eq!(named.len(), all, "an effect named twice has the first count alone");
    }

    /// Nothing says what a plugin's effect allocates itself, and it is not refused for that.
    #[test]
    fn an_effect_of_a_plugin_counts_the_buffers_effectcraft_gives_it() {
        effectcraft_plugin::load_wasm(&test_plugin::module("craftbridge.test.counted"), "counted.wasm").expect("the module loads");
        let steps = layers(FULL_HD, &[("craftbridge.test.counted", &[])]);
        assert_eq!(copies(&project_of(steps), A_MAC), [7.0, 13.0]);
    }
}
