// A failed or stopped export leaves no output on a device but the renders that finished: a file at an output
// path always means a finished render. The export fails part way, as it is to move the pictures it rendered to their
// outputs, over the engine's real exporter, and what is left at the output is only what stood there before, and
// the movie of an item of its queue that finished before the one that failed or was stopped.

package io.github.christopherlinnett.craftbridge.effects

import android.content.Context
import android.system.Os
import android.system.OsConstants
import io.github.christopherlinnett.craftbridge.core.CancelledException
import io.github.christopherlinnett.craftbridge.core.CommandFailedException
import io.github.christopherlinnett.craftbridge.core.CraftColor
import io.github.christopherlinnett.craftbridge.core.CraftException
import io.github.christopherlinnett.craftbridge.core.Folders
import io.github.christopherlinnett.craftbridge.core.JSONValue
import io.github.christopherlinnett.craftbridge.core.jsonValue
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.CoroutineStart
import kotlinx.coroutines.Job
import kotlinx.coroutines.coroutineScope
import kotlinx.coroutines.launch
import java.io.File
import java.util.concurrent.atomic.AtomicReference

/**
 * The picture of the sequence the export cannot replace: an earlier one stands at its name, which another writer
 * changes while the export renders. The export looks at every output before it moves a picture, so it moves none.
 */
private const val BLOCKED_PICTURE = "frame_00150.png"

/** What the other writer puts at [BLOCKED_PICTURE], which a failed export must leave as it was. */
private const val OTHERS_PICTURE = "another writer's picture"

/** The movie of the first item of a queue, which finishes before the second item fails or is stopped. */
private const val FIRST_MOVIE = "first.mp4"

/** What the name of an export's own folder starts with. */
internal const val OWN_FOLDER = ".craftbridge-export-"

/**
 * Whether an export renders a file whose name starts with [name] in [into], a picture of the sequence unless another is
 * asked for: it lies in a folder of the export's own there until it is whole.
 */
internal fun isRendering(
    into: File,
    name: String = "frame_",
): Boolean =
    into.listFiles().orEmpty().filter { it.name.startsWith(OWN_FOLDER) }.any { own ->
        own.walk().any { it.name.startsWith(name) }
    }

/** Has the engine hold a solid colour in a composition of ten pictures a second for [seconds] seconds, and answers the composition. */
internal suspend fun EffectsEngine.solidScene(
    name: String,
    seconds: Double,
): JSONValue {
    val comp =
        idOf(
            "comp.new",
            mapOf(
                "name" to name.jsonValue,
                "width" to 1280.0.jsonValue,
                "height" to 720.0.jsonValue,
                "duration" to seconds.jsonValue,
                "frameRate" to 10.0.jsonValue,
            ),
            "comp",
        )
    layer.newSolid(color = CraftColor.Hex("#336699"))
    return comp
}

/**
 * Makes [lut] a pipe and, as another writer, changes the picture at [picture] once an export reads that pipe: an
 * export that reads a pipe waits there for its writer, so the picture changes after the export began and before it
 * ends, however quickly it renders. The writer waits at its open for that read until it comes; an export that never
 * reads the pipe leaves the picture as it is. What this answers ends the writer, whether an export came to it or not,
 * and returns once it has ended.
 */
private fun changePictureOnceRead(
    picture: File,
    lut: File,
): () -> Unit {
    Os.mkfifo(lut.path, 384)
    val writer =
        Thread {
            runCatching {
                // The open waits here for the export to read the pipe; nothing is written into it, so the read finds an
                // empty file, which the engine reads as no LUT and renders on through.
                val readerWaited = Os.open(lut.path, OsConstants.O_WRONLY, 0)
                try {
                    picture.writeText(OTHERS_PICTURE)
                } finally {
                    // The reader goes on whether the picture could be written or not. The pipe goes before that, so a second
                    // look at it finds no file, rather than a pipe nobody writes to, which would hold the export for ever.
                    lut.delete()
                    Os.close(readerWaited)
                }
            }
            // A writer that could not write leaves the picture unchanged, which the check after the export refuses.
        }
    writer.start()
    return {
        // A writer that still waits goes on once anybody reads. One that went on has taken the pipe away, or is about to.
        val reader = runCatching { Os.open(lut.path, OsConstants.O_RDONLY or OsConstants.O_NONBLOCK, 0) }.getOrNull()
        writer.join()
        reader?.let(Os::close)
    }
}

/**
 * Runs [check] on an engine holding a composition of ten pictures a second for twenty seconds, big enough that a
 * render is still writing when the export reports, and on the folder `into` holding an earlier file at
 * [BLOCKED_PICTURE], which another writer changes half way through the sequence. A `blocking` scene shows, in the
 * picture at ten seconds alone, a layer whose effect reads a file, which is how the other writer knows that the
 * sequence is being rendered: a movie of the first second never reads it. A scene that is not [blocking] has no
 * such file and lasts [seconds] seconds, so a sequence of it renders on for as long as a stop needs to reach it.
 * The folder is removed when it ends.
 */
private suspend fun failingScene(
    context: Context,
    name: String,
    seconds: Double = 20.0,
    blocking: Boolean = true,
    check: suspend (engine: EffectsEngine, into: File, comp: JSONValue) -> Unit,
) {
    val cache = Folders.appDefault(context).cache
    val into = File(cache, name)
    into.deleteRecursively()
    into.mkdirs()
    val blocked = File(into, BLOCKED_PICTURE)
    val lut = File(cache, "$name-look.cube")
    if (blocking) {
        blocked.writeText("an earlier picture")
    }
    var endTheWriter = {}
    val engine = startOn(context)
    try {
        val comp = engine.solidScene(name, seconds)
        if (blocking) {
            val look = listOf("Look".jsonValue).jsonValue
            engine.exec("layer.newSolid", mapOf("name" to "Look".jsonValue, "color" to "#808080".jsonValue))
            engine.exec("layer.timing", mapOf("layers" to look, "in" to 10.0.jsonValue, "out" to 10.1.jsonValue))
            engine.exec("effect.apply", mapOf("layers" to look, "effect" to "Apply Color LUT".jsonValue))
            engine.exec("prop.set", mapOf("layer" to "Look".jsonValue, "path" to "effects/#1/lut".jsonValue, "value" to lut.path.jsonValue))
            endTheWriter = changePictureOnceRead(blocked, lut)
        }
        check(engine, into, comp)
        require(!blocking || blocked.readText() == OTHERS_PICTURE) { "the other writer's file changed" }
    } finally {
        engine.shutDown()
        // Before its folder goes, since it writes there.
        endTheWriter()
        into.deleteRecursively()
        lut.delete()
    }
}

/** The request that renders `comp` as a sequence of pictures into [into], which fails at [BLOCKED_PICTURE]. */
private fun sequenceRequest(
    comp: JSONValue,
    into: File,
): Map<String, JSONValue> = mapOf("comp" to comp, "output" to File(into, "frame.png").path.jsonValue, "format" to "png".jsonValue)

/** Queues a movie of one second, which finishes, then the sequence the render cannot finish, over [comp]. */
private suspend fun EffectsEngine.queueMovieThenSequence(
    comp: JSONValue,
    into: File,
) {
    exec(
        "renderQueue.add",
        mapOf(
            "format" to "h264".jsonValue,
            "output" to File(into, FIRST_MOVIE).path.jsonValue,
            "end" to 1.0.jsonValue,
            "resolution" to "quarter".jsonValue,
            "comp" to comp,
        ),
    )
    exec("renderQueue.add", sequenceRequest(comp, into) + mapOf("resolution" to "half".jsonValue))
}

/** The failure the export of the project's whole queue throws, or null when it finishes. */
private suspend fun EffectsEngine.failureOfQueue(): CraftException? =
    try {
        export(request = mapOf("queue" to true.jsonValue), onProgress = { _, _, _ -> })
        null
    } catch (failed: CommandFailedException) {
        failed
    }

/** Wired into the run in `CraftBridgeInstrumentation`, after the memory guard's checks. */
internal val failedExportChecks: List<Case> =
    listOf(
        Case("an export that fails part way leaves nothing but what was already there") { context ->
            failingScene(context, "fx-failed") { engine, into, comp ->
                val failure =
                    try {
                        engine.export(request = sequenceRequest(comp, into), onProgress = { _, _, _ -> })
                        error("the export finished although another writer had changed a picture it was to replace")
                    } catch (failed: CommandFailedException) {
                        failed
                    }
                say("the render failed: ${failure.message}")
                val left = into.list().orEmpty().toList()
                require(left == listOf(BLOCKED_PICTURE)) { "the failed export left a file of its own: $left" }
            }
        },
        Case("a queue that fails keeps the movie of the item that finished") { context ->
            failingScene(context, "fx-queue-failed") { engine, into, comp ->
                engine.queueMovieThenSequence(comp, into)
                val failure = engine.failureOfQueue()
                require(failure != null) { "the queue finished although another writer had changed a picture it was to replace" }
                say("the queue failed: ${failure.message}")
                val left = into.list().orEmpty().toSortedSet()
                require(left == sortedSetOf(BLOCKED_PICTURE, FIRST_MOVIE)) {
                    "a failed queue lost the movie that finished, or left a file of the item that failed: $left"
                }
                require(File(into, FIRST_MOVIE).length() > 0) { "the finished item's movie is empty" }
            }
        },
        Case("a queue that is stopped keeps the movie of the item that finished") { context ->
            failingScene(context, "fx-queue-stopped", seconds = 600.0, blocking = false) { engine, into, comp ->
                engine.queueMovieThenSequence(comp, into)
                val lock = Any()
                val ended = AtomicReference<CraftException?>(null)
                coroutineScope {
                    synchronized(lock) {
                        lateinit var call: Job
                        call =
                            launch(start = CoroutineStart.LAZY) {
                                ended.set(
                                    try {
                                        engine.export(
                                            request = mapOf("queue" to true.jsonValue),
                                            onProgress = { _, _, _ ->
                                                synchronized(lock) {
                                                    if (isRendering(into)) call.cancel()
                                                }
                                            },
                                        )
                                        null
                                    } catch (stopped: CancellationException) {
                                        stopped.cause as? CraftException ?: throw stopped
                                    },
                                )
                            }
                        call.start()
                    }
                }
                val failure = ended.get()
                require(failure is CancelledException) { "the stop was expected to end as Cancelled, not as $failure" }
                val left = into.list().orEmpty().toSortedSet()
                require(left == sortedSetOf(FIRST_MOVIE)) {
                    "a stopped queue lost the movie that finished, or left a file of the item it stopped: $left"
                }
                require(File(into, FIRST_MOVIE).length() > 0) { "the finished item's movie is empty" }
            }
        },
    )
