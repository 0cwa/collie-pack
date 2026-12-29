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
import android.os.Handler
import android.os.IBinder
import android.os.Looper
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
    private val mainHandler by lazy { Handler(Looper.getMainLooper()) }

    private lateinit var paths: HostPaths
    private lateinit var prefsStore: HostPrefsStore
    private lateinit var daemon: PackDaemonProcess
    private lateinit var supervisorClient: LocalSocketSupervisorClient

    private var wakeLock: PowerManager.WakeLock? = null
    private var networkCallback: ConnectivityManager.NetworkCallback? = null
    private var statusLoopJob: Job? = null

    private val lifecycle = HostLifecycleState()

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
            shouldKeepRunning = { generation ->
                lifecycle.shouldKeepRunning(generation) && prefsStore.load().hostingRequested
            },
            onStateChanged = { generation, state ->
                if (lifecycle.applyDaemonState(generation, state)) {
                    updateNotificationSafe(generation)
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
                val generation = lifecycle.currentGeneration()
                if (prefs.hostingRequested && lifecycle.shouldKeepRunning(generation)) {
                    if (!promoteForegroundSafe(generation)) {
                        stopSelfResult(startId)
                        return START_NOT_STICKY
                    }
                    syncWakeLock(prefs.keepAwake)
                    val caError = exportCaBundleOrNull(prefs.trustUserCAs)
                    if (caError != null) {
                        failStartup(startId, caError)
                        return START_NOT_STICKY
                    }
                    updateNotificationSafe(generation)
                } else if (!prefs.hostingRequested) {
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
                return executeStart(
                    lifecycle = lifecycle,
                    startId = startId,
                    prefs = prefs,
                    promoteForeground = ::promoteForegroundSafe,
                    syncWakeLock = ::syncWakeLock,
                    exportCaBundle = ::exportCaBundleOrNull,
                    failStartup = ::failStartup,
                    registerNetworkCallback = ::registerNetworkCallbackIfNeeded,
                    startDaemon = daemon::start,
                    startStatusPolling = ::startStatusPollingIfNeeded,
                    stopSelfForId = { id -> stopSelfResult(id) },
                )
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
        val destroyGeneration = lifecycle.beginDestroy()
        unregisterNetworkCallback()
        statusLoopJob?.cancel()
        if (::daemon.isInitialized) {
            daemon.shutdownNow(destroyGeneration)
        }
        releaseWakeLock()
        serviceScope.cancel()
        super.onDestroy()
    }

    private fun handleStopHosting(stopStartId: Int) {
        val stopGeneration = lifecycle.beginStop(stopStartId) ?: return
        runCatching {
            prefsStore.update { it.copy(hostingRequested = false) }
        }.onFailure { e ->
            Log.w(TAG, "Failed to persist hostingRequested=false while stopping: ${e.javaClass.simpleName}")
        }
        statusLoopJob?.cancel()
        unregisterNetworkCallback()
        serviceScope.launch {
            daemon.stop(stopGeneration)
            // Re-check in-memory lifecycle state after stop completes: only a newer Start intent
            // supersedes this Stop. A failed preference write must never trigger a restart.
            when (val completion = lifecycle.completeStop(stopGeneration)) {
                is HostLifecycleState.StopCompletion.SupersededByStart -> {
                    mainHandler.post {
                        if (lifecycle.shouldKeepRunning(completion.activeGeneration)) {
                            daemon.start(completion.activeGeneration)
                            startStatusPollingIfNeeded()
                        }
                    }
                }
                HostLifecycleState.StopCompletion.FinishTeardown -> {
                    mainHandler.post {
                        finishStopTeardownOnMainThread(stopGeneration)
                    }
                }
                HostLifecycleState.StopCompletion.AbortNoRestart -> {
                    // Superseded by a newer stop, failure, or destroy.
                }
            }
        }
    }

    private fun finishStopTeardownOnMainThread(stopGeneration: Long) {
        lifecycle.executeStopTeardown(stopGeneration) { latestStopStartId ->
            releaseWakeLock()
            try {
                stopForeground(STOP_FOREGROUND_REMOVE)
            } catch (_: Throwable) {
            }
            stopSelfResult(latestStopStartId)
        }
    }

    private fun exportCaBundleOrNull(includeUserCAs: Boolean): String? =
        prepareCaBundle(paths, includeUserCAs)

    private fun failStartup(startId: Int, error: String) {
        val failureSnapshot = lifecycle.beginFailStartup(error)
        statusLoopJob?.cancel()
        runCatching {
            prefsStore.update { it.copy(hostingRequested = false) }
        }.onFailure { e ->
            Log.w(TAG, "Failed to persist hostingRequested=false after startup failure: ${e.javaClass.simpleName}")
        }
        releaseWakeLock()
        unregisterNetworkCallback()
        postFailureNotification(failureSnapshot)
        if (::daemon.isInitialized) {
            serviceScope.launch {
                daemon.stop(failureSnapshot.generation)
            }
        }
        stopSelfResult(startId)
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
            while (isActive && lifecycle.shouldKeepRunning()) {
                refreshStatusOnce()
                delay(NOTIFICATION_POLL_INTERVAL_MS)
            }
        }
    }

    private fun triggerImmediateStatusRefresh() {
        if (!lifecycle.shouldKeepRunning()) return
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
        val generation = lifecycle.currentGeneration()
        val reply = supervisorClient.send(PackRequest.Status, timeoutMs = 2_500).getOrNull()
        val status = reply?.takeIf { it.ok }?.status ?: return
        if (lifecycle.applyStatus(generation, status)) {
            updateNotificationSafe(generation)
        }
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

    private fun promoteForegroundSafe(expectedGeneration: Long): Boolean =
        lifecycle.promoteForeground(
            expectedGeneration = expectedGeneration,
            render = ::notificationContent,
        ) { snapshot, content ->
            val notification = buildNotification(content, snapshot)
            try {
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

    private fun updateNotificationSafe(expectedGeneration: Long? = null) {
        lifecycle.publishActiveNotification(
            expectedGeneration = expectedGeneration,
            render = ::notificationContent,
        ) { snapshot, content ->
            val nm = getSystemService(NOTIFICATION_SERVICE) as? NotificationManager
                ?: return@publishActiveNotification
            try {
                nm.notify(NOTIFICATION_ID, buildNotification(content, snapshot))
            } catch (_: SecurityException) {
                // POST_NOTIFICATIONS denied; hosting still continues safely.
            } catch (_: Throwable) {
            }
        }
    }

    private fun postFailureNotification(snapshot: HostLifecycleState.Snapshot) {
        lifecycle.publishFailureNotification(
            expectedGeneration = snapshot.generation,
            render = ::notificationContent,
        ) { current, content ->
            try {
                stopForeground(STOP_FOREGROUND_DETACH)
            } catch (_: Throwable) {
            }
            val nm = getSystemService(NOTIFICATION_SERVICE) as? NotificationManager
                ?: return@publishFailureNotification
            try {
                nm.notify(NOTIFICATION_ID, buildNotification(content, current))
            } catch (_: SecurityException) {
                // POST_NOTIFICATIONS denied; hosting still continues safely.
            } catch (_: Throwable) {
            }
        }
    }

    private fun buildNotification(
        content: Pair<String, String>,
        snapshot: HostLifecycleState.Snapshot,
    ): Notification {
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
            .setOngoing(!snapshot.startupFailed)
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

        internal fun notificationContent(snapshot: HostLifecycleState.Snapshot): Pair<String, String> {
            val status = snapshot.lastStatus
            val title = when (snapshot.daemonState) {
                PackDaemonProcess.DaemonState.RUNNING -> tr("Pack is running")
                PackDaemonProcess.DaemonState.STARTING -> tr("Pack is starting…")
                PackDaemonProcess.DaemonState.BACKOFF -> tr("Pack is restarting…")
                PackDaemonProcess.DaemonState.FAILED -> tr("Pack could not start")
                PackDaemonProcess.DaemonState.STOPPED -> tr("Pack is off")
            }
            val text = when {
                snapshot.daemonState == PackDaemonProcess.DaemonState.FAILED ->
                    snapshot.startupError ?: tr("Open Pack to see its logs.")
                snapshot.daemonState == PackDaemonProcess.DaemonState.BACKOFF ->
                    tr("Pack stopped unexpectedly and will try again.")
                snapshot.daemonState != PackDaemonProcess.DaemonState.RUNNING || status == null ->
                    tr("This can take a few seconds.")
                else -> listOfNotNull(
                    "CollieSocket: ${sidecarText(status.colliesocket)}",
                    status.remote?.let { "Collie Whistle: ${sidecarText(it.provider)}" },
                ).joinToString("\n")
            }
            return title to text
        }

        internal fun executeStart(
            lifecycle: HostLifecycleState,
            startId: Int,
            prefs: HostPrefs,
            promoteForeground: (Long) -> Boolean,
            syncWakeLock: (Boolean) -> Unit,
            exportCaBundle: (Boolean) -> String?,
            failStartup: (Int, String) -> Unit,
            registerNetworkCallback: () -> Unit,
            startDaemon: (Long) -> Unit,
            startStatusPolling: () -> Unit,
            stopSelfForId: (Int) -> Unit,
        ): Int {
            if (!prefs.hostingRequested) {
                stopSelfForId(startId)
                return START_NOT_STICKY
            }
            val startOutcome = lifecycle.beginStart()
            if (!promoteForeground(startOutcome.generation)) {
                // Do not run the daemon in an unpromoted background service; keep
                // hostingRequested=true so BootReceiver or next app launch can resume.
                if (startOutcome.freshStart) {
                    lifecycle.beginDestroy()
                    stopSelfForId(startId)
                    return START_NOT_STICKY
                }
                return START_STICKY
            }
            syncWakeLock(prefs.keepAwake)
            if (startOutcome.freshStart) {
                val caError = exportCaBundle(prefs.trustUserCAs)
                if (caError != null) {
                    failStartup(startId, caError)
                    return START_NOT_STICKY
                }
            }
            registerNetworkCallback()
            startDaemon(startOutcome.generation)
            startStatusPolling()
            return START_STICKY
        }

        internal fun isActiveDaemonState(
            state: PackDaemonProcess.DaemonState,
            startupFailed: Boolean,
        ): Boolean =
            state == PackDaemonProcess.DaemonState.STARTING ||
                state == PackDaemonProcess.DaemonState.RUNNING ||
                state == PackDaemonProcess.DaemonState.BACKOFF ||
                (state == PackDaemonProcess.DaemonState.FAILED && !startupFailed)

        internal fun shouldApplyDaemonState(
            expectedGeneration: Long,
            currentGeneration: Long,
            stopping: Boolean,
            startupFailed: Boolean,
        ): Boolean {
            if (expectedGeneration != currentGeneration || stopping || startupFailed) {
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

/**
 * Thread-safe lifecycle coordinator for [PackHostService]. Tracks a monotonic generation so
 * stale daemon callbacks, in-flight status polls, and failed preference writes during Stop
 * cannot overwrite a failure notification, trigger an unintended restart, or reset an active
 * `RUNNING` notification back to `STARTING` on a duplicate Start intent.
 *
 * Notification posting (`startForeground` / `notify` / detached failure) is serialized under
 * the lifecycle lock together with the generation and terminal-state checks, so a racing
 * active update can never overwrite `failStartup()`'s detached notification.
 */
internal class HostLifecycleState {

    sealed class StopCompletion {
        data object FinishTeardown : StopCompletion()
        data class SupersededByStart(val activeGeneration: Long) : StopCompletion()
        data object AbortNoRestart : StopCompletion()
    }

    data class StartOutcome(
        val generation: Long,
        val freshStart: Boolean,
    )

    data class Snapshot(
        val generation: Long,
        val daemonState: PackDaemonProcess.DaemonState,
        val startupFailed: Boolean,
        val startupError: String?,
        val lastStatus: PackStatus?,
    )

    private val lock = Any()
    private var daemonState: PackDaemonProcess.DaemonState = PackDaemonProcess.DaemonState.STOPPED
    private var stopping: Boolean = false
    private var stopRequested: Boolean = false
    private var stopInFlight: Boolean = false
    private var startupFailed: Boolean = false
    private var pendingStopStartId: Int? = null
    private var generation: Long = 0L
    private var startupError: String? = null
    private var lastStatus: PackStatus? = null
    private var lastNotificationContent: Pair<String, String>? = null

    fun beginStart(): StartOutcome = synchronized(lock) {
        val alreadyActive = !stopping && !stopRequested && !startupFailed &&
            PackHostService.isActiveDaemonState(daemonState, startupFailed)
        if (alreadyActive) {
            return StartOutcome(generation = generation, freshStart = false)
        }
        generation += 1
        stopping = false
        stopRequested = false
        stopInFlight = false
        startupFailed = false
        pendingStopStartId = null
        startupError = null
        lastStatus = null
        lastNotificationContent = null
        daemonState = PackDaemonProcess.DaemonState.STARTING
        StartOutcome(generation = generation, freshStart = true)
    }

    fun beginStop(stopStartId: Int): Long? = synchronized(lock) {
        if (stopping && stopRequested && stopInFlight) {
            pendingStopStartId = stopStartId
            return null
        }
        generation += 1
        stopping = true
        stopRequested = true
        stopInFlight = true
        pendingStopStartId = stopStartId
        generation
    }

    fun completeStop(stopGeneration: Long): StopCompletion = synchronized(lock) {
        when {
            generation == stopGeneration && stopRequested -> StopCompletion.FinishTeardown
            generation != stopGeneration && !stopping && !stopRequested && !startupFailed ->
                StopCompletion.SupersededByStart(generation)
            else -> StopCompletion.AbortNoRestart
        }
    }

    fun executeStopTeardown(
        stopGeneration: Long,
        teardown: (latestStopStartId: Int) -> Unit,
    ): Boolean = synchronized(lock) {
        if (generation != stopGeneration || !stopRequested || !stopping) {
            return false
        }
        val latestStopStartId = pendingStopStartId ?: return false
        stopInFlight = false
        pendingStopStartId = null
        teardown(latestStopStartId)
        true
    }

    fun beginFailStartup(error: String): Snapshot = synchronized(lock) {
        generation += 1
        stopping = true
        stopRequested = true
        stopInFlight = false
        startupFailed = true
        pendingStopStartId = null
        startupError = error
        daemonState = PackDaemonProcess.DaemonState.FAILED
        lastNotificationContent = null
        Snapshot(generation, daemonState, startupFailed, startupError, lastStatus)
    }

    fun beginDestroy(): Long = synchronized(lock) {
        generation += 1
        stopping = true
        stopRequested = true
        stopInFlight = false
        pendingStopStartId = null
        generation
    }

    fun applyDaemonState(
        expectedGeneration: Long,
        nextState: PackDaemonProcess.DaemonState,
    ): Boolean = synchronized(lock) {
        if (!PackHostService.shouldApplyDaemonState(
                expectedGeneration = expectedGeneration,
                currentGeneration = generation,
                stopping = stopping || stopRequested,
                startupFailed = startupFailed,
            )
        ) {
            return false
        }
        daemonState = nextState
        true
    }

    fun applyStatus(expectedGeneration: Long, status: PackStatus): Boolean = synchronized(lock) {
        if (generation != expectedGeneration || stopping || stopRequested || startupFailed) {
            return false
        }
        lastStatus = status
        true
    }

    fun shouldKeepRunning(): Boolean = synchronized(lock) {
        !stopping && !stopRequested && !startupFailed
    }

    fun shouldKeepRunning(expectedGeneration: Long): Boolean = synchronized(lock) {
        generation == expectedGeneration && !stopping && !stopRequested && !startupFailed
    }

    fun currentGeneration(): Long = synchronized(lock) { generation }

    fun snapshot(): Snapshot = synchronized(lock) {
        Snapshot(generation, daemonState, startupFailed, startupError, lastStatus)
    }

    fun promoteForeground(
        expectedGeneration: Long,
        render: (Snapshot) -> Pair<String, String>,
        promote: (Snapshot, Pair<String, String>) -> Boolean,
    ): Boolean = synchronized(lock) {
        if (generation != expectedGeneration || stopping || stopRequested || startupFailed) {
            return false
        }
        val snap = Snapshot(generation, daemonState, startupFailed, startupError, lastStatus)
        val content = render(snap)
        val promoted = promote(snap, content)
        if (promoted) {
            lastNotificationContent = content
        }
        promoted
    }

    fun publishActiveNotification(
        expectedGeneration: Long? = null,
        render: (Snapshot) -> Pair<String, String>,
        post: (Snapshot, Pair<String, String>) -> Unit,
    ): Boolean = synchronized(lock) {
        if (stopping || stopRequested || startupFailed) {
            return false
        }
        if (expectedGeneration != null && generation != expectedGeneration) {
            return false
        }
        val snap = Snapshot(generation, daemonState, startupFailed, startupError, lastStatus)
        val content = render(snap)
        if (lastNotificationContent == content) {
            return false
        }
        lastNotificationContent = content
        post(snap, content)
        true
    }

    fun publishFailureNotification(
        expectedGeneration: Long,
        render: (Snapshot) -> Pair<String, String>,
        post: (Snapshot, Pair<String, String>) -> Unit,
    ): Boolean = synchronized(lock) {
        if (generation != expectedGeneration || !startupFailed) {
            return false
        }
        val snap = Snapshot(generation, daemonState, startupFailed, startupError, lastStatus)
        val content = render(snap)
        if (lastNotificationContent == content) {
            return false
        }
        lastNotificationContent = content
        post(snap, content)
        true
    }
}
