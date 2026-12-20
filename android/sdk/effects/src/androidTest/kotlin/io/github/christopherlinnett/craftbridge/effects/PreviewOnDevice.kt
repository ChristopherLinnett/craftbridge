// The preview into a real Surface: the engine draws on it, loses it when the app abandons it, is given
// another after the GPU was given up and asked for again, and answers every present after a resize
// within its bound, whether the surface's consumer takes its frames or not.

package io.github.christopherlinnett.craftbridge.effects

import android.content.Context
import android.graphics.PixelFormat
import android.graphics.SurfaceTexture
import android.media.Image
import android.media.ImageReader
import android.opengl.EGL14
import android.opengl.EGLConfig
import android.opengl.EGLContext
import android.opengl.EGLSurface
import android.opengl.GLES20
import android.os.Handler
import android.os.HandlerThread
import android.os.SystemClock
import android.view.Surface
import io.github.christopherlinnett.craftbridge.core.Engine
import io.github.christopherlinnett.craftbridge.core.GpuException
import io.github.christopherlinnett.craftbridge.core.InvalidParamsException
import io.github.christopherlinnett.craftbridge.ffi.core.CraftException
import io.github.christopherlinnett.craftbridge.ffi.core.GpuChoice
import io.github.christopherlinnett.craftbridge.ffi.core.GpuRefusal
import io.github.christopherlinnett.craftbridge.ffi.core.Presented
import io.github.christopherlinnett.craftbridge.ffi.core.PreviewAlpha
import io.github.christopherlinnett.craftbridge.ffi.core.windowAddress
import kotlinx.coroutines.withTimeoutOrNull
import java.util.concurrent.CompletableFuture
import java.util.concurrent.TimeUnit

/** The side of the square surfaces the checks preview into, in pixels. */
internal const val SURFACE_SIDE = 64

/** How many presents on an abandoned surface a check makes before it calls the loss unreported. */
private const val PRESENTS_TO_FIND_A_LOSS = 10

/** How long a check waits for a frame it presented to arrive at the surface's reader. */
internal const val WAIT_FOR_FRAME_MILLIS = 30_000L

/** How many frames a check presents into a queue it has filled before it calls the skip unreported. */
private const val PRESENTS_TO_FILL_A_QUEUE = 8

/** How many of the first window ids a check asks the address of: far more than the checks of one run hand out. */
private const val WINDOW_IDS_ASKED = 4096L

/** What a present answers the first time it finds its surface a new size, in the core's words. */
internal const val RESIZED = "the preview surface changed size or format; it is configured again, so the next frame draws"

/** How many times a resize check resizes its surface and presents into it. */
private const val RESIZES = 200

/**
 * How long a present of a resize check may take to answer, in milliseconds: the engine's own second, the most a present
 * waits on the platform at a step, and a second more for the call's own work on an emulator that shares its machine.
 */
private const val PRESENT_LIMIT_MILLIS = 2_000L

/** The presents of a resize check's round, in order: the one that finds the new size, then the one that draws at it. */
private val ROUND_PRESENTS = listOf("finds the new size", "draws at it")

/** A comp that is one flat red, so the pixel in the middle of any drawing of it is known. */
private const val RED_COMP =
    """{"steps":[
        {"command":"comp.new","params":{"name":"Red","width":$SURFACE_SIDE,"height":$SURFACE_SIDE,"duration":1,"frameRate":30}},
        {"command":"layer.newSolid","params":{"comp":1,"name":"Bg","color":"#ff0000"}}
    ]}"""

/** The pixel red and opaque makes, as an `RGBA_8888` buffer holds it. */
private val OPAQUE_RED = listOf(255, 0, 0, 255)

/** A comp half red over nothing, twice as wide as it is tall: into a square surface it is letterboxed,
 * its middle the half red and its corners the bars — every pixel an ask about alpha tells apart. */
private const val HALF_RED_COMP =
    """{"steps":[
        {"command":"comp.new","params":{"name":"Half red","width":${SURFACE_SIDE * 2},"height":$SURFACE_SIDE,"duration":1,"frameRate":30}},
        {"command":"layer.newSolid","params":{"comp":1,"name":"Half","color":"#ff0000"}},
        {"command":"prop.set","params":{"layer":"Half","path":"transform/opacity","value":50}}
    ]}"""

/** The half red once the preview has carried it — straight (255, 0, 0, 128) premultiplied — as a frame
 * reaching a window that composites alpha itself must read. */
private val CARRIED_HALF_RED = listOf(128, 0, 0, 128)

/** The same half red once the preview has written it over black: its colour, opaque. */
private val HALF_RED_OVER_BLACK = listOf(128, 0, 0, 255)

/** A bar of a letterboxed frame, transparent where the preview carries alpha… */
private val CARRIED_NOTHING = listOf(0, 0, 0, 0)

/** …and opaque black where it does not. */
private val BLACK_BAR = listOf(0, 0, 0, 255)

/**
 * A surface an app could hand over, with its consumer in hand: an image reader is the platform's own
 * stand-in for a view's surface, whose buffers the check can read, and which the check abandons by
 * closing it, as an app does when its view goes away. It is [side] pixels square.
 */
internal fun reader(side: Int = SURFACE_SIDE): ImageReader = ImageReader.newInstance(side, side, PixelFormat.RGBA_8888, 3)

/**
 * A surface whose consumer is a [SurfaceTexture] the check holds: the platform's stand-in for a
 * `TextureView`'s, whose size the consumer sets and changes, and which the check abandons by releasing it.
 * A consumer that [takes] its frames takes each as it arrives, as a view's on screen does; one that takes
 * none fills its queue, as a view's off screen does.
 */
internal class TextureSurface(
    takes: Boolean = false,
) {
    val texture = SurfaceTexture(false).apply { setDefaultBufferSize(SURFACE_SIDE, SURFACE_SIDE) }
    val surface = Surface(texture)
    private val taker = if (takes) FrameTaker(texture) else null

    fun close() {
        surface.release()
        taker?.close()
        texture.release()
    }
}

/**
 * Takes every frame that reaches [texture], as a view's compositor on screen does: on a thread and a GL context
 * of its own, which the texture is attached to, it latches each frame as it arrives, and so gives the frame
 * before it back to the queue.
 */
private class FrameTaker(
    private val texture: SurfaceTexture,
) {
    private val thread = HandlerThread("frame taker").apply { start() }
    private val handler = Handler(thread.looper)
    private val display = EGL14.eglGetDisplay(EGL14.EGL_DEFAULT_DISPLAY)

    /**
     * Whether the texture is attached, read and written on the taker's thread only: a frame whose word arrives
     * after the detach is left alone.
     */
    private var attached = false
    private val gl: Pair<EGLContext, EGLSurface> = onThread { attach() }

    private fun attach(): Pair<EGLContext, EGLSurface> {
        val version = IntArray(2)
        require(EGL14.eglInitialize(display, version, 0, version, 1)) { "EGL would not start for the frame taker" }
        val wanted =
            intArrayOf(EGL14.EGL_RENDERABLE_TYPE, EGL14.EGL_OPENGL_ES2_BIT, EGL14.EGL_SURFACE_TYPE, EGL14.EGL_PBUFFER_BIT, EGL14.EGL_NONE)
        val configs = arrayOfNulls<EGLConfig>(1)
        val found = IntArray(1)
        require(EGL14.eglChooseConfig(display, wanted, 0, configs, 0, 1, found, 0) && found[0] == 1) { "no EGL config for the frame taker" }
        val config = requireNotNull(configs[0]) { "EGL chose no config for the frame taker" }
        val clientVersion = intArrayOf(EGL14.EGL_CONTEXT_CLIENT_VERSION, 2, EGL14.EGL_NONE)
        val context = EGL14.eglCreateContext(display, config, EGL14.EGL_NO_CONTEXT, clientVersion, 0)
        val pbuffer = EGL14.eglCreatePbufferSurface(display, config, intArrayOf(EGL14.EGL_WIDTH, 1, EGL14.EGL_HEIGHT, 1, EGL14.EGL_NONE), 0)
        require(EGL14.eglMakeCurrent(display, pbuffer, pbuffer, context)) { "the frame taker's GL context would not be made current" }
        val name = IntArray(1)
        GLES20.glGenTextures(1, name, 0)
        texture.attachToGLContext(name[0])
        attached = true
        texture.setOnFrameAvailableListener({ if (attached) it.updateTexImage() }, handler)
        return context to pbuffer
    }

    fun close() {
        onThread {
            attached = false
            texture.setOnFrameAvailableListener(null)
            texture.detachFromGLContext()
            EGL14.eglMakeCurrent(display, EGL14.EGL_NO_SURFACE, EGL14.EGL_NO_SURFACE, EGL14.EGL_NO_CONTEXT)
            EGL14.eglDestroySurface(display, gl.second)
            EGL14.eglDestroyContext(display, gl.first)
        }
        thread.quitSafely()
    }

    /** Runs [work] on the taker's thread, where its GL context is current, and answers what it answered or threw. */
    private fun <T> onThread(work: () -> T): T {
        val done = CompletableFuture<T>()
        handler.post { runCatching(work).fold(done::complete, done::completeExceptionally) }
        return done.get(WAIT_FOR_FRAME_MILLIS, TimeUnit.MILLISECONDS)
    }
}

/** The pixel of the next buffer a presented frame left at [reader] at ([x], [y]), waiting for it to arrive. */
internal fun pixelAt(
    reader: ImageReader,
    x: Int,
    y: Int,
): List<Int> {
    val until = SystemClock.elapsedRealtime() + WAIT_FOR_FRAME_MILLIS
    while (SystemClock.elapsedRealtime() < until) {
        reader.acquireNextImage()?.use { image ->
            val plane = image.planes.first()
            val at = y * plane.rowStride + x * 4
            return List(4) { plane.buffer.get(at + it).toInt() and 0xFF }
        }
        Thread.sleep(50)
    }
    error("no frame reached the surface in ${WAIT_FOR_FRAME_MILLIS / 1000} seconds")
}

/** The middle pixel of the next buffer a presented frame left at [reader], waiting for it to arrive. */
internal fun middlePixel(reader: ImageReader): List<Int> = pixelAt(reader, SURFACE_SIDE / 2, SURFACE_SIDE / 2)

/** Present until a frame is drawn, then confirm it is the comp's red at the middle of [reader]'s surface. */
private suspend fun Engine.drawsRedOn(reader: ImageReader) {
    present()
    val pixel = middlePixel(reader)
    require(pixel == OPAQUE_RED) { "the frame drawn on the surface has $pixel in the middle, not opaque red" }
}

/** What a call that must answer [GpuException] answered, which is its failure or the word that it succeeded.
 * A failure of any other kind ends the check as itself: a helper that read it as no answer would hide it
 * from every check that asked through it. */
internal suspend fun answeredGpu(call: suspend () -> Unit): GpuException? =
    try {
        call()
        null
    } catch (gpu: GpuException) {
        gpu
    }

/** The engine on the device's GPU with the red comp made, which every preview check starts from. */
private suspend fun previewing(
    context: Context,
    check: suspend (Engine) -> Unit,
) = onEngine(context, GpuChoice.PREFERRED) { engine ->
    engine.request("run", RED_COMP)
    check(engine)
}

/**
 * Present [PRESENTS_TO_FILL_A_QUEUE] frames with [present], taking back every buffer a shown frame leaves
 * at [reader] as it goes: the check holding the queue's own buffers is a real engine finding no buffer free
 * to show a frame on, which skips the frames after it without a swapchain of the check's scripted under
 * it. What each present answered, in order, and the buffers the check still holds — closing them is how the
 * surface shows a frame again.
 */
private suspend fun <A> holdTheQueueOf(
    reader: ImageReader,
    present: suspend () -> A,
): Pair<List<A>, List<Image>> {
    val answers = mutableListOf<A>()
    val held = mutableListOf<Image>()
    repeat(PRESENTS_TO_FILL_A_QUEUE) {
        answers += present()
        runCatching { reader.acquireNextImage() }.getOrNull()?.let { held += it }
    }
    return answers to held
}

internal val previewChecks: List<Case> =
    listOf(
        Case("a preview is drawn into the app's Surface, and detaching it ends the preview with the session kept") { context ->
            previewing(context) { engine ->
                val surface = reader()
                engine.attachPreview(surface.surface)
                engine.drawsRedOn(surface)
                engine.detachPreview()
                require(answeredGpu { engine.present() } != null) { "a present after the detach was not refused as `Gpu`" }
                surface.close()
            }
        },
        Case("a present answers a frame the surface showed shown, and a frame its queue could not take skipped") { context ->
            previewing(context) { engine ->
                val drawn = reader()
                engine.attachPreview(drawn.surface)
                // The reader is the screen here: the frame it caught is a frame that was shown, and the
                // answer beside it is the surface's answer for that frame, not one the call made up for it.
                require(engine.presentShown() == Presented.SHOWN) { "the present of a frame that reached the surface did not answer shown" }
                require(middlePixel(drawn) == OPAQUE_RED) { "the frame that answered shown brought no red to the surface" }
                // Every buffer of the queue in the check's hand: a present then has no screen to show its
                // frame on, and the acquire of it waits out the engine's own bound — a frame skipped on the
                // engine's own word, with no swapchain of the check's scripted under it.
                val (answers, held) = holdTheQueueOf(drawn) { engine.presentShown() }
                val aFrameSkipped = Presented.SKIPPED in answers
                require(aFrameSkipped) { "no present of a frame the queue could not take answered skipped; they answered $answers" }
                held.forEach { it.close() }
                // The answer follows the surface and not the last frame it was given: with a buffer free
                // again the next frame is shown, and is answered so.
                require(engine.presentShown() == Presented.SHOWN) { "the surface showed no frame again after its buffers went back" }
                drawn.close()
            }
        },
        Case("the present that answers nothing answers as it did, for a frame shown and for one skipped") { context ->
            previewing(context) { engine ->
                val drawn = reader()
                engine.attachPreview(drawn.surface)
                engine.present()
                require(middlePixel(drawn) == OPAQUE_RED) { "the present that answers nothing drew no frame" }
                val (_, held) = holdTheQueueOf(drawn) { engine.present() }
                // Every one of those frames answered nothing, as it always did. The new call is how a check
                // sees that the queue had none of its buffers free for them: the call that asks nothing of
                // its frame has no answer to give, and no failure either, which is what it always answered.
                require(engine.presentShown() == Presented.SKIPPED) { "the queue took no frame, so no present here was one that skipped" }
                // The old call runs bare: its ordinary return is the nothing it has always answered, and a
                // failure of any kind — `Gpu` or not — ends the check as itself rather than passing for it.
                engine.present()
                held.forEach { it.close() }
            }
        },
        Case("a Surface the app has already released is refused as no window to preview on") { context ->
            previewing(context) { engine ->
                val surface = reader()
                val released = surface.surface
                surface.close()
                released.release()
                val refused = runCatching { engine.attachPreview(released) }.exceptionOrNull()
                require(refused is InvalidParamsException) { "a released surface was answered $refused, not refused as no window" }
                require(refused.detail == "the surface is not a live window to preview on") { "the refusal reads ${refused.detail}" }
            }
        },
        Case("a Surface the app abandons answers SURFACE_LOST with the session kept, and the app attaches another") { context ->
            previewing(context) { engine ->
                val abandoned = reader()
                engine.attachPreview(abandoned.surface)
                engine.drawsRedOn(abandoned)
                abandoned.close()
                // The platform reports the loss on a present that finds it; every present after that
                // answers the same until the app attaches a surface that lives.
                var lost: GpuException? = null
                repeat(PRESENTS_TO_FIND_A_LOSS) { if (lost == null) lost = answeredGpu { engine.present() } }
                require(lost != null) { "$PRESENTS_TO_FIND_A_LOSS presents on an abandoned surface were never refused as `Gpu`" }
                require(lost.reason == GpuRefusal.SURFACE_LOST) { "the abandoned surface's refusal reads ${lost.reason}" }
                val after = answeredGpu { engine.present() }
                require(after?.reason == GpuRefusal.SURFACE_LOST) { "a present after the loss was answered ${after?.reason}" }
                require(engine.request("info").contains("activeComp")) { "the session did not answer after the surface was lost" }
                val replacement = reader()
                engine.attachPreview(replacement.surface)
                engine.drawsRedOn(replacement)
                engine.detachPreview()
                replacement.close()
            }
        },
        Case("the GPU given up drops the surface, a present answers NO_DEVICE, then NO_SURFACE once the GPU is back") { context ->
            previewing(context) { engine ->
                val first = reader()
                engine.attachPreview(first.surface)
                engine.drawsRedOn(first)
                engine.suspendGpu()
                val given = answeredGpu { engine.present() }
                require(given?.reason == GpuRefusal.NO_DEVICE) { "a present after the GPU was given up was answered ${given?.reason}" }
                val note = engine.resumeGpu()
                require(note == null) { "the device was not taken again: $note" }
                val back = answeredGpu { engine.present() }
                require(back?.reason == GpuRefusal.NO_SURFACE) { "a present with the GPU back and no surface was answered ${back?.reason}" }
                first.close()
                val second = reader()
                engine.attachPreview(second.surface)
                engine.drawsRedOn(second)
                engine.detachPreview()
                second.close()
            }
        },
        Case("a Surface whose consumer is gone before it is attached is refused as Gpu, and the app attaches another") { context ->
            previewing(context) { engine ->
                val gone = TextureSurface()
                gone.texture.release()
                val refused = runCatching { engine.attachPreview(gone.surface) }.exceptionOrNull()
                require(refused is GpuException) { "a Surface with no consumer was answered $refused, not refused as `Gpu`" }
                require(refused.detail.startsWith("the window cannot become a preview surface: ")) { "the refusal reads ${refused.detail}" }
                require(refused.reason == GpuRefusal.SURFACE_REFUSED) { "the refusal's reason is ${refused.reason}" }
                gone.close()
                require(engine.request("info").contains("activeComp")) { "the session did not answer after the refusal" }
                val live = reader()
                engine.attachPreview(live.surface)
                engine.drawsRedOn(live)
                engine.detachPreview()
                live.close()
            }
        },
        Case("a Surface its consumer resizes is configured again: one present answers SURFACE_CHANGED, and the next is drawn") { context ->
            previewing(context) { engine ->
                val resized = TextureSurface()
                engine.attachPreview(resized.surface)
                engine.present()
                resized.texture.setDefaultBufferSize(SURFACE_SIDE / 2, SURFACE_SIDE)
                val outdated = answeredGpu { engine.present() }
                require(outdated?.detail == RESIZED) {
                    "the first present after the resize answered ${outdated?.detail}, not that it was resized"
                }
                require(outdated.reason == GpuRefusal.SURFACE_CHANGED) { "the resize's refusal reads ${outdated.reason}" }
                engine.present()
                engine.detachPreview()
                resized.close()
            }
        },
        Case(
            "into a consumer that takes no frame, every present after a resize answers within the engine's bound, $RESIZES times over",
        ) { context ->
            val rounds = resizeRoundsInto(context, takes = false)
            val answers = listOf(Presented.SHOWN.name, Presented.SKIPPED.name, GpuRefusal.SURFACE_CHANGED.name)
            val strays = rounds.flatten().filter { it !in answers }
            require(strays.isEmpty()) { "${strays.size} presents answered neither shown, skipped nor resized, the first ${strays.first()}" }
            // A configure the platform held past the bound is a present that found the new size and skipped its frame:
            // without one, the consumer never held the platform back, and the rounds proved nothing of the bound.
            require(rounds.any { it.first() == Presented.SKIPPED.name }) {
                "no present that found a new size waited out the engine's bound, so the consumer never held a configure back"
            }
        },
        Case(
            "into a consumer that takes every frame, the presents after a resize answer as they always have, $RESIZES times over",
        ) { context ->
            val rounds = resizeRoundsInto(context, takes = true)
            val drawn = listOf(GpuRefusal.SURFACE_CHANGED.name, Presented.SHOWN.name)
            val other = rounds.withIndex().filter { (_, answers) -> answers != drawn }
            require(other.isEmpty()) {
                "${other.size} rounds answered other than $drawn, round ${other.first().index} with ${other.first().value}"
            }
        },
        Case("an attach on an engine started on the CPU answers NO_DEVICE") { context ->
            onEngine(context, GpuChoice.CPU_ONLY) { engine ->
                val surface = reader()
                val refused = answeredGpu { engine.attachPreview(surface.surface) }
                require(refused?.reason == GpuRefusal.NO_DEVICE) { "an attach with no device was answered ${refused?.reason}" }
                surface.close()
            }
        },
        Case("an id that names no window answers NotFound and never a crash, and no preview leaves a window under an id") { context ->
            previewing(context) { engine ->
                val surface = reader()
                engine.attachPreview(surface.surface)
                require(engine.holdsPreview(surface.surface)) { "the engine does not report the surface it attached" }
                engine.detachPreview()
                surface.close()
                // The attach took its window out of the table and the hold check gave its own id back, so
                // every id the run handed out, and any that never was, names no window now.
                val named =
                    (listOf(0L, -1L, Long.MIN_VALUE, Long.MAX_VALUE) + (1L..WINDOW_IDS_ASKED)).filter { id ->
                        val answer = runCatching { windowAddress(id) }
                        require(answer.isSuccess || answer.exceptionOrNull() is CraftException.NotFound) {
                            "the address of window id $id was answered ${answer.exceptionOrNull()}, not NotFound"
                        }
                        answer.isSuccess
                    }
                require(
                    named.isEmpty(),
                ) { "${named.size} ids, ${named.take(3)} first, still name a window the engine and the app have both let go" }
            }
        },
        Case("the engine reports the preview surface it holds, from its attach until its detach, or the GPU's going") { context ->
            previewing(context) { engine ->
                require(!engine.hasPreviewSurface()) { "the engine reports holding a surface before one is attached" }
                val surface = reader()
                engine.attachPreview(surface.surface)
                require(engine.hasPreviewSurface()) { "the engine does not report the surface it attached" }
                engine.suspendGpu()
                require(!engine.hasPreviewSurface()) { "the engine still reports the surface the GPU took with it" }
                engine.resumeGpu()
                require(!engine.hasPreviewSurface()) { "the device came back, and no surface came back with it" }
                engine.attachPreview(surface.surface)
                require(engine.hasPreviewSurface()) { "the second attach is held as the first was" }
                engine.detachPreview()
                require(!engine.hasPreviewSurface()) { "the detach gave the surface up, and the report says so" }
                surface.close()
            }
        },
        Case("an attach asked to carry the alpha shows the frame's alpha over transparent bars; the default, over black") { context ->
            onEngine(context, GpuChoice.PREFERRED) { engine ->
                engine.request("run", HALF_RED_COMP)
                val asked = reader()
                engine.attachPreview(asked.surface, PreviewAlpha.PREMULTIPLIED)
                engine.present()
                val carried = middlePixel(asked)
                require(carried == CARRIED_HALF_RED) {
                    "the half red of a surface attached to carry alpha reads $carried in the middle, not $CARRIED_HALF_RED"
                }
                engine.present()
                val bar = pixelAt(asked, 0, 0)
                require(bar == CARRIED_NOTHING) {
                    "the bar of a surface attached to carry alpha reads $bar at the corner, not $CARRIED_NOTHING"
                }
                engine.detachPreview()
                asked.close()
                // Another surface, attached without the ask: the same half red over black, in an opaque bar.
                val quiet = reader()
                engine.attachPreview(quiet.surface)
                engine.present()
                val written = middlePixel(quiet)
                require(written == HALF_RED_OVER_BLACK) {
                    "the half red of a surface attached without an ask reads $written in the middle, not $HALF_RED_OVER_BLACK"
                }
                engine.present()
                val black = pixelAt(quiet, 0, 0)
                require(black == BLACK_BAR) {
                    "the bar of a surface attached without an ask reads $black at the corner, not $BLACK_BAR"
                }
                engine.detachPreview()
                quiet.close()
            }
        },
        Case("a surface attached with an ask is held under that ask, and the comp's preview attaches it again at the default") { context ->
            val engine = EffectsEngine.start(context, gpu = GpuChoice.PREFERRED)
            try {
                engine.core.request("run", HALF_RED_COMP)
                val surface = reader()
                engine.core.attachPreview(surface.surface, PreviewAlpha.PREMULTIPLIED)
                require(!engine.core.holdsPreview(surface.surface)) {
                    "a surface attached to carry alpha answers held under the default it did not ask"
                }
                require(engine.core.holdsPreview(surface.surface, PreviewAlpha.PREMULTIPLIED)) {
                    "the engine does not report the surface under the ask its attach made"
                }
                // The comp's preview asks whether the engine previews into the surface the default way,
                // finds it does not, and attaches it again as an attach that asks nothing: the half red
                // reaches the window over black now, whatever it read through the ask.
                engine.preview(surface.surface)
                val rewritten = middlePixel(surface)
                require(rewritten == HALF_RED_OVER_BLACK) {
                    "the preview of the comp left $rewritten in the middle, so it did not re-attach the surface at the default"
                }
                require(engine.core.holdsPreview(surface.surface)) {
                    "the attach the comp's preview made is not held under the default"
                }
                require(!engine.core.holdsPreview(surface.surface, PreviewAlpha.PREMULTIPLIED)) {
                    "the surface is still held under the ask the preview's attach replaced"
                }
                surface.close()
            } finally {
                engine.shutDown()
            }
        },
        Case(
            "the alpha an attach asked for is forgotten with that attach: at the window's next attach, at a detach, and when the GPU goes",
        ) { context ->
            val engine = EffectsEngine.start(context, gpu = GpuChoice.PREFERRED)
            try {
                engine.core.request("run", HALF_RED_COMP)
                val surface = reader()
                // The other way round: held the default way, then attached again with the ask. It is the
                // one window at the one address both times, so only the ask tells the two attaches apart.
                engine.core.attachPreview(surface.surface)
                engine.core.heldOnly(surface.surface, PreviewAlpha.OPAQUE, "after the attach that asked nothing")
                engine.core.attachPreview(surface.surface, PreviewAlpha.PREMULTIPLIED)
                engine.core.heldOnly(surface.surface, PreviewAlpha.PREMULTIPLIED, "after the same window was attached again with the ask")
                engine.core.draws(surface, CARRIED_HALF_RED, "the window attached again with the ask")
                // A detach forgets the window and its ask together: the window stands where it stood, and
                // is held under neither, so the comp's preview attaches it the default way.
                engine.core.detachPreview()
                engine.core.heldOnly(surface.surface, null, "after the detach")
                engine.preview(surface.surface)
                surface.shows(HALF_RED_OVER_BLACK, "the comp's preview after the detach of a window attached with the ask")
                engine.core.heldOnly(surface.surface, PreviewAlpha.OPAQUE, "after the comp's preview attached the detached window")
                // The GPU's going takes the surface and leaves the window, its address and its ask as they
                // were remembered: neither ask holds it then, nor once the device is back, until an attach.
                engine.core.attachPreview(surface.surface, PreviewAlpha.PREMULTIPLIED)
                engine.core.suspendGpu()
                engine.core.heldOnly(surface.surface, null, "with the GPU given up")
                val note = engine.core.resumeGpu()
                require(note == null) { "the device was not taken again: $note" }
                engine.core.heldOnly(surface.surface, null, "with the GPU back and nothing attached")
                engine.preview(surface.surface)
                surface.shows(HALF_RED_OVER_BLACK, "the comp's preview after the GPU took a window attached with the ask")
                engine.core.heldOnly(surface.surface, PreviewAlpha.OPAQUE, "after the comp's preview attached the window the GPU took")
                // A surface destroyed and another made in its place: wherever its window stands, it is
                // attached as its own attach asks, and the ask of the one before it holds nothing.
                engine.core.attachPreview(surface.surface, PreviewAlpha.PREMULTIPLIED)
                engine.core.detachPreview()
                surface.close()
                val next = reader()
                engine.core.heldOnly(next.surface, null, "before a surface made after another was destroyed is attached")
                engine.core.attachPreview(next.surface)
                engine.core.heldOnly(next.surface, PreviewAlpha.OPAQUE, "after the attach of a surface made after another was destroyed")
                engine.core.draws(next, HALF_RED_OVER_BLACK, "the surface made after another was destroyed")
                engine.core.detachPreview()
                next.close()
            } finally {
                engine.shutDown()
            }
        },
    )

/**
 * What the presents of [RESIZES] rounds answered, as [resizeRounds] gives them, on a fresh engine previewing into a
 * [TextureSurface] whose consumer [takes] its frames or takes none.
 */
private suspend fun resizeRoundsInto(
    context: Context,
    takes: Boolean,
): List<List<String>> {
    lateinit var rounds: List<List<String>>
    previewing(context) { engine ->
        val consumer = TextureSurface(takes)
        try {
            engine.attachPreview(consumer.surface)
            rounds = engine.resizeRounds(consumer.texture)
            engine.detachPreview()
        } finally {
            // Released before the engine ends, so a configure the platform still holds is let go, and the
            // engine's end waits on nothing the check left.
            consumer.close()
        }
    }
    return rounds
}

/**
 * What each present answered in [RESIZES] rounds of resizing [consumer] and presenting once for each of [ROUND_PRESENTS]:
 * the [Presented] it answered by name, or the name of the [GpuRefusal] of the [GpuException] it threw. A present that
 * does not answer within [PRESENT_LIMIT_MILLIS] fails the check, and the slowest answer is said.
 */
private suspend fun Engine.resizeRounds(consumer: SurfaceTexture): List<List<String>> {
    var slowest = 0L
    val rounds =
        List(RESIZES) { round ->
            consumer.setDefaultBufferSize(if (round % 2 == 0) SURFACE_SIDE / 2 else SURFACE_SIDE, SURFACE_SIDE)
            ROUND_PRESENTS.map { present ->
                val asked = SystemClock.elapsedRealtime()
                val answer =
                    withTimeoutOrNull(PRESENT_LIMIT_MILLIS) {
                        try {
                            presentShown().name
                        } catch (refused: GpuException) {
                            refused.reason?.name ?: refused.detail
                        }
                    }
                requireNotNull(answer) { "the present that $present after resize $round did not answer in $PRESENT_LIMIT_MILLIS ms" }
                slowest = maxOf(slowest, SystemClock.elapsedRealtime() - asked)
                answer
            }
        }
    say("${rounds.flatten().groupingBy { it }.eachCount()}; the slowest present answered in $slowest ms")
    return rounds
}

/** Confirms the engine previews into [surface] under [held] and under no other alpha, or under none when [held] is null. */
private suspend fun Engine.heldOnly(
    surface: Surface,
    held: PreviewAlpha?,
    whenAsked: String,
) {
    val under = held ?: "no alpha"
    for (alpha in PreviewAlpha.entries) {
        val answered = holdsPreview(surface, alpha)
        require(answered == (alpha == held)) { "$whenAsked the surface answers $answered for $alpha, and it is held under $under" }
    }
    val quiet = holdsPreview(surface)
    require(quiet == (held == PreviewAlpha.OPAQUE)) { "$whenAsked the surface answers $quiet with no alpha named, held under $under" }
}

/** Confirms the frame a preview just drew reached [this] reader's surface with [pixel] in its middle. */
private fun ImageReader.shows(
    pixel: List<Int>,
    what: String,
) {
    val middle = middlePixel(this)
    require(middle == pixel) { "$what left $middle in the middle, not $pixel" }
}

/** Presents one frame and confirms it reached [reader]'s surface with [pixel] in its middle. */
private suspend fun Engine.draws(
    reader: ImageReader,
    pixel: List<Int>,
    what: String,
) {
    present()
    reader.shows(pixel, what)
}
