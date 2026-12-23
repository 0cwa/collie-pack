package dev.collie.pack.ui

import dev.collie.pack.proto.EnrolledDevice
import dev.collie.pack.proto.PairingIntent
import dev.collie.pack.proto.PairingOfferSession

/** Chooses pairing messages the way the desktop page does. The words come from `desktop/ui/shared.js`. */
object PairingMessages {
    val SIGNAL_STOPPED get() = PackText.Pairing.signalStopped

    private val sameAs = mapOf(
        "queue_full" to "capacity_exceeded",
        "signal_protocol_error" to "signal_unavailable",
    ) + listOf(
        "epoch_conflict", "idempotency_conflict", "invalid_enrollment", "invalid_offer", "invalid_envelope",
        "invalid_json", "invalid_key", "unsupported_version", "unsupported_intent", "capability_required",
        "encryption_required",
    ).associateWith { "invalid_request" }

    /** Null for a code without a message. */
    fun errorText(code: String?): String? = PackText.PairingError[sameAs[code] ?: code]

    /** A request that arrived through Signal was rejected; the QR stays usable. */
    fun rejected(code: String?): String =
        "${PackText.Pairing.rejected} ${PackText.PairingRejected[code] ?: PackText.PairingRejected.other}"

    /** How the request reaches Pack. */
    fun routeHelp(session: PairingOfferSession): String = when {
        session.signalError == "bridge_unavailable" -> PackText.Pairing.bridgeUnavailable
        session.signalError != null -> PackText.Pairing.signalUnavailable
        session.transport == "signal" ->
            tr("Collie IM sends the pairing request through Signal, so the two phones don’t need to share a network.")
        else ->
            tr("Automatic delivery is unavailable. Use Share pairing request in Collie IM and paste the request below.")
    }

    /** True when the request has to be pasted by hand. */
    fun needsPaste(session: PairingOfferSession): Boolean = session.signalError != null || session.transport != "signal"

    /** A QR that stopped being usable without pairing. */
    fun ended(state: String, signalError: String?): String {
        val failed = signalError?.takeUnless { it in setOf("cancelled", "session_expired", "session_consumed") }
        val code = failed ?: when (state) {
            "expired" -> "session_expired"
            "cancelled", "canceled" -> "cancelled"
            "superseded" -> return tr("This QR was replaced by a newer one. Scan the current QR or create a new one.")
            else -> "invalid_session"
        }
        return errorText(code) ?: PackText.PairingError.invalidSession
    }

    fun paired(intent: PairingIntent, device: EnrolledDevice?): String {
        val result = if (intent == PairingIntent.ADD_RECEIVER) tr("Linked device paired.") else tr("Phone paired.")
        val detail = if (device?.mode in setOf("encrypted_v3", "encrypted_v4")) {
            "${PackText.Devices.encrypted} · ${device?.endpointOrigin ?: PackText.Devices.unknownServer}."
        } else {
            tr("Device details could not be verified yet. Check {authorized}.", "authorized" to PackText.Devices.authorized)
        }
        return "$result $detail"
    }
}
