// A preview call made while a long export runs: the call that does not wait is refused as busy while the
// export goes on, the call that waits is answered once it has ended, and with no job running the two answer
// alike. And a present after a resize always answers.

package io.github.christopherlinnett.craftbridge.effects

import android.graphics.SurfaceTexture
import android.opengl.EGL14
import android.opengl.EGLConfig
import android.opengl.GLES20
import android.os.Handler
import android.os.HandlerThread
import android.view.Surface
import io.github.christopherlinnett.craftbridge.core.BusyException
import io.github.christopherlinnett.craftbridge.core.GpuException
import io.github.christopherlinnett.craftbridge.ffi.core.GpuChoice
import io.github.christopherlinnett.craftbridge.ffi.core.Presented
import io.github.christopherlinnett.craftbridge.ffi.core.PreviewAlpha
import io.github.christopherlinnett.craftbridge.ffi.core.PreviewTurn
import kotlinx.coroutines.CompletableDeferred
import kotlinx.coroutines.CoroutineStart
import kotlinx.coroutines.async
import kotlinx.coroutines.coroutineScope
import kotlinx.coroutines.withTimeoutOrNull
import java.util.concurrent.CompletableFuture
import java.util.concurrent.TimeUnit

/** How many times the resize check resizes its surface and presents into it. */
private const val RESIZES = 200

/** How long one present after a resize may take to answer, in milliseconds. */
private const val PRESENT_BOUND_MILLIS = 5_000L

/** How long a preview call that does not wait may take to be refused while an export runs: far longer than the SDK
 * gives a call ahead of it and the engine's beat together. */
private const val REFUSED_WITHIN_MILLIS = 5_000L

/** The engine's words for a preview call that did not wait, made while an export runs. */
private const val BUSY = "the engine is running `export`, and this call asked not to wait behind it"

/**
 * A surface whose consumer takes every frame as it arrives, as a view's on screen does: a [SurfaceTexture] on a GL
 * context of its own, on a thread of its own, which updates its image at each frame. A consumer that takes no
 * frame, as [TextureSurface]'s, fills its queue, and the present that configures the surface again after a resize
 * then waits on the platform beyond any bound of the engine's. Its size is the consumer's, as a view's layout sets it.
 */
private class LiveSurface : AutoCloseable {
    private val thread = HandlerThread("live surface").apply { start() }
    private val handler = Handler(thread.looper)
    private val display = EGL14.eglGetDisplay(EGL14.EGL_DEFAULT_DISPLAY)
    private val config = onThread { chooseConfig() }
    private val context =
        onThread {
            EGL14.eglCreateContext(
                display,
                config,
                EGL14.EGL_NO_CONTEXT,
                intArrayOf(EGL14.EGL_CONTEXT_CLIENT_VERSION, 2, EGL14.EGL_NONE),
                0,
            )
        }
    private val pbuffer =
        onThread { EGL14.eglCreatePbufferSurface(display, config, intArrayOf(EGL14.EGL_WIDTH, 1, EGL14.EGL_HEIGHT, 1, EGL14.EGL_NONE), 0) }
    val texture =
        onThread {
            require(EGL14.eglMakeCurrent(display, pbuffer, pbuffer, context)) { "the consumer's GL context would not be made current" }
            val name = IntArray(1)
            GLES20.glGenTextures(1, name, 0)
            SurfaceTexture(name[0]).apply {
                setDefaultBufferSize(SURFACE_SIDE, SURFACE_SIDE)
                setOnFrameAvailableListener({ it.updateTexImage() }, handler)
            }
        }
    val surface = Surface(texture)

    private fun chooseConfig(): EGLConfig {
        val version = IntArray(2)
        require(EGL14.eglInitialize(display, version, 0, version, 1)) { "EGL would not start" }
        val attributes =
            intArrayOf(EGL14.EGL_RENDERABLE_TYPE, EGL14.EGL_OPENGL_ES2_BIT, EGL14.EGL_SURFACE_TYPE, EGL14.EGL_PBUFFER_BIT, EGL14.EGL_NONE)
        val configs = arrayOfNulls<EGLConfig>(1)
        val found = IntArray(1)
        require(
            EGL14.eglChooseConfig(display, attributes, 0, configs, 0, 1, found, 0) && found[0] == 1,
        ) { "no EGL config for the consumer" }
        return requireNotNull(configs[0])
    }

    private fun <T> onThread(work: () -> T): T {
        val done = CompletableFuture<T>()
        handler.post { done.complete(work()) }
        return done.get(WAIT_FOR_FRAME_MILLIS, TimeUnit.MILLISECONDS)
    }

    override fun close() {
        surface.release()
        onThread {
            texture.release()
            EGL14.eglMakeCurrent(display, EGL14.EGL_NO_SURFACE, EGL14.EGL_NO_SURFACE, EGL14.EGL_NO_CONTEXT)
            EGL14.eglDestroySurface(display, pbuffer)
            EGL14.eglDestroyContext(display, context)
        }
        thread.quitSafely()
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
        Case("a present after a resize answers within five seconds, $RESIZES times over") { context ->
            onEngine(context, GpuChoice.PREFERRED) { engine ->
                engine.request("run", compRequest(EXPORT_FRAMES))
                val resized = LiveSurface()
                engine.attachPreview(resized.surface)
                engine.present()
                repeat(RESIZES) { round ->
                    resized.texture.setDefaultBufferSize(if (round % 2 == 0) SURFACE_SIDE / 2 else SURFACE_SIDE, SURFACE_SIDE)
                    // The present that finds the new size, then the present that draws at it.
                    for (present in 1..2) {
                        val answered = withTimeoutOrNull(PRESENT_BOUND_MILLIS) { runCatching { engine.present() } }
                        require(
                            answered != null,
                        ) { "present $present after resize $round did not answer in ${PRESENT_BOUND_MILLIS / 1000} s" }
                        val refused = answered.exceptionOrNull()
                        require(refused == null || (refused is GpuException && refused.detail == RESIZED)) {
                            "present $present after resize $round answered $refused"
                        }
                    }
                }
                engine.detachPreview()
                resized.close()
            }
        },
    )
