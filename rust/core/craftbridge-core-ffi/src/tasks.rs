//! The callback a foreign caller gives an engine to hear of each background task that lands.

/// Told of each background task that lands, on the engine's thread, between two calls. The engine ignores a
/// listener that fails, so a listener that throws misses that record alone.
#[uniffi::export(with_foreign)]
pub trait TaskListener: Send + Sync {
    /// One task that landed, as the JSON text of the app's own record of it.
    fn landed(&self, record: String);
}
