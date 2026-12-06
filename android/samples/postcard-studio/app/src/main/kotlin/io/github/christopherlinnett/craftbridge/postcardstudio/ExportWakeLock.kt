package io.github.christopherlinnett.craftbridge.postcardstudio

import android.os.PowerManager

/**
 * What an export holds so the phone does not sleep under it: a foreground service keeps the process alive, not
 * the CPU awake, and a phone off its charger with the screen off suspends the CPU in the middle of an export
 * that holds nothing.
 */
interface ExportLock {
    /** Takes the lock, or takes it again while it is held, which starts its backstop anew. */
    fun acquire()

    /** Lets the lock go; letting go of one that is not held is no error. */
    fun release()
}

/**
 * Runs [export] with this lock held for exactly its length: taken before it begins and released however it
 * ends — returned, failed, or cancelled — so no ending leaves the CPU held awake.
 */
suspend fun <T> ExportLock.heldDuring(export: suspend () -> T): T {
    acquire()
    try {
        return export()
    } finally {
        release()
    }
}

/**
 * A partial wake lock named [tag]. It is taken with a timeout as a backstop that frees the CPU even if the
 * process is wedged and never reaches [release]. Android lets the lock go once the timeout has passed, whatever
 * the export is doing, so the export takes it again at each progress report ([ForegroundExport]), and the
 * timeout is far above the time between two reports rather than above any export's length.
 */
class PartialWakeLock(
    power: PowerManager,
    tag: String,
    private val backstopMillis: Long = BACKSTOP_MILLIS,
) : ExportLock {
    // Not reference counted: one export holds it once, a release always lets go, and taking it again while it is
    // held replaces its pending timeout with a new one, where a counted lock would add a second hold to release.
    private val lock = power.newWakeLock(PowerManager.PARTIAL_WAKE_LOCK, tag).apply { setReferenceCounted(false) }

    override fun acquire() = lock.acquire(backstopMillis)

    override fun release() {
        if (lock.isHeld) lock.release()
    }

    private companion object {
        /**
         * A minute: far above the tenth of a second between two of the engine's reports on a running export
         * (`PROGRESS_INTERVAL` in `craftbridge-core`), and above the seconds an export takes to start before its first.
         */
        const val BACKSTOP_MILLIS = 60 * 1000L
    }
}
