//! What a strict export refuses, for the hardware path's frames, whose own job is not strict (AD7).
//!
//! EffectCraft stops a strict export where a movie or a vector gives no picture part way. Its renderer
//! finds that out as it reads the footage, and only for a strict job: one that is not strict draws the
//! frame without the picture, and tells neither its caller nor its sink. A strict job holds every frame
//! back from its sink until the last has rendered, so the hardware path renders its frames in one that is
//! not, and hands that job [`StrictFootage`] in place of the session's footage. Each read passes through as
//! it came, and one a strict job would stop at stops the movie, in the words EffectCraft gives it.

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::atomic::AtomicBool;
use std::sync::{Arc, Mutex, PoisonError};

use effectcraft_engine::project::{Footage, FootageKind, Item, ItemId};
use effectcraft_model::Model;
use effectcraft_raster::AuxChannels;
use effectcraft_raster::channels3d::AuxNeed;
use effectcraft_render::disk_cache::{DiskCache, Frame8};
use effectcraft_render::reads::ReadLog;
use effectcraft_render::{FloatCurve, FootageSource, Image, LocalizeConfig, LocalizeReport, RenderRead, is_vector_footage};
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
pub(crate) struct StrictFootage<'a> {
    inner: &'a dyn FootageSource,
    failure: &'a Failure,
    /// The file of each continuously rasterised vector that could not be drawn at its layer's scale, by its
    /// item. EffectCraft shows such a layer's ordinary picture instead, or its proxy's, and fails only when
    /// that cannot be read either, in words that name both.
    undrawn: Mutex<HashMap<ItemId, String>>,
}

impl<'a> StrictFootage<'a> {
    /// `inner`, with the first picture it cannot give kept in `failure`.
    pub(crate) fn new(inner: &'a dyn FootageSource, failure: &'a Failure) -> Self {
        Self { inner, failure, undrawn: Mutex::default() }
    }

    /// `read`, made once more when it gives nothing, and `failed` when it gives nothing again. A read that was
    /// called off is no failure.
    fn required(&self, read: impl Fn() -> Option<Arc<Image>>, failed: impl FnOnce()) -> Option<Arc<Image>> {
        let first = read();
        if first.is_some() || self.inner.called_off() {
            return first;
        }
        let second = read();
        if second.is_none() {
            failed();
        }
        second
    }

    /// `read`, which reads the picture `footage` gives for `item`.
    fn picture(&self, item: ItemId, footage: &Footage, read: impl Fn() -> Option<Arc<Image>>) -> Option<Arc<Image>> {
        self.required(read, || {
            if let Some(words) = self.refusal(item, footage) {
                self.failure.set(words);
            }
        })
    }

    /// What a strict export says of a picture of `footage` that cannot be read for `item`, or `None` where it
    /// goes on without the picture.
    fn refusal(&self, item: ItemId, footage: &Footage) -> Option<String> {
        let file = &footage.path;
        if let Some(vector) = self.undrawn.lock().unwrap_or_else(PoisonError::into_inner).get(&item) {
            return Some(if vector == file {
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
        self.required(
            || self.inner.vector_frame(item, footage, scale),
            || {
                self.undrawn.lock().unwrap_or_else(PoisonError::into_inner).insert(item, footage.path.clone());
            },
        )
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
    fn called_off(&self) -> bool {
        self.inner.called_off()
    }
    fn recording(&self, reads: &ReadLog, f: &mut dyn FnMut()) {
        self.inner.recording(reads, f);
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
    use effectcraft_render::{CancellableFootage, NoFootage};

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
}
