// An app that ends in the middle of an export and starts again, on a device: at the output is the earlier movie, or
// nothing where none was, and the engine the app starts then says what it found of the export. The export runs in a
// second process of the checks' own app, which ends itself while the engine is at work, with no word to the engine.

package io.github.christopherlinnett.craftbridge.effects

import android.app.Service
import android.content.ComponentName
import android.content.Context
import android.content.Intent
import android.content.ServiceConnection
import android.os.Binder
import android.os.IBinder
import io.github.christopherlinnett.craftbridge.core.jsonValue
import io.github.christopherlinnett.craftbridge.ffi.core.GpuChoice
import kotlinx.coroutines.CompletableDeferred
import kotlinx.coroutines.runBlocking
import kotlinx.coroutines.withTimeout
import java.io.File
import kotlin.concurrent.thread
import kotlin.time.Duration.Companion.minutes

/** The folder the app that ends keeps its engine's folders in, named to it as it is started. */
private const val ENDING_CONTAINER = "container"

/** The movie its export makes, in the container's folder [OUT]. */
private const val MOVIE = "movie.mp4"

private const val OUT = "out"

/** What says, beside the container, that the export has begun. */
private const val BEGUN = "begun"

/** What an earlier export left at the output. */
private const val EARLIER = "an earlier movie"

/** The app that ends: it exports a movie in the container it is started with, and is gone once the movie is being written. */
internal class EndingApp : Service() {
    override fun onBind(intent: Intent): IBinder {
        val container = File(checkNotNull(intent.getStringExtra(ENDING_CONTAINER)) { "the app was started with no container" })
        // The system may start a bound service again once its process has ended, and a second export would hide what
        // became of the first.
        if (File(container.parentFile, BEGUN).createNewFile()) {
            thread(name = "export-that-ends") { runBlocking { exportUntilTheEnd(container) } }
        }
        return Binder()
    }

    private suspend fun exportUntilTheEnd(container: File) {
        val out = File(container, OUT)
        val engine = EffectsEngine.start(this, engineFolders(container, null), GpuChoice.CPU_ONLY)
        val comp = engine.solidScene("fx-ended", seconds = 600.0)
        val movie = File(out, MOVIE).path.jsonValue
        engine.export(
            request = mapOf("comp" to comp, "output" to movie, "format" to "h264".jsonValue),
            onProgress = { done, _, _ ->
                // No crash: the system puts the second of two in a short time to the person, and the export would go on
                // until they answer.
                if (done > 0u && isRendering(out, MOVIE)) Runtime.getRuntime().halt(0)
            },
        )
        error("the export finished before its app ended")
    }
}

/** Starts the app that ends on [container], and waits until its process has ended. */
private suspend fun endAnAppMidExport(
    context: Context,
    container: File,
) {
    val ended = CompletableDeferred<Unit>()
    val connection =
        object : ServiceConnection {
            override fun onServiceConnected(
                name: ComponentName,
                service: IBinder,
            ) = Unit

            override fun onServiceDisconnected(name: ComponentName) {
                ended.complete(Unit)
            }
        }
    val app = Intent(context, EndingApp::class.java).putExtra(ENDING_CONTAINER, container.path)
    require(context.bindService(app, connection, Context.BIND_AUTO_CREATE)) { "the app that ends did not start" }
    try {
        withTimeout(2.minutes) { ended.await() }
    } finally {
        context.unbindService(connection)
    }
}

/** Ends an app in the middle of an export over [earlier], or beside nothing, and checks what the next start finds and leaves. */
private suspend fun checkEndedApp(
    context: Context,
    earlier: String?,
) {
    val root = File(context.filesDir, "fx-ended")
    root.deleteRecursively()
    try {
        val container = File(root, ENDING_CONTAINER)
        val movie = File(container, "$OUT/$MOVIE")
        movie.parentFile?.mkdirs()
        earlier?.let(movie::writeText)
        val there = {
            movie.parentFile
                ?.list()
                .orEmpty()
                .toList()
        }
        val before = there()
        endAnAppMidExport(context, container)
        val left = there() - before.toSet()
        require(left.size == 1 && left.single().startsWith(OWN_FOLDER)) { "the ended export left $left at its output" }

        val engine = EffectsEngine.start(context, engineFolders(container, null), GpuChoice.CPU_ONLY)
        val recovery = engine.core.recovery()
        engine.shutDown()
        say("after the end: $before and $left; recovery(): $recovery; then: ${there()}")
        agreed(recovery.removed.map { File(it).name }, left, "what the start says it removed")
        agreed(recovery.untouched.map { File(it).name }, before, "what the start says it left")
        require(recovery.refused.isEmpty() && recovery.failed.isEmpty()) { "the start refused or could not do something: $recovery" }
        agreed(there(), before, "what the start leaves at the output")
        agreed(movie.takeIf { it.exists() }?.readText(), earlier, "the earlier movie")
    } finally {
        root.deleteRecursively()
    }
}

/** Wired into the run in `CraftBridgeInstrumentation`, after the failed exports' checks. */
internal val endedAppChecks: List<Case> =
    listOf(
        Case("an app that ends in the middle of an export over an earlier movie finds that movie when it starts again") { context ->
            checkEndedApp(context, EARLIER)
        },
        Case("an app that ends in the middle of an export beside no earlier movie finds nothing of it when it starts again") { context ->
            checkEndedApp(context, null)
        },
    )
