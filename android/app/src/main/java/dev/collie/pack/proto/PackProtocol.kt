package dev.collie.pack.proto

import dev.collie.pack.ui.tr
import org.json.JSONArray
import org.json.JSONObject
import java.nio.charset.StandardCharsets
import java.util.Base64

enum class PairingIntent(val wire: String) {
    PAIR_BRIDGE("pair_bridge"),
    ADD_RECEIVER("add_receiver");

    companion object {
        fun fromWire(value: String?): PairingIntent =
            entries.firstOrNull { it.wire == value } ?: PAIR_BRIDGE
    }
}

enum class EndpointPolicy(val wire: String) {
    SELF_HOSTED_ONLY("self_hosted_only"),
    ALLOW_EXTERNAL("allow_external");

    companion object {
        fun fromWire(value: String?): EndpointPolicy =
            entries.firstOrNull { it.wire == value } ?: SELF_HOSTED_ONLY
    }
}

enum class PhoneProvider(val wire: String) {
    NO_ACTIVE_DEVICE("no_active_device"),
    UNVERIFIED("unverified"),
    EXTERNAL("external"),
    DIFFERENT_ORIGIN("different_origin"),
    PUBLIC_UNAVAILABLE("public_unavailable"),
    THIS_COMPUTER("this_computer");

    companion object {
        fun fromWire(value: String?): PhoneProvider =
            entries.firstOrNull { it.wire == value } ?: UNVERIFIED
    }
}

sealed class Route {
    data class Tuns(val user: String, val name: String) : Route()
    data class Sish(
        val relayHost: String,
        val relayPort: Int = 22,
        val user: String,
        val hostname: String,
        val hostKey: String,
    ) : Route()
    data class Cloudflare(val hostname: String) : Route()
    data class Funnel(val hostname: String) : Route()
    data class Url(val url: String) : Route()

    fun publicUrl(): String = when (this) {
        is Tuns -> "https://$user-$name.tuns.sh"
        is Sish -> "https://$hostname"
        is Cloudflare -> "https://$hostname"
        is Funnel -> "https://$hostname"
        is Url -> url
    }

    fun tlsEnds(): String = when (this) {
        is Tuns -> "tuns.sh"
        is Sish -> tr("Your SSH relay")
        is Cloudflare -> "Cloudflare"
        is Funnel -> tr("This device")
        is Url -> tr("Your proxy or relay")
    }

    fun usesSsh(): Boolean = this is Tuns || this is Sish

    fun toJson(): JSONObject = when (this) {
        is Tuns -> JSONObject()
            .put("kind", "tuns")
            .put("user", user)
            .put("name", name)
        is Sish -> JSONObject()
            .put("kind", "sish")
            .put("relay_host", relayHost)
            .put("relay_port", relayPort)
            .put("user", user)
            .put("hostname", hostname)
            .put("host_key", hostKey)
        is Cloudflare -> JSONObject()
            .put("kind", "cloudflare")
            .put("hostname", hostname)
        is Funnel -> JSONObject()
            .put("kind", "funnel")
            .put("hostname", hostname)
        is Url -> JSONObject()
            .put("kind", "url")
            .put("url", url)
    }

    companion object {
        fun fromJson(obj: JSONObject): Route {
            return when (val kind = obj.optString("kind")) {
                "tuns" -> Tuns(
                    user = obj.optString("user"),
                    name = obj.optString("name"),
                )
                "sish" -> Sish(
                    relayHost = obj.optString("relay_host"),
                    relayPort = obj.optInt("relay_port", 22),
                    user = obj.optString("user"),
                    hostname = obj.optString("hostname"),
                    hostKey = obj.optString("host_key"),
                )
                "cloudflare" -> Cloudflare(
                    hostname = obj.optString("hostname"),
                )
                "funnel" -> Funnel(
                    hostname = obj.optString("hostname"),
                )
                "url" -> Url(
                    url = obj.optString("url"),
                )
                else -> throw IllegalArgumentException("Unknown route kind: $kind")
            }
        }
    }
}

sealed class PackRequest {
    data object Status : PackRequest()
    data object Stop : PackRequest()
    data object SshPublicKey : PackRequest()
    data object ProviderCredentials : PackRequest()
    data object CheckRoute : PackRequest()
    data object ClearRoute : PackRequest()
    data class SetRoute(
        val route: Route,
        val cloudflareToken: String? = null,
        val endpointPolicy: EndpointPolicy = EndpointPolicy.SELF_HOSTED_ONLY,
    ) : PackRequest()
    data class SetEndpointPolicy(val endpointPolicy: EndpointPolicy) : PackRequest()
    data class SetRelay(val enabled: Boolean) : PackRequest()
    data class PairingCreate(
        val hostLabel: String,
        val ttlSeconds: Int = 300,
        val intent: PairingIntent = PairingIntent.PAIR_BRIDGE,
        val accountId: String? = null,
        val listen: String? = null,
        val submitUrl: String? = null,
        /** A random ID that lets the client cancel this create before it knows the session. */
        val requestId: String? = null,
    ) : PackRequest()
    data class PairingStatus(val sessionId: String) : PackRequest()
    data class PairingCancel(val sessionId: String) : PackRequest()
    /** Cancel whatever the create with this request ID started, even before its QR arrived. */
    data class PairingCancelCreate(val requestId: String) : PackRequest()
    data class PairingSubmit(val requestBase64: String) : PackRequest()
    data class EnrollmentRevoke(
        val accountId: String?,
        val receiverId: String,
    ) : PackRequest()
    data object LogsInfo : PackRequest()
    data class ReadLogs(
        val service: String,
        val maxLines: Int? = 200,
    ) : PackRequest()

    fun toJsonLine(): String {
        val obj = when (this) {
            Status -> JSONObject().put("cmd", "status")
            Stop -> JSONObject().put("cmd", "stop")
            SshPublicKey -> JSONObject().put("cmd", "ssh_public_key")
            ProviderCredentials -> JSONObject().put("cmd", "provider_credentials")
            CheckRoute -> JSONObject().put("cmd", "check_route")
            ClearRoute -> JSONObject().put("cmd", "clear_route")
            is SetRoute -> JSONObject()
                .put("cmd", "set_route")
                .put("route", route.toJson())
                .put("cloudflare_token", cloudflareToken ?: JSONObject.NULL)
                .put("endpoint_policy", endpointPolicy.wire)
            is SetEndpointPolicy -> JSONObject()
                .put("cmd", "set_endpoint_policy")
                .put("endpoint_policy", endpointPolicy.wire)
            is SetRelay -> JSONObject()
                .put("cmd", "set_relay")
                .put("enabled", enabled)
            is PairingCreate -> JSONObject()
                .put("cmd", "pairing_create")
                .put("host_label", hostLabel)
                .put("ttl_seconds", ttlSeconds)
                .put("intent", intent.wire)
                .put("account_id", accountId ?: JSONObject.NULL)
                .apply {
                    if (listen != null) put("listen", listen)
                    if (submitUrl != null) put("submit_url", submitUrl)
                    if (requestId != null) put("request_id", requestId)
                }
            is PairingStatus -> JSONObject()
                .put("cmd", "pairing_status")
                .put("session_id", sessionId)
            is PairingCancel -> JSONObject()
                .put("cmd", "pairing_cancel")
                .put("session_id", sessionId)
            is PairingCancelCreate -> JSONObject()
                .put("cmd", "pairing_cancel_create")
                .put("request_id", requestId)
            is PairingSubmit -> JSONObject()
                .put("cmd", "pairing_submit")
                .put("request_base64", requestBase64)
            is EnrollmentRevoke -> JSONObject()
                .put("cmd", "enrollment_revoke")
                .put("account_id", accountId ?: JSONObject.NULL)
                .put("receiver_id", receiverId)
            LogsInfo -> JSONObject().put("cmd", "logs_info")
            is ReadLogs -> JSONObject()
                .put("cmd", "read_logs")
                .put("service", service)
                .apply {
                    if (maxLines != null) put("max_lines", maxLines)
                }
        }
        return obj.toString()
    }
}

data class SidecarStatus(
    val state: String,
    val pid: Long?,
    val restarts: Int,
    val lastExit: String?,
    val responding: Boolean,
) {
    companion object {
        fun fromJson(obj: JSONObject): SidecarStatus = SidecarStatus(
            state = obj.optString("state", "stopped"),
            pid = if (obj.isNull("pid")) null else obj.optLong("pid"),
            restarts = obj.optInt("restarts", 0),
            lastExit = obj.optNullableString("last_exit"),
            responding = obj.optBoolean("responding", false),
        )
    }
}

data class EnrolledDevice(
    val accountId: String?,
    val deviceId: Int?,
    val receiverId: String?,
    val label: String?,
    val mode: String,
    val enrollmentVersion: Int?,
    val selectedEventVersion: Int?,
    val hasControlKey: Boolean?,
    val subscriptionEpoch: Long?,
    val instance: String?,
    val endpointOrigin: String?,
    val active: Boolean?,
    val state: String?,
    val isPrimary: Boolean?,
) {
    companion object {
        fun fromJson(obj: JSONObject): EnrolledDevice = EnrolledDevice(
            accountId = obj.optNullableString("account_id"),
            deviceId = obj.optNullableInt("device_id"),
            receiverId = obj.optNullableString("receiver_id"),
            label = obj.optNullableString("label"),
            mode = obj.optString("mode", "unverified"),
            enrollmentVersion = obj.optNullableInt("enrollment_version"),
            selectedEventVersion = obj.optNullableInt("selected_event_version"),
            hasControlKey = obj.optNullableBoolean("has_control_key"),
            subscriptionEpoch = obj.optNullableLong("subscription_epoch"),
            instance = obj.optNullableString("instance"),
            endpointOrigin = obj.optNullableString("endpoint_origin"),
            active = obj.optNullableBoolean("active"),
            state = obj.optNullableString("state"),
            isPrimary = obj.optNullableBoolean("is_primary"),
        )
    }
}

data class RemoteStatus(
    val route: Route,
    val endpointPolicy: EndpointPolicy,
    val publicUrl: String,
    val tlsEnds: String,
    val provider: SidecarStatus,
    val tunnel: SidecarStatus?,
    val routeRevision: Long,
    val supervisorInstance: String,
    val active: Boolean,
    val startError: String?,
) {
    companion object {
        fun fromJson(obj: JSONObject): RemoteStatus = RemoteStatus(
            route = Route.fromJson(obj.getJSONObject("route")),
            endpointPolicy = EndpointPolicy.fromWire(obj.optNullableString("endpoint_policy")),
            publicUrl = obj.optString("public_url"),
            tlsEnds = obj.optString("tls_ends"),
            provider = SidecarStatus.fromJson(obj.getJSONObject("provider")),
            tunnel = obj.optJSONObject("tunnel")?.let(SidecarStatus::fromJson),
            routeRevision = obj.optLong("route_revision", 0L),
            supervisorInstance = obj.optString("supervisor_instance", ""),
            active = obj.optBoolean("active", true),
            startError = obj.optNullableString("start_error"),
        )
    }
}

data class PackStatus(
    val supervisorPid: Long,
    val pairingHostLabel: String,
    val whistleUrl: String,
    val whistle: SidecarStatus,
    val colliesocket: SidecarStatus,
    val enrolled: Boolean,
    val relayEnabled: Boolean,
    val localProviderEnabled: Boolean,
    val devices: List<EnrolledDevice>,
    val devicesVerified: Boolean,
    val phoneProvider: PhoneProvider,
    val remote: RemoteStatus?,
) {
    companion object {
        fun fromJson(obj: JSONObject): PackStatus {
            val devicesJson = obj.optJSONArray("devices") ?: JSONArray()
            val devices = buildList {
                for (i in 0 until devicesJson.length()) {
                    devicesJson.optJSONObject(i)?.let { add(EnrolledDevice.fromJson(it)) }
                }
            }
            return PackStatus(
                supervisorPid = obj.optLong("supervisor_pid", 0L),
                pairingHostLabel = obj.optString("pairing_host_label", ""),
                whistleUrl = obj.optString("whistle_url", ""),
                whistle = SidecarStatus.fromJson(obj.getJSONObject("whistle")),
                colliesocket = SidecarStatus.fromJson(obj.getJSONObject("colliesocket")),
                enrolled = obj.optBoolean("enrolled", false),
                relayEnabled = obj.optBoolean("relay_enabled", false),
                localProviderEnabled = obj.optBoolean("local_provider_enabled", false),
                devices = devices,
                devicesVerified = obj.optBoolean("devices_verified", false),
                phoneProvider = PhoneProvider.fromWire(obj.optNullableString("phone_provider")),
                remote = obj.optJSONObject("remote")?.let(RemoteStatus::fromJson),
            )
        }
    }
}

data class ProviderCredentials(
    val publicUrl: String,
    val user: String,
    val password: String,
    val tlsEnds: String,
) {
    companion object {
        fun fromJson(obj: JSONObject): ProviderCredentials = ProviderCredentials(
            publicUrl = obj.optString("public_url"),
            user = obj.optString("user"),
            password = obj.optString("password"),
            tlsEnds = obj.optString("tls_ends"),
        )
    }
}

data class RouteCheckResult(
    val reachable: Boolean,
    val subscribersNeedToken: Boolean,
    val detail: String,
    val healthResult: String,
    val anonymousResult: String,
    val superseded: Boolean,
) {
    companion object {
        fun fromJson(obj: JSONObject): RouteCheckResult = RouteCheckResult(
            reachable = obj.optBoolean("reachable", false),
            subscribersNeedToken = obj.optBoolean("subscribers_need_token", false),
            detail = obj.optString("detail", ""),
            healthResult = obj.optString("health_result", ""),
            anonymousResult = obj.optString("anonymous_result", ""),
            superseded = obj.optBoolean("superseded", false),
        )
    }
}

/**
 * What the supervisor's Signal listener last reported for the shown QR. [payloadJson] is a
 * short-lived bearer credential: never log it.
 */
data class PairingSignal(
    val offerSeq: Long,
    val payloadJson: String?,
    val rejected: String?,
    val rejectedSeq: Long,
    val error: String?,
    val finished: Boolean,
) {
    companion object {
        fun fromJson(obj: JSONObject): PairingSignal = PairingSignal(
            offerSeq = obj.optLong("offer_seq", 0L),
            payloadJson = obj.optNullableString("payload_json"),
            rejected = obj.optNullableString("rejected"),
            rejectedSeq = obj.optLong("rejected_seq", 0L),
            error = obj.optNullableString("error"),
            finished = obj.optBoolean("finished", false),
        )
    }
}

data class PairingOfferSession(
    val sessionId: String,
    val expiresAtEpochSeconds: Long,
    val offerJson: String,
    val payloadJson: String,
    val bridgeDeviceId: Int?,
    val intent: PairingIntent,
    val transport: String? = null,
    /** Why Signal can't deliver the request, if it can't. */
    val signalError: String? = null,
    /** The newest Signal offer and rejection already shown. */
    val offerSeq: Long = 0,
    val rejectedSeq: Long = 0,
) {
    companion object {
        fun fromDetail(detail: JSONObject, intent: PairingIntent): PairingOfferSession {
            val offerObj = detail.optJSONObject("offer")
                ?: throw IllegalArgumentException("Missing pairing offer object")
            val sessionId = offerObj.optString("session_id").takeIf { it.isNotEmpty() }
                ?: throw IllegalArgumentException("Missing pairing session_id")
            val expiresAt = offerObj.optLong("expires_at", 0L)
            val offerJson = detail.optString("offer_json").ifEmpty { offerObj.toString() }
            val payloadJson = detail.optString("payload_json").ifEmpty { offerJson }
            val bridgeDeviceId = detail.optNullableInt("bridge_device_id")
            return PairingOfferSession(
                sessionId = sessionId,
                expiresAtEpochSeconds = expiresAt,
                offerJson = offerJson,
                payloadJson = payloadJson,
                bridgeDeviceId = bridgeDeviceId,
                intent = intent,
                transport = detail.optNullableString("transport"),
                signalError = detail.optNullableString("signal_error"),
                offerSeq = detail.optJSONObject("signal")?.optLong("offer_seq", 0L) ?: 0L,
                rejectedSeq = detail.optJSONObject("signal")?.optLong("rejected_seq", 0L) ?: 0L,
            )
        }
    }
}

data class PairingSessionStatus(
    val sessionId: String,
    val state: String,
    val consumed: Boolean,
    val expired: Boolean,
    val cancelled: Boolean,
    val enrollment: EnrolledDevice?,
    val signal: PairingSignal? = null,
) {
    companion object {
        fun fromDetail(sessionId: String, detail: JSONObject): PairingSessionStatus {
            val state = detail.optString("status", detail.optString("state", "pending"))
            val enrollment = detail.optJSONObject("enrollment")?.let(EnrolledDevice::fromJson)
            return PairingSessionStatus(
                sessionId = detail.optString("session_id", sessionId),
                state = state,
                consumed = state == "consumed" || state == "completed" || detail.optBoolean("consumed", false),
                expired = state == "expired" || detail.optBoolean("expired", false),
                cancelled = state == "cancelled" || state == "canceled" || detail.optBoolean("cancelled", false),
                enrollment = enrollment,
                signal = detail.optJSONObject("signal")?.let(PairingSignal::fromJson),
            )
        }
    }
}

data class LogTail(
    val service: String,
    val fileName: String,
    val lines: List<String>,
    val truncated: Boolean,
) {
    companion object {
        fun fromJson(obj: JSONObject): LogTail {
            val linesArr = obj.optJSONArray("lines") ?: JSONArray()
            val lines = buildList {
                for (i in 0 until linesArr.length()) {
                    add(linesArr.optString(i))
                }
            }
            return LogTail(
                service = obj.optString("service"),
                fileName = obj.optString("file_name"),
                lines = lines,
                truncated = obj.optBoolean("truncated", false),
            )
        }
    }
}

data class PackReply(
    val ok: Boolean,
    val error: String?,
    val status: PackStatus?,
    val detail: JSONObject?,
    val cleanupWarning: String?,
) {
    companion object {
        fun fromJsonLine(line: String): PackReply {
            val obj = JSONObject(line)
            return PackReply(
                ok = obj.optBoolean("ok", false),
                error = obj.optNullableString("error"),
                status = obj.optJSONObject("status")?.let(PackStatus::fromJson),
                detail = obj.optJSONObject("detail"),
                cleanupWarning = obj.optNullableString("cleanup_warning"),
            )
        }
    }
}

object RouteValidator {
    fun labelOk(s: String, max: Int): Boolean {
        if (s.isEmpty() || s.length > max) return false
        if (s.startsWith('-') || s.endsWith('-')) return false
        return s.all { c -> (c in 'a'..'z') || (c in '0'..'9') || c == '-' }
    }

    fun hostnameOk(h: String): Boolean {
        if (h.length > 253 || !h.contains('.')) return false
        return h.split('.').all { labelOk(it, 63) }
    }

    fun sshUserOk(s: String): Boolean {
        if (s.isEmpty() || s.length > 64 || s.startsWith('-')) return false
        return s.all { c ->
            c in 'a'..'z' || c in 'A'..'Z' || c in '0'..'9' || c == '-' || c == '_' || c == '.'
        }
    }

    fun normalizeHttpsOrigin(raw: String): Result<String> {
        val trimmed = raw.trim()
        if (!trimmed.startsWith("https://")) {
            return Result.failure(
                IllegalArgumentException(tr("Enter a URL starting with https://, such as https://push.example.org.")),
            )
        }
        val rest = trimmed.removePrefix("https://").removeSuffix("/")
        if (rest.contains('/') || rest.contains('?') || rest.contains('#') || rest.contains('@')) {
            return Result.failure(
                IllegalArgumentException(tr("Enter a lowercase HTTPS origin without credentials, path, or query.")),
            )
        }
        val colonIdx = rest.lastIndexOf(':')
        val name: String
        val port: Int?
        if (colonIdx >= 0) {
            name = rest.substring(0, colonIdx)
            val portStr = rest.substring(colonIdx + 1)
            val parsedPort = portStr.toIntOrNull()
            if (parsedPort == null || parsedPort !in 1..65535) {
                return Result.failure(IllegalArgumentException(tr("Enter a valid port number between 1 and 65535.")))
            }
            port = parsedPort.takeIf { it != 443 }
        } else {
            name = rest
            port = null
        }
        val lower = name.lowercase()
        if (!hostnameOk(lower) || name != lower) {
            return Result.failure(
                IllegalArgumentException(tr("Enter a lowercase HTTPS origin such as https://push.example.org.")),
            )
        }
        return Result.success(if (port != null) "https://$name:$port" else "https://$name")
    }

    fun composeSishHostname(subdomain: String, domain: String): String {
        val cleanSub = subdomain.trim().lowercase().trim('.')
        val cleanDomain = domain.trim().lowercase().trim('.')
        return when {
            cleanSub.isEmpty() -> cleanDomain
            cleanDomain.isEmpty() -> cleanSub
            cleanSub.endsWith(".$cleanDomain") -> cleanSub
            else -> "$cleanSub.$cleanDomain"
        }
    }

    fun validate(route: Route): Result<Route> {
        return when (route) {
            is Route.Tuns -> {
                val user = route.user.trim().lowercase()
                val name = route.name.trim().lowercase()
                if (!labelOk(user, 40)) {
                    return Result.failure(IllegalArgumentException(tr("Enter your pico.sh username using lowercase letters, numbers, and hyphens.")))
                }
                if (!labelOk(name, 40)) {
                    return Result.failure(IllegalArgumentException(tr("Tunnel names can use only lowercase letters, numbers, and hyphens.")))
                }
                if (user.length + 1 + name.length > 63) {
                    return Result.failure(IllegalArgumentException(tr("Username and tunnel name together exceed 63 characters.")))
                }
                Result.success(Route.Tuns(user = user, name = name))
            }
            is Route.Sish -> {
                val relayHost = route.relayHost.trim().lowercase()
                val user = route.user.trim()
                val hostname = route.hostname.trim().lowercase()
                val hostKey = route.hostKey.trim()
                if (!hostnameOk(relayHost)) {
                    return Result.failure(IllegalArgumentException(tr("Enter the SSH relay hostname, such as relay.example.org.")))
                }
                if (route.relayPort !in 1..65535) {
                    return Result.failure(IllegalArgumentException(tr("Enter a valid SSH port between 1 and 65535.")))
                }
                if (!sshUserOk(user)) {
                    return Result.failure(IllegalArgumentException(tr("Enter a valid SSH username.")))
                }
                if (!hostnameOk(hostname)) {
                    return Result.failure(IllegalArgumentException(tr("Enter a valid public HTTPS domain/subdomain, such as push.example.org.")))
                }
                val keyParts = hostKey.split(Regex("\\s+"))
                if (hostKey.contains('\n') || hostKey.contains('\r') || keyParts.size < 2 || !keyParts[0].startsWith("ssh-")) {
                    return Result.failure(IllegalArgumentException(tr("Enter the relay's pinned OpenSSH host public key (e.g., ssh-ed25519 AAAA...).")))
                }
                Result.success(
                    Route.Sish(
                        relayHost = relayHost,
                        relayPort = route.relayPort,
                        user = user,
                        hostname = hostname,
                        hostKey = hostKey,
                    ),
                )
            }
            is Route.Cloudflare -> {
                val hostname = route.hostname.trim().lowercase()
                if (!hostnameOk(hostname) || hostname == "trycloudflare.com" || hostname.endsWith(".trycloudflare.com")) {
                    return Result.failure(IllegalArgumentException(tr("Enter the stable public hostname for your Cloudflare tunnel (quick trycloudflare.com URLs are not supported).")))
                }
                Result.success(Route.Cloudflare(hostname = hostname))
            }
            is Route.Funnel -> {
                val hostname = route.hostname.trim().lowercase()
                if (!hostnameOk(hostname) || !hostname.endsWith(".ts.net")) {
                    return Result.failure(IllegalArgumentException(tr("Enter a Tailscale hostname ending in .ts.net.")))
                }
                Result.success(Route.Funnel(hostname = hostname))
            }
            is Route.Url -> {
                normalizeHttpsOrigin(route.url).map { Route.Url(it) }
            }
        }
    }
}

object PairingPayloadHelper {
    private const val MAX_REQUEST_BYTES = 11_264

    /**
     * Accepts either a raw sealed JSON pairing request (`{...}`) or a standard Base64-encoded
     * sealed pairing request, returning canonical Base64 for `Request::PairingSubmit`.
     */
    fun normalizeSealedRequestToBase64(input: String): Result<String> {
        val trimmed = input.trim()
        if (trimmed.isEmpty()) {
            return Result.failure(IllegalArgumentException(tr("Paste the sealed pairing request first.")))
        }
        val bytes = if (trimmed.startsWith("{")) {
            trimmed.toByteArray(StandardCharsets.UTF_8)
        } else {
            val compact = trimmed.replace(Regex("\\s+"), "")
            try {
                Base64.getDecoder().decode(compact)
            } catch (_: IllegalArgumentException) {
                return Result.failure(IllegalArgumentException(tr("Input is neither valid JSON nor valid Base64.")))
            }
        }
        if (bytes.size > MAX_REQUEST_BYTES) {
            return Result.failure(IllegalArgumentException(tr("Sealed pairing request exceeds {limit} bytes.", "limit" to MAX_REQUEST_BYTES)))
        }
        return Result.success(Base64.getEncoder().encodeToString(bytes))
    }
}

private fun JSONObject.optNullableString(key: String): String? =
    if (!has(key) || isNull(key)) null else optString(key)

private fun JSONObject.optNullableInt(key: String): Int? =
    if (!has(key) || isNull(key)) null else optInt(key)

private fun JSONObject.optNullableLong(key: String): Long? =
    if (!has(key) || isNull(key)) null else optLong(key)

private fun JSONObject.optNullableBoolean(key: String): Boolean? =
    if (!has(key) || isNull(key)) null else optBoolean(key)
