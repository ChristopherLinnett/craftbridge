// One step of the `run` call's list of commands.

package io.github.christopherlinnett.craftbridge.effects

import io.github.christopherlinnett.craftbridge.core.JSONValue
import io.github.christopherlinnett.craftbridge.core.NamedArguments

/** One step of a [EffectsEngine.run] or of the batch command: the command's id and the parameters it takes.
 * The generated steps (`LayerCommands.newTextStep(...)`) make one from the keys their call is typed by; a step an
 * app writes by hand is made from its id and its map, and the two mix in one list. A plain class, not a
 * `data class`: a data class's generated `copy` and `componentN` are public API a later field would
 * break, which the AndroidX API guidelines keep out of a library. */
public class RunStep(
    public val command: String,
    public val params: Map<String, JSONValue> = emptyMap(),
) {
    /** The step as `run` and the batch command carry it. */
    internal val envelope: JSONValue
        get() = execEnvelope(command, JSONValue.Object(params))

    internal companion object {
        /** The step of the command [id] over the keys the caller typed in [params], a `null` value for one left
         * out, and the untyped ones in [extra]: the join a call makes ([typedKeys]), so a step and a call given
         * the same arguments carry the same keys. */
        fun typed(
            id: String,
            extra: Map<String, JSONValue>?,
            vararg params: Pair<String, JSONValue?>,
        ): RunStep = RunStep(id, typedKeys(extra, *params))
    }
}

/**
 * The engine's batch command over typed steps, a list that may mix the generated ones with [RunStep]s an app
 * writes by hand: the steps run in order as one undo step named [label]. A step may name an earlier step's result
 * as the engine's batch syntax allows, by a value an app writes. A step whose documentation puts it in `run`
 * alone, [EngineCommands.batchStep] among them, fails the batch when the batch reaches it. When a step fails, an
 * [atomic] batch, the default, puts back the project, its history and its editor state, and nothing else; the
 * Android guide's "Opening a project" says what stays.
 *
 * @throws CraftException with whatever the engine refuses the batch with.
 */
public suspend fun EngineCommands.batchSteps(
    vararg namedOnly: NamedArguments,
    steps: List<RunStep>,
    label: JSONValue? = null,
    atomic: Boolean? = null,
    extra: Map<String, JSONValue>? = null,
): JSONValue = batch(steps = JSONValue.Array(steps.map { step -> step.envelope }), label = label, atomic = atomic, extra = extra)
