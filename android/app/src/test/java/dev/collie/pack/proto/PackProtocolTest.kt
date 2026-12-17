package dev.collie.pack.proto

import org.json.JSONObject
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Assert.fail
import org.junit.Test
import java.io.ByteArrayInputStream
import java.io.IOException
import java.nio.charset.StandardCharsets
import java.util.Base64

class PackProtocolTest {

    @Test
    fun serializeStatusAndStopRequests() {
        val status = JSONObject(PackRequest.Status.toJsonLine())
        assertEquals("status", status.getString("cmd"))

        val stop = JSONObject(PackRequest.Stop.toJsonLine())
        assertEquals("stop", stop.getString("cmd"))

        val ssh = JSONObject(PackRequest.SshPublicKey.toJsonLine())
        assertEquals("ssh_public_key", ssh.getString("cmd"))

        val creds = JSONObject(PackRequest.ProviderCredentials.toJsonLine())
        assertEquals("provider_credentials", creds.getString("cmd"))
    }

    @Test
    fun serializeSetRouteForTunsSishAndCloudflare() {
        val tunsReq = JSONObject(
            PackRequest.SetRoute(
                route = Route.Tuns(user = "alice", name = "collie"),
                cloudflareToken = null,
                endpointPolicy = EndpointPolicy.SELF_HOSTED_ONLY,
            ).toJsonLine(),
        )
        assertEquals("set_route", tunsReq.getString("cmd"))
        assertEquals("self_hosted_only", tunsReq.getString("endpoint_policy"))
        assertTrue(tunsReq.isNull("cloudflare_token"))
        val tunsRoute = tunsReq.getJSONObject("route")
        assertEquals("tuns", tunsRoute.getString("kind"))
        assertEquals("alice", tunsRoute.getString("user"))
        assertEquals("collie", tunsRoute.getString("name"))

        val sishReq = JSONObject(
            PackRequest.SetRoute(
                route = Route.Sish(
                    relayHost = "relay.example.org",
                    relayPort = 2222,
                    user = "collie",
                    hostname = "push.example.org",
                    hostKey = "ssh-ed25519 AAAAC3NzaC1lZDI1NTE5AAAAIMiaQvp2pHxvQFzYYkv4+MIsP2Kh47gL00IZD/tLOMqy",
                ),
                cloudflareToken = null,
                endpointPolicy = EndpointPolicy.ALLOW_EXTERNAL,
            ).toJsonLine(),
        )
        assertEquals("allow_external", sishReq.getString("endpoint_policy"))
        val sishRoute = sishReq.getJSONObject("route")
        assertEquals("sish", sishRoute.getString("kind"))
        assertEquals("relay.example.org", sishRoute.getString("relay_host"))
        assertEquals(2222, sishRoute.getInt("relay_port"))
        assertEquals("collie", sishRoute.getString("user"))
        assertEquals("push.example.org", sishRoute.getString("hostname"))
        assertTrue(sishRoute.getString("host_key").startsWith("ssh-ed25519 "))

        val cfReq = JSONObject(
            PackRequest.SetRoute(
                route = Route.Cloudflare(hostname = "push.example.org"),
                cloudflareToken = "eyJhIjoiYiJ9",
                endpointPolicy = EndpointPolicy.SELF_HOSTED_ONLY,
            ).toJsonLine(),
        )
        assertEquals("eyJhIjoiYiJ9", cfReq.getString("cloudflare_token"))
        assertEquals("cloudflare", cfReq.getJSONObject("route").getString("kind"))
    }

    @Test
    fun serializePairingAndLogRequests() {
        val pair = JSONObject(
            PackRequest.PairingCreate(
                hostLabel = "Spare Pixel",
                ttlSeconds = 300,
                intent = PairingIntent.ADD_RECEIVER,
                accountId = "acct-1",
                requestId = "req-1",
            ).toJsonLine(),
        )
        assertEquals("pairing_create", pair.getString("cmd"))
        assertEquals("req-1", pair.getString("request_id"))
        val cancelCreate = JSONObject(PackRequest.PairingCancelCreate("req-1").toJsonLine())
        assertEquals("pairing_cancel_create", cancelCreate.getString("cmd"))
        assertEquals("req-1", cancelCreate.getString("request_id"))
        assertEquals("Spare Pixel", pair.getString("host_label"))
        assertEquals(300, pair.getInt("ttl_seconds"))
        assertEquals("add_receiver", pair.getString("intent"))
        assertEquals("acct-1", pair.getString("account_id"))

        val revoke = JSONObject(
            PackRequest.EnrollmentRevoke(accountId = "acct-1", receiverId = "recv-9").toJsonLine(),
        )
        assertEquals("enrollment_revoke", revoke.getString("cmd"))
        assertEquals("recv-9", revoke.getString("receiver_id"))

        val logs = JSONObject(
            PackRequest.ReadLogs(service = "supervisor", maxLines = 150).toJsonLine(),
        )
        assertEquals("read_logs", logs.getString("cmd"))
        assertEquals("supervisor", logs.getString("service"))
        assertEquals(150, logs.getInt("max_lines"))
    }

    @Test
    fun deserializeFullStatusReply() {
        val json = """
            {
              "ok": true,
              "error": null,
              "status": {
                "supervisor_pid": 4242,
                "pairing_host_label": "Pixel 6a",
                "whistle_url": "http://127.0.0.1:18080",
                "whistle": {"state": "stopped", "pid": null, "restarts": 0, "last_exit": null, "responding": false},
                "colliesocket": {"state": "running", "pid": 4250, "restarts": 1, "last_exit": null, "responding": true},
                "enrolled": true,
                "relay_enabled": true,
                "local_provider_enabled": false,
                "devices": [
                  {
                    "account_id": "11111111-1111-4111-8111-111111111111",
                    "device_id": 2,
                    "receiver_id": "22222222-2222-4222-8222-222222222222",
                    "label": "Daily Phone",
                    "mode": "encrypted_v4",
                    "enrollment_version": 4,
                    "selected_event_version": 4,
                    "has_control_key": true,
                    "subscription_epoch": 7,
                    "instance": "main",
                    "endpoint_origin": "https://push.example.org",
                    "active": true,
                    "state": "active",
                    "is_primary": true
                  }
                ],
                "devices_verified": true,
                "phone_provider": "this_computer",
                "remote": {
                  "route": {
                    "kind": "sish",
                    "relay_host": "relay.example.org",
                    "relay_port": 2222,
                    "user": "collie",
                    "hostname": "push.example.org",
                    "host_key": "ssh-ed25519 AAAA"
                  },
                  "endpoint_policy": "self_hosted_only",
                  "public_url": "https://push.example.org",
                  "tls_ends": "Your SSH relay",
                  "provider": {"state": "running", "pid": 4260, "restarts": 0, "last_exit": null, "responding": true},
                  "tunnel": {"state": "running", "pid": 4261, "restarts": 0, "last_exit": null, "responding": false},
                  "route_revision": 3,
                  "supervisor_instance": "abc",
                  "active": true
                }
              },
              "detail": null
            }
        """.trimIndent()

        val reply = PackReply.fromJsonLine(json)
        assertTrue(reply.ok)
        assertNull(reply.error)
        val status = reply.status
        assertNotNull(status)
        assertEquals(4242L, status!!.supervisorPid)
        assertEquals("Pixel 6a", status.pairingHostLabel)
        assertEquals("running", status.colliesocket.state)
        assertTrue(status.colliesocket.responding)
        assertEquals(1, status.devices.size)
        assertEquals("Daily Phone", status.devices[0].label)
        assertEquals("encrypted_v4", status.devices[0].mode)
        assertEquals(PhoneProvider.THIS_COMPUTER, status.phoneProvider)
        val remote = status.remote!!
        assertEquals("https://push.example.org", remote.publicUrl)
        assertEquals(EndpointPolicy.SELF_HOSTED_ONLY, remote.endpointPolicy)
        assertTrue(remote.route is Route.Sish)
        assertEquals(2222, (remote.route as Route.Sish).relayPort)
        assertEquals(4261L, remote.tunnel?.pid)
    }

    @Test
    fun deserializeProviderCredentialsCheckAndLogTail() {
        val creds = ProviderCredentials.fromJson(
            JSONObject("""{"public_url":"https://a-b.tuns.sh","user":"collie","password":"secret","tls_ends":"tuns.sh"}"""),
        )
        assertEquals("https://a-b.tuns.sh", creds.publicUrl)
        assertEquals("collie", creds.user)
        assertEquals("secret", creds.password)

        val check = RouteCheckResult.fromJson(
            JSONObject("""{"reachable":true,"subscribers_need_token":true,"detail":"ok","health_result":"healthy","anonymous_result":"whistle_denied_anonymous"}"""),
        )
        assertTrue(check.reachable && check.subscribersNeedToken)
        assertEquals("healthy", check.healthResult)

        val tail = LogTail.fromJson(
            JSONObject("""{"service":"supervisor","file_name":"supervisor.log","lines":["a","b"],"truncated":true}"""),
        )
        assertEquals("supervisor.log", tail.fileName)
        assertEquals(listOf("a", "b"), tail.lines)
        assertTrue(tail.truncated)
    }

    @Test
    fun pairingSignalFieldsAreParsed() {
        val session = PairingOfferSession.fromDetail(
            JSONObject(
                """{"offer":{"session_id":"s1","expires_at":10},"offer_json":"{}","payload_json":"qr-1",
                "transport":"signal","signal":{"offer_seq":1,"payload_json":"qr-1","rejected_seq":0,"rejected":null}}""",
            ),
            PairingIntent.PAIR_BRIDGE,
        )
        assertEquals("signal", session.transport)
        assertEquals(1L, session.offerSeq)
        assertEquals(0L, session.rejectedSeq)
        assertEquals(null, session.signalError)

        val fallback = PairingOfferSession.fromDetail(
            JSONObject("""{"offer":{"session_id":"s2"},"transport":"offline","signal_error":"bridge_unavailable"}"""),
            PairingIntent.ADD_RECEIVER,
        )
        assertEquals("bridge_unavailable", fallback.signalError)
        assertEquals(0L, fallback.offerSeq)

        val signal = PairingSessionStatus.fromDetail(
            "s1",
            JSONObject(
                """{"state":"active","signal":{"offer_seq":3,"payload_json":"qr-3","size":21,"path":"",
                "rejected":"invalid_session","rejected_seq":2,"error":null,"finished":false}}""",
            ),
        ).signal!!
        assertEquals(3L, signal.offerSeq)
        assertEquals("qr-3", signal.payloadJson)
        assertEquals("invalid_session", signal.rejected)
        assertEquals(2L, signal.rejectedSeq)
        assertEquals(null, signal.error)
        assertFalse(signal.finished)

        // The supervisor drops the QR once the session can no longer be used.
        val finished = PairingSessionStatus.fromDetail(
            "s1",
            JSONObject("""{"state":"consumed","signal":{"offer_seq":3,"payload_json":null,"finished":true}}"""),
        ).signal!!
        assertEquals(null, finished.payloadJson)
        assertTrue(finished.finished)
    }

    @Test
    fun sealedPairingHelperHandlesJsonAndBase64() {
        val rawJson = """{"pairing_version":1,"ciphertext":"abc"}"""
        val encodedFromJson = PairingPayloadHelper.normalizeSealedRequestToBase64(rawJson).getOrThrow()
        assertEquals(
            rawJson,
            String(Base64.getDecoder().decode(encodedFromJson), StandardCharsets.UTF_8),
        )

        val encodedFromB64 = PairingPayloadHelper.normalizeSealedRequestToBase64(encodedFromJson).getOrThrow()
        assertEquals(encodedFromJson, encodedFromB64)

        assertTrue(PairingPayloadHelper.normalizeSealedRequestToBase64("   ").isFailure)
        assertTrue(PairingPayloadHelper.normalizeSealedRequestToBase64("%%%not-base64%%%").isFailure)
        assertTrue(PairingPayloadHelper.normalizeSealedRequestToBase64("{" + "a".repeat(12_000) + "}").isFailure)
    }

    @Test
    fun readBoundedLineReadsAndEnforcesLimit() {
        val input = ByteArrayInputStream("{\"ok\":true}\nignored".toByteArray(StandardCharsets.UTF_8))
        assertEquals("{\"ok\":true}", LocalSocketSupervisorClient.readBoundedLine(input, 64))

        val huge = ByteArrayInputStream("x".repeat(100).toByteArray(StandardCharsets.UTF_8))
        try {
            LocalSocketSupervisorClient.readBoundedLine(huge, 32)
            fail("Expected IOException for oversized line")
        } catch (_: IOException) {
            // expected
        }
        assertFalse(LocalSocketSupervisorClient.readBoundedLine(ByteArrayInputStream(ByteArray(0)), 32) != null)
    }
}
