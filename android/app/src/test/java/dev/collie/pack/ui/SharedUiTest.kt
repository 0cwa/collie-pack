package dev.collie.pack.ui

import dev.collie.pack.proto.SidecarStatus
import java.time.ZoneOffset
import java.util.Locale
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
    fun textIsTranslatedAndKeepsValues() {
        Translations.strings = mapOf("{label} copied" to "{label} kopiert", "Revoked" to "Widerrufen")
        try {
            assertEquals("{x} kopiert", tr("{label} copied", "label" to "{x}"))
            assertEquals("Widerrufen", PackText.DeviceState["revoked"])
            assertEquals("Not translated", tr("Not translated"))
        } finally {
            Translations.strings = emptyMap()
        }
    }

    @Test
    fun picksTheFirstLanguagePackHas() {
        val available = setOf("en", "de", "he", "pt", "pt-BR", "zh-Hans")
        fun pick(vararg tags: String) = Translations.pick(tags.map(Locale::forLanguageTag), available)
        assertEquals("de", pick("de-AT"))
        assertEquals("pt-BR", pick("pt-BR"))
        assertEquals("pt", pick("pt-PT"))
        assertEquals("he", pick("iw-IL"))
        assertEquals("zh-Hans", pick("zh-CN"))
        assertEquals("en", pick("zh-TW"))
        assertEquals("de", pick("sw-KE", "de-DE"))
        assertEquals("en", pick("en-GB", "de-DE"))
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
