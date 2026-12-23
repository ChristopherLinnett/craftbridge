// A preview call, or the request that prepares its frame, made while a long export runs: the call that does not wait is
// refused as busy while the export goes on, the call that waits is answered once it has ended, and with no job running
// the two answer alike.

package io.github.christopherlinnett.craftbridge.effects

import io.github.christopherlinnett.craftbridge.core.BusyException
import io.github.christopherlinnett.craftbridge.ffi.core.GpuChoice
import io.github.christopherlinnett.craftbridge.ffi.core.Presented
import io.github.christopherlinnett.craftbridge.ffi.core.PreviewAlpha
import io.github.christopherlinnett.craftbridge.ffi.core.PreviewTurn
import kotlinx.coroutines.CompletableDeferred
import kotlinx.coroutines.CoroutineStart
import kotlinx.coroutines.async
import kotlinx.coroutines.coroutineScope
import kotlinx.coroutines.launch
import kotlinx.coroutines.withTimeoutOrNull
import java.util.concurrent.Semaphore
import java.util.concurrent.TimeUnit

/** How long a preview call that does not wait may take to be refused while an export runs: far longer than the SDK
 * gives a call ahead of it and the engine's beat together. */
private const val REFUSED_WITHIN_MILLIS = 5_000L

/** The engine's words for a call that did not wait, made while an export runs. */
private const val BUSY = "the engine is running `export`, and this call asked not to wait behind it"

/** The longest a held report waits to be let go, so a check that failed leaves no engine held. */
private const val HELD_AT_MOST_SECONDS = 60L

/**
 * Holds a long job at its progress reports. The engine makes each from inside the job, so while one is held the job
 * neither moves on nor ends, and a call made of the engine is answered at the next one or after the job.
 */
private class HeldReports {
    /** Completes once the job is held at its first report. */
    val held = CompletableDeferred<Unit>()
    private val goes = Semaphore(0)

    fun hear() {
        held.complete(Unit)
        goes.tryAcquire(HELD_AT_MOST_SECONDS, TimeUnit.SECONDS)
    }

    /** Lets the report held go, so the job is held at its next. */
    fun letOneGo(): Unit = goes.release()

    /** Lets the job run on to its end. */
    fun letAllGo(): Unit = goes.release(Int.MAX_VALUE / 2)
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
            "a preview call that does not wait is refused busy during a long export, a hold check that waits ahead of it " +
                "included, and one that waits is answered after it",
        ) { context ->
            val output = exportInto(context, "kotlin-busy.png")
            removeExports(output, "kotlin-busy")
            onEngine(context, GpuChoice.PREFERRED) { engine ->
                engine.request("run", compRequest(CANCEL_FRAMES))
                val held = reader()
                engine.attachPreview(held.surface)
                val other = reader()
                val rendering = CompletableDeferred<Unit>()
                coroutineScope {
                    val export =
                        async {
                            runCatching {
                                engine.requestWithProgress("export", exportRequest(output)) { done, total, _ ->
                                    if (total > 0uL && done < total) rendering.complete(Unit)
                                }
                            }
                        }
                    require(withTimeoutOrNull(WAIT_FOR_RENDER) { rendering.await() } != null) { "the export never reported a frame drawn" }
                    val waiting = async { runCatching { engine.present() } }
                    // Started undispatched, the hold check that waits takes the SDK's turn before it waits behind
                    // the export, so the attach, detach and hold check below find it held.
                    val holding = async(start = CoroutineStart.UNDISPATCHED) { runCatching { engine.holdsPreview(held.surface) } }
                    val refusals =
                        listOf(
                            "present" to suspend { engine.present(turn = PreviewTurn.UNLESS_BUSY) },
                            "attach" to suspend { engine.attachPreview(other.surface, PreviewAlpha.OPAQUE, PreviewTurn.UNLESS_BUSY) },
                            "detach" to suspend { engine.detachPreview(PreviewTurn.UNLESS_BUSY) },
                            "hold check" to suspend { engine.holdsPreview(held.surface, PreviewAlpha.OPAQUE, PreviewTurn.UNLESS_BUSY) },
                        ).map { (call, made) ->
                            call to withTimeoutOrNull(REFUSED_WITHIN_MILLIS) { runCatching { made() } }
                        }
                    // Each refusal came back while the export was still drawing, and the calls that wait had no
                    // answer by then: they wait behind the export, which the refusals did not.
                    val drawing = export.isActive
                    val unanswered = waiting.isActive && holding.isActive
                    export.cancel()
                    for ((call, answered) in refusals) {
                        val refused = answered?.exceptionOrNull()
                        require(refused is BusyException && refused.detail == BUSY) {
                            "a $call that does not wait was answered ${answered ?: "nothing within ${REFUSED_WITHIN_MILLIS / 1000} s"}"
                        }
                    }
                    require(drawing && unanswered) { "the export still drawing: $drawing; the calls that wait unanswered: $unanswered" }
                    require(waiting.await().isSuccess) { "the present that waited was answered ${waiting.await()} once the export ended" }
                    require(holding.await().getOrNull() == true) { "the hold check that waited was answered ${holding.await()}" }
                }
                require(engine.holdsPreview(held.surface)) { "a refused attach or detach let the surface the engine held go" }
                held.close()
                other.close()
            }
            removeExports(output, "kotlin-busy")
        },
        Case(
            "a preview's frame that does not wait is refused busy at its request while a long job is held, whichever door asks it, " +
                "and one that waits is drawn once the job has ended",
        ) { context ->
            val output = exportInto(context, "kotlin-frame.png")
            removeExports(output, "kotlin-frame")
            val engine = EffectsEngine.start(context, gpu = GpuChoice.PREFERRED)
            try {
                engine.core.request("run", compRequest(EXPORT_FRAMES))
                val reports = HeldReports()
                coroutineScope {
                    val export =
                        async {
                            runCatching { engine.core.requestWithProgress("export", exportRequest(output)) { _, _, _ -> reports.hear() } }
                        }
                    require(withTimeoutOrNull(WAIT_FOR_RENDER) { reports.held.await() } != null) { "the export never made a report" }
                    // Each starts undispatched, so its first call is in the engine's hands before the job is let go to
                    // its next report, which is where the engine answers the ones that do not wait.
                    val waiting = async(start = CoroutineStart.UNDISPATCHED) { runCatching { engine.showAFrame(PreviewTurn.IN_ORDER) } }
                    val asked = """{"width":64,"height":64}"""
                    val refusals =
                        listOf(
                            "frame" to suspend { engine.showAFrame(PreviewTurn.UNLESS_BUSY) },
                            "text request" to suspend { engine.core.request("previewRequest", asked, PreviewTurn.UNLESS_BUSY) },
                            "native request" to
                                suspend { engine.core.requestToNative("previewRequest", asked, PreviewTurn.UNLESS_BUSY).close() },
                        ).map { (call, made) -> call to async(start = CoroutineStart.UNDISPATCHED) { runCatching { made() } } }
                    reports.letOneGo()
                    val answers = refusals.map { (call, made) -> call to withTimeoutOrNull(REFUSED_WITHIN_MILLIS) { made.await() } }
                    // The job is held at that next report, so it has not ended, and what waits for it has no answer.
                    val held = export.isActive && waiting.isActive
                    reports.letAllGo()
                    for ((call, answered) in answers) {
                        val refused = answered?.exceptionOrNull()
                        require(refused is BusyException && refused.detail == BUSY) {
                            "a $call that does not wait was answered ${answered ?: "nothing within ${REFUSED_WITHIN_MILLIS / 1000} s"}"
                        }
                    }
                    require(held) { "the export, or the frame that waits, was answered while the export was held" }
                    require(export.await().isSuccess) { "the export let go was answered ${export.await()}" }
                    val drawn = waiting.await()
                    require(drawn.getOrNull() == Presented.SHOWN) { "the frame that waited was answered $drawn once the export had ended" }
                }
            } finally {
                engine.shutDown()
            }
            removeExports(output, "kotlin-frame")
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
