// The export service's rules, held through its host: the wake lock outlasts an export longer than its backstop, a
// foreground start Android refuses is the export's failure and not the app's end, and a service whose type's time is
// spent stops within its grace however far its export has got — not started yet, winding down, or with a fresh
// export waiting behind that wind-down, which a waiter of it stopped mid-wait hands on rather than ending. A stop
// reaching the job before its export starts takes neither lock, engine nor movie. The grace and the waiting are
// held on a virtual clock, to the moment due.

package io.github.christopherlinnett.craftbridge.postcardstudio

import io.github.christopherlinnett.craftbridge.core.ProgressHandler
import kotlinx.coroutines.CompletableDeferred
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.NonCancellable
import kotlinx.coroutines.awaitCancellation
import kotlinx.coroutines.runBlocking
import kotlinx.coroutines.test.advanceTimeBy
import kotlinx.coroutines.test.advanceUntilIdle
import kotlinx.coroutines.test.runCurrent
import kotlinx.coroutines.test.runTest
import kotlinx.coroutines.withContext
import java.io.File
import kotlin.test.Test
import kotlin.test.assertEquals
import kotlin.test.assertFalse
import kotlin.test.assertTrue
import kotlin.test.fail
import kotlin.time.Duration.Companion.milliseconds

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
     * The app's studio as far as the tests need it: the one that outlives its services, remembering the export begun
     * last. Two hosts given the one studio are two services of one app.
     */
    private class Studio {
        var lastWindDown: CompletableDeferred<Unit>? = null
    }

    /**
     * A service that records what the export asked of it, refuses its foreground with [refusal], works in [studio],
     * and exports as [exporting] says: [began] completes once its export runs.
     */
    private class RecordingHost(
        private val refusal: RuntimeException? = null,
        private val studio: Studio = Studio(),
        private val exporting: suspend (ProgressHandler) -> File,
    ) : ExportHost {
        val states = mutableListOf<ExportState>()
        var stops = 0
        val began = CompletableDeferred<Unit>()

        override fun startInForeground() {
            refusal?.let { throw it }
        }

        override fun exportIs(state: ExportState) {
            states += state
        }

        override var lastWindDown: CompletableDeferred<Unit>?
            get() = studio.lastWindDown
            set(value) {
                studio.lastWindDown = value
            }

        override suspend fun exportCard(onProgress: ProgressHandler): File {
            began.complete(Unit)
            return exporting(onProgress)
        }

        override fun stop() {
            stops += 1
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

    @OptIn(ExperimentalCoroutinesApi::class)
    @Test
    fun aTimedOutServiceStopsWithinItsGraceWhileTheExportStillWindsDown() =
        runTest {
            val woundDown = CompletableDeferred<Unit>()
            // The engine stops at its next report and only then lets the export end.
            val host = exportingUntilStopped { woundDown.await() }
            val export = ForegroundExport(host, BackstopLock(Clock()), this)
            try {
                export.begin()
                runCurrent()
                assertTrue(host.began.isCompleted, "the export did not begin")
                export.timedOut()
                advanceTimeBy(STOP_GRACE - 1.milliseconds)
                runCurrent()
                assertEquals(0, host.stops, "the service stopped before its grace was over")
                advanceTimeBy(1.milliseconds)
                runCurrent()
                assertEquals(1, host.stops, "the service did not stop by the end of its grace")
                assertEquals(
                    ExportState.Running(0uL, 0uL),
                    host.states.last(),
                    "the export ended before the service stopped",
                )
            } finally {
                woundDown.complete(Unit)
            }
            advanceUntilIdle()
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

    @OptIn(ExperimentalCoroutinesApi::class)
    @Test
    fun aServiceTimedOutBeforeItsExportStartsStillStopsWithinItsGrace() =
        runTest {
            // An export as ordinary as any; this one is never given the chance to start.
            val host = exportingUntilStopped()
            val export = ForegroundExport(host, BackstopLock(Clock()), this)
            export.begin()
            // The timeout arrives before the export's own block has been dispatched to run.
            export.timedOut()
            advanceTimeBy(STOP_GRACE)
            runCurrent()
            assertEquals(ExportState.Stopped, host.states.last(), "the timeout that arrived first did not end the export")
            assertEquals(1, host.stops, "nothing stopped the service whose export never began")
        }

    @OptIn(ExperimentalCoroutinesApi::class)
    @Test
    fun aFreshExportBegunWhileTheStoppedOneStillWindsDownWaitsForItToFinish() =
        runTest {
            val woundDown = CompletableDeferred<Unit>()
            val studio = Studio()
            // The service Android timed out, its engine still winding the export down behind it, and a fresh service
            // of the same studio whose export begins while that wind-down runs.
            val stopped = exportingUntilStopped(studio) { woundDown.await() }
            val fresh = RecordingHost(studio = studio) { MOVIE }
            try {
                val winding = ForegroundExport(stopped, BackstopLock(Clock()), this)
                winding.begin()
                runCurrent()
                winding.timedOut()
                ForegroundExport(fresh, BackstopLock(Clock()), this).begin()
                advanceTimeBy(STOP_GRACE * 3)
                runCurrent()
                assertEquals(
                    1,
                    stopped.stops,
                    "the stopped service did not stop within its grace while the fresh export waited",
                )
                assertFalse(fresh.began.isCompleted, "the fresh export began while the stopped one still wound down")
            } finally {
                woundDown.complete(Unit)
            }
            advanceUntilIdle()
            assertEquals(ExportState.Stopped, stopped.states.last(), "the export that was winding down did not end stopped")
            assertEquals(
                ExportState.Finished(MOVIE),
                fresh.states.last(),
                "the fresh export did not run once the stopped one had wound down",
            )
        }

    @OptIn(ExperimentalCoroutinesApi::class)
    @Test
    fun aStoppedWaiterHandsTheWindDownItWaitedOnToTheNextExport() =
        runTest {
            val woundDown = CompletableDeferred<Unit>()
            val studio = Studio()
            // Three services of one studio: an export timed out and still winding down, a second export begun
            // behind it and stopped while it waits, and a third begun behind that stopped waiter.
            val winding = exportingUntilStopped(studio) { woundDown.await() }
            val stopped = exportingUntilStopped(studio)
            val next = RecordingHost(studio = studio) { MOVIE }
            try {
                val first = ForegroundExport(winding, BackstopLock(Clock()), this)
                first.begin()
                runCurrent()
                first.timedOut()
                val waiting = ForegroundExport(stopped, BackstopLock(Clock()), this)
                waiting.begin()
                runCurrent()
                assertFalse(
                    stopped.began.isCompleted,
                    "the waiting export touched the card while the first still wound down",
                )
                waiting.stop()
                advanceTimeBy(STOP_GRACE)
                runCurrent()
                assertEquals(ExportState.Stopped, stopped.states.last(), "the stopped waiter did not end as stopped")
                assertEquals(1, stopped.stops, "the stopped waiter's service did not stop at once")
                assertEquals(1, winding.stops, "the timed-out service did not stop within its grace")
                ForegroundExport(next, BackstopLock(Clock()), this).begin()
                runCurrent()
                assertFalse(next.began.isCompleted, "a third export reached the card while the first still wound down")
            } finally {
                woundDown.complete(Unit)
            }
            advanceUntilIdle()
            assertEquals(ExportState.Stopped, winding.states.last(), "the export that was winding down did not end stopped")
            assertEquals(
                ExportState.Finished(MOVIE),
                next.states.last(),
                "the third export did not run once the wind-down it waited on had ended",
            )
            assertTrue(studio.lastWindDown?.isCompleted == true, "the third export left its own wind-down unfinished")
        }

    @OptIn(ExperimentalCoroutinesApi::class)
    @Test
    fun aStopBeforeTheExportStartsLeavesTheCachedMovieAndTakesNoLock() =
        runTest {
            // The movie a finished export left at the card's output, and a service export of the real one's shape:
            // the cached movie deleted first, the engine's wait only after it.
            val movie = File.createTempFile("postcard-studio", ".mp4")
            try {
                val lock = BackstopLock(Clock())
                val host =
                    RecordingHost {
                        movie.delete()
                        awaitCancellation()
                    }
                val export = ForegroundExport(host, lock, this)
                export.begin()
                // The user's stop reaches the service before its export's own block has been dispatched to run.
                export.stop()
                advanceUntilIdle()
                assertTrue(movie.exists(), "a job stopped before its export started discarded a movie no export replaced")
                assertEquals(0, lock.takes, "a job stopped before its export started took the wake lock")
                assertEquals(ExportState.Stopped, host.states.last(), "the job stopped before its export began ended otherwise")
                assertEquals(1, host.stops, "nothing stopped the service whose export never began")
            } finally {
                movie.delete()
            }
        }

    /** A service that works in [studio], whose export runs until it is stopped, and then winds down as [windDown] does. */
    private fun exportingUntilStopped(
        studio: Studio = Studio(),
        windDown: suspend () -> Unit = {},
    ) = RecordingHost(studio = studio) {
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
