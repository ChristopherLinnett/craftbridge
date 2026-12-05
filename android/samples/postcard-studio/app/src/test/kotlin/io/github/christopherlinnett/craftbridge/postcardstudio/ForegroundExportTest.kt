// The export service's rules, held through its host: the wake lock outlasts an export longer than its backstop, a
// foreground start Android refuses is the export's failure and not the app's end, and a service whose type's time is
// spent stops within its grace whether or not its export has wound down.

package io.github.christopherlinnett.craftbridge.postcardstudio

import io.github.christopherlinnett.craftbridge.core.ProgressHandler
import kotlinx.coroutines.CompletableDeferred
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.NonCancellable
import kotlinx.coroutines.awaitCancellation
import kotlinx.coroutines.runBlocking
import kotlinx.coroutines.withContext
import kotlinx.coroutines.withTimeout
import java.io.File
import kotlin.test.Test
import kotlin.test.assertEquals
import kotlin.test.assertFalse
import kotlin.test.assertTrue
import kotlin.test.fail
import kotlin.time.TimeSource

/** The backstop the test's lock is taken with, shorter than the export. */
private const val BACKSTOP_MILLIS = 1_000L

/** The time between two of the engine's progress reports on a running export. */
private const val REPORT_MILLIS = 100L

/** The reports of the test's export: thirty, three times the backstop's length. */
private const val REPORTS = 30uL

/** The movie a test's export makes. */
private val MOVIE = File("Birthday Card.mp4")

class ForegroundExportTest {
    /** The time of a test's export, which only the export moves on. */
    private class Clock {
        var millis = 0L
    }

    /**
     * A lock as `PartialWakeLock` takes Android's: let go [BACKSTOP_MILLIS] after it was last taken, since a lock that
     * is not reference counted drops its pending timeout when it is taken again.
     */
    private class BackstopLock(
        private val clock: Clock,
    ) : ExportLock {
        private var releasesAt: Long? = null
        var takes = 0

        val held: Boolean get() = releasesAt?.let { clock.millis < it } ?: false

        override fun acquire() {
            takes += 1
            releasesAt = clock.millis + BACKSTOP_MILLIS
        }

        override fun release() {
            releasesAt = null
        }
    }

    /**
     * A service that records what the export asked of it, refuses its foreground with [refusal], and exports as
     * [exporting] says: [began] completes once its export runs, and [stopped] once it is first stopped.
     */
    private class RecordingHost(
        private val refusal: RuntimeException? = null,
        private val exporting: suspend (ProgressHandler) -> File,
    ) : ExportHost {
        val states = mutableListOf<ExportState>()
        var stops = 0
        val began = CompletableDeferred<Unit>()
        val stopped = CompletableDeferred<Unit>()

        override fun startInForeground() {
            refusal?.let { throw it }
        }

        override fun exportIs(state: ExportState) {
            states += state
        }

        override suspend fun exportCard(onProgress: ProgressHandler): File {
            began.complete(Unit)
            return exporting(onProgress)
        }

        override fun stop() {
            stops += 1
            stopped.complete(Unit)
        }
    }

    @Test
    fun theLockIsHeldUntilAnExportLongerThanItsBackstopEnds() {
        val clock = Clock()
        val lock = BackstopLock(clock)
        // Every moment of the export at which it ran without its lock: before each report, and at its end.
        val unheld = mutableListOf<Long>()
        val host =
            RecordingHost { onProgress ->
                for (report in 1uL..REPORTS) {
                    clock.millis += REPORT_MILLIS
                    if (!lock.held) unheld += clock.millis
                    onProgress(report, REPORTS, null)
                }
                clock.millis += REPORT_MILLIS
                if (!lock.held) unheld += clock.millis
                MOVIE
            }
        runBlocking { ForegroundExport(host, lock, this).begin() }
        assertTrue(clock.millis > 3 * BACKSTOP_MILLIS, "the export did not outlast its lock's backstop")
        assertEquals(emptyList(), unheld, "the export ran without its lock at these milliseconds")
        assertEquals(ExportState.Finished(MOVIE), host.states.last())
        assertFalse(lock.held, "the lock outlived its export")
    }

    @Test
    fun aStartRefusedAsNotAllowedIsTheExportsFailure() {
        // ForegroundServiceStartNotAllowedException and the refusals of a type are kinds of IllegalStateException,
        // and the JVM's Android classes are stubs that throw on construction.
        refusedStart(IllegalStateException("Service.startForeground() not allowed"))
    }

    @Test
    fun aStartRefusedForWantOfPermissionIsTheExportsFailure() {
        refusedStart(SecurityException("Starting FGS with type dataSync requires permissions"))
    }

    /** Begins an export whose foreground Android refuses with [refusal], and holds what the service does then. */
    private fun refusedStart(refusal: RuntimeException) {
        val lock = BackstopLock(Clock())
        val host = RecordingHost(refusal) { fail("an export began in a service Android refused the foreground") }
        // runBlocking ends once everything the service began has ended, and rethrows what escaped it.
        runBlocking { ForegroundExport(host, lock, this).begin() }
        assertEquals(listOf<ExportState>(ExportState.Failed(refusal.message.orEmpty())), host.states)
        assertEquals(1, host.stops, "the service was not stopped once")
        assertEquals(0, lock.takes, "a refused export took the wake lock")
    }

    @Test
    fun aTimedOutServiceStopsWithinItsGraceWhileTheExportStillWindsDown() {
        val woundDown = CompletableDeferred<Unit>()
        // The engine stops at its next report and only then lets the export end.
        val host = exportingUntilStopped { woundDown.await() }
        runBlocking {
            try {
                timeOut(host, this)
                val timedOut = TimeSource.Monotonic.markNow()
                withTimeout(STOP_GRACE * 5) { host.stopped.await() }
                assertTrue(timedOut.elapsedNow() >= STOP_GRACE, "the service stopped before its export's grace was over")
                assertEquals(ExportState.Running(0uL, 0uL), host.states.last(), "the export ended before the service stopped")
            } finally {
                woundDown.complete(Unit)
            }
        }
        assertEquals(ExportState.Stopped, host.states.last())
    }

    @Test
    fun anExportThatWindsDownWithinTheGraceStopsTheServiceOnce() {
        val host = exportingUntilStopped()
        // runBlocking ends once the export and the grace's own wait have both ended.
        runBlocking { timeOut(host, this) }
        assertEquals(ExportState.Stopped, host.states.last())
        assertEquals(1, host.stops, "the grace stopped a service its export's end had stopped already")
    }

    /** A service whose export runs until it is stopped, and then winds down as [windDown] does. */
    private fun exportingUntilStopped(windDown: suspend () -> Unit = {}) =
        RecordingHost {
            try {
                awaitCancellation()
            } finally {
                withContext(NonCancellable) { windDown() }
            }
        }

    /**
     * Begins an export through [host] in [scope], a `runBlocking`'s, and spends its service's time once the export
     * runs. The grace the timeout starts has not begun when this returns: that scope runs nothing else until its
     * caller next waits.
     */
    private suspend fun timeOut(
        host: RecordingHost,
        scope: CoroutineScope,
    ) {
        val export = ForegroundExport(host, BackstopLock(Clock()), scope)
        export.begin()
        host.began.await()
        export.timedOut()
    }
}
