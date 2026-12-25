//! One call of the session's exporter, rendered in a folder of its own and moved to its outputs whole.
//!
//! EffectCraft's queue calls the exporter once for each output module of an item and each segment. A call
//! writes in a folder made for it inside the one the core has given the export ([`own_folders`]), so what the
//! exporter makes beside its output, under names it draws, lies there too, and a file that stands at an output
//! is as it was until the whole new one takes its place. Nothing outside this module sees that folder: what the
//! exporter answers, the reason it fails for and its render log name the outputs. A call that has no file to write,
//! each frame being kept, needs no such folder, so one the app may put nothing new in refuses it nothing.
//!
//! [`own_folders`]: craftbridge_core::export::own_folders

use std::fmt::Display;
use std::fs::{self, File};
use std::io;
use std::path::{Path, PathBuf};
use std::sync::atomic::Ordering;

use craftbridge_core::CraftError;
use craftbridge_core::export::{OwnFolders, Place};
use effectcraft_engine::project::render_queue::log_path;
use effectcraft_engine::render_queue::{CANCELLED, ExportJob, ExportResult, Exporter};

use crate::hardware::derived;
use crate::outputs::rendered;

/// Have `exporter` render `job` in a folder of the call's own, the one numbered `call` in that of `folders`, and
/// move what it finished to the job's outputs. Every output is looked at before the job renders, so one that
/// cannot be replaced fails the job there. A job that fails or is stopped moves nothing, its render log neither, but
/// for a stop that comes in the instant before the first move, or for what goes wrong between the moves
/// ([`Place::put`]).
pub(crate) async fn export(
    exporter: &dyn Exporter,
    folders: &OwnFolders,
    call: usize,
    job: &ExportJob<'_>,
    progress: &mut dyn FnMut(u64, u64) -> bool,
) -> Result<ExportResult, String> {
    let own = Own::made(folders, call, job)?;
    let path = own.there(job.path);
    let rendered = exporter.export_async(&derived(job, job.item, &path), progress).await;
    own.finished(job, rendered)
}

/// The folder a call writes in, and where what it writes there goes. The folder goes with it, and all that is
/// left there.
struct Own<'a> {
    /// None where the folders of all the job's files let the app put nothing new in: a call with no file to write has
    /// the exporter look for the frames where they are. It writes no log there either, since it makes a copy beside
    /// the log first.
    folder: Option<String>,
    /// What `folder` stands in place of at the start of the job's paths.
    above: &'a str,
    /// The place of each output the call is to write, with the file for it in the folder.
    files: Vec<(Place, PathBuf)>,
    /// Each frame that is kept as it is, which the sequence would lack were it gone by the end.
    kept: Vec<PathBuf>,
    /// The render log's, likewise; none where it cannot be written, which fails no render.
    log: Option<(Place, PathBuf)>,
}

impl<'a> Own<'a> {
    fn made(folders: &OwnFolders, call: usize, job: &ExportJob<'a>) -> Result<Self, String> {
        let outputs = || rendered(job.project, job.item, job.path);
        let sequence = job.item.output.format.is_sequence();
        // A frame's number goes to the first `#` of a sequence's path, in a folder's name too, so `above` ends
        // before it: the numbered folders are made in the call's own.
        let fixed = if sequence { job.path.split('#').next().unwrap_or(job.path) } else { job.path };
        let above = fixed.rsplit_once('/').map_or("", |(above, _)| above);
        let log = log_path(job.path);
        let unmade = |error: io::Error| refused(format_args!("{above}: {error}"));
        // That of any file will do, and the first may have none: a frame that is kept where no new file can be put.
        let folder = outputs().chain([log.clone()]).find_map(|file| Some(folders.of(Path::new(&file))?.join(call.to_string())));
        let folder = folder.map(|folder| {
            fs::create_dir(&folder).map_err(unmade)?;
            folder.into_os_string().into_string().map_err(|folder| refused(format_args!("{}: its name is no UTF-8", folder.display())))
        });
        let mut own = Self { folder: folder.transpose()?, above, files: Vec::new(), kept: Vec::new(), log: None };
        for output in outputs() {
            let (there, output) = (PathBuf::from(own.there(&output)), PathBuf::from(output));
            if sequence && job.item.settings.skip_existing && output.exists() {
                if own.folder.is_some() {
                    // The exporter passes over a frame that is there, and looks for it where it writes.
                    empty_file(&there).map_err(unmade)?;
                }
                own.kept.push(output);
                continue;
            }
            // A strict job refuses a link, and any other writes the file it leads to.
            let place = if job.strict_footage { folders.replaceable(&output) } else { folders.replaceable_through(&output) };
            own.files.push((place.map_err(refused)?, there));
        }
        own.log = folders.replaceable(Path::new(&log)).ok().map(|place| (place, own.there(&log).into()));
        Ok(own)
    }

    /// Where the call writes the file of `path`, one of the job's.
    fn there(&self, path: &str) -> String {
        self.folder.as_ref().map_or_else(|| path.to_string(), |folder| format!("{folder}{}", path.strip_prefix(self.above).unwrap_or(path)))
    }

    /// `text` of the exporter's, with the folder it stands in place of put back.
    fn told(&self, text: &str) -> String {
        self.folder.as_ref().map_or_else(|| text.to_string(), |folder| text.replace(folder, self.above))
    }

    fn finished(mut self, job: &ExportJob, rendered: Result<ExportResult, String>) -> Result<ExportResult, String> {
        let result = rendered.map_err(|why| self.told(&why))?;
        // The log is put in the outputs' words first, so that it follows the files at once.
        let written = result.log.as_ref().and_then(|_| self.log.take());
        let retold = |there: &Path| fs::read_to_string(there).and_then(|log| fs::write(there, self.told(&log)));
        let written = written.filter(|(_, there)| retold(there).is_ok());
        let logged = moved(std::mem::take(&mut self.files), written, || self.may_move(job)).map_err(|why| match why {
            CraftError::Cancelled => CANCELLED.to_string(),
            why => refused(why),
        })?;
        let log = result.log.as_deref().filter(|_| logged).map(|log| self.told(log));
        Ok(ExportResult { path: self.told(&result.path), log, ..result })
    }

    /// The last look before the first move, at the stop and at the frames that are kept: once one file has gone to its
    /// output, they all do.
    fn may_move(&self, job: &ExportJob) -> Result<(), CraftError> {
        if job.stop.is_some_and(|stop| stop.load(Ordering::Relaxed)) {
            return Err(CraftError::Cancelled);
        }
        let gone = self.kept.iter().find(|frame| !frame.exists());
        gone.map_or(Ok(()), |frame| {
            Err(CraftError::io(format!("cannot keep {}: it has changed since the export began, and is no longer there", frame.display())))
        })
    }
}

/// Move all that a call finished to its places, and answer whether the render log went. The files go together, since
/// each [`Place::put`] writes the whole journal, and the log after them by itself: one that cannot go fails no render.
/// No file of an export goes to an output but from here.
fn moved(files: Vec<(Place, PathBuf)>, log: Option<(Place, PathBuf)>, last_look: impl FnOnce() -> Result<(), CraftError>) -> Result<bool, CraftError> {
    Place::put(files, last_look)?;
    Ok(log.is_some_and(|log| Place::put([log], || Ok(())).is_ok()))
}

impl Drop for Own<'_> {
    fn drop(&mut self) {
        // What the disk keeps goes with the export's folder, which the core takes away.
        let _ = self.folder.as_ref().map(fs::remove_dir_all);
    }
}

/// `why` in the form EffectCraft's exporter gives a failure of the disk.
fn refused(why: impl Display) -> String {
    format!("i/o: {why}")
}

fn empty_file(path: &Path) -> io::Result<()> {
    path.parent().map_or(Ok(()), fs::create_dir_all)?;
    File::create(path).map(drop)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::outputs::tests::{files_below, watch};
    use crate::runner::export;
    use crate::session;
    use craftbridge_core::export::own_folders;
    use effectcraft_automation::Backend;
    use effectcraft_engine::project::ItemId;
    use effectcraft_engine::project::render_queue::{OutputFormat, RenderSettings, sequence_path};
    use serde_json::{Value, json};
    use std::os::unix::fs::{PermissionsExt, symlink};
    use std::path::PathBuf;
    use std::sync::Arc;

    const EARLIER: &[u8] = b"an earlier file";

    /// A project of one composition of five frames in a scratch folder, exported by EffectCraft's own exporter,
    /// which is held to write nothing at an output, unless the test gives another.
    struct Rig {
        backend: Backend,
        dir: tempfile::TempDir,
    }

    fn rig() -> Rig {
        let mut backend = session::tests::backend_running([
            ("comp.new", json!({"name": "A", "width": 16, "height": 16, "duration": 0.5, "frameRate": 10})),
            ("layer.newSolid", json!({"comp": 1, "name": "Bg"})),
        ]);
        let dir = tempfile::tempdir().expect("a scratch folder");
        watch(&mut backend, dir.path());
        Rig { backend, dir }
    }

    impl Rig {
        fn at(&self, name: &str) -> PathBuf {
            self.dir.path().join(name)
        }

        /// Put the earlier file at `name`.
        fn earlier(&self, name: &str) -> PathBuf {
            fs::write(self.at(name), EARLIER).expect("the earlier file");
            self.at(name)
        }

        /// Queue an item with each of `items`, the output of each a name in the scratch folder, and export the
        /// queue.
        fn export(&mut self, items: &[Value], allow_missing: bool) -> Result<Value, CraftError> {
            for item in items {
                let mut item = item.clone();
                item["output"] = json!(self.at(item["output"].as_str().expect("an output")));
                self.backend.exec("renderQueue.add", item).expect("the item is queued");
            }
            export(&mut self.backend, &json!({"queue": true, "allowMissing": allow_missing}), &mut |_, _, _| true, &mut |_| Ok(()))
        }

        /// [`Rig::export`] while the folder `name` takes no new file, or none for a user every permission yields to, who
        /// has no such folder.
        fn export_with_closed(&mut self, name: &str, items: &[Value], allow_missing: bool) -> Option<Result<Value, CraftError>> {
            let folder = self.at(name);
            let set = |mode| fs::set_permissions(&folder, fs::Permissions::from_mode(mode)).expect("the folder's permissions");
            set(0o555);
            let answer = File::create(folder.join("probe")).is_err().then(|| self.export(items, allow_missing));
            // The folder goes with the test.
            set(0o755);
            answer
        }

        fn files(&self) -> Vec<String> {
            files_below(self.dir.path()).into_iter().collect()
        }
    }

    /// An exporter that does as the test says with each job.
    struct Does(fn(&ExportJob) -> Result<ExportResult, String>);

    impl Exporter for Does {
        fn formats(&self) -> Vec<OutputFormat> {
            vec![OutputFormat::H264, OutputFormat::PngSequence]
        }
        fn supports_skip_existing(&self, _: &RenderSettings) -> bool {
            true
        }
        fn export(&self, job: &ExportJob, _: &mut dyn FnMut(u64, u64) -> bool) -> Result<ExportResult, String> {
            (self.0)(job)
        }
    }

    /// The error of a movie exported by `exporter` over an earlier file, where nothing else was and nothing else is
    /// left.
    fn refused_over_a_file(exporter: fn(&ExportJob) -> Result<ExportResult, String>) -> (PathBuf, CraftError) {
        let mut rig = rig();
        rig.backend.session().expect("a session").exporter = Some(Arc::new(Does(exporter)));
        let output = rig.earlier("movie.mp4");
        let error = rig.export(&[json!({"output": "movie.mp4", "format": "h264"})], false).expect_err("the export does not succeed");
        assert_eq!((rig.files(), fs::read(&output).expect("the earlier file")), (vec!["movie.mp4".to_string()], EARLIER.to_vec()), "{error}");
        (output, error)
    }

    /// Skip Existing Files keeps each frame that is there as the export begins, one a link leads to among them,
    /// and has the others drawn. It is a sequence's setting: a movie replaces the one that is there.
    #[test]
    fn frames_that_are_there_are_kept_and_the_others_drawn() {
        for allow_missing in [false, true] {
            let mut rig = rig();
            let (first, linked, movie) = (rig.earlier("seq_00000.png"), rig.earlier("linked.png"), rig.earlier("movie.mp4"));
            symlink(&linked, rig.at("seq_00003.png")).expect("a frame that is a link");
            let items = [("seq.png", "png"), ("movie.mp4", "h264")].map(|(output, format)| json!({"output": output, "format": format, "skipExisting": true}));
            rig.export(&items, allow_missing).expect("the export renders");
            let frames = (0..5).map(|frame| format!("seq_{frame:05}.png"));
            assert_eq!(rig.files(), ["linked.png", "movie.mp4"].map(str::to_string).into_iter().chain(frames).collect::<Vec<_>>());
            for kept in [&first, &linked, &rig.at("seq_00003.png")] {
                assert_eq!(fs::read(kept).expect("the frame"), EARLIER, "{}", kept.display());
            }
            for drawn in [1, 2, 4] {
                assert!(image::open(rig.at(&format!("seq_{drawn:05}.png"))).is_ok(), "frame {drawn} was not drawn");
            }
            assert!(rig.at("seq_00003.png").is_symlink() && fs::read(movie).expect("the movie") != EARLIER);
        }
    }

    /// A frame that is kept stands in the call's folder as the exporter begins, which would draw it again otherwise, for
    /// nothing.
    #[test]
    fn a_kept_frame_stands_where_the_exporter_looks_for_it() {
        let mut rig = rig();
        rig.backend.session().expect("a session").exporter = Some(Arc::new(Does(|job| {
            let there: Vec<i64> = (0..5).filter(|frame| Path::new(&sequence_path(job.path, *frame)).exists()).collect();
            Err(format!("{there:?}"))
        })));
        for kept in ["seq_00001.png", "seq_00003.png"] {
            rig.earlier(kept);
        }
        let answer = rig.export(&[json!({"output": "seq.png", "format": "png", "skipExisting": true})], false);
        assert_eq!(answer, Err(CraftError::command_failed("renderQueue.render", "A: [1, 3]", None)));
    }

    /// A frame that is kept is no output to replace, so its folder may take no new file, though every frame lies in it and
    /// nothing is drawn. The render log cannot be written there then, and an earlier one is as it was.
    #[test]
    fn a_sequence_whose_every_frame_is_kept_asks_nothing_of_its_folder() {
        for allow_missing in [false, true] {
            let mut rig = rig();
            fs::create_dir(rig.at("done")).expect("a folder");
            let there = (0..5).map(|frame| format!("done/x_{frame:05}.png")).chain(["done/x_RenderLog.txt".to_string()]).collect::<Vec<_>>();
            let earlier = there.iter().map(|file| rig.earlier(file)).collect::<Vec<_>>();
            let sequence = json!({"output": "done/x.png", "format": "png", "skipExisting": true, "log": "plusSettings"});
            let Some(answer) = rig.export_with_closed("done", &[sequence], allow_missing) else { return };
            assert_eq!(answer.expect("the export renders")["rendered"][0]["output"], json!(earlier[0]));
            assert!(rig.files() == there && earlier.iter().all(|file| fs::read(file).expect("the file") == EARLIER));
        }
    }

    /// A frame the sequence was to keep and has lost while the others were drawn fails the item, which moves none of
    /// those: the sequence would be answered as whole.
    #[test]
    fn a_kept_frame_that_goes_while_the_others_are_drawn_fails_the_item() {
        let mut rig = rig();
        rig.backend.session().expect("a session").exporter = Some(Arc::new(Does(|job| {
            let drawn = (0..5).map(|frame| sequence_path(job.path, frame)).filter(|frame| !Path::new(frame).exists());
            drawn.into_iter().try_for_each(|frame| fs::write(frame, b"a frame")).map_err(|error| error.to_string())?;
            fs::remove_file(outputs_folder(job)?.join("seq_00001.png")).map_err(|error| error.to_string())?;
            Ok(ExportResult { path: sequence_path(job.path, 0), ..Default::default() })
        })));
        let kept = ["seq_00001.png", "seq_00003.png"].map(|frame| rig.earlier(frame));
        let answer = rig.export(&[json!({"output": "seq.png", "format": "png", "skipExisting": true})], false);
        let words = format!("A: i/o: cannot keep {}: it has changed since the export began, and is no longer there", kept[0].display());
        assert_eq!((answer, rig.files()), (Err(CraftError::command_failed("renderQueue.render", words, None)), vec!["seq_00003.png".to_string()]));
    }

    /// Nor does one frame that is kept ask anything of its folder where others are drawn, the first no more than any other.
    #[test]
    fn a_frame_is_kept_in_a_folder_that_takes_no_file() {
        for folder in ["take_00", "take_02"] {
            let mut rig = rig();
            fs::create_dir(rig.at(folder)).expect("a folder");
            let frame = rig.earlier(&format!("{folder}/x.png"));
            let sequence = json!({"output": "take_[##]/x.png", "format": "png", "skipExisting": true});
            let Some(answer) = rig.export_with_closed(folder, &[sequence], false) else { return };
            answer.expect("the export renders");
            assert_eq!((rig.files().len(), fs::read(frame).expect("the frame")), (5, EARLIER.to_vec()), "{folder}");
        }
    }

    /// The answer, the queue's `last_output`, the render log and an exporter's own error name the outputs, never
    /// the folder they were rendered in.
    #[test]
    fn nothing_an_export_says_names_its_own_folder() {
        let mut rig = rig();
        let logged = |output: &str, format: &str| json!({"output": output, "format": format, "log": "plusPerFrameInfo"});
        let answer = rig.export(&[logged("movie.mp4", "h264"), logged("seq.png", "png")], false).expect("the export renders");
        let queue = rig.backend.exec("renderQueue.list", json!({})).expect("the queue is listed");
        for (item, output, log) in [(0, "movie.mp4", "movie_RenderLog.txt"), (1, "seq_00000.png", "seq_RenderLog.txt")] {
            let output = json!(rig.at(output));
            assert_eq!((&answer["rendered"][item]["output"], &queue["items"][item]["last_output"]), (&output, &output));
            let log = fs::read_to_string(rig.at(log)).expect("the render log");
            assert!(log.contains(&format!("Output: {}", rig.dir.path().display())) && !log.contains(".craftbridge-export-"), "{log}");
        }
        let (output, error) = refused_over_a_file(|job| Err(format!("cannot encode {}", job.path)));
        assert_eq!(error, CraftError::command_failed("renderQueue.render", format!("A: cannot encode {}", output.display()), None));
    }

    /// Finish `job` once it has been asked to stop.
    fn finishes_stopped(job: &ExportJob) -> Result<ExportResult, String> {
        job.stop.ok_or("a job of the queue has its stop")?.store(true, Ordering::Relaxed);
        finishes(job)
    }

    /// A stop asked before the first move moves nothing, though the exporter finished. It is looked at last, once the
    /// outputs and the journal have had their time, so what is wrong with an output is told before it.
    #[test]
    fn a_stop_asked_before_the_first_move_moves_nothing() {
        let (_, error) = refused_over_a_file(finishes_stopped);
        // The queue's own watch was never stopped, so it answers the item's status.
        assert!(error.to_string().contains("User Stopped"), "{error}");

        let mut rig = rig();
        rig.backend.session().expect("a session").exporter = Some(Arc::new(Does(|job| another_writes(job, "movie.mp4").and_then(|()| finishes_stopped(job)))));
        let error = rig.export(&[json!({"output": "movie.mp4", "format": "h264"})], false).expect_err("the item fails");
        assert!(error.to_string().contains("it has changed since the export began"), "{error}");
    }

    /// A call's folder goes as the call ends, so a queue never holds the files of two at once.
    #[test]
    fn a_calls_folder_goes_as_the_call_ends() {
        let mut rig = rig();
        rig.backend.session().expect("a session").exporter = Some(Arc::new(Does(|job| {
            let calls = Path::new(job.path).ancestors().nth(2).ok_or("a job renders in its call's folder")?;
            let held = fs::read_dir(calls).map_err(|error| error.to_string())?.count();
            fs::write(job.path, format!("{held}")).map_err(|error| error.to_string())?;
            Ok(ExportResult { path: job.path.to_string(), ..Default::default() })
        })));
        rig.export(&["first.mp4", "second.mp4"].map(|output| json!({"output": output, "format": "h264"})), false).expect("the export renders");
        assert_eq!(["first.mp4", "second.mp4"].map(|movie| fs::read_to_string(rig.at(movie)).expect("the movie")), ["1", "1"]);
    }

    /// Finish `job` with a movie and a render log.
    fn finishes(job: &ExportJob) -> Result<ExportResult, String> {
        let log = log_path(job.path);
        fs::write(job.path, b"the movie").and_then(|()| fs::write(&log, b"its log")).map_err(|error| error.to_string())?;
        Ok(ExportResult { path: job.path.to_string(), log: Some(log), ..Default::default() })
    }

    /// The folder the outputs of `job` go to.
    fn outputs_folder<'a>(job: &ExportJob<'a>) -> Result<&'a Path, String> {
        Ok(Path::new(job.path).ancestors().nth(3).ok_or("a job renders in its call's folder")?)
    }

    /// Put another writer's file at `name` in the folder the outputs of `job` go to.
    fn another_writes(job: &ExportJob, name: &str) -> Result<(), String> {
        fs::write(outputs_folder(job)?.join(name), b"another writer's").map_err(|error| error.to_string())
    }

    /// The render log of a job that fails goes no further than the export's own folder, so an earlier one stays: of a
    /// job the exporter fails, and of one it finishes whose movie cannot go to its output any more.
    #[test]
    fn a_failed_jobs_log_leaves_an_earlier_one_as_it_was() {
        let fails: [(Does, &[&str]); 2] = [
            (Does(|job| finishes(job).and(Err("no encoder".to_string()))), &["movie_RenderLog.txt"]),
            (Does(|job| another_writes(job, "movie.mp4").and_then(|()| finishes(job))), &["movie.mp4", "movie_RenderLog.txt"]),
        ];
        for (exporter, left) in fails {
            let mut rig = rig();
            rig.backend.session().expect("a session").exporter = Some(Arc::new(exporter));
            let log = rig.earlier("movie_RenderLog.txt");
            rig.export(&[json!({"output": "movie.mp4", "format": "h264"})], false).expect_err("the item fails");
            assert_eq!((rig.files(), fs::read(log).expect("the earlier log")), (left.iter().map(ToString::to_string).collect(), EARLIER.to_vec()));
        }
    }

    /// A render log that cannot take its place fails no render, whether something in its way refuses it from the start or
    /// another writer changes the log that is there while the export renders.
    #[test]
    fn a_log_that_cannot_be_written_fails_no_render() {
        let logged = [json!({"output": "movie.mp4", "format": "h264", "log": "plusSettings"})];
        let (mut blocked, mut changed) = (rig(), rig());
        fs::create_dir(blocked.at("movie_RenderLog.txt")).expect("a folder at the render log");
        blocked.export(&logged, false).expect("the export renders");
        assert_eq!(blocked.files(), ["movie.mp4"]);

        let exporter = Does(|job| another_writes(job, "movie_RenderLog.txt").and_then(|()| finishes(job)));
        changed.backend.session().expect("a session").exporter = Some(Arc::new(exporter));
        let log = changed.earlier("movie_RenderLog.txt");
        changed.export(&logged, false).expect("the export renders");
        assert_eq!(
            (changed.files(), fs::read(log).expect("the log")),
            (vec!["movie.mp4".to_string(), "movie_RenderLog.txt".to_string()], b"another writer's".to_vec())
        );
    }

    /// An item whose composition is gone fails in EffectCraft's own words: the queue refuses it and never calls the
    /// exporter for it, so no call lacks an output to have a folder beside. The item after it renders.
    #[test]
    fn an_item_whose_composition_is_gone_fails_in_effectcrafts_words() {
        let mut rig = rig();
        let log = rig.earlier("seq_RenderLog.txt");
        let sequence = json!({"output": rig.at("seq.png"), "format": "png", "log": "plusSettings"});
        rig.backend.exec("renderQueue.add", sequence).expect("the item is queued");
        Arc::make_mut(&mut rig.backend.session().expect("a session").project).render_queue[0].comp = ItemId(9999);
        let error = rig.export(&[json!({"output": "movie.mp4", "format": "h264"})], false).expect_err("the first item fails");
        assert_eq!(error, CraftError::command_failed("renderQueue.render", "?: composition missing", None));
        assert_eq!((rig.files(), fs::read(log).expect("the earlier log")), (vec!["movie.mp4".to_string(), "seq_RenderLog.txt".to_string()], EARLIER.to_vec()));
    }

    /// A strict export refuses a link at its output before it renders, and one with `allowMissing` replaces the file
    /// the link leads to, in another folder too, and refuses one that leads to nothing, making no file where it
    /// leads. A link at the render log keeps the log from being written, and fails no render.
    #[test]
    fn a_link_at_an_output_is_refused_or_written_through_as_the_exporter_does() {
        for (allow_missing, dangling) in [(false, false), (true, false), (false, true), (true, true)] {
            let mut rig = rig();
            fs::create_dir(rig.at("else")).expect("another folder");
            let (movie, log) = (rig.at("else/movie.mp4"), rig.earlier("else/log.txt"));
            if !dangling {
                rig.earlier("else/movie.mp4");
            }
            symlink(&movie, rig.at("linked.mp4")).expect("a link at the output");
            symlink(&log, rig.at("linked_RenderLog.txt")).expect("a link at the render log");
            let answer = rig.export(&[json!({"output": "linked.mp4", "format": "h264", "log": "plusSettings"})], allow_missing);
            let link = rig.at("linked.mp4");
            let words = format!("A: i/o: {0}: cannot replace a non-regular file: {0}", link.display());
            let renders = allow_missing && !dangling;
            assert_eq!(answer.err(), (!renders).then(|| CraftError::command_failed("renderQueue.render", words, None)));
            assert_eq!(fs::read(&movie).ok().map(|movie| movie != EARLIER), (!dangling).then_some(renders));
            assert!(link.is_symlink() && rig.at("linked_RenderLog.txt").is_symlink());
            assert_eq!(fs::read(log).expect("what the log's link leads to"), EARLIER);
            let there = ["else/log.txt", "else/movie.mp4", "linked.mp4", "linked_RenderLog.txt"];
            assert_eq!(rig.files(), there.into_iter().filter(|file| !dangling || *file != "else/movie.mp4").collect::<Vec<_>>());
        }
    }

    /// A link turned while its item renders fails it, and the file it led to and the one it leads to by now are as they
    /// were: the new one would be at neither the output nor where its caller looks for it.
    #[test]
    fn a_link_turned_while_its_item_renders_fails_the_item() {
        let mut rig = rig();
        rig.backend.session().expect("a session").exporter = Some(Arc::new(Does(|job| {
            let (folder, link) = (outputs_folder(job)?, outputs_folder(job)?.join("linked.mp4"));
            fs::remove_file(&link).and_then(|()| symlink(folder.join("second.mp4"), &link)).map_err(|error| error.to_string())?;
            finishes(job)
        })));
        let files = ["first.mp4", "second.mp4"].map(|file| rig.earlier(file));
        symlink(&files[0], rig.at("linked.mp4")).expect("a link at the output");
        let error = rig.export(&[json!({"output": "linked.mp4", "format": "h264"})], true).expect_err("the item fails");
        let [first, second] = files.each_ref().map(|file| file.canonicalize().expect("the file"));
        let words =
            format!("A: i/o: cannot replace {}: it leads to {} by now, and no longer to {}", rig.at("linked.mp4").display(), second.display(), first.display());
        assert_eq!(error, CraftError::command_failed("renderQueue.render", words, None));
        assert!(rig.files() == ["first.mp4", "linked.mp4", "second.mp4"] && files.iter().all(|file| fs::read(file).expect("the file") == EARLIER));
    }

    /// A file at an output that has another name is replaced there, and the other name keeps it as it was. EffectCraft's
    /// exporter refuses such a file because it writes into it, which would change it under both names.
    #[test]
    fn an_output_with_another_name_is_replaced_and_the_other_name_keeps_the_earlier_file() {
        for allow_missing in [false, true] {
            let mut rig = rig();
            let movie = rig.earlier("movie.mp4");
            match fs::hard_link(&movie, rig.at("kept.mp4")) {
                // Android's policy gives no app a hard link, so none can stand at an output there.
                Err(refused) if cfg!(target_os = "android") && refused.kind() == io::ErrorKind::PermissionDenied => return,
                made => made.expect("the file's other name"),
            }
            rig.export(&[json!({"output": "movie.mp4", "format": "h264"})], allow_missing).expect("the export renders");
            assert_ne!(fs::read(movie).expect("the movie"), EARLIER);
            assert_eq!((fs::read(rig.at("kept.mp4")).expect("the other name"), rig.files().len()), (EARLIER.to_vec(), 2));
        }
    }

    /// Two items of one stem share a render log, which the second writes over the first's: what stood there is
    /// asked as each call begins.
    #[test]
    fn two_items_of_a_queue_may_share_a_render_log() {
        let mut rig = rig();
        let items = [("same.mp4", "h264"), ("same.mov", "prores")].map(|(output, format)| json!({"output": output, "format": format, "log": "plusSettings"}));
        rig.export(&items, false).expect("the export renders");
        assert_eq!(rig.files(), ["same.mov", "same.mp4", "same_RenderLog.txt"]);
        let log = fs::read_to_string(rig.at("same_RenderLog.txt")).expect("the render log");
        assert!(log.contains("same.mov"), "{log}");
    }

    /// The frame's number goes to a `#` of a folder's name, in a folder for each frame.
    #[test]
    fn a_frame_number_in_a_folders_name_is_the_real_folders() {
        let mut rig = rig();
        rig.export(&[json!({"output": "take_[##]/x.png", "format": "png", "log": "plusSettings"})], false).expect("the export renders");
        let frames = (0..5).map(|frame| format!("take_{frame:02}/x.png"));
        assert_eq!(rig.files(), frames.chain(["take_[##]/x_RenderLog.txt".to_string()]).collect::<Vec<_>>());
    }

    /// The segments of an item go to their outputs one after another, so one in a folder that takes no file fails the item as
    /// its turn comes, and the earlier ones are at their outputs, whole.
    #[test]
    fn a_later_segment_in_a_folder_that_takes_no_file_leaves_the_earlier_ones() {
        let mut rig = rig();
        for (key, value) in [("export.segmentSequences", json!(true)), ("export.segmentSequenceFiles", json!(2))] {
            rig.backend.exec("prefs.set", json!({"key": key, "value": value})).expect("the preference is set");
        }
        fs::create_dir(rig.at("take_02")).expect("a folder");
        let Some(answer) = rig.export_with_closed("take_02", &[json!({"output": "take_[##]/x.png", "format": "png"})], false) else { return };
        let refused = format!("A: i/o: {}: Permission denied (os error 13)", rig.at("take_02/x_002/x.png").display());
        assert_eq!(answer, Err(CraftError::command_failed("renderQueue.render", refused, None)));
        assert_eq!(rig.files(), ["take_00/x_001/x.png", "take_01/x_001/x.png"]);
    }

    /// What the core refuses as the export asks for its folders is the export's answer, in the core's words, and the
    /// exporter is not called to write at the output instead: here a name no system takes.
    #[test]
    fn a_refusal_of_the_folders_is_the_exports_answer() {
        let mut rig = rig();
        rig.backend.session().expect("a session").exporter = Some(Arc::new(Does(|job| Err(format!("called for {}", job.path)))));
        let refused = own_folders(&[rig.at("mo\0vie.mp4")]).map(drop).expect_err("the core takes the name");
        assert_eq!(rig.export(&[json!({"output": "mo\0vie.mp4", "format": "h264"})], false), Err(refused));
        assert_eq!(rig.files(), Vec::<String>::new());
    }

    /// An output in a folder the app may not write in fails its own item before that renders, in the system's word, since
    /// no file can be moved there whole: a file there the app may write is as it was. So does a frame whose numbered
    /// folder is one, and a link that leads into one. The other items of the queue render in folders of their own.
    #[test]
    fn an_output_in_a_folder_that_takes_no_file_fails_its_own_item_alone() {
        let mut rig = rig();
        fs::create_dir(rig.at("take_02")).expect("a folder");
        let (movie, open) = (rig.earlier("take_02/movie.mp4"), rig.earlier("open.mp4"));
        symlink(&movie, rig.at("linked.mp4")).expect("a link into the folder");
        let items = ["take_02/movie.mp4", "take_02/new.mp4", "linked.mp4", "open.mp4"].map(|output| json!({"output": output, "format": "h264"}));
        let frames = json!({"output": "take_[##]/x.png", "format": "png"});
        let Some(answer) = rig.export_with_closed("take_02", &[&items[..], &[frames]].concat(), true) else { return };
        let refused = ["take_02/movie.mp4", "take_02/new.mp4", "linked.mp4", "take_02/x.png"];
        let refused = refused.map(|output| format!("A: i/o: {}: Permission denied (os error 13)", rig.at(output).display()));
        assert_eq!(answer, Err(CraftError::command_failed("renderQueue.render", refused.join("; "), None)));
        assert_eq!(rig.files(), ["linked.mp4", "open.mp4", "take_02/movie.mp4"]);
        assert!(fs::read(movie).expect("the movie") == EARLIER && fs::read(open).expect("the open one") != EARLIER);
    }
}
