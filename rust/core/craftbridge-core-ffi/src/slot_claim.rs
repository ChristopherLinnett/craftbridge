//! A preview slot beside the engine's default slot, held for the caller that made the claim.
//!
//! The `_slot` attaches fill a [`SlotClaim`] their caller made before the call, as
//! [`crate::Engine::request_to_native`] answers into a [`crate::NativeReply`], so the slot has one owner from
//! the moment it exists: an object the caller already holds, freed as every exported object is, when the
//! caller's last handle to it goes, and whose drop hands the engine the slot's detach. Nothing of the slot is the
//! call's own answer, so no way of ending the call's future — answered and read, answered and freed unread,
//! freed before the engine answered — leaves the slot without that owner. A UniFFI future freed unread drops
//! what it answered already lowered for the foreign side, and an object lowered so is never dropped at all
//! (UniFFI 0.32.2: `WrappedFuture::new` lowers the answer as the future becomes ready, `WrappedFuture::free`
//! drops the lowered value, and an object lowers to a bare `Handle` over `Arc::into_raw`, which nothing frees),
//! which is why the slot is never the answer.

use crate::engine::PreviewHandle;
use crate::error::CraftError;
use crate::one_call::ForOneCall;
use craftbridge_core::Receipt;
use std::future::Future;
use std::sync::Arc;

/// The refusal of a claim handed to a second attach: the slot its first attach filled is what it holds.
const HANDED_TWICE: &str = "this slot claim was already handed to an attach: make a new one for each attach";

/// The refusal of the handle of a claim no attach filled.
const NO_SLOT: &str = "this slot claim holds no slot: no attach filled it";

/// One preview slot of an engine, held for the caller that made this claim and handed it to a `_slot` attach:
/// the slot lives while the claim does, and the claim's drop, once the caller's last handle to it goes, hands the
/// engine the slot's detach, as the core's `Receipt` says, from whatever thread drops it. A claim no attach
/// filled holds nothing, and its drop sends nothing.
#[derive(uniffi::Object)]
pub struct SlotClaim {
    held: ForOneCall<Receipt>,
}

#[uniffi::export]
impl SlotClaim {
    /// A claim that holds no slot yet, to hand to one attach.
    #[uniffi::constructor]
    #[must_use]
    pub fn new() -> Arc<Self> {
        Arc::new(Self { held: ForOneCall::new() })
    }

    /// The handle of the slot this claim holds, which [`crate::Engine::present_into`],
    /// [`crate::Engine::detach_preview_slot`] and [`crate::Engine::holds_preview_slot`] name. A claim no attach
    /// filled, its attach refused or not yet answered, is refused with `InvalidParams`.
    pub fn preview_handle(&self) -> Result<PreviewHandle, CraftError> {
        self.held.read(Receipt::handle).ok_or_else(|| CraftError::invalid_params(NO_SLOT))
    }
}

impl SlotClaim {
    /// Run `attach` and hold the slot it answers, or refuse it, running nothing, when an attach had this claim
    /// already. A refused attach leaves the claim holding nothing.
    pub(crate) async fn fill(&self, attach: impl Future<Output = Result<Receipt, CraftError>>) -> Result<(), CraftError> {
        self.held.take_for_a_call(HANDED_TWICE)?;
        self.held.hold(attach.await?);
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A claim holds no slot until an attach fills it, a refused attach leaves it holding none, and a claim
    /// serves one attach: a second is refused before it runs.
    #[test]
    fn a_claim_holds_no_slot_until_an_attach_fills_it_and_serves_one_attach() {
        let claim = SlotClaim::new();
        let none = Err(CraftError::invalid_params(NO_SLOT));
        assert_eq!(claim.preview_handle(), none, "a fresh claim");
        let refused = CraftError::unsupported("this platform has no such object to preview on");
        assert_eq!(pollster::block_on(claim.fill(async { Err(refused.clone()) })), Err(refused));
        assert_eq!(claim.preview_handle(), none, "a claim whose attach was refused");
        let ran = CraftError::internal("a second attach of one claim ran");
        assert_eq!(pollster::block_on(claim.fill(async { Err(ran) })), Err(CraftError::invalid_params(HANDED_TWICE)));
    }
}
