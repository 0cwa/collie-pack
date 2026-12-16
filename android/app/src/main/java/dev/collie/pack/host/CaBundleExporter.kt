package dev.collie.pack.host

import java.io.File
import java.nio.charset.StandardCharsets
import java.security.KeyStore
import java.security.cert.X509Certificate
import java.util.Base64

/**
 * Exports trusted CA certificates from Android's `AndroidCAStore` into a `0600` PEM bundle
 * passed to `pack-headless` and sidecars via `SSL_CERT_FILE`.
 */
object CaBundleExporter {
    private const val PEM_BEGIN = "-----BEGIN CERTIFICATE-----"
    private const val PEM_END = "-----END CERTIFICATE-----"
    private const val LINE_WIDTH = 64

    fun exportAndroidCaBundle(
        targetFile: File,
        includeUserCAs: Boolean,
    ): Int {
        val keyStore = KeyStore.getInstance("AndroidCAStore")
        keyStore.load(null)
        val encodedCerts = mutableListOf<ByteArray>()
        val aliases = keyStore.aliases()
        while (aliases.hasMoreElements()) {
            val alias = aliases.nextElement()
            if (!shouldIncludeAlias(alias, includeUserCAs)) continue
            val cert = keyStore.getCertificate(alias) as? X509Certificate ?: continue
            encodedCerts.add(cert.encoded)
        }
        return writePemBundle(encodedCerts, targetFile)
    }

    internal fun shouldIncludeAlias(alias: String, includeUserCAs: Boolean): Boolean {
        if (alias.startsWith("system:")) return true
        if (includeUserCAs && alias.startsWith("user:")) return true
        return false
    }

    fun formatCertificatesToPem(encodedCertificates: Iterable<ByteArray>): String {
        val encoder = Base64.getEncoder()
        val sb = StringBuilder()
        for (der in encodedCertificates) {
            if (der.isEmpty()) continue
            val b64 = encoder.encodeToString(der)
            sb.append(PEM_BEGIN).append('\n')
            var offset = 0
            while (offset < b64.length) {
                val end = minOf(offset + LINE_WIDTH, b64.length)
                sb.append(b64, offset, end).append('\n')
                offset = end
            }
            sb.append(PEM_END).append('\n')
        }
        return sb.toString()
    }

    fun writePemBundle(encodedCertificates: List<ByteArray>, targetFile: File): Int {
        val nonEmpty = encodedCertificates.filter { it.isNotEmpty() }
        val pem = formatCertificatesToPem(nonEmpty)
        targetFile.parentFile?.let { HostPaths.ensurePrivateDir(it) }
        val tmp = File(targetFile.parentFile, "${targetFile.name}.tmp")
        tmp.writeText(pem, StandardCharsets.UTF_8)
        HostPaths.chmodBestEffort(tmp, 0b110_000_000) // 0600
        if (!tmp.renameTo(targetFile)) {
            targetFile.writeText(pem, StandardCharsets.UTF_8)
            tmp.delete()
        }
        HostPaths.chmodBestEffort(targetFile, 0b110_000_000) // 0600
        return nonEmpty.size
    }
}
