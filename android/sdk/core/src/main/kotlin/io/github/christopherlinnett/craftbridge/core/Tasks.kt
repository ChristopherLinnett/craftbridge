// The background tasks that land, handed to a lambda.

package io.github.christopherlinnett.craftbridge.core

import io.github.christopherlinnett.craftbridge.ffi.core.TaskEvent
import io.github.christopherlinnett.craftbridge.ffi.core.TaskListener as BoundaryTaskListener

/**
 * What each event of the app's background work is handed to: [TaskEvent.Landed] for a task that lands, with
 * the JSON text of its record as the engine wrote it, and [TaskEvent.Missed] for tasks it may have missed. It is
 * called on the engine's thread between two calls, so it returns quickly and hands anything slow to a thread of
 * the app's own.
 */
public typealias TaskHandler = (event: TaskEvent) -> Unit

/** The boundary's listener, which hands each event of the app's background work to a lambda. */
internal class TaskListenerOf(
    private val handler: TaskHandler,
) : BoundaryTaskListener {
    override fun told(event: TaskEvent) {
        handler(event)
    }
}
