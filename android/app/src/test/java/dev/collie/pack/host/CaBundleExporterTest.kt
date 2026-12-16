package dev.collie.pack.host

import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Rule
import org.junit.Test
import org.junit.rules.TemporaryFolder
import java.io.File

class CaBundleExporterTest {

    @get:Rule
    val tempFolder = TemporaryFolder()

    @Test
    fun aliasFilteringRespectsSystemAndUserFlag() {
        assertTrue(CaBundleExporter.shouldIncludeAlias("system:9a5ba575.0", includeUserCAs = false))
        assertFalse(CaBundleExporter.shouldIncludeAlias("user:deadbeef.0", includeUserCAs = false))
        assertTrue(CaBundleExporter.shouldIncludeAlias("user:deadbeef.0", includeUserCAs = true))
        assertFalse(CaBundleExporter.shouldIncludeAlias("other:1234", includeUserCAs = true))
    }

    @Test
    fun formatsPemWith64CharLinesAndMultipleCerts() {
        val der1 = ByteArray(100) { i -> (i and 0xFF).toByte() }
        val der2 = ByteArray(48) { i -> ((i * 7) and 0xFF).toByte() }
        val pem = CaBundleExporter.formatCertificatesToPem(listOf(der1, ByteArray(0), der2))

        val lines = pem.trimEnd('\n').split('\n')
        assertEquals("-----BEGIN CERTIFICATE-----", lines.first())
        assertEquals("-----END CERTIFICATE-----", lines.last())
        assertEquals(2, lines.count { it == "-----BEGIN CERTIFICATE-----" })
        assertEquals(2, lines.count { it == "-----END CERTIFICATE-----" })

        val b64Lines = lines.filter { !it.startsWith("-----") }
        assertTrue(b64Lines.all { it.length in 1..64 })
    }

    @Test
    fun writePemBundleCreatesFileAndCountsNonEmptyCerts() {
        val target = File(tempFolder.newFolder("run"), "cacerts.pem")
        val count = CaBundleExporter.writePemBundle(
            listOf(ByteArray(32) { 1 }, ByteArray(0), ByteArray(32) { 2 }),
            target,
        )
        assertEquals(2, count)
        assertTrue(target.isFile)
        val content = target.readText()
        assertEquals(2, content.split("-----BEGIN CERTIFICATE-----").size - 1)
    }

    @Test
    fun hostPrefsStorePersistsValues() {
        val prefsFile = File(tempFolder.root, "host_prefs.json")
        val store = HostPrefsStore(prefsFile)
        val initial = store.load()
        assertFalse(initial.hostingRequested)
        assertTrue(initial.keepAwake)

        store.save(HostPrefs(hostingRequested = true, keepAwake = false, trustUserCAs = true))
        val reloaded = store.load()
        assertTrue(reloaded.hostingRequested)
        assertFalse(reloaded.keepAwake)
        assertTrue(reloaded.trustUserCAs)
    }
}
