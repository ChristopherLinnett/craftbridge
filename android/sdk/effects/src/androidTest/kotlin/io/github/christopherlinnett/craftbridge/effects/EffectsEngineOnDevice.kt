// The plugin's own calls, run the way an app runs them: a started engine, a template built on the device
// and opened back, a text control and a photo set, a frame rendered, an export watched, the MCP line answered.

package io.github.christopherlinnett.craftbridge.effects

import android.content.Context
import io.github.christopherlinnett.craftbridge.core.CommandFailedException
import io.github.christopherlinnett.craftbridge.core.CraftColor
import io.github.christopherlinnett.craftbridge.core.Folders
import io.github.christopherlinnett.craftbridge.core.InternalErrorException
import io.github.christopherlinnett.craftbridge.core.IoException
import io.github.christopherlinnett.craftbridge.core.JSONValue
import io.github.christopherlinnett.craftbridge.core.NotFoundException
import io.github.christopherlinnett.craftbridge.core.jsonValue
import io.github.christopherlinnett.craftbridge.ffi.core.GpuChoice
import io.github.christopherlinnett.craftbridge.ffi.core.PixelFormat
import java.io.File

/** The frames of the template comp the checks build: AND-1b's export scale, so the render outlasts a
 * progress beat — one that finishes inside a single beat answers no total at all, and the progress
 * assertion would be luck, not a check — yet small enough to run in seconds on the shared emulator. */
private const val CHECK_FRAMES = 300

/** How the engine's own number reads inside a reply: this change's calls hand numbers back whole. */
private fun JSONValue.numberOrNull(): Double? = (this as? JSONValue.Number)?.value

/** The `comp` or `layer` one step of `run` answered, by the key that command names it under. */
private fun stepAnswer(
    results: JSONValue,
    step: Int,
    key: String,
): Double {
    val row = (results as? JSONValue.Array)?.values?.getOrNull(step) as? JSONValue.Object ?: error("step $step answered no row: $results")
    val answer = row.entries["result"] as? JSONValue.Object ?: error("step $step answered no result: $row")
    return answer.entries[key]?.numberOrNull() ?: error("step $step answered no `$key`: $answer")
}

internal fun startOn(context: Context): EffectsEngine = EffectsEngine.start(context, gpu = GpuChoice.CPU_ONLY)

/**
 * The value the instance of [card] holds in its control [name], as the engine's own `essential.instance`
 * reads it back: the one instance layer of the card's own composition, named by its place there.
 */
private suspend fun EffectsEngine.controlValue(
    card: TemplateInstance,
    name: String,
): JSONValue? {
    val answer = essential.instance(layer = "#1".jsonValue, extra = mapOf("comp" to card.comp))
    val controls = ((answer as? JSONValue.Object)?.entries?.get("controls") as? JSONValue.Array)?.values.orEmpty()
    val control = controls.filterIsInstance<JSONValue.Object>().firstOrNull { it.entries["name"] == name.jsonValue }
    return control?.entries?.get("value")
}

/** The text the instance of [card] holds in its text control [name], as [controlValue] reads it back. */
private suspend fun EffectsEngine.controlText(
    card: TemplateInstance,
    name: String,
): String? =
    when (val value = controlValue(card, name)) {
        is JSONValue.Text -> value.value
        is JSONValue.Object -> (value.entries["text"] as? JSONValue.Text)?.value
        else -> null
    }

/** The bytes a PNG starts with, which is how a check knows the frame it was handed is one. */
private val pngStart = byteArrayOf(0x89.toByte(), 'P'.code.toByte(), 'N'.code.toByte(), 'G'.code.toByte())

private fun engineChecksOnDevice(): List<Case> =
    listOf(
        Case("a started engine renders a PNG frame, answers an MCP line, and answers nothing after its shutdown") { context ->
            val engine = startOn(context)
            try {
                val results =
                    engine.run(
                        listOf(
                            RunStep(
                                "comp.new",
                                mapOf(
                                    "name" to "and1c check".jsonValue,
                                    "width" to 64.0.jsonValue,
                                    "height" to 48.0.jsonValue,
                                    "duration" to 1.0.jsonValue,
                                    "frameRate" to 30.0.jsonValue,
                                ),
                            ),
                            RunStep("layer.newText", mapOf("text" to "Sam".jsonValue)),
                        ),
                    )
                stepAnswer(results, 0, "comp")
                val picture = engine.frame()
                require(picture.data.size > pngStart.size) { "the frame answered ${picture.data.size} bytes" }
                require(picture.data.copyOfRange(0, pngStart.size).contentEquals(pngStart)) { "the frame is not PNG bytes" }
                require(
                    picture.width == 64u && picture.height == 48u,
                ) { "the frame is ${picture.width}x${picture.height}, not the comp's 64x48" }
                val answer = engine.mcp("""{"jsonrpc":"2.0","id":1,"method":"tools/list"}""")
                require(answer?.contains("tools") == true) { "the MCP line answered $answer" }
            } finally {
                engine.shutDown()
            }
            // The typed error the Swift engine's calls answer after its `shutDown()` too: `Internal`, in the
            // core's words.
            val after = runCatching { engine.frame() }.exceptionOrNull()
            require(after is InternalErrorException && after.detail == CLOSED_WORDS) {
                "a frame asked of the shut-down engine answered $after, not the core's Internal \"$CLOSED_WORDS\""
            }
        },
        Case("ending an engine twice is no error, and its recovery reads the same across the second ending") { context ->
            val engine = startOn(context)
            val first = engine.core.recovery()
            engine.shutDown()
            // The engine has stopped, so the second call ends nothing — and answers no error, as the
            // boundary promises of a stopping asked twice.
            engine.shutDown()
            require(engine.core.recovery() == first) {
                "the ending changed what the engine tells of its recovery: $first, then ${engine.core.recovery()}"
            }
        },
        Case("a template built on the device opens back, takes its control and exports its frames with progress") { context ->
            val cache = File(Folders.appDefault(context).cache)
            val template = File(cache, "and1c-check.ectemplate")
            val output = File(cache, "and1c-out.png")
            val written = {
                cache
                    .listFiles()
                    ?.filterNotNull()
                    ?.filter { file -> file.name.startsWith("and1c-out") }
                    .orEmpty()
            }
            written().forEach { it.delete() }
            template.delete()
            val engine = startOn(context)
            try {
                val results =
                    engine.run(
                        listOf(
                            RunStep(
                                "comp.new",
                                mapOf(
                                    "name" to "and1c card".jsonValue,
                                    "width" to 640.0.jsonValue,
                                    "height" to 360.0.jsonValue,
                                    "duration" to (CHECK_FRAMES / 30.0).jsonValue,
                                    "frameRate" to 30.0.jsonValue,
                                ),
                            ),
                            RunStep("layer.newText", mapOf("text" to "Hello".jsonValue)),
                        ),
                    )
                val comp = ItemReference.Number(stepAnswer(results, 0, "comp").toInt())
                val layer = ItemReference.Number(stepAnswer(results, 1, "layer").toInt())
                engine.essential.addProperty(comp = comp, layer = layer, path = "text/sourceText".jsonValue, name = "Name".jsonValue)
                engine.essential.exportTemplate(comp = comp.jsonValue, path = template.path.jsonValue)
                require(template.isFile) { "the template file was not written: ${template.path}" }

                val card = engine.templates.open(template.path)
                card.set("Name", "Sam".jsonValue)
                require(engine.controlText(card, "Name") == "Sam") { "the card's Name holds ${engine.controlText(card, "Name")}, not Sam" }
                // A second card becomes the active composition; a set of the first still lands on the first.
                val second = engine.templates.open(template.path)
                card.set("Name", "Ann".jsonValue)
                require(
                    engine.controlText(card, "Name") == "Ann",
                ) { "the first card's Name holds ${engine.controlText(card, "Name")}, not Ann" }
                require(
                    engine.controlText(second, "Name") == "Hello",
                ) { "the second card's Name holds ${engine.controlText(second, "Name")}, not the template's Hello" }
                val heard = mutableListOf<Pair<ULong, ULong>>()
                engine.export(
                    request = mapOf("comp" to card.comp, "output" to output.path.jsonValue, "format" to "png".jsonValue),
                    onProgress = { done, total, _ -> heard += done to total },
                )
                require(heard.isNotEmpty()) { "the template export reported no progress at all" }
                require(
                    heard.last().second == CHECK_FRAMES.toULong(),
                ) { "the last beat did not count the comp's $CHECK_FRAMES frames: $heard" }
                require(heard.all { it.second == 0uL || it.first <= it.second }) { "a beat counted more frames than its total: $heard" }
                val files = written()
                require(files.size == CHECK_FRAMES) { "the export wrote ${files.size} of $CHECK_FRAMES frames" }
                val frame = engine.frame(comp = card.comp)
                require(frame.data.size > pngStart.size) { "the card answered ${frame.data.size} bytes" }
            } finally {
                engine.shutDown()
                written().forEach { it.delete() }
                template.delete()
            }
        },
    )

/** The square, one second long, of the solid stills the media check renders and of the card it builds
 * from them; each `comp.new` makes its comp the active one, which the commands after it work in. */
private val square =
    mapOf("width" to 32.0.jsonValue, "height" to 32.0.jsonValue, "duration" to 1.0.jsonValue, "frameRate" to 30.0.jsonValue)

/** The one id an `exec` of [command] answers under [key]: a step's `comp` or `layer`, or an import's first item. */
internal suspend fun EffectsEngine.idOf(
    command: String,
    params: Map<String, JSONValue>,
    key: String,
): JSONValue {
    val answer = (exec(command, params) as? JSONValue.Object)?.entries.orEmpty()
    return (answer[key] as? JSONValue.Array)?.values?.firstOrNull() ?: answer[key] ?: error("`$command` answered no `$key`: $answer")
}

/** A still of one colour, rendered by the engine and written as a PNG to [file]: a photo the app's picker could hand over. */
private suspend fun EffectsEngine.stillInto(
    file: File,
    hex: String,
) {
    val comp = idOf("comp.new", square + mapOf("name" to "and1c $hex".jsonValue), "comp")
    layer.newSolid(color = CraftColor.Hex(hex))
    file.writeBytes(frame(comp = comp, time = 0.0).data)
}

/** A card template with one media control, Photo, over the still [photo], written to [template]. */
private suspend fun EffectsEngine.photoTemplate(
    photo: File,
    template: File,
) {
    val comp = idOf("comp.new", square + mapOf("name" to "and1c photo card".jsonValue), "comp")
    val item = idOf("file.import", mapOf("paths" to JSONValue.Array(listOf(photo.path.jsonValue))), "items")
    val layer = idOf("layer.addItem", mapOf("item" to item), "layer")
    exec("essential.addMedia", mapOf("layer" to layer, "name" to "Photo".jsonValue))
    essential.exportTemplate(comp = comp, path = template.path.jsonValue)
    require(template.isFile) { "the template file was not written: ${template.path}" }
}

/** What a refused call must leave as it was: the project, the card's controls and the whole history. */
private suspend fun EffectsEngine.projectState(card: TemplateInstance): List<JSONValue?> =
    listOf(
        (request("info", JSONValue.Object(emptyMap())) as? JSONValue.Object)?.entries?.get("project"),
        essential.instance(layer = "#1".jsonValue, extra = mapOf("comp" to card.comp)),
        exec("edit.history.list"),
    )

/**
 * The red, green and blue of the pixel at the middle of [comp]'s frame at [time], as the engine renders it: its
 * first frame unless told otherwise, the active comp's for no [comp] and the comp's current time for no [time].
 */
internal suspend fun EffectsEngine.middleOf(
    comp: JSONValue?,
    time: Double? = 0.0,
): List<Int> {
    val picture = frame(comp = comp, time = time, format = PixelFormat.RGBA8_STRAIGHT)
    val at = ((picture.height.toInt() / 2) * picture.width.toInt() + picture.width.toInt() / 2) * 4
    return (0 until 3).map { channel -> picture.data[at + channel].toInt() and 0xff }
}

/**
 * Runs [check] on an engine started on the device and a card it opened from a [photoTemplate] over a red still, handing it
 * a file of the app's cache for each name of [others], called `<tag>-<name>`, for the check to make what it needs of.
 * Every file the card and the check use is removed before the engine starts and once it has shut down, however the check
 * ends.
 */
private suspend fun withPhotoCard(
    context: Context,
    tag: String,
    others: List<String>,
    check: suspend (EffectsEngine, TemplateInstance, List<File>) -> Unit,
) {
    val cache = File(Folders.appDefault(context).cache)
    val red = File(cache, "$tag-red.png")
    val template = File(cache, "$tag.ectemplate")
    val named = others.map { name -> File(cache, "$tag-$name") }
    val made = listOf(red, template) + named
    made.forEach { it.deleteRecursively() }
    val engine = startOn(context)
    try {
        engine.stillInto(red, "#ff0000")
        engine.photoTemplate(red, template)
        check(engine, engine.templates.open(template.path), named)
    } finally {
        engine.shutDown()
        made.forEach { it.deleteRecursively() }
    }
}

/** §5's photo, set on a card the way an app sets it: a media control of a template given a file. */
private fun mediaChecksOnDevice(): List<Case> =
    listOf(
        Case("a card's media control takes a photo file: the file imports and the card shows it") { context ->
            withPhotoCard(context, "and1c-photo", listOf("blue.png")) { engine, card, (blue) ->
                engine.stillInto(blue, "#0000ff")
                val before = engine.middleOf(card.comp)
                require(
                    before[0] > 200 && before[2] < 50,
                ) { "the card shows ${before.joinToString()} before its photo is set, not the template's red" }
                card.set("Photo", blue)
                val after = engine.middleOf(card.comp)
                require(
                    after[2] > 200 && after[0] < 50,
                ) { "the card shows ${after.joinToString()} once its photo is set, not the blue photo" }
            }
        },
        Case("a card refuses a media file that does not import, in the template runner's words, and keeps its project") { context ->
            withPhotoCard(context, "and1c-refused", listOf("none.png", "empty")) { engine, card, (missing, empty) ->
                require(empty.mkdir()) { "the empty folder was not made: ${empty.path}" }
                val before = engine.projectState(card)
                val refusals =
                    listOf(
                        missing to "control `Photo`: cannot import ${missing.path}: ",
                        empty to "control `Photo`: ${empty.path} did not import as footage",
                    )
                for ((file, words) in refusals) {
                    val refused = runCatching { card.set("Photo", file) }.exceptionOrNull()
                    require(refused is CommandFailedException && refused.command == "file.import" && refused.detail.startsWith(words)) {
                        "${file.path} was answered $refused, not `file.import`'s refusal \"$words…\""
                    }
                    require(file != empty || refused.detail == words) { "${file.path} was refused as \"${refused.detail}\"" }
                    require(engine.projectState(card) == before) { "the refusal of ${file.path} changed the project" }
                }
            }
        },
        Case("an open the engine refuses leaves a card live: its project stays as it was, and its identity still sets it") { context ->
            withPhotoCard(context, "and1c-reopen", listOf("blue.png", "none.ecproj", "note.txt")) { engine, card, (blue, missing, note) ->
                engine.stillInto(blue, "#0000ff")
                note.writeText("no project")
                val before = engine.projectState(card)
                // A file that is not there, one whose text is no project, and one that holds no text.
                for (file in listOf(missing, note, blue)) {
                    val refused = runCatching { engine.file.open(path = file.path.jsonValue) }.exceptionOrNull()
                    require(refused is IoException || (refused is CommandFailedException && refused.command == "file.open")) {
                        "the open of ${file.path} answered $refused, not the engine's refusal of the file"
                    }
                    require(engine.projectState(card) == before) { "the refused open of ${file.path} changed the project" }
                }
                val item = engine.idOf("file.import", mapOf("paths" to JSONValue.Array(listOf(blue.path.jsonValue))), "items")
                card.set("Photo", item)
                val set = engine.controlValue(card, "Photo")
                require(set == item) { "`essential.set` left the card's Photo at $set, not $item" }
                val replaced = (card.set("Photo", blue) as? JSONValue.Object)?.entries?.get("item")
                val shown = engine.controlValue(card, "Photo")
                require(replaced != null && replaced != item && shown == replaced) {
                    "`template.setMedia` answered the item $replaced, and the card's Photo shows $shown"
                }
            }
        },
    )

/** The identity of the instance of an opened card, on a real engine: what names it, and how a use ends once its project is replaced. */
private fun identityChecksOnDevice(): List<Case> =
    listOf(
        Case("a use of an instance whose project was replaced is refused as the engine refuses its identity") { context ->
            withPhotoCard(context, "and1c-gone", listOf("blue.png", "none.png")) { engine, card, (blue, missing) ->
                engine.stillInto(blue, "#0000ff")
                // A use before the instance goes is taken: the card shows the photo.
                card.set("Photo", blue)
                // The identity the engine gave the instance, as the wrapper's one layer answers it.
                val wrapper = engine.exec("comp.info", mapOf("comp" to card.comp))
                val layer = ((wrapper as? JSONValue.Object)?.entries?.get("layers") as? JSONValue.Array)?.values?.firstOrNull()
                val identity = (layer as? JSONValue.Object)?.entries?.get("instance")
                require(identity is JSONValue.Number) { "the wrapper answered no instance identity: $wrapper" }
                // The project is replaced the way an app's File > New replaces it, through the `file` namespace.
                engine.file.newProject()
                val history = engine.exec("edit.history.list")
                // The engine's own refusal of that identity, asked through the generic door.
                val goneCall = mapOf("instance" to identity, "control" to "Photo".jsonValue, "value" to JSONValue.Number(2.0))
                val direct = runCatching { engine.exec("essential.set", goneCall) }.exceptionOrNull()
                require(direct is NotFoundException) { "the engine took a gone instance's identity: $direct" }
                val words = direct.detail
                // Every door refuses a use of the gone instance with the very `NotFound` the engine answers its identity
                // with: the instance is resolved before the file is imported, so neither a file the import would take
                // nor one it would refuse answers in its place.
                val refusals =
                    listOf(
                        "a media file" to runCatching { card.set("Photo", blue) }.exceptionOrNull(),
                        "a value" to runCatching { card.set("Photo", JSONValue.Number(2.0)) }.exceptionOrNull(),
                        "a file no import would take" to runCatching { card.set("Photo", missing) }.exceptionOrNull(),
                    )
                for ((use, refused) in refusals) {
                    require(refused is NotFoundException && refused.detail == words) {
                        "$use of the gone instance answered $refused, not the engine's own refusal: $words"
                    }
                }
                require(engine.exec("edit.history.list") == history) { "a refused use changed the project" }
            }
        },
    )

/** Wired into the run in `CraftBridgeInstrumentation`, after the boundary's own checks. */
internal val apiChecks: List<Case> = engineChecksOnDevice() + mediaChecksOnDevice() + identityChecksOnDevice()
