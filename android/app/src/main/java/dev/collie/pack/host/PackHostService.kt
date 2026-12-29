package dev.collie.pack.host

import android.app.Notification
import android.app.NotificationChannel
import android.app.NotificationManager
import android.app.PendingIntent
import android.app.Service
import android.content.Context
import android.content.Intent
import android.content.pm.ServiceInfo
import android.content.res.Configuration
import android.net.ConnectivityManager
import android.net.Network
import android.net.NetworkCapabilities
import android.os.Build
import android.os.IBinder
import android.os.PowerManager
import android.util.Log
import androidx.core.app.NotificationCompat
import dev.collie.pack.MainActivity
import dev.collie.pack.R
import dev.collie.pack.ui.Translations
import dev.collie.pack.ui.sidecarText
import dev.collie.pack.ui.tr
import dev.collie.pack.proto.LocalSocketSupervisorClient
import dev.collie.pack.proto.PackRequest
import dev.collie.pack.proto.PackStatus
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.Job
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.cancel
import kotlinx.coroutines.delay
import kotlinx.coroutines.isActive
import kotlinx.coroutines.launch
import java.io.File
import java.util.concurrent.atomic.AtomicBoolean

/**
 * Dedicated `:host` foreground service that owns the `pack-headless` daemon process,
 * exports the Android CA bundle, manages the optional `PARTIAL_WAKE_LOCK`, tracks
 * default network changes, and maintains the persistent hosting notification.
 */
class PackHostService : Service() {

    private val serviceScope = CoroutineScope(SupervisorJob() + Dispatchers.Default)

    private lateinit var paths: HostPaths
    private lateinit var prefsStore: HostPrefsStore
    private lateinit var daemon: PackDaemonProcess
    private lateinit var supervisorClient: LocalSocketSupervisorClient

    private var wakeLock: PowerManager.WakeLock? = null
    private var networkCallback: ConnectivityManager.NetworkCallback? = null
    private var statusLoopJob: Job? = null

    @Volatile
    private var daemonState: PackDaemonProcess.DaemonState = PackDaemonProcess.DaemonState.STOPPED

    @Volatile
    private var lastStatus: PackStatus? = null

    @Volatile
    private var stopping = false

    @Volatile
    private var lastNotificationContent: Pair<String, String>? = null

    @Volatile
    private var startupError: String? = null

    private val statusRefreshInFlight = AtomicBoolean(false)

    override fun onCreate() {
        super.onCreate()
        Translations.load(this)
        paths = HostPaths.fromContext(this)
        prefsStore = HostPrefsStore(paths.prefsFile)
        supervisorClient = LocalSocketSupervisorClient(paths.socketFile.absolutePath)
        daemon = PackDaemonProcess(
            nativeLibraryDir = applicationInfo.nativeLibraryDir,
            paths = paths,
            scope = serviceScope,
            shouldKeepRunning = { !stopping && prefsStore.load().hostingRequested },
            onStateChanged = { state ->
                if (shouldApplyDaemonState(stopping = stopping, currentState = daemonState, nextState = state)) {
                    daemonState = state
                    updateNotificationSafe()
                }
            },
        )
        ensureNotificationChannel()
    }

    override fun onStartCommand(intent: Intent?, flags: Int, startId: Int): Int {
        when (intent?.action) {
            ACTION_STOP -> {
                handleStopHosting(startId)
                return START_NOT_STICKY
            }
            ACTION_REFRESH_PREFS -> {
                val prefs = prefsStore.load()
                if (prefs.hostingRequested && !stopping) {
                    if (!promoteForegroundSafe()) {
                        stopSelf(startId)
                        return START_NOT_STICKY
                    }
                    syncWakeLock(prefs.keepAwake)
                    val caError = exportCaBundleOrRecordError(prefs.trustUserCAs)
                    if (caError != null) {
                        failStartup(startId, caError)
                        return START_NOT_STICKY
                    }
                    updateNotificationSafe()
                } else {
                    handleStopHosting(startId)
                }
                return START_STICKY
            }
            else -> {
                val prefs = if (intent?.action == ACTION_START) {
                    prefsStore.update { it.copy(hostingRequested = true) }
                } else {
                    // System START_STICKY restart with null intent: honor persisted intent.
                    prefsStore.load()
                }
                if (!prefs.hostingRequested) {
                    stopSelf(startId)
                    return START_NOT_STICKY
                }
                stopping = false
                startupError = null
                daemonState = PackDaemonProcess.DaemonState.STARTING
                if (!promoteForegroundSafe()) {
                    // Do not run the daemon in an unpromoted background service; keep
                    // hostingRequested=true so BootReceiver or next app launch can resume.
                    stopSelf(startId)
                    return START_NOT_STICKY
                }
                syncWakeLock(prefs.keepAwake)
                val caError = exportCaBundleOrRecordError(prefs.trustUserCAs)
                if (caError != null) {
                    failStartup(startId, caError)
                    return START_NOT_STICKY
                }
                registerNetworkCallbackIfNeeded()
                daemon.start()
                startStatusPollingIfNeeded()
                return START_STICKY
            }
        }
    }

    override fun onConfigurationChanged(newConfig: Configuration) {
        super.onConfigurationChanged(newConfig)
        Translations.load(this)
        ensureNotificationChannel()
        updateNotificationSafe()
    }

    override fun onTaskRemoved(rootIntent: Intent?) {
        // Intentionally leave hosting running when the user swipes the UI task away.
    }

    override fun onBind(intent: Intent?): IBinder? = null

    override fun onDestroy() {
        stopping = true
        unregisterNetworkCallback()
        statusLoopJob?.cancel()
        if (::daemon.isInitialized) {
            daemon.shutdownNow()
        }
        releaseWakeLock()
        serviceScope.cancel()
        super.onDestroy()
    }

    private fun handleStopHosting(stopStartId: Int) {
        if (stopping) return
        stopping = true
        runCatching {
            prefsStore.update { it.copy(hostingRequested = false) }
        }.onFailure { e ->
            Log.w(TAG, "Failed to persist hostingRequested=false while stopping: ${e.javaClass.simpleName}")
        }
        statusLoopJob?.cancel()
        unregisterNetworkCallback()
        serviceScope.launch {
            daemon.stop()
            // Re-check after stop completes: if the user tapped Start again while stopping,
            // resume cleanly instead of calling stopSelf() on top of the new session.
            if (!stopping || prefsStore.load().hostingRequested) {
                daemon.start()
                startStatusPollingIfNeeded()
                return@launch
            }
            releaseWakeLock()
            try {
                stopForeground(STOP_FOREGROUND_REMOVE)
            } catch (_: Throwable) {
            }
            stopSelf(stopStartId)
        }
    }

    private fun exportCaBundleOrRecordError(includeUserCAs: Boolean): String? {
        val error = prepareCaBundle(paths, includeUserCAs)
        startupError = error
        return error
    }

    private fun failStartup(startId: Int, error: String) {
        startupError = error
        daemonState = PackDaemonProcess.DaemonState.FAILED
        statusLoopJob?.cancel()
        runCatching {
            prefsStore.update { it.copy(hostingRequested = false) }
        }.onFailure { e ->
            Log.w(TAG, "Failed to persist hostingRequested=false after startup failure: ${e.javaClass.simpleName}")
        }
        releaseWakeLock()
        unregisterNetworkCallback()
        try {
            stopForeground(STOP_FOREGROUND_DETACH)
        } catch (_: Throwable) {
        }
        updateNotificationSafe()
        stopping = true
        stopSelf(startId)
    }

    private fun syncWakeLock(keepAwake: Boolean) {
        if (keepAwake) {
            val current = wakeLock
            if (current != null && current.isHeld) return
            try {
                val pm = getSystemService(POWER_SERVICE) as? PowerManager ?: return
                val lock = pm.newWakeLock(PowerManager.PARTIAL_WAKE_LOCK, WAKE_LOCK_TAG).apply {
                    setReferenceCounted(false)
                    acquire()
                }
                wakeLock = lock
            } catch (e: Exception) {
                Log.w(TAG, "Could not acquire wake lock: ${e.javaClass.simpleName}")
            }
        } else {
            releaseWakeLock()
        }
    }

    private fun releaseWakeLock() {
        val lock = wakeLock
        wakeLock = null
        if (lock != null && lock.isHeld) {
            try {
                lock.release()
            } catch (_: Throwable) {
            }
        }
    }

    private fun registerNetworkCallbackIfNeeded() {
        if (networkCallback != null) return
        val cm = getSystemService(CONNECTIVITY_SERVICE) as? ConnectivityManager ?: return
        val callback = object : ConnectivityManager.NetworkCallback() {
            override fun onAvailable(network: Network) {
                triggerImmediateStatusRefresh()
            }

            override fun onLost(network: Network) {
                triggerImmediateStatusRefresh()
            }

            override fun onCapabilitiesChanged(network: Network, networkCapabilities: NetworkCapabilities) {
                triggerImmediateStatusRefresh()
            }
        }
        try {
            cm.registerDefaultNetworkCallback(callback)
            networkCallback = callback
        } catch (e: Exception) {
            Log.w(TAG, "Failed to register network callback: ${e.javaClass.simpleName}")
        }
    }

    private fun unregisterNetworkCallback() {
        val callback = networkCallback ?: return
        networkCallback = null
        val cm = getSystemService(CONNECTIVITY_SERVICE) as? ConnectivityManager ?: return
        try {
            cm.unregisterNetworkCallback(callback)
        } catch (_: Throwable) {
        }
    }

    private fun startStatusPollingIfNeeded() {
        if (statusLoopJob?.isActive == true) return
        statusLoopJob = serviceScope.launch {
            while (isActive && !stopping) {
                refreshStatusOnce()
                delay(NOTIFICATION_POLL_INTERVAL_MS)
            }
        }
    }

    private fun triggerImmediateStatusRefresh() {
        if (stopping) return
        if (!statusRefreshInFlight.compareAndSet(false, true)) return
        serviceScope.launch {
            try {
                refreshStatusOnce()
            } finally {
                statusRefreshInFlight.set(false)
            }
        }
    }

    private suspend fun refreshStatusOnce() {
        val reply = supervisorClient.send(PackRequest.Status, timeoutMs = 2_500).getOrNull()
        if (reply != null && reply.ok && reply.status != null) {
            lastStatus = reply.status
        }
        updateNotificationSafe()
    }

    private fun ensureNotificationChannel() {
        val nm = getSystemService(NOTIFICATION_SERVICE) as? NotificationManager ?: return
        val channel = NotificationChannel(
            CHANNEL_ID,
            tr("Pack status"),
            NotificationManager.IMPORTANCE_LOW,
        ).apply {
            description = tr("Shows whether Pack is running on this phone.")
            setShowBadge(false)
        }
        nm.createNotificationChannel(channel)
    }

    private fun promoteForegroundSafe(): Boolean {
        val notification = buildNotification()
        return try {
            if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.UPSIDE_DOWN_CAKE) {
                startForeground(
                    NOTIFICATION_ID,
                    notification,
                    ServiceInfo.FOREGROUND_SERVICE_TYPE_SPECIAL_USE,
                )
            } else {
                startForeground(NOTIFICATION_ID, notification)
            }
            true
        } catch (e: Exception) {
            Log.e(TAG, "startForeground failed: ${e.javaClass.simpleName}")
            false
        }
    }

    private fun updateNotificationSafe() {
        if (stopping) return
        val content = notificationContent()
        if (lastNotificationContent == content) return
        lastNotificationContent = content
        val nm = getSystemService(NOTIFICATION_SERVICE) as? NotificationManager ?: return
        try {
            nm.notify(NOTIFICATION_ID, buildNotification(content))
        } catch (_: SecurityException) {
            // POST_NOTIFICATIONS denied; hosting still continues safely.
        } catch (_: Throwable) {
        }
    }

    private fun notificationContent(): Pair<String, String> {
        val status = lastStatus
        val title = when (daemonState) {
            PackDaemonProcess.DaemonState.RUNNING -> tr("Pack is running")
            PackDaemonProcess.DaemonState.STARTING -> tr("Pack is starting…")
            PackDaemonProcess.DaemonState.BACKOFF -> tr("Pack is restarting…")
            PackDaemonProcess.DaemonState.FAILED -> tr("Pack could not start")
            PackDaemonProcess.DaemonState.STOPPED -> tr("Pack is off")
        }
        val text = when {
            daemonState == PackDaemonProcess.DaemonState.FAILED -> startupError ?: tr("Open Pack to see its logs.")
            daemonState == PackDaemonProcess.DaemonState.BACKOFF -> tr("Pack stopped unexpectedly and will try again.")
            daemonState != PackDaemonProcess.DaemonState.RUNNING || status == null -> tr("This can take a few seconds.")
            else -> listOfNotNull(
                "CollieSocket: ${sidecarText(status.colliesocket)}",
                status.remote?.let { "Collie Whistle: ${sidecarText(it.provider)}" },
            ).joinToString("\n")
        }
        return title to text
    }

    private fun buildNotification(content: Pair<String, String> = notificationContent()): Notification {
        lastNotificationContent = content
        val (title, text) = content
        val openIntent = PendingIntent.getActivity(
            this,
            0,
            Intent(this, MainActivity::class.java).apply {
                flags = Intent.FLAG_ACTIVITY_SINGLE_TOP or Intent.FLAG_ACTIVITY_CLEAR_TOP
            },
            PendingIntent.FLAG_UPDATE_CURRENT or PendingIntent.FLAG_IMMUTABLE,
        )
        val stopPendingIntent = PendingIntent.getService(
            this,
            1,
            stopIntent(this),
            PendingIntent.FLAG_UPDATE_CURRENT or PendingIntent.FLAG_IMMUTABLE,
        )

        return NotificationCompat.Builder(this, CHANNEL_ID)
            .setSmallIcon(R.drawable.ic_stat_pack)
            .setContentTitle(title)
            .setContentText(text)
            .setStyle(NotificationCompat.BigTextStyle().bigText(text))
            .setOngoing(daemonState != PackDaemonProcess.DaemonState.FAILED)
            .setOnlyAlertOnce(true)
            .setCategory(NotificationCompat.CATEGORY_SERVICE)
            .setContentIntent(openIntent)
            .addAction(0, tr("Stop"), stopPendingIntent)
            .build()
    }

    companion object {
        private const val TAG = "PackHostService"
        const val CHANNEL_ID = "collie_pack_hosting"
        const val NOTIFICATION_ID = 1001

        const val ACTION_START = "im.collie.pack.action.START_HOSTING"
        const val ACTION_STOP = "im.collie.pack.action.STOP_HOSTING"
        const val ACTION_REFRESH_PREFS = "im.collie.pack.action.REFRESH_PREFS"

        private const val NOTIFICATION_POLL_INTERVAL_MS = 5_000L
        private const val WAKE_LOCK_TAG = "im.collie.pack:host"

        fun startIntent(context: Context): Intent =
            Intent(context, PackHostService::class.java).setAction(ACTION_START)

        fun stopIntent(context: Context): Intent =
            Intent(context, PackHostService::class.java).setAction(ACTION_STOP)

        fun refreshPrefsIntent(context: Context): Intent =
            Intent(context, PackHostService::class.java).setAction(ACTION_REFRESH_PREFS)

        internal fun shouldApplyDaemonState(
            stopping: Boolean,
            currentState: PackDaemonProcess.DaemonState,
            nextState: PackDaemonProcess.DaemonState,
        ): Boolean {
            if (nextState == PackDaemonProcess.DaemonState.STOPPED &&
                (stopping || currentState == PackDaemonProcess.DaemonState.FAILED)
            ) {
                return false
            }
            return true
        }

        internal fun prepareCaBundle(
            paths: HostPaths,
            includeUserCAs: Boolean,
            exporter: (File, Boolean) -> Int = CaBundleExporter::exportAndroidCaBundle,
        ): String? {
            return try {
                paths.ensurePrivateDirs()
                val count = exporter(paths.caBundleFile, includeUserCAs)
                if (count <= 0 || !paths.caBundleFile.isFile || paths.caBundleFile.length() <= 0L) {
                    "Trusted CA bundle is missing or empty after export."
                } else {
                    Log.i(TAG, "Exported $count CA certificates (includeUserCAs=$includeUserCAs)")
                    null
                }
            } catch (e: Exception) {
                Log.e(TAG, "Failed to export Android CA bundle: ${e.javaClass.simpleName}")
                "Failed to export trusted CA certificates (${e.javaClass.simpleName})."
            }
        }
    }
}
