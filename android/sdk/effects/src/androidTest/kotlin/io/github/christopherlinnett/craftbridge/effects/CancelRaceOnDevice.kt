// The meeting of a cancel and the engine's answer, made on a running call the check releases by hand: a cancel
// that comes before the call has its answer ends it, and leaves no file of an export that had finished, and
// one that comes after changes nothing, as on iOS.

package io.github.christopherlinnett.craftbridge.effects

import io.github.christopherlinnett.craftbridge.core.CancelledException
import io.github.christopherlinnett.craftbridge.core.Engine
import io.github.christopherlinnett.craftbridge.core.Folders
import io.github.christopherlinnett.craftbridge.core.IoException
import io.github.christopherlinnett.craftbridge.ffi.core.CancelToken
import io.github.christopherlinnett.craftbridge.ffi.core.FrameBytes
import io.github.christopherlinnett.craftbridge.ffi.core.NoHandle
import io.github.christopherlinnett.craftbridge.ffi.core.PixelFormat
import io.github.christopherlinnett.craftbridge.ffi.core.PreviewAlpha
import io.github.christopherlinnett.craftbridge.ffi.core.ProgressListener
import io.github.christopherlinnett.craftbridge.ffi.core.Recovery
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.CompletableDeferred
import kotlinx.coroutines.Job
import kotlinx.coroutines.NonCancellable
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext
import kotlinx.coroutines.withTimeout
import java.io.File
import io.github.christopherlinnett.craftbridge.ffi.core.CraftException as BoundaryException
import io.github.christopherlinnett.craftbridge.ffi.core.Engine as BoundaryEngine

/** Far longer than any meeting here takes once the check releases it, so a stuck one fails instead of hanging the run. */
private const val MEETING_MILLIS = 30_000L

/** The files of the exports whose finished answer a check holds, and how many frames, a file each, they have. */
private const val HELD = "kotlin-held"
private const val HELD_FRAMES = 4

/** What the gated engine answers with success, as an export that had finished its work does. */
private const val ANSWER = """{"rendered":[{"comp":"race"}]}"""

/**
 * A boundary engine that holds a call with progress from the moment it takes it and gives its answer
 * only when the check completes it: the check holds the engine's answer and the cancel and can let either
 * go first, so the race is settled on purpose and not by luck. With a real engine [behind] it, the call is
 * that engine's, and has arrived once it has finished there, so the answer held is a finished call's. Nothing
 * else is ever asked of it.
 */
private class GatedBoundary(
    private val behind: BoundaryEngine? = null,
) : BoundaryEngine(NoHandle) {
    val arrived = CompletableDeferred<Unit>()
    val answer = CompletableDeferred<String>()

    override suspend fun requestWithProgress(
        method: String,
        params: String,
        listener: ProgressListener,
        cancel: CancelToken,
    ): String =
        // The real call's future cannot be cancelled either: its answer comes when the engine sends it.
        withContext(NonCancellable) {
            behind?.requestWithProgress(method, params, listener, cancel)
            arrived.complete(Unit)
            answer.await()
        }

    override suspend fun request(
        method: String,
        params: String,
    ): String = error("the race check asks no plain call")

    override fun recovery(): Recovery = error("the race check asks no recovery")

    override suspend fun frame(
        params: String,
        format: PixelFormat,
    ): FrameBytes = error("the race check renders no frame")

    override suspend fun present(params: String): Unit = error("the race check previews nothing")

    override suspend fun hasPreviewSurface(): Boolean = error("the race check asks nothing of a preview")

    override suspend fun attachWindow(id: Long): Unit = error("the race check attaches no window")

    override suspend fun attachWindowWithAlpha(
        id: Long,
        alpha: PreviewAlpha,
    ): Unit = error("the race check attaches no window")

    override suspend fun detachPreview(): Unit = error("the race check detaches nothing")

    override suspend fun mcp(line: String): String? = error("the race check sends no MCP line")

    override suspend fun resumeGpu(): String? = error("the race check asks no device back")

    override suspend fun shutDown(): Unit = error("the race check ends no engine")

    override suspend fun suspendGpu(): Unit = error("the race check gives no GPU up")
}

/**
 * How a call the SDK makes of a [GatedBoundary] ended, once [meet] had let the answer and the cancel of the
 * coroutine the call runs in go in the order it checks. The call is an export of [params].
 */
private suspend fun callWhere(
    boundary: GatedBoundary = GatedBoundary(),
    params: String = "{}",
    meet: suspend GatedBoundary.(call: Job) -> Unit,
): Result<String>? =
    withTimeout(MEETING_MILLIS) {
        val engine = Engine.fromBoundary(boundary)
        var ended: Result<String>? = null
        val call = launch { ended = runCatching { engine.requestWithProgress("export", params) { _, _, _ -> } } }
        try {
            boundary.arrived.await()
            boundary.meet(call)
        } finally {
            // Nothing cuts the call's wait for its answer short, so a check that failed before it gave one would wait
            // for the call for good, past its own timeout too.
            boundary.answer.completeExceptionally(IllegalStateException("the check ended with no answer given"))
        }
        call.join()
        ended
    }

/** Fails unless [ended] is how a cancelled coroutine's call ends, and answers the failure it ended with. */
private fun requireCancelled(ended: Result<String>?): Throwable {
    val failure = ended?.exceptionOrNull()
    require(failure is CancellationException) { "the call did not end as the cancel it was: $ended" }
    return failure
}

internal val cancelRaceChecks: List<Case> =
    listOf(
        Case("a cancel that meets the call as the engine answers it ends the call cancelled, and its answer goes for nothing") {
            requireCancelled(
                callWhere { call ->
                    call.cancel()
                    answer.complete(ANSWER)
                },
            )
        },
        Case("a cancel that comes while the answer is on its way to the call ends it cancelled") {
            requireCancelled(
                callWhere { call ->
                    // A check's coroutines share its one thread, so the answer has not reached the call yet.
                    answer.complete(ANSWER)
                    call.cancel()
                },
            )
        },
        Case("a cancel that reaches the call only after it answered leaves the answer as it came") {
            val ended =
                callWhere { call ->
                    answer.complete(ANSWER)
                    call.join()
                    call.cancel()
                }
            require(ended?.getOrNull() == ANSWER) { "the answered call ended $ended" }
        },
        Case("a failure the engine answered against a cancel stands as the cancels own cause") {
            val cause =
                requireCancelled(
                    callWhere { call ->
                        call.cancel()
                        answer.completeExceptionally(BoundaryException.Io("the disk is full"))
                    },
                ).cause
            require(cause is IoException) { "the engine's own failure did not stand as the cause: $cause" }
        },
        Case("a cancel that finds the export finished takes its files back, never those a later export finished at its path") { context ->
            onBoundary(context) { boundary ->
                boundary.request("run", compRequest(HELD_FRAMES))
                val output = exportInto(context, "$HELD.png")
                val left = { exportsNamed(output, HELD).size }
                removeExports(output, HELD)
                val alone = callWhere(GatedBoundary(boundary), exportRequest(output)) { answer.complete(ANSWER) }
                require(alone?.getOrNull() == ANSWER && left() == HELD_FRAMES) { "an export left alone ended $alone with ${left()} files" }
                val journal = File(Folders.appDefault(context).config, "pending-exports.json")
                require(!journal.exists()) { "the app has its files, and a kill would still have them deleted: ${journal.readText()}" }
                for (later in listOf(false, true)) {
                    // A file that takes an earlier one's place is not taken back, so nothing stands where these go.
                    removeExports(output, HELD)
                    val ended =
                        callWhere(GatedBoundary(boundary), exportRequest(output)) { call ->
                            require(left() == HELD_FRAMES) { "the export had not finished when its answer was held" }
                            if (later) {
                                Engine.fromBoundary(boundary).requestWithProgress("export", exportRequest(output)) { _, _, _ -> }
                            }
                            call.cancel()
                            answer.complete(ANSWER)
                        }
                    val stop = requireCancelled(ended).cause
                    require(stop is CancelledException && stop.message == "cancelled") { "the cancel carries $stop" }
                    val kept = if (later) HELD_FRAMES else 0
                    require(left() == kept) { "a later export finished: $later, and ${left()} files are left, not $kept" }
                }
                removeExports(output, HELD)
            }
        },
    )
