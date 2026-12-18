// The background tasks that land, handed to a lambda.

package io.github.christopherlinnett.craftbridge.core

import io.github.christopherlinnett.craftbridge.ffi.core.TaskListener as BoundaryTaskListener

/**
 * What each background task that lands is handed to: the JSON text of the task's record, as the engine
 * wrote it. It is called on the engine's thread between two calls, so it returns quickly and hands anything
 * slow to a thread of the app's own.
 */
public typealias TaskHandler = (record: String) -> Unit

/** The boundary's listener, which hands each task that lands to a lambda. */
internal class TaskListenerOf(
    private val handler: TaskHandler,
) : BoundaryTaskListener {
    override fun landed(record: String) {
        handler(record)
    }
}
