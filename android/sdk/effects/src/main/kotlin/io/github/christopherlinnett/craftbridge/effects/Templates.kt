// Opening a template, setting its controls and rendering it: §5's card, and the engine calls it lives
// on. The engine answers these as methods of its own table, not as commands of the `templates`
// namespace, so the calls are extensions of that namespace's generated type, beside the commands it
// generated, under names none of them has, and not members of EffectsEngine, whose `templates` the
// namespace already is (AGENTS.md §9).

package io.github.christopherlinnett.craftbridge.effects

import io.github.christopherlinnett.craftbridge.core.CommandFailedException
import io.github.christopherlinnett.craftbridge.core.CraftException
import io.github.christopherlinnett.craftbridge.core.JSONRepresentable
import io.github.christopherlinnett.craftbridge.core.JSONValue
import io.github.christopherlinnett.craftbridge.core.ProgressHandler
import io.github.christopherlinnett.craftbridge.core.ProjectReplacedException
import io.github.christopherlinnett.craftbridge.core.jsonValue
import java.io.File

/** The engine's template methods all name the template's own path and the values to put on its controls
 * as it opens. */
private fun templateFields(
    template: String,
    values: Map<String, JSONValue>,
): Map<String, JSONValue> = mapOf("template" to JSONValue.Text(template), "values" to JSONValue.Object(values))

/**
 * Open the `.ectemplate` at [template], applying [values] to its controls as it opens, and answer the
 * [TemplateInstance] they made: its composition to preview and export, the composition's layer that holds
 * the template, which the settings after the open name, and the template's text layers whose fonts this
 * phone lacks, the warnings §5 shows beside the card. The instance keeps the project's identity, read
 * before the open is sent: [TemplateInstance] says what becomes of an instance when that project is replaced.
 *
 * @throws CraftException with the engine's own answer, its refusal of a bad control value among them,
 * which it makes before it imports anything; and when the read of the project's identity fails, before
 * the open is sent.
 */
public suspend fun TemplatesCommands.open(
    template: String,
    values: Map<String, JSONValue> = emptyMap(),
): TemplateInstance {
    // Read before the open, so the identity is never a later project's than the ids the open answers.
    val openedUnder = projectEpoch(engine)
    val answer = engine.request("template.open", JSONValue.Object(templateFields(template, values)))
    val entries = (answer as? JSONValue.Object)?.entries.orEmpty()
    val comp = entries["comp"] as? JSONValue.Number ?: throw engineAnsweredBadly("`template.open` answered no composition")
    val instance = entries["instance"] as? JSONValue.Number ?: throw engineAnsweredBadly("`template.open` answered no instance")
    val warnings = (entries["warnings"] as? JSONValue.Array)?.values.orEmpty()
    return TemplateInstance(engine, comp, instance, warnings, openedUnder)
}

/**
 * Export the template at [template], with [values] applied as it opens, through the engine's render
 * request [output] — the format and files the plan's table gives — and hear every progress report the
 * engine makes in [onProgress]. The coroutine's cancel token reaches the engine, so cancelling the call
 * winds the render down and clears what it had written.
 *
 * @throws CraftException with whatever the engine answers the render request.
 */
public suspend fun TemplatesCommands.render(
    template: String,
    output: Map<String, JSONValue>,
    values: Map<String, JSONValue> = emptyMap(),
    onProgress: ProgressHandler,
): JSONValue =
    engine.requestWithProgress(
        "template.render",
        JSONValue.Object(templateFields(template, values) + mapOf("output" to JSONValue.Object(output))),
        onProgress,
    )

/**
 * An opened template: its composition, and the controls to fill before previewing or exporting it. Each
 * setting is one call naming the instance layer the open answered.
 *
 * An instance lives only with the project it was opened in. The open reads the project's `projectEpoch`
 * through `info` before it sends `template.open`, and the instance keeps it; every use — both [set]s
 * alike — reads the epoch again through `info` before it sends the instance's ids, and once it differs
 * fails with [ProjectReplacedException], having sent none of them. That refusal is how an app learns
 * the project it was opened against is gone: after a replacement its ids can name another project's
 * items, or nothing.
 *
 * The check is a request of its own, ahead of the use's, so it refuses a use that begins after a
 * replacement has finished. An open that a replacement overtakes keeps the epoch of the project before
 * it, so its instance refuses every use. That refusal says the old project is gone; it does not say
 * where the overtaken open's import went — the import, and the wrapper made around it, may stand in
 * the project that replaced it, and nothing takes them back. Before opening again, an app that cares
 * reads the compositions of the project now open, for the wrapper an earlier open left there. A
 * replacement that runs while a use is under way, between its check and its write, is not refused, and
 * the write reaches the new project: until the engine compares the epoch in the write itself, an app
 * that may replace the project while it uses an instance keeps the two from running at once.
 */
public class TemplateInstance internal constructor(
    private val engine: EffectsEngine,
    /** The composition the engine wrapped the template's instance in: what a frame, a preview and an export name. */
    public val comp: JSONValue.Number,
    /** The composition's layer that holds the template, as the open answered it: the layer each control is named on. */
    private val instance: JSONValue.Number,
    /** The text layers whose fonts this phone lacks, as the engine describes them: what §5 warns about. */
    public val warnings: List<JSONValue>,
    /** The project's epoch as `info` answered it just before the open was sent: the one value every use
     * compares, per this class's doc. */
    private val openedUnder: JSONValue,
) {
    /** The instance's own place in the project: its composition and the layer that holds it, named as
     * both doors name them — one writing of the naming, the §5 way, for the two doors to take. */
    private val place: List<Pair<String, JSONValue>> = listOf("comp" to comp, "layer" to instance)

    /** The guard every use passes first: the engine keeps an opened instance only for the life of its
     * project, and after a replacement the ids it holds can name another project's items, so the
     * refusal comes before any of them is sent. */
    private suspend fun projectStands() {
        if (projectEpoch(engine) != openedUnder) {
            throw ProjectReplacedException(REPLACED_PROJECT, REPLACED_PROJECT)
        }
    }

    /**
     * Set the template's control named [name] to [value], as the engine takes it for that control's kind.
     *
     * @throws CraftException when no control bears that name, or the value does not suit it.
     * @throws ProjectReplacedException where the class doc says a replaced project refuses a use,
     * having sent nothing.
     */
    public suspend fun set(
        name: String,
        value: JSONRepresentable,
    ): JSONValue {
        projectStands()
        return engine.command("essential.set", null, *place.toTypedArray(), "control" to name.jsonValue, "value" to value.jsonValue)
    }

    /**
     * Give the template's media control named [name] the image or video file [media] through the engine's
     * `template.setMedia`, which imports the file and points the control at it as a media value given to the
     * open is applied. A [File], not a path's text, so a text value meant for a text control can never be
     * read as a file to import.
     *
     * @throws CraftException when the engine refuses the file or the control, in its own words.
     * @throws ProjectReplacedException as the other [set] does, before the file is looked at.
     */
    public suspend fun set(
        name: String,
        media: File,
    ): JSONValue {
        projectStands()
        return try {
            engine.request(
                "template.setMedia",
                JSONValue.Object(place.toMap() + mapOf("control" to name.jsonValue, "path" to JSONValue.Text(media.path))),
            )
        } catch (refused: CommandFailedException) {
            // A refused file is told as the import's own detail: its detail already names the file and the
            // control, and standing the command in front of it would only repeat what `command` already holds.
            // Every other refusal, the control's among them, keeps the sentence the core answers it with.
            if (refused.command != "file.import") throw refused
            throw CommandFailedException(refused.command, refused.detail, refused.step, refused.detail)
        }
    }
}

/** The one read of the project's identity: `info` answers the epoch of the project whose state it
 * reads, and a use of an opened instance compares it with the epoch that instance was opened under.
 * The engine answers it beside every read of the state; an answer that carries none is the engine
 * answering badly, read the way the open reads its own answer. */
private suspend fun projectEpoch(engine: EffectsEngine): JSONValue {
    val entries = (engine.request("info", JSONValue.Object(emptyMap())) as? JSONValue.Object)?.entries.orEmpty()
    return entries["projectEpoch"] as? JSONValue.Number ?: throw engineAnsweredBadly("`info` answered no project epoch")
}

/** The sentence every use of an instance whose project was replaced answers with, the one the Swift
 * sibling gives too, so an app's user hears it alike on either platform. */
private const val REPLACED_PROJECT =
    "the project this instance was opened in has been replaced: the ids it holds now name another project's items, or nothing"
