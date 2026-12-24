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
import io.github.christopherlinnett.craftbridge.core.NotFoundException
import io.github.christopherlinnett.craftbridge.core.ProgressHandler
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
 * [TemplateInstance] they made: its composition to preview and export, the identity the engine gave the
 * instance, which the settings after the open name, and the template's text layers whose fonts this phone
 * lacks, the warnings §5 shows beside the card.
 *
 * @throws CraftException with the engine's own answer, its refusal of a bad control value among them,
 * which it makes before it imports anything.
 */
public suspend fun TemplatesCommands.open(
    template: String,
    values: Map<String, JSONValue> = emptyMap(),
): TemplateInstance {
    val answer = engine.request("template.open", JSONValue.Object(templateFields(template, values)))
    val entries = (answer as? JSONValue.Object)?.entries.orEmpty()
    val comp = entries["comp"] as? JSONValue.Number ?: throw engineAnsweredBadly("`template.open` answered no composition")
    // A number, or null for a template with no control an instance can set, which the engine gives no identity.
    val instance =
        entries["instance"]?.takeIf { it is JSONValue.Number || it is JSONValue.Null }
            ?: throw engineAnsweredBadly("`template.open` answered no instance")
    val warnings = (entries["warnings"] as? JSONValue.Array)?.values.orEmpty()
    return TemplateInstance(engine, comp, instance, warnings)
}

/**
 * Export the template at [template], with [values] applied as it opens, through the engine's render
 * request [output] — the format and files the plan's table gives — and hear every progress report the
 * engine makes in [onProgress]. The coroutine's cancel token reaches the engine, so cancelling the call
 * winds the render down and clears what it had written. The answer's `warnings` name the template's layers
 * whose font the phone lacks and, where `allowMissingEffects` let the render leave effects out, those that
 * lost one. Once the render has started, the instance it made stays in the project, as the active
 * composition, however the render ends; a render refused before that leaves the project and its undo history
 * as they were.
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
 * setting is one call naming the instance by the identity the engine gave it, and only by that: the engine
 * refuses a use of an instance that has gone — its project replaced, or an undo, a history jump or a delete
 * removed it — with [NotFoundException], in its own words, and changes nothing. A template none of whose
 * controls an instance can set opens with no identity, and every use of it is refused with
 * [NotFoundException], in the words the engine refuses a control it lacks with, having sent nothing.
 */
public class TemplateInstance internal constructor(
    private val engine: EffectsEngine,
    /** The composition the engine wrapped the template's instance in: what a frame, a preview and an export name. */
    public val comp: JSONValue.Number,
    /** The instance's identity, as the open answered it: a number, or null when the template has no control an
     * instance can set. */
    private val instance: JSONValue,
    /** The text layers whose fonts this phone lacks, as the engine describes them: what §5 warns about. */
    public val warnings: List<JSONValue>,
) {
    /** The identity every use names, or the refusal of a use of the control [name] on an instance with none: in
     * the words `essential.set` refuses a control the instance lacks with, its list of the controls there are
     * empty, the sentence the Swift sibling gives too, so an app's user hears it alike on either platform. */
    private fun identity(name: String): JSONValue.Number {
        val words = "essential.set: no control named `$name` (controls: )"
        return instance as? JSONValue.Number ?: throw NotFoundException(words, words)
    }

    /**
     * Set the template's control named [name] to [value], as the engine takes it for that control's kind.
     *
     * @throws CraftException when no control bears that name, the value does not suit it, or the instance
     * has gone, in the engine's own words.
     */
    public suspend fun set(
        name: String,
        value: JSONRepresentable,
    ): JSONValue = engine.essential.set(instance = identity(name), control = ItemReference.Name(name), value = value.jsonValue)

    /**
     * Give the template's media control named [name] the image or video file [media] through the engine's
     * `template.setMedia`, which imports the file and points the control at it as a media value given to the
     * open is applied. A [File], not a path's text, so a text value meant for a text control can never be
     * read as a file to import.
     *
     * @throws CraftException when the engine refuses the file, the control or the instance, in its own words.
     */
    public suspend fun set(
        name: String,
        media: File,
    ): JSONValue {
        val instance = identity(name)
        return try {
            engine.request(
                "template.setMedia",
                JSONValue.Object(mapOf("instance" to instance, "control" to name.jsonValue, "path" to JSONValue.Text(media.path))),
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
