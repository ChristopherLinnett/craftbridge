// A preview slot of an engine beside its default slot, as the app holds it: the native claim on the slot, which lets
// the slot go when the app lets the claim go.

package io.github.christopherlinnett.craftbridge.core

import io.github.christopherlinnett.craftbridge.ffi.core.PreviewTurn
import io.github.christopherlinnett.craftbridge.ffi.core.SlotClaim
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
 * The slot is held by the native claim this handle owns, from the moment the engine made it, through every way the
 * attach can end, a cancelled one included. A slot holds a swapchain on its surface until it is let go, so an app lets
 * go of every slot whose surface it no longer shows. Once the garbage collector finds a handle the app dropped
 * unreachable, the claim goes with it and lets the slot go as [close] does, so no handle the app has let go of keeps a
 * surface held; the collector comes when it comes, so an app that stops showing a surface detaches or closes its
 * handle then.
 */
public class PreviewSlot internal constructor(
    private val claim: SlotClaim,
) : AutoCloseable {
    /** The slot's handle at the boundary, which the handled calls name. */
    internal val slot: BoundaryPreviewHandle = mapped { claim.previewHandle() }

    /**
     * Let the slot go without waiting for the engine: the native claim is freed, and its going hands the engine the
     * slot's detach before this returns, from any thread, inside a progress report or a task handler on the engine's
     * own thread too, so every call made after it — an attach of the same surface among them — finds the slot let go.
     * The detach takes its turn as [PreviewTurn.IN_ORDER] does, behind a long job the engine runs. Closing again
     * sends nothing, and after [Engine.detachPreview] with this handle the detach finds the slot empty, which is no
     * error. It never throws: an engine that has ended has let every slot go already.
     */
    override fun close(): Unit = claim.close()
}
