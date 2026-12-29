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

/**
 * Supervises the native `libcollie_pack_headless.so daemon --exit-on-stdin-eof` child process
 * inside the `:host` process. Keeps the child's stdin open while running so a `SIGKILL` of `:host`
 * delivers EOF and tears down `pack-headless` and every managed sidecar cleanly.
 */
class PackDaemonProcess internal constructor(
    private val nativeLibraryDir: String,
    private val paths: HostPaths,
    private val scope: CoroutineScope,
    private val shouldKeepRunning: (Long) -> Boolean,
    private val onStateChanged: (Long, DaemonState) -> Unit,
    private val initialBackoffMs: Long,
    private val processSpawner: (() -> Process)?,
) {
    constructor(
        nativeLibraryDir: String,
        paths: HostPaths,
        scope: CoroutineScope,
        shouldKeepRunning: (Long) -> Boolean,
        onStateChanged: (Long, DaemonState) -> Unit,
    ) : this(
        nativeLibraryDir = nativeLibraryDir,
        paths = paths,
        scope = scope,
        shouldKeepRunning = shouldKeepRunning,
        onStateChanged = onStateChanged,
        initialBackoffMs = INITIAL_BACKOFF_MS,
        processSpawner = null,
    )

    enum class DaemonState {
        STOPPED,
        STARTING,
        RUNNING,
        BACKOFF,
        FAILED,
    }

    private val lock = Any()
    private var activeGeneration: Long = 0L
    private var stoppedThroughGeneration: Long = 0L
    private var currentProcessGeneration: Long = 0L
    private var supervisorJobGeneration: Long = 0L

    @Volatile
    private var currentProcess: Process? = null

    @Volatile
    private var currentStdin: OutputStream? = null

    private var supervisorJob: Job? = null

    fun isRunning(): Boolean {
        val p = currentProcess ?: return false
        return p.isAlive
    }

    fun start(generation: Long) {
        synchronized(lock) {
            if (generation <= stoppedThroughGeneration) return
            if (generation < activeGeneration) return
            if (generation == activeGeneration && supervisorJob?.isActive == true) return
            val previousJob = supervisorJob
            val previousProc: Process?
            val previousStdin: OutputStream?
            if (currentProcessGeneration > 0L && currentProcessGeneration < generation) {
                previousProc = currentProcess
                previousStdin = currentStdin
                currentProcess = null
                currentStdin = null
                currentProcessGeneration = 0L
            } else {
                previousProc = null
                previousStdin = null
            }
            activeGeneration = generation
            supervisorJobGeneration = generation
            supervisorJob = scope.launch(Dispatchers.IO) {
                if (previousStdin != null) {
                    try {
                        previousStdin.close()
                    } catch (_: Throwable) {
                    }
                }
                if (previousProc != null) {
                    try {
                        if (!previousProc.waitFor(GRACEFUL_STOP_TIMEOUT_SECONDS, TimeUnit.SECONDS)) {
                            previousProc.destroyForcibly()
                            previousProc.waitFor(2, TimeUnit.SECONDS)
                        }
                    } catch (_: Throwable) {
                        try {
                            previousProc.destroyForcibly()
                        } catch (_: Throwable) {
                        }
                    }
                }
                previousJob?.cancel()
                superviseLoop(generation)
            }
        }
    }

    fun shutdownNow(stopGeneration: Long = Long.MAX_VALUE) {
        val jobToCancel: Job?
        val proc: Process?
        val stdin: OutputStream?
        val emitGeneration: Long
        synchronized(lock) {
            if (stopGeneration > stoppedThroughGeneration) {
                stoppedThroughGeneration = stopGeneration
            }
            val jobGen = supervisorJobGeneration
            if (jobGen <= stopGeneration) {
                jobToCancel = supervisorJob
                supervisorJob = null
                supervisorJobGeneration = 0L
            } else {
                jobToCancel = null
            }
            val procGen = currentProcessGeneration
            if (procGen <= stopGeneration) {
                proc = currentProcess
                stdin = currentStdin
                emitGeneration = procGen.takeIf { it > 0L }
                    ?: jobGen.takeIf { it > 0L && it <= stopGeneration }
                    ?: 0L
                currentProcess = null
                currentStdin = null
                currentProcessGeneration = 0L
            } else {
                proc = null
                stdin = null
                emitGeneration = jobGen.takeIf { it > 0L && it <= stopGeneration } ?: 0L
            }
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
        if (emitGeneration > 0L) {
            onStateChanged(emitGeneration, DaemonState.STOPPED)
        }
    }

    suspend fun stop(stopGeneration: Long) {
        val jobToJoin: Job?
        val proc: Process?
        val stdin: OutputStream?
        val stoppedGeneration: Long
        val shouldSignalSocket: Boolean
        synchronized(lock) {
            if (stopGeneration > stoppedThroughGeneration) {
                stoppedThroughGeneration = stopGeneration
            }
            val jobGen = supervisorJobGeneration
            jobToJoin = if (jobGen <= stopGeneration) supervisorJob else null
            val procGen = currentProcessGeneration
            if (procGen <= stopGeneration) {
                proc = currentProcess
                stdin = currentStdin
                stoppedGeneration = procGen.takeIf { it > 0L }
                    ?: jobGen.takeIf { it > 0L && it <= stopGeneration }
                    ?: 0L
            } else {
                proc = null
                stdin = null
                stoppedGeneration = jobGen.takeIf { it > 0L && it <= stopGeneration } ?: 0L
            }
            shouldSignalSocket = activeGeneration <= stopGeneration && (proc != null || stoppedGeneration > 0L)
        }

        if (proc != null || stdin != null || shouldSignalSocket) {
            withContext(Dispatchers.IO) {
                // 1. Ask supervisor to shut down sidecars cleanly over the Unix control socket.
                if (shouldSignalSocket && paths.socketFile.exists()) {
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
        }

        jobToJoin?.cancel()
        synchronized(lock) {
            if (proc != null && currentProcess === proc) {
                currentProcess = null
                currentStdin = null
                currentProcessGeneration = 0L
            }
            if (jobToJoin != null && supervisorJob === jobToJoin) {
                supervisorJob = null
                supervisorJobGeneration = 0L
            }
        }
        if (stoppedGeneration > 0L) {
            onStateChanged(stoppedGeneration, DaemonState.STOPPED)
        }
    }

    private fun isGenerationActive(launchGeneration: Long): Boolean = synchronized(lock) {
        activeGeneration == launchGeneration && stoppedThroughGeneration < launchGeneration
    }

    private suspend fun superviseLoop(launchGeneration: Long) {
        var backoffMs = initialBackoffMs
        while (scope.isActive && isGenerationActive(launchGeneration) && shouldKeepRunning(launchGeneration)) {
            onStateChanged(launchGeneration, DaemonState.STARTING)
            val launchedAt = System.currentTimeMillis()
            val process = try {
                processSpawner?.invoke() ?: spawnDaemon()
            } catch (e: Exception) {
                Log.e(TAG, "Failed to spawn pack-headless: ${e.javaClass.simpleName}")
                onStateChanged(launchGeneration, DaemonState.FAILED)
                if (!isGenerationActive(launchGeneration) || !shouldKeepRunning(launchGeneration)) break
                delay(backoffMs)
                backoffMs = (backoffMs * 2).coerceAtMost(MAX_BACKOFF_MS)
                continue
            }

            val abortedBeforeRun = synchronized(lock) {
                if (!isGenerationActive(launchGeneration) || !shouldKeepRunning(launchGeneration)) {
                    true
                } else {
                    currentProcess = process
                    currentStdin = process.outputStream
                    currentProcessGeneration = launchGeneration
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
            onStateChanged(launchGeneration, DaemonState.RUNNING)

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
                        currentProcessGeneration = 0L
                    }
                }
            }

            if (!isGenerationActive(launchGeneration) || !shouldKeepRunning(launchGeneration)) {
                break
            }

            val uptimeMs = System.currentTimeMillis() - launchedAt
            if (uptimeMs >= HEALTHY_UPTIME_RESET_MS) {
                backoffMs = initialBackoffMs
            }
            Log.w(TAG, "pack-headless exited unexpectedly (code=$exitCode, uptimeMs=$uptimeMs); restarting in ${backoffMs}ms")
            onStateChanged(launchGeneration, DaemonState.BACKOFF)
            delay(backoffMs)
            backoffMs = (backoffMs * 2).coerceAtMost(MAX_BACKOFF_MS)
        }
        onStateChanged(launchGeneration, DaemonState.STOPPED)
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
