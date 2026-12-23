// A preview call, or the request that prepares its frame, made while an export runs: the call that does not wait is
// refused as busy while the export goes on, the call that waits is answered once it has ended, and with no job running
// the two answer alike.

package io.github.christopherlinnett.craftbridge.effects

import android.content.Context
import io.github.christopherlinnett.craftbridge.core.BusyException
import io.github.christopherlinnett.craftbridge.core.Engine
import io.github.christopherlinnett.craftbridge.ffi.core.GpuChoice
import io.github.christopherlinnett.craftbridge.ffi.core.Presented
import io.github.christopherlinnett.craftbridge.ffi.core.PreviewAlpha
import io.github.christopherlinnett.craftbridge.ffi.core.PreviewTurn
import io.github.christopherlinnett.craftbridge.ffi.core.UniffiWithHandle
import kotlinx.coroutines.CompletableDeferred
import kotlinx.coroutines.CoroutineStart
import kotlinx.coroutines.async
import kotlinx.coroutines.awaitAll
import kotlinx.coroutines.channels.Channel
import kotlinx.coroutines.coroutineScope
import kotlinx.coroutines.launch
import kotlinx.coroutines.withTimeoutOrNull
import java.util.concurrent.Semaphore
import java.util.concurrent.TimeUnit
import io.github.christopherlinnett.craftbridge.ffi.core.Engine as BoundaryEngine

/** How long a preview call that does not wait may take to be refused while an export runs: far longer than the SDK
 * gives a call ahead of it and the engine's beat together. */
private const val REFUSED_WITHIN_MILLIS = 5_000L

/** The engine's words for a call that did not wait, made while an export runs. */
private const val BUSY = "the engine is running `export`, and this call asked not to wait behind it"

/** The longest a held report waits to be let go, so a check that failed leaves no engine held. */
private const val HELD_AT_MOST_SECONDS = 60L

/**
 * Holds exports at their progress reports. The engine makes each report from inside the export, so while one is held the
 * export neither moves on nor ends, and a call made of the engine is answered at the next one or after the export.
 */
private class HeldReports {
    /** Completes once an export is held at its first report. */
    val held = CompletableDeferred<Unit>()
    private val goes = Semaphore(0)

    fun hear() {
        held.complete(Unit)
        goes.tryAcquire(HELD_AT_MOST_SECONDS, TimeUnit.SECONDS)
    }

    /** Lets the report held go, so the engine runs on to its next, and is held there. */
    fun letOneGo(): Unit = goes.release()

    /** Lets the exports run on to their ends. */
    fun letAllGo(): Unit = goes.release(Int.MAX_VALUE / 2)
}

/**
 * Holds this engine in an export, makes the calls that wait, [waiting], then those that do not, [refused], and fails
 * unless each of the second is refused as busy at the engine's next report, where the first have no answer yet. It
 * answers what they are answered once the exports have ended. [allMade] waits until every call is in the engine's hands,
 * for one that is not once it has started.
 *
 * What makes that next report certain is a second export, waiting behind the one held and ahead of every call: the export
 * held makes another report, or ends and the second makes its first, which every export makes before it writes a file. So
 * the exports are of one frame, and nothing here rests on how long one lasts.
 */
private suspend fun Engine.refusedWhileExporting(
    context: Context,
    name: String,
    waiting: List<suspend () -> Any?>,
    refused: List<Pair<String, suspend () -> Any?>>,
    allMade: suspend () -> Unit = {},
): List<Result<Any?>> {
    val outputs = listOf("$name-held.png", "$name-behind.png").map { exportInto(context, it) }
    outputs.forEach { removeExports(it, name) }
    request("run", compRequest(frames = 1))
    val reports = HeldReports()
    // Each call starts undispatched, so it is in the engine's hands before the next is made.
    val answers =
        coroutineScope {
            val exports =
                outputs.map { output ->
                    async(start = CoroutineStart.UNDISPATCHED) {
                        runCatching { requestWithProgress("export", exportRequest(output)) { _, _, _ -> reports.hear() } }
                    }
                }
            val waits =
                try {
                    require(withTimeoutOrNull(WAIT_FOR_RENDER) { reports.held.await() } != null) { "the export never made a report" }
                    val waits = waiting.map { made -> async(start = CoroutineStart.UNDISPATCHED) { runCatching { made() } } }
                    val refusals =
                        refused.map { (call, made) -> call to async(start = CoroutineStart.UNDISPATCHED) { runCatching { made() } } }
                    allMade()
                    reports.letOneGo()
                    for ((call, refusal) in refusals) {
                        val answered = withTimeoutOrNull(REFUSED_WITHIN_MILLIS) { refusal.await() }
                        val busy = answered?.exceptionOrNull()
                        require(busy is BusyException && busy.detail == BUSY) {
                            "a $call that does not wait was answered ${answered ?: "nothing within ${REFUSED_WITHIN_MILLIS / 1000} s"}"
                        }
                    }
                    require(waits.all { it.isActive }) { "a call that waits was answered while an export was held" }
                    waits
                } finally {
                    reports.letAllGo()
                }
            for (export in exports) require(export.await().isSuccess) { "an export let go was answered ${export.await()}" }
            waits.awaitAll()
        }
    outputs.forEach { removeExports(it, name) }
    return answers
}

/** [real], telling the check each time it is asked, on the turn that does not wait, whether it holds a surface. */
private class AskedWhetherItHolds(
    real: BoundaryEngine,
) : BoundaryEngine(UniffiWithHandle, real.uniffiCloneHandle()) {
    private val asked = Channel<Unit>(Channel.UNLIMITED)

    override suspend fun hasPreviewSurfaceWithTurn(turn: PreviewTurn): Boolean {
        // Heard only once the question is in the engine's hands: a check's coroutines share its one thread, which is this
        // call's until it waits for its answer.
        if (turn == PreviewTurn.UNLESS_BUSY) asked.trySend(Unit)
        return super.hasPreviewSurfaceWithTurn(turn)
    }

    /** Waits until it has been asked [times] times. */
    suspend fun askedTimes(times: Int) {
        require(withTimeoutOrNull(REFUSED_WITHIN_MILLIS) { repeat(times) { asked.receive() } } != null) {
            "the calls behind one that waits did not each ask the engine whether a job holds it up"
        }
    }
}

/** Shows a frame of the active comp on [turn] as an app that sizes its own surfaces does: the request that says the
 * size first, then the attach and the draw, which answers what the surface did with the frame. */
private suspend fun EffectsEngine.showAFrame(turn: PreviewTurn): Presented {
    val fitted = previewRequest(width = 64, height = 64, turn = turn)
    val surface = reader(fitted.contentHeight.toInt())
    try {
        core.attachPreview(surface.surface, PreviewAlpha.OPAQUE, turn)
        return core.presentShown(fitted.requestText, turn)
    } finally {
        core.detachPreview(turn)
        surface.close()
    }
}

internal val previewTurnChecks: List<Case> =
    listOf(
        Case(
            "a preview call that does not wait is refused busy while an export is held, a hold check that waits ahead of it " +
                "included, and one that waits is answered once the export has ended",
        ) { context ->
            onBoundary(context, GpuChoice.PREFERRED) { boundary ->
                AskedWhetherItHolds(boundary).use { asked ->
                    val engine = Engine.fromBoundary(asked)
                    val (held, other) = reader() to reader()
                    engine.attachPreview(held.surface)
                    // The hold check that waits takes the SDK's turn before it waits behind the exports, so the attach, the
                    // detach and the hold check that do not wait find it taken, and each asks the engine once they have.
                    val behindTheHoldCheck =
                        listOf(
                            "attach" to suspend { engine.attachPreview(other.surface, PreviewAlpha.OPAQUE, PreviewTurn.UNLESS_BUSY) },
                            "detach" to suspend { engine.detachPreview(PreviewTurn.UNLESS_BUSY) },
                            "hold check" to suspend { engine.holdsPreview(held.surface, PreviewAlpha.OPAQUE, PreviewTurn.UNLESS_BUSY) },
                        )
                    val (presented, holds) =
                        engine.refusedWhileExporting(
                            context,
                            "kotlin-busy",
                            waiting = listOf({ engine.present() }, { engine.holdsPreview(held.surface) }),
                            refused = behindTheHoldCheck + ("present" to suspend { engine.present(turn = PreviewTurn.UNLESS_BUSY) }),
                            allMade = { asked.askedTimes(behindTheHoldCheck.size) },
                        )
                    require(presented.isSuccess) { "the present that waited was answered $presented once the exports had ended" }
                    require(holds.getOrNull() == true) { "the hold check that waited was answered $holds" }
                    require(engine.holdsPreview(held.surface)) { "a refused attach or detach let the surface the engine held go" }
                    held.close()
                    other.close()
                }
            }
        },
        Case(
            "a preview's frame that does not wait is refused busy at its request while a long job is held, whichever door asks it, " +
                "and one that waits is drawn once the job has ended",
        ) { context ->
            val engine = EffectsEngine.start(context, gpu = GpuChoice.PREFERRED)
            try {
                val asked = """{"width":64,"height":64}"""
                val (drawn) =
                    engine.core.refusedWhileExporting(
                        context,
                        "kotlin-frame",
                        waiting = listOf({ engine.showAFrame(PreviewTurn.IN_ORDER) }),
                        refused =
                            listOf(
                                "frame" to suspend { engine.showAFrame(PreviewTurn.UNLESS_BUSY) },
                                "text request" to suspend { engine.core.request("previewRequest", asked, PreviewTurn.UNLESS_BUSY) },
                                "native request" to
                                    suspend { engine.core.requestToNative("previewRequest", asked, PreviewTurn.UNLESS_BUSY).close() },
                            ),
                    )
                require(drawn.getOrNull() == Presented.SHOWN) { "the frame that waited was answered $drawn once the exports had ended" }
            } finally {
                engine.shutDown()
            }
        },
        Case("an attach that does not wait, then a detach that waits, made in that order, leave no surface held") { context ->
            onEngine(context, GpuChoice.PREFERRED) { engine ->
                engine.request("run", compRequest(EXPORT_FRAMES))
                val surface = reader()
                // Each starts undispatched, as a call made from the caller's own coroutine does, so each has taken
                // its place in the SDK's turn before it first suspends, in the engine's call.
                coroutineScope {
                    launch(start = CoroutineStart.UNDISPATCHED) {
                        engine.attachPreview(surface.surface, PreviewAlpha.OPAQUE, PreviewTurn.UNLESS_BUSY)
                    }
                    launch(start = CoroutineStart.UNDISPATCHED) { engine.detachPreview() }
                }
                require(!engine.hasPreviewSurface()) { "the attach made first ran after the detach made after it" }
                surface.close()
            }
        },
        Case("with no job running, a preview call that does not wait answers as the call that waits") { context ->
            onEngine(context, GpuChoice.PREFERRED) { engine ->
                engine.request("run", compRequest(EXPORT_FRAMES))
                for (turn in PreviewTurn.entries) {
                    val surface = reader()
                    engine.attachPreview(surface.surface, PreviewAlpha.OPAQUE, turn)
                    require(engine.hasPreviewSurface(turn) && engine.holdsPreview(surface.surface)) { "$turn: the attach is not held" }
                    require(engine.presentShown(turn = turn) == Presented.SHOWN) { "$turn: the present showed no frame" }
                    engine.detachPreview(turn)
                    val empty = answeredGpu { engine.present(turn = turn) }
                    require(empty?.detail == "no surface") { "$turn: a present after the detach answered $empty" }
                    surface.close()
                }
            }
        },
    )
