//! A hardware encoder on a thread of its own, so nothing waits without end for a call that never returns.
//!
//! The hardware belongs to the system, which takes it away when the app goes to the background, and a call on an
//! encoder that was taken away can wait for ever: VideoToolbox's `VTCompressionSessionInvalidate`, which lets go of
//! a session, has been seen to on an iPhone. The thread that hands a picture over holds the movie, which every
//! other picture and a cancel of the export wait for, so it makes no such call itself. The encoder is started, fed
//! and let go of on one thread, and the caller waits for that thread's answers for so long and no longer.
//!
//! An encoder that fails, or gives no answer in time, is lost: nobody waits for its thread again. The thread ends
//! once the call it is in returns; if that is never, it and the encoder are left as they are, since nothing can end
//! a call from outside it.

use std::sync::Arc;
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
use std::thread;
use std::time::Duration;

use crate::encode::{EncodeError, Yuv420};
use crate::movie::{Backend, Packet};

/// How long an encoder is given for one answer. Android's gives up by itself, and says why, after two waits of
/// five seconds at most, which this leaves it the time to.
pub(crate) const PATIENCE: Duration = Duration::from_secs(20);

/// How long the end of a movie waits for its encoder to be let go of, so that the next movie finds the hardware
/// free. The movie is whole by then, so this is no more than an encoder in order needs.
const LETTING_GO: Duration = Duration::from_secs(2);

/// The part of a wait that is asked for at once. The clock runs on while the system has the app suspended and
/// neither the caller nor the encoder runs, and only the part the app was suspended in is lost to that.
const PART: Duration = Duration::from_millis(100);

enum Call {
    Encode(u64, Arc<Yuv420>),
    Finish,
}

struct Answer {
    packets: Result<Vec<Packet>, EncodeError>,
    /// The encoder's [`Backend::record`] after the call.
    record: Option<Vec<u8>>,
}

/// Whether `error` is the encoder's own failure: a request that was wrong would fail the same way in another one.
pub(crate) fn is_lost(error: &EncodeError) -> bool {
    matches!(error, EncodeError::Failed(_) | EncodeError::Unavailable(_))
}

/// An encoder on a thread of its own: a [`Backend`] but for its pictures, which are shared with that thread.
pub(crate) struct OwnThread {
    /// `None` once the encoder is lost.
    calls: Option<Sender<Call>>,
    /// One for the start and one for each call, and closed once the encoder is let go of.
    answers: Receiver<Answer>,
    record: Option<Vec<u8>>,
    patience: Duration,
}

impl OwnThread {
    /// The encoder `start` makes, or why there is none, where each of its answers is waited for as long as
    /// `patience` ([`PATIENCE`] in an export).
    pub(crate) fn start<H: Backend + 'static>(
        patience: Duration,
        start: impl FnOnce() -> Result<H, EncodeError> + Send + 'static,
    ) -> Result<Self, EncodeError> {
        let (calls, asked) = mpsc::channel();
        let (answering, answers) = mpsc::channel();
        thread::Builder::new()
            .name("craftbridge-hardware".into())
            .spawn(move || serve(start, &asked, answering))
            .map_err(|error| EncodeError::Unavailable(format!("the hardware encoder's thread could not start: {error}")))?;
        let mut encoder = Self { calls: Some(calls), answers, record: None, patience };
        encoder.answered()?;
        Ok(encoder)
    }

    pub(crate) fn encode(&mut self, index: u64, picture: Arc<Yuv420>) -> Result<Vec<Packet>, EncodeError> {
        self.call(Call::Encode(index, picture))
    }

    pub(crate) fn finish(&mut self) -> Result<Vec<Packet>, EncodeError> {
        self.call(Call::Finish)
    }

    /// The encoder's record as of its last answer, which a lost one leaves behind.
    pub(crate) fn record(&self) -> Option<Vec<u8>> {
        self.record.clone()
    }

    fn call(&mut self, call: Call) -> Result<Vec<Packet>, EncodeError> {
        let calls = self.calls.as_ref().ok_or_else(|| EncodeError::Failed("the encoder was lost at an earlier call".into()))?;
        // A thread that is gone takes no call, and gives no answer to one either, which is where that is told.
        let _ = calls.send(call);
        self.answered()
    }

    /// The answer to the start or to the call just made.
    fn answered(&mut self) -> Result<Vec<Packet>, EncodeError> {
        let packets = match self.wait(self.patience) {
            Ok(answer) => {
                self.record = answer.record.or(self.record.take());
                answer.packets
            }
            Err(RecvTimeoutError::Timeout) => Err(EncodeError::Failed(format!("the encoder gave no answer in {:?}", self.patience))),
            Err(RecvTimeoutError::Disconnected) => Err(EncodeError::Failed("the encoder's thread stopped unexpectedly".into())),
        };
        if packets.as_ref().is_err_and(is_lost) {
            self.calls = None;
        }
        packets
    }

    /// What comes of `answers` within `limit`.
    fn wait(&self, limit: Duration) -> Result<Answer, RecvTimeoutError> {
        let mut left = limit;
        loop {
            match self.answers.recv_timeout(left.min(PART)) {
                Err(RecvTimeoutError::Timeout) if left > PART => left = left.saturating_sub(PART),
                came => return came,
            }
        }
    }
}

impl Drop for OwnThread {
    fn drop(&mut self) {
        // The thread lets go of the encoder when there are no more calls, and `answers` closes after it.
        if self.calls.take().is_some() {
            let _ = self.wait(LETTING_GO);
        }
    }
}

/// What the encoder's thread does: starts it, answers each call, and lets go of it once nobody calls any more.
fn serve<H: Backend>(start: impl FnOnce() -> Result<H, EncodeError>, calls: &Receiver<Call>, answers: Sender<Answer>) {
    let mut encoder = match start() {
        Ok(encoder) => encoder,
        Err(error) => {
            let _ = answers.send(Answer { packets: Err(error), record: None });
            return;
        }
    };
    let mut packets = Ok(Vec::new());
    while answers.send(Answer { packets, record: encoder.record() }).is_ok() {
        packets = match calls.recv() {
            Ok(Call::Encode(index, picture)) => encoder.encode(index, &picture),
            Ok(Call::Finish) => encoder.finish(),
            Err(_) => break,
        };
    }
    drop(encoder);
    drop(answers);
}

#[cfg(test)]
pub(crate) mod tests {
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::time::Instant;

    use super::*;

    /// A wait short enough for a test to see the end of.
    pub(crate) const SHORT: Duration = Duration::from_millis(300);

    /// What `work` gives, over a channel that stays open for as long as `work` runs: a call that waits for something
    /// to come of it is one that never returns. `work` must be done in half a minute, many times what it takes on a
    /// busy machine; a wait for such a call then fails its test, which lets the call go.
    pub(crate) fn beside_a_call_that_never_returns<R: Send + 'static>(work: impl FnOnce(Receiver<()>) -> R + Send + 'static) -> R {
        let (open, never) = mpsc::channel();
        let (answer, answered) = mpsc::channel();
        thread::spawn(move || answer.send(work(never)));
        let answer = answered.recv_timeout(Duration::from_secs(30));
        drop(open);
        answer.expect("a call that never returns was waited for")
    }

    #[derive(Clone, Copy, Debug, PartialEq)]
    enum Stage {
        Start,
        Encode,
        Finish,
        LettingGo,
    }

    /// An encoder that answers each picture with its packet, and never returns from `stuck`.
    struct Stand {
        stuck: Option<(Stage, Receiver<()>)>,
        gone: Arc<AtomicBool>,
    }

    impl Stand {
        fn start(stuck: Option<(Stage, Receiver<()>)>) -> Result<Self, EncodeError> {
            let stand = Self { stuck, gone: Arc::default() };
            stand.reaches(Stage::Start);
            Ok(stand)
        }

        fn reaches(&self, stage: Stage) {
            if let Some((_, never)) = self.stuck.as_ref().filter(|(stuck, _)| *stuck == stage) {
                let _ = never.recv();
            }
        }
    }

    impl Backend for Stand {
        fn encode(&mut self, index: u64, frame: &Yuv420) -> Result<Vec<Packet>, EncodeError> {
            self.reaches(Stage::Encode);
            match frame.y.first() {
                Some(1) => Err(EncodeError::Invalid("not a picture".into())),
                Some(2) => Err(EncodeError::Failed("the session is gone".into())),
                Some(3) => panic!("the encoder panics"),
                _ => Ok(vec![packet(index)]),
            }
        }
        fn finish(&mut self) -> Result<Vec<Packet>, EncodeError> {
            self.reaches(Stage::Finish);
            Ok(vec![packet(99)])
        }
        fn record(&self) -> Option<Vec<u8>> {
            Some(b"record".to_vec())
        }
    }

    impl Drop for Stand {
        fn drop(&mut self) {
            self.reaches(Stage::LettingGo);
            // Long enough that an owner who does not wait for this is back before it.
            thread::sleep(Duration::from_millis(100));
            self.gone.store(true, Ordering::SeqCst);
        }
    }

    fn packet(index: u64) -> Packet {
        Packet { data: Vec::new(), key: true, pts: index as i64 }
    }

    /// A picture [`Stand`] answers with a packet (0), a refusal (1), a failure (2) or a panic (3).
    fn picture(kind: u8) -> Arc<Yuv420> {
        Arc::new(Yuv420 { y: vec![kind], u: Vec::new(), v: Vec::new() })
    }

    fn failed(words: &str) -> Result<Vec<Packet>, EncodeError> {
        Err(EncodeError::Failed(words.into()))
    }

    const LOST_BEFORE: &str = "the encoder was lost at an earlier call";
    const NO_ANSWER: &str = "the encoder gave no answer in 300ms";

    #[test]
    fn every_call_is_answered_and_the_encoder_is_gone_when_its_owner_is() {
        let gone = Arc::new(AtomicBool::new(false));
        let told = gone.clone();
        let mut encoder = OwnThread::start(PATIENCE, move || Ok(Stand { stuck: None, gone: told })).unwrap();
        assert_eq!(encoder.encode(0, picture(0)), Ok(vec![packet(0)]));
        // A request that was wrong is the caller's, and the encoder goes on.
        assert_eq!(encoder.encode(1, picture(1)), Err(EncodeError::Invalid("not a picture".into())));
        assert_eq!(encoder.encode(1, picture(0)), Ok(vec![packet(1)]));
        assert_eq!((encoder.finish(), encoder.record()), (Ok(vec![packet(99)]), Some(b"record".to_vec())));
        assert!(!gone.load(Ordering::SeqCst));
        drop(encoder);
        assert!(gone.load(Ordering::SeqCst), "the next movie may start before the hardware is free");
    }

    #[test]
    fn a_start_that_never_returns_is_a_failure_within_the_patience() {
        let started = beside_a_call_that_never_returns(|never| OwnThread::start(SHORT, || Stand::start(Some((Stage::Start, never)))).map(|_| Vec::new()));
        assert_eq!(started, failed(NO_ANSWER));
    }

    #[test]
    fn an_encoder_that_never_answers_a_call_is_lost_and_not_asked_again() {
        for stage in [Stage::Encode, Stage::Finish] {
            let (answers, record) = beside_a_call_that_never_returns(move |never| {
                let mut encoder = OwnThread::start(SHORT, move || Stand::start(Some((stage, never)))).unwrap();
                let first = if stage == Stage::Encode { encoder.encode(0, picture(0)) } else { encoder.finish() };
                ([first, encoder.encode(1, picture(0)), encoder.finish()], encoder.record())
            });
            assert_eq!(answers, [failed(NO_ANSWER), failed(LOST_BEFORE), failed(LOST_BEFORE)], "{stage:?}");
            assert_eq!(record.as_deref(), Some(&b"record"[..]), "{stage:?}: the record of a lost encoder's stream is what a movie goes on from");
        }
    }

    #[test]
    fn nobody_waits_for_a_lost_encoder_to_be_let_go_of() {
        let (lost, waited) = beside_a_call_that_never_returns(|never| {
            let mut encoder = OwnThread::start(PATIENCE, || Stand::start(Some((Stage::LettingGo, never)))).unwrap();
            let lost = encoder.encode(0, picture(2));
            let since = Instant::now();
            drop(encoder);
            (lost, since.elapsed())
        });
        assert_eq!(lost, failed("the session is gone"));
        assert!(waited < LETTING_GO, "the movie stood still for {waited:?}");
    }

    #[test]
    fn a_finished_movie_waits_a_little_and_no_more_for_an_encoder_that_cannot_be_let_go_of() {
        let (finished, waited) = beside_a_call_that_never_returns(|never| {
            let mut encoder = OwnThread::start(PATIENCE, || Stand::start(Some((Stage::LettingGo, never)))).unwrap();
            let finished = encoder.finish();
            let since = Instant::now();
            drop(encoder);
            (finished, since.elapsed())
        });
        assert_eq!(finished, Ok(vec![packet(99)]));
        assert!(waited < PATIENCE / 2, "the finished movie stood still for {waited:?}");
    }

    #[test]
    fn an_encoder_that_panics_is_lost() {
        let mut encoder = OwnThread::start(PATIENCE, || Stand::start(None)).unwrap();
        assert_eq!(encoder.encode(0, picture(3)), failed("the encoder's thread stopped unexpectedly"));
        assert_eq!(encoder.finish(), failed(LOST_BEFORE));
    }
}
