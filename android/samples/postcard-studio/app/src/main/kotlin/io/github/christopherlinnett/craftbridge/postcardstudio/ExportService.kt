package io.github.christopherlinnett.craftbridge.postcardstudio

import android.app.NotificationManager
import android.app.Service
import android.content.Context
import android.content.Intent
import android.content.pm.ServiceInfo
import android.os.Build
import android.os.IBinder
import android.os.PowerManager
import io.github.christopherlinnett.craftbridge.core.ProgressHandler
import kotlinx.coroutines.CompletableDeferred
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.cancel
import java.io.File

/**
 * The card's export, run as the background recipe for Android says: a foreground service, started from the user's
 * tap while the app is in the foreground and always given its type, which keeps the process alive when the user
 * leaves the app, and a partial wake lock held for the export's length, which keeps the CPU awake when the screen
 * is off and the phone is off its charger. The lock is released however the export ends. What the service does when
 * it is started, stopped and timed out is [ForegroundExport]'s; the service makes its calls into Android.
 */
class ExportService : Service() {
    private val scope = CoroutineScope(SupervisorJob() + Dispatchers.Default)
    private lateinit var export: ForegroundExport

    override fun onCreate() {
        super.onCreate()
        val lock = PartialWakeLock(getSystemService(PowerManager::class.java), WAKE_LOCK_TAG)
        export = ForegroundExport(InThisService(), lock, scope)
    }

    override fun onBind(intent: Intent?): IBinder? = null

    override fun onStartCommand(
        intent: Intent?,
        flags: Int,
        startId: Int,
    ): Int {
        when (intent?.action) {
            ACTION_STOP -> export.stop()
            else -> export.begin()
        }
        return START_NOT_STICKY
    }

    /**
     * Android 15 gives a type of foreground service a time limit and calls this when it is spent: the service must
     * stop within a few seconds.
     */
    override fun onTimeout(
        startId: Int,
        fgsType: Int,
    ) {
        export.timedOut()
    }

    override fun onDestroy() {
        scope.cancel()
        super.onDestroy()
    }

    /** The export's calls into Android and the studio, made by this service. */
    private inner class InThisService : ExportHost {
        private val notification = ExportNotification(this@ExportService)
        private val studio = (application as PostcardStudioApplication).studio

        override fun startInForeground() {
            startForeground(NOTIFICATION_ID, notification.showing(0uL, 0uL), foregroundServiceType())
        }

        override fun exportIs(state: ExportState) {
            studio.exportIs(state)
            if (state is ExportState.Running) {
                getSystemService(NotificationManager::class.java)
                    .notify(NOTIFICATION_ID, notification.showing(state.done, state.total))
            }
        }

        override suspend fun exportCard(onProgress: ProgressHandler): File {
            val movie = cardMovie()
            movie.delete()
            studio.exportMovie(movie, onProgress)
            return movie
        }

        override var lastWindDown: CompletableDeferred<Unit>?
            get() = studio.lastWindDown
            set(value) {
                studio.lastWindDown = value
            }

        override fun stop() {
            stopForeground(STOP_FOREGROUND_REMOVE)
            stopSelf()
        }
    }

    /**
     * The type the service is started under, always given: `mediaProcessing`, the type built for media work, from
     * Android 15, and `dataSync` before it, where Android 14 rejects `mediaProcessing` and a start with no type.
     */
    private fun foregroundServiceType(): Int =
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.VANILLA_ICE_CREAM) {
            ServiceInfo.FOREGROUND_SERVICE_TYPE_MEDIA_PROCESSING
        } else {
            ServiceInfo.FOREGROUND_SERVICE_TYPE_DATA_SYNC
        }

    companion object {
        /** Stops the export in progress. */
        const val ACTION_STOP = "io.github.christopherlinnett.craftbridge.postcardstudio.STOP"

        private const val NOTIFICATION_ID = 1
        private const val WAKE_LOCK_TAG = "postcardstudio:export"

        /** Starts the export of the card, from the user's tap. */
        fun start(context: Context) {
            context.startForegroundService(Intent(context, ExportService::class.java))
        }

        /** Stops the export in progress. */
        fun stop(context: Context) {
            context.startService(Intent(context, ExportService::class.java).setAction(ACTION_STOP))
        }
    }
}
