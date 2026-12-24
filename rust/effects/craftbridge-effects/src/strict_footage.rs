//! What a strict export refuses, for the hardware path's frames, whose own job is not strict (AD7).
//!
//! EffectCraft stops a strict export where a movie or a vector gives no picture part way. Its renderer
//! finds that out as it reads the footage, and only for a strict job: one that is not strict draws the
//! frame without the picture, and tells neither its caller nor its sink. A strict job holds every frame
//! back from its sink until the last has rendered, so the hardware path renders its frames in one that is
//! not, and hands that job [`StrictFootage`] in place of the session's footage. Each read passes through as
//! it came, and one a strict job would stop at stops the movie, in the words EffectCraft gives it. The job's
//! project gives way to [`vectors_apart`]'s, by which a read says whether a vector was to be drawn in its place.

use std::borrow::Cow;
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::atomic::AtomicBool;
use std::sync::{Arc, Mutex, PoisonError};
use std::thread::{self, ThreadId};

use effectcraft_engine::project::{Footage, FootageKind, Item, ItemId, ItemKind, Layer, LayerSource, Project, Uid, Value, essential};
use effectcraft_model::Model;
use effectcraft_raster::AuxChannels;
use effectcraft_raster::channels3d::AuxNeed;
use effectcraft_render::disk_cache::{DiskCache, Frame8};
use effectcraft_render::reads::ReadLog;
use effectcraft_render::{FloatCurve, FootageSource, Image, LocalizeConfig, LocalizeReport, RenderRead, continuously_rasterised, is_vector_footage};
use effectcraft_time::Tick;

use crate::hardware::Failure;

/// The session's footage, for a job that must stop where a strict one would.
///
/// The rule is EffectCraft's own (`Renderer::required` and `Renderer::note_picture_failure`): the picture of
/// a movie or a vector is required, whichever of the layer's footage and its proxy is shown; a read that
/// gives none is made once more, since any read can fail once; and a still image or a frame of a sequence
/// that cannot be read is left out of the frame, as a strict export leaves it. EffectCraft's rule sees only
/// the pictures its renderer draws, and this sees every read, so a picture that only an expression samples
/// (`sampleImage`) is required here too, where a strict export takes one that cannot be read as transparent.
///
/// Whether a picture stands for a vector that could not be drawn is a matter of the layer that asks for it: two
/// layers may show one item, and only one of them be continuously rasterised. No call names its layer or its
/// frame, and neither does its thread: one that waits for a loop over a layer's pixels takes up another frame
/// meanwhile, and reads what that frame's layers show. The item tells them apart, since [`vectors_apart`] gives
/// the layers that have a vector drawn an item no other layer shows. Such a layer's draw and the read of what it
/// shows instead are made one after the other, by one thread and into one [`ReadLog`], or both into none. The
/// frames of a blend are read into a log of its own, but in a render that keeps nothing, such as `sampleImage`'s,
/// where the first of them counts as what the layer shows. So a draw that failed is kept for its thread and its
/// log until a read of that item ([`Undrawn`]).
pub(crate) struct StrictFootage<'a> {
    inner: &'a dyn FootageSource,
    failure: &'a Failure,
    readings: Mutex<HashMap<ThreadId, Reading>>,
}

/// Where one thread is in its reads.
#[derive(Default)]
struct Reading {
    /// The log its reads are noted in now, by its address, which is only ever compared.
    log: Option<usize>,
    /// One for each log at most: a layer's own expression may sample another layer between its draw and the
    /// read that follows.
    undrawn: Vec<Undrawn>,
}

/// A continuously rasterised vector that could not be drawn at its layer's scale. EffectCraft shows the layer's
/// ordinary picture instead, or its proxy's, and fails when that cannot be read either, in words that name
/// both, and whatever kind of file the proxy is.
///
/// The read of that picture takes it, whether it gives one or not. A blend that has a frame to show gives the
/// layer its picture without that read. It then ends as EffectCraft keeps what it made of the layer, for which
/// it first asks [`FootageSource::called_off`].
struct Undrawn {
    item: ItemId,
    file: String,
    log: Option<usize>,
}

/// What a vector's copy adds to the vector's id. EffectCraft keeps the pictures `sampleImage` takes from one job to
/// the next, by the ids their layers name, so a copy's must name the same vector in every job and never an item of the
/// session's. The project's next free id does neither: the session, which does not know it is taken, gives it to what
/// it makes next. No session counts as far as this, and twice as far is still exact in the `f64` by which a Media
/// Replacement names its item.
const COPY: u64 = 1 << 52;

/// `project`, with a copy of each vector that a layer has drawn continuously rasterised, which every such layer
/// shows in place of the vector: a copy is read only where its own layer's draw has failed, whatever other layers
/// show of the vector itself. The copies follow every other item, so an expression that asks for footage by its name
/// still finds the vector. A project without such a layer is handed back as it is, and so is one whose file has its
/// ids start past [`COPY`], where a read is told by its thread and its log alone.
pub(crate) fn vectors_apart(project: &Project) -> Cow<'_, Project> {
    let mut apart = Cow::Borrowed(project);
    if project.next_id >= COPY {
        return apart;
    }
    for (comp, layer) in project.comps().flat_map(|(id, comp)| comp.layers.iter().map(|layer| (*id, layer))) {
        for (vector, replaces) in vectors_drawn(project, layer) {
            let apart = apart.to_mut();
            let copy = ItemId(COPY + vector.id.0);
            apart.items.entry(copy).or_insert_with(|| Item { id: copy, ..vector.clone() });
            let Some(shows) = apart.comp_mut(comp).and_then(|comp| comp.layer_mut(layer.id)) else { continue };
            match replaces {
                None => shows.source = LayerSource::Footage { item: copy },
                Some(property) => {
                    if let Some(media) = shows.props.find_mut(property) {
                        media.value = Value::Scalar(copy.0 as f64);
                    }
                }
            }
        }
    }
    apart
}

/// The vectors drawn continuously rasterised that `layer` names: the footage it shows, or, of a layer that shows a
/// composition, the footage its Media Replacement properties put into the layers in there, each with its property.
fn vectors_drawn<'a>(project: &'a Project, layer: &Layer) -> Vec<(&'a Item, Option<Uid>)> {
    let drawn = |by: &Layer, item| project.item(item).filter(|item| matches!(&item.kind, ItemKind::Footage(footage) if continuously_rasterised(by, footage)));
    match layer.source {
        LayerSource::Footage { item } => drawn(layer, item).map(|vector| (vector, None)).into_iter().collect(),
        LayerSource::Comp { item } => {
            let mut vectors = Vec::new();
            let Some((shown, controls)) = project.comp(item).and_then(|comp| Some((comp, comp.essential.as_ref()?))) else { return vectors };
            let Some(properties) = essential::group(layer) else { return vectors };
            properties.walk("", &mut |_, property| {
                let control = essential::control_of(&property.match_id).and_then(|id| controls.resolve(id)).map(|control| &control.kind);
                let (Some(essential::EgKind::Media { layer }), Value::Scalar(item)) = (control, &property.value) else { return };
                vectors.extend(shown.layer(*layer).and_then(|by| drawn(by, ItemId(*item as u64))).map(|vector| (vector, Some(property.uid))));
            });
            vectors
        }
        _ => Vec::new(),
    }
}

impl<'a> StrictFootage<'a> {
    /// `inner`, with the first picture it cannot give kept in `failure`.
    pub(crate) fn new(inner: &'a dyn FootageSource, failure: &'a Failure) -> Self {
        Self { inner, failure, readings: Mutex::default() }
    }

    /// `change`, made to where this thread is in its reads.
    fn here<R>(&self, change: impl FnOnce(&mut Reading) -> R) -> R {
        change(self.readings.lock().unwrap_or_else(PoisonError::into_inner).entry(thread::current().id()).or_default())
    }

    /// `read`, handed the log it is noted in and the vectors this thread has not drawn. They are out of the
    /// thread's reach until it ends, since a read that waits may have the thread do another frame's work.
    fn reading<R>(&self, read: impl FnOnce(Option<usize>, &mut Vec<Undrawn>) -> R) -> R {
        let (log, mut undrawn) = self.here(|reading| (reading.log, std::mem::take(&mut reading.undrawn)));
        let answer = read(log, &mut undrawn);
        self.here(|reading| reading.undrawn = undrawn);
        answer
    }

    /// `read`, made once more when it gives nothing, and `failed` when it gives nothing again. A read that was
    /// called off, the first or the second, is no failure.
    fn required(&self, read: impl Fn() -> Option<Arc<Image>>, failed: impl FnOnce()) -> Option<Arc<Image>> {
        let picture = read().or_else(|| (!self.inner.called_off()).then(&read).flatten());
        if picture.is_none() && !self.inner.called_off() {
            failed();
        }
        picture
    }

    /// `read`, which reads the picture `footage` gives for `item`.
    fn picture(&self, item: ItemId, footage: &Footage, read: impl Fn() -> Option<Arc<Image>>) -> Option<Arc<Image>> {
        self.reading(|log, undrawn| {
            let own = undrawn.iter().position(|vector| (vector.item, vector.log) == (item, log)).map(|at| undrawn.remove(at));
            self.required(read, || {
                if let Some(words) = self.refusal(footage, own) {
                    self.failure.set(words);
                }
            })
        })
    }

    /// What a strict export says of a picture of `footage` that cannot be read, shown in place of `undrawn`
    /// where that is a vector, or `None` where it goes on without the picture.
    fn refusal(&self, footage: &Footage, undrawn: Option<Undrawn>) -> Option<String> {
        let file = &footage.path;
        if let Some(Undrawn { file: vector, .. }) = undrawn {
            return Some(if vector == *file {
                format!("Could not draw or decode {file}")
            } else {
                format!("Could not draw {vector} or decode its proxy {file}")
            });
        }
        if footage.kind != FootageKind::Video && !is_vector_footage(footage) {
            return None;
        }
        Some(match self.inner.render_problem(footage, RenderRead::Ordinary) {
            Some(why) => format!("Could not decode {file}: {why}"),
            None => format!("Could not decode {file}"),
        })
    }
}

impl FootageSource for StrictFootage<'_> {
    fn frame(&self, item: ItemId, footage: &Footage, t: Tick) -> Option<Arc<Image>> {
        self.picture(item, footage, || self.inner.frame(item, footage, t))
    }
    fn frame_at_size(&self, item: ItemId, footage: &Footage, t: Tick, width: u32, height: u32) -> Option<Arc<Image>> {
        self.picture(item, footage, || self.inner.frame_at_size(item, footage, t, width, height))
    }
    fn frame_with(&self, item: ItemId, footage: &Footage, t: Tick, size: Option<(u32, u32)>, float: FloatCurve) -> Option<Arc<Image>> {
        self.picture(item, footage, || self.inner.frame_with(item, footage, t, size, float))
    }
    fn frame_rows(&self, item: ItemId, footage: &Footage, t: Tick, size: Option<(u32, u32)>, float: FloatCurve, rows: (i64, i64)) -> Option<Arc<Image>> {
        self.picture(item, footage, || self.inner.frame_rows(item, footage, t, size, float, rows))
    }
    fn vector_frame(&self, item: ItemId, footage: &Footage, scale: f64) -> Option<Arc<Image>> {
        self.reading(|log, undrawn| {
            undrawn.retain(|vector| vector.log != log);
            self.required(|| self.inner.vector_frame(item, footage, scale), || undrawn.push(Undrawn { item, file: footage.path.clone(), log }))
        })
    }
    /// Nothing is no failure here: the source then has no cheaper picture than [`FootageSource::frame_with`]'s,
    /// which the renderer asks for next.
    fn frame8(&self, item: ItemId, footage: &Footage, t: Tick, size: Option<(u32, u32)>, float: FloatCurve) -> Option<Arc<Frame8>> {
        self.inner.frame8(item, footage, t, size, float)
    }
    fn reads_rows(&self, footage: &Footage, t: Tick) -> bool {
        self.inner.reads_rows(footage, t)
    }
    fn audio(&self, item: ItemId, footage: &Footage, t: Tick, frames: usize, rate: u32) -> Option<Vec<f32>> {
        self.inner.audio(item, footage, t, frames, rate)
    }
    fn try_audio(&self, item: ItemId, footage: &Footage, t: Tick, frames: usize, rate: u32) -> Result<Option<Vec<f32>>, String> {
        self.inner.try_audio(item, footage, t, frames, rate)
    }
    fn aux(&self, item: ItemId, footage: &Footage, t: Tick) -> Option<Arc<AuxChannels>> {
        self.inner.aux(item, footage, t)
    }
    fn aux_for(&self, item: ItemId, footage: &Footage, t: Tick, need: &AuxNeed) -> Option<Arc<AuxChannels>> {
        self.inner.aux_for(item, footage, t, need)
    }
    fn aux_names(&self, item: ItemId, footage: &Footage, t: Tick) -> Option<Arc<AuxChannels>> {
        self.inner.aux_names(item, footage, t)
    }
    fn set_aux_footage(&self, paths: &[String]) {
        self.inner.set_aux_footage(paths);
    }
    fn set_aux_needs(&self, needs: &[(String, AuxNeed)]) {
        self.inner.set_aux_needs(needs);
    }
    fn set_disk_cache(&self, cache: Option<Arc<DiskCache>>) {
        self.inner.set_disk_cache(cache);
    }
    fn set_localizer(&self, config: Option<LocalizeConfig>) {
        self.inner.set_localizer(config);
    }
    fn localize_status(&self) -> Option<LocalizeReport> {
        self.inner.localize_status()
    }
    fn model(&self, item: ItemId, footage: &Footage) -> Option<Arc<Model>> {
        self.inner.model(item, footage)
    }
    fn set_cache_budget(&self, bytes: usize) {
        self.inner.set_cache_budget(bytes);
    }
    fn purge(&self) {
        self.inner.purge();
    }
    fn forget(&self, path: &str) {
        self.inner.forget(path);
    }
    fn set_conform_folder(&self, folder: Option<PathBuf>) {
        self.inner.set_conform_folder(folder);
    }
    fn cache_budget(&self) -> Option<usize> {
        self.inner.cache_budget()
    }
    fn cancellable(&self, cancel: &Arc<AtomicBool>, f: &mut dyn FnMut()) {
        self.inner.cancellable(cancel, f);
    }
    /// EffectCraft asks this as it keeps what it made of a layer, so the layer's own read is over ([`Undrawn`]).
    fn called_off(&self) -> bool {
        self.here(|reading| reading.undrawn.clear());
        self.inner.called_off()
    }
    fn recording(&self, reads: &ReadLog, f: &mut dyn FnMut()) {
        let log = Some(std::ptr::from_ref(reads).addr());
        let outer = self.here(|reading| std::mem::replace(&mut reading.log, log));
        self.inner.recording(reads, f);
        self.here(|reading| reading.log = outer);
    }
    fn clock_problem(&self, footage: &Footage) -> Option<String> {
        self.inner.clock_problem(footage)
    }
    fn problem(&self, footage: &Footage) -> Option<String> {
        self.inner.problem(footage)
    }
    fn render_problem(&self, footage: &Footage, usage: RenderRead) -> Option<String> {
        self.inner.render_problem(footage, usage)
    }
    fn item_problem(&self, item: &Item) -> Option<String> {
        self.inner.item_problem(item)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use effectcraft_engine::project::{Comp, build};
    use effectcraft_render::{CancellableFootage, NoFootage};
    use effectcraft_time::FrameRate;

    /// A source that notes each call it is asked, with its arguments, and gives each an answer that is not the
    /// trait's own, so a call answered anywhere else is told from one passed on.
    #[derive(Default)]
    struct Asked(Mutex<Vec<String>>);

    impl Asked {
        fn note<T>(&self, call: String, answer: T) -> T {
            self.0.lock().expect("the notes").push(call);
            answer
        }

        fn picture(&self, call: String) -> Option<Arc<Image>> {
            self.note(call, Some(Arc::new(Image::filled(1, 1, [0.5; 4]))))
        }

        fn channels(&self, call: String) -> Option<Arc<AuxChannels>> {
            self.note(call, Some(Arc::new(AuxChannels { width: 3, ..AuxChannels::default() })))
        }
    }

    // The lint names a method EffectCraft adds, which this must note before a test can ask it.
    #[deny(clippy::missing_trait_methods)]
    impl FootageSource for Asked {
        fn frame(&self, item: ItemId, footage: &Footage, t: Tick) -> Option<Arc<Image>> {
            self.picture(format!("frame {item:?} {} {t:?}", footage.path))
        }
        fn frame_at_size(&self, item: ItemId, footage: &Footage, t: Tick, width: u32, height: u32) -> Option<Arc<Image>> {
            self.picture(format!("frame_at_size {item:?} {} {t:?} {width} {height}", footage.path))
        }
        fn frame_with(&self, item: ItemId, footage: &Footage, t: Tick, size: Option<(u32, u32)>, float: FloatCurve) -> Option<Arc<Image>> {
            self.picture(format!("frame_with {item:?} {} {t:?} {size:?} {float:?}", footage.path))
        }
        fn frame_rows(&self, item: ItemId, footage: &Footage, t: Tick, size: Option<(u32, u32)>, float: FloatCurve, rows: (i64, i64)) -> Option<Arc<Image>> {
            self.picture(format!("frame_rows {item:?} {} {t:?} {size:?} {float:?} {rows:?}", footage.path))
        }
        fn vector_frame(&self, item: ItemId, footage: &Footage, scale: f64) -> Option<Arc<Image>> {
            self.picture(format!("vector_frame {item:?} {} {scale}", footage.path))
        }
        fn frame8(&self, item: ItemId, footage: &Footage, t: Tick, size: Option<(u32, u32)>, float: FloatCurve) -> Option<Arc<Frame8>> {
            let picture = Frame8 { width: 1, height: 1, rgba: vec![7; 4] };
            self.note(format!("frame8 {item:?} {} {t:?} {size:?} {float:?}", footage.path), Some(Arc::new(picture)))
        }
        fn reads_rows(&self, footage: &Footage, t: Tick) -> bool {
            self.note(format!("reads_rows {} {t:?}", footage.path), true)
        }
        fn audio(&self, item: ItemId, footage: &Footage, t: Tick, frames: usize, rate: u32) -> Option<Vec<f32>> {
            self.note(format!("audio {item:?} {} {t:?} {frames} {rate}", footage.path), Some(vec![0.25]))
        }
        fn try_audio(&self, item: ItemId, footage: &Footage, t: Tick, frames: usize, rate: u32) -> Result<Option<Vec<f32>>, String> {
            self.note(format!("try_audio {item:?} {} {t:?} {frames} {rate}", footage.path), Err("no sound".into()))
        }
        fn aux(&self, item: ItemId, footage: &Footage, t: Tick) -> Option<Arc<AuxChannels>> {
            self.channels(format!("aux {item:?} {} {t:?}", footage.path))
        }
        fn aux_for(&self, item: ItemId, footage: &Footage, t: Tick, need: &AuxNeed) -> Option<Arc<AuxChannels>> {
            self.channels(format!("aux_for {item:?} {} {t:?} {need:?}", footage.path))
        }
        fn aux_names(&self, item: ItemId, footage: &Footage, t: Tick) -> Option<Arc<AuxChannels>> {
            self.channels(format!("aux_names {item:?} {} {t:?}", footage.path))
        }
        fn set_aux_footage(&self, paths: &[String]) {
            self.note(format!("set_aux_footage {paths:?}"), ());
        }
        fn set_aux_needs(&self, needs: &[(String, AuxNeed)]) {
            self.note(format!("set_aux_needs {needs:?}"), ());
        }
        fn set_disk_cache(&self, cache: Option<Arc<DiskCache>>) {
            self.note(format!("set_disk_cache {}", cache.is_some()), ());
        }
        fn set_localizer(&self, config: Option<LocalizeConfig>) {
            self.note(format!("set_localizer {:?}", config.map(|config| config.folder)), ());
        }
        fn localize_status(&self) -> Option<LocalizeReport> {
            self.note("localize_status".into(), Some(LocalizeReport { files: 5, ..LocalizeReport::default() }))
        }
        fn model(&self, item: ItemId, footage: &Footage) -> Option<Arc<Model>> {
            self.note(format!("model {item:?} {}", footage.path), None)
        }
        fn set_cache_budget(&self, bytes: usize) {
            self.note(format!("set_cache_budget {bytes}"), ());
        }
        fn purge(&self) {
            self.note("purge".into(), ());
        }
        fn forget(&self, path: &str) {
            self.note(format!("forget {path}"), ());
        }
        fn set_conform_folder(&self, folder: Option<PathBuf>) {
            self.note(format!("set_conform_folder {folder:?}"), ());
        }
        fn cache_budget(&self) -> Option<usize> {
            self.note("cache_budget".into(), Some(11))
        }
        fn cancellable(&self, cancel: &Arc<AtomicBool>, f: &mut dyn FnMut()) {
            f();
            self.note(format!("cancellable {cancel:?}"), ());
        }
        fn called_off(&self) -> bool {
            self.note("called_off".into(), true)
        }
        fn recording(&self, _: &ReadLog, f: &mut dyn FnMut()) {
            f();
            self.note("recording".into(), ());
        }
        fn clock_problem(&self, footage: &Footage) -> Option<String> {
            self.note(format!("clock_problem {}", footage.path), Some("clock".into()))
        }
        fn problem(&self, footage: &Footage) -> Option<String> {
            self.note(format!("problem {}", footage.path), Some("damaged".into()))
        }
        fn render_problem(&self, footage: &Footage, usage: RenderRead) -> Option<String> {
            self.note(format!("render_problem {} {}", footage.path, usage == RenderRead::Fallback), Some("undrawn".into()))
        }
        fn item_problem(&self, item: &Item) -> Option<String> {
            self.note(format!("item_problem {}", item.name), Some("offline".into()))
        }
    }

    /// One call of the trait, about a file, with its answer in words, so the answers of every method are
    /// compared alike.
    type Call = fn(&dyn FootageSource, &Footage) -> String;

    const ITEM: ItemId = ItemId(4);
    const AT: Tick = Tick(9);

    /// The answer of a call that runs what it is handed: how often it ran it.
    fn runs(call: impl FnOnce(&mut dyn FnMut())) -> String {
        let mut ran = 0;
        call(&mut || ran += 1);
        format!("ran {ran}")
    }

    /// Every call of the trait.
    const CALLS: [Call; 28] = [
        |source, f| format!("{:?}", source.frame(ITEM, f, AT).map(|picture| picture.data.clone())),
        |source, f| format!("{:?}", source.frame_at_size(ITEM, f, AT, 2, 3).map(|picture| picture.data.clone())),
        |source, f| format!("{:?}", source.frame_with(ITEM, f, AT, Some((2, 3)), FloatCurve::Gamma24).map(|picture| picture.data.clone())),
        |source, f| format!("{:?}", source.frame_rows(ITEM, f, AT, None, FloatCurve::Gamma24, (1, 2)).map(|picture| picture.data.clone())),
        |source, f| format!("{:?}", source.vector_frame(ITEM, f, 1.5).map(|picture| picture.data.clone())),
        |source, f| format!("{:?}", source.frame8(ITEM, f, AT, Some((2, 3)), FloatCurve::Gamma24)),
        |source, f| format!("{:?}", source.reads_rows(f, AT)),
        |source, f| format!("{:?}", source.audio(ITEM, f, AT, 6, 8)),
        |source, f| format!("{:?}", source.try_audio(ITEM, f, AT, 6, 8)),
        |source, f| format!("{:?}", source.aux(ITEM, f, AT)),
        |source, f| format!("{:?}", source.aux_for(ITEM, f, AT, &AuxNeed::Lookups(Vec::new()))),
        |source, f| format!("{:?}", source.aux_names(ITEM, f, AT)),
        |source, f| format!("{:?}", source.set_aux_footage(std::slice::from_ref(&f.path))),
        |source, f| format!("{:?}", source.set_aux_needs(&[(f.path.clone(), AuxNeed::All)])),
        |source, _| format!("{:?}", source.set_disk_cache(None)),
        |source, _| {
            let config = LocalizeConfig { folder: "copies".into(), max_bytes: 1, network: Vec::new(), disk_space: None };
            format!("{:?}", source.set_localizer(Some(config)))
        },
        |source, _| format!("{:?}", source.localize_status()),
        |source, f| format!("{:?}", source.model(ITEM, f).is_some()),
        |source, _| format!("{:?}", source.set_cache_budget(12)),
        |source, _| format!("{:?}", source.purge()),
        |source, f| format!("{:?}", source.forget(&f.path)),
        |source, _| format!("{:?}", source.set_conform_folder(Some("conformed".into()))),
        |source, _| format!("{:?}", source.cache_budget()),
        |source, _| runs(|f| source.cancellable(&Arc::default(), f)),
        |source, _| format!("{:?}", source.called_off()),
        |source, _| runs(|f| source.recording(&ReadLog::new(), f)),
        |source, f| format!("{:?} {:?} {:?}", source.clock_problem(f), source.problem(f), source.render_problem(f, RenderRead::Fallback)),
        |source, f| {
            let item = Item {
                id: ITEM,
                name: "clip".into(),
                label: Default::default(),
                comment: String::new(),
                parent: None,
                kind: effectcraft_engine::project::ItemKind::Footage(f.clone()),
                proxy: None,
            };
            format!("{:?}", source.item_problem(&item))
        },
    ];

    #[test]
    fn every_call_reaches_the_sessions_footage_as_it_came() {
        let asked = Asked::default();
        let failure = Failure::default();
        let watched = StrictFootage::new(&asked, &failure);
        let footage = Footage { path: "clip.mov".into(), kind: FootageKind::Video, ..Footage::default() };
        let noted = |source: &dyn FootageSource, call: Call| (call(source, &footage), std::mem::take(&mut *asked.0.lock().expect("the notes")));
        for call in CALLS {
            let straight = noted(&asked, call);
            assert!(!straight.1.is_empty(), "the double did not note its call");
            assert_eq!(noted(&watched, call), straight, "a call was not passed on as it came");
        }
        assert_eq!(failure.take(), None, "a picture that reads is no failure");
    }

    #[test]
    fn a_read_that_was_called_off_is_no_failure() {
        let failure = Failure::default();
        let footage = Footage { path: "clip.mov".into(), kind: FootageKind::Video, ..Footage::default() };
        for (called_off, expected) in [(true, None), (false, Some("Could not decode clip.mov".to_string()))] {
            let source = CancellableFootage { inner: &NoFootage, cancel: Arc::new(AtomicBool::new(called_off)), pictured: None };
            assert!(StrictFootage::new(&source, &failure).frame(ITEM, &footage, AT).is_none());
            assert_eq!(failure.take(), expected, "called off: {called_off}");
        }
    }

    /// Footage that gives nothing, whose next read has its thread do the work held here while it waits.
    #[derive(Default)]
    struct Waits(Mutex<Option<Box<dyn FnOnce() + Send>>>);

    impl FootageSource for Waits {
        fn frame(&self, _: ItemId, _: &Footage, _: Tick) -> Option<Arc<Image>> {
            let work = self.0.lock().expect("the work").take();
            if let Some(work) = work {
                work();
            }
            None
        }
    }

    #[test]
    fn a_vector_that_was_not_drawn_waits_for_its_own_layers_read_whatever_is_read_meanwhile() {
        let vector = Footage { path: "art.svg".into(), kind: FootageKind::Still, codec: "SVG".into(), ..Footage::default() };
        let shot = Footage { path: "shot.png".into(), kind: FootageKind::Sequence, ..Footage::default() };
        // The work a read does while it waits asks the very footage that waits, so all three outlive it.
        let (source, failure): (&'static Waits, &'static Failure) = (Box::leak(Box::default()), Box::leak(Box::default()));
        let watched: &'static StrictFootage = Box::leak(Box::new(StrictFootage::new(source, failure)));
        let draw = || assert!(watched.vector_frame(ITEM, &vector, 1.0).is_none());
        let read = |item| assert!(watched.frame(item, &shot, AT).is_none());
        let keep = || assert!(!watched.called_off());
        let elsewhere = |work: &(dyn Fn() + Sync)| thread::scope(|threads| threads.spawn(work).join().expect("the other thread"));
        let into_another_log = |work: &dyn Fn()| watched.recording(&ReadLog::new(), &mut || work());
        let words = || Some("Could not draw art.svg or decode its proxy shot.png".to_string());
        let meanwhile: [(&str, &dyn Fn(), Option<String>); 9] = [
            ("nothing", &|| (), None),
            ("another item's read", &|| read(ItemId(5)), None),
            ("its layer's draw at another moment", &draw, None),
            ("another thread's read of the item", &|| elsewhere(&|| read(ITEM)), None),
            ("another thread's layer, kept", &|| elsewhere(&keep), None),
            (
                "another thread's own vector",
                &|| {
                    elsewhere(&|| {
                        draw();
                        read(ITEM);
                    });
                },
                words(),
            ),
            ("a blend's read", &|| into_another_log(&|| read(ITEM)), None),
            (
                "another frame's layer, kept while a blend's read waits",
                &|| {
                    *source.0.lock().expect("the work") = Some(Box::new(|| assert!(!watched.called_off())));
                    into_another_log(&|| read(ITEM));
                },
                None,
            ),
            (
                "a vector its expression samples",
                &|| {
                    into_another_log(&|| {
                        draw();
                        read(ITEM);
                    });
                },
                words(),
            ),
        ];
        for (what, work, said) in meanwhile {
            draw();
            work();
            assert_eq!(failure.take(), said, "{what}");
            read(ITEM);
            assert_eq!(failure.take(), words(), "{what}: the layer's own read");
            read(ITEM);
            assert_eq!(failure.take(), None, "{what}: a read after the layer's own");
        }
        draw();
        keep();
        read(ITEM);
        assert_eq!(failure.take(), None, "a read after the layer was kept");
    }

    #[test]
    fn the_layers_that_have_a_vector_drawn_show_one_copy_of_it_and_every_other_layer_what_it_showed() {
        let mut project = Project::default();
        let still =
            |path: &str, codec: &str| ItemKind::Footage(Footage { path: path.into(), kind: FootageKind::Still, codec: codec.into(), ..Footage::default() });
        let vector = project.add_item("Art", Default::default(), None, still("art.svg", "SVG"));
        let picture = project.add_item("Shot", Default::default(), None, still("shot.png", "PNG"));
        let showing = |project: &mut Project, layers: &[(ItemId, bool)]| {
            let mut comp = Comp::new(64, 64, FrameRate::FPS_30, Tick::from_seconds_f64(1.0));
            for (item, continuous) in layers {
                let mut layer = build::layer(project, &comp, "Shown", LayerSource::Footage { item: *item }, (64, 64), None);
                layer.switches.collapse = *continuous;
                comp.layers.push(layer);
            }
            project.add_item("Comp", Default::default(), None, ItemKind::Comp(comp.into()))
        };
        let undrawn = showing(&mut project, &[(vector, false), (picture, true)]);
        assert!(matches!(vectors_apart(&project), Cow::Borrowed(_)), "a project with no vector to draw was copied");
        let [both, drawn] = [&[(vector, true), (vector, false)][..], &[(vector, true)]].map(|layers| showing(&mut project, layers));
        let apart = vectors_apart(&project);
        let shown = |comp| apart.comp(comp).expect("the composition").layers.iter().filter_map(|layer| layer.source.item()).collect::<Vec<_>>();
        let copy = shown(drawn)[0];
        assert_eq!((shown(undrawn), shown(both), shown(drawn)), (vec![vector, picture], vec![copy, vector], vec![copy]));
        assert!(project.items.keys().all(|item| *item < copy), "an item comes after the copy");
        let original = project.item(vector).expect("the vector");
        assert_eq!(apart.item(copy), Some(&Item { id: copy, ..original.clone() }));
        assert_eq!(apart.item(vector), Some(original));
        assert_eq!(copy.0 as f64 as u64, copy.0, "a Media Replacement cannot name the copy");
        let copies = |project: &Project| vectors_apart(project).items.keys().filter(|item| !project.items.contains_key(item)).copied().collect::<Vec<_>>();
        let mut later = project.clone();
        let next = later.add_item("Next", Default::default(), None, still("next.png", "PNG"));
        assert_eq!((copies(&project), copies(&later)), (vec![copy], vec![copy]), "the copy's id follows what the session made");
        assert_ne!(next, copy, "the session gave an item the copy's id");
        later.next_id = COPY;
        assert!(matches!(vectors_apart(&later), Cow::Borrowed(_)), "a copy has an id the session may give");
    }
}
