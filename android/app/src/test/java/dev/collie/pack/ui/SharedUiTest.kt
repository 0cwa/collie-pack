package dev.collie.pack.ui

import dev.collie.pack.proto.SidecarStatus
import java.time.ZoneOffset
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test

class SharedUiTest {
    @Test
    fun desktopWordingNamesThePhone() {
        assertTrue(PackText.Pairing.trust.endsWith("trust the phone running Pack."))
        assertFalse(PackText.Pairing.trust.contains("{host}"))
    }

    @Test
    fun wordingIsFoundByTheCodePackSends() {
        assertEquals(PackText.DeviceState.revoked, PackText.DeviceState["revoked"])
        assertNull(PackText.DeviceState["not_a_state"])
    }

    @Test
    fun serviceStatesMatchTheDesktop() {
        fun state(state: String, lastExit: String? = null, responding: Boolean = false) =
            sidecarState(SidecarStatus(state, null, 0, lastExit, responding))
        assertEquals("Waiting for a paired device" to Health.WAITING, state("not-enrolled"))
        assertEquals("Running" to Health.GOOD, state("running", responding = true))
        assertEquals("Starting…" to Health.WAITING, state("running"))
        assertEquals("Restarting after an error" to Health.BAD, state("backoff", lastExit = "exit status: 1"))
        assertEquals("Stopped" to Health.OFF, state("stopped"))
    }

    @Test
    fun logTimesAreReadable() {
        assertEquals("22 Dec 06:18:35 supervisor started", readableLogLine("1797920315 supervisor started", ZoneOffset.UTC))
        assertEquals("ready 1797920315", readableLogLine("ready 1797920315", ZoneOffset.UTC))
    }
}
