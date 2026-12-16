package dev.collie.pack.proto

import org.junit.Assert.assertEquals
import org.junit.Assert.assertTrue
import org.junit.Test

class RouteValidatorTest {

    @Test
    fun validatesTunsRouteAndNormalizesCase() {
        val valid = RouteValidator.validate(Route.Tuns(user = " Alice ", name = "Collie-1")).getOrThrow()
        assertEquals(Route.Tuns(user = "alice", name = "collie-1"), valid)
        assertEquals("https://alice-collie-1.tuns.sh", valid.publicUrl())

        assertTrue(RouteValidator.validate(Route.Tuns(user = "", name = "collie")).isFailure)
        assertTrue(RouteValidator.validate(Route.Tuns(user = "alice", name = "bad_name")).isFailure)
        assertTrue(RouteValidator.validate(Route.Tuns(user = "-alice", name = "collie")).isFailure)
        assertTrue(RouteValidator.validate(Route.Tuns(user = "a".repeat(35), name = "b".repeat(30))).isFailure)
    }

    @Test
    fun validatesSishRouteAndComposesHostname() {
        assertEquals("push.example.org", RouteValidator.composeSishHostname("push", "example.org"))
        assertEquals("example.org", RouteValidator.composeSishHostname("", "example.org"))
        assertEquals("push.example.org", RouteValidator.composeSishHostname("push.example.org", "example.org"))

        val sish = Route.Sish(
            relayHost = "Relay.Example.ORG",
            relayPort = 2222,
            user = "collie",
            hostname = "Push.Example.Org",
            hostKey = "ssh-ed25519 AAAAC3NzaC1lZDI1NTE5AAAAIMiaQvp2pHxvQFzYYkv4+MIsP2Kh47gL00IZD/tLOMqy",
        )
        val validated = RouteValidator.validate(sish).getOrThrow() as Route.Sish
        assertEquals("relay.example.org", validated.relayHost)
        assertEquals("push.example.org", validated.hostname)
        assertEquals("https://push.example.org", validated.publicUrl())

        assertTrue(RouteValidator.validate(sish.copy(relayPort = 0)).isFailure)
        assertTrue(RouteValidator.validate(sish.copy(relayPort = 70000)).isFailure)
        assertTrue(RouteValidator.validate(sish.copy(hostKey = "not-a-key")).isFailure)
        assertTrue(RouteValidator.validate(sish.copy(hostKey = "ssh-ed25519 AAAA\ninjected")).isFailure)
    }

    @Test
    fun validatesCloudflareAndRejectsQuickTunnels() {
        val ok = RouteValidator.validate(Route.Cloudflare("Push.Example.org")).getOrThrow()
        assertEquals("https://push.example.org", ok.publicUrl())

        assertTrue(RouteValidator.validate(Route.Cloudflare("random.trycloudflare.com")).isFailure)
        assertTrue(RouteValidator.validate(Route.Cloudflare("https://push.example.org")).isFailure)
    }

    @Test
    fun validatesHttpsOriginUrl() {
        val ok = RouteValidator.validate(Route.Url("https://push.example.org:8443/")).getOrThrow()
        assertEquals("https://push.example.org:8443", ok.publicUrl())

        val defaultPort = RouteValidator.validate(Route.Url("https://push.example.org:443/")).getOrThrow()
        assertEquals("https://push.example.org", defaultPort.publicUrl())

        for (bad in listOf(
            "http://push.example.org",
            "https://push.example.org/path",
            "https://user:pass@push.example.org",
            "https://push.example.org?x=1",
            "https://push.example.org:0",
            "https://Push.Example.org",
        )) {
            assertTrue("Expected failure for $bad", RouteValidator.validate(Route.Url(bad)).isFailure)
        }
    }
}
