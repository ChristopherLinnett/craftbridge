// The preview and the pictures: each typed call hands the core the one frame request its arguments
// make, in the field names the engine's `frame` reads, and as the very text `frame` hands it for the same
// arguments: a request a call spelt for itself differs from that text wherever the two spellings part,
// even where the engine would read them alike.

package io.github.christopherlinnett.craftbridge.effects

import io.github.christopherlinnett.craftbridge.core.BusyException
import io.github.christopherlinnett.craftbridge.core.JSONValue
import io.github.christopherlinnett.craftbridge.ffi.core.PixelFormat
import io.github.christopherlinnett.craftbridge.ffi.core.PreviewTurn
import kotlinx.coroutines.CompletableDeferred
import kotlinx.coroutines.CoroutineStart
import kotlinx.coroutines.async
import kotlinx.coroutines.launch
import kotlinx.coroutines.runBlocking
import kotlinx.coroutines.withTimeoutOrNull
import kotlinx.coroutines.yield
import kotlin.test.Test
import kotlin.test.assertEquals
import kotlin.test.assertTrue
import kotlin.time.Duration.Companion.microseconds
import kotlin.time.Duration.Companion.milliseconds
import kotlin.time.Duration.Companion.nanoseconds
import kotlin.time.Duration.Companion.seconds

/** The request every typed call makes of these arguments, written out once for the tests to read against. */
private const val FULL_REQUEST = """{"comp":3.0,"time":1.5,"frame":12.0,"maxSide":512.0,"scale":0.5,"transparent":true}"""

/** What the stand-in answers a preview's request with: a comp two pixels wide and one high. */
private const val PREVIEW_ANSWER = """{"request":{},"requestText":"{}","contentWidth":2,"contentHeight":1}"""

/** How long a test waits for a call that does not wait to be refused: far beyond the bound the SDK
 * gives the call ahead of it. */
private val REFUSED_WITHIN = 5.seconds

/** Runs a picture call to its end: it converts on another thread, which [await] cannot wait for. */
private fun <R> settle(call: suspend () -> R): Result<R> = runBlocking { runCatching { call() } }

class TypedFrameCallsTest {
    private fun parsed(request: String) = jsonValueOf(request)

    private val comp = JSONValue.Number(3.0)

    @Test
    fun frameBitmapAsksTheCoreForStraightPixelsOfTheRequestFrameMakes() {
        val boundary = RecordingBoundary()
        val engine = boundaryEngine(boundary)
        await { engine.frame(comp = comp, time = 1.5, frame = 12, maxSide = 512, scale = 0.5, transparent = true) }
        val outcome =
            settle {
                engine.frameBitmap(
                    comp = comp,
                    time = 1.5,
                    frame = 12,
                    maxSide = 512,
                    scale = 0.5,
                    transparent = true,
                )
            }
        // The recorded frame is no picture, so the conversion refuses it (as a host with no native library can
        // only say it by failing); what the core was asked is the point.
        assertTrue(outcome.isFailure, "a frame with no pixels is no picture, and the conversion refuses it")
        val framed = boundary.frames.first().first
        assertEquals(parsed(FULL_REQUEST), parsed(framed))
        assertEquals(listOf(framed to PixelFormat.PNG, framed to PixelFormat.RGBA8_STRAIGHT), boundary.frames)
    }

    @Test
    fun frameHardwareBufferAsksTheCoreForStraightPixelsOfTheRequestFrameMakes() {
        val boundary = RecordingBoundary()
        val engine = boundaryEngine(boundary)
        val card = JSONValue.Text("Card")
        await { engine.frame(comp = card, time = 2.0, frame = 3, maxSide = 256, scale = 0.25, transparent = false) }
        settle {
            engine.frameHardwareBuffer(
                comp = card,
                time = 2.0,
                frame = 3,
                maxSide = 256,
                scale = 0.25,
                transparent = false,
            )
        }
        val framed = boundary.frames.first().first
        assertEquals(parsed("""{"comp":"Card","time":2.0,"frame":3.0,"maxSide":256.0,"scale":0.25,"transparent":false}"""), parsed(framed))
        assertEquals(listOf(framed to PixelFormat.PNG, framed to PixelFormat.RGBA8_STRAIGHT), boundary.frames)
    }

    @Test
    fun aPictureCallLeavesOutWhatWasNotGiven() {
        val boundary = RecordingBoundary()
        settle { boundaryEngine(boundary).frameBitmap() }
        assertEquals(listOf("{}"), boundary.frames.map { it.first })
    }

    @Test
    fun frameAsksTheCoreForTheRequestAndTheFormatGiven() {
        val boundary = RecordingBoundary()
        await { boundaryEngine(boundary).frame(comp = comp, time = 1.5, frame = 12, maxSide = 512, scale = 0.5, transparent = true) }
        await { boundaryEngine(boundary).frame(format = PixelFormat.RGBA8_STRAIGHT) }
        assertEquals(
            listOf(parsed(FULL_REQUEST) to PixelFormat.PNG, parsed("{}") to PixelFormat.RGBA8_STRAIGHT),
            boundary.frames.map { parsed(it.first) to it.second },
        )
    }

    @Test
    fun previewDrawsTheCompAtTheTimeIntoTheAttachedSurface() {
        val boundary = RecordingBoundary()
        val engine = boundaryEngine(boundary)
        await { engine.frame(comp = comp, time = 1.5) }
        await { engine.preview(comp = comp, time = 1500.milliseconds) }
        val framed = boundary.frames.first().first
        assertEquals(JSONValue.Object(mapOf("comp" to comp, "time" to JSONValue.Number(1.5))), parsed(framed))
        assertEquals(listOf(framed), boundary.presents)
    }

    @Test
    fun previewWithNoArgumentsDrawsTheActiveCompAtItsCurrentTime() {
        val boundary = RecordingBoundary()
        await { boundaryEngine(boundary).preview() }
        assertEquals(listOf("{}"), boundary.presents)
    }

    @Test
    fun aPreviewsDurationReachesTheEngineAsTheFramesSeconds() {
        val boundary = RecordingBoundary()
        val engine = boundaryEngine(boundary)
        await { engine.frame(comp = comp, time = 2.5) }
        await { engine.preview(comp = comp, time = 2500.milliseconds) }
        await { engine.preview(comp = comp, time = 2.5.seconds + 0.milliseconds) }
        val framed = boundary.frames.first().first
        assertEquals(
            listOf(framed, framed),
            boundary.presents,
            "however the time is named, the engine reads it in seconds, as `frame` hands it",
        )
    }

    @Test
    fun aPreviewsDurationBelowAMillisecondOrZeroIsTheFramesSecondsToo() {
        val times = listOf(9.milliseconds to 0.009, 1.microseconds to 0.000001, (-1_500_000_001).nanoseconds to -1.500000001)
        for ((duration, seconds) in times) {
            val boundary = RecordingBoundary()
            val engine = boundaryEngine(boundary)
            await { engine.frame(comp = comp, time = seconds) }
            await { engine.preview(comp = comp, time = duration) }
            assertEquals(
                listOf(boundary.frames.first().first),
                boundary.presents,
                "$duration reaches the engine as the $seconds seconds a frame names it by, as Swift's preview asks for it",
            )
        }
    }

    @Test
    fun endingThePreviewGivesTheSurfaceUpAndTheHoldIsTheEnginesOwnAnswer() {
        val boundary = RecordingBoundary()
        val engine = boundaryEngine(boundary)
        await { engine.endPreview() }
        assertEquals(1, boundary.detachments, "ending a preview is the engine's one detach, no spares")
        assertEquals(
            false,
            await { engine.core.hasPreviewSurface() }.getOrThrow(),
            "the report is the engine's own answer, not a copy kept here",
        )
        boundary.holding = true
        assertEquals(true, await { engine.core.hasPreviewSurface() }.getOrThrow(), "and it says yes when the engine holds a surface")
    }

    @Test
    fun aPreviewItsEndingAndTheHoldReachTheEngineOnTheTurnTheyAreGiven() {
        val boundary = RecordingBoundary()
        val engine = boundaryEngine(boundary)
        await { engine.preview(turn = PreviewTurn.UNLESS_BUSY) }
        await { engine.endPreview(PreviewTurn.UNLESS_BUSY) }
        await { engine.core.hasPreviewSurface(PreviewTurn.UNLESS_BUSY) }
        await { engine.preview() }
        await { engine.endPreview() }
        await { engine.core.hasPreviewSurface() }
        val asked = List(3) { PreviewTurn.UNLESS_BUSY } + List(3) { PreviewTurn.IN_ORDER }
        assertEquals(asked, boundary.turns, "each call took the turn it was given, and the one that names none waits")
    }

    @Test
    fun aPreviewsRequestReachesTheEngineOnTheTurnItIsGivenTypedAndAsText() {
        val boundary = RecordingBoundary().apply { reply = PREVIEW_ANSWER }
        val engine = boundaryEngine(boundary)
        val asked = """{"width":4,"height":3}"""
        for (turn in PreviewTurn.entries) {
            assertEquals(2L, await { engine.previewRequest(width = 4, height = 3, turn = turn) }.getOrThrow().contentWidth)
            assertEquals(PREVIEW_ANSWER, await { engine.core.request("previewRequest", asked, turn) }.getOrThrow())
        }
        await { engine.previewRequest(width = 4, height = 3) }
        await { engine.core.request("previewRequest", asked) }
        val given = listOf(PreviewTurn.IN_ORDER, PreviewTurn.UNLESS_BUSY).flatMap { listOf(it, it) }
        assertEquals(given + List(2) { PreviewTurn.IN_ORDER }, boundary.turns, "a request that names no turn waits")
        assertEquals(List(6) { "previewRequest" to parsed(asked) }, boundary.requests.map { it.first to parsed(it.second) })
    }

    @Test
    fun aPreviewsRequestThatDoesNotWaitIsRefusedBusyDuringAJobAndOneThatWaitsIsAnsweredAfterIt() {
        val job = CompletableDeferred<Unit>()
        val boundary =
            RecordingBoundary().apply {
                reply = PREVIEW_ANSWER
                jobAhead = job
            }
        val engine = boundaryEngine(boundary)
        runBlocking {
            // Started undispatched, the request that waits has reached the engine before the one that does not.
            val waiting = async(start = CoroutineStart.UNDISPATCHED) { engine.previewRequest(width = 4, height = 3) }
            val refused =
                withTimeoutOrNull(REFUSED_WITHIN) {
                    runCatching { engine.previewRequest(width = 4, height = 3, turn = PreviewTurn.UNLESS_BUSY) }
                }
            val waited = waiting.isActive
            job.complete(Unit)
            val answered = waiting.await()
            val busy = refused?.exceptionOrNull()
            assertTrue(busy is BusyException && busy.detail == STAND_IN_BUSY, "the request that does not wait was answered $refused")
            assertTrue(waited, "the request that waits was answered during the job")
            assertEquals(2L, answered.contentWidth, "the request that waits was answered once the job ended")
        }
    }

    @Test
    fun anEndingThatDoesNotWaitIsRefusedBusyWhileAnEndingAheadWaitsBehindAJob() {
        val boundary = RecordingBoundary().apply { jobAhead = CompletableDeferred() }
        val engine = boundaryEngine(boundary)
        runBlocking {
            // Started undispatched, the ending that waits takes the core's turn before it waits behind the job.
            val ahead = async(start = CoroutineStart.UNDISPATCHED) { engine.endPreview() }
            val refused = withTimeoutOrNull(REFUSED_WITHIN) { runCatching { engine.endPreview(PreviewTurn.UNLESS_BUSY) } }
            boundary.jobAhead?.complete(Unit)
            ahead.await()
            val busy = refused?.exceptionOrNull()
            assertTrue(busy is BusyException && busy.detail == STAND_IN_BUSY, "the ending that does not wait was answered $refused")
        }
    }

    @Test
    fun endingsTakeTheTurnInTheOrderTheyWereMadeWhetherOrNotTheyWait() {
        val boundary = RecordingBoundary()
        val engine = boundaryEngine(boundary)
        runBlocking {
            // Each starts undispatched, as a call made from the caller's own coroutine does, so each has taken its
            // place in the turn before it first suspends.
            launch(start = CoroutineStart.UNDISPATCHED) { engine.endPreview(PreviewTurn.UNLESS_BUSY) }
            launch(start = CoroutineStart.UNDISPATCHED) { engine.endPreview() }
        }
        assertEquals(listOf(PreviewTurn.UNLESS_BUSY, PreviewTurn.IN_ORDER), boundary.turns, "the ending made second ran first")
    }

    @Test
    fun anEndingRefusedBusyAsTheEndingAheadLetsTheTurnGoLeavesTheTurnFree() {
        val boundary = RecordingBoundary().apply { jobAhead = CompletableDeferred() }
        val engine = boundaryEngine(boundary)
        runBlocking {
            val ahead = async(start = CoroutineStart.UNDISPATCHED) { engine.endPreview() }
            // The job ends while the engine refuses the question of the ending that does not wait, so the turn
            // comes free for it then: its step does not run, and the turn goes back.
            boundary.refusing = {
                boundary.jobAhead?.complete(Unit)
                ahead.await()
                yield()
            }
            val refused = withTimeoutOrNull(REFUSED_WITHIN) { runCatching { engine.endPreview(PreviewTurn.UNLESS_BUSY) } }
            assertTrue(refused?.exceptionOrNull() is BusyException, "the ending that does not wait was answered $refused")
            boundary.jobAhead = null
            val after = withTimeoutOrNull(REFUSED_WITHIN) { engine.endPreview() }
            assertEquals(2, boundary.detachments, "the ending after the refusal found the turn held: answered $after")
        }
    }
}
