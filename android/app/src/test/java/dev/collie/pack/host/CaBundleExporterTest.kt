package dev.collie.pack.host

import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Assert.fail
import org.junit.Rule
import org.junit.Test
import org.junit.rules.TemporaryFolder
import java.io.File
import java.io.IOException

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

    @Test
    fun teardownStoppedStateDoesNotOverwriteFailureNotification() {
        assertFalse(
            PackHostService.shouldApplyDaemonState(
                stopping = true,
                currentState = PackDaemonProcess.DaemonState.FAILED,
                nextState = PackDaemonProcess.DaemonState.STOPPED,
            ),
        )
        assertFalse(
            PackHostService.shouldApplyDaemonState(
                stopping = false,
                currentState = PackDaemonProcess.DaemonState.FAILED,
                nextState = PackDaemonProcess.DaemonState.STOPPED,
            ),
        )
        assertFalse(
            PackHostService.shouldApplyDaemonState(
                stopping = true,
                currentState = PackDaemonProcess.DaemonState.RUNNING,
                nextState = PackDaemonProcess.DaemonState.STOPPED,
            ),
        )
        assertFalse(
            PackHostService.shouldApplyDaemonState(
                stopping = false,
                currentState = PackDaemonProcess.DaemonState.FAILED,
                nextState = PackDaemonProcess.DaemonState.STARTING,
            ),
        )
        assertFalse(
            PackHostService.shouldApplyDaemonState(
                stopping = true,
                currentState = PackDaemonProcess.DaemonState.RUNNING,
                nextState = PackDaemonProcess.DaemonState.BACKOFF,
            ),
        )
        assertFalse(
            PackHostService.shouldApplyDaemonState(
                stopping = false,
                currentState = PackDaemonProcess.DaemonState.FAILED,
                nextState = PackDaemonProcess.DaemonState.RUNNING,
            ),
        )
        assertTrue(
            PackHostService.shouldApplyDaemonState(
                stopping = false,
                currentState = PackDaemonProcess.DaemonState.RUNNING,
                nextState = PackDaemonProcess.DaemonState.STOPPED,
            ),
        )
    }

    @Test
    fun writePemBundleFailsClosedAndCleansTempWhenRenameFails() {
        val runDir = tempFolder.newFolder("run-rename-fail")
        // A non-empty directory at targetFile causes File.renameTo to fail on POSIX/Windows.
        val target = File(runDir, "cacerts.pem").apply { mkdirs() }
        File(target, "blocker").writeText("keep")

        try {
            CaBundleExporter.writePemBundle(listOf(ByteArray(32) { 7 }), target)
            fail("Expected IOException when atomic rename fails")
        } catch (_: IOException) {
            // Expected fail-closed behavior.
        }

        val leftovers = runDir.listFiles { _, name -> name.endsWith(".tmp") } ?: emptyArray()
        assertTrue("Temporary CA bundle file was not cleaned up", leftovers.isEmpty())
    }

    @Test
    fun prepareCaBundleRejectsMissingOrEmptyBundleAndAcceptsValidBundle() {
        val base = tempFolder.newFolder("host-ca-check")
        val paths = HostPaths(
            dataDir = File(base, "pack"),
            runtimeDir = File(base, "run"),
            socketFile = File(base, "run/supervisor.sock"),
            caBundleFile = File(base, "run/cacerts.pem"),
            prefsFile = File(base, "host_prefs.json"),
        )

        val missingError = PackHostService.prepareCaBundle(paths, includeUserCAs = false) { _, _ -> 1 }
        assertNotNull(missingError)

        val emptyError = PackHostService.prepareCaBundle(paths, includeUserCAs = false) { file, _ ->
            file.writeText("")
            0
        }
        assertNotNull(emptyError)

        val zeroBytesError = PackHostService.prepareCaBundle(paths, includeUserCAs = false) { file, _ ->
            file.writeText("")
            1
        }
        assertNotNull(zeroBytesError)

        val okError = PackHostService.prepareCaBundle(paths, includeUserCAs = false) { file, _ ->
            CaBundleExporter.writePemBundle(listOf(ByteArray(32) { 3 }), file)
        }
        assertNull(okError)
    }
}
