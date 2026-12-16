package dev.collie.pack.ui

import dev.collie.pack.host.HostPrefs
import dev.collie.pack.proto.EndpointPolicy
import dev.collie.pack.proto.EnrolledDevice
import dev.collie.pack.proto.PackReply
import dev.collie.pack.proto.PackRequest
import dev.collie.pack.proto.PackStatus
import dev.collie.pack.proto.PackSupervisorApi
import dev.collie.pack.proto.PairingIntent
import dev.collie.pack.proto.PhoneProvider
import dev.collie.pack.proto.RemoteStatus
import dev.collie.pack.proto.Route
import dev.collie.pack.proto.SidecarStatus
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.test.StandardTestDispatcher
import kotlinx.coroutines.test.advanceUntilIdle
import kotlinx.coroutines.test.resetMain
import kotlinx.coroutines.test.runTest
import kotlinx.coroutines.test.setMain
import org.json.JSONObject
import org.junit.After
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Before
import org.junit.Test

@OptIn(ExperimentalCoroutinesApi::class)
class PackViewModelTest {

    private val testDispatcher = StandardTestDispatcher()

    @Before
    fun setUp() {
        Dispatchers.setMain(testDispatcher)
    }

    @After
    fun tearDown() {
        Dispatchers.resetMain()
    }

    @Test
    fun startStopHostingAndRefreshStatus() = runTest {
        val fakeApi = FakeSupervisorApi()
        val fakeHost = FakeHostController()
        val vm = PackViewModel(fakeApi, fakeHost)

        assertFalse(vm.uiState.value.hostingRequested)
        vm.startHosting()
        advanceUntilIdle()

        assertTrue(fakeHost.started)
        assertTrue(vm.uiState.value.hostingRequested)
        assertTrue(vm.uiState.value.daemonConnected)
        assertEquals(999L, vm.uiState.value.status?.supervisorPid)

        vm.stopHosting()
        assertTrue(fakeHost.stopped)
        assertFalse(vm.uiState.value.hostingRequested)
        assertFalse(vm.uiState.value.daemonConnected)
    }

    @Test
    fun savingSishRouteFetchesSshKeyAndProviderCredentials() = runTest {
        val fakeApi = FakeSupervisorApi()
        val fakeHost = FakeHostController()
        val vm = PackViewModel(fakeApi, fakeHost)
        vm.refreshStatus()

        vm.selectRouteOption(RouteOption.SISH)
        advanceUntilIdle()
        assertEquals("ssh-ed25519 AAAATESTKEY collie-pack-tunnel", vm.uiState.value.sshPublicKey)

        vm.updateSishHost("relay.example.org")
        vm.updateSishPort("2222")
        vm.updateSishUser("collie")
        vm.updateSishSubdomain("push")
        vm.updateSishDomain("example.org")
        vm.updateSishHostKey("ssh-ed25519 AAAAC3NzaC1lZDI1NTE5AAAAIMiaQvp2pHxvQFzYYkv4+MIsP2Kh47gL00IZD/tLOMqy")
        vm.saveRoute()
        advanceUntilIdle()

        assertNull(vm.uiState.value.errorMessage)
        assertTrue(fakeApi.sentRequests.any { it is PackRequest.SetRoute })
        val setRoute = fakeApi.sentRequests.filterIsInstance<PackRequest.SetRoute>().last()
        val sish = setRoute.route as Route.Sish
        assertEquals("push.example.org", sish.hostname)
        assertEquals(2222, sish.relayPort)
        assertNotNull(vm.uiState.value.providerCredentials)
        assertEquals("collie", vm.uiState.value.providerCredentials?.user)
    }

    @Test
    fun pairingCreateSubmitCancelAndLogsWork() = runTest {
        val fakeApi = FakeSupervisorApi()
        val fakeHost = FakeHostController()
        val vm = PackViewModel(fakeApi, fakeHost)
        vm.refreshStatus()

        vm.startPairing(PairingIntent.PAIR_BRIDGE)
        advanceUntilIdle()
        val session = vm.uiState.value.activePairing
        assertNotNull(session)
        assertEquals("sess-1234", session!!.sessionId)

        // Verify ZXing QR generation works for the pairing payload on JVM
        val matrix = QrCodeGenerator.encodeMatrix(session.payloadJson, sizePx = 128)
        assertEquals(128, matrix.width)
        assertEquals(128, matrix.height)

        vm.updateSealedRequestInput("""{"session_id":"sess-1234","ciphertext":"YQ"}""")
        vm.submitSealedPairingRequest()
        advanceUntilIdle()
        assertNull(vm.uiState.value.activePairing)
        assertEquals("Sealed pairing request accepted.", vm.uiState.value.infoMessage)

        vm.selectLogService(LogServiceOption.WHISTLE)
        advanceUntilIdle()
        assertEquals("whistle-public.log", vm.uiState.value.logTail?.fileName)
        assertTrue(vm.formatShareableLogs().contains("whistle ready"))
    }

    @Test
    fun checkRouteAndRevokeReceiverUpdateState() = runTest {
        val fakeApi = FakeSupervisorApi()
        val fakeHost = FakeHostController()
        val vm = PackViewModel(fakeApi, fakeHost)
        vm.refreshStatus()

        vm.checkRoute()
        advanceUntilIdle()
        assertTrue(vm.uiState.value.routeCheckResult?.reachable == true)
        assertTrue(vm.uiState.value.routeCheckResult?.subscribersNeedToken == true)

        vm.revokeReceiver("acct-1", "recv-1")
        advanceUntilIdle()
        assertTrue(fakeApi.sentRequests.any { it is PackRequest.EnrollmentRevoke })
        assertEquals("Receiver revoked.", vm.uiState.value.infoMessage)
    }

    private class FakeHostController : HostController {
        var prefs = HostPrefs(hostingRequested = false, keepAwake = true, trustUserCAs = false)
        var started = false
        var stopped = false

        override fun loadPrefs(): HostPrefs = prefs
        override fun startHosting() {
            started = true
            prefs = prefs.copy(hostingRequested = true)
        }
        override fun stopHosting() {
            stopped = true
            prefs = prefs.copy(hostingRequested = false)
        }
        override fun setKeepAwake(enabled: Boolean): HostPrefs {
            prefs = prefs.copy(keepAwake = enabled)
            return prefs
        }
        override fun setTrustUserCAs(enabled: Boolean): HostPrefs {
            prefs = prefs.copy(trustUserCAs = enabled)
            return prefs
        }
        override fun isIgnoringBatteryOptimizations(): Boolean = true
        override fun isNotificationsGranted(): Boolean = true
        override fun defaultHostLabel(): String = "Test Spare Phone"
    }

    private class FakeSupervisorApi : PackSupervisorApi {
        val sentRequests = mutableListOf<PackRequest>()
        private var currentRemote: RemoteStatus? = null

        private fun currentStatus(): PackStatus = PackStatus(
            supervisorPid = 999L,
            pairingHostLabel = "Spare Phone",
            whistleUrl = "http://127.0.0.1:18080",
            whistle = SidecarStatus("stopped", null, 0, null, false),
            colliesocket = SidecarStatus("running", 1001L, 0, null, true),
            enrolled = true,
            relayEnabled = true,
            localProviderEnabled = false,
            devices = listOf(
                EnrolledDevice(
                    accountId = "acct-1",
                    deviceId = 2,
                    receiverId = "recv-1",
                    label = "Daily Phone",
                    mode = "encrypted_v4",
                    enrollmentVersion = 4,
                    selectedEventVersion = 4,
                    hasControlKey = true,
                    subscriptionEpoch = 1L,
                    instance = null,
                    endpointOrigin = "https://push.example.org",
                    active = true,
                    state = "active",
                    isPrimary = true,
                ),
            ),
            devicesVerified = true,
            phoneProvider = PhoneProvider.THIS_COMPUTER,
            remote = currentRemote,
        )

        override suspend fun send(request: PackRequest, timeoutMs: Int): Result<PackReply> {
            sentRequests.add(request)
            return when (request) {
                PackRequest.Status -> Result.success(PackReply(true, null, currentStatus(), null, null))
                PackRequest.SshPublicKey -> Result.success(
                    PackReply(
                        true,
                        null,
                        null,
                        JSONObject().put("public_key", "ssh-ed25519 AAAATESTKEY collie-pack-tunnel"),
                        null,
                    ),
                )
                is PackRequest.SetRoute -> {
                    currentRemote = RemoteStatus(
                        route = request.route,
                        endpointPolicy = request.endpointPolicy,
                        publicUrl = request.route.publicUrl(),
                        tlsEnds = request.route.tlsEnds(),
                        provider = SidecarStatus("running", 1002L, 0, null, true),
                        tunnel = SidecarStatus("running", 1003L, 0, null, false),
                        routeRevision = 1L,
                        supervisorInstance = "inst-1",
                        active = true,
                        startError = null,
                    )
                    Result.success(PackReply(true, null, currentStatus(), null, null))
                }
                PackRequest.ProviderCredentials -> Result.success(
                    PackReply(
                        true,
                        null,
                        null,
                        JSONObject()
                            .put("public_url", currentRemote?.publicUrl ?: "https://push.example.org")
                            .put("user", "collie")
                            .put("password", "test-token")
                            .put("tls_ends", "Your SSH relay"),
                        null,
                    ),
                )
                PackRequest.CheckRoute -> Result.success(
                    PackReply(
                        true,
                        null,
                        null,
                        JSONObject()
                            .put("reachable", true)
                            .put("subscribers_need_token", true)
                            .put("detail", "Whistle healthy")
                            .put("health_result", "healthy")
                            .put("anonymous_result", "whistle_denied_anonymous"),
                        null,
                    ),
                )
                is PackRequest.PairingCreate -> Result.success(
                    PackReply(
                        true,
                        null,
                        null,
                        JSONObject()
                            .put("offer_json", """{"pairing_version":1,"session_id":"sess-1234","expires_at":9999999999}""")
                            .put("payload_json", """{"pairing_version":1,"session_id":"sess-1234","expires_at":9999999999}""")
                            .put(
                                "offer",
                                JSONObject()
                                    .put("session_id", "sess-1234")
                                    .put("expires_at", 9999999999L),
                            ),
                        null,
                    ),
                )
                is PackRequest.PairingSubmit -> Result.success(
                    PackReply(true, null, currentStatus(), JSONObject().put("receipt_json", "{}"), null),
                )
                is PackRequest.EnrollmentRevoke -> Result.success(
                    PackReply(true, null, null, JSONObject().put("revoked", true), null),
                )
                is PackRequest.ReadLogs -> Result.success(
                    PackReply(
                        true,
                        null,
                        null,
                        JSONObject()
                            .put("service", request.service)
                            .put("file_name", "whistle-public.log")
                            .put("lines", org.json.JSONArray().put("whistle ready"))
                            .put("truncated", false),
                        null,
                    ),
                )
                else -> Result.success(PackReply(true, null, currentStatus(), null, null))
            }
        }
    }
}
