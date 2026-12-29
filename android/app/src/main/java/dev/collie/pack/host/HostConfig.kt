package dev.collie.pack.host

import android.content.Context
import android.system.Os
import dev.collie.pack.BuildConfig
import org.json.JSONObject
import java.io.File
import java.nio.charset.StandardCharsets

data class HostPaths(
    val dataDir: File,
    val runtimeDir: File,
    val socketFile: File,
    val caBundleFile: File,
    val prefsFile: File,
) {
    fun ensurePrivateDirs() {
        ensurePrivateDir(dataDir)
        ensurePrivateDir(runtimeDir)
    }

    companion object {
        fun fromContext(context: Context): HostPaths {
            val base = context.noBackupFilesDir
            val dataDir = File(base, "pack")
            val runtimeDir = File(base, "run")
            return HostPaths(
                dataDir = dataDir,
                runtimeDir = runtimeDir,
                socketFile = File(runtimeDir, "supervisor.sock"),
                caBundleFile = File(runtimeDir, "cacerts.pem"),
                prefsFile = File(base, "host_prefs.json"),
            )
        }

        fun ensurePrivateDir(dir: File) {
            if (!dir.exists() && !dir.mkdirs() && !dir.isDirectory) {
                throw IllegalStateException("Cannot create private directory ${dir.absolutePath}")
            }
            chmodBestEffort(dir, 0b111_000_000) // 0700
        }

        fun chmodBestEffort(file: File, mode: Int) {
            try {
                Os.chmod(file.absolutePath, mode)
            } catch (_: Throwable) {
                // On JVM host unit tests Android Os.chmod is stubbed; fall back to java.io.File perms.
                file.setReadable(false, false)
                file.setWritable(false, false)
                file.setExecutable(false, false)
                file.setReadable((mode and 0b100_000_000) != 0, true)
                file.setWritable((mode and 0b010_000_000) != 0, true)
                file.setExecutable((mode and 0b001_000_000) != 0, true)
            }
        }
    }
}

data class HostPrefs(
    val hostingRequested: Boolean = false,
    val keepAwake: Boolean = true,
    val trustUserCAs: Boolean = BuildConfig.DEBUG,
    val startupError: String? = null,
)

/**
 * Multi-process safe preferences stored atomically as a `0600` JSON file under `noBackupFilesDir`,
 * shared cleanly between the default UI process and the `:host` service process.
 */
class HostPrefsStore(private val prefsFile: File) {

    fun load(): HostPrefs {
        if (!prefsFile.isFile) return HostPrefs()
        return try {
            val raw = prefsFile.readText(StandardCharsets.UTF_8)
            val obj = JSONObject(raw)
            val rawStartupError = obj.optString("startup_error", "")
            HostPrefs(
                hostingRequested = obj.optBoolean("hosting_requested", false),
                keepAwake = obj.optBoolean("keep_awake", true),
                trustUserCAs = obj.optBoolean("trust_user_cas", BuildConfig.DEBUG),
                startupError = rawStartupError.takeIf { it.isNotEmpty() },
            )
        } catch (_: Exception) {
            HostPrefs()
        }
    }

    @Synchronized
    fun update(transform: (HostPrefs) -> HostPrefs): HostPrefs {
        val updated = transform(load())
        save(updated)
        return updated
    }

    @Synchronized
    fun save(prefs: HostPrefs) {
        prefsFile.parentFile?.let { parent ->
            if (!parent.exists()) parent.mkdirs()
        }
        val payload = JSONObject()
            .put("hosting_requested", prefs.hostingRequested)
            .put("keep_awake", prefs.keepAwake)
            .put("trust_user_cas", prefs.trustUserCAs)
            .apply {
                if (prefs.startupError != null) {
                    put("startup_error", prefs.startupError)
                }
            }
            .toString()
        val tmp = File(prefsFile.parentFile, "${prefsFile.name}.tmp.${android.os.Process.myPid()}")
        tmp.writeText(payload, StandardCharsets.UTF_8)
        HostPaths.chmodBestEffort(tmp, 0b110_000_000) // 0600
        if (!tmp.renameTo(prefsFile)) {
            prefsFile.writeText(payload, StandardCharsets.UTF_8)
            tmp.delete()
        }
        HostPaths.chmodBestEffort(prefsFile, 0b110_000_000) // 0600
    }

    companion object {
        fun forContext(context: Context): HostPrefsStore =
            HostPrefsStore(HostPaths.fromContext(context).prefsFile)
    }
}
