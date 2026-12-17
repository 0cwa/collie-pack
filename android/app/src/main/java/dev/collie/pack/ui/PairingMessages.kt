package dev.collie.pack.ui

import dev.collie.pack.proto.EnrolledDevice
import dev.collie.pack.proto.PairingIntent
import dev.collie.pack.proto.PairingOfferSession

/** Plain-language pairing messages, matching the desktop Devices view (`desktop/ui/app.js`). */
object PairingMessages {
    const val SIGNAL_STOPPED =
        "Signal delivery stopped. This QR still works with Share pairing request until it expires."

    /** Null for a code the desktop view has no message for. */
    fun errorText(code: String?): String? = when (code) {
        "session_expired" -> "This QR expired. Create a new QR and scan it in Collie IM."
        "invalid_session" ->
            "This QR is no longer active—it may have been cancelled or replaced. Create a new QR and scan it in Collie IM."
        "session_consumed" -> "This QR was already used. Check Paired Devices & Receivers before pairing again."
        "input_too_large" ->
            "That text is too large to be a pairing request. Copy only the text from Share pairing request in Collie IM."
        "invalid_endpoint" ->
            "CollieSocket rejected the phone’s push server address. Check that your distributor uses an allowed HTTPS push server, then scan a new QR."
        "capacity_exceeded", "queue_full" ->
            "CollieSocket could not accept another pairing request right now. Wait a moment and try again with a new QR."
        "state_unavailable" ->
            "CollieSocket was not ready to finish pairing. Check that background services are running, then try again with a new QR."
        "signal_unavailable", "signal_protocol_error" ->
            "Pack could not reach Signal to receive the pairing request. Create a new QR, or use Share pairing request in Collie IM and paste it here."
        "bridge_unavailable" ->
            "The CollieSocket relay isn’t running, so a linked device can’t send its request through Signal. Start the relay, or use Share pairing request in Collie IM and paste it here."
        "cancelled" -> "This QR was cancelled. Create a new QR when you’re ready to pair."
        "not_found" -> "No active encrypted Signal account is available for a linked device."
        "epoch_conflict", "idempotency_conflict", "invalid_enrollment", "invalid_offer", "invalid_request",
        "invalid_envelope", "invalid_json", "invalid_key", "unsupported_version", "unsupported_intent",
        "capability_required", "encryption_required",
        -> "CollieSocket rejected this pairing request. Create a new QR, scan it in Collie IM, and try again."
        else -> null
    }

    /** A request that arrived through Signal was rejected; the QR stays usable. */
    fun rejected(code: String?): String {
        val fix = when (code) {
            "invalid_endpoint" ->
                "CollieSocket rejected the phone’s push server address. Check that your distributor uses an allowed HTTPS push server, then scan the QR again."
            "input_too_large" -> "The request was too large to be a pairing request. Scan the QR again in Collie IM."
            "invalid_session" -> "It was for a different or older QR. Scan the QR shown here in Collie IM."
            else -> "Scan the QR again in Collie IM, or use Share pairing request and paste it below."
        }
        return "CollieSocket rejected a pairing request that arrived through Signal. This QR is still active. $fix"
    }

    /** How the request reaches Pack, shown above the Paste field. */
    fun routeHelp(session: PairingOfferSession): String = when {
        session.signalError == "bridge_unavailable" ->
            "The CollieSocket relay isn’t running, so the linked device can’t send its request through Signal. Use Share pairing request in Collie IM and paste the request below."
        session.signalError != null ->
            "Pack could not reach Signal, so Collie IM can’t send the request automatically. Use Share pairing request in Collie IM and paste the request below."
        session.transport == "signal" ->
            "Collie IM sends the pairing request through Signal, so your Collie IM phone and this one don’t need to share a network. If Collie IM can’t send it, use Share pairing request in Collie IM and paste it below."
        else ->
            "Automatic delivery is unavailable. Use Share pairing request in Collie IM and paste the request below."
    }

    /** A QR that stopped being usable without pairing. */
    fun ended(state: String, signalError: String?): String {
        val failed = signalError?.takeUnless { it in setOf("cancelled", "session_expired", "session_consumed") }
        val code = failed ?: when (state) {
            "expired" -> "session_expired"
            "cancelled", "canceled" -> "cancelled"
            "superseded" -> return "This QR was replaced by a newer one. Scan the current QR or create a new one."
            else -> "invalid_session"
        }
        return errorText(code) ?: errorText("invalid_session").orEmpty()
    }

    fun paired(intent: PairingIntent, device: EnrolledDevice?): String {
        val result = if (intent == PairingIntent.ADD_RECEIVER) "Linked device paired." else "Phone paired."
        val detail = if (device?.mode in setOf("encrypted_v3", "encrypted_v4")) {
            "Encrypted CollieSocket · ${device?.endpointOrigin ?: "Push server unverified"}."
        } else {
            "Device details could not be verified yet—check Paired Devices & Receivers below."
        }
        return "$result $detail"
    }
}
