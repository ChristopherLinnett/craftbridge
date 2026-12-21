// The handled preview calls reach the slot their handle names, on the turn they are given, and the native claim that
// holds the slot is freed whichever way the attach ends but a success, and by the handle's close. No native library sits
// under these tests: what the claim's going does is the native side's, held by its own tests.

package io.github.christopherlinnett.craftbridge.core

import io.github.christopherlinnett.craftbridge.ffi.core.NoHandle
import io.github.christopherlinnett.craftbridge.ffi.core.Presented
import io.github.christopherlinnett.craftbridge.ffi.core.PreviewAlpha
import io.github.christopherlinnett.craftbridge.ffi.core.PreviewTurn
import io.github.christopherlinnett.craftbridge.ffi.core.SlotClaim
import kotlinx.coroutines.CompletableDeferred
import kotlinx.coroutines.CoroutineStart
import kotlinx.coroutines.awaitCancellation
import kotlinx.coroutines.cancelAndJoin
import kotlinx.coroutines.launch
import kotlinx.coroutines.runBlocking
import kotlin.test.Test
import kotlin.test.assertEquals
import kotlin.test.assertIs
import io.github.christopherlinnett.craftbridge.ffi.core.Engine as BoundaryEngine
import io.github.christopherlinnett.craftbridge.ffi.core.PreviewHandle as BoundaryPreviewHandle

/** The words the stand-in refuses an attach with, as the engine refuses one at a job's beat. */
private const val REFUSED = "the stand-in refuses this attach"

/** One handled call the stand-in engine was asked: the call, the slot it named, its turn and what else it carried. */
private data class Asked(
    val call: String,
    val slot: ULong,
    val turn: PreviewTurn,
    val carried: String = "",
)

/** A claim with no native object under it, which the stand-in fills with a slot and which counts its frees. */
private class CountedClaim : SlotClaim(NoHandle) {
    var filled: BoundaryPreviewHandle? = null
    var frees = 0

    override fun previewHandle(): BoundaryPreviewHandle = filled ?: error("no attach filled this claim")

    override fun destroy() {
        frees++
    }
}

/**
 * A boundary engine that answers the handled calls itself and records each. An attach fills the claim it is handed
 * with the slot numbered as the window id, so two attaches fill two slots, or is refused when [refusing], or waits
 * until it is cancelled when [hanging]; a present answers [Presented.SKIPPED], which no default answer could pass for;
 * and only the slots in [holding] are held.
 */
private class SlotBoundary(
    private val holding: Set<ULong> = emptySet(),
    private val refusing: Boolean = false,
    private val hanging: CompletableDeferred<Unit>? = null,
) : BoundaryEngine(NoHandle) {
    val asked: MutableList<Asked> = mutableListOf()

    override suspend fun attachWindowSlot(
        id: Long,
        alpha: PreviewAlpha,
        turn: PreviewTurn,
        into: SlotClaim,
    ) {
        asked += Asked("attach", id.toULong(), turn, alpha.name)
        hanging?.let {
            it.complete(Unit)
            awaitCancellation()
        }
        // The core's own exception, as the core makes it of the engine's: making it of the boundary's reads the
        // engine's words through the native library, which a host test has not got.
        if (refusing) throw BusyException(REFUSED, REFUSED)
        (into as CountedClaim).filled = BoundaryPreviewHandle(1uL, id.toULong())
    }

    override suspend fun presentInto(
        handle: BoundaryPreviewHandle,
        params: String,
        turn: PreviewTurn,
    ): Presented {
        asked += Asked("present", handle.slot, turn, params)
        return Presented.SKIPPED
    }

    override suspend fun holdsPreviewSlot(
        handle: BoundaryPreviewHandle,
        turn: PreviewTurn,
    ): Boolean {
        asked += Asked("holds", handle.slot, turn)
        return handle.slot in holding
    }

    override suspend fun detachPreviewSlot(
        handle: BoundaryPreviewHandle,
        turn: PreviewTurn,
    ) {
        asked += Asked("detach", handle.slot, turn)
    }
}

class PreviewSlotTest {
    /** The slot [window] is attached into on [turn] through [boundary], with [claim] to hold it. */
    private fun slot(
        boundary: SlotBoundary,
        window: Long,
        turn: PreviewTurn = PreviewTurn.IN_ORDER,
        claim: CountedClaim = CountedClaim(),
    ) = runBlocking { Engine.fromBoundary(boundary).attachSlot(window, PreviewAlpha.PREMULTIPLIED, turn, claim) }

    @Test
    fun theHandledCallsReachTheSlotTheirHandleNamesOnTheTurnTheyAreGiven() {
        val boundary = SlotBoundary(holding = setOf(6uL))
        val engine = Engine.fromBoundary(boundary)
        val first = slot(boundary, 5L, PreviewTurn.UNLESS_BUSY)
        val second = slot(boundary, 6L)
        val answers =
            runBlocking {
                engine.present(second, "{\"comp\":2}", PreviewTurn.UNLESS_BUSY)
                val shown = engine.presentShown(first, "{\"comp\":1}")
                val held = listOf(engine.holdsPreview(first), engine.holdsPreview(second, PreviewTurn.UNLESS_BUSY))
                engine.detachPreview(first, PreviewTurn.UNLESS_BUSY)
                shown to held
            }
        assertEquals(Presented.SKIPPED to listOf(false, true), answers, "each call answers what the engine answered it")
        val expected =
            listOf(
                Asked("attach", 5uL, PreviewTurn.UNLESS_BUSY, "PREMULTIPLIED"),
                Asked("attach", 6uL, PreviewTurn.IN_ORDER, "PREMULTIPLIED"),
                Asked("present", 6uL, PreviewTurn.UNLESS_BUSY, "{\"comp\":2}"),
                Asked("present", 5uL, PreviewTurn.IN_ORDER, "{\"comp\":1}"),
                Asked("holds", 5uL, PreviewTurn.IN_ORDER),
                Asked("holds", 6uL, PreviewTurn.UNLESS_BUSY),
                Asked("detach", 5uL, PreviewTurn.UNLESS_BUSY),
            )
        assertEquals(expected, boundary.asked)
    }

    @Test
    fun aSlotIsHeldByTheClaimItsAttachFilledUntilTheSlotIsClosed() {
        val claim = CountedClaim()
        val held = slot(SlotBoundary(), 5L, claim = claim)
        assertEquals(0, claim.frees, "a slot attached is held, its claim kept")
        held.close()
        assertEquals(1, claim.frees, "closing the slot freed the claim that holds it")
    }

    @Test
    fun anAttachRefusedFreesTheClaimItWasHandedAndMakesNoSlot() {
        val claim = CountedClaim()
        val refused = runCatching { slot(SlotBoundary(refusing = true), 5L, claim = claim) }.exceptionOrNull()
        assertIs<BusyException>(refused, "the refusal goes on to the caller")
        assertEquals(1, claim.frees, "the refused attach's claim was freed")
    }

    @Test
    fun anAttachCancelledWhileTheEngineHasItFreesTheClaimItWasHanded() {
        val claim = CountedClaim()
        val waiting = CompletableDeferred<Unit>()
        val boundary = SlotBoundary(hanging = waiting)
        runBlocking {
            val engine = Engine.fromBoundary(boundary)
            val attach =
                launch(start = CoroutineStart.UNDISPATCHED) { engine.attachSlot(5L, PreviewAlpha.OPAQUE, PreviewTurn.IN_ORDER, claim) }
            waiting.await()
            attach.cancelAndJoin()
        }
        assertEquals(1, claim.frees, "the cancelled attach's claim was freed")
    }
}
