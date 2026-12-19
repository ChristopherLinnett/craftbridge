// The background tasks that land, handed to a closure.

import CraftBridgeFFI

/// What each background task that lands is handed to: the JSON text of the task's record, as the engine wrote
/// it. It is called on the engine's thread between two calls, so it returns quickly and hands anything slow to
/// the main actor.
public typealias TaskHandler = @Sendable (_ record: String) -> Void

/// The boundary's listener, which hands each task that lands to a handler.
package final class ClosureTaskListener: TaskListener {
    private let handler: TaskHandler

    /// A listener that hands each task to `handler`.
    package init(_ handler: @escaping TaskHandler) {
        self.handler = handler
    }

    /// Hands one task's record to the handler.
    package func landed(record: String) {
        handler(record)
    }
}
