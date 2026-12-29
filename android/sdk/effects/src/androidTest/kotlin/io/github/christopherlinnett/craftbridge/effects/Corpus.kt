// The conformance corpus as Kotlin reads it: `conformance/effects/corpus.toml`, the one file every runner
// reads, parsed by a TOML reader and never copied, so a scenario is written once. The model is strict, as
// the desktop runner's and the Swift one's are: a key or a kind the runner does not read is refused, never
// ignored, so a check the corpus gains cannot go unrun here.

package io.github.christopherlinnett.craftbridge.effects

import io.github.christopherlinnett.craftbridge.core.InternalErrorException
import io.github.christopherlinnett.craftbridge.core.JSONValue
import org.tomlj.Toml
import org.tomlj.TomlArray
import org.tomlj.TomlTable
import java.math.BigDecimal
import java.math.MathContext
import java.math.RoundingMode

/** A failure of the runner, not of the plug-in: the scenario cannot be judged. */
internal class RunnerFailure(
    val description: String,
) : Exception(description)

/** Which sides of the corpus run a scenario. */
internal enum class Sides {
    BOTH,
    ORACLE,
    PLUGIN,
    ;

    /** Whether the plug-in side, the one a phone runs, takes part. */
    val runsPlugin: Boolean get() = this != ORACLE
}

/** A file a scenario starts with. */
internal data class Fixture(
    /** Relative to the corpus file's folder. */
    val from: String,
    /** Relative to the scenario's folder. */
    val to: String,
    /** The file's text says `<container>` where the scenario's folder goes. */
    val namesContainer: Boolean,
)

/** How the plug-in's app is built for one step. */
internal data class Host(
    /** The plug-in folder the app names, relative to the scenario's folder; plug-ins are off without one. */
    val plugins: String?,
    /** The app is handed the GPU. */
    val gpu: Boolean,
)

/**
 * How a call that reports progress is stopped: the listener asks to stop once this fraction of the frames
 * is done, and without one the call runs to its end.
 */
internal data class Stop(
    /** The fraction of the frames at which the listener stops the call, if it does. */
    val cancelAt: Double?,
) {
    /**
     * Whether the listener stops the call at [done] of [total] frames. A call that has not said how many
     * frames it has is not stopped, since half of nothing is no place to stop at.
     */
    fun stops(
        done: ULong,
        total: ULong,
    ): Boolean = cancelAt != null && total > 0uL && done.toDouble() >= cancelAt * total.toDouble()
}

/** A frame's format: PNG as the engine encodes it, or straight 8-bit RGBA written out as a PNG. */
internal enum class FrameFormat {
    PNG,
    RGBA8,
}

/** One call on the plug-in's app. */
internal sealed class Call {
    /**
     * A request of the engine's method table, with the files whose text it takes as parameters, the way its
     * progress is heard when it reports any, and the parameters it takes from the answer of the request just
     * before it in its step, each a reference by its pointer (RFC 6901) in that answer.
     */
    data class Request(
        val method: String,
        val params: JSONValue,
        val files: Map<String, String>,
        val progress: Stop?,
        val fromAnswer: Map<String, String>,
    ) : Call()

    /** A frame, written to [out]. */
    data class Frame(
        val params: JSONValue,
        val format: FrameFormat,
        val out: String,
    ) : Call()

    /** Every line of the step's input, each reply a document of the output. */
    data object Mcp : Call()
}

/**
 * One step: what the oracle runs (`args` and `fails`, which a phone does not read) and the calls the plug-in makes to
 * do the same. The background tasks its calls leave under way (`under_way`) are the desktop runner's to hold, so a
 * phone does not read their count either, and lets them run on.
 */
internal data class Step(
    /** Lines `mcp` answers. */
    val stdin: List<String>,
    val host: Host?,
    val calls: List<Call>,
)

/**
 * The value at a pointer (RFC 6901) in the JSON document a step printed equals [equals], holds [length] items, or is
 * a string that holds the text [contains]. A figure of the pin is named in place of either of the first two, and once
 * the corpus is read its value is there ([resolved]).
 */
internal data class Expect(
    val step: Int,
    /** Which document of the step's output, from 0: `mcp` prints one per reply. */
    val output: Int,
    val pointer: String,
    val equals: JSONValue?,
    val equalsFigure: String?,
    val length: Int?,
    val lengthFigure: String?,
    val contains: String?,
) {
    /**
     * The expectation, held to state one thing, with the value the object [figures] holds for a figure it names in
     * [equals] or [length], so no check of a step knows of a figure. `runner-rules.toml` beside the corpus holds what
     * is refused, word for word.
     */
    fun resolved(figures: JSONValue): Expect {
        if (listOfNotNull(equals, equalsFigure, length, lengthFigure, contains).size != 1) {
            throw RunnerFailure("it needs exactly one of `equals`, `equals_figure`, `length`, `length_figure` and `contains`")
        }

        fun value(name: String): JSONValue =
            (figures as? JSONValue.Object)?.entries?.get(name)
                ?: throw RunnerFailure("no figure of the pin is named ${JSONValue.Text(name).shown}")

        fun items(name: String): Int =
            (value(name) as? JSONValue.Number)?.value?.let { count -> count.toInt().takeIf { it >= 0 && it.toDouble() == count } }
                ?: throw RunnerFailure("the figure ${JSONValue.Text(name).shown} is no number of items")
        return copy(equals = equalsFigure?.let(::value) ?: equals, length = lengthFigure?.let(::items) ?: length)
    }
}

/** The two sides' output of a step compared: the oracle's, so a phone has no side to compare with. */
internal data class Same(
    val step: Int,
    /** Every pointer the rule names, in order: what it leaves out, and where it looks for entries and for a document a string holds. */
    val pointers: List<String>,
)

/**
 * How far two PNGs' straight RGBA pixels may be apart: a pixel is over when any channel is more than
 * [levels] from the reference's, no more than [allowedFraction] of the pixels may be over, and no channel
 * may be more than [cap] from it. The defaults are the corpus's, as the desktop runner reads them.
 */
internal data class Tolerance(
    val levels: Int,
    val allowedFraction: Double,
    val cap: Int,
)

/** A comparison of two files the steps wrote: `reference` the oracle's, [actual] the plug-in's. */
internal data class Compare(
    val actual: String,
    /**
     * The two PNGs' pixels held to a tolerance, the compositor's rule for a render on the GPU against the
     * CPU's, or null for any other kind of comparison.
     */
    val pixels: Tolerance?,
)

/** The names a folder holds when the steps are done, and no others. */
internal data class Folder(
    /** Relative to the scenario's folder, `.` the folder itself. */
    val path: String,
    val holds: List<String>,
)

/** One scenario: its steps, and what to check after them. */
internal data class Scenario(
    /** The plan's identifier (`T5`), which every failure names. */
    val id: String,
    val title: String,
    val sides: Sides,
    /** Files put in the folder before the first step. */
    val fixtures: List<Fixture>,
    val steps: List<Step>,
    /** Values the step outputs must hold. */
    val expects: List<Expect>,
    /** Outputs the two sides must print alike: the oracle's, so held on the desktop. */
    val sames: List<Same>,
    /** Files the sides must hold alike, the oracle's against the plug-in's: held on the desktop. */
    val compares: List<Compare>,
    /** The names the folders must hold. */
    val folders: List<Folder>,
) {
    /** The id and the title, which a check is reported under. */
    val checkName: String get() = "$id: $title"
}

/** The corpus: its scenarios, in the order the file has them. */
internal data class Corpus(
    val scenarios: List<Scenario>,
)

/**
 * A table of the corpus, read once every key it holds is one the runner reads: a key it does not read is a
 * check or a setting it would silently leave out.
 */
internal class Table(
    value: JSONValue,
    known: Set<String>,
) {
    private val entries: Map<String, JSONValue> =
        (value as? JSONValue.Object)?.entries ?: throw RunnerFailure("the corpus holds ${value.shown} where a table belongs")

    init {
        val unknown = entries.keys.filter { it !in known }.minOrNull()
        if (unknown != null) {
            throw RunnerFailure("the runner does not read the key `$unknown`")
        }
    }

    fun value(key: String): JSONValue? = entries[key]

    fun required(key: String): JSONValue = entries[key] ?: throw RunnerFailure("the corpus lacks the key `$key`")

    fun text(key: String): String = textOrNull(key) ?: throw RunnerFailure("the corpus lacks the key `$key`")

    fun textOrNull(key: String): String? =
        when (val value = entries[key]) {
            null -> null
            is JSONValue.Text -> value.value
            else -> throw RunnerFailure("the key `$key` holds ${value.shown}, not a string")
        }

    fun number(key: String): Double? =
        when (val value = entries[key]) {
            null -> null
            is JSONValue.Number -> value.value
            else -> throw RunnerFailure("the key `$key` holds ${value.shown}, not a number")
        }

    fun int(key: String): Int? = number(key)?.let { whole(key, it) }

    /**
     * A channel's level, 0 to 255, as the desktop and Swift runners read a tolerance and a cap: a tolerance
     * past the last level would let every pixel through.
     */
    fun level(key: String): Int? =
        int(key)?.also { level ->
            if (level !in 0..MAX_LEVEL) {
                throw RunnerFailure("the key `$key` holds $level, not a level from 0 to $MAX_LEVEL")
            }
        }

    /** The entries of the table at [key], none when the key is not there. */
    fun entriesOf(key: String): Map<String, JSONValue> =
        when (val value = entries[key]) {
            null -> emptyMap()
            is JSONValue.Object -> value.entries
            else -> throw RunnerFailure("the key `$key` holds ${value.shown}, not a table")
        }

    /**
     * The texts of the table at [key] by their names, none when the key is not there: each the [what] its [entry]
     * holds, and an entry holding anything else refused as such.
     */
    fun textsOf(
        key: String,
        entry: String,
        what: String,
    ): Map<String, String> =
        entriesOf(key).mapValues { (name, text) ->
            (text as? JSONValue.Text)?.value ?: throw RunnerFailure("the $entry `$name` holds ${text.shown}, not $what")
        }

    fun flag(key: String): Boolean? =
        when (val value = entries[key]) {
            null -> null
            is JSONValue.Bool -> value.value
            else -> throw RunnerFailure("the key `$key` holds ${value.shown}, not a boolean")
        }

    fun texts(key: String): List<String>? =
        when (val value = entries[key]) {
            null -> {
                null
            }

            is JSONValue.Array -> {
                value.values.map { (it as? JSONValue.Text)?.value ?: throw RunnerFailure("the key `$key` holds ${it.shown}, not a string") }
            }

            else -> {
                throw RunnerFailure("the key `$key` holds ${value.shown}, not an array")
            }
        }

    fun <T> tables(
        key: String,
        read: (JSONValue) -> T,
    ): List<T> =
        when (val value = entries[key]) {
            null -> emptyList()
            is JSONValue.Array -> value.values.map(read)
            else -> throw RunnerFailure("the key `$key` holds ${value.shown}, not an array of tables")
        }
}

/** The highest level of an 8-bit channel. */
private const val MAX_LEVEL = 255

private fun whole(
    key: String,
    number: Double,
): Int = number.toInt().takeIf { it.toDouble() == number } ?: throw RunnerFailure("the key `$key` holds $number, not a whole number")

/**
 * The kind a table names and the table read with the keys that kind reads. The keys any kind reads are
 * checked first, so the kind itself can be read, and a kind the runner does not read is refused by name.
 */
private fun tableOf(
    value: JSONValue,
    kinds: Map<String, Set<String>>,
): Pair<String, Table> {
    val kind = Table(value, kinds.values.flatten().toSet()).text("kind")
    val known = kinds[kind] ?: throw RunnerFailure("the runner does not read the kind `$kind`")
    return kind to Table(value, known)
}

/**
 * [path], one the corpus names, as a path relative to the scenario's folder, which every one is: `<container>` in it is
 * that folder.
 */
private fun relative(path: String): String = path.replace(CONTAINER, ".")

private fun decodeHost(value: JSONValue): Host {
    val table = Table(value, setOf("plugins", "gpu"))
    return Host(table.textOrNull("plugins")?.let(::relative), table.flag("gpu") ?: false)
}

private fun decodeStop(value: JSONValue): Stop = Stop(Table(value, setOf("cancel_at")).number("cancel_at"))

/** The call [value] holds, as the model reads it: the scenario that holds it refuses it as [refusal] says. */
private fun decodeCall(value: JSONValue): Call {
    val (kind, table) =
        tableOf(
            value,
            mapOf(
                "request" to setOf("kind", "method", "params", "files", "progress", "from_answer"),
                "frame" to setOf("kind", "params", "format", "out"),
                "mcp" to setOf("kind"),
            ),
        )
    val params = table.value("params") ?: JSONValue.Object(emptyMap())
    return when (kind) {
        "request" -> {
            Call.Request(
                method = table.text("method"),
                params = params,
                files = table.textsOf("files", "file", "a path").mapValues { relative(it.value) },
                progress = table.value("progress")?.let(::decodeStop),
                fromAnswer = table.textsOf("from_answer", "parameter", "a pointer"),
            )
        }

        "frame" -> {
            Call.Frame(
                params = params,
                format =
                    when (val format = table.text("format")) {
                        "png" -> FrameFormat.PNG
                        "rgba8" -> FrameFormat.RGBA8
                        else -> throw RunnerFailure("the runner does not read the frame format `$format`")
                    },
                out = relative(table.text("out")),
            )
        }

        else -> {
            Call.Mcp
        }
    }
}

private fun decodeStep(value: JSONValue): Step {
    val table = Table(value, setOf("args", "stdin", "fails", "under_way", "host", "call"))
    return Step(
        stdin = table.texts("stdin").orEmpty(),
        host = table.value("host")?.let(::decodeHost),
        calls = table.tables("call", ::decodeCall),
    )
}

internal fun decodeExpect(value: JSONValue): Expect {
    val table = Table(value, setOf("step", "output", "pointer", "equals", "equals_figure", "length", "length_figure", "contains"))
    return Expect(
        step = table.int("step") ?: throw RunnerFailure("the corpus lacks the key `step`"),
        output = table.int("output") ?: 0,
        pointer = table.text("pointer"),
        equals = table.value("equals"),
        equalsFigure = table.textOrNull("equals_figure"),
        length = table.int("length"),
        lengthFigure = table.textOrNull("length_figure"),
        contains = table.textOrNull("contains"),
    )
}

private fun decodeSame(value: JSONValue): Same {
    val (_, table) =
        tableOf(
            value,
            mapOf(
                "output" to setOf("kind", "step", "omit", "entries", "within"),
                "timings" to setOf("kind", "step"),
            ),
        )
    val places = table.tables("entries") { pointersAt(it, "key", "prefix") } + table.tables("within") { pointersAt(it) }
    return Same(
        step = table.int("step") ?: throw RunnerFailure("the corpus lacks the key `step`"),
        pointers = table.texts("omit").orEmpty() + places.flatten(),
    )
}

/**
 * The pointers of one place a comparison looks in, where it looks and then what it leaves out there, its table holding
 * the texts [others] beside them.
 */
private fun pointersAt(
    value: JSONValue,
    vararg others: String,
): List<String> {
    val table = Table(value, setOf("pointer", "omit", *others))
    others.forEach(table::text)
    return listOf(table.text("pointer")) + (table.texts("omit") ?: throw RunnerFailure("the corpus lacks the key `omit`"))
}

private fun decodeCompare(value: JSONValue): Compare {
    val (kind, table) =
        tableOf(
            value,
            mapOf(
                "identical" to setOf("kind", "actual", "reference"),
                "json" to setOf("kind", "actual", "reference"),
                "frames" to setOf("kind", "actual", "reference", "actual_frame", "reference_frame", "exact"),
                "pixels" to setOf("kind", "actual", "reference", "tolerance", "allowed_fraction", "cap"),
            ),
        )
    val actual = table.text("actual")
    if (kind != "pixels") {
        return Compare(actual, null)
    }
    val levels = table.level("tolerance") ?: 0
    return Compare(actual, Tolerance(levels, table.number("allowed_fraction") ?: 0.0, table.level("cap") ?: levels))
}

internal fun decodeFolder(value: JSONValue): Folder {
    val table = Table(value, setOf("path", "holds"))
    return Folder(table.text("path"), table.texts("holds") ?: throw RunnerFailure("the corpus lacks the key `holds`"))
}

private fun decodeFixture(value: JSONValue): Fixture {
    val table = Table(value, setOf("from", "to", "names_container"))
    return Fixture(table.text("from"), table.text("to"), table.flag("names_container") ?: false)
}

/**
 * The scenario [value] holds, refused for its first expectation that does not resolve with [figures]
 * ([Expect.resolved]), then for its first call that [refusal] refuses, then for its first expectation whose pointer
 * RFC 6901 does not allow ([pointerTokens]) or that looks for an empty text, then for the first such pointer of a
 * comparison, each refusal naming the scenario and where in it the refused text stands. So no scenario meets a
 * malformed pointer, or a figure's name for its value, when it runs, and none states an expectation that checks
 * nothing.
 */
private fun decodeScenario(
    value: JSONValue,
    figures: JSONValue,
): Scenario {
    val table = Table(value, setOf("id", "title", "sides", "fixture", "step", "expect", "same", "compare", "folder"))
    val scenario =
        Scenario(
            id = table.text("id"),
            title = table.text("title"),
            sides =
                when (val sides = table.textOrNull("sides") ?: "both") {
                    "both" -> Sides.BOTH
                    "oracle" -> Sides.ORACLE
                    "plugin" -> Sides.PLUGIN
                    else -> throw RunnerFailure("the runner does not read the sides `$sides`")
                },
            fixtures = table.tables("fixture", ::decodeFixture),
            steps = table.tables("step", ::decodeStep),
            expects = table.tables("expect", ::decodeExpect),
            sames = table.tables("same", ::decodeSame),
            compares = table.tables("compare", ::decodeCompare),
            folders = table.tables("folder", ::decodeFolder),
        )
    val placeOf = { expect: Expect -> "${scenario.id}: the expectation of step ${expect.step}" }
    val expects = scenario.expects.map { expect -> placed(placeOf(expect)) { expect.resolved(figures) } }
    scenario.steps.forEachIndexed { index, step ->
        step.calls.forEachIndexed { place, call ->
            refusal(call, afterRequest = step.calls.getOrNull(place - 1) is Call.Request)?.let {
                throw RunnerFailure("${scenario.id}: step $index, call $place: $it")
            }
        }
    }
    for (expect in expects) {
        placed(placeOf(expect)) {
            pointerTokens(expect.pointer)
            if (expect.contains == "") throw RunnerFailure("`contains` is empty, which every string holds")
        }
    }
    for (same in scenario.sames) {
        placed("${scenario.id}: the comparison of step ${same.step}") { same.pointers.forEach(::pointerTokens) }
    }
    return scenario.copy(expects = expects)
}

/** What [read] answers, its refusal said to stand at [place]. */
private fun <T> placed(
    place: String,
    read: () -> T,
): T =
    try {
        read()
    } catch (refused: RunnerFailure) {
        throw RunnerFailure("$place: ${refused.description}")
    }

/**
 * The JSON value a TOML value of [file] holds. A date or time, which JSON has no value for, is refused, neither the
 * corpus nor the baseline having one.
 */
private fun jsonOf(
    value: Any?,
    file: String,
): JSONValue =
    when (value) {
        is Boolean -> JSONValue.Bool(value)
        is Long -> JSONValue.Number(value.toDouble())
        is Double -> JSONValue.Number(value)
        is String -> JSONValue.Text(value)
        is TomlArray -> JSONValue.Array(value.toList().map { jsonOf(it, file) })
        is TomlTable -> jsonOf(value.toMap(), file)
        is List<*> -> JSONValue.Array(value.map { jsonOf(it, file) })
        is Map<*, *> -> JSONValue.Object(value.entries.associate { (key, entry) -> key.toString() to jsonOf(entry, file) })
        else -> throw RunnerFailure("$file holds a TOML value JSON has none for: $value")
    }

/** The TOML document [text] holds, as the JSON value the model reads, its failures naming it as [file]. */
internal fun tomlDocument(
    text: String,
    file: String = "the corpus",
): JSONValue {
    val parsed = Toml.parse(text)
    if (parsed.hasErrors()) {
        throw RunnerFailure("$file is not TOML: ${parsed.errors().joinToString("; ") { it.toString() }}")
    }
    return jsonOf(parsed.toMap(), file)
}

/** The figures of the pin [text] holds as JSON. Text that is not JSON is the runner's failure, as a corpus that is not TOML is. */
internal fun figuresOf(text: String): JSONValue =
    try {
        jsonValueOf(text)
    } catch (notJson: InternalErrorException) {
        throw RunnerFailure("the figures of the pin are not JSON").apply { addSuppressed(notJson) }
    }

/** The corpus [text] holds, parsed as TOML, each figure of the pin it names given its value in [figures]. */
internal fun corpusOf(
    text: String,
    figures: JSONValue = JSONValue.Object(emptyMap()),
): Corpus {
    val table = Table(tomlDocument(text), setOf("scenario"))
    return Corpus(table.tables("scenario") { decodeScenario(it, figures) })
}

/**
 * The value's canonical text, as every runner writes a value in a failure: `runner-rules.toml` beside the corpus describes
 * it and holds it case by case, which every runner's tests hold theirs to.
 */
internal val JSONValue.shown: String
    get() =
        when (this) {
            is JSONValue.Number -> {
                fewestDigits(value).stripTrailingZeros().toPlainString()
            }

            is JSONValue.Array -> {
                values.joinToString(",", "[", "]") { it.shown }
            }

            is JSONValue.Object -> {
                val members = entries.toSortedMap(scalarOrder).entries
                members.joinToString(",", "{", "}") { (key, value) -> "${JSONValue.Text(key).shown}:${value.shown}" }
            }

            else -> {
                jsonText(this)
            }
        }

/** The digits no double needs more than to be read back. */
private const val MOST_DIGITS = 17

/**
 * [number] in the fewest digits that read back as it, which `Double.toString` writes only on the later releases of
 * Android. They are its nearest of that length, the even of two as near, or, at a power of two, whose neighbours are not
 * equally far, the one past it.
 */
private fun fewestDigits(number: Double): BigDecimal {
    val exact = BigDecimal(number)
    return (1..MOST_DIGITS)
        .asSequence()
        .flatMap { digits -> listOf(RoundingMode.HALF_EVEN, RoundingMode.UP).map { exact.round(MathContext(digits, it)) } }
        .first { it.toDouble() == number }
}

/**
 * The value at [pointer] (RFC 6901), if the document holds one: the one resolver of a pointer the runners here have,
 * over the tokens [pointerTokens] reads. A member of an object is named by its key, and an item of an array by its
 * [arrayIndex].
 *
 * @throws RunnerFailure for a text that is no pointer, which the corpus's reader refuses before any scenario runs.
 */
internal fun JSONValue.valueAt(pointer: String): JSONValue? =
    pointerTokens(pointer).fold(this as JSONValue?) { found, token ->
        when (found) {
            is JSONValue.Object -> found.entries[token]
            is JSONValue.Array -> arrayIndex(token)?.let { found.values.getOrNull(it) }
            else -> null
        }
    }

/**
 * The reference tokens [pointer] names (RFC 6901), in order, each with its escapes read: the one parser of a pointer the
 * runners here have. The empty pointer names the whole document and has none; any other starts with a slash, and each
 * slash begins a token. In a token a `~` stands only in `~0`, a tilde, and `~1`, a slash, so a `~` followed by anything
 * else or by nothing is refused rather than read as itself, which would let a malformed pointer name a key that holds
 * that text; `~1` is read before `~0`, as RFC 6901 §4 orders it.
 *
 * @throws RunnerFailure naming the pointer and why RFC 6901 refuses it, in the words every runner's reader refuses it with.
 */
internal fun pointerTokens(pointer: String): List<String> {
    if (pointer.isEmpty()) return emptyList()

    fun refused(why: String) = RunnerFailure("${jsonText(JSONValue.Text(pointer))} is no RFC 6901 pointer: $why")
    if (!pointer.startsWith("/")) throw refused("it neither is empty nor starts with a slash")
    return pointer.drop(1).split("/").map { token ->
        if (!token.split("~").drop(1).all { it.startsWith('0') || it.startsWith('1') }) {
            throw refused("a ~ in it is followed by neither 0 nor 1")
        }
        token.replace("~1", "/").replace("~0", "~")
    }
}

/** Why RFC 6901 refuses [pointer], in [pointerTokens]' words, or null when it allows it. */
private fun pointerRefusal(pointer: String): String? =
    try {
        pointerTokens(pointer)
        null
    } catch (refused: RunnerFailure) {
        refused.description
    }

/**
 * The index into an array [token] names (RFC 6901): `0`, or ASCII digits with no leading zero, never with a sign;
 * null for any other token. Kotlin's own reading of a number takes a sign, leading zeros and the digits of every
 * script, none of which names an item to the desktop runner's `serde_json`.
 */
private fun arrayIndex(token: String): Int? =
    token.takeIf { it.isNotEmpty() && it.all { digit -> digit in '0'..'9' } && (it == "0" || !it.startsWith('0')) }?.toIntOrNull()

/**
 * Why every runner refuses [call] when it reads the corpus, if it does, where [afterRequest] says whether the call just
 * before it in its step, as the corpus writes the step, is a request. A call takes from an answer only there, so no
 * runner tells at run time which call answered last, and one that leaves a frame or a line of MCP out of a step
 * cannot reach back past it. And an argument's name is ASCII: a top key of its `params`, of its `from_answer` and of
 * its `files`, whose keys name the parameters the files' texts are given as, the first outside ASCII in the order of
 * its Unicode scalars named. Two ASCII names are one name only when they are the same text, so no runner's map can
 * take two of them for one, which a platform that compares text by canonical equivalence does with two spellings of
 * an accent; a key inside an argument's value is data, and is passed as written. And a pointer it takes from an answer
 * by is one RFC 6901 allows ([pointerTokens]), the first that is not in the order of the names refused, so no runner
 * meets a malformed pointer when it runs a step, and none reads one as a key that holds its text. `from-answer.toml`
 * beside the corpus holds the three refusals word for word, the first first.
 */
private fun refusal(
    call: Call,
    afterRequest: Boolean,
): String? {
    val (said, params, named) =
        when (call) {
            is Call.Request -> Triple(call.method, call.params, call.fromAnswer.keys + call.files.keys)
            is Call.Frame -> Triple("frame", call.params, emptySet())
            else -> return null
        }
    if (call is Call.Request && call.fromAnswer.isNotEmpty() && !afterRequest) {
        return "`$said`: a call takes from an answer only straight after a request"
    }
    val argued = (params as? JSONValue.Object)?.entries?.keys.orEmpty()
    val name = (named + argued).filter { name -> name.any { it.code > 0x7F } }.minWithOrNull(scalarOrder)
    if (name != null) {
        return "`$said`: the parameter name ${jsonText(JSONValue.Text(name))} is not ASCII"
    }
    val taking = (call as? Call.Request)?.fromAnswer.orEmpty().toSortedMap(scalarOrder)
    return taking.firstNotNullOfOrNull { (taken, pointer) ->
        pointerRefusal(pointer)?.let { "`$said`: the parameter ${jsonText(JSONValue.Text(taken))}: $it" }
    }
}

/**
 * Orders texts by their Unicode scalars, which is the order of their UTF-8 bytes and the order every runner takes
 * names in. Kotlin's own order compares UTF-16 units, which write a scalar past U+FFFF from U+D800 on, and so put it
 * before one from U+E000 to U+FFFF.
 */
internal val scalarOrder =
    Comparator<String> { left, right ->
        val scalars = left.codePoints().toArray() to right.codePoints().toArray()
        scalars.first
            .zip(scalars.second)
            .firstOrNull { (one, other) -> one != other }
            ?.let { (one, other) -> one.compareTo(other) }
            ?: scalars.first.size.compareTo(scalars.second.size)
    }

/**
 * One case of what a request takes from the answer of the request before it, as `from-answer.toml` beside the
 * corpus holds it: the request, the runner's refusal of it as it reads the corpus (null when it takes it), that
 * answer as the case writes it or as its printed text reads (null when no request came before it), and either the
 * parameters the request is then sent with or the runner's failure, word for word.
 */
internal data class AnswerCase(
    /** What the case shows, which a failure names. */
    val name: String,
    val call: Call.Request,
    val refused: String?,
    val answer: JSONValue?,
    val sent: JSONValue?,
    val fails: String?,
)

/** The kinds a case names in `before`: the call just before it, when that is no request. */
private val NOT_A_REQUEST = setOf("frame", "mcp")

/** The cases [text] holds, read as strictly as the corpus is: each names exactly one of `sent` and `fails`. */
internal fun answerCasesOf(text: String): List<AnswerCase> =
    Table(tomlDocument(text, "the cases"), setOf("case")).tables("case") { value ->
        val table = Table(value, setOf("name", "call", "answer", "printed", "before", "sent", "fails"))
        val name = table.text("name")
        val call = decodeCall(table.required("call")) as? Call.Request ?: throw RunnerFailure("the case `$name` makes no request")
        val before = table.textOrNull("before")
        if (before != null && before !in NOT_A_REQUEST) {
            throw RunnerFailure("the case `$name` says the call before it is $before, where a frame or an mcp line is meant")
        }
        val sent = table.value("sent")
        val fails = table.textOrNull("fails")
        if ((sent == null) == (fails == null)) {
            throw RunnerFailure("the case `$name` names neither or both of `sent` and `fails`")
        }
        val printed = table.textOrNull("printed")
        if (printed != null && table.value("answer") != null) throw RunnerFailure("the case `$name` names both `answer` and `printed`")
        // An answer TOML cannot write is printed, and read as the SDK reads an answer.
        val answer = printed?.let(::jsonValueOf) ?: table.value("answer")
        AnswerCase(name, call, refusal(call, afterRequest = answer != null && before == null), answer, sent, fails)
    }

/** The corpus's own scenario ids the plug-in runs, counted from the TOML document and not through the model or its filter. */
internal fun pluginScenarioIds(text: String): List<String> =
    ((tomlDocument(text) as? JSONValue.Object)?.entries?.get("scenario") as? JSONValue.Array)
        ?.values
        .orEmpty()
        .map { (it as? JSONValue.Object)?.entries.orEmpty() }
        .filter { it["sides"] != JSONValue.Text("oracle") }
        .mapNotNull { (it["id"] as? JSONValue.Text)?.value }
