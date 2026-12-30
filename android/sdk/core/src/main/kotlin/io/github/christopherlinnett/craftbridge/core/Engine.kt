// The engine's calls as coroutines: progress to a lambda, and a cancel the engine obeys.

package io.github.christopherlinnett.craftbridge.core

import android.graphics.Bitmap
import android.hardware.HardwareBuffer
import android.view.Surface
import io.github.christopherlinnett.craftbridge.ffi.core.FrameBytes
import io.github.christopherlinnett.craftbridge.ffi.core.NativeReply
import io.github.christopherlinnett.craftbridge.ffi.core.PixelFormat
import io.github.christopherlinnett.craftbridge.ffi.core.Presented
import io.github.christopherlinnett.craftbridge.ffi.core.PreviewAlpha
import io.github.christopherlinnett.craftbridge.ffi.core.PreviewTurn
import io.github.christopherlinnett.craftbridge.ffi.core.Recovery
import io.github.christopherlinnett.craftbridge.ffi.core.SlotClaim
import io.github.christopherlinnett.craftbridge.ffi.core.setDeviceCodecs
import io.github.christopherlinnett.craftbridge.ffi.core.windowAddress
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.CoroutineStart
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.NonCancellable
import kotlinx.coroutines.async
import kotlinx.coroutines.awaitCancellation
import kotlinx.coroutines.cancelAndJoin
import kotlinx.coroutines.coroutineScope
import kotlinx.coroutines.currentCoroutineContext
import kotlinx.coroutines.isActive
import kotlinx.coroutines.launch
import kotlinx.coroutines.sync.Mutex
import kotlinx.coroutines.withContext
import kotlinx.coroutines.withTimeoutOrNull
import kotlin.time.Duration.Companion.milliseconds
import io.github.christopherlinnett.craftbridge.ffi.core.CancelToken as BoundaryCancelToken
import io.github.christopherlinnett.craftbridge.ffi.core.CraftException as BoundaryException
import io.github.christopherlinnett.craftbridge.ffi.core.Engine as BoundaryEngine
import io.github.christopherlinnett.craftbridge.ffi.core.Folders as BoundaryFolders

/**
 * One engine, called as Kotlin coroutines: [request] for the calls that answer at once, [requestToNative]
 * for one whose reply is wanted in native memory, [requestWithProgress] for the long ones that report how
 * far they have got, [shutDown] to end it.
 *
 * Every call fails with a [CraftException] and with nothing else, so an app handles a refusal by
 * catching one of the plan's rows and never by guessing what a foreign exception type holds
 * (AGENTS.md §3). Every call can be cancelled as a coroutine, and ends as a cancelled coroutine does,
 * with a `CancellationException`; what the cancel stops differs: a [requestWithProgress] is stopped in
 * the engine itself, as the app would stop it with its own hand, while a [request] or a [requestToNative]
 * the engine has taken runs to its end there and only the wait for its answer stops.
 *
 * The preview and the frames are here too: [attachPreview] and [present] draw into a [Surface] the app
 * holds, in the engine's default slot, and [attachPreviewSlot] attaches more surfaces beside it, each in a
 * slot of its own that the calls taking its [PreviewSlot] act on; [frameBitmap] and [frameHardwareBuffer]
 * answer a rendered frame as the pictures Android draws with, and [frame] answers its raw bytes, which a
 * Craft app plugin hands on as its own `frame` call.
 * [mcp] is the line of the app's MCP transport that such a plugin answers, and [listenForTasks] hands a
 * handler each event of the app's background work. Each preview call takes a `turn` last, and so do
 * [request] and [requestToNative], which prepare what a preview draws: [PreviewTurn] says how each turn waits
 * behind a long job the engine runs, and when a call is refused with [BusyException] instead. A preview call is
 * refused so too where it waits behind an attach, a detach or a hold check of this engine that waits for the
 * job, as [previewStep] says. The Android guide's "When a preview call waits" gives every case. What is not
 * here is the policy that suspends the GPU when the app goes to the background, which comes with the issue that gives
 * it somewhere to be used.
 */
public class Engine internal constructor(
    internal val boundary: BoundaryEngine,
) {
    public companion object {
        /**
         * The engine a Craft app plugin started through its own native boundary, as the core's calls
         * take it. A plugin's own start goes through [start], which calls this once it has handed the
         * device's codec list over: an engine started without the list decodes every stream in software.
         * An app is handed an engine and names no boundary.
         */
        public fun fromBoundary(boundary: BoundaryEngine): Engine = Engine(boundary)

        /**
         * Start an engine in [folders] through a Craft app plugin's own native start, [begin], which is handed the
         * folders as the boundary takes them. The device's codec list is read and handed over first, since the
         * start registers the hardware decoders from it: an engine started without it decodes every stream in
         * software, and its `info` says `hardwareDecoding` is false. A plugin's own start calls this; an app is
         * handed an engine and names no boundary.
         *
         * @throws CraftException for whatever [begin] refuses the start with.
         */
        public fun start(
            folders: Folders,
            begin: (BoundaryFolders) -> BoundaryEngine,
        ): Engine {
            setDeviceCodecs(deviceCodecs())
            return fromBoundary(mapped { begin(folders.toFfi()) })
        }
    }

    /**
     * Ask the engine for one method. Its parameters are [params] as JSON text, `{}` when it takes none;
     * the reply is the engine's JSON text. The request waits behind a long job as [turn] says.
     *
     * @throws CraftException for whatever the engine answers the call with.
     */
    public suspend fun request(
        method: String,
        params: String = "{}",
        turn: PreviewTurn = PreviewTurn.IN_ORDER,
    ): String = mapped { boundary.requestWithTurn(method, params, turn) }

    /**
     * Ask the engine for one method and answer its reply's UTF-8 in native memory, as a [NativeReply]:
     * the same [method], [params] and [turn] [request] takes, and the reply's bytes, [NativeReply.size] of them
     * from [NativeReply.address], read where they lie instead of as text. Ask it only when the reply is
     * carried onward as native memory: nothing about it is a Kotlin string until one is made, and
     * making one defeats the door.
     *
     * Who frees the reply, and how, on every path, is one rule, stated in the Android guide's "Big replies".
     *
     * @throws CraftException as [request] throws one, [InvalidParamsException] among them for a reply
     * larger than one `ByteBuffer` holds.
     */
    public suspend fun requestToNative(
        method: String,
        params: String = "{}",
        turn: PreviewTurn = PreviewTurn.IN_ORDER,
    ): NativeReply = answeredInto(NativeReply()) { reply -> boundary.requestToNativeWithTurn(method, params, turn, reply) }

    /**
     * Ask the engine for a method that reports progress: `export` is one, and methods that report
     * progress are the only ones the engine reports anything during.
     *
     * Cancelling the coroutine this runs in, before this call or during it, sets the engine's own cancel
     * token, so the work stops at its next beat, or before its first, instead of running on with nobody
     * listening. The call still waits for the engine to answer, because the engine's wind-down is what
     * deletes the files the export had written; the engine stops at its next beat, so the wait is about
     * one beat and not the rest of the export. Then the call ends as a cancelled coroutine does, with a
     * `CancellationException`, whose cause is what the engine answered — [CancelledException] once it
     * stopped — so the scope it runs in reads it as the cancel it is and not as a failure.
     *
     * A cancel that reaches the call while it runs ends it as cancelled even where the work had finished:
     * the engine looks for the cancel once more as the work ends and deletes what it wrote, and a success
     * it answers all the same is thrown away. Only a failure of the engine's own stands, as the cause the
     * cancel carries. One that comes in the instant after, with the engine's answer on its way to the
     * coroutine, ends the call as cancelled too, and the call deletes the finished file before it ends: its
     * own alone, never one another export has finished at the same path since. Either way a finished file
     * that took an earlier one's place stays, since the earlier one does not come back. A finished content
     * fill's layer and frames stay then. A cancel that comes once the call has returned changes nothing, and
     * what the work wrote is the caller's.
     *
     * @param method the method to ask for, one the app answers with progress.
     * @param params its parameters as JSON text, `{}` when it takes none.
     * @param onProgress every report the engine makes, as it makes it.
     * @throws CraftException for anything the engine answers it with, [CancelledException] when
     * something other than this coroutine stopped it, such as [shutDown].
     */
    public suspend fun requestWithProgress(
        method: String,
        params: String = "{}",
        onProgress: ProgressHandler,
    ): String {
        val cancel = BoundaryCancelToken.holdingFiles()
        val progress = ProgressOf(onProgress)
        return stopWhenCancelled(
            stop = { cancel.cancel() },
            keep = { mapped { cancel.keepFiles() } },
            takeBack = {
                mapped { cancel.takeBackFiles() }
                failWith(BoundaryException.Cancelled())
            },
        ) {
            mapped { boundary.requestWithProgress(method, params, progress, cancel) }
        }
    }

    /**
     * Preview into [surface], showing every frame over black: the attach that asks nothing about the
     * composition's alpha, exactly as every call of the SDK always attached. It is [attachPreview] with
     * [PreviewAlpha.OPAQUE], and throws what that call throws.
     */
    public suspend fun attachPreview(surface: Surface): Unit = attachPreview(surface, PreviewAlpha.OPAQUE)

    /**
     * Preview into [surface], writing the composition's alpha into it as [alpha] asks: every later
     * [present] draws its frame there, until [detachPreview], another
     * [attachPreview], or the GPU is given up ([suspendGpu]), which drops the surface with the device.
     * Attaching replaces the surface the default slot held before, with whatever ask that one made; the slots
     * of [attachPreviewSlot] keep theirs.
     *
     * [PreviewAlpha.PREMULTIPLIED] asks the preview to carry the composition's alpha: the frame's own
     * alpha reaches the window, premultiplied, and the bars drawn around a letterboxed frame reach it
     * transparent, so a window that composites alpha itself — a `TextureView`'s, a Flutter `Texture`'s —
     * shows the composition over the app's own content. Only the app knows that its window reads
     * premultiplied alpha, which is why it is the app's to ask, and the ask is never answered with
     * anything else: a surface with no alpha mode that carries premultiplied alpha is refused, never
     * drawn over black in its place. [PreviewAlpha.OPAQUE], the ask an attach that names none makes,
     * shows the frame over black. The ask belongs to the attach and is kept with the surface it made:
     * [holdsPreview] answers an attached surface only under the ask its attach made.
     *
     * The engine holds the window of the surface, not the [Surface] object, and keeps it until it lets
     * the preview go, so the app may release its own surface first; once it has, the next [present]
     * answers [GpuException] and the session is untouched. An app attaches its surface again after
     * [resumeGpu], and whenever a new surface replaces the old one.
     *
     * @throws InvalidParamsException when [surface] is not a live surface, or a slot of [attachPreviewSlot] holds
     * its window, which the refusal names; [UnsupportedException] when the
     * native library that holds the windows is not part of the app, [GpuException] when the engine has no
     * device to preview on (it renders on the CPU), the surface cannot become a preview, as one whose
     * consumer is already gone cannot, or [alpha] is [PreviewAlpha.PREMULTIPLIED] and the surface offers
     * no alpha mode that carries it, which the refusal names: [PreviewAlpha.OPAQUE] attaches such a surface.
     * Its [reason][GpuException.reason] says which.
     */
    public suspend fun attachPreview(
        surface: Surface,
        alpha: PreviewAlpha,
        turn: PreviewTurn = PreviewTurn.IN_ORDER,
    ) {
        previewStep(turn) {
            attachingWindow(windowOf(surface), NativeSurfaces::release) { window ->
                val address = mapped { windowAddress(window) }
                // Nothing is remembered while the attach runs: one cancelled may have run, and taken the slot.
                // One the engine refused leaves the slot holding the window it held, or nothing: the core
                // refuses some attaches before it changes the slot and the rest once it has let the old surface
                // go, never leaving another surface there. [holdsPreview] asks the engine whether the slot holds
                // one, so the window remembered stands for a refused attach either way.
                val held = attachedWindow
                attachedWindow = NO_WINDOW
                try {
                    mapped { boundary.attachWindowWithTurn(window, alpha, turn) }
                } catch (refused: CraftException) {
                    attachedWindow = held
                    throw refused
                }
                attachedWindow = address
                attachedAlpha = alpha
            }
        }
    }

    /** Makes an attach and what it remembers, a detach and what it forgets, and [holdsPreview]'s reading of
     * both one step each, in the order they were asked for: two attaches at once would otherwise leave the
     * window remembered to whichever finished last, which need not be the one the engine took last. Taken
     * through [previewStep]. */
    private val previewing = Mutex()

    /**
     * Runs [step] holding [previewing], once the steps that took it before have let it go. A step on
     * [PreviewTurn.UNLESS_BUSY] does not wait out a long job for them: a step ahead may be waiting behind one, so
     * each time [previewing] has not come free within [BUSY_BOUND], it asks the engine on that turn whether it
     * holds a preview surface. The engine refuses that question with [BusyException] while a job runs, and the
     * refusal is this step's answer, [step] not run. A step on [PreviewTurn.IN_ORDER] waits for [previewing] as
     * long as it takes.
     */
    private suspend fun <T> previewStep(
        turn: PreviewTurn,
        step: suspend () -> T,
    ): T {
        if (turn == PreviewTurn.UNLESS_BUSY) lockUnlessBusy() else previewing.lock()
        try {
            return step()
        } finally {
            previewing.unlock()
        }
    }

    /** Takes [previewing] for a step on [PreviewTurn.UNLESS_BUSY], as [previewStep] says, keeping its place in
     * the line for the lock while the engine is asked. The acquisition starts undispatched, so the step joins the
     * line before it first suspends, in the order the calls were made, as a step that waits joins it. */
    private suspend fun lockUnlessBusy(): Unit =
        coroutineScope {
            // Written by the acquisition once it holds the lock, and read only once it has ended. A job cancelled
            // after its body ran still ends cancelled, so its own state cannot say whether the lock was taken.
            var acquired = false
            val taken =
                async(start = CoroutineStart.UNDISPATCHED) {
                    previewing.lock()
                    acquired = true
                }
            var held = false
            try {
                while (withTimeoutOrNull(BUSY_BOUND) { taken.await() } == null) hasPreviewSurface(PreviewTurn.UNLESS_BUSY)
                held = true
            } finally {
                // The lock may have come free as the engine refused: it goes back, since the step will not run.
                if (!held) {
                    withContext(NonCancellable) { taken.cancelAndJoin() }
                    if (acquired) previewing.unlock()
                }
            }
        }

    /** The address of the window the last [attachPreview] handed the engine's default slot, or [NO_WINDOW] since a detach
     * or an attach cancelled as it ran; a refused one leaves the slot holding this window or none, as [attachPreview]
     * says. A window's, not a [Surface]'s, because one [Surface] object can name one window
     * after another — a `SurfaceView` hands out the one object for every surface it makes — and an address
     * keeps none of the app's surfaces alive. Only [holdsPreview] reads it, and only together with the engine's
     * own report, so a window remembered that the engine no longer holds — given up, or lost with the GPU —
     * never stands for one it holds. [previewing] guards it. */
    private var attachedWindow = NO_WINDOW

    /** The ask the attach that set [attachedWindow] made, its window's together with its alpha: read —
     * like [attachedWindow] — only while that window stands, so an ask left behind by a window the engine
     * no longer holds is never read for it. [previewing] guards it. */
    private var attachedAlpha = PreviewAlpha.OPAQUE

    /**
     * Whether the engine holds a preview surface in its default slot: from an [attachPreview] that attached one
     * until a [detachPreview] gives it up, or the GPU goes with it — on [suspendGpu], or on a device lost. A slot of
     * [attachPreviewSlot] is answered for by [holdsPreview] with its handle.
     * The engine is the one that answers this, for every binding: a preview call skips its attach only
     * while the answer is yes and the surface held is its own ([holdsPreview]), so an attach runs on the
     * engine's own hold, not on a copy of the fact kept by the app.
     *
     * @throws CraftException once the engine has been ended, as every call is after that.
     */
    public suspend fun hasPreviewSurface(turn: PreviewTurn = PreviewTurn.IN_ORDER): Boolean =
        mapped { boundary.hasPreviewSurfaceWithTurn(turn) }

    /**
     * Whether the engine is previewing into [surface] the way an attach that asked nothing did: the
     * window the app last [attached][attachPreview] without an ask, under [PreviewAlpha.OPAQUE]. A
     * surface attached with another ask is not held under this one, and answers no — what a call that
     * previews the default way reads as "no surface held: attach it afresh" — and it is answered, and
     * refused, as [holdsPreview] with that alpha is.
     */
    public suspend fun holdsPreview(surface: Surface): Boolean = holdsPreview(surface, PreviewAlpha.OPAQUE)

    /**
     * Whether the engine is previewing into [surface] through its default slot the way the app attached it: it holds a preview
     * surface, that surface is the window [surface] names now, and the attach that handed it over — the
     * window the app last [attached][attachPreview] — asked for [alpha]. A call that previews
     * into a surface can skip its attach when this answers yes: the engine already draws into that window.
     * A surface the app released names no window, and one that names another window since — as a
     * `SurfaceView`'s does once it makes a new surface — is not the one held, so both answer no and are
     * attached afresh, which refuses a released one as [attachPreview] does. An attached surface is held
     * under the one ask its attach made and no other. Holding is not health: a window
     * whose consumer is gone, or that was resized, still answers [GpuException] at [present], with §17's
     * answers, whatever this says.
     *
     * @throws UnsupportedException when the native library that holds the windows is not part of the app,
     * and what [hasPreviewSurface], which it asks first on [turn], throws.
     */
    public suspend fun holdsPreview(
        surface: Surface,
        alpha: PreviewAlpha,
        turn: PreviewTurn = PreviewTurn.IN_ORDER,
    ): Boolean =
        previewStep(turn) {
            hasPreviewSurface(turn) &&
                attachedWindow != NO_WINDOW &&
                addressOf(surface) == attachedWindow &&
                attachedAlpha == alpha
        }

    /**
     * Give up the default slot's preview surface, if one is attached: [present] answers [GpuException] again
     * until the app attaches another. Detaching nothing is not an error.
     *
     * @throws CraftException when the engine has been shut down.
     */
    public suspend fun detachPreview(turn: PreviewTurn = PreviewTurn.IN_ORDER) {
        previewStep(turn) {
            mapped { boundary.detachPreviewWithTurn(turn) }
            attachedWindow = NO_WINDOW
        }
    }

    /**
     * Draw one frame into the default slot's surface and show it. [params] are the preview's own, as JSON text:
     * the app plugin says which, and for EffectCraft they are the `frame` request's fields, `comp` and
     * `time` among them, `{}` for the active comp at its current time.
     *
     * A surface the app released, destroyed or resized answers [GpuException] and the session is kept: a
     * resized one is drawn on again by the next call, and a lost one answers every call until the app
     * attaches another [Surface]. With no surface attached it answers [GpuException] too.
     *
     * @throws GpuException for any failure of the surface or the device, its [reason][GpuException.reason]
     * saying which and what the app does next, [CraftException] for anything else the engine answers the
     * call with.
     */
    public suspend fun present(
        params: String = "{}",
        turn: PreviewTurn = PreviewTurn.IN_ORDER,
    ) {
        mapped { boundary.presentWithTurn(params, turn) }
    }

    /**
     * The surface's own answer for one frame: [Presented.SHOWN] when the surface took the frame and queued it
     * for display, [Presented.SKIPPED] when it took none — a surface with no size, one covered, a wait on the
     * platform or for the GPU that gave up — or when the engine drew no frame at all. The answer is what
     * the surface did with the frame: no word from the display itself stands behind [Presented.SHOWN], and
     * none is waited for. The frame is [present]'s frame, drawn the same way and answered with everything
     * [present] answers, so a caller that asks nothing of its frame calls [present] and hears what it has
     * always heard. Fails exactly as [present] fails, on the same surface and session.
     */
    public suspend fun presentShown(
        params: String = "{}",
        turn: PreviewTurn = PreviewTurn.IN_ORDER,
    ): Presented = mapped { boundary.presentShownWithTurn(params, turn) }

    /**
     * Preview into [surface] in a slot of its own beside the default slot, and answer the slot's [PreviewSlot], which
     * [present], [presentShown], [detachPreview] and [holdsPreview] take to act on that slot alone: surfaces attached
     * so are each drawn through their own handle, with no attach between their presents. [alpha] is asked, and the
     * window held, as [attachPreview] asks and holds them; the slot's life is [PreviewSlot]'s to say.
     *
     * @throws InvalidParamsException naming the slot that holds [surface]'s window already, the default slot or a
     * handle's, as well as where [attachPreview] throws it; [UnsupportedException] and [GpuException] as that call
     * throws them. A refused attach makes no slot.
     */
    public suspend fun attachPreviewSlot(
        surface: Surface,
        alpha: PreviewAlpha = PreviewAlpha.OPAQUE,
        turn: PreviewTurn = PreviewTurn.IN_ORDER,
    ): PreviewSlot = attachingWindow(windowOf(surface), NativeSurfaces::release) { window -> attachSlot(window, alpha, turn) }

    /** [attachPreviewSlot] of the window the native library holds under the id [window], into [claim], which the native
     * side fills with the slot, so the slot has an owner however the attach ends, and which is freed here when the
     * attach ends refused or cancelled. A test hands in a claim of its own. */
    internal suspend fun attachSlot(
        window: Long,
        alpha: PreviewAlpha,
        turn: PreviewTurn,
        claim: SlotClaim = SlotClaim(),
    ): PreviewSlot = PreviewSlot(answeredInto(claim) { boundary.attachWindowSlot(window, alpha, turn, it) })

    /**
     * Draw one frame into the surface [handle]'s slot holds, and show it: [present] of the default slot, for this slot
     * alone, with every answer and failure of that call. A handle of another engine is refused [InvalidParamsException].
     */
    public suspend fun present(
        handle: PreviewSlot,
        params: String = "{}",
        turn: PreviewTurn = PreviewTurn.IN_ORDER,
    ) {
        presentShown(handle, params, turn)
    }

    /** [present] with [handle], answering what the slot's surface did with the frame, as [presentShown] of the default
     * slot answers it. */
    public suspend fun presentShown(
        handle: PreviewSlot,
        params: String = "{}",
        turn: PreviewTurn = PreviewTurn.IN_ORDER,
    ): Presented = mapped { boundary.presentInto(handle.slot, params, turn) }

    /**
     * Give up the surface [handle]'s slot holds, and leave every other slot as it is. The slot is empty for good from
     * then on, and detaching a slot already let go, as closing the handle after this does, is not an error.
     *
     * @throws InvalidParamsException for a handle of another engine, [CraftException] once the engine has ended.
     */
    public suspend fun detachPreview(
        handle: PreviewSlot,
        turn: PreviewTurn = PreviewTurn.IN_ORDER,
    ) {
        mapped { boundary.detachPreviewSlot(handle.slot, turn) }
    }

    /** Whether [handle]'s slot still holds its surface, as the engine answers it: no once the slot was let go, and no,
     * without throwing, once the surface's consumer is gone. It is refused as [detachPreview] with the handle is. */
    public suspend fun holdsPreview(
        handle: PreviewSlot,
        turn: PreviewTurn = PreviewTurn.IN_ORDER,
    ): Boolean = mapped { boundary.holdsPreviewSlot(handle.slot, turn) }

    /**
     * Render one frame and answer it as a [Bitmap]: `ARGB_8888`, premultiplied, the pixels the core's
     * own premultiplied conversion gives (plan §17). [params] are the frame's own, as JSON text, `{}` for
     * the active comp at its current time. The conversion runs off the caller's thread.
     *
     * @throws CraftException when the engine refuses the frame, [InternalErrorException] when the phone
     * has no memory for the bitmap.
     */
    public suspend fun frameBitmap(params: String = "{}"): Bitmap = withContext(Dispatchers.Default) { straightFrame(params).toBitmap() }

    /**
     * Render one frame and answer it as a [HardwareBuffer]: `RGBA_8888` and premultiplied, which the GPU
     * and other processes read as it is. The caller closes the buffer. It needs Android 12 (API 31) or
     * newer, the first release in which a bitmap hands its buffer out.
     *
     * @throws UnsupportedException before Android 12, [CraftException] for whatever the engine answers
     * the call with.
     */
    public suspend fun frameHardwareBuffer(params: String = "{}"): HardwareBuffer =
        withContext(Dispatchers.Default) {
            val bitmap = straightFrame(params).toBitmap()
            try {
                bitmap.toHardwareBuffer()
            } finally {
                bitmap.recycle()
            }
        }

    /**
     * Give the GPU up for the background: the engine drops its device and every preview surface, the default
     * slot's and each handle's, and every render answers on the CPU until [resumeGpu]. Suspending twice is not an
     * error.
     *
     * @throws CraftException when the engine is closed, which cannot give up a device it no longer holds.
     */
    public suspend fun suspendGpu() {
        mapped { boundary.suspendGpu() }
    }

    /**
     * Ask for a device again, on return to the foreground. It answers `null` once the engine holds a
     * device, and the reason there is none when it renders on the CPU, which is no failure. The GPU then starts
     * beside the engine, which draws on the CPU until it has, as when the engine started, and stays on the CPU
     * where it fails to, with the reason under `gpu` in what `info` answers. No preview surface is back: the app
     * attaches each again, through [attachPreview] or through [attachPreviewSlot], which answers a new handle.
     *
     * @throws CraftException for what the engine answers when it cannot take the device.
     */
    public suspend fun resumeGpu(): String? = mapped { boundary.resumeGpu() }

    /**
     * Render one frame: [params] is the engine's JSON text naming the comp and the moment, as the plan's
     * table of the `frame` call gives them, and [format] the kind of bytes to answer with. The answer is
     * the raw bytes, before the conversion to a picture that [frameBitmap] and [frameHardwareBuffer] make.
     *
     * @throws CraftException if the frame cannot be rendered or the bytes cannot be carried back.
     */
    public suspend fun frame(
        params: String,
        format: PixelFormat,
    ): FrameBytes = mapped { boundary.frame(params, format) }

    /** The frame as the core's straight RGBA, which Android turns into its own premultiplied pictures. */
    private suspend fun straightFrame(params: String) = frame(params, PixelFormat.RGBA8_STRAIGHT)

    /**
     * Hand the engine one line of the app's MCP transport and answer the single line it answers, or
     * `null` for a line that needs no answer. A Craft app plugin's `mcp` call is this line.
     *
     * @throws CraftException if the engine refuses the line.
     */
    public suspend fun mcp(line: String): String? = mapped { boundary.mcp(line) }

    /**
     * Hand [handler] each event of the app's background work from now on, each task that lands and tasks it may
     * have missed, in place of the handler handed so far; `null` hands them to nobody. What lands, and when and
     * how the handler hears it, is the Android guide's "Background tasks".
     *
     * @throws CraftException once the engine has been shut down.
     */
    public suspend fun listenForTasks(handler: TaskHandler?) {
        mapped { boundary.listenForTasks(handler?.let(::TaskListenerOf)) }
    }

    /**
     * What the start made of the files an export left behind when the system killed the app: the listed
     * files and folders the start deleted, the ones it left untouched because the export never reached
     * them, the ones it refused because they were not the export's to take, the ones its deleting could
     * not remove, and what it found of the journals themselves. The start has already done all of it by
     * the time an engine is in hand — this only tells it back — so it answers the same at any time,
     * even after [shutDown], and changes nothing (plan §16, D-17).
     *
     * @throws IoException for a path the report names that is not valid Unicode, which no text can carry.
     */
    public fun recovery(): Recovery = mapped { boundary.recovery() }

    /**
     * End the engine: its thread finishes, and every later call of this engine answers that it can no
     * longer be answered. An app calls it when it is done with the engine. Calling it again once the
     * engine has stopped is no error: the second call succeeds and ends nothing, for there is nothing
     * left to end, and [recovery] answers the same across it as at any other time.
     *
     * @throws CraftException if the engine could not be ended.
     */
    public suspend fun shutDown() {
        mapped { boundary.shutDown() }
    }
}

/**
 * Run [call], work the engine does that cannot be cut short from here, and answer what it answers,
 * with a cancellation of the calling coroutine handed to the engine as [stop], the engine's own cancel.
 *
 * The stop has to reach the engine *while the call runs*, so it is set by a child of the call, which
 * begins cancelling as soon as the caller does; waiting for the call to finish would set it only after
 * the work it was meant to stop. The child starts before the call is made, in the caller's own frame
 * rather than through its dispatcher: a child cancelled before its dispatcher starts it never runs at
 * all, so a caller cancelled before the call, or in the moment after, would leave the work to run to its
 * end with nothing to stop it. Once the call has answered, the child is ended too, setting a stop no
 * call reads any more.
 *
 * [call]'s answer is waited for even after the caller was cancelled: the engine winds the work down,
 * and its wind-down is what deletes the files it had written. A caller that was cancelled is then
 * told so as a coroutine is, with a [CancellationException] whose cause is what the engine answered:
 * a coroutine that ends a cancel by throwing anything else fails the scope it runs in, which at the
 * top of an app's scope is an uncaught exception, and on Android that ends the app.
 *
 * A [call] that answered with a success has the caller's cancel looked for one last time as its answer
 * comes back to the caller's own thread. A caller cancelled by then loses the answer, so [takeBack] undoes
 * what the call left and throws why the call ends; any other is handed the answer once [keep] has made it
 * the caller's. Neither is cut short by a cancel, and one that comes while [keep] runs is too late.
 */
internal suspend fun <R> stopWhenCancelled(
    stop: () -> Unit,
    keep: suspend () -> Unit = {},
    takeBack: suspend () -> Unit = {},
    call: suspend () -> R,
): R =
    try {
        val answer =
            try {
                coroutineScope {
                    val stopWatching =
                        launch(start = CoroutineStart.UNDISPATCHED) {
                            try {
                                awaitCancellation()
                            } catch (cancelled: CancellationException) {
                                stop()
                            }
                        }
                    try {
                        withContext(NonCancellable) { call() }
                    } finally {
                        // The scope waits for its children, so a child left watching would hold the call open
                        // after it had answered.
                        stopWatching.cancel()
                    }
                }
            } catch (undelivered: CancellationException) {
                // A failure of the call's own would have come out of the scope in this one's place.
                withContext(NonCancellable) { takeBack() }
                throw undelivered
            }
        withContext(NonCancellable) { keep() }
        answer
    } catch (answered: CraftException) {
        // Outside the scope above, which would keep the cancel it was ended with and drop this cause.
        if (!currentCoroutineContext().isActive) {
            throw CancellationException(answered.message, answered)
        }
        throw answered
    }

/**
 * Attach [window] with [attach] and hand its id to [release] whichever way the attach ends: one that
 * took the window left nothing under the id, and one that failed left the window there, which would
 * otherwise be held until the process ends, so the id means the same either way. Answers what [attach] answers.
 */
internal inline fun <R> attachingWindow(
    window: Long,
    release: (Long) -> Unit,
    attach: (Long) -> R,
): R =
    try {
        attach(window)
    } finally {
        release(window)
    }

/**
 * Make [call], which answers into [into], and hand [into] over once it has; when the call throws, the
 * engine's refusal or the caller's cancel, free [into] before the failure goes on, since nobody else is
 * handed it. A native reply or a slot claim is a native object the call can have filled even on a cancel, so
 * this is what frees it on every path where the caller never sees it.
 */
internal suspend fun <T : AutoCloseable> answeredInto(
    into: T,
    call: suspend (T) -> Unit,
): T {
    try {
        mapped { call(into) }
    } catch (failed: Throwable) {
        into.close()
        throw failed
    }
    return into
}

/** What names no window: the id the native library hands out for a surface that is no live window, and
 * the address no window has. */
private const val NO_WINDOW = 0L

/** How long a preview step that does not wait gives the steps ahead of it to let [Engine]'s preview lock go before
 * it asks the engine whether a long job holds them up: the engine's own progress beat. A step's ordinary work —
 * an attach, a detach, a hold check — ends within it, so the engine is seldom asked, and a step that does not
 * wait hears a job no later than this bound and one beat after it begins to wait. */
private val BUSY_BOUND = 100.milliseconds

/**
 * The id the native library holds the window of [surface] under, which `attachWindow` takes.
 *
 * Refusals are the core's, spelt as the core spells the rows they belong to: a surface the platform has
 * already destroyed names no window, and a build without the native library cannot look one up.
 */
internal fun windowOf(surface: Surface): Long {
    val window = liveWindowOf(surface)
    if (window == NO_WINDOW) {
        failWith(BoundaryException.InvalidParams("the surface is not a live window to preview on"))
    }
    return window
}

/** The id the native library holds the window of [surface] under, or [NO_WINDOW] when it names none. */
private fun liveWindowOf(surface: Surface): Long =
    try {
        NativeSurfaces.acquire(surface)
    } catch (absent: LinkageError) {
        failWith(BoundaryException.Unsupported("the native library that holds preview windows is not in this app: ${absent.message}"))
    }

/** The address of the window [surface] names now, or [NO_WINDOW] when it names none, read under an id
 * of its own that is given back before this answers. */
private fun addressOf(surface: Surface): Long {
    val window = liveWindowOf(surface)
    if (window == NO_WINDOW) {
        return NO_WINDOW
    }
    return try {
        mapped { windowAddress(window) }
    } finally {
        NativeSurfaces.release(window)
    }
}
