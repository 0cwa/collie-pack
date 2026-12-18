package dev.collie.pack.proto

import android.net.LocalSocket
import android.net.LocalSocketAddress
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.withContext
import java.io.ByteArrayOutputStream
import java.io.IOException
import java.nio.charset.StandardCharsets

interface PackSupervisorApi {
    suspend fun send(request: PackRequest, timeoutMs: Int = DEFAULT_TIMEOUT_MS): Result<PackReply>

    companion object {
        const val DEFAULT_TIMEOUT_MS = 5_000
        const val LONG_TIMEOUT_MS = 25_000
        /** Pairing create can wait 20 s for Signal, then create an offline offer and cancel. */
        const val PAIRING_CREATE_TIMEOUT_MS = 40_000
    }
}

/**
 * Direct Unix domain socket IPC client talking to `pack-headless` over
 * `<noBackupFilesDir>/run/supervisor.sock`. Uses zero HTTP and zero JNI.
 */
class LocalSocketSupervisorClient(
    private val socketPath: String,
) : PackSupervisorApi {

    override suspend fun send(request: PackRequest, timeoutMs: Int): Result<PackReply> =
        withContext(Dispatchers.IO) {
            sendBlocking(request, timeoutMs)
        }

    fun sendBlocking(request: PackRequest, timeoutMs: Int = PackSupervisorApi.DEFAULT_TIMEOUT_MS): Result<PackReply> {
        val payload = (request.toJsonLine() + "\n").toByteArray(StandardCharsets.UTF_8)
        return try {
            LocalSocket().use { socket ->
                val address = LocalSocketAddress(socketPath, LocalSocketAddress.Namespace.FILESYSTEM)
                socket.connect(address)
                socket.soTimeout = timeoutMs

                val out = socket.outputStream
                out.write(payload)
                out.flush()
                socket.shutdownOutput()

                val line = readBoundedLine(socket.inputStream, MAX_REPLY_BYTES)
                    ?: return Result.failure(IOException("Supervisor closed connection without replying"))
                Result.success(PackReply.fromJsonLine(line))
            }
        } catch (e: Exception) {
            Result.failure(e)
        }
    }

    companion object {
        private const val MAX_REPLY_BYTES = 512 * 1024

        internal fun readBoundedLine(input: java.io.InputStream, maxBytes: Int): String? {
            val buffer = ByteArrayOutputStream()
            while (true) {
                val b = input.read()
                if (b == -1) {
                    if (buffer.size() == 0) return null
                    break
                }
                if (b == '\n'.code) {
                    break
                }
                if (buffer.size() >= maxBytes) {
                    throw IOException("Supervisor reply exceeded $maxBytes bytes")
                }
                buffer.write(b)
            }
            return buffer.toString(StandardCharsets.UTF_8.name()).trimEnd('\r')
        }
    }
}
