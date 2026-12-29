package dev.collie.pack.host

import android.util.Log
import dev.collie.pack.proto.LocalSocketSupervisorClient
import dev.collie.pack.proto.PackRequest
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.Job
import kotlinx.coroutines.delay
import kotlinx.coroutines.isActive
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext
import java.io.File
import java.io.OutputStream
import java.util.concurrent.TimeUnit
import java.util.concurrent.atomic.AtomicBoolean

/**
 * Supervises the native `libcollie_pack_headless.so daemon --exit-on-stdin-eof` child process
 * inside the `:host` process. Keeps the child's stdin open while running so a `SIGKILL` of `:host`
 * delivers EOF and tears down `pack-headless` and every managed sidecar cleanly.
 */
class PackDaemonProcess(
    private val nativeLibraryDir: String,
    private val paths: HostPaths,
    private val scope: CoroutineScope,
    private val shouldKeepRunning: () -> Boolean,
    private val onStateChanged: (DaemonState) -> Unit,
) {
    enum class DaemonState {
        STOPPED,
        STARTING,
        RUNNING,
        BACKOFF,
        FAILED,
    }

    private val lock = Any()
    private val stopRequested = AtomicBoolean(false)

    @Volatile
    private var currentProcess: Process? = null

    @Volatile
    private var currentStdin: OutputStream? = null

    private var supervisorJob: Job? = null

    fun isRunning(): Boolean {
        val p = currentProcess ?: return false
        return p.isAlive
    }

    fun start() {
        synchronized(lock) {
            if (supervisorJob?.isActive == true) return
            stopRequested.set(false)
            supervisorJob = scope.launch(Dispatchers.IO) {
                superviseLoop()
            }
        }
    }

    fun shutdownNow() {
        stopRequested.set(true)
        val jobToCancel: Job?
        val proc: Process?
        val stdin: OutputStream?
        synchronized(lock) {
            jobToCancel = supervisorJob
            proc = currentProcess
            stdin = currentStdin
            supervisorJob = null
            currentProcess = null
            currentStdin = null
        }
        jobToCancel?.cancel()
        try {
            stdin?.close()
        } catch (_: Throwable) {
        }
        try {
            proc?.destroy()
            if (proc != null && !proc.waitFor(1, TimeUnit.SECONDS)) {
                proc.destroyForcibly()
            }
        } catch (_: Throwable) {
            try {
                proc?.destroyForcibly()
            } catch (_: Throwable) {
            }
        }
        onStateChanged(DaemonState.STOPPED)
    }

    suspend fun stop() {
        stopRequested.set(true)
        val jobToJoin: Job?
        val proc: Process?
        val stdin: OutputStream?
        synchronized(lock) {
            jobToJoin = supervisorJob
            proc = currentProcess
            stdin = currentStdin
        }

        withContext(Dispatchers.IO) {
            // 1. Ask supervisor to shut down sidecars cleanly over the Unix control socket.
            if (paths.socketFile.exists()) {
                try {
                    LocalSocketSupervisorClient(paths.socketFile.absolutePath)
                        .sendBlocking(PackRequest.Stop, timeoutMs = 2_000)
                } catch (_: Throwable) {
                    // Best-effort; EOF on stdin below also triggers graceful shutdown.
                }
            }

            // 2. Close stdin so --exit-on-stdin-eof triggers shutdown even if the socket is wedged.
            try {
                stdin?.close()
            } catch (_: Throwable) {
            }

            // 3. Wait up to 5 seconds before forcibly terminating.
            if (proc != null) {
                try {
                    val exited = proc.waitFor(GRACEFUL_STOP_TIMEOUT_SECONDS, TimeUnit.SECONDS)
                    if (!exited) {
                        Log.w(TAG, "pack-headless did not exit within ${GRACEFUL_STOP_TIMEOUT_SECONDS}s; destroying forcibly")
                        proc.destroyForcibly()
                        proc.waitFor(2, TimeUnit.SECONDS)
                    }
                } catch (_: InterruptedException) {
                    proc.destroyForcibly()
                } catch (_: Throwable) {
                }
            }
        }

        jobToJoin?.cancel()
        synchronized(lock) {
            if (currentProcess === proc) {
                currentProcess = null
                currentStdin = null
            }
            if (supervisorJob === jobToJoin) {
                supervisorJob = null
            }
        }
        onStateChanged(DaemonState.STOPPED)
    }

    private suspend fun superviseLoop() {
        var backoffMs = INITIAL_BACKOFF_MS
        while (scope.isActive && !stopRequested.get() && shouldKeepRunning()) {
            onStateChanged(DaemonState.STARTING)
            val launchedAt = System.currentTimeMillis()
            val process = try {
                spawnDaemon()
            } catch (e: Exception) {
                Log.e(TAG, "Failed to spawn pack-headless: ${e.javaClass.simpleName}")
                onStateChanged(DaemonState.FAILED)
                if (!shouldKeepRunning() || stopRequested.get()) break
                delay(backoffMs)
                backoffMs = (backoffMs * 2).coerceAtMost(MAX_BACKOFF_MS)
                continue
            }

            val abortedBeforeRun = synchronized(lock) {
                if (stopRequested.get() || !shouldKeepRunning()) {
                    true
                } else {
                    currentProcess = process
                    currentStdin = process.outputStream
                    false
                }
            }
            if (abortedBeforeRun) {
                try {
                    process.outputStream.close()
                } catch (_: Throwable) {
                }
                try {
                    process.destroyForcibly()
                } catch (_: Throwable) {
                }
                break
            }
            onStateChanged(DaemonState.RUNNING)

            val exitCode = try {
                withContext(Dispatchers.IO) {
                    process.waitFor()
                }
            } catch (_: CancellationException) {
                break
            } catch (_: InterruptedException) {
                break
            } finally {
                try {
                    process.outputStream.close()
                } catch (_: Throwable) {
                }
                synchronized(lock) {
                    if (currentProcess === process) {
                        currentProcess = null
                        currentStdin = null
                    }
                }
            }

            if (stopRequested.get() || !shouldKeepRunning()) {
                break
            }

            val uptimeMs = System.currentTimeMillis() - launchedAt
            if (uptimeMs >= HEALTHY_UPTIME_RESET_MS) {
                backoffMs = INITIAL_BACKOFF_MS
            }
            Log.w(TAG, "pack-headless exited unexpectedly (code=$exitCode, uptimeMs=$uptimeMs); restarting in ${backoffMs}ms")
            onStateChanged(DaemonState.BACKOFF)
            delay(backoffMs)
            backoffMs = (backoffMs * 2).coerceAtMost(MAX_BACKOFF_MS)
        }
        onStateChanged(DaemonState.STOPPED)
    }

    private fun spawnDaemon(): Process {
        paths.ensurePrivateDirs()
        val headlessBin = File(nativeLibraryDir, BIN_HEADLESS)
        if (!headlessBin.isFile) {
            throw IllegalStateException("Missing native sidecar executable: $BIN_HEADLESS")
        }
        if (!paths.caBundleFile.isFile || paths.caBundleFile.length() <= 0L) {
            throw IllegalStateException("Missing or empty CA bundle: ${paths.caBundleFile.absolutePath}")
        }
        val builder = ProcessBuilder(
            headlessBin.absolutePath,
            "daemon",
            "--exit-on-stdin-eof",
        )
        builder.directory(paths.dataDir)
        val devNull = File("/dev/null")
        builder.redirectOutput(ProcessBuilder.Redirect.to(devNull))
        val logsDir = File(paths.dataDir, "logs")
        logsDir.mkdirs()
        val stderrLog = File(logsDir, "pack-headless.stderr.log")
        builder.redirectError(ProcessBuilder.Redirect.to(stderrLog))

        val env = builder.environment()
        env["COLLIE_PACK_DATA_DIR"] = paths.dataDir.absolutePath
        env["COLLIE_PACK_RUNTIME_DIR"] = paths.runtimeDir.absolutePath
        env["COLLIE_PACK_BIN_MOLLYSOCKET"] = File(nativeLibraryDir, BIN_MOLLYSOCKET).absolutePath
        env["COLLIE_PACK_BIN_WHISTLE"] = File(nativeLibraryDir, BIN_WHISTLE).absolutePath
        env["COLLIE_PACK_BIN_TUNNEL"] = File(nativeLibraryDir, BIN_TUNNEL).absolutePath
        env["COLLIE_PACK_BIN_CLOUDFLARED"] = File(nativeLibraryDir, BIN_CLOUDFLARED).absolutePath
        env["SSL_CERT_FILE"] = paths.caBundleFile.absolutePath

        return builder.start()
    }

    companion object {
        private const val TAG = "PackDaemonProcess"
        private const val GRACEFUL_STOP_TIMEOUT_SECONDS = 5L
        private const val INITIAL_BACKOFF_MS = 1_000L
        private const val MAX_BACKOFF_MS = 30_000L
        private const val HEALTHY_UPTIME_RESET_MS = 30_000L

        const val BIN_HEADLESS = "libcollie_pack_headless.so"
        const val BIN_MOLLYSOCKET = "libcolliesocket.so"
        const val BIN_WHISTLE = "libcollie_whistle.so"
        const val BIN_TUNNEL = "libpack_tunnel.so"
        const val BIN_CLOUDFLARED = "libcloudflared.so"
    }
}
