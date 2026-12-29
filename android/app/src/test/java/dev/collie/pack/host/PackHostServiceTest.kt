package dev.collie.pack.host

import android.app.Service
import dev.collie.pack.proto.PackStatus
import dev.collie.pack.proto.PhoneProvider
import dev.collie.pack.proto.SidecarStatus
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.cancel
import kotlinx.coroutines.runBlocking
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test
import java.io.ByteArrayInputStream
import java.io.ByteArrayOutputStream
import java.io.File
import java.io.InputStream
import java.io.OutputStream
import java.nio.file.Files
import java.util.Collections
import java.util.concurrent.CountDownLatch
import java.util.concurrent.TimeUnit
import java.util.concurrent.atomic.AtomicBoolean
import java.util.concurrent.atomic.AtomicInteger

class PackHostServiceTest {

    private fun sampleStatus(): PackStatus = PackStatus(
        supervisorPid = 4242L,
        pairingHostLabel = "Phone",
        whistleUrl = "http://127.0.0.1:18080",
        whistle = SidecarStatus("running", 10L, 0, null, true),
        colliesocket = SidecarStatus("running", 11L, 0, null, true),
        enrolled = true,
        relayEnabled = true,
        localProviderEnabled = false,
        devices = emptyList(),
        devicesVerified = true,
        phoneProvider = PhoneProvider.THIS_COMPUTER,
        remote = null,
    )

    private class FakeProcess(
        private val immediateExitCode: Int? = null,
        private val exitOnStdinClose: Boolean = true,
        private val exitOnDestroy: Boolean = true,
    ) : Process() {
        private val exitLatch = CountDownLatch(if (immediateExitCode != null) 0 else 1)
        private val alive = AtomicBoolean(immediateExitCode == null)
        val stdinClosed = AtomicBoolean(false)
        val destroyCalled = AtomicBoolean(false)
        val destroyForciblyCalled = AtomicBoolean(false)
        @Volatile
        private var exitCode: Int = immediateExitCode ?: 0
        private val stdin = object : ByteArrayOutputStream() {
            override fun close() {
                super.close()
                stdinClosed.set(true)
                if (exitOnStdinClose) {
                    terminate(0)
                }
            }
        }

        fun terminate(code: Int = 0) {
            exitCode = code
            alive.set(false)
            exitLatch.countDown()
        }

        override fun getOutputStream(): OutputStream = stdin
        override fun getInputStream(): InputStream = ByteArrayInputStream(ByteArray(0))
        override fun getErrorStream(): InputStream = ByteArrayInputStream(ByteArray(0))
        override fun waitFor(): Int {
            exitLatch.await()
            return exitCode
        }
        override fun waitFor(timeout: Long, unit: TimeUnit): Boolean =
            exitLatch.await(timeout, unit)
        override fun exitValue(): Int {
            if (alive.get()) throw IllegalThreadStateException("still alive")
            return exitCode
        }
        override fun destroy() {
            destroyCalled.set(true)
            if (exitOnDestroy) {
                terminate(143)
            }
        }
        override fun destroyForcibly(): Process {
            destroyForciblyCalled.set(true)
            terminate(137)
            return this
        }
        override fun isAlive(): Boolean = alive.get()
    }

    @Test
    fun s13_retryableDaemonFailedBackoffRunningPublishesAndRecovers() {
        val state = HostLifecycleState()
        val start = state.beginStart()
        assertTrue(start.freshStart)

        val published = mutableListOf<Pair<HostLifecycleState.Snapshot, Pair<String, String>>>()
        val publish: (Long) -> Boolean = { gen ->
            state.publishActiveNotification(
                expectedGeneration = gen,
                render = PackHostService::notificationContent,
            ) { snap, content ->
                published.add(snap to content)
            }
        }

        // Initial STARTING foreground notification.
        assertTrue(
            state.promoteForeground(
                expectedGeneration = start.generation,
                render = PackHostService::notificationContent,
            ) { snap, content ->
                published.add(snap to content)
                true
            },
        )
        assertEquals("Pack is starting…", published.last().second.first)

        // Retryable daemon launch failure must NOT be treated as terminal startup failure.
        assertTrue(state.applyDaemonState(start.generation, PackDaemonProcess.DaemonState.FAILED))
        assertFalse(state.snapshot().startupFailed)
        assertTrue(state.shouldKeepRunning())
        assertTrue(state.shouldKeepRunning(start.generation))
        assertTrue(publish(start.generation))
        assertEquals("Pack could not start", published.last().second.first)
        assertEquals("Open Pack to see its logs.", published.last().second.second)
        assertFalse(published.last().first.startupFailed)

        // Backoff state must publish and keep running.
        assertTrue(state.applyDaemonState(start.generation, PackDaemonProcess.DaemonState.BACKOFF))
        assertTrue(state.shouldKeepRunning(start.generation))
        assertTrue(publish(start.generation))
        assertEquals("Pack is restarting…", published.last().second.first)

        // Recovery to RUNNING must publish and accept status updates.
        assertTrue(state.applyDaemonState(start.generation, PackDaemonProcess.DaemonState.RUNNING))
        assertTrue(state.applyStatus(start.generation, sampleStatus()))
        assertTrue(publish(start.generation))
        assertEquals("Pack is running", published.last().second.first)
        assertEquals(PackDaemonProcess.DaemonState.RUNNING, state.snapshot().daemonState)
        assertEquals(4, published.size)
    }

    @Test
    fun s13_daemonProcessRetriesAfterSpawnFailureAndRecovers(): Unit = runBlocking {
        val tempDir = Files.createTempDirectory("pack-daemon-s13").toFile()
        val scope = CoroutineScope(SupervisorJob() + Dispatchers.Default)
        try {
            val paths = HostPaths(
                dataDir = File(tempDir, "data"),
                runtimeDir = File(tempDir, "runtime"),
                socketFile = File(tempDir, "runtime/supervisor.sock"),
                caBundleFile = File(tempDir, "runtime/cacerts.pem"),
                prefsFile = File(tempDir, "host_prefs.json"),
            )
            val lifecycle = HostLifecycleState()
            val start = lifecycle.beginStart()
            val observedStates = Collections.synchronizedList(mutableListOf<Pair<Long, PackDaemonProcess.DaemonState>>())
            val publishedTitles = Collections.synchronizedList(mutableListOf<String>())
            val reachedRunningAfterBackoff = CountDownLatch(1)
            val sawBackoff = AtomicBoolean(false)
            val spawnAttempt = AtomicInteger(0)
            var healthyProcess: FakeProcess? = null

            val daemon = PackDaemonProcess(
                nativeLibraryDir = tempDir.absolutePath,
                paths = paths,
                scope = scope,
                shouldKeepRunning = { gen -> lifecycle.shouldKeepRunning(gen) },
                onStateChanged = { gen, daemonState ->
                    observedStates.add(gen to daemonState)
                    if (lifecycle.applyDaemonState(gen, daemonState)) {
                        lifecycle.publishActiveNotification(
                            expectedGeneration = gen,
                            render = PackHostService::notificationContent,
                        ) { _, content ->
                            publishedTitles.add(content.first)
                        }
                    }
                    if (daemonState == PackDaemonProcess.DaemonState.BACKOFF) {
                        sawBackoff.set(true)
                    } else if (daemonState == PackDaemonProcess.DaemonState.RUNNING && sawBackoff.get()) {
                        reachedRunningAfterBackoff.countDown()
                    }
                },
                initialBackoffMs = 5L,
                processSpawner = {
                    when (spawnAttempt.incrementAndGet()) {
                        1 -> throw IllegalStateException("transient spawn failure")
                        2 -> FakeProcess(immediateExitCode = 1)
                        else -> FakeProcess().also { healthyProcess = it }
                    }
                },
            )

            daemon.start(start.generation)
            assertTrue(
                "Daemon should recover through FAILED -> BACKOFF -> RUNNING",
                reachedRunningAfterBackoff.await(5, TimeUnit.SECONDS),
            )
            assertEquals(PackDaemonProcess.DaemonState.RUNNING, lifecycle.snapshot().daemonState)
            assertFalse(lifecycle.snapshot().startupFailed)
            assertTrue(observedStates.all { it.first == start.generation })
            val statesOnly = observedStates.map { it.second }
            val failedIdx = statesOnly.indexOf(PackDaemonProcess.DaemonState.FAILED)
            val backoffIdx = statesOnly.indexOf(PackDaemonProcess.DaemonState.BACKOFF)
            val recoveredRunningIdx = statesOnly.lastIndexOf(PackDaemonProcess.DaemonState.RUNNING)
            assertTrue("Expected FAILED before BACKOFF before RUNNING: $statesOnly", failedIdx >= 0 && backoffIdx > failedIdx && recoveredRunningIdx > backoffIdx)
            assertTrue("Expected retryable failure notification to publish: $publishedTitles", "Pack could not start" in publishedTitles)
            assertTrue("Expected backoff notification to publish: $publishedTitles", "Pack is restarting…" in publishedTitles)
            assertEquals("Pack is running", publishedTitles.last())

            val stopGen = lifecycle.beginStop(1)!!
            daemon.stop(stopGen)
            healthyProcess?.terminate(0)
        } finally {
            scope.cancel()
            tempDir.deleteRecursively()
        }
    }

    @Test
    fun s6_caFailureSurvivesConcurrentDaemonCallbacksAndStatusUpdates() {
        val state = HostLifecycleState()
        val start = state.beginStart()
        assertTrue(start.freshStart)
        assertTrue(state.applyDaemonState(start.generation, PackDaemonProcess.DaemonState.RUNNING))

        val error = "Trusted CA bundle is missing or empty after export."
        val failure = state.beginFailStartup(error)
        assertEquals(PackDaemonProcess.DaemonState.FAILED, failure.daemonState)
        assertTrue(failure.startupFailed)
        assertEquals(error, failure.startupError)
        assertFalse(state.shouldKeepRunning())
        assertFalse(state.shouldKeepRunning(start.generation))
        assertFalse(state.shouldKeepRunning(failure.generation))

        // Every stale daemon callback after failStartup must be suppressed (both old and new generation).
        for (gen in listOf(start.generation, failure.generation)) {
            for (stale in listOf(
                PackDaemonProcess.DaemonState.BACKOFF,
                PackDaemonProcess.DaemonState.RUNNING,
                PackDaemonProcess.DaemonState.STOPPED,
                PackDaemonProcess.DaemonState.STARTING,
                PackDaemonProcess.DaemonState.FAILED,
            )) {
                assertFalse("Expected ($gen, $stale) to be suppressed after failStartup", state.applyDaemonState(gen, stale))
            }
        }

        // In-flight status polls from the prior generation must also be suppressed.
        assertFalse(state.applyStatus(start.generation, sampleStatus()))
        assertFalse(
            state.publishActiveNotification(
                expectedGeneration = start.generation,
                render = PackHostService::notificationContent,
            ) { _, _ -> throw AssertionError("Active notification must not post after failStartup") },
        )

        val posted = mutableListOf<Pair<String, String>>()
        assertTrue(
            state.publishFailureNotification(
                expectedGeneration = failure.generation,
                render = PackHostService::notificationContent,
            ) { snap, content ->
                assertTrue(snap.startupFailed)
                posted.add(content)
            },
        )
        assertEquals(listOf("Pack could not start" to error), posted)
    }

    @Test
    fun s6_oldGenerationStoppedCallbackCannotMutateNewerStart(): Unit = runBlocking {
        val state = HostLifecycleState()
        val gen1 = state.beginStart()
        assertTrue(state.applyDaemonState(gen1.generation, PackDaemonProcess.DaemonState.RUNNING))

        val stopGen = state.beginStop(10)!!
        val gen2 = state.beginStart()
        assertTrue(gen2.freshStart)
        assertTrue(gen2.generation > stopGen)
        assertTrue(state.applyDaemonState(gen2.generation, PackDaemonProcess.DaemonState.RUNNING))

        // Late STOPPED callbacks from gen1 or stopGen must NOT mutate gen2.
        assertFalse(state.applyDaemonState(gen1.generation, PackDaemonProcess.DaemonState.STOPPED))
        assertFalse(state.applyDaemonState(stopGen, PackDaemonProcess.DaemonState.STOPPED))
        assertEquals(PackDaemonProcess.DaemonState.RUNNING, state.snapshot().daemonState)
        assertEquals(gen2.generation, state.currentGeneration())

        // Also verify with a real PackDaemonProcess that stopping gen1 carries gen1's tag and cannot mutate gen2.
        val tempDir = Files.createTempDirectory("pack-daemon-s6").toFile()
        val scope = CoroutineScope(SupervisorJob() + Dispatchers.Default)
        try {
            val paths = HostPaths(
                dataDir = File(tempDir, "data"),
                runtimeDir = File(tempDir, "runtime"),
                socketFile = File(tempDir, "runtime/supervisor.sock"),
                caBundleFile = File(tempDir, "runtime/cacerts.pem"),
                prefsFile = File(tempDir, "host_prefs.json"),
            )
            val lifecycle = HostLifecycleState()
            val firstStart = lifecycle.beginStart()
            val firstRunning = CountDownLatch(1)
            val secondRunning = CountDownLatch(1)
            val staleStoppedLatch = CountDownLatch(1)
            val spawnCount = AtomicInteger(0)

            val daemon = PackDaemonProcess(
                nativeLibraryDir = tempDir.absolutePath,
                paths = paths,
                scope = scope,
                shouldKeepRunning = { gen -> lifecycle.shouldKeepRunning(gen) },
                onStateChanged = { gen, daemonState ->
                    val applied = lifecycle.applyDaemonState(gen, daemonState)
                    if (gen == firstStart.generation && daemonState == PackDaemonProcess.DaemonState.STOPPED) {
                        assertFalse("Stale gen1 STOPPED must be rejected", applied)
                        staleStoppedLatch.countDown()
                    }
                    if (gen == firstStart.generation && daemonState == PackDaemonProcess.DaemonState.RUNNING) {
                        firstRunning.countDown()
                    } else if (gen > firstStart.generation && daemonState == PackDaemonProcess.DaemonState.RUNNING) {
                        secondRunning.countDown()
                    }
                },
                initialBackoffMs = 5L,
                processSpawner = {
                    spawnCount.incrementAndGet()
                    FakeProcess()
                },
            )

            daemon.start(firstStart.generation)
            assertTrue(firstRunning.await(5, TimeUnit.SECONDS))

            val stopGeneration = lifecycle.beginStop(20)!!
            val nextStart = lifecycle.beginStart()
            daemon.start(nextStart.generation)
            assertTrue(secondRunning.await(5, TimeUnit.SECONDS))
            daemon.stop(stopGeneration)

            assertTrue(
                "Expected gen1 STOPPED callback to fire and be rejected",
                staleStoppedLatch.await(5, TimeUnit.SECONDS),
            )
            assertEquals(nextStart.generation, lifecycle.currentGeneration())
            assertEquals(PackDaemonProcess.DaemonState.RUNNING, lifecycle.snapshot().daemonState)

            val finalStop = lifecycle.beginStop(21)!!
            daemon.stop(finalStop)
        } finally {
            scope.cancel()
            tempDir.deleteRecursively()
        }
    }

    @Test
    fun s6_failStartupCannotBeOverwrittenByRacingStatusUpdate() {
        val state = HostLifecycleState()
        val start = state.beginStart()
        assertTrue(state.applyDaemonState(start.generation, PackDaemonProcess.DaemonState.RUNNING))
        assertTrue(state.applyStatus(start.generation, sampleStatus()))

        // Case 1: Active notification starts posting while failStartup races on another thread.
        // Because generation check + post are serialized under the lifecycle lock, failStartup's
        // detached notification is strictly ordered AFTER the in-flight active post.
        val postedNotifications = Collections.synchronizedList(mutableListOf<Pair<String, String>>())
        val activeEnteredPost = CountDownLatch(1)
        val allowActivePostToFinish = CountDownLatch(1)
        val error = "Failed to export trusted CA certificates (IOException)."

        val activeThread = Thread {
            state.publishActiveNotification(
                expectedGeneration = start.generation,
                render = PackHostService::notificationContent,
            ) { _, content ->
                activeEnteredPost.countDown()
                assertTrue(allowActivePostToFinish.await(5, TimeUnit.SECONDS))
                postedNotifications.add(content)
            }
        }
        activeThread.start()
        assertTrue(activeEnteredPost.await(5, TimeUnit.SECONDS))

        val failDone = CountDownLatch(1)
        val failThread = Thread {
            val failure = state.beginFailStartup(error)
            state.publishFailureNotification(
                expectedGeneration = failure.generation,
                render = PackHostService::notificationContent,
            ) { _, content ->
                postedNotifications.add(content)
            }
            failDone.countDown()
        }
        failThread.start()

        // While activeThread holds the lock inside notify(), failThread cannot complete early.
        assertFalse(failDone.await(50, TimeUnit.MILLISECONDS))
        allowActivePostToFinish.countDown()
        activeThread.join(5_000)
        failThread.join(5_000)
        assertTrue(failDone.await(5, TimeUnit.SECONDS))

        // Failure notification must be the final notification posted.
        assertEquals(2, postedNotifications.size)
        assertEquals("Pack is running", postedNotifications[0].first)
        assertEquals("Pack could not start" to error, postedNotifications[1])

        // Case 2: A racing status update that already passed applyStatus before failStartup
        // attempts to post after failStartup — must be rejected cleanly.
        assertFalse(
            state.publishActiveNotification(
                expectedGeneration = start.generation,
                render = PackHostService::notificationContent,
            ) { _, content ->
                postedNotifications.add(content)
            },
        )
        assertEquals(2, postedNotifications.size)
        assertEquals("Pack could not start" to error, postedNotifications.last())
    }

    @Test
    fun s11_stopCompletesTeardownWithoutCheckingPersistedPrefsAndOnlyNewerStartSupersedes() {
        val state = HostLifecycleState()
        val first = state.beginStart()
        assertTrue(state.applyDaemonState(first.generation, PackDaemonProcess.DaemonState.RUNNING))

        // Simulate Stop where persisting hostingRequested=false threw an exception:
        // in-memory stopRequested remains set, so completeStop must finish teardown.
        val stopGen = state.beginStop(stopStartId = 10)
        assertNotNull(stopGen)
        assertFalse(state.shouldKeepRunning())
        assertEquals(
            HostLifecycleState.StopCompletion.FinishTeardown,
            state.completeStop(stopGen!!),
        )

        // Duplicate Stop while already stopping returns null and does not bump generation.
        assertNull(state.beginStop(stopStartId = 11))
        assertEquals(stopGen, state.currentGeneration())

        // A newer Start intent while stopping supersedes the pending Stop.
        val restart = state.beginStart()
        assertTrue(restart.freshStart)
        assertEquals(
            HostLifecycleState.StopCompletion.SupersededByStart(restart.generation),
            state.completeStop(stopGen),
        )

        // A Start followed by failure while an older Stop completes must NOT restart.
        val stopBeforeFail = state.beginStop(stopStartId = 12)!!
        state.beginStart()
        state.beginFailStartup("CA export failed")
        assertEquals(
            HostLifecycleState.StopCompletion.AbortNoRestart,
            state.completeStop(stopBeforeFail),
        )
    }

    @Test
    fun s11_duplicateStopUpdatesPendingStopStartId() {
        val state = HostLifecycleState()
        val start = state.beginStart()
        assertTrue(state.applyDaemonState(start.generation, PackDaemonProcess.DaemonState.RUNNING))

        val stopGen = state.beginStop(stopStartId = 10)
        assertNotNull(stopGen)
        // Second Stop arrives while daemon.stop() is running.
        assertNull(state.beginStop(stopStartId = 11))
        assertEquals(HostLifecycleState.StopCompletion.FinishTeardown, state.completeStop(stopGen!!))
        // Third Stop arrives even after worker queued main-thread teardown, before main-thread runs.
        assertNull(state.beginStop(stopStartId = 12))

        val stoppedWithIds = mutableListOf<Int>()
        assertTrue(state.executeStopTeardown(stopGen) { latestId -> stoppedWithIds.add(latestId) })
        assertEquals(listOf(12), stoppedWithIds)
        // Teardown executes at most once.
        assertFalse(state.executeStopTeardown(stopGen) { latestId -> stoppedWithIds.add(latestId) })
    }

    @Test
    fun s11_newStartBeforeMainThreadTeardownCancelsTeardown() {
        val state = HostLifecycleState()
        val start1 = state.beginStart()
        assertTrue(state.applyDaemonState(start1.generation, PackDaemonProcess.DaemonState.RUNNING))

        val stopGen = state.beginStop(stopStartId = 20)!!
        // Worker finishes daemon.stop() and approves teardown, posting to main thread.
        assertEquals(HostLifecycleState.StopCompletion.FinishTeardown, state.completeStop(stopGen))

        // Before the queued main-thread teardown runs, a new Start intent arrives on the main thread.
        val start2 = state.beginStart()
        assertTrue(start2.freshStart)
        assertTrue(state.shouldKeepRunning(start2.generation))

        // Queued main-thread teardown now runs — must see generation mismatch / stopRequested=false
        // and abort without releasing wake lock, removing foreground, or calling stopSelfResult.
        var teardownExecuted = false
        assertFalse(state.executeStopTeardown(stopGen) { teardownExecuted = true })
        assertFalse(teardownExecuted)
        assertTrue(state.shouldKeepRunning(start2.generation))
        assertEquals(start2.generation, state.currentGeneration())
    }

    @Test
    fun s12_duplicateStartPreservesActiveStateAndSkipsCaExport() {
        val state = HostLifecycleState()
        val prefs = HostPrefs(hostingRequested = true, keepAwake = true, trustUserCAs = false)

        val caExportCalls = AtomicInteger(0)
        val failStartupCalls = AtomicInteger(0)
        val daemonStarts = mutableListOf<Long>()
        val stopSelfCalls = mutableListOf<Int>()

        // Fresh Start runs CA export and launches daemon at generation 1.
        val firstResult = PackHostService.executeStart(
            lifecycle = state,
            startId = 1,
            prefs = prefs,
            promoteForeground = { gen ->
                state.promoteForeground(gen, PackHostService::notificationContent) { _, _ -> true }
            },
            syncWakeLock = {},
            exportCaBundle = {
                caExportCalls.incrementAndGet()
                null
            },
            failStartup = { _, _ -> failStartupCalls.incrementAndGet() },
            registerNetworkCallback = {},
            startDaemon = { gen -> daemonStarts.add(gen) },
            startStatusPolling = {},
            stopSelfForId = { id -> stopSelfCalls.add(id) },
        )
        assertEquals(Service.START_STICKY, firstResult)
        assertEquals(1, caExportCalls.get())
        assertEquals(listOf(1L), daemonStarts)

        // Transition to RUNNING with status and active notification.
        assertTrue(state.applyDaemonState(1L, PackDaemonProcess.DaemonState.RUNNING))
        val status = sampleStatus()
        assertTrue(state.applyStatus(1L, status))
        assertTrue(
            state.publishActiveNotification(1L, PackHostService::notificationContent) { _, _ -> },
        )

        // Duplicate Start while RUNNING must NOT call CA export (even if export would fail)
        // and must NOT tear down the running daemon.
        val dupResult = PackHostService.executeStart(
            lifecycle = state,
            startId = 2,
            prefs = prefs,
            promoteForeground = { gen ->
                state.promoteForeground(gen, PackHostService::notificationContent) { _, _ -> true }
            },
            syncWakeLock = {},
            exportCaBundle = {
                caExportCalls.incrementAndGet()
                "Simulated CA export failure"
            },
            failStartup = { _, _ -> failStartupCalls.incrementAndGet() },
            registerNetworkCallback = {},
            startDaemon = { gen -> daemonStarts.add(gen) },
            startStatusPolling = {},
            stopSelfForId = { id -> stopSelfCalls.add(id) },
        )
        assertEquals(Service.START_STICKY, dupResult)
        assertEquals("Duplicate Start must not re-export CA bundle", 1, caExportCalls.get())
        assertEquals("Duplicate Start must not trigger failStartup", 0, failStartupCalls.get())
        assertTrue("Duplicate Start must not stop service", stopSelfCalls.isEmpty())
        assertEquals(listOf(1L, 1L), daemonStarts)

        val snap = state.snapshot()
        assertEquals(1L, snap.generation)
        assertEquals(PackDaemonProcess.DaemonState.RUNNING, snap.daemonState)
        assertEquals(status, snap.lastStatus)
        assertFalse(
            state.publishActiveNotification(1L, PackHostService::notificationContent) { _, _ ->
                throw AssertionError("Notification content did not change")
            },
        )

        // Also skips CA export while BACKOFF and STARTING.
        assertTrue(state.applyDaemonState(1L, PackDaemonProcess.DaemonState.BACKOFF))
        val dupBackoff = PackHostService.executeStart(
            lifecycle = state,
            startId = 3,
            prefs = prefs,
            promoteForeground = { gen ->
                state.promoteForeground(gen, PackHostService::notificationContent) { _, _ -> true }
            },
            syncWakeLock = {},
            exportCaBundle = {
                caExportCalls.incrementAndGet()
                "Should not be called"
            },
            failStartup = { _, _ -> failStartupCalls.incrementAndGet() },
            registerNetworkCallback = {},
            startDaemon = { gen -> daemonStarts.add(gen) },
            startStatusPolling = {},
            stopSelfForId = { id -> stopSelfCalls.add(id) },
        )
        assertEquals(Service.START_STICKY, dupBackoff)
        assertEquals(1, caExportCalls.get())
        assertEquals(0, failStartupCalls.get())
        assertEquals(PackDaemonProcess.DaemonState.BACKOFF, state.snapshot().daemonState)
    }

    @Test
    fun s6_stopTargetsOnlyCapturedChildAndNeverSignalsSharedSocket(): Unit = runBlocking {
        val tempDir = Files.createTempDirectory("pack-daemon-s6-sock").toFile()
        val runtimeDir = File(tempDir, "runtime").apply { mkdirs() }
        val socketFile = File(runtimeDir, "supervisor.sock").apply { createNewFile() }
        val scope = CoroutineScope(SupervisorJob() + Dispatchers.Default)
        try {
            val paths = HostPaths(
                dataDir = File(tempDir, "data"),
                runtimeDir = runtimeDir,
                socketFile = socketFile,
                caBundleFile = File(runtimeDir, "cacerts.pem"),
                prefsFile = File(tempDir, "host_prefs.json"),
            )
            val lifecycle = HostLifecycleState()
            val spawned = Collections.synchronizedList(mutableListOf<FakeProcess>())
            val gen1Running = CountDownLatch(1)
            val gen2Running = CountDownLatch(1)
            var gen2Number = -1L

            val daemon = PackDaemonProcess(
                nativeLibraryDir = tempDir.absolutePath,
                paths = paths,
                scope = scope,
                shouldKeepRunning = { gen -> lifecycle.shouldKeepRunning(gen) },
                onStateChanged = { gen, daemonState ->
                    lifecycle.applyDaemonState(gen, daemonState)
                    if (daemonState == PackDaemonProcess.DaemonState.RUNNING) {
                        if (gen == 1L) gen1Running.countDown()
                        else if (gen == gen2Number) gen2Running.countDown()
                    }
                },
                initialBackoffMs = 5L,
                processSpawner = {
                    // Require SIGTERM (destroy) after stdin EOF so we verify both signals hit only the captured child.
                    FakeProcess(exitOnStdinClose = false, exitOnDestroy = true).also { spawned.add(it) }
                },
            )

            // Phase 1: Start gen 1 and stop gen 1 while the shared socket path exists.
            val start1 = lifecycle.beginStart()
            daemon.start(start1.generation)
            assertTrue(gen1Running.await(5, TimeUnit.SECONDS))
            val proc1 = spawned[0]
            assertTrue(proc1.isAlive)
            assertTrue(socketFile.exists())

            val stop1 = lifecycle.beginStop(1)!!
            daemon.stop(stop1)
            assertTrue("Captured gen 1 stdin must be closed", proc1.stdinClosed.get())
            assertTrue("Captured gen 1 must receive SIGTERM (destroy)", proc1.destroyCalled.get())
            assertFalse("Gen 1 exited cleanly on SIGTERM; must not escalate", proc1.destroyForciblyCalled.get())
            assertFalse(proc1.isAlive)

            // Phase 2: Start gen 2, then send stale stop/shutdownNow for gen 1; gen 2 must stay untouched.
            val start2 = lifecycle.beginStart()
            gen2Number = start2.generation
            daemon.start(start2.generation)
            assertTrue(gen2Running.await(5, TimeUnit.SECONDS))
            val proc2 = spawned[1]
            assertTrue(proc2.isAlive)

            daemon.stop(start1.generation)
            daemon.shutdownNow(start1.generation)
            assertTrue("Stale gen 1 stop must leave gen 2 alive", proc2.isAlive)
            assertFalse("Stale gen 1 stop must not close gen 2 stdin", proc2.stdinClosed.get())
            assertFalse("Stale gen 1 stop must not destroy gen 2", proc2.destroyCalled.get())
            assertFalse("Stale gen 1 stop must not forcibly destroy gen 2", proc2.destroyForciblyCalled.get())

            // Phase 3: Stopping gen 2 targets only gen 2's captured child.
            val stop2 = lifecycle.beginStop(2)!!
            daemon.stop(stop2)
            assertTrue(proc2.stdinClosed.get())
            assertTrue(proc2.destroyCalled.get())
            assertFalse(proc2.destroyForciblyCalled.get())
            assertFalse(proc2.isAlive)
        } finally {
            scope.cancel()
            tempDir.deleteRecursively()
        }
    }

    @Test
    fun s15_duplicateStartDuringRetryableFailedPreservesRetryLoopAndSkipsCaExport() {
        val state = HostLifecycleState()
        val prefs = HostPrefs(hostingRequested = true, keepAwake = true, trustUserCAs = false)
        val caExportCalls = AtomicInteger(0)
        val failStartupCalls = AtomicInteger(0)
        val daemonStarts = mutableListOf<Long>()
        val stopSelfCalls = mutableListOf<Int>()

        assertTrue(PackHostService.isActiveDaemonState(PackDaemonProcess.DaemonState.FAILED, startupFailed = false))
        assertFalse(PackHostService.isActiveDaemonState(PackDaemonProcess.DaemonState.FAILED, startupFailed = true))

        // Fresh Start runs CA export and starts generation 1.
        val firstResult = PackHostService.executeStart(
            lifecycle = state,
            startId = 1,
            prefs = prefs,
            promoteForeground = { gen ->
                state.promoteForeground(gen, PackHostService::notificationContent) { _, _ -> true }
            },
            syncWakeLock = {},
            exportCaBundle = {
                caExportCalls.incrementAndGet()
                null
            },
            failStartup = { _, _ -> failStartupCalls.incrementAndGet() },
            registerNetworkCallback = {},
            startDaemon = { gen -> daemonStarts.add(gen) },
            startStatusPolling = {},
            stopSelfForId = { id -> stopSelfCalls.add(id) },
        )
        assertEquals(Service.START_STICKY, firstResult)
        assertEquals(1, caExportCalls.get())
        assertEquals(listOf(1L), daemonStarts)

        // Simulate transient native spawn failure: daemonState=FAILED with startupFailed=false.
        assertTrue(state.applyDaemonState(1L, PackDaemonProcess.DaemonState.FAILED))
        assertFalse(state.snapshot().startupFailed)
        assertTrue(state.shouldKeepRunning(1L))

        // Duplicate Start during retry delay must preserve the active retry loop and skip CA export.
        val dupResult = PackHostService.executeStart(
            lifecycle = state,
            startId = 2,
            prefs = prefs,
            promoteForeground = { gen ->
                state.promoteForeground(gen, PackHostService::notificationContent) { _, _ -> true }
            },
            syncWakeLock = {},
            exportCaBundle = {
                caExportCalls.incrementAndGet()
                "Simulated CA export failure"
            },
            failStartup = { _, _ -> failStartupCalls.incrementAndGet() },
            registerNetworkCallback = {},
            startDaemon = { gen -> daemonStarts.add(gen) },
            startStatusPolling = {},
            stopSelfForId = { id -> stopSelfCalls.add(id) },
        )
        assertEquals(Service.START_STICKY, dupResult)
        assertEquals("Duplicate Start during retryable FAILED must not re-export CA bundle", 1, caExportCalls.get())
        assertEquals(0, failStartupCalls.get())
        assertTrue(stopSelfCalls.isEmpty())
        assertEquals(listOf(1L, 1L), daemonStarts)
        assertEquals(1L, state.currentGeneration())
        assertEquals(PackDaemonProcess.DaemonState.FAILED, state.snapshot().daemonState)
        assertFalse(state.snapshot().startupFailed)

        // Terminal startup failure (startupFailed=true) MUST still allow a fresh Start and CA export.
        val failure = state.beginFailStartup("CA bundle missing")
        assertTrue(state.snapshot().startupFailed)
        val recoveryResult = PackHostService.executeStart(
            lifecycle = state,
            startId = 3,
            prefs = prefs,
            promoteForeground = { gen ->
                state.promoteForeground(gen, PackHostService::notificationContent) { _, _ -> true }
            },
            syncWakeLock = {},
            exportCaBundle = {
                caExportCalls.incrementAndGet()
                null
            },
            failStartup = { _, _ -> failStartupCalls.incrementAndGet() },
            registerNetworkCallback = {},
            startDaemon = { gen -> daemonStarts.add(gen) },
            startStatusPolling = {},
            stopSelfForId = { id -> stopSelfCalls.add(id) },
        )
        assertEquals(Service.START_STICKY, recoveryResult)
        assertEquals("Fresh Start after terminal startupFailed must re-export CA bundle", 2, caExportCalls.get())
        assertEquals(failure.generation + 1L, state.currentGeneration())
        assertEquals(PackDaemonProcess.DaemonState.STARTING, state.snapshot().daemonState)
        assertFalse(state.snapshot().startupFailed)
    }
}
