//! Where the previews of each engine of the process are drawn (AD7), and when, by which an export of another engine goes
//! ([`crate::exporter`]).
//!
//! The GPU draws a preview where the memory holds what its frame may take there. An iPhone ends an app that takes more,
//! and with it an export of another engine and whatever the user has not saved. So each frame is counted before it is
//! drawn, as an export of that frame alone would be. Where the picture changes it is counted as one of two frames, since
//! some of what the frame before took is still there.
//!
//! Most of what a heavy frame takes is what the effects of its layers work in, all of which the GPU holds until it has
//! drawn the frame. So where the whole has no room the CPU makes the layers, one after the other. The caches keep those that
//! stand still, and the GPU puts them together, on this frame and on each after it. What has no room there even so is
//! drawn on the CPU, at the pace of the CPU, and no preview is refused.
//!
//! The compositor keeps a third or more of the largest frame it has drawn, for the next. One that shows another picture has no
//! use for that, so it is drawn where there is room for both, or once the compositor has let go. An export let in as the preview
//! rests leaves no room for that and for what the CPU works in, so the compositor lets go of it before the CPU begins as well.
//!
//! The caches keep the layers of the frames before as well, which fill a phone where the picture moves. So with no export under
//! way they let go of what a frame lacks on the GPU, all but its own layers, and keep off its place for as long as the preview
//! goes on ([`crate::exporter::beside_exports`]). Without that a preview that the CPU once drew would find no room on the GPU
//! again. Beside an export they let go of nothing for the GPU, since that one counts on them, but do for a frame the CPU draws, as
//! the last way there is for it.
//!
//! The compositor keeps what it uploaded of a layer for as long as the caches keep the layer. Where they let go of it for an
//! export, every further frame of a preview renders and uploads its layers again. That takes more memory than the caches
//! gave, and a preview that still plays is several times as slow. So an export asks whether one goes on, whichever of the two
//! draws it, before it has the caches make it room.
//!
//! What a preview may take on the GPU stands in one record, its engine's own ([`Turn::place`]), with what a frame takes that
//! the CPU draws ([`Turn::by_the_cpu`]), and goes with it. What the exports and the caches are left is made of those records anew
//! whenever it is asked for ([`places`]): nobody adds to a sum what somebody else has to take off again. A place is what was
//! asked for and found, so an export that is let in on what lighter frames left holds the preview to those, and a heavier one
//! asks again.
//!
//! Between two frames nobody can tell what the compositor holds: the GPU gives a frame's memory back a while after it, and then
//! the compositor keeps a part. So as a preview goes on, what there was as it found its place stands until the figure lacks more
//! than the largest frame takes. What some other part of the app takes meanwhile shows only then, or once the preview has rested.
//!
//! A preview is drawn many times a second and waits for nobody: one that has its place on the GPU takes no lock that an
//! export holds as it is weighed or waits. One that asks for a place waits for no more than a look at the memory, and one whose
//! compositor lets go for the GPU to be through with the last frame, for which nobody else waits.

use std::sync::{Arc, Mutex, MutexGuard, PoisonError, Weak};
use std::time::{Duration, Instant};

use craftbridge_core::available_memory;
use effectcraft_automation::Backend;
use effectcraft_engine::Session;
use effectcraft_engine::project::render_queue::{EffectsMode, ProxyUse, RenderQueueItem, TimeSpan};
use effectcraft_engine::project::{ItemId, Layer, LayerSource};
use effectcraft_engine::render_queue::ExportJob;
use effectcraft_engine::time::Tick;
use effectcraft_render::memory::Accountant;
use effectcraft_render::{Accelerator, RenderOpts, Renderer};

use crate::exporter::{Asked, Room, beside_exports, frame_of, job_alone, make_room, preview_need};
use crate::frame_need::{KEPT_BY_THE_GPU, kept_by_the_gpu};

/// How long a preview is taken to go on once it has drawn a frame: longer than one that plays, or follows a finger, lets
/// pass between two, so that no export has the caches give way in the gap.
const GOES_ON: Duration = Duration::from_secs(1);

/// How long an export that lacks memory waits for a preview to end: long enough for one the app stopped as it asked for the
/// export, whose last frame may take a second and after which it is taken to go on, and no longer, since one that plays may
/// never end.
pub(crate) const ENDS_WITHIN: Duration = Duration::from_secs(4);

/// How often the memory is looked at as a frame is drawn, which holds the most of its own for some milliseconds.
const LOOKS_EVERY: Duration = Duration::from_millis(1);

/// How many looks into a frame it takes for one to have found it with its memory: the first may come before the frame has it, and
/// the last once it has given it back. A frame that ends sooner is taken at its count.
const SHOWS_AFTER: u32 = 3;

/// One part in so many of the largest frame it was found to have room for is what the compositor holds of a preview between
/// two frames and as it rests, at the least, as long as it has a place for that ([`kept_by_the_gpu`]).
const KEPT_PART: u64 = 3;

/// What the GPU holds of a layer it has from the caches, until the frame is drawn: the buffer it is uploaded through and its
/// texture.
const UPLOADED: u64 = 2;

/// The previews of each engine, which go with it. The lock is held only to add one and to look through them.
static ENGINES: Mutex<Vec<Weak<Drawn>>> = Mutex::new(Vec::new());

/// When and where one engine draws its previews.
struct Drawn {
    /// Who counts the engine's caches.
    caches: &'static Accountant,
    memory: fn() -> Result<u64, String>,
    /// Held for no longer than it takes to read or to write it.
    turn: Mutex<Turn>,
}

#[derive(Default)]
struct Turn {
    /// What has the engine's compositor let go of all it keeps between two frames, where there is a compositor.
    lets_go: Option<Arc<dyn Fn() + Send + Sync>>,
    /// Whether there is one on its way. The engine takes it with its next call, which may be the first frame it shows.
    starts: bool,
    /// Whether it exports, and so draws no preview.
    exports: bool,
    /// Whether a frame is drawn, by the GPU or the CPU.
    draws: bool,
    /// What that takes where the CPU draws it, or the last one took. The compositor holds nothing of it, and no place has it all.
    by_the_cpu: Option<u64>,
    /// When it drew the last.
    drew: Option<Instant>,
    /// How many it has drawn.
    frames: u64,
    /// Whether an export has been weighed since, beside what the last frames took: the caches had their layers.
    weighed: bool,
    /// The bytes a frame may take there without asking, past its layers in the caches: what the largest was found to have room
    /// for, with what the compositor keeps between two. The caches keep off it, and beside an export so does whoever is weighed: it
    /// stands as others are drawn, and until one is let in on what smaller frames left, or on what the previews gave back as they
    /// rest.
    place: u64,
    /// Whether it stands: the export it was found beside is still under way or, with none, `room` is there.
    stands: bool,
    /// Has the caches keep off its place with no export under way, as long as the preview goes on.
    room: Option<Arc<Room>>,
    /// What the frame under way takes, or the last one took, and its layers in the caches.
    takes: u64,
    layers: u64,
    /// The most one took that the compositor has drawn, since it is there.
    most: u64,
    /// What the compositor holds still, which the platform's figure is less by already. It keeps nothing of what a frame found of
    /// another picture.
    kept: u64,
    /// What the frame under way found of one, or the last did, in what it takes.
    found: u64,
    /// The most the compositor has a place for of a frame as large as that, where its size is known.
    fits: Option<u64>,
    /// What the last one showed: the composition, the length it was asked for at, and whether the picture changed.
    showed: Option<(ItemId, u32, bool)>,
}

impl Turn {
    fn goes_on(&self) -> bool {
        self.draws || self.drew.is_some_and(|last| last.elapsed() < GOES_ON)
    }

    /// Whether it goes on and the last frame was one of `need` bytes with so many of `layers` in the caches.
    fn goes_on_with(&self, need: u64, layers: u64) -> bool {
        self.goes_on() && (self.takes, self.layers) == (need, layers)
    }

    /// Whether it goes on and the GPU drew the last frame, or draws one.
    fn goes_on_there(&self) -> bool {
        self.goes_on() && self.by_the_cpu.is_none()
    }

    /// What a frame of `need` bytes takes past what the compositor holds still.
    fn past_kept(&self, need: u64) -> u64 {
        need.saturating_sub(self.kept)
    }

    /// Notes that a frame of `shown` comes, which `changes` or not, and answers what the compositor may keep that is of no use to it
    /// and stands beside it: the last frame was of another picture, or this one changes and that one stood still, or the other way
    /// about. The GPU reads the layers it works on back only where they stand still. Of the frame itself it has a place for what
    /// `fits`.
    fn finds(&mut self, shown: Shown, changes: bool, fits: Option<u64>) -> u64 {
        let now = (shown.comp, shown.max_side, changes);
        self.found = if self.showed.replace(now).is_none_or(|before| before == now) { 0 } else { self.kept };
        self.fits = fits;
        self.found
    }

    /// Notes a frame of `need` bytes as under way where that is within its place, and what is `reported` holds more of it than the
    /// compositor may have kept.
    fn begins(&mut self, need: u64, layers: u64, reported: u64) -> bool {
        // The caches may have filled since a preview rested.
        let stands = self.stands && (self.room.is_none() || self.goes_on());
        let has_room = stands && need <= self.place && need.saturating_sub(self.most) <= reported;
        if has_room {
            self.draws_one(need, layers, None);
        }
        has_room
    }

    /// Notes a frame of `need` bytes as under way, which takes them `by_the_cpu` or on the GPU.
    fn draws_one(&mut self, need: u64, layers: u64, by_the_cpu: Option<u64>) {
        (self.draws, self.by_the_cpu, self.takes, self.layers) = (true, by_the_cpu, need, layers);
    }

    /// Notes that the frame under way has ended.
    fn ends(&mut self) {
        self.draws = false;
        self.drew = Some(Instant::now());
        self.frames = self.frames.saturating_add(1);
        if self.by_the_cpu.is_none() {
            self.most = self.most.max(self.takes);
            let kept = self.takes.saturating_sub(self.found) / KEPT_PART;
            self.kept = self.kept.max(kept.min(self.fits.unwrap_or(KEPT_BY_THE_GPU)));
        }
    }

    /// Leaves it no place past `bytes`, but for what the compositor keeps.
    fn holds_to(&mut self, bytes: u64) {
        self.place = self.place.min(bytes.max(self.kept));
    }

    /// The frame under way: how many were drawn before it, and what it takes.
    fn under_way(&self) -> Option<(u64, u64)> {
        self.draws.then_some((self.frames, self.takes))
    }
}

impl Drawn {
    fn turn(&self) -> MutexGuard<'_, Turn> {
        self.turn.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

/// The engines whose caches `caches` counts.
fn beside(caches: &Accountant) -> Vec<Arc<Drawn>> {
    let mut engines = ENGINES.lock().unwrap_or_else(PoisonError::into_inner);
    engines.retain(|drawn| drawn.strong_count() > 0);
    engines.iter().filter_map(Weak::upgrade).filter(|drawn| std::ptr::eq(drawn.caches, caches)).collect()
}

/// Whether an engine whose caches `caches` counts may preview on the GPU as another exports: it has a compositor or one
/// that starts, and no export of its own under way.
pub(crate) fn may_play(caches: &Accountant) -> bool {
    beside(caches).iter().any(|drawn| {
        let turn = drawn.turn();
        (turn.lets_go.is_some() || turn.starts) && !turn.exports
    })
}

/// What `of` each preview beside `caches` comes to.
fn all_of(caches: &Accountant, of: impl Fn(&Turn) -> u64) -> u64 {
    beside(caches).iter().fold(0, |all, drawn| all.saturating_add(of(&drawn.turn())))
}

/// What the places of the previews beside `caches` come to.
pub(crate) fn places(caches: &Accountant) -> u64 {
    all_of(caches, |turn| turn.place)
}

/// What their compositors hold between two frames, at the least. The figure is less by it.
pub(crate) fn kept(caches: &Accountant) -> u64 {
    all_of(caches, |turn| turn.kept)
}

/// The same, and the most they may hold, with no export under way. After a frame that is up to all of it, since the GPU gives a
/// frame's memory back a while later. One that rests has no place from now on but what its compositor keeps, and is taken to hold
/// no more: what else is missing some other part of the app may have taken as it rested.
pub(crate) fn held(caches: &Accountant) -> (u64, u64) {
    go_on(&beside(caches), false);
    (kept(caches), all_of(caches, |turn| if turn.goes_on() { turn.most } else { turn.kept }))
}

/// The places of the previews beside `caches` with no export under way, and the layers of those that go on there, or `None` where
/// none does.
pub(crate) fn go_on_with(caches: &Accountant) -> Option<(u64, u64)> {
    let engines = beside(caches);
    let goes_on = engines.iter().any(|drawn| drawn.turn().goes_on_there());
    let both = |(places, layers): (u64, u64), drawn: &Arc<Drawn>| {
        let turn = drawn.turn();
        let of = if turn.goes_on_there() { (turn.place, turn.layers) } else { (turn.kept, 0) };
        (places.saturating_add(of.0), layers.saturating_add(of.1))
    };
    goes_on.then(|| engines.iter().fold((0, 0), both))
}

/// Notes that the last has ended. The caches fill again, so every preview asks for its place.
pub(crate) fn ask_again(caches: &Accountant) {
    beside(caches).iter().for_each(|drawn| drawn.turn().stands = false);
}

/// The most bytes that the frames of each engine whose caches `caches` counts and that previews may take past what its compositor
/// keeps, as an export is weighed beside them, or `None` where none does. One that rests has no place there from now on but what
/// its compositor keeps.
pub(crate) fn go_on_as_one_is_weighed(caches: &Accountant) -> Option<u64> {
    go_on(&beside(caches), true)
}

/// The same for `engines`, as an export is `weighed` or a frame of another engine is.
fn go_on(engines: &[Arc<Drawn>], weighed: bool) -> Option<u64> {
    engines.iter().fold(None, |others: Option<u64>, drawn| {
        let mut turn = drawn.turn();
        if turn.goes_on() {
            turn.weighed |= weighed;
            let takes = turn.past_kept(turn.place).max(turn.by_the_cpu.unwrap_or_default());
            return Some(others.unwrap_or_default().saturating_add(takes));
        }
        turn.holds_to(0);
        others
    })
}

/// The previews that an export looked at as they drew.
pub(crate) struct Watched(Vec<Watch>);

/// One of them.
struct Watch {
    drawn: Weak<Drawn>,
    /// The first frame that began after the first look.
    first: u64,
    /// The last there was a look into, what it takes, and how many there were.
    into: Option<(u64, u64, u32)>,
    /// The most that one takes which was looked into, from the first on, and has ended.
    whole: Option<u64>,
    /// Whether the figure had what that takes.
    showed: bool,
    /// The least the compositor kept meanwhile.
    kept: u64,
}

impl Watch {
    fn under_way(&self) -> Option<(u64, u64)> {
        self.drawn.upgrade().and_then(|drawn| drawn.turn().under_way())
    }

    /// Notes the frame that was looked into where it has ended, and says whether there was one or none is to come.
    fn has_seen(&mut self) -> bool {
        let Some(drawn) = self.drawn.upgrade() else { return true };
        let turn = drawn.turn();
        self.kept = self.kept.min(turn.kept);
        if let Some((_, takes, looks)) = self.into.filter(|(frame, ..)| (self.first..turn.frames).contains(frame))
            && self.whole.is_none_or(|most| most < takes || most == takes && !self.showed)
        {
            (self.whole, self.showed) = (Some(takes), looks >= SHOWS_AFTER);
        }
        self.whole.is_some() || !turn.goes_on()
    }

    /// What the largest of its frames takes past what the compositor keeps.
    fn takes(&self) -> u64 {
        self.whole.unwrap_or_default().saturating_sub(self.kept)
    }
}

impl Watched {
    /// What the frames of all of them take at once past the least that was reported. That has the largest of those it showed in
    /// it, and another only where it was drawn just then.
    pub(crate) fn unseen_together(&self) -> u64 {
        let showed = self.0.iter().filter(|watch| watch.showed).map(Watch::takes).max().unwrap_or_default();
        self.0.iter().map(Watch::takes).fold(0, u64::saturating_add).saturating_sub(showed)
    }

    /// Holds the previews beside `caches` to the frames that were seen, since an export is let in on what those left: a larger one
    /// asks for its place again. Answers `false` where one goes on that was not seen, or draws a larger one now.
    pub(crate) fn hold(&self, caches: &Accountant) -> bool {
        beside(caches).iter().all(|drawn| {
            let watch = self.0.iter().find(|watch| std::ptr::eq(watch.drawn.as_ptr(), Arc::as_ptr(drawn)));
            let mut turn = drawn.turn();
            let seen = if turn.goes_on() { watch.and_then(|watch| watch.whole) } else { Some(0) };
            let drawn_now = turn.under_way().map_or(0, |(_, takes)| takes);
            seen.filter(|most| drawn_now <= *most).map(|most| turn.holds_to(most)).is_some()
        })
    }
}

/// Calls `look` time and again until there was one into a whole frame of each engine that goes on beside `caches`, or it draws no
/// more, and answers what was seen, or `None` where that did not come within the time an export waits for them that has looked at
/// them since `begun`.
pub(crate) fn as_they_draw(caches: &Accountant, begun: Instant, mut look: impl FnMut() -> Result<(), String>) -> Result<Option<Watched>, String> {
    let watch = |drawn: &Arc<Drawn>| {
        let turn = drawn.turn();
        let first = turn.frames.saturating_add(u64::from(turn.draws));
        turn.goes_on().then(|| Watch { drawn: Arc::downgrade(drawn), first, into: None, whole: None, showed: false, kept: turn.kept })
    };
    let mut watched = Watched(beside(caches).iter().filter_map(watch).collect());
    // Each is asked, whatever the one before it answers.
    while watched.0.iter_mut().map(Watch::has_seen).filter(|seen| !seen).count() > 0 {
        if begun.elapsed() >= ENDS_WITHIN {
            return Ok(None);
        }
        let before: Vec<_> = watched.0.iter().map(Watch::under_way).collect();
        look()?;
        for (watch, before) in watched.0.iter_mut().zip(before) {
            // One that began or ended meanwhile may not have been in the figure.
            if let Some((frame, takes)) = before.filter(|_| watch.under_way() == before) {
                let looks = watch.into.filter(|(last, ..)| *last == frame).map_or(0, |(.., looks)| looks);
                watch.into = Some((frame, takes, looks.saturating_add(1)));
            }
        }
        std::thread::sleep(LOOKS_EVERY);
    }
    Ok(Some(watched))
}

/// The frame a preview shows: a composition at a time, at most so many pixels long where that is not 0, of which the app has
/// the `pixels` or which it is only shown.
#[derive(Clone, Copy)]
pub(crate) struct Shown {
    pub(crate) comp: ItemId,
    pub(crate) at: Tick,
    pub(crate) max_side: u32,
    pub(crate) pixels: bool,
}

impl Shown {
    /// The part of its composition's size it is drawn at.
    fn scale(self, session: &Session) -> f64 {
        let side = session.project.comp(self.comp).map_or(1, |comp| comp.width.max(comp.height).max(1));
        if self.max_side == 0 { 1.0 } else { (f64::from(self.max_side) / f64::from(side)).min(1.0) }
    }

    /// The most the compositor keeps of it, whatever it takes.
    fn fits(self, session: &Session) -> Option<u64> {
        let comp = session.project.comp(self.comp)?;
        let side = |pixels: u32| (f64::from(pixels) * self.scale(session)).ceil() as u64;
        Some(kept_by_the_gpu(side(comp.width).saturating_mul(side(comp.height))))
    }

    /// The bytes it takes, on the GPU of `accel` or without one on the CPU, with the `effects` of its layers or without, and
    /// those of its layers in the caches, as an export of it alone is counted or, where the picture changes, of it and the frame
    /// before, some of which is still there. `None` where it shows nothing.
    fn counted(self, session: &Session, accel: Option<&dyn Accelerator>, effects: EffectsMode) -> Option<(u64, u64)> {
        let mut item = RenderQueueItem::new(0, self.comp);
        let rate = session.project.comp(self.comp)?.frame_rate;
        let changes = !self.stands_still(session);
        let frame = rate.frame_at(self.at);
        let first = if changes { frame.saturating_sub(1).max(0).min(frame) } else { frame };
        let [start, end] = [first, frame].map(|frame| rate.tick_of(frame));
        item.settings.time_span = TimeSpan::Custom { start, end: Tick(end.0.saturating_add(1)) };
        item.settings.proxy_use = ProxyUse::CurrentSettings;
        item.settings.resolution = self.scale(session);
        item.settings.effects = effects;
        let job = ExportJob {
            expr: session.expr.as_deref(),
            accel,
            nested_switches: session.prefs.general.switches_affect_nested_comps,
            ..job_alone(&session.project, session.footage.as_ref(), &item, "")
        };
        let frame = frame_of(&job, &mut |_, _| true).ok()??;
        Some((preview_need(&frame, self.pixels && changes), frame.layers()))
    }

    /// The bytes it takes on the GPU, and those of its layers in the caches.
    fn whole(self, session: &Session) -> Option<(u64, u64)> {
        self.counted(session, session.accel.as_deref(), EffectsMode::Current)
    }

    /// The bytes it takes there once the caches have its `layers`, or `None` where the GPU works on one itself whatever they
    /// have. A layer that its effects grow is uploaded at the size it has then.
    fn together(self, session: &Session, layers: u64) -> Option<u64> {
        if !self.stands_still(session) {
            return None;
        }
        let (need, plain) = self.counted(session, session.accel.as_deref(), EffectsMode::AllOff)?;
        Some(need.saturating_add(layers.saturating_sub(plain).saturating_mul(UPLOADED)))
    }

    /// The bytes the CPU takes to draw it, and those of its layers in the caches, which have them before where they stand
    /// still.
    fn drawn_by_the_cpu(self, session: &Session) -> Option<(u64, u64)> {
        let (need, layers) = self.counted(session, None, EffectsMode::Current)?;
        if self.stands_still(session) {
            return self.counted(session, None, EffectsMode::AllOff).map(|(need, _)| (need, layers));
        }
        Some((need.saturating_add(layers), layers))
    }

    /// Whether the caches keep all of its layers that are more to draw than to put where they stand.
    fn stands_still(self, session: &Session) -> bool {
        let renderer = self.on_the_cpu(session);
        let Some(ctx) = renderer.eval_ctx(self.comp, self.at) else { return false };
        renderer.visible_layers(&ctx).into_iter().all(|layer| !works(layer) || renderer.layer_is_static(&ctx, layer))
    }

    /// Has the CPU make each of its layers that stand still and that the caches do not have.
    fn made_by_the_cpu(self, session: &Session) {
        let renderer = self.on_the_cpu(session);
        let Some(ctx) = renderer.eval_ctx(self.comp, self.at) else { return };
        for layer in renderer.visible_layers(&ctx).into_iter().filter(|layer| renderer.layer_is_static(&ctx, layer)) {
            drop(renderer.styled_layer(&ctx, layer));
        }
    }

    /// The renderer that draws it on the CPU.
    fn on_the_cpu(self, session: &Session) -> Renderer<'_> {
        session.renderer(RenderOpts { scale: self.scale(session), ..RenderOpts::default() })
    }
}

/// Whether the compositor has more to do for `layer` on each frame than to draw it where it stands.
fn works(layer: &Layer) -> bool {
    let effects = layer.switches.effects && layer.effects().is_some_and(|effects| effects.groups().any(|effect| effect.enabled));
    effects || matches!(layer.source, LayerSource::Comp { .. })
}

/// The previews of one engine.
pub(crate) struct Previews(Arc<Drawn>);

impl Previews {
    /// The previews of an engine whose caches `caches` counts.
    pub(crate) fn beside(caches: &'static Accountant) -> Self {
        Self::on(caches, available_memory)
    }

    /// The same on the memory `memory` reports.
    fn on(caches: &'static Accountant, memory: fn() -> Result<u64, String>) -> Self {
        let drawn = Arc::new(Drawn { caches, memory, turn: Mutex::default() });
        ENGINES.lock().unwrap_or_else(PoisonError::into_inner).push(Arc::downgrade(&drawn));
        Self(drawn)
    }

    /// What `draw` makes of the frame `shown`, for which the session has its GPU where that has room for the frame, and none
    /// where it has not.
    pub(crate) fn drawn<R>(&self, backend: &mut Backend, shown: Shown, draw: impl FnOnce(&mut Backend) -> R) -> R {
        let Some(session) = backend.session() else { return draw(backend) };
        // The backend a frame is asked for with, under which the project decides.
        let asked = RenderOpts { backend: effectcraft_render::Backend::Auto, ..RenderOpts::default() };
        if session.renderer(asked).active_accel().is_none() {
            return draw(backend);
        }
        let on_the_gpu = self.on_the_gpu(session, shown);
        if on_the_gpu.is_some() {
            return draw(backend);
        }
        let _drawing = shown.drawn_by_the_cpu(session).map(|(need, layers)| self.takes_on_the_cpu(need, layers));
        let accel = session.accel.take();
        let without = WithoutGpu { backend, accel };
        draw(without.backend)
    }

    /// Notes that the GPU draws `shown`, until what this answers is dropped, where it has room for it. Where that is only for
    /// layers which are made, they are. Where it has none, the compositor has let go of all it kept.
    fn on_the_gpu(&self, session: &Session, shown: Shown) -> Option<Drawing<'_>> {
        let Some((whole, layers)) = shown.whole(session) else { return self.takes(0, 0) };
        let (changes, fits) = (!shown.stands_still(session), shown.fits(session));
        let (weighed, found) = {
            let mut turn = self.0.turn();
            (std::mem::take(&mut turn.weighed), turn.finds(shown, changes, fits))
        };
        let drawing = match (weighed, found) {
            (false, 0) => self.in_its_place(whole, layers),
            (false, _) => self.takes_beside(found, whole, layers),
            (true, 0) => None,
            (true, _) => {
                self.has_the_compositor_let_go();
                None
            }
        };
        if drawing.is_some() {
            return drawing;
        }
        let Some(together) = shown.together(session, layers) else { return self.takes(whole, layers) };
        if weighed {
            // An export let in beside frames whose layers were made has left one that makes them on the GPU no room.
            self.0.turn().holds_to(together);
        }
        // As the last one was, the caches have its layers, and room for the GPU to make them in would cost them those.
        let made = self.0.turn().goes_on_with(together, layers);
        let placed = self.in_its_place(together, layers);
        if placed.is_none()
            && !made
            && let Some(drawing) = self.asks_for(whole, layers)
        {
            return Some(drawing);
        }
        if placed.is_none() {
            self.has_the_compositor_let_go();
        }
        // Before a place is asked for, since the caches that hold them are beside it.
        shown.made_by_the_cpu(session);
        placed.or_else(|| self.asks_for(together, layers))
    }

    /// Notes that the GPU draws a frame of `need` bytes, until what this answers is dropped, where that is within its place.
    fn in_its_place(&self, need: u64, layers: u64) -> Option<Drawing<'_>> {
        // A figure the platform cannot give holds back no frame.
        let reported = (self.0.memory)().unwrap_or(u64::MAX);
        self.0.turn().begins(need, layers, reported).then(|| Drawing(&self.0))
    }

    /// The same where there is a place for it beside its `layers` in the caches.
    fn asks_for(&self, need: u64, layers: u64) -> Option<Drawing<'_>> {
        let takes = |Asked { left, reported }: Asked| {
            let mut turn = self.0.turn();
            let lacks = need.saturating_sub(turn.place);
            // Whoever is let in beside an export keeps off the place, whatever the figure is as they draw. It leaves out what the
            // compositor holds still.
            let stands = turn.stands && lacks == 0 && reported.is_some();
            let has_room = stands || left.is_some_and(|left| lacks <= left) && reported.is_none_or(|reported| turn.past_kept(need) <= reported);
            has_room.then(|| {
                // Drawn from now on, for the caches to keep off it.
                turn.draws_one(need, layers, None);
                (turn.place, turn.stands) = (turn.place.max(need), true);
                lacks
            })
        };
        let room = beside_exports(self.0.caches, self.0.memory, layers, takes);
        let mut turn = self.0.turn();
        let Some(room) = room else {
            if std::mem::take(&mut turn.draws) {
                // The caches could not come within what that leaves them.
                turn.stands = false;
                turn.holds_to(0);
            }
            return None;
        };
        turn.room = room;
        Some(Drawing(&self.0))
    }

    /// Notes that the CPU draws a frame of `need` bytes, `layers` of which are the caches', until what this answers is dropped and
    /// whatever the memory holds, and has the caches let go of what it lacks. Beside exports it has a place as far as they leave it
    /// something. With none under way nothing holds the caches to what they are left once the frame is drawn, so the next one there
    /// is for the GPU asks.
    fn takes_on_the_cpu(&self, need: u64, layers: u64) -> Drawing<'_> {
        make_room(self.0.caches, self.0.memory, layers, |unclaimed| {
            let mut turn = self.0.turn();
            turn.draws_one(need, layers, Some(need));
            let Some(unclaimed) = unclaimed else {
                turn.holds_to(0);
                return need;
            };
            let more = need.saturating_sub(turn.place).min(unclaimed);
            turn.place = turn.place.saturating_add(more);
            more
        });
        Drawing(&self.0)
    }

    /// Notes that the GPU draws a frame of `need` bytes and its `layers` in the caches, until what this answers is dropped, where
    /// it has room for it. Of what the compositor keeps there is only told again how much that is once it has let go of it.
    fn takes(&self, need: u64, layers: u64) -> Option<Drawing<'_>> {
        self.takes_beside(0, need, layers)
    }

    /// The same where so much of what the compositor keeps, which it `found`, is of no use to the frame and stands beside it.
    fn takes_beside(&self, found: u64, need: u64, layers: u64) -> Option<Drawing<'_>> {
        let both = need.saturating_add(found);
        let placed = self.in_its_place(both, layers).or_else(|| self.asks_for(both, layers));
        placed.or_else(|| if self.has_the_compositor_let_go() { self.asks_for(need, layers) } else { None })
    }

    /// Notes that the engine exports, until what this answers is dropped: no frame follows the last meanwhile.
    pub(crate) fn rest(&self) -> Resting<'_> {
        let mut turn = self.0.turn();
        turn.drew = None;
        turn.exports = true;
        Resting(&self.0)
    }

    /// Notes that the engine has no compositor yet, and one that starts.
    pub(crate) fn starts(&self) {
        self.is(Turn { starts: true, ..Turn::default() });
    }

    /// Notes that the engine has a new compositor, which holds nothing yet, and lets go of what it keeps as `lets_go` is called.
    pub(crate) fn begin(&self, lets_go: impl Fn() + Send + Sync + 'static) {
        self.is(Turn { lets_go: Some(Arc::new(lets_go)), ..Turn::default() });
    }

    /// Notes that the compositor is gone, and all that it kept.
    pub(crate) fn end(&self) {
        self.is(Turn::default());
    }

    /// Notes `turn`. What was held by the one before goes once others may look at this one.
    fn is(&self, turn: Turn) {
        let before = {
            let mut now = self.0.turn();
            // Counted on, for one that waits for so many.
            let frames = now.frames;
            std::mem::replace(&mut *now, Turn { frames, ..turn })
        };
        drop(before);
    }

    /// Has the compositor let go of what it keeps for the frame after, where it has drawn one, and answers whether it had. The CPU,
    /// which is to work on this one, may have no room beside it.
    fn has_the_compositor_let_go(&self) -> bool {
        let (lets_go, kept) = {
            let mut turn = self.0.turn();
            let Some(lets_go) = turn.lets_go.clone().filter(|_| turn.most > 0) else { return false };
            // Before it lets go, since a figure read meanwhile may have a part of that already.
            (turn.most, turn.found) = (0, 0);
            (lets_go, std::mem::take(&mut turn.kept))
        };
        // Under no lock: it waits for the GPU.
        lets_go();
        let mut turn = self.0.turn();
        turn.place = turn.place.saturating_sub(kept);
        true
    }
}

/// The engine closes. Its compositor may outlive it in the hands of one that looks through the engines just then.
impl Drop for Previews {
    fn drop(&mut self) {
        self.end();
    }
}

/// An export of the engine whose previews rest. Its drop is the end of that, however it comes.
#[must_use]
pub(crate) struct Resting<'a>(&'a Drawn);

impl Drop for Resting<'_> {
    fn drop(&mut self) {
        self.0.turn().exports = false;
    }
}

/// A frame of a preview as it is drawn. Its drop is the frame's end, however that comes.
#[must_use]
pub(crate) struct Drawing<'a>(&'a Drawn);

impl Drop for Drawing<'_> {
    fn drop(&mut self) {
        self.0.turn().ends();
    }
}

/// A backend whose session has no GPU until this is dropped.
struct WithoutGpu<'a> {
    backend: &'a mut Backend,
    accel: Option<Arc<dyn Accelerator>>,
}

impl Drop for WithoutGpu<'_> {
    fn drop(&mut self) {
        if let Some(session) = self.backend.session() {
            session.accel = self.accel.take();
        }
    }
}

#[cfg(test)]
mod orders;

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::exporter::Compositor;
    use crate::exporter::tests::{Cache, HANGS_AFTER, ITEM, admit, admit_while, as_one_is_weighed, bare, claimed, let_in, phone, until};
    use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
    use std::sync::mpsc;

    /// Whether the exports beside `caches` are told of `previews`.
    pub(crate) fn beside(previews: &Previews, caches: &Accountant) -> bool {
        std::ptr::eq(previews.0.caches, caches)
    }

    /// The previews of an engine on the memory `memory` reports.
    pub(crate) fn on(caches: &'static Accountant, memory: fn() -> Result<u64, String>) -> Previews {
        Previews::on(caches, memory)
    }

    /// Whether a frame of `previews` is under way.
    pub(crate) fn draws(previews: &Previews) -> bool {
        previews.0.turn().draws
    }

    /// The most the compositor of `previews` is taken to keep of the last frame, where that is known.
    pub(crate) fn fits(previews: &Previews) -> Option<u64> {
        previews.0.turn().fits
    }

    /// The bytes `shown` takes on the GPU with its layers in the caches, whole and, where that is all there is for it to do, once
    /// they have those, and on the CPU.
    pub(crate) fn needs(shown: Shown, session: &Session) -> (u64, Option<u64>, u64) {
        let (whole, layers) = shown.whole(session).expect("a frame");
        (whole + layers, shown.together(session, layers).map(|together| together + layers), shown.drawn_by_the_cpu(session).expect("a frame").0)
    }

    /// Whether the GPU has room for a frame of so many items.
    fn has_room(previews: &Previews, items: usize) -> bool {
        previews.takes((items * ITEM) as u64, 0).is_some()
    }

    /// Whether it has as an export is weighed, which it is not to wait for.
    fn has_room_at_once(previews: &Previews, items: usize) -> bool {
        let weighing = as_one_is_weighed();
        let (drawn, seen) = mpsc::channel();
        std::thread::scope(|scope| {
            scope.spawn(move || drawn.send(has_room(previews, items)));
            let seen = seen.recv_timeout(HANGS_AFTER);
            drop(weighing);
            seen == Ok(true)
        })
    }

    /// What `body` answers while `previews` go on, a frame of so many `items` every few milliseconds, which it `holds` as it is
    /// drawn. The compositor keeps a third, or what it held before. After so many `frames` comes one that takes nothing and does
    /// not end.
    fn as_they_play<R>(previews: &Previews, holds: &AtomicUsize, items: usize, frames: usize, body: impl FnOnce() -> R) -> R {
        as_they_are_drawn(previews, &|bytes| previews.takes(bytes, 0), |items| items.div_ceil(3), holds, items, frames, body)
    }

    /// The same as each is `drawn`, of which so many are `kept`.
    fn as_they_are_drawn<'p, R>(
        previews: &'p Previews,
        drawn: &(dyn Fn(u64) -> Option<Drawing<'p>> + Sync),
        kept: fn(usize) -> usize,
        holds: &AtomicUsize,
        items: usize,
        frames: usize,
        body: impl FnOnce() -> R,
    ) -> R {
        let ended = AtomicBool::new(false);
        let draws = |items: usize, for_so_long: &dyn Fn()| {
            let drawing = drawn((items * ITEM) as u64);
            let keeps = holds.load(Ordering::SeqCst).max(kept(items));
            holds.fetch_max(items, Ordering::SeqCst);
            for_so_long();
            holds.store(keeps, Ordering::SeqCst);
            drop(drawing);
        };
        std::thread::scope(|scope| {
            scope.spawn(|| {
                for _ in (0..frames).take_while(|_| !ended.load(Ordering::SeqCst)) {
                    draws(items, &|| std::thread::sleep(Duration::from_millis(10)));
                    // Most looks at any one moment see none of what a frame holds.
                    std::thread::sleep(Duration::from_millis(40));
                }
                draws(0, &|| until("the export was answered", || ended.load(Ordering::SeqCst)));
            });
            let answer = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                until("the previews go on", || previews.0.turn().goes_on());
                body()
            }));
            ended.store(true, Ordering::SeqCst);
            answer.unwrap_or_else(|_| panic!("it failed as the previews went on"))
        })
    }

    /// The phone has 40 items, 30 of which the caches hold.
    #[test]
    fn the_caches_make_an_export_no_room_while_a_preview_plays_and_it_is_refused_in_words_after_a_while() {
        static CACHES: Accountant = Accountant::new(40 * ITEM);
        let cache = Cache::of(30, &CACHES);
        let figure = || phone(40, &CACHES);
        let previews = Previews::beside(&CACHES);
        as_they_play(&previews, &AtomicUsize::new(0), 0, usize::MAX, || {
            let fits = let_in(&CACHES, figure, 10, &mut |_, _| true).expect("there is memory for it");
            assert_eq!((claimed(&fits), cache.items()), (10 * ITEM, 30));
            drop(fits);

            let begun = Instant::now();
            let refused = let_in(&CACHES, figure, 16, &mut |_, _| true).map(drop).expect_err("ten are free and the preview never ends");
            assert!((ENDS_WITHIN..HANGS_AFTER).contains(&begun.elapsed()), "refused after {:?}", begun.elapsed());
            assert!(refused.ends_with(&format!("reports {} bytes available while another engine previews", 10 * ITEM)), "{refused}");
            assert_eq!(cache.items(), 30);
        });
        let export = let_in(&CACHES, figure, 16, &mut |_, _| true).expect("the preview has ended as it waits");
        assert_eq!((claimed(&export), cache.items()), (16 * ITEM, 20), "and the tenth of their budget the accountant frees with it");
    }

    /// The phone has 40 items, 10 of which the caches hold, and a frame of the preview 12 as it is drawn.
    #[test]
    fn an_export_beside_a_preview_that_plays_goes_by_what_its_frames_leave_and_the_caches_keep_what_it_shows() {
        static CACHES: Accountant = Accountant::new(40 * ITEM);
        static HOLDS: AtomicUsize = AtomicUsize::new(0);
        let cache = Cache::of(10, &CACHES);
        let figure = || phone(40 - HOLDS.load(Ordering::SeqCst), &CACHES);
        let previews = on(&CACHES, figure);
        as_they_play(&previews, &HOLDS, 12, usize::MAX, || {
            let let_in = |items: usize| admit(&CACHES, figure, None, &bare(Compositor::Gpu, (items * ITEM) as u64, 2 * ITEM as u64));
            let refused = let_in(15).map(drop).expect_err("18 are left as a frame is drawn, less twice the two its layers take");
            assert!(refused.contains(&format!("reports {} bytes available", 14 * ITEM)), "{refused}");
            let export = let_in(14).expect("a frame leaves it as many");
            assert_eq!((claimed(&export), cache.most(&CACHES)), (14 * ITEM, 12), "the caches have its layers beside those that are shown");
        });
    }

    /// The phone has 40 items, 12 of which a frame takes that the CPU draws, and nothing of which is kept.
    #[test]
    fn an_export_beside_a_preview_the_cpu_draws_goes_by_what_its_frames_leave() {
        static CACHES: Accountant = Accountant::new(40 * ITEM);
        static HOLDS: AtomicUsize = AtomicUsize::new(0);
        let figure = || phone(40 - HOLDS.load(Ordering::SeqCst), &CACHES);
        let previews = on(&CACHES, figure);
        let by_the_cpu = |bytes| Some(previews.takes_on_the_cpu(bytes, 0));
        as_they_are_drawn(
            &previews,
            &by_the_cpu,
            |_| 0,
            &HOLDS,
            12,
            usize::MAX,
            || {
                let let_in = |items| let_in(&CACHES, figure, items, &mut |_, _| true);
                assert_eq!(let_in(28).as_ref().map(claimed), Ok(28 * ITEM));
                let refused = let_in(29).map(drop).expect_err("28 are left");
                assert!(refused.contains(&format!("reports {} bytes available", 28 * ITEM)), "{refused}");
            },
        );
    }

    #[test]
    fn the_compositor_keeps_nothing_of_a_frame_the_cpu_draws() {
        let mut turn = Turn::default();
        for (need, by_the_cpu) in [(12, None), (30, Some(30))] {
            turn.draws_one(need, 0, by_the_cpu);
            turn.ends();
            assert_eq!((turn.most, turn.kept), (12, 4));
        }
    }

    /// The phone has 40 items, and a frame of the preview takes half of the 12 it is counted at.
    #[test]
    fn the_caches_keep_their_layers_as_an_export_is_let_in_that_fits_beside_them_and_what_frames_take() {
        static CACHES: Accountant = Accountant::new(40 * ITEM);
        static HOLDS: AtomicUsize = AtomicUsize::new(0);
        let cache = Cache::of(20, &CACHES);
        let figure = || phone(40 - HOLDS.load(Ordering::SeqCst) / 2, &CACHES);
        let previews = on(&CACHES, figure);
        as_they_play(&previews, &HOLDS, 12, usize::MAX, || {
            let before = cache.items();
            let export = admit(&CACHES, figure, None, &bare(Compositor::Cpu, ((34 - before) * ITEM) as u64, 0));
            let _export = export.expect("there is memory for it");
            CACHES.balance();
            assert_eq!(cache.items(), before);
        });
    }

    /// The phone has 40 items, 13 of which a frame of the preview holds as it is drawn, one more than it is counted at, but for the
    /// last.
    #[test]
    fn an_export_goes_by_the_last_frame_it_saw_the_whole_of_where_the_next_does_not_end() {
        static CACHES: Accountant = Accountant::new(40 * ITEM);
        static HOLDS: AtomicUsize = AtomicUsize::new(0);
        let figure = || {
            let holds = HOLDS.load(Ordering::SeqCst);
            phone(40 - holds - holds / 12, &CACHES)
        };
        let previews = on(&CACHES, figure);
        let refused = as_they_play(&previews, &HOLDS, 12, 10, || let_in(&CACHES, figure, 28, &mut |_, _| true).map(drop).expect_err("27 are left"));
        assert!(refused.contains(&format!("reports {} bytes available", 27 * ITEM)), "{refused}");
    }

    /// The phone has 40 items, two of which a frame of the preview holds as it is drawn, and another export 30. Those are there again
    /// later than an export looks at a preview for, whether that one has ended by then or its memory only shows then.
    #[test]
    fn an_export_looks_at_a_preview_again_once_the_memory_of_another_is_there() {
        static CACHES: Accountant = Accountant::new(40 * ITEM);
        static HOLDS: AtomicUsize = AtomicUsize::new(0);
        static OF_THE_OTHER: AtomicUsize = AtomicUsize::new(0);
        const LATER: Duration = Duration::from_secs(5);
        let figure = || phone(40 - HOLDS.load(Ordering::SeqCst) - OF_THE_OTHER.load(Ordering::SeqCst), &CACHES);
        let previews = on(&CACHES, figure);
        for ends_first in [false, true] {
            let begun = Instant::now();
            let let_in = |items: usize| admit_while(&CACHES, figure, Some(Duration::from_secs(6)), items, &mut |_, _| begun.elapsed() < HANGS_AFTER);
            as_they_play(&previews, &HOLDS, 2, usize::MAX, || {
                let other = let_in(30).expect("there is memory for it");
                OF_THE_OTHER.store(30, Ordering::SeqCst);
                let other = (!ends_first).then_some(other);
                std::thread::scope(|scope| {
                    scope.spawn(|| {
                        std::thread::sleep(LATER);
                        OF_THE_OTHER.store(0, Ordering::SeqCst);
                        drop(other);
                    });
                    let_in(25).map(drop).unwrap_or_else(|refused| panic!("{ends_first}: {refused}"));
                });
            });
        }
    }

    #[test]
    fn an_export_looks_into_a_whole_frame_of_a_preview_and_not_into_the_rest_of_one() {
        static CACHES: Accountant = Accountant::new(40 * ITEM);
        let previews = on(&CACHES, || Ok(u64::MAX));
        let draws = || previews.takes(12 * ITEM as u64, 0);
        let (mut looked, mut drawing) = (0, draws());
        let watched = as_they_draw(&CACHES, Instant::now(), || {
            looked += 1;
            // It ends in some of the looks, and the next begins in the one after.
            drawing = if looked % 10 == 0 { None } else { drawing.take().or_else(draws) };
            Ok(())
        });
        watched.expect("the memory is read").expect("a frame has ended");
        assert_eq!(looked, 20, "the first was under way before");
    }

    #[test]
    fn an_export_is_let_in_on_the_frames_it_saw_while_no_larger_one_is_drawn_and_no_preview_goes_on_that_it_did_not_see() {
        static CACHES: Accountant = Accountant::new(40 * ITEM);
        let [previews, other] = [(); 2].map(|()| on(&CACHES, || Ok(u64::MAX)));
        let draws = |items: usize| previews.takes((items * ITEM) as u64, 0);
        drop(draws(30));
        let (mut looked, mut drawing) = (0, None);
        let watched = as_they_draw(&CACHES, Instant::now(), || {
            looked += 1;
            drawing = if looked > 3 { None } else { drawing.take().or_else(|| draws(4)) };
            Ok(())
        });
        let watched = watched.expect("the memory is read").expect("a frame has ended");
        assert!(watched.hold(&CACHES));

        let larger = draws(30);
        assert!(!watched.hold(&CACHES));
        drop(larger);
        assert!(watched.hold(&CACHES), "it has ended");
        drop(other.takes(0, 0));
        assert!(!watched.hold(&CACHES));
        drop(other.rest());
        assert!(watched.hold(&CACHES), "the other rests");
    }

    /// A frame of twelve items is drawn, of which the compositor keeps four from the one before.
    #[test]
    fn a_frame_too_short_for_the_figure_to_have_shown_it_is_taken_at_its_count() {
        static CACHES: Accountant = Accountant::new(40 * ITEM);
        let previews = on(&CACHES, || Ok(u64::MAX));
        let draws = || previews.takes(12 * ITEM as u64, 0);
        let unseen = [1, SHOWS_AFTER - 1, SHOWS_AFTER].map(|looks| {
            drop(draws());
            let (mut looked, mut drawing) = (0, None);
            let watched = as_they_draw(&CACHES, Instant::now(), || {
                match looked {
                    0 => drawing = draws(),
                    // One in which the frame ends is no look into it.
                    n if n > looks => drawing = None,
                    _ => {}
                }
                looked += 1;
                Ok(())
            });
            watched.expect("the memory is read").expect("a frame has ended").unseen_together() / ITEM as u64
        });
        assert_eq!(unseen, [8, 8, 0]);
    }

    /// Its frames take 20 of the phone's 10,000 items, which leaves an export room on every thread.
    #[test]
    fn a_preview_that_plays_is_looked_at_only_where_its_frames_may_leave_an_export_too_little() {
        static CACHES: Accountant = Accountant::new(40 * ITEM);
        let previews = on(&CACHES, || phone(10_000, &CACHES));
        let _playing = previews.takes(20 * ITEM as u64, 0).expect("there is room for it");
        let mut asked = 0;
        let mut hook = |_, _| {
            asked += 1;
            true
        };
        drop(let_in(&CACHES, || phone(10_000, &CACHES), 1, &mut hook).expect("there is memory for it"));
        assert_eq!(asked, 0, "it waited for a frame to end");
    }

    #[test]
    fn a_preview_goes_on_in_the_gap_between_two_frames_and_ends_a_while_after_the_last_or_with_its_engine() {
        static CACHES: Accountant = Accountant::new(40 * ITEM);
        const GAP: Duration = Duration::from_millis(300);
        let goes_on = || go_on_as_one_is_weighed(&CACHES).is_some();
        let previews = Previews::beside(&CACHES);
        assert!(!goes_on(), "none was drawn");
        let drawing = previews.takes(0, 0);
        assert!(goes_on());
        let ended = Instant::now();
        drop(drawing);
        std::thread::sleep(GAP);
        // A machine under load may sleep for longer than the preview is taken to go on.
        assert!(goes_on() || ended.elapsed() > 2 * GAP, "it ended in the gap");
        until("a preview that is drawn no more has ended", || !goes_on());

        std::mem::forget(previews.takes(0, 0));
        assert!(goes_on());
        drop(previews);
        assert!(!goes_on(), "its engine has closed");
    }

    /// The phone has 40 items, 5 of which the caches hold at first. Its figure shows nothing of what the export may take.
    #[test]
    fn a_frame_has_the_room_on_the_gpu_that_exports_caches_and_other_previews_leave() {
        static CACHES: Accountant = Accountant::new(40 * ITEM);
        let cache = Cache::of(5, &CACHES);
        let engine = || on(&CACHES, || phone(40, &CACHES));
        assert_eq!([40, 41].map(|items| has_room(&engine(), items)), [true, false], "with no export the caches let go");
        assert_eq!(cache.items(), 0);
        let _cache = Cache::of(5, &CACHES);

        let export = let_in(&CACHES, || phone(40, &CACHES), 16, &mut |_, _| true).expect("there is memory for it");
        let beside_layers = |layers: usize| engine().takes(17 * ITEM as u64, (layers * ITEM) as u64).is_some();
        assert_eq!([8, 7].map(beside_layers), [false, true], "the caches are to hold its layers, and hold five");
        let (first, second) = (engine(), engine());
        assert_eq!([20, 12].map(|items| has_room(&first, items)), [false, true], "there are 19 beside the export");
        assert_eq!([8, 7].map(|items| has_room(&second, items)), [false, true], "and 7 beside the first preview");
        assert_eq!([12, 7].map(|items| has_room(&first, items)), [true; 2], "what it has room for it has at each frame");
        drop(export);
        assert!(has_room(&second, 20), "the export has ended");
    }

    /// The phone has 40 items, 30 of which the caches hold, and a frame takes 20 beside its 4 of layers.
    #[test]
    fn with_no_export_the_caches_make_a_frame_room_on_the_gpu_and_keep_off_its_place_until_the_preview_rests() {
        static CACHES: Accountant = Accountant::new(40 * ITEM);
        let draws = |previews: &Previews| previews.takes(20 * ITEM as u64, 4 * ITEM as u64).is_some();
        for in_use in [0, 13] {
            let cache = Cache::with(30, in_use, false, &CACHES);
            let previews = on(&CACHES, || phone(40, &CACHES));
            assert_eq!(draws(&previews), in_use == 0, "a render holds {in_use}, and the caches may have 12");
            if in_use > 0 {
                assert_eq!(cache.most(&CACHES), 40, "the frame that is not drawn there has no place");
                assert!(!previews.0.turn().stands, "nothing has the caches keep off the next one's");
                continue;
            }
            assert_eq!(cache.most(&CACHES), 12, "its layers, and half of what is past them: the GPU has a copy of each");
            assert!(draws(&previews));
            drop(previews.rest());
            assert_eq!(cache.most(&CACHES), 40);
            assert!(draws(&previews) && cache.items() <= 12, "they let go once more, but for {}", cache.items());
        }
        let previews = on(&CACHES, || phone(40, &CACHES));
        let export = let_in(&CACHES, || phone(40, &CACHES), 14, &mut |_, _| true).expect("there is memory for it");
        assert!(draws(&previews));
        drop(export);
        assert!(draws(&previews));
        // The figure is taken to lack the third that the compositor keeps of the frame before, which is there as well then.
        assert_eq!(Cache::of(0, &CACHES).most(&CACHES), 15, "they keep off the place it found beside an export as well");
    }

    /// The phone has 40 items, 14 of which an export takes.
    #[test]
    fn the_caches_keep_nothing_of_what_a_preview_takes_beside_an_export_on_either_compositor() {
        static CACHES: Accountant = Accountant::new(40 * ITEM);
        let kept = || Cache::of(5, &CACHES).most(&CACHES);
        let previews = on(&CACHES, || phone(40, &CACHES));
        let on_the_cpu = |items: usize| drop(previews.takes_on_the_cpu((items * ITEM) as u64, 0));
        on_the_cpu(8);
        let _export = let_in(&CACHES, || phone(40, &CACHES), 14, &mut |_, _| true).expect("there is memory for it");
        assert_eq!(kept(), 26, "nothing is under way for the export to leave the preview");
        on_the_cpu(8);
        assert_eq!(kept(), 18);
        assert!(has_room(&previews, 12), "of which the CPU's frames had eight");
        assert_eq!(kept(), 14);
        on_the_cpu(12);
        assert_eq!(kept(), 14, "it has its place");
        let cache = Cache::of(5, &CACHES);
        on_the_cpu(100);
        assert_eq!((cache.items(), cache.most(&CACHES)), (0, 0), "it is drawn whatever there is");
        assert_eq!([27, 26].map(|items| has_room(&previews, items)), [false, true], "the GPU has the place the CPU had, and no more");
    }

    /// The phone has 40 items, of which an export takes 14 and the compositor keeps 4 of a frame of 12 until it lets go.
    #[test]
    fn exports_and_caches_have_what_the_compositor_lets_go_of_whether_it_was_missing_as_they_were_let_in_or_not() {
        static CACHES: Accountant = Accountant::new(40 * ITEM);
        static KEPT: AtomicUsize = AtomicUsize::new(0);
        let figure = || phone(40 - KEPT.load(Ordering::SeqCst), &CACHES);
        let export = || let_in(&CACHES, figure, 14, &mut |_, _| true).expect("there is memory for it");
        for rests in [true, false] {
            KEPT.store(0, Ordering::SeqCst);
            let previews = on(&CACHES, figure);
            previews.begin(|| KEPT.store(0, Ordering::SeqCst));
            let before = (!rests).then(export);
            assert!(has_room(&previews, 12));
            KEPT.store(4, Ordering::SeqCst);
            drop(previews.rest());
            let _export = before.unwrap_or_else(export);
            let kept = || Cache::of(5, &CACHES).most(&CACHES);
            // Beside one that was there before, the frame has all of its place still.
            assert_eq!(kept(), if rests { 22 } else { 14 });
            previews.has_the_compositor_let_go();
            assert_eq!(kept(), if rests { 26 } else { 18 });
            drop(previews.takes_on_the_cpu(8 * ITEM as u64, 0));
            assert_eq!(kept(), 18, "of the eight items the frame has those its place has still");
        }
    }

    /// The phone has 40 items, of which the compositor keeps 4 of a frame of 12 until it lets go.
    #[test]
    fn the_compositor_lets_go_of_what_it_keeps_where_it_keeps_some_and_has_it_counted_until_it_has() {
        static CACHES: Accountant = Accountant::new(40 * ITEM);
        static KEPT: AtomicUsize = AtomicUsize::new(0);
        static PLACES: Mutex<Vec<u64>> = Mutex::new(Vec::new());
        let places = || PLACES.lock().expect("no test panicked").clone();
        let previews = on(&CACHES, || phone(40 - KEPT.load(Ordering::SeqCst), &CACHES));
        previews.has_the_compositor_let_go();
        previews.begin(|| {
            let place = |drawn: &Arc<Drawn>| drawn.turn.try_lock().expect("nobody holds the record as it lets go").place / ITEM as u64;
            PLACES.lock().expect("no test panicked").extend(super::beside(&CACHES).iter().map(place));
            KEPT.store(0, Ordering::SeqCst);
        });
        previews.has_the_compositor_let_go();
        assert!(places().is_empty(), "it has drawn none");
        assert!(has_room(&previews, 12));
        KEPT.store(4, Ordering::SeqCst);
        previews.has_the_compositor_let_go();
        assert_eq!(places(), [12]);
        assert!(!has_room(&previews, 41), "the four are in the figure again, and counted beside it no more");
        previews.has_the_compositor_let_go();
        assert_eq!(places(), [12], "it keeps none");
    }

    /// A compositor may wait for seconds until the GPU is through with its last frame.
    #[test]
    fn neither_the_caches_nor_an_export_wait_for_a_compositor_that_lets_go() {
        static CACHES: Accountant = Accountant::new(40 * ITEM);
        let export = || let_in(&CACHES, || phone(40, &CACHES), 8, &mut |_, _| true).expect("there is memory for it");
        let _export = export();
        let previews = on(&CACHES, || phone(40, &CACHES));
        previews.begin(move || {
            let (went_on, others) = mpsc::channel();
            std::thread::spawn(move || {
                CACHES.balance();
                drop(export());
                went_on.send(())
            });
            assert_eq!(others.recv_timeout(HANGS_AFTER), Ok(()), "they wait for it");
        });
        assert!(has_room(&previews, 12));
        previews.has_the_compositor_let_go();
        assert_eq!(previews.0.turn().most, 0, "it was asked to");
    }

    /// The phone has 40 items, 14 of which an export on the GPU takes, and the CPU's frame 8, which leaves 18.
    #[test]
    fn the_caches_keep_the_layers_of_a_frame_the_cpu_draws_and_half_of_what_is_past_them_beside_an_export_on_the_gpu() {
        static CACHES: Accountant = Accountant::new(40 * ITEM);
        let kept = [0, 6].map(|layers| {
            let previews = on(&CACHES, || phone(40, &CACHES));
            let _export = admit(&CACHES, || phone(40, &CACHES), None, &bare(Compositor::Gpu, 14 * ITEM as u64, 0)).expect("there is memory for it");
            drop(previews.takes_on_the_cpu(8 * ITEM as u64, layers * ITEM as u64));
            Cache::of(0, &CACHES).most(&CACHES)
        });
        assert_eq!(kept, [9, 12]);
    }

    #[test]
    fn what_there_was_for_previews_stands_until_the_figure_lacks_more_than_the_compositor_may_keep() {
        static CACHES: Accountant = Accountant::new(40 * ITEM);
        static FIGURE: AtomicUsize = AtomicUsize::new(40);
        let previews = on(&CACHES, || phone(FIGURE.load(Ordering::SeqCst), &CACHES));
        let have_room = |figure: usize, items: [usize; 2]| {
            FIGURE.store(figure, Ordering::SeqCst);
            items.map(|items| has_room(&previews, items))
        };
        assert_eq!(have_room(40, [41, 30]), [false, true]);
        assert_eq!(have_room(10, [41, 36]), [false, true], "it keeps between 10 and 30, so there are 40 still");
        assert_eq!(have_room(2, [39, 38]), [false, true], "it keeps 36 at the most");
        assert_eq!(have_room(34, [47, 46]), [false, true], "it keeps 12 of 38 at the least");
        drop(previews.rest());
        assert_eq!(have_room(20, [36, 35]), [false, true], "it rested, and keeps 15 of 46");

        previews.begin(|| ());
        assert_eq!(have_room(40, [41, 30]), [false, true]);
        previews.has_the_compositor_let_go();
        assert_eq!(have_room(5, [20, 5]), [false, true], "it keeps none of the ten it had, and the figure has not risen");
    }

    #[test]
    fn a_frame_finds_what_is_kept_of_no_use_where_the_one_before_was_another_picture_or_one_that_changed_and_it_does_not() {
        let shown = |comp, max_side| Shown { comp: ItemId(comp), at: Tick::ZERO, max_side, pixels: false };
        let [this, smaller, other] = [shown(1, 0), shown(1, 640), shown(2, 0)];
        let found = |before: Shown, changed: bool, now: Shown, changes: bool| {
            let mut turn = Turn { kept: 10, ..Turn::default() };
            assert_eq!(turn.finds(before, changed, None), 0, "it has drawn nothing before");
            turn.finds(now, changes, None)
        };
        for changes in [false, true] {
            assert_eq!([this, smaller, other].map(|before| found(before, changes, this, changes)), [0, 10, 10]);
            assert_eq!(found(this, !changes, this, changes), 10);
        }
        let mut turn = Turn { place: 40, stands: true, ..Turn::default() };
        let in_turn = [this, other, this, other].map(|now| {
            let found = turn.finds(now, false, None);
            assert!(turn.begins(30 + found, 0, u64::MAX));
            turn.ends();
            (found, turn.kept, turn.most)
        });
        assert_eq!(in_turn, [(0, 10, 30), (10, 10, 40), (10, 10, 40), (10, 10, 40)], "what it found is no part of what is kept of it");
    }

    /// Of frames of one, two and four blurred layers of 3840 by 2160 pixels, counted at so many mebibytes, so many were measured to be
    /// kept on a Mac.
    #[test]
    fn what_the_compositor_keeps_of_a_frame_is_a_third_as_far_as_it_has_a_place_for_that() {
        let kept_of = |mebibytes: u64, fits: Option<u64>| {
            let mut turn = Turn { fits, takes: mebibytes << 20, ..Turn::default() };
            turn.ends();
            turn.kept >> 20
        };
        let four_k = || Some(kept_by_the_gpu(3840 * 2160));
        for (counted, kept) in [(2202, 654), (2388, 653), (2940, 716)] {
            assert!((kept - 90..=kept).contains(&kept_of(counted, four_k())), "{counted} counted, {kept} kept: {}", kept_of(counted, four_k()));
        }
        assert_eq!(kept_of(600, four_k()), 200);
        let of_size = |pixels: u64| kept_of(9000, Some(kept_by_the_gpu(pixels)));
        assert_eq!([kept_of(9000, None), of_size(7680 * 4320)], [704, 0], "and no place for a buffer of 506");
        assert_eq!(of_size(1920 * 1080), 506, "sixteen buffers, two of which were read back through");
    }

    /// The phone has 40 items, 20 of which are there once an export of 14 and the compositor, which keeps 4, have theirs.
    #[test]
    fn beside_an_export_a_frame_has_what_is_there_and_what_its_compositor_keeps() {
        static CACHES: Accountant = Accountant::new(40 * ITEM);
        static FIGURE: AtomicUsize = AtomicUsize::new(40);
        let previews = on(&CACHES, || phone(FIGURE.load(Ordering::SeqCst), &CACHES));
        assert!(has_room(&previews, 12));
        drop(previews.rest());
        let _export = let_in(&CACHES, || phone(36, &CACHES), 14, &mut |_, _| true).expect("there is memory for it");
        FIGURE.store(20, Ordering::SeqCst);
        assert_eq!([25, 24].map(|items| has_room(&previews, items)), [false, true]);
    }

    /// The phone has 40 items, 30 of which the caches hold.
    #[test]
    fn the_caches_let_go_of_what_a_frame_the_cpu_draws_lacks() {
        static CACHES: Accountant = Accountant::new(40 * ITEM);
        let cache = Cache::of(30, &CACHES);
        let previews = on(&CACHES, || phone(40, &CACHES));
        let left = [10, 16].map(|items| {
            drop(previews.takes_on_the_cpu((items * ITEM) as u64, 0));
            cache.items()
        });
        assert_eq!(left, [30, 20], "six, and the tenth of their budget the accountant frees with them");
        assert_eq!(cache.most(&CACHES), 40, "they keep what they will once it is drawn");

        let playing = on(&CACHES, || phone(40, &CACHES));
        let _drawing = playing.takes(10 * ITEM as u64, 0).expect("there is room for it");
        drop(previews.takes_on_the_cpu(20 * ITEM as u64, 0));
        assert_eq!(cache.most(&CACHES), 15, "or half of what another preview leaves, of which the GPU has copies");
    }

    /// The phone has 40 items, 14 of which an export takes. The compositor keeps a third of the 36 that a frame takes.
    #[test]
    fn a_preview_keeps_its_place_on_the_gpu_until_an_export_is_weighed_as_it_rests() {
        static CACHES: Accountant = Accountant::new(40 * ITEM);
        let export = || let_in(&CACHES, || phone(40, &CACHES), 14, &mut |_, _| true).expect("there is memory for it");
        let previews = on(&CACHES, || phone(40, &CACHES));
        assert!(has_room(&previews, 36));
        let first = as_they_play(&previews, &AtomicUsize::new(0), 0, usize::MAX, export);
        assert!(has_room(&previews, 36), "it went on as the export was let in");
        drop(previews.rest());
        assert!(has_room_at_once(&previews, 36), "none was weighed since");
        drop(previews.rest());
        let second = export();
        assert_eq!([36, 25, 24, 12].map(|items| has_room(&previews, items)), [false, false, true, true], "12 are left beside the 12 it keeps");
        drop((first, second));

        for goes in [Previews::end as fn(&Previews), |previews| previews.begin(|| ())] {
            assert!(has_room(&previews, 26));
            goes(&previews);
            let _export = export();
            assert_eq!([27, 26].map(|items| has_room(&previews, items)), [false, true], "a compositor that is gone keeps nothing");
        }
    }

    #[test]
    fn a_preview_that_has_its_place_is_drawn_while_an_export_is_weighed() {
        static CACHES: Accountant = Accountant::new(40 * ITEM);
        let previews = on(&CACHES, || phone(40, &CACHES));
        assert!(has_room(&previews, 10));
        assert!(has_room_at_once(&previews, 10));
    }
}
