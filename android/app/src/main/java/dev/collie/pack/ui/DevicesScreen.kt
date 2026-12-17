package dev.collie.pack.ui

import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.verticalScroll
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.filled.AddLink
import androidx.compose.material.icons.filled.Close
import androidx.compose.material.icons.filled.ContentCopy
import androidx.compose.material.icons.filled.DeleteOutline
import androidx.compose.material.icons.filled.Devices
import androidx.compose.material.icons.filled.QrCode2
import androidx.compose.material3.AlertDialog
import androidx.compose.material3.Button
import androidx.compose.material3.ButtonDefaults
import androidx.compose.material3.Card
import androidx.compose.material3.CardDefaults
import androidx.compose.material3.HorizontalDivider
import androidx.compose.material3.Icon
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.OutlinedButton
import androidx.compose.material3.OutlinedTextField
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.unit.dp
import dev.collie.pack.proto.EnrolledDevice
import dev.collie.pack.proto.PairingIntent

@Composable
fun DevicesScreen(
    state: PackUiState,
    onStartPairing: (PairingIntent) -> Unit,
    onCancelPairing: () -> Unit,
    onSealedRequestChange: (String) -> Unit,
    onSubmitSealedRequest: () -> Unit,
    onRevokeReceiver: (accountId: String?, receiverId: String) -> Unit,
    onCopyText: (label: String, text: String, sensitive: Boolean) -> Unit,
) {
    var pendingRevoke by remember { mutableStateOf<EnrolledDevice?>(null) }

    pendingRevoke?.let { device ->
        val receiverId = device.receiverId
        if (receiverId != null) {
            AlertDialog(
                onDismissRequest = { pendingRevoke = null },
                title = { Text("Revoke Receiver?") },
                text = {
                    Text(
                        "Revoke ${device.label ?: receiverId}? This device will stop receiving push relays until paired again.",
                    )
                },
                confirmButton = {
                    TextButton(
                        onClick = {
                            pendingRevoke = null
                            onRevokeReceiver(device.accountId, receiverId)
                        },
                    ) {
                        Text("Revoke", color = MaterialTheme.colorScheme.error)
                    }
                },
                dismissButton = {
                    TextButton(onClick = { pendingRevoke = null }) {
                        Text("Cancel")
                    }
                },
            )
        }
    }

    Column(
        modifier = Modifier
            .fillMaxSize()
            .verticalScroll(rememberScrollState())
            .padding(16.dp),
        verticalArrangement = Arrangement.spacedBy(12.dp),
    ) {
        // Start Pairing Card
        Card(modifier = Modifier.fillMaxWidth()) {
            Column(
                modifier = Modifier.padding(16.dp),
                verticalArrangement = Arrangement.spacedBy(10.dp),
            ) {
                Text(
                    text = "Pair a Device",
                    style = MaterialTheme.typography.titleMedium,
                    fontWeight = FontWeight.SemiBold,
                )
                Text(
                    text = "Generate a single-use encrypted pairing QR code to scan with Collie IM, or paste a sealed pairing response below.",
                    style = MaterialTheme.typography.bodySmall,
                    color = MaterialTheme.colorScheme.onSurfaceVariant,
                )
                Row(
                    modifier = Modifier.fillMaxWidth(),
                    horizontalArrangement = Arrangement.spacedBy(8.dp),
                ) {
                    Button(
                        onClick = { onStartPairing(PairingIntent.PAIR_BRIDGE) },
                        enabled = state.daemonConnected && !state.pairingBusy,
                        modifier = Modifier.weight(1f),
                    ) {
                        Icon(Icons.Filled.QrCode2, contentDescription = null)
                        Spacer(Modifier.width(6.dp))
                        Text("Pair Bridge")
                    }
                    OutlinedButton(
                        onClick = { onStartPairing(PairingIntent.ADD_RECEIVER) },
                        enabled = state.daemonConnected && state.hasActiveBridge && !state.pairingBusy,
                        modifier = Modifier.weight(1f),
                    ) {
                        Icon(Icons.Filled.AddLink, contentDescription = null)
                        Spacer(Modifier.width(6.dp))
                        Text("Add Receiver")
                    }
                }
            }
        }

        // Active Pairing Session (QR + Sealed-text fallback)
        val session = state.activePairing
        if (session != null) {
            Card(
                modifier = Modifier.fillMaxWidth(),
                colors = CardDefaults.cardColors(containerColor = MaterialTheme.colorScheme.surface),
            ) {
                Column(
                    modifier = Modifier.padding(16.dp),
                    verticalArrangement = Arrangement.spacedBy(12.dp),
                    horizontalAlignment = Alignment.CenterHorizontally,
                ) {
                    Row(
                        modifier = Modifier.fillMaxWidth(),
                        verticalAlignment = Alignment.CenterVertically,
                        horizontalArrangement = Arrangement.SpaceBetween,
                    ) {
                        Column(modifier = Modifier.weight(1f)) {
                            Text(
                                text = if (session.intent == PairingIntent.ADD_RECEIVER) {
                                    "Add Receiver Session"
                                } else {
                                    "Bridge Pairing Session"
                                },
                                style = MaterialTheme.typography.titleMedium,
                                fontWeight = FontWeight.SemiBold,
                            )
                            Text(
                                text = "Status: ${state.pairingSessionStatus?.state ?: "waiting for scan"}",
                                style = MaterialTheme.typography.bodySmall,
                                color = MaterialTheme.colorScheme.onSurfaceVariant,
                            )
                        }
                        OutlinedButton(
                            onClick = onCancelPairing,
                            enabled = !state.pairingBusy,
                        ) {
                            Icon(Icons.Filled.Close, contentDescription = null)
                            Spacer(Modifier.width(4.dp))
                            Text("Cancel")
                        }
                    }

                    QrCodeImage(
                        content = session.payloadJson,
                        contentDescription = "Collie Pack pairing QR code",
                        modifier = Modifier
                            .fillMaxWidth(0.78f),
                    )

                    Row(
                        modifier = Modifier.fillMaxWidth(),
                        horizontalArrangement = Arrangement.SpaceBetween,
                        verticalAlignment = Alignment.CenterVertically,
                    ) {
                        Text(
                            text = "Session ${session.sessionId.take(8)}…",
                            style = MaterialTheme.typography.labelMedium,
                            fontFamily = FontFamily.Monospace,
                        )
                        OutlinedButton(
                            onClick = { onCopyText("Pairing offer JSON", session.offerJson, false) },
                        ) {
                            Icon(Icons.Filled.ContentCopy, contentDescription = null)
                            Spacer(Modifier.width(6.dp))
                            Text("Copy Offer Text")
                        }
                    }

                    state.pairingNotice?.let { notice ->
                        Text(
                            text = notice,
                            style = MaterialTheme.typography.bodySmall,
                            color = MaterialTheme.colorScheme.error,
                        )
                    }

                    HorizontalDivider()

                    Column(
                        modifier = Modifier.fillMaxWidth(),
                        verticalArrangement = Arrangement.spacedBy(8.dp),
                    ) {
                        Text(
                            text = "Sealed-Text Fallback",
                            style = MaterialTheme.typography.titleSmall,
                            fontWeight = FontWeight.SemiBold,
                        )
                        Text(
                            text = PairingMessages.routeHelp(session),
                            style = MaterialTheme.typography.bodySmall,
                            color = MaterialTheme.colorScheme.onSurfaceVariant,
                        )
                        OutlinedTextField(
                            value = state.sealedRequestInput,
                            onValueChange = onSealedRequestChange,
                            label = { Text("Sealed pairing request") },
                            minLines = 3,
                            maxLines = 5,
                            modifier = Modifier.fillMaxWidth(),
                        )
                        Button(
                            onClick = onSubmitSealedRequest,
                            enabled = state.daemonConnected && !state.pairingBusy && state.sealedRequestInput.isNotBlank(),
                            modifier = Modifier.fillMaxWidth(),
                        ) {
                            Text("Submit Sealed Request")
                        }
                    }
                }
            }
        }

        // Paired Devices / Receivers List
        Card(modifier = Modifier.fillMaxWidth()) {
            Column(
                modifier = Modifier.padding(16.dp),
                verticalArrangement = Arrangement.spacedBy(10.dp),
            ) {
                Row(verticalAlignment = Alignment.CenterVertically) {
                    Icon(Icons.Filled.Devices, contentDescription = null)
                    Spacer(Modifier.width(8.dp))
                    Text(
                        text = "Paired Devices & Receivers",
                        style = MaterialTheme.typography.titleMedium,
                        fontWeight = FontWeight.SemiBold,
                    )
                }

                val devices = state.status?.devices.orEmpty()
                if (devices.isEmpty()) {
                    Text(
                        text = if (state.daemonConnected) {
                            "No paired devices yet. Tap Pair Bridge above to enroll your primary Collie IM phone."
                        } else {
                            "Start hosting to view paired devices."
                        },
                        style = MaterialTheme.typography.bodySmall,
                        color = MaterialTheme.colorScheme.onSurfaceVariant,
                    )
                } else {
                    devices.forEachIndexed { idx, device ->
                        if (idx > 0) HorizontalDivider()
                        DeviceRow(
                            device = device,
                            revoking = device.receiverId != null && state.revokingReceiverId == device.receiverId,
                            onRevokeClick = { pendingRevoke = device },
                        )
                    }
                }
            }
        }

        Spacer(Modifier.height(8.dp))
    }
}

@Composable
private fun DeviceRow(
    device: EnrolledDevice,
    revoking: Boolean,
    onRevokeClick: () -> Unit,
) {
    Column(
        modifier = Modifier
            .fillMaxWidth()
            .padding(vertical = 4.dp),
        verticalArrangement = Arrangement.spacedBy(4.dp),
    ) {
        Row(
            modifier = Modifier.fillMaxWidth(),
            verticalAlignment = Alignment.CenterVertically,
            horizontalArrangement = Arrangement.SpaceBetween,
        ) {
            Column(modifier = Modifier.weight(1f)) {
                Text(
                    text = device.label ?: device.receiverId?.take(12) ?: "Bridge device #${device.deviceId ?: "?"}",
                    style = MaterialTheme.typography.bodyLarge,
                    fontWeight = FontWeight.Medium,
                )
                Text(
                    text = "Mode: ${device.mode} • State: ${device.state ?: if (device.active == true) "active" else "inactive"}",
                    style = MaterialTheme.typography.bodySmall,
                    color = MaterialTheme.colorScheme.onSurfaceVariant,
                )
                device.endpointOrigin?.let { origin ->
                    Text(
                        text = "Push origin: $origin",
                        style = MaterialTheme.typography.labelSmall,
                        fontFamily = FontFamily.Monospace,
                        color = MaterialTheme.colorScheme.onSurfaceVariant,
                    )
                }
            }
            if (device.receiverId != null) {
                OutlinedButton(
                    onClick = onRevokeClick,
                    enabled = !revoking,
                    colors = ButtonDefaults.outlinedButtonColors(
                        contentColor = MaterialTheme.colorScheme.error,
                    ),
                ) {
                    Icon(Icons.Filled.DeleteOutline, contentDescription = null)
                    Spacer(Modifier.width(4.dp))
                    Text(if (revoking) "Revoking…" else "Revoke")
                }
            }
        }
    }
}
