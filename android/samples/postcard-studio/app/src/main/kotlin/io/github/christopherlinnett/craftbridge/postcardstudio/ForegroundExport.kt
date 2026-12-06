package io.github.christopherlinnett.craftbridge.postcardstudio

import io.github.christopherlinnett.craftbridge.core.CraftException
import io.github.christopherlinnett.craftbridge.core.ProgressHandler
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.CompletableDeferred
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.CoroutineStart
import kotlinx.coroutines.DelicateCoroutinesApi
import kotlinx.coroutines.Job
import kotlinx.coroutines.delay
import kotlinx.coroutines.ensureActive
import kotlinx.coroutines.launch
import java.io.File
import java.io.IOException
import kotlin.time.Duration
import kotlin.time.Duration.Companion.seconds

/**
 * How long a service whose type's time is spent waits for its export to wind down before it stops anyway. Android
 * gives such a service a few seconds to stop and ends the app when it has not (`Service.onTimeout(int, int)`).
 */
val STOP_GRACE: Duration = 2.seconds

/** What the card's export asks of the service it runs in: the foreground, the studio, and the service's end. */
interface ExportHost {
    /**
     * Puts the service in the foreground, showing the export's notification.
     *
     * @throws IllegalStateException when Android refuses the start: from the background, for a type whose time is
     *   spent, or for a type it does not take (`ServiceStartNotAllowedException` and its kinds).
     * @throws SecurityException when the app lacks the permission the type needs.
     */
    fun startInForeground()

    /** Records where the export is, for the screen and the notification. */
    fun exportIs(state: ExportState)

    /**
     * The wind-down of the export the app began last, completed once that export has ended and — if it had begun
     * while another export was still winding down — that one has ended too. Android can stop a timed-out service
     * while its export still winds down and hand the start to a fresh instance, and one export at a time may touch
     * the card, its engine and its movie, so a fresh service's export waits on it before it begins, and an export
     * cancelled while it waits hands its own wait on rather than ending it early. The studio holds it, because the
     * studio outlives every service; it is read and written on the main thread alone, where every start and every
     * timeout arrives.
     */
    var lastWindDown: CompletableDeferred<Unit>?

    /** Exports the card, reporting each step to [onProgress], and answers the movie it made. */
    suspend fun exportCard(onProgress: ProgressHandler): File

    /** Takes the service out of the foreground and stops it. */
    fun stop()
}

/**
 * What the export service does when it is started, stopped and timed out, apart from Android's own classes so the
 * background recipe's rules are held by tests: [host] makes the service's calls into Android and the studio, [lock]
 * keeps the CPU awake for the export's length, and the export runs in [scope].
 */
class ForegroundExport(
    private val host: ExportHost,
    private val lock: ExportLock,
    private val scope: CoroutineScope,
) {
    private var exporting: Job? = null

    /**
     * Begins the export, unless one is running or Android refuses the service its foreground. The export waits for
     * any export a stopped service left to wind down before it touches the card.
     */
    @OptIn(DelicateCoroutinesApi::class)
    fun begin() {
        if (exporting?.isActive == true || !startedInForeground()) return
        host.exportIs(ExportState.Running(0uL, 0uL))
        // A fresh service's export waits while the export a stopped service left behind it winds down: the export
        // to wait on is read before this one takes its place, and this one's own wait ends only when both it and
        // whatever it waited for have ended, so a waiter Android stopped mid-wait hands that wait to whoever
        // comes next rather than ending it.
        val windingDown = host.lastWindDown
        val windDown = CompletableDeferred<Unit>()
        host.lastWindDown = windDown
        exporting =
            // The job starts atomically — delicate in kotlinx precisely because a cancelled job still starts —
            // so a stop or a timeout that reaches the job before its dispatcher does still runs the body,
            // which is what ends the export, ends or hands on its wait, and stops the service.
            scope.launch(start = CoroutineStart.ATOMIC) {
                try {
                    // The body runs however soon a stop or a timeout reached the job, so its first step answers a
                    // cancellation that got there first: a job cancelled before its export began ends the export
                    // without disturbing anything of it — not the lock, not the engine, and not the movie above
                    // all, which a run like this would otherwise delete before replacing it with nothing.
                    coroutineContext.ensureActive()
                    // The wait ends when the export waited for ends, however that export ends.
                    windingDown?.await()
                    val movie =
                        lock.heldDuring {
                            host.exportCard { done, total, _ ->
                                lock.acquire()
                                host.exportIs(ExportState.Running(done, total))
                            }
                        }
                    host.exportIs(ExportState.Finished(movie))
                } catch (stopped: CancellationException) {
                    host.exportIs(ExportState.Stopped)
                    throw stopped
                } catch (failure: CraftException) {
                    host.exportIs(ExportState.Failed(failure.message.orEmpty()))
                } catch (failure: IOException) {
                    // The template could not be copied out of the app for the engine to open, as on a full disk.
                    host.exportIs(ExportState.Failed(failure.message.orEmpty()))
                } finally {
                    // The export has ended, however it ended. Where it had waited for an earlier export, its own
                    // wait ends when that one does: a waiter Android stopped mid-wait hands its wait on, so the
                    // next export still cannot reach the card before the export that stopped earliest has ended,
                    // and a wait already ended answers whoever holds it at once. Where there was no waiting, this
                    // is where everyone waiting on it is freed.
                    if (windingDown == null) windDown.complete(Unit) else windingDown.invokeOnCompletion { windDown.complete(Unit) }
                    host.stop()
                }
            }
    }

    /** Stops the export, as the user's stop does: its end stops the service. */
    fun stop() {
        exporting?.cancel()
    }

    /**
     * Android's time for the service's type is spent: the export stops, and the service stops at the export's end or
     * [STOP_GRACE] after the timeout, whichever comes first.
     */
    fun timedOut() {
        val export = exporting ?: return
        export.cancel()
        scope.launch {
            delay(STOP_GRACE)
            // An export that has ended has stopped the service itself.
            if (!export.isCompleted) host.stop()
        }
    }

    /**
     * Puts the service in the foreground, or answers false when Android refuses: thrown out of `onStartCommand` the
     * refusal would end the app, so it is the export's failure, in Android's words, and the service stops. A type the
     * manifest does not declare is no refusal but the app's own mistake: its `IllegalArgumentException` comes before
     * Android has taken the start, and Android ends the app as that service stops whether or not it is caught.
     */
    private fun startedInForeground(): Boolean {
        val refused =
            try {
                host.startInForeground()
                return true
            } catch (refusal: IllegalStateException) {
                refusal
            } catch (refusal: SecurityException) {
                refusal
            }
        host.exportIs(ExportState.Failed(refused.message.orEmpty()))
        host.stop()
        return false
    }
}
