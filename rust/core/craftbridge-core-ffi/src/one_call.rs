//! What an object a caller makes for one call holds over its life, written once for every such object, a
//! [`crate::NativeReply`] and a [`crate::SlotClaim`]: made and handed to no call, handed to one, or holding
//! what that call put there. A second call is refused, since its answer would land on, or replace, what the
//! caller may be reading, or a slot the caller holds.

use crate::error::CraftError;
use std::sync::{Mutex, MutexGuard, PoisonError};

/// What one call's object holds: nothing before a call has it, nothing while the call runs, then the call's
/// answer.
enum Held<T> {
    Fresh,
    Asked,
    Answer(T),
}

/// The contents of an object a caller hands to one call.
pub(crate) struct ForOneCall<T> {
    held: Mutex<Held<T>>,
}

impl<T> ForOneCall<T> {
    /// Contents a call has not had yet.
    pub(crate) const fn new() -> Self {
        Self { held: Mutex::new(Held::Fresh) }
    }

    /// Take the object for the call about to be made, or refuse it in `twice`'s words when a call has had it
    /// already.
    pub(crate) fn take_for_a_call(&self, twice: &str) -> Result<(), CraftError> {
        let mut held = self.held();
        match *held {
            Held::Fresh => {
                *held = Held::Asked;
                Ok(())
            }
            Held::Asked | Held::Answer(_) => Err(CraftError::invalid_params(twice)),
        }
    }

    /// Hold what the call answered.
    pub(crate) fn hold(&self, answer: T) {
        *self.held() = Held::Answer(answer);
    }

    /// `at` of the answer held, or `None` while there is none.
    pub(crate) fn read<R>(&self, at: impl FnOnce(&T) -> R) -> Option<R> {
        match &*self.held() {
            Held::Answer(answer) => Some(at(answer)),
            Held::Fresh | Held::Asked => None,
        }
    }

    /// The lock over what the object holds. Nothing that holds it can panic — each holder moves a value in or
    /// reads a number from it — so a lock poisoned elsewhere still guards a whole value, and is taken.
    fn held(&self) -> MutexGuard<'_, Held<T>> {
        self.held.lock().unwrap_or_else(PoisonError::into_inner)
    }
}
