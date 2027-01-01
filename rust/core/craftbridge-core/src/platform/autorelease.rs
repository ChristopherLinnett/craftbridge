//! The pool Apple's frameworks put an object in that is to be let go of a moment later.
//!
//! A framework's own threads and an app's main thread empty theirs at every turn. A thread of ours has none but the
//! one the runtime makes for it, which it empties as the thread ends: what a framework puts there from the engine's
//! thread would be held for as long as the engine runs. A preview's layer is such an object, put there as the last
//! hold of a drawable goes, and with the layer go the drawables it keeps.

/// Run `work` with a pool of its own, so what Apple's frameworks put there meanwhile is let go of as this returns.
/// No other platform has such pools, and there it is `work` alone.
#[cfg(target_vendor = "apple")]
pub(crate) fn pooled<T>(work: impl FnOnce() -> T) -> T {
    objc2::rc::autoreleasepool(|_| work())
}

#[cfg(not(target_vendor = "apple"))]
pub(crate) fn pooled<T>(work: impl FnOnce() -> T) -> T {
    work()
}
