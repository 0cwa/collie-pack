package dev.collie.pack.ui

import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.material3.AlertDialog
import androidx.compose.material3.Button
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableLongStateOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Modifier
import androidx.compose.ui.semantics.LiveRegionMode
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.liveRegion
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.input.KeyboardType
import androidx.compose.ui.unit.dp
import dev.collie.pack.proto.EnrolledDevice
import dev.collie.pack.proto.PairingIntent
import dev.collie.pack.proto.PairingOfferSession
import kotlinx.coroutines.delay

@Composable
fun DevicesScreen(
    state: PackUiState,
    onStartPairing: (PairingIntent) -> Unit,
    onCancelPairing: () -> Unit,
    onPairingRequestChange: (String) -> Unit,
    onSubmitPairingRequest: () -> Unit,
    onRevoke: (accountId: String?, receiverId: String) -> Unit,
    onCopyText: (label: String, text: String, sensitive: Boolean) -> Unit,
) = ScreenColumn {
    var revoking by remember { mutableStateOf<EnrolledDevice?>(null) }
    revoking?.let { device ->
        AlertDialog(
            onDismissRequest = { revoking = null },
            title = { Text("${PackText.Devices.revoke}?") },
            text = { Text("${deviceTitle(device)}: ${PackText.Devices.revokeNote}") },
            confirmButton = {
                TextButton(onClick = { revoking = null; onRevoke(device.accountId, device.receiverId!!) }) {
                    Text(PackText.Devices.revoke, color = MaterialTheme.colorScheme.error)
                }
            },
            dismissButton = { TextButton(onClick = { revoking = null }) { Text(tr("Cancel")) } },
        )
    }

    val session = state.activePairing
    if (session != null) {
        PairingCard(session, state, onCancelPairing, onPairingRequestChange, onSubmitPairingRequest, onCopyText)
    } else {
        Note(PackText.Devices.lede, Modifier.padding(horizontal = 4.dp))
        Button(
            onClick = { onStartPairing(PairingIntent.PAIR_BRIDGE) },
            enabled = state.daemonConnected && !state.pairingBusy,
            modifier = Modifier.fillMaxWidth().heightIn(min = 48.dp),
        ) { Text(if (state.pairingBusy) tr("Creating QR…") else PackText.Devices.addAccount) }
        if (state.hasActiveBridge) {
            SecondaryButton(
                text = PackText.Devices.addLinked,
                onClick = { onStartPairing(PairingIntent.ADD_RECEIVER) },
                enabled = !state.pairingBusy,
                modifier = Modifier.fillMaxWidth(),
            )
        }
        if (!state.daemonConnected) Note(tr("Start Pack on the Overview tab first."), Modifier.padding(horizontal = 4.dp))
    }

    SectionTitle(PackText.Devices.authorized)
    val devices = state.status?.devices.orEmpty()
    if (devices.isEmpty()) {
        SectionCard {
            Note(if (state.daemonConnected) tr("No devices yet.") else tr("Start Pack to see your devices."))
        }
    }
    devices.groupBy { it.accountId }.forEach { (_, rows) ->
        SectionCard(PaddingValues(0.dp)) {
            Column {
                rows.sortedByDescending { it.isPrimary == true }.forEachIndexed { index, device ->
                    if (index > 0) RowDivider()
                    DeviceRow(device, busy = state.revokingReceiverId == device.receiverId) { revoking = device }
                }
            }
        }
    }
    Gap()
}

@Composable
private fun PairingCard(
    session: PairingOfferSession,
    state: PackUiState,
    onCancel: () -> Unit,
    onRequestChange: (String) -> Unit,
    onSubmit: () -> Unit,
    onCopyText: (label: String, text: String, sensitive: Boolean) -> Unit,
) = SectionCard {
    val linked = session.intent == PairingIntent.ADD_RECEIVER
    Text(
        text = if (linked) PackText.Devices.addLinked else PackText.Devices.addAccount,
        style = MaterialTheme.typography.titleLarge,
    )
    Text(
        text = if (linked) tr("On the linked device, open Collie IM’s UnifiedPush settings and scan this QR.") else PackText.Pairing.steps,
        style = MaterialTheme.typography.bodyLarge,
    )
    QrCodeImage(session.payloadJson, tr("Single-use Collie IM pairing QR code"), Modifier.fillMaxWidth())
    Countdown(session.expiresAtEpochSeconds)
    state.pairingNotice?.let {
        Text(
            it,
            style = MaterialTheme.typography.bodyMedium,
            color = MaterialTheme.colorScheme.error,
            modifier = Modifier.semantics { liveRegion = LiveRegionMode.Polite },
        )
    }
    if (!linked) Note(PackText.Pairing.trust)
    Note(PairingMessages.routeHelp(session))
    RowDivider()
    Disclosure(PackText.Pairing.paste, startOpen = PairingMessages.needsPaste(session)) {
        Note(tr("Choose Share pairing request in Collie IM and paste the text here before this QR code expires."))
        Field(tr("Pairing request"), state.sealedRequestInput, onRequestChange, keyboard = KeyboardType.Ascii, lines = 3)
        SecondaryButton(
            text = PackText.Pairing.submit,
            onClick = onSubmit,
            enabled = state.daemonConnected && !state.pairingBusy && state.sealedRequestInput.isNotBlank(),
        )
    }
    SecondaryButton(PackText.Pairing.copy, { onCopyText(tr("Pairing offer"), session.offerJson, true) }, Modifier.fillMaxWidth())
    TextButton(onClick = onCancel, enabled = !state.pairingBusy, modifier = Modifier.fillMaxWidth().heightIn(min = 48.dp)) {
        Text(tr("Cancel"))
    }
}

@Composable
private fun Countdown(expiresAt: Long) {
    var left by remember(expiresAt) { mutableLongStateOf(expiresAt - System.currentTimeMillis() / 1000) }
    LaunchedEffect(expiresAt) {
        while (left > 0) {
            delay(1_000)
            left = expiresAt - System.currentTimeMillis() / 1000
        }
    }
    val seconds = left.coerceAtLeast(0)
    Note(if (seconds == 0L) tr("Expired") else tr("Single-use QR · Expires in {time}", "time" to "${seconds / 60}:${(seconds % 60).toString().padStart(2, '0')}"))
}

@Composable
private fun DeviceRow(device: EnrolledDevice, busy: Boolean, onRevoke: () -> Unit) {
    val title = deviceTitle(device)
    Column(Modifier.fillMaxWidth().padding(16.dp), verticalArrangement = Arrangement.spacedBy(2.dp)) {
        Text(title, style = MaterialTheme.typography.titleMedium)
        val role = when (device.isPrimary) {
            true -> PackText.Devices.primary
            false -> PackText.Devices.linked
            null -> null
        }.takeUnless { it == title }
        Text(listOfNotNull(role, deviceState(device)).joinToString(" · "), style = MaterialTheme.typography.bodyMedium)
        Note(encryptionText(device))
        Note(device.endpointOrigin ?: PackText.Devices.unknownServer)
        when (device.state) {
            "provider_rejected" -> Note(PackText.Devices.rejectedNote, Modifier.padding(top = 4.dp))
            "stale" -> Note(PackText.Devices.staleNote, Modifier.padding(top = 4.dp))
        }
        if (device.mode == "encrypted_v4" && device.active == true && device.accountId != null && device.receiverId != null) {
            SecondaryButton(
                text = if (busy) tr("Revoking…") else PackText.Devices.revoke,
                onClick = onRevoke,
                enabled = !busy,
                modifier = Modifier.padding(top = 8.dp).semantics { contentDescription = "${PackText.Devices.revoke}: $title" },
            )
        }
    }
}

internal fun deviceTitle(device: EnrolledDevice): String {
    if (device.mode == "molly_primary") return PackText.Devices.mollyPrimary
    return device.label?.trim()?.takeUnless { it.isEmpty() || it.equals("default", ignoreCase = true) } ?: when (device.isPrimary) {
        true -> PackText.Devices.primary
        false -> PackText.Devices.linked
        null -> PackText.Devices.unnamed
    }
}

internal fun deviceState(device: EnrolledDevice): String = when {
    device.state in setOf("revoked", "stale", "provider_rejected") -> PackText.DeviceState[device.state]!!
    device.active == true -> PackText.DeviceState.active
    device.active == false -> PackText.DeviceState.inactive
    else -> PackText.DeviceState.unknown
}

private fun encryptionText(device: EnrolledDevice): String = when {
    device.mode == "legacy_unkeyed" || device.mode == "molly_primary" -> PackText.Devices.legacy
    Regex("encrypted_v[1-4]").matches(device.mode) -> PackText.Devices.encrypted
    else -> PackText.Devices.unknownMode
}
