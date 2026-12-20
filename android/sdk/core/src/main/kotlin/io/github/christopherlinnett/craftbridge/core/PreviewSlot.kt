// A preview slot of an engine beside its default slot, as the app holds it: a handle that lets the slot go when the
// app lets the handle go.

package io.github.christopherlinnett.craftbridge.core

import io.github.christopherlinnett.craftbridge.ffi.core.PreviewTurn
import io.github.christopherlinnett.craftbridge.ffi.core.UniffiCleaner
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.CoroutineStart
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.launch
import kotlinx.coroutines.yield
import java.util.concurrent.atomic.AtomicBoolean
import io.github.christopherlinnett.craftbridge.ffi.core.CraftException as BoundaryException
import io.github.christopherlinnett.craftbridge.ffi.core.Engine as BoundaryEngine
import io.github.christopherlinnett.craftbridge.ffi.core.PreviewHandle as BoundaryPreviewHandle

/**
 * One preview slot of an [Engine] beside its default slot, which [Engine.attachPreviewSlot] answers. The calls that
 * take it — [Engine.present], [Engine.presentShown], [Engine.detachPreview] and [Engine.holdsPreview] — act on its
 * slot alone, and the calls that name no handle on the default slot alone.
 *
 * The slot holds its surface from the attach until the first of: [Engine.detachPreview] with this handle, [close],
 * the handle becoming unreachable, the GPU going ([Engine.suspendGpu], or a device lost) and the engine's end
 * ([Engine.shutDown]). From then on it is empty for good: [Engine.holdsPreview] answers no, [Engine.present] answers
 * the [GpuException] a present into an empty default slot answers, and a detach is no error. No later attach takes
 * its slot: a surface attached again answers a new handle. [Engine.holdsPreview] also answers no, without throwing,
 * once the surface's consumer is gone.
 *
 * A slot holds a swapchain on its surface until it is let go, so an app lets go of every slot whose surface it no
 * longer shows. Once the garbage collector finds a handle the app dropped unreachable, its slot is let go through the
 * detach [close] sends, so no handle the app has let go of keeps a surface held; the collector comes when it comes,
 * so an app that stops showing a surface detaches or closes its handle then.
 */
public class PreviewSlot internal constructor(
    internal val slot: BoundaryPreviewHandle,
    private val release: SlotRelease,
    cleaner: UniffiCleaner,
) : AutoCloseable {
    private val cleanable = cleaner.register(this, release)

    /**
     * Let the slot go without waiting for the engine. The detach is handed to the engine before this returns, so
     * every call made after it — an attach of the same surface among them — finds the slot let go, and it takes its
     * turn as [PreviewTurn.IN_ORDER] does, behind a long job the engine runs. Closing again, or after
     * [Engine.detachPreview] with this handle, sends nothing. It never throws: an engine that has ended has let every
     * slot go already. Closed inside a progress report or a task handler ([Engine.listenForTasks]), both run on the
     * engine's own thread, which no call reaches the engine from, the detach is handed over from another thread,
     * after this returns.
     */
    override fun close(): Unit = cleanable.clean()

    /** The slot was let go by its own detach: releasing the handle sends nothing more. */
    internal fun detached(): Unit = release.settle()
}

/**
 * Lets one handled slot go: [run] hands the engine the slot's detach once, whichever runs it first, [PreviewSlot.close]
 * or the cleaner once the handle is unreachable, and not at all once [settle] has said the slot's own detach let it go.
 * It holds the engine and the slot's numbers and never the handle, which the cleaner would then never find unreachable.
 */
internal class SlotRelease(
    private val boundary: BoundaryEngine,
    private val slot: BoundaryPreviewHandle,
) : Runnable {
    private val pending = AtomicBoolean(true)

    fun settle(): Unit = pending.set(false)

    override fun run() {
        if (!pending.compareAndSet(true, false)) return
        // Started on the caller's thread, the detach reaches the engine before the release returns, ahead of every call
        // made after it.
        releasing.launch(start = CoroutineStart.UNDISPATCHED) {
            if (detachTaken()) return@launch
            // The engine's own thread, a progress report's or a task handler's, is refused every call at once: on the
            // pool's, the detach reaches the engine. After the engine's end it is refused again, and every slot is gone
            // with the engine.
            yield()
            detachTaken()
        }
    }

    /** Whether the engine took the detach. Nobody waits for its answer: a refusal leaves nothing more to do but the
     * one [run] makes after it. */
    private suspend fun detachTaken(): Boolean =
        try {
            boundary.detachPreviewSlot(slot, PreviewTurn.IN_ORDER)
            true
        } catch (refused: BoundaryException) {
            false
        }
}

/** Where the releases' detaches run: they outlive the call that let their handle go, and nothing cancels them. A test
 * waits for its children to end, the one barrier that says a release has done all it will. */
internal val releasing = CoroutineScope(SupervisorJob() + Dispatchers.Default)
