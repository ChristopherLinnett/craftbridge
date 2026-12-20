//! The callback a foreign caller gives an engine to hear of the background tasks that land.

/// What a task listener is told of the app's background work.
#[derive(Clone, Debug, PartialEq, Eq, uniffi::Enum)]
pub enum TaskEvent {
    /// One task that landed: the JSON text of the app's own record of it.
    Landed {
        /// The record, as `jobs.list` lists it under `finished`.
        record: String,
    },
    /// Tasks may have landed that the listener was not told of: as many landed between two ticks as the app's
    /// record of its tasks keeps, or more, so the oldest may have gone before they were read. It comes before
    /// the records that were kept.
    Missed,
}

impl From<craftbridge_core::TaskEvent> for TaskEvent {
    fn from(event: craftbridge_core::TaskEvent) -> Self {
        match event {
            craftbridge_core::TaskEvent::Landed(record) => Self::Landed { record: record.to_string() },
            craftbridge_core::TaskEvent::Missed => Self::Missed,
        }
    }
}

/// Told of the app's background work, on the engine's thread, between two calls. The engine ignores a listener
/// that fails, so a listener that throws misses that event alone.
#[uniffi::export(with_foreign)]
pub trait TaskListener: Send + Sync {
    /// One event of the app's background work.
    fn told(&self, event: TaskEvent);
}
