// The handled preview calls reach the slot their handle names, on the turn they are given, and a handle lets its slot
// go through that slot's own detach when it is closed or found unreachable: once, ahead of every later call, and never
// with a throw. No native library sits under these tests.

package io.github.christopherlinnett.craftbridge.core

import io.github.christopherlinnett.craftbridge.ffi.core.NoHandle
import io.github.christopherlinnett.craftbridge.ffi.core.Presented
import io.github.christopherlinnett.craftbridge.ffi.core.PreviewAlpha
import io.github.christopherlinnett.craftbridge.ffi.core.PreviewTurn
import io.github.christopherlinnett.craftbridge.ffi.core.UniffiCleaner
import kotlinx.coroutines.job
import kotlinx.coroutines.joinAll
import kotlinx.coroutines.runBlocking
import java.lang.ref.WeakReference
import java.util.Collections
import kotlin.test.Test
import kotlin.test.assertEquals
import kotlin.test.assertNotEquals
import kotlin.test.assertNull
import io.github.christopherlinnett.craftbridge.ffi.core.CraftException as BoundaryException
import io.github.christopherlinnett.craftbridge.ffi.core.Engine as BoundaryEngine
import io.github.christopherlinnett.craftbridge.ffi.core.PreviewHandle as BoundaryPreviewHandle

/** How many collections a test asks for before it calls a dropped handle kept. */
private const val COLLECTIONS = 20

/** One handled call the stand-in engine was asked: the call, the slot it named, its turn and what else it carried. */
private data class Asked(
    val call: String,
    val slot: ULong,
    val turn: PreviewTurn,
    val carried: String = "",
)

/**
 * A boundary engine that answers the handled calls itself and records each. An attach answers the slot numbered as the
 * window id it was handed, so two attaches answer two slots; a present answers [Presented.SKIPPED], which no default
 * answer could pass for; only the slots in [holding] are held; and a detach made on a thread [refusing] names is
 * refused, as the engine refuses a call after its end, or one made on its own thread.
 */
private class SlotBoundary(
    private val holding: Set<ULong> = emptySet(),
    private val refusing: (Thread) -> Boolean = { false },
) : BoundaryEngine(NoHandle) {
    val asked: MutableList<Asked> = Collections.synchronizedList(mutableListOf())
    val detachedOn: MutableList<Thread> = Collections.synchronizedList(mutableListOf())

    override suspend fun attachWindowSlot(
        id: Long,
        alpha: PreviewAlpha,
        turn: PreviewTurn,
    ): BoundaryPreviewHandle {
        asked += Asked("attach", id.toULong(), turn, alpha.name)
        return BoundaryPreviewHandle(1uL, id.toULong())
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
        detachedOn += Thread.currentThread()
        if (refusing(Thread.currentThread())) throw BoundaryException.Internal("the stand-in refuses this detach")
    }
}

/** A cleaner the test runs by hand: it keeps each task, as a cleaner keeps it until its object is unreachable. */
private class HandCleaner : UniffiCleaner {
    val tasks: MutableList<Runnable> = mutableListOf()

    override fun register(
        value: Any,
        cleanUpTask: Runnable,
    ): UniffiCleaner.Cleanable {
        tasks += cleanUpTask
        return object : UniffiCleaner.Cleanable {
            override fun clean() = cleanUpTask.run()
        }
    }
}

class PreviewSlotTest {
    /** The handle of the slot [window] is attached into, on [turn], with [cleaner] to find it unreachable. */
    private fun SlotBoundary.slot(
        window: Long,
        turn: PreviewTurn = PreviewTurn.IN_ORDER,
        cleaner: UniffiCleaner = HandCleaner(),
    ) = runBlocking { Engine.fromBoundary(this@slot).attachSlot(window, PreviewAlpha.PREMULTIPLIED, turn, cleaner) }

    /** Closes [handle] with every uncaught exception caught, and answers those, once every release it started has ended. */
    private fun closedCatching(handle: PreviewSlot): List<Throwable> {
        val thrown = Collections.synchronizedList(mutableListOf<Throwable>())
        val before = Thread.getDefaultUncaughtExceptionHandler()
        Thread.setDefaultUncaughtExceptionHandler { _, failure -> thrown += failure }
        try {
            handle.close()
            runBlocking {
                releasing.coroutineContext.job.children
                    .toList()
                    .joinAll()
            }
        } finally {
            Thread.setDefaultUncaughtExceptionHandler(before)
        }
        return thrown.toList()
    }

    @Test
    fun theHandledCallsReachTheSlotTheirHandleNamesOnTheTurnTheyAreGiven() {
        val boundary = SlotBoundary(holding = setOf(6uL))
        val engine = Engine.fromBoundary(boundary)
        val first = boundary.slot(5L, PreviewTurn.UNLESS_BUSY)
        val second = boundary.slot(6L)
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
    fun aClosedHandleHasItsSlotDetachedBeforeTheCloseReturnsAndOnlyOnce() {
        val boundary = SlotBoundary()
        val closed = boundary.slot(5L)
        val detached = boundary.slot(6L)
        boundary.asked.clear()
        closed.close()
        assertEquals(listOf(Asked("detach", 5uL, PreviewTurn.IN_ORDER)), boundary.asked, "the close's detach, before it returned")
        // Handed over on the caller's own thread, the detach reaches the engine ahead of every call made after the close.
        assertEquals(listOf(Thread.currentThread()), boundary.detachedOn, "the close's detach was made on another thread")
        closed.close()
        runBlocking { Engine.fromBoundary(boundary).detachPreview(detached) }
        detached.close()
        assertEquals(2, boundary.asked.size, "a second close, or a close after the handle's detach, sent ${boundary.asked.drop(1)}")
    }

    @Test
    fun aHandleTheAppDropsIsUnreachableToItsCleanerWhichDetachesItsSlot() {
        val boundary = SlotBoundary()
        val cleaner = HandCleaner()
        val dropped = WeakReference(boundary.slot(5L, cleaner = cleaner))
        repeat(COLLECTIONS) { if (dropped.get() != null) Runtime.getRuntime().gc() }
        assertNull(dropped.get(), "the cleaner's task kept the handle reachable, so it would never be released")
        boundary.asked.clear()
        // What the cleaner does once it finds the handle unreachable.
        cleaner.tasks.single().run()
        assertEquals(listOf(Asked("detach", 5uL, PreviewTurn.IN_ORDER)), boundary.asked)
    }

    @Test
    fun aReleaseRefusedOnTheCallersThreadIsMadeAgainFromAnother() {
        val caller = Thread.currentThread()
        val boundary = SlotBoundary(refusing = { it == caller })
        assertEquals(emptyList(), closedCatching(boundary.slot(5L)))
        assertEquals(2, boundary.detachedOn.size, "the release was made ${boundary.detachedOn.size} times")
        assertEquals(caller, boundary.detachedOn.first(), "the release was first made on another thread than the caller's")
        assertNotEquals(caller, boundary.detachedOn.last(), "the release was made again on the thread that was refused")
    }

    @Test
    fun aReleaseTheEngineRefusesEverywhereEndsWithNothingThrown() {
        val boundary = SlotBoundary(refusing = { true })
        assertEquals(emptyList(), closedCatching(boundary.slot(5L)), "a refused release escaped as an uncaught exception")
        assertEquals(2, boundary.detachedOn.size, "the release was made ${boundary.detachedOn.size} times")
    }
}
