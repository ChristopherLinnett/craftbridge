//! A reply's UTF-8 kept in native memory, for the foreign caller to read where it lies.
//!
//! [`crate::Engine::request_to_native`] answers into a [`NativeReply`] its caller made before the call,
//! so the reply's bytes have one owner from the moment they exist: an object the caller already holds,
//! freed as every exported object is, when the caller's last handle to it goes. Nothing of the reply is
//! the call's own answer, so no way of ending the call's future — answered and read, answered and freed
//! unread, freed before the engine answered — can leave the bytes without that owner, and no caller can
//! free memory it was not given: nothing frees the bytes but the object's own drop.

use crate::error::CraftError;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

/// The refusal of a reply handed to a second call: its first call's answer is what a caller reads from it.
const HANDED_TWICE: &str = "this native reply was already handed to a call: make a new one for each call";

/// One reply's UTF-8 in native memory, as [`crate::Engine::request_to_native`] answers into it: `size`
/// bytes beginning at `address`, the same bytes [`crate::Engine::request`] answers as text. It belongs
/// to the caller that made it, and its memory is given back when the caller's last handle to it goes.
#[derive(uniffi::Object)]
pub struct NativeReply {
    held: Mutex<Held>,
}

/// What a reply holds over its life: made and handed to no call, handed to one, or holding its answer.
enum Held {
    Fresh,
    Asked,
    Reply(Box<[u8]>),
}

#[uniffi::export]
impl NativeReply {
    /// A reply that holds nothing yet, to hand to one call.
    #[uniffi::constructor]
    #[must_use]
    pub fn new() -> Arc<Self> {
        Arc::new(Self { held: Mutex::new(Held::Fresh) })
    }

    /// The address of the reply's first byte, or 0 while it holds no reply. The bytes stay there until
    /// the reply is freed, and never move.
    pub fn address(&self) -> u64 {
        self.read(|bytes| bytes.as_ptr() as u64)
    }

    /// How many bytes of UTF-8 the reply is, or 0 while it holds none.
    pub fn size(&self) -> u64 {
        self.read(|bytes| bytes.len() as u64)
    }
}

impl NativeReply {
    /// Take this reply for the call about to be made, or refuse it when a call has had it already: a
    /// second call's answer would land on, or replace, bytes a caller may be reading.
    pub(crate) fn take_for_a_call(&self) -> Result<(), CraftError> {
        let mut held = self.held();
        match *held {
            Held::Fresh => {
                *held = Held::Asked;
                Ok(())
            }
            Held::Asked | Held::Reply(_) => Err(CraftError::invalid_params(HANDED_TWICE)),
        }
    }

    /// Hold `text` as the reply: the engine's own string, moved in and shrunk to its length, so the
    /// reply keeps no spare room the string had grown into.
    pub(crate) fn hold(&self, text: String) {
        *self.held() = Held::Reply(text.into_bytes().into_boxed_slice());
    }

    /// `at` of the reply's bytes, or 0 while there are none.
    fn read(&self, at: impl FnOnce(&[u8]) -> u64) -> u64 {
        match &*self.held() {
            Held::Reply(bytes) => at(bytes),
            Held::Fresh | Held::Asked => 0,
        }
    }

    /// The lock over what the reply holds. Nothing that holds it can panic — each holder moves a value
    /// in or reads a number — so a lock poisoned elsewhere still guards a whole value, and is taken.
    fn held(&self) -> MutexGuard<'_, Held> {
        self.held.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::crossing::Limits;
    use crate::surface_tests::engine;

    #[test]
    fn a_reply_holds_nothing_to_read_until_a_call_answers_into_it() {
        let fresh = NativeReply::new();
        assert_eq!((fresh.address(), fresh.size()), (0, 0), "a fresh reply");
        let refused = NativeReply::new();
        let answer = pollster::block_on(engine().request_to_native("missing".into(), "{}".into(), Arc::clone(&refused)));
        assert_eq!(answer, Err(CraftError::not_found("no method missing")), "the engine's own refusal crosses");
        assert_eq!((refused.address(), refused.size()), (0, 0), "a reply the engine refused");
    }

    #[test]
    fn a_reply_a_call_already_had_is_refused_before_the_next_call_reaches_the_engine() {
        // Whether the first call answered into the reply or was refused, the reply is its: a second call
        // is refused before the engine runs it, which the session's count of `count` calls shows, and
        // the reply keeps what the first call left there.
        let engine = engine();
        for (method, held) in [("echo", r#""first""#.len()), ("missing", 0)] {
            let into = NativeReply::new();
            let first = pollster::block_on(engine.request_to_native(method.into(), r#""first""#.into(), Arc::clone(&into)));
            assert_eq!(first.is_ok(), held > 0, "{method}: {first:?}");
            let second = pollster::block_on(engine.request_to_native("count".into(), "null".into(), Arc::clone(&into)));
            assert_eq!(second, Err(CraftError::invalid_params(HANDED_TWICE)), "{method}");
            assert_eq!(into.size(), held as u64, "{method}: the second call changed what the first left");
        }
        assert_eq!(pollster::block_on(engine.request("count".into(), "null".into())), Ok("0".to_string()), "a refused call ran");
    }

    #[test]
    fn a_reply_beyond_the_answer_limit_is_refused_as_the_plain_door_refuses_it_and_held_nowhere() {
        // `"abc"` answers as its JSON text, five bytes.
        for (limit, carried) in [(4, false), (5, true)] {
            let engine = engine().with_limits(Limits { answer: limit, ..Limits::BOUNDARY });
            let plain = pollster::block_on(engine.request("echo".into(), r#""abc""#.into()));
            assert_eq!(plain.is_ok(), carried, "the plain door at a limit of {limit}: {plain:?}");
            let into = NativeReply::new();
            let native = pollster::block_on(engine.request_to_native("echo".into(), r#""abc""#.into(), Arc::clone(&into)));
            assert_eq!(native, plain.map(|_| ()), "the native door at a limit of {limit}");
            assert_eq!(into.size(), if carried { 5 } else { 0 }, "what the reply holds at a limit of {limit}");
        }
    }
}
