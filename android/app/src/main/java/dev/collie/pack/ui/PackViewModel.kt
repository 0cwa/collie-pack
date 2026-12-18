package dev.collie.pack.ui

import androidx.lifecycle.ViewModel
import androidx.lifecycle.ViewModelProvider
import androidx.lifecycle.viewModelScope
import dev.collie.pack.BuildConfig
import dev.collie.pack.host.HostPrefs
import dev.collie.pack.proto.EndpointPolicy
import dev.collie.pack.proto.LogTail
import dev.collie.pack.proto.PackRequest
import dev.collie.pack.proto.PackStatus
import dev.collie.pack.proto.PackSupervisorApi
import dev.collie.pack.proto.PairingIntent
import dev.collie.pack.proto.PairingOfferSession
import dev.collie.pack.proto.PairingPayloadHelper
import dev.collie.pack.proto.PairingSessionStatus
import dev.collie.pack.proto.ProviderCredentials
import dev.collie.pack.proto.Route
import dev.collie.pack.proto.RouteCheckResult
import dev.collie.pack.proto.RouteValidator
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.Job
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.flow.update
import kotlinx.coroutines.launch
import java.util.UUID

enum class RouteOption(val label: String, val subtitle: String, val tlsNotice: String) {
    PUBLIC_NTFY(
        label = "Public ntfy",
        subtitle = "Zero inbound exposure on this phone",
        tlsNotice = "No public push server runs on this phone. Devices use their configured public ntfy server; signal pushes remain end-to-end encrypted.",
    ),
    TUNS(
        label = "tuns.sh",
        subtitle = "SSH reverse tunnel via pack-tunnel",
        tlsNotice = "TLS terminates at tuns.sh (pico.sh). Collie push payloads remain end-to-end encrypted between CollieSocket and Collie IM.",
    ),
    SISH(
        label = "Self-hosted sish",
        subtitle = "Your own SSH relay via pack-tunnel",
        tlsNotice = "TLS terminates at your self-hosted sish relay. Host key pinning is enforced and push payloads remain end-to-end encrypted.",
    ),
    CLOUDFLARE(
        label = "Cloudflare Tunnel",
        subtitle = "Outbound tunnel via cloudflared",
        tlsNotice = "TLS terminates at Cloudflare edge. Collie push payloads remain end-to-end encrypted between CollieSocket and Collie IM.",
    ),
    OWN_URL(
        label = "Own URL",
        subtitle = "Existing HTTPS reverse proxy or LAN URL",
        tlsNotice = "TLS terminates at your own HTTPS proxy or relay. Point it at this phone's protected Whistle port (18081).",
    ),
}

enum class LogServiceOption(
    val uiId: String,
    val wireService: String,
    val label: String,
) {
    PACK("pack", "supervisor", "Pack"),
    MOLLYSOCKET("mollysocket", "colliesocket", "CollieSocket"),
    WHISTLE("whistle", "whistle_public", "Whistle"),
    TUNNEL("tunnel", "connector", "Tunnel"),
    CLOUDFLARED("cloudflared", "connector", "Cloudflared"),
}

interface HostController {
    fun loadPrefs(): HostPrefs
    fun startHosting()
    fun stopHosting()
    fun setKeepAwake(enabled: Boolean): HostPrefs
    fun setTrustUserCAs(enabled: Boolean): HostPrefs
    fun isIgnoringBatteryOptimizations(): Boolean
    fun isNotificationsGranted(): Boolean
    fun defaultHostLabel(): String
}

data class PackUiState(
    val hostingRequested: Boolean = false,
    val daemonConnected: Boolean = false,
    val status: PackStatus? = null,
    val keepAwake: Boolean = true,
    val trustUserCAs: Boolean = BuildConfig.DEBUG,
    val ignoringBatteryOptimizations: Boolean = true,
    val notificationsGranted: Boolean = true,
    val busy: Boolean = false,
    val errorMessage: String? = null,
    val infoMessage: String? = null,

    // Route tab
    val routeOption: RouteOption = RouteOption.PUBLIC_NTFY,
    val tunsUser: String = "",
    val tunsName: String = "collie",
    val sishHost: String = "",
    val sishPort: String = "22",
    val sishUser: String = "collie",
    val sishDomain: String = "",
    val sishSubdomain: String = "",
    val sishHostKey: String = "",
    val cloudflareHostname: String = "",
    val cloudflareToken: String = "",
    val ownUrl: String = "",
    val endpointPolicy: EndpointPolicy = EndpointPolicy.SELF_HOSTED_ONLY,
    val sshPublicKey: String? = null,
    val providerCredentials: ProviderCredentials? = null,
    val routeCheckResult: RouteCheckResult? = null,
    val savingRoute: Boolean = false,
    val checkingRoute: Boolean = false,
    val routeFormInitialized: Boolean = false,

    // Devices & Pairing tab
    val activePairing: PairingOfferSession? = null,
    val pairingSessionStatus: PairingSessionStatus? = null,
    /** A rejected request or Signal loss for the shown QR; stays until the QR goes away. */
    val pairingNotice: String? = null,
    val pairingBusy: Boolean = false,
    val sealedRequestInput: String = "",
    val revokingReceiverId: String? = null,

    // Logs tab
    val selectedLogService: LogServiceOption = LogServiceOption.PACK,
    val logTail: LogTail? = null,
    val loadingLogs: Boolean = false,
) {
    val hasActiveBridge: Boolean
        get() = status?.devices?.any { d ->
            d.active == true &&
                d.accountId != null &&
                d.deviceId != null &&
                d.deviceId >= 2 &&
                d.mode in setOf("encrypted_v1", "encrypted_v2", "encrypted_v3", "encrypted_v4")
        } == true
}

class PackViewModel(
    private val api: PackSupervisorApi,
    private val hostController: HostController,
) : ViewModel() {

    private val _uiState = MutableStateFlow(initialState())
    val uiState: StateFlow<PackUiState> = _uiState.asStateFlow()

    /** Polls spent waiting for Pack to record a Signal-delivered enrollment. */
    private var pairingFinishWaits = 0

    /** The request ID of a pairing create whose QR has not arrived yet. */
    private var pairingCreating: String? = null

    private fun initialState(): PackUiState {
        val prefs = hostController.loadPrefs()
        return PackUiState(
            hostingRequested = prefs.hostingRequested,
            keepAwake = prefs.keepAwake,
            trustUserCAs = prefs.trustUserCAs,
            ignoringBatteryOptimizations = hostController.isIgnoringBatteryOptimizations(),
            notificationsGranted = hostController.isNotificationsGranted(),
        )
    }

    fun clearMessages() {
        _uiState.update { it.copy(errorMessage = null, infoMessage = null) }
    }

    fun refreshSystemChecks() {
        val prefs = hostController.loadPrefs()
        _uiState.update {
            it.copy(
                hostingRequested = prefs.hostingRequested,
                keepAwake = prefs.keepAwake,
                trustUserCAs = prefs.trustUserCAs,
                ignoringBatteryOptimizations = hostController.isIgnoringBatteryOptimizations(),
                notificationsGranted = hostController.isNotificationsGranted(),
            )
        }
    }

    fun startHosting() {
        hostController.startHosting()
        _uiState.update {
            it.copy(
                hostingRequested = true,
                errorMessage = null,
                infoMessage = "Starting Collie Pack host service…",
            )
        }
        viewModelScope.launch {
            refreshStatus()
        }
    }

    fun stopHosting() {
        hostController.stopHosting()
        _uiState.update {
            it.copy(
                hostingRequested = false,
                daemonConnected = false,
                status = null,
                activePairing = null,
                pairingSessionStatus = null,
                pairingNotice = null,
                errorMessage = null,
                infoMessage = "Stopping Collie Pack host service…",
            )
        }
    }

    fun setKeepAwake(enabled: Boolean) {
        val updated = hostController.setKeepAwake(enabled)
        _uiState.update { it.copy(keepAwake = updated.keepAwake) }
    }

    fun setTrustUserCAs(enabled: Boolean) {
        val updated = hostController.setTrustUserCAs(enabled)
        _uiState.update {
            it.copy(
                trustUserCAs = updated.trustUserCAs,
                infoMessage = "CA bundle preference updated. Restart hosting to reload sidecars.",
            )
        }
    }

    suspend fun refreshStatus() {
        refreshSystemChecks()
        val replyResult = api.send(PackRequest.Status)
        val reply = replyResult.getOrNull()
        if (reply == null || !reply.ok || reply.status == null) {
            _uiState.update {
                it.copy(
                    daemonConnected = false,
                    status = null,
                )
            }
            return
        }

        val status = reply.status
        val shouldInitRoute = !_uiState.value.routeFormInitialized
        _uiState.update { state ->
            val next = state.copy(
                daemonConnected = true,
                status = status,
            )
            if (shouldInitRoute) {
                populateRouteFormFromStatus(next, status)
            } else {
                next
            }
        }

        // Keep active pairing session status fresh while visible.
        val activeSession = _uiState.value.activePairing
        if (activeSession != null) {
            val pairingReply = api.send(PackRequest.PairingStatus(activeSession.sessionId)).getOrNull()
            if (pairingReply != null && pairingReply.ok && pairingReply.detail != null) {
                applyPairingStatus(PairingSessionStatus.fromDetail(activeSession.sessionId, pairingReply.detail))
            }
        }
    }

    /** Draw each new Signal QR, report rejections and Signal loss once, and retire a finished QR. */
    private fun applyPairingStatus(ps: PairingSessionStatus) {
        val state = _uiState.value
        var session = state.activePairing
        // A cancel, paste or new QR in progress owns the outcome.
        if (session == null || session.sessionId != ps.sessionId || state.pairingBusy) return
        var notice = state.pairingNotice
        val signal = ps.signal
        val active = ps.state == "active" || ps.state == "pending"
        if (signal != null) {
            if (signal.offerSeq > session.offerSeq && signal.payloadJson != null) {
                session = session.copy(payloadJson = signal.payloadJson, offerSeq = signal.offerSeq)
            }
            if (signal.rejectedSeq > session.rejectedSeq) {
                session = session.copy(rejectedSeq = signal.rejectedSeq)
                notice = PairingMessages.rejected(signal.rejected)
            }
            if (signal.error != null && session.signalError == null) {
                session = session.copy(signalError = signal.error)
                if (active && signal.error != "cancelled") notice = PairingMessages.SIGNAL_STOPPED
            }
        }
        // Give Pack a moment to record a Signal-delivered enrollment before showing the result.
        val awaitingEnrollment =
            ps.consumed && signal != null && !signal.finished && pairingFinishWaits++ < 5
        if (active || awaitingEnrollment) {
            _uiState.update {
                it.copy(activePairing = session, pairingSessionStatus = ps, pairingNotice = notice)
            }
            return
        }
        _uiState.update {
            it.copy(
                activePairing = null,
                pairingSessionStatus = ps,
                pairingNotice = null,
                infoMessage = if (ps.consumed) {
                    PairingMessages.paired(session.intent, ps.enrollment)
                } else {
                    it.infoMessage
                },
                errorMessage = if (ps.consumed) {
                    it.errorMessage
                } else {
                    PairingMessages.ended(ps.state, signal?.error)
                },
            )
        }
    }

    private fun populateRouteFormFromStatus(state: PackUiState, status: PackStatus): PackUiState {
        val remote = status.remote ?: return state.copy(
            routeOption = RouteOption.PUBLIC_NTFY,
            routeFormInitialized = true,
        )
        return when (val r = remote.route) {
            is Route.Tuns -> state.copy(
                routeOption = RouteOption.TUNS,
                tunsUser = r.user,
                tunsName = r.name,
                endpointPolicy = remote.endpointPolicy,
                routeFormInitialized = true,
            )
            is Route.Sish -> {
                val firstDot = r.hostname.indexOf('.')
                val (sub, dom) = if (firstDot > 0 && r.hostname.indexOf('.', firstDot + 1) > 0) {
                    r.hostname.substring(0, firstDot) to r.hostname.substring(firstDot + 1)
                } else {
                    "" to r.hostname
                }
                state.copy(
                    routeOption = RouteOption.SISH,
                    sishHost = r.relayHost,
                    sishPort = r.relayPort.toString(),
                    sishUser = r.user,
                    sishSubdomain = sub,
                    sishDomain = dom,
                    sishHostKey = r.hostKey,
                    endpointPolicy = remote.endpointPolicy,
                    routeFormInitialized = true,
                )
            }
            is Route.Cloudflare -> state.copy(
                routeOption = RouteOption.CLOUDFLARE,
                cloudflareHostname = r.hostname,
                endpointPolicy = remote.endpointPolicy,
                routeFormInitialized = true,
            )
            is Route.Url -> state.copy(
                routeOption = RouteOption.OWN_URL,
                ownUrl = r.url,
                endpointPolicy = remote.endpointPolicy,
                routeFormInitialized = true,
            )
            is Route.Funnel -> state.copy(
                routeOption = RouteOption.OWN_URL,
                ownUrl = r.publicUrl(),
                endpointPolicy = remote.endpointPolicy,
                routeFormInitialized = true,
            )
        }
    }

    fun selectRouteOption(option: RouteOption) {
        _uiState.update { it.copy(routeOption = option, errorMessage = null) }
        if (option == RouteOption.TUNS || option == RouteOption.SISH) {
            fetchSshPublicKey()
        }
    }

    fun updateTunsUser(value: String) = _uiState.update { it.copy(tunsUser = value) }
    fun updateTunsName(value: String) = _uiState.update { it.copy(tunsName = value) }
    fun updateSishHost(value: String) = _uiState.update { it.copy(sishHost = value) }
    fun updateSishPort(value: String) = _uiState.update { it.copy(sishPort = value) }
    fun updateSishUser(value: String) = _uiState.update { it.copy(sishUser = value) }
    fun updateSishDomain(value: String) = _uiState.update { it.copy(sishDomain = value) }
    fun updateSishSubdomain(value: String) = _uiState.update { it.copy(sishSubdomain = value) }
    fun updateSishHostKey(value: String) = _uiState.update { it.copy(sishHostKey = value) }
    fun updateCloudflareHostname(value: String) = _uiState.update { it.copy(cloudflareHostname = value) }
    fun updateCloudflareToken(value: String) = _uiState.update { it.copy(cloudflareToken = value) }
    fun updateOwnUrl(value: String) = _uiState.update { it.copy(ownUrl = value) }

    fun fetchSshPublicKey() {
        viewModelScope.launch {
            val reply = api.send(PackRequest.SshPublicKey).getOrElse { return@launch }
            if (reply.ok) {
                val key = reply.detail?.optString("public_key")?.takeIf { it.isNotEmpty() }
                if (key != null) {
                    _uiState.update { it.copy(sshPublicKey = key) }
                }
            }
        }
    }

    fun fetchProviderCredentials() {
        viewModelScope.launch {
            val reply = api.send(PackRequest.ProviderCredentials).getOrElse { err ->
                _uiState.update { it.copy(errorMessage = err.message ?: "Could not reach Pack daemon.") }
                return@launch
            }
            if (reply.ok && reply.detail != null) {
                val creds = ProviderCredentials.fromJson(reply.detail)
                _uiState.update { it.copy(providerCredentials = creds, errorMessage = null) }
            } else {
                _uiState.update {
                    it.copy(
                        providerCredentials = null,
                        errorMessage = reply.error ?: "No provider credentials available.",
                    )
                }
            }
        }
    }

    fun saveRoute() {
        val state = _uiState.value
        if (state.routeOption == RouteOption.PUBLIC_NTFY) {
            viewModelScope.launch {
                _uiState.update { it.copy(savingRoute = true, errorMessage = null, infoMessage = null) }
                val reply = api.send(PackRequest.ClearRoute, PackSupervisorApi.LONG_TIMEOUT_MS)
                reply.fold(
                    onSuccess = { r ->
                        if (r.ok) {
                            _uiState.update {
                                it.copy(
                                    savingRoute = false,
                                    status = r.status ?: it.status,
                                    providerCredentials = null,
                                    routeCheckResult = null,
                                    infoMessage = "Switched to Public ntfy (inbound tunnel stopped).",
                                )
                            }
                        } else {
                            _uiState.update {
                                it.copy(savingRoute = false, errorMessage = r.error ?: "Failed to clear route.")
                            }
                        }
                    },
                    onFailure = { e ->
                        _uiState.update {
                            it.copy(savingRoute = false, errorMessage = e.message ?: "Pack daemon unreachable.")
                        }
                    },
                )
            }
            return
        }

        val candidateRoute = when (state.routeOption) {
            RouteOption.TUNS -> Route.Tuns(user = state.tunsUser, name = state.tunsName)
            RouteOption.SISH -> {
                val port = state.sishPort.trim().toIntOrNull() ?: 0
                val hostname = RouteValidator.composeSishHostname(state.sishSubdomain, state.sishDomain)
                Route.Sish(
                    relayHost = state.sishHost,
                    relayPort = port,
                    user = state.sishUser,
                    hostname = hostname,
                    hostKey = state.sishHostKey,
                )
            }
            RouteOption.CLOUDFLARE -> Route.Cloudflare(hostname = state.cloudflareHostname)
            RouteOption.OWN_URL -> Route.Url(url = state.ownUrl)
            RouteOption.PUBLIC_NTFY -> return
        }

        val validated = RouteValidator.validate(candidateRoute).getOrElse { err ->
            _uiState.update { it.copy(errorMessage = err.message ?: "Invalid route configuration.") }
            return
        }

        val cfToken = if (validated is Route.Cloudflare) {
            state.cloudflareToken.trim().takeIf { it.isNotEmpty() }
        } else {
            null
        }

        viewModelScope.launch {
            _uiState.update { it.copy(savingRoute = true, errorMessage = null, infoMessage = null) }
            if (validated.usesSsh()) {
                val keyReply = api.send(PackRequest.SshPublicKey).getOrNull()
                val key = keyReply?.detail?.optString("public_key")?.takeIf { it.isNotEmpty() }
                if (key != null) {
                    _uiState.update { it.copy(sshPublicKey = key) }
                }
            }
            val result = api.send(
                PackRequest.SetRoute(
                    route = validated,
                    cloudflareToken = cfToken,
                    endpointPolicy = state.endpointPolicy,
                ),
                timeoutMs = PackSupervisorApi.LONG_TIMEOUT_MS,
            )
            result.fold(
                onSuccess = { reply ->
                    if (reply.ok) {
                        _uiState.update {
                            it.copy(
                                savingRoute = false,
                                status = reply.status ?: it.status,
                                cloudflareToken = "",
                                routeCheckResult = null,
                                infoMessage = "Route saved: ${validated.publicUrl()}",
                            )
                        }
                        fetchProviderCredentials()
                    } else {
                        _uiState.update {
                            it.copy(
                                savingRoute = false,
                                errorMessage = reply.error ?: "Failed to save route.",
                            )
                        }
                    }
                },
                onFailure = { e ->
                    _uiState.update {
                        it.copy(
                            savingRoute = false,
                            errorMessage = e.message ?: "Could not reach Pack daemon.",
                        )
                    }
                },
            )
        }
    }

    fun setEndpointPolicy(policy: EndpointPolicy) {
        _uiState.update { it.copy(endpointPolicy = policy, errorMessage = null) }
        if (_uiState.value.status?.remote == null) return
        viewModelScope.launch {
            val result = api.send(PackRequest.SetEndpointPolicy(policy))
            result.fold(
                onSuccess = { reply ->
                    if (reply.ok) {
                        _uiState.update {
                            it.copy(
                                status = reply.status ?: it.status,
                                infoMessage = if (policy == EndpointPolicy.SELF_HOSTED_ONLY) {
                                    "Endpoint policy: Only Pack"
                                } else {
                                    "Endpoint policy: Allow external providers"
                                },
                            )
                        }
                    } else {
                        _uiState.update { it.copy(errorMessage = reply.error ?: "Could not update policy.") }
                    }
                },
                onFailure = { e ->
                    _uiState.update { it.copy(errorMessage = e.message ?: "Pack daemon unreachable.") }
                },
            )
        }
    }

    fun checkRoute() {
        viewModelScope.launch {
            _uiState.update { it.copy(checkingRoute = true, errorMessage = null) }
            val result = api.send(PackRequest.CheckRoute, timeoutMs = PackSupervisorApi.LONG_TIMEOUT_MS)
            result.fold(
                onSuccess = { reply ->
                    if (reply.ok && reply.detail != null) {
                        val check = RouteCheckResult.fromJson(reply.detail)
                        _uiState.update {
                            it.copy(
                                checkingRoute = false,
                                routeCheckResult = check,
                                errorMessage = null,
                            )
                        }
                    } else {
                        _uiState.update {
                            it.copy(
                                checkingRoute = false,
                                errorMessage = reply.error ?: "Route check failed.",
                            )
                        }
                    }
                },
                onFailure = { e ->
                    _uiState.update {
                        it.copy(
                            checkingRoute = false,
                            errorMessage = e.message ?: "Could not reach Pack daemon.",
                        )
                    }
                },
            )
        }
    }

    fun setRelayEnabled(enabled: Boolean) {
        viewModelScope.launch {
            val result = api.send(PackRequest.SetRelay(enabled))
            result.fold(
                onSuccess = { reply ->
                    if (reply.ok) {
                        _uiState.update {
                            it.copy(
                                status = reply.status ?: it.status,
                                infoMessage = if (enabled) "Relay resumed." else "Relay paused.",
                            )
                        }
                    } else {
                        _uiState.update { it.copy(errorMessage = reply.error ?: "Failed to update relay state.") }
                    }
                },
                onFailure = { e ->
                    _uiState.update { it.copy(errorMessage = e.message ?: "Pack daemon unreachable.") }
                },
            )
        }
    }

    fun startPairing(intent: PairingIntent, accountId: String? = null) {
        viewModelScope.launch {
            _uiState.update { it.copy(pairingBusy = true, errorMessage = null, infoMessage = null) }
            val hostLabel = _uiState.value.status?.pairingHostLabel
                ?.takeIf { it.isNotBlank() }
                ?: hostController.defaultHostLabel()
            // If the screen goes away before the QR arrives, onCleared cancels the create by this ID.
            val requestId = UUID.randomUUID().toString()
            pairingCreating = requestId
            val result = api.send(
                PackRequest.PairingCreate(
                    hostLabel = hostLabel,
                    ttlSeconds = 300,
                    intent = intent,
                    accountId = accountId,
                    requestId = requestId,
                ),
                timeoutMs = PackSupervisorApi.PAIRING_CREATE_TIMEOUT_MS,
            )
            result.fold(
                onSuccess = { reply ->
                    if (reply.ok && reply.detail != null) {
                        val session = try {
                            PairingOfferSession.fromDetail(reply.detail, intent)
                        } catch (e: Exception) {
                            _uiState.update {
                                it.copy(pairingBusy = false, errorMessage = e.message ?: "Invalid pairing offer.")
                            }
                            return@launch
                        }
                        pairingFinishWaits = 0
                        if (pairingCreating == requestId) pairingCreating = null
                        _uiState.update {
                            it.copy(
                                pairingBusy = false,
                                activePairing = session,
                                pairingSessionStatus = null,
                                pairingNotice = null,
                                sealedRequestInput = "",
                                infoMessage = "Pairing session started.",
                            )
                        }
                    } else {
                        _uiState.update {
                            it.copy(
                                pairingBusy = false,
                                errorMessage = PairingMessages.errorText(reply.error)
                                    ?: reply.error
                                    ?: "Could not start pairing session.",
                            )
                        }
                    }
                },
                onFailure = { e ->
                    _uiState.update {
                        it.copy(
                            pairingBusy = false,
                            errorMessage = e.message ?: "Could not reach Pack daemon.",
                        )
                    }
                },
            )
        }
    }

    /** The QR is a bearer credential: cancel it and its Signal listener when the screen goes away. */
    override fun onCleared() {
        cancelPairingOnClose()
    }

    /** Cancel the shown QR, and a create whose QR has not arrived yet, without viewModelScope. */
    internal fun cancelPairingOnClose(): Job? {
        val session = _uiState.value.activePairing
        val creating = pairingCreating
        if (session == null && creating == null) return null
        // Locals only: the detached job must not keep this cleared ViewModel alive.
        val client = api
        val sessionId = session?.sessionId
        // viewModelScope is already cancelled; this one ends when the bounded requests do.
        return CoroutineScope(Dispatchers.IO).launch {
            // Pack stops that create or cancels what it made; a newer QR from another client stays.
            // First, because a session cancel waits behind a create that is still waiting for Signal.
            if (creating != null) {
                client.send(PackRequest.PairingCancelCreate(creating), PackSupervisorApi.LONG_TIMEOUT_MS)
            }
            if (sessionId != null) {
                client.send(PackRequest.PairingCancel(sessionId), PackSupervisorApi.LONG_TIMEOUT_MS)
            }
        }
    }

    fun cancelPairing() {
        val session = _uiState.value.activePairing ?: return
        viewModelScope.launch {
            _uiState.update { it.copy(pairingBusy = true, errorMessage = null) }
            // The supervisor may wait up to 5 s for a Signal import that beat the cancel.
            val result = api.send(
                PackRequest.PairingCancel(session.sessionId),
                timeoutMs = PackSupervisorApi.LONG_TIMEOUT_MS,
            )
            result.fold(
                onSuccess = { reply ->
                    // Signal may have delivered the request just before the cancel: report what happened.
                    val paired = reply.detail
                        ?.takeIf { reply.ok }
                        ?.let { PairingSessionStatus.fromDetail(session.sessionId, it) }
                        ?.takeIf { it.consumed }
                    _uiState.update {
                        it.copy(
                            pairingBusy = false,
                            activePairing = null,
                            pairingSessionStatus = paired,
                            pairingNotice = null,
                            infoMessage = when {
                                paired != null -> PairingMessages.paired(session.intent, paired.enrollment)
                                reply.ok -> "Pairing cancelled. This QR can no longer be used."
                                else -> null
                            },
                            errorMessage = if (reply.ok) {
                                null
                            } else {
                                PairingMessages.errorText(reply.error) ?: reply.error
                            },
                        )
                    }
                },
                onFailure = { e ->
                    _uiState.update {
                        it.copy(
                            pairingBusy = false,
                            activePairing = null,
                            pairingNotice = null,
                            errorMessage = e.message ?: "Could not cancel pairing session.",
                        )
                    }
                },
            )
        }
    }

    fun updateSealedRequestInput(value: String) {
        _uiState.update { it.copy(sealedRequestInput = value) }
    }

    fun submitSealedPairingRequest() {
        val encoded = PairingPayloadHelper.normalizeSealedRequestToBase64(_uiState.value.sealedRequestInput)
            .getOrElse { err ->
                _uiState.update { it.copy(errorMessage = err.message ?: "Invalid sealed pairing request.") }
                return
            }
        viewModelScope.launch {
            _uiState.update { it.copy(pairingBusy = true, errorMessage = null, infoMessage = null) }
            val result = api.send(
                PackRequest.PairingSubmit(requestBase64 = encoded),
                timeoutMs = PackSupervisorApi.LONG_TIMEOUT_MS,
            )
            result.fold(
                onSuccess = { reply ->
                    if (reply.ok) {
                        _uiState.update {
                            it.copy(
                                pairingBusy = false,
                                activePairing = null,
                                pairingSessionStatus = null,
                                pairingNotice = null,
                                sealedRequestInput = "",
                                status = reply.status ?: it.status,
                                infoMessage = "Sealed pairing request accepted.",
                            )
                        }
                    } else {
                        _uiState.update {
                            it.copy(
                                pairingBusy = false,
                                errorMessage = PairingMessages.errorText(reply.error)
                                    ?: reply.error
                                    ?: "Pairing submission rejected.",
                            )
                        }
                    }
                },
                onFailure = { e ->
                    _uiState.update {
                        it.copy(
                            pairingBusy = false,
                            errorMessage = e.message ?: "Could not submit pairing request.",
                        )
                    }
                },
            )
        }
    }

    fun revokeReceiver(accountId: String?, receiverId: String) {
        viewModelScope.launch {
            _uiState.update { it.copy(revokingReceiverId = receiverId, errorMessage = null, infoMessage = null) }
            val result = api.send(
                PackRequest.EnrollmentRevoke(accountId = accountId, receiverId = receiverId),
                timeoutMs = PackSupervisorApi.LONG_TIMEOUT_MS,
            )
            result.fold(
                onSuccess = { reply ->
                    if (reply.ok) {
                        _uiState.update {
                            it.copy(
                                revokingReceiverId = null,
                                infoMessage = "Receiver revoked.",
                            )
                        }
                        refreshStatus()
                    } else {
                        _uiState.update {
                            it.copy(
                                revokingReceiverId = null,
                                errorMessage = reply.error ?: "Could not revoke receiver.",
                            )
                        }
                    }
                },
                onFailure = { e ->
                    _uiState.update {
                        it.copy(
                            revokingReceiverId = null,
                            errorMessage = e.message ?: "Pack daemon unreachable.",
                        )
                    }
                },
            )
        }
    }

    fun selectLogService(service: LogServiceOption) {
        _uiState.update { it.copy(selectedLogService = service) }
        loadLogs(service)
    }

    fun loadLogs(service: LogServiceOption = _uiState.value.selectedLogService) {
        viewModelScope.launch {
            _uiState.update { it.copy(loadingLogs = true, errorMessage = null) }
            val result = api.send(PackRequest.ReadLogs(service = service.wireService, maxLines = 250))
            result.fold(
                onSuccess = { reply ->
                    if (reply.ok && reply.detail != null) {
                        val tail = LogTail.fromJson(reply.detail)
                        _uiState.update { it.copy(loadingLogs = false, logTail = tail) }
                    } else {
                        _uiState.update {
                            it.copy(
                                loadingLogs = false,
                                errorMessage = reply.error ?: "Could not read logs.",
                            )
                        }
                    }
                },
                onFailure = { e ->
                    _uiState.update {
                        it.copy(
                            loadingLogs = false,
                            errorMessage = e.message ?: "Pack daemon is not running.",
                        )
                    }
                },
            )
        }
    }

    fun formatShareableLogs(): String {
        val state = _uiState.value
        val tail = state.logTail
        val header = buildString {
            append("Collie Pack Android Logs (")
            append(state.selectedLogService.label)
            if (tail != null) {
                append(" / ").append(tail.fileName)
            }
            append(")\n")
        }
        val body = tail?.lines?.joinToString("\n").orEmpty().ifEmpty { "(no log lines)" }
        return "$header\n$body"
    }

    class Factory(
        private val api: PackSupervisorApi,
        private val hostController: HostController,
    ) : ViewModelProvider.Factory {
        @Suppress("UNCHECKED_CAST")
        override fun <T : ViewModel> create(modelClass: Class<T>): T {
            return PackViewModel(api, hostController) as T
        }
    }
}
