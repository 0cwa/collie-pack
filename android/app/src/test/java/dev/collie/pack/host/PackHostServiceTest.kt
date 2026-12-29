package dev.collie.pack.host

import dev.collie.pack.proto.PackStatus
import dev.collie.pack.proto.PhoneProvider
import dev.collie.pack.proto.SidecarStatus
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test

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

    @Test
    fun s6_caFailureSurvivesConcurrentDaemonCallbacksAndStatusUpdates() {
        val state = HostLifecycleState()
        val start = state.beginStart()
        assertTrue(start.freshStart)
        assertTrue(state.applyDaemonState(PackDaemonProcess.DaemonState.RUNNING))

        val error = "Trusted CA bundle is missing or empty after export."
        val failure = state.beginFailStartup(error)
        assertEquals(PackDaemonProcess.DaemonState.FAILED, failure.daemonState)
        assertEquals(error, failure.startupError)
        assertFalse(state.shouldKeepRunning())

        // Every stale daemon callback after failStartup must be suppressed.
        for (stale in listOf(
            PackDaemonProcess.DaemonState.BACKOFF,
            PackDaemonProcess.DaemonState.RUNNING,
            PackDaemonProcess.DaemonState.STOPPED,
            PackDaemonProcess.DaemonState.STARTING,
        )) {
            assertFalse("Expected $stale to be suppressed after FAILED", state.applyDaemonState(stale))
        }

        // In-flight status polls from the prior generation must also be suppressed.
        assertFalse(state.applyStatus(start.generation, sampleStatus()))
        assertFalse(state.recordNotificationIfActive(failure.generation, "Pack is running" to "ok"))

        val after = state.snapshot()
        assertEquals(PackDaemonProcess.DaemonState.FAILED, after.daemonState)
        assertEquals(error, after.startupError)
        assertTrue(state.recordFailureNotification(failure.generation, "Pack could not start" to error))
    }

    @Test
    fun s11_stopCompletesTeardownWithoutCheckingPersistedPrefsAndOnlyNewerStartSupersedes() {
        val state = HostLifecycleState()
        state.beginStart()
        assertTrue(state.applyDaemonState(PackDaemonProcess.DaemonState.RUNNING))

        // Simulate Stop where persisting hostingRequested=false threw an exception:
        // in-memory stopRequested remains set, so completeStop must finish teardown.
        val stopGen = state.beginStop()
        assertNotNull(stopGen)
        assertFalse(state.shouldKeepRunning())
        assertEquals(
            HostLifecycleState.StopCompletion.FINISH_TEARDOWN,
            state.completeStop(stopGen!!),
        )

        // Duplicate Stop while already stopping returns null and does not bump generation.
        assertNull(state.beginStop())

        // A newer Start intent while stopping supersedes the pending Stop.
        val restart = state.beginStart()
        assertTrue(restart.freshStart)
        assertEquals(
            HostLifecycleState.StopCompletion.SUPERSEDED_BY_START,
            state.completeStop(stopGen),
        )

        // A Start followed by failure while an older Stop completes must NOT restart.
        val stopBeforeFail = state.beginStop()!!
        state.beginStart()
        state.beginFailStartup("CA export failed")
        assertEquals(
            HostLifecycleState.StopCompletion.ABORT_NO_RESTART,
            state.completeStop(stopBeforeFail),
        )
    }

    @Test
    fun s12_duplicateStartPreservesActiveStateAndNotification() {
        val state = HostLifecycleState()
        val first = state.beginStart()
        assertTrue(first.freshStart)
        assertTrue(state.applyDaemonState(PackDaemonProcess.DaemonState.RUNNING))
        val status = sampleStatus()
        assertTrue(state.applyStatus(first.generation, status))
        assertTrue(state.recordNotificationIfActive(first.generation, "Pack is running" to "CollieSocket: ready"))

        // Duplicate Start while RUNNING must preserve state, status, generation, and notification cache.
        val duplicate = state.beginStart()
        assertFalse(duplicate.freshStart)
        assertEquals(first.generation, duplicate.generation)

        val snap = state.snapshot()
        assertEquals(PackDaemonProcess.DaemonState.RUNNING, snap.daemonState)
        assertEquals(status, snap.lastStatus)
        assertFalse(state.recordNotificationIfActive(duplicate.generation, "Pack is running" to "CollieSocket: ready"))

        // Also preserved for STARTING and BACKOFF.
        assertTrue(state.applyDaemonState(PackDaemonProcess.DaemonState.BACKOFF))
        val dupBackoff = state.beginStart()
        assertFalse(dupBackoff.freshStart)
        assertEquals(PackDaemonProcess.DaemonState.BACKOFF, state.snapshot().daemonState)
    }
}
