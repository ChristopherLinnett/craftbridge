// What every test in this module shares: a transport that records the requests, answers scripted to
// the method asked, and a way to await a call that never really suspends.

package io.github.christopherlinnett.craftbridge.effects

import io.github.christopherlinnett.craftbridge.core.BusyException
import io.github.christopherlinnett.craftbridge.core.Engine
import io.github.christopherlinnett.craftbridge.core.JSONValue
import io.github.christopherlinnett.craftbridge.ffi.core.FrameBytes
import io.github.christopherlinnett.craftbridge.ffi.core.NoHandle
import io.github.christopherlinnett.craftbridge.ffi.core.PixelFormat
import io.github.christopherlinnett.craftbridge.ffi.core.PreviewTurn
import kotlinx.coroutines.CompletableDeferred
import kotlin.coroutines.Continuation
import kotlin.coroutines.CoroutineContext
import kotlin.coroutines.EmptyCoroutineContext
import kotlin.coroutines.startCoroutine
import io.github.christopherlinnett.craftbridge.ffi.core.Engine as BoundaryEngine

/** A core engine that answers nothing: the fake transports stand in for the whole engine, and no
 * host test reaches the core itself. It stands up without the native library. */
internal fun fakeCore(): Engine = Engine.fromBoundary(BoundaryEngine(NoHandle))

/** A boundary engine that records the frame and preview requests the core's calls hand it, and answers a
 * frame no picture can be made of, so a test reads the request and needs no Android to convert one. Its
 * report of a held preview surface and its count of detachments are what the preview calls of the typed
 * facade answer through, so a test can read the one call each of them is, and the turn each took. */
internal class RecordingBoundary : BoundaryEngine(NoHandle) {
    val frames: MutableList<Pair<String, PixelFormat>> = mutableListOf()
    val presents: MutableList<String> = mutableListOf()
    var detachments = 0
    var holding = false
    val turns: MutableList<PreviewTurn> = mutableListOf()

    /** A long job the stand-in engine runs ahead of every preview call while it is set: a call that waits waits
     * for it to end, and one that does not is refused busy, as the engine refuses one at the job's beat. */
    var jobAhead: CompletableDeferred<Unit>? = null

    /** What the stand-in does as it refuses a call that does not wait, before the refusal reaches the caller. */
    var refusing: suspend () -> Unit = {}

    override suspend fun frame(
        params: String,
        format: PixelFormat,
    ): FrameBytes {
        frames.add(params to format)
        return FrameBytes(1u, 1u, format, ByteArray(0))
    }

    override suspend fun presentWithTurn(
        params: String,
        turn: PreviewTurn,
    ) {
        presents.add(params)
        takes(turn)
    }

    override suspend fun detachPreviewWithTurn(turn: PreviewTurn) {
        detachments++
        takes(turn)
    }

    override suspend fun hasPreviewSurfaceWithTurn(turn: PreviewTurn): Boolean {
        takes(turn)
        return holding
    }

    /** Records the turn a preview call took, and holds or refuses the call as [jobAhead] says. The refusal is
     * the core's exception, as the core makes it of the engine's: making it of the boundary's reads the engine's
     * words through the native library, which a host test has not got. */
    private suspend fun takes(turn: PreviewTurn) {
        turns.add(turn)
        val job = jobAhead ?: return
        if (turn == PreviewTurn.UNLESS_BUSY) {
            refusing()
            throw BusyException(STAND_IN_BUSY, STAND_IN_BUSY)
        }
        job.await()
    }
}

/** What the stand-in engine refuses a preview call that does not wait with while its job runs. */
internal const val STAND_IN_BUSY = "the stand-in is running its job, and this call asked not to wait behind it"

/** The engine over a recording boundary: what its typed picture and preview calls ask of the core. */
internal fun boundaryEngine(boundary: RecordingBoundary): EffectsEngine = EffectsEngine(Engine.fromBoundary(boundary))

/** What the engine was asked, kept for the test to read; each method answers what the test scripted
 * for it, or, unscripted, the same plain reply, bar `info`, which answers the one project identity
 * [epochAnswer], as the engine answers every `info` with one. */
internal class Asked(
    private val scripted: Map<String, JSONValue> = emptyMap(),
) {
    val all: MutableList<Pair<String, JSONValue>> = mutableListOf()

    fun record(
        method: String,
        params: JSONValue,
    ): JSONValue {
        all.add(method to params)
        return scripted[method] ?: if (method == "info") epochAnswer else JSONValue.Text("done")
    }
}

/** The engine the tests call: a fake core and a recording transport. */
internal fun fakeEngine(asked: Asked): EffectsEngine = EffectsEngine(fakeCore()) { method, params -> asked.record(method, params) }

/** The envelope the transport carries every command in: the command id and its params, in one Object. */
internal fun exec(
    command: String,
    params: JSONValue,
) = JSONValue.Object(
    mapOf(
        "command" to JSONValue.Text(command),
        "params" to params,
    ),
)

/** The reply `info` gives a transport of the tests': one project identity, so an opened instance stands
 * as it does until a test moves the epoch on purpose. */
internal val epochAnswer: JSONValue = JSONValue.Object(mapOf("projectEpoch" to JSONValue.Number(1.0)))

/** The asks that are not the epoch reads a template's open and its uses make through `info`: what the
 * calls sent, in the order they sent it. */
internal fun List<Pair<String, JSONValue>>.sends(): List<Pair<String, JSONValue>> = filter { it.first != "info" }

/** The answer a `template.open` of a wrapper around one instance answers: the composition, the layer
 * that holds the instance, and the font warning the open reports beside them. */
internal val openAnswer: JSONValue =
    JSONValue.Object(
        mapOf(
            "comp" to JSONValue.Number(3.0),
            "instance" to JSONValue.Number(7.0),
            "warnings" to JSONValue.Array(listOf(JSONValue.Text("font 'Zippy' is not on this device"))),
        ),
    )

/** The `essential.set` a control write on that answered instance is: one command naming comp and layer. */
internal fun essentialSet(
    control: String,
    value: JSONValue,
) = exec(
    "essential.set",
    JSONValue.Object(
        mapOf(
            "comp" to JSONValue.Number(3.0),
            "layer" to JSONValue.Number(7.0),
            "control" to JSONValue.Text(control),
            "value" to value,
        ),
    ),
)

/** Awaiting a call that cannot suspend: every fake engine answers on the spot, so the call has
 * finished before `startCoroutine` returns and the outcome is already here — no runner beyond the
 * coroutine machinery the standard library itself carries. */
internal fun <R> await(call: suspend () -> R): Result<R> {
    var outcome: Result<R>? = null
    call.startCoroutine(
        object : Continuation<R> {
            override val context: CoroutineContext = EmptyCoroutineContext

            override fun resumeWith(result: Result<R>) {
                outcome = result
            }
        },
    )
    return outcome ?: Result.failure(IllegalStateException("the call did not finish on the spot"))
}
