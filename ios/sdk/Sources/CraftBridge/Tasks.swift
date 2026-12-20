// The background tasks that land, handed to a closure.

import CraftBridgeFFI

/// One event of the app's background work: a task that lands, with the JSON text of its record as the engine
/// wrote it, or tasks it may have missed.
public typealias TaskEvent = CraftBridgeFFI.TaskEvent

/// What each event of the app's background work is handed to. It is called on the engine's thread between two
/// calls, so it returns quickly and hands anything slow to the main actor.
public typealias TaskHandler = @Sendable (_ event: TaskEvent) -> Void

/// The boundary's listener, which hands each event of the app's background work to a handler.
package final class ClosureTaskListener: TaskListener {
    private let handler: TaskHandler

    /// A listener that hands each event to `handler`.
    package init(_ handler: @escaping TaskHandler) {
        self.handler = handler
    }

    /// Hands one event to the handler.
    package func told(event: TaskEvent) {
        handler(event)
    }
}
