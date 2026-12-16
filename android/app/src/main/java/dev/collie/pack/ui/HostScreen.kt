package dev.collie.pack.ui

import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.ExperimentalLayoutApi
import androidx.compose.foundation.layout.FlowRow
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
import androidx.compose.material.icons.filled.BatteryAlert
import androidx.compose.material.icons.filled.CheckCircle
import androidx.compose.material.icons.filled.ErrorOutline
import androidx.compose.material.icons.filled.Info
import androidx.compose.material.icons.filled.NotificationsOff
import androidx.compose.material.icons.filled.PlayArrow
import androidx.compose.material.icons.filled.Power
import androidx.compose.material.icons.filled.Security
import androidx.compose.material.icons.filled.Stop
import androidx.compose.material3.AssistChip
import androidx.compose.material3.AssistChipDefaults
import androidx.compose.material3.Button
import androidx.compose.material3.ButtonDefaults
import androidx.compose.material3.Card
import androidx.compose.material3.CardDefaults
import androidx.compose.material3.HorizontalDivider
import androidx.compose.material3.Icon
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.OutlinedButton
import androidx.compose.material3.Switch
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.unit.dp
import dev.collie.pack.BuildConfig
import dev.collie.pack.proto.SidecarStatus

@OptIn(ExperimentalLayoutApi::class)
@Composable
fun HostScreen(
    state: PackUiState,
    onStartHosting: () -> Unit,
    onStopHosting: () -> Unit,
    onToggleKeepAwake: (Boolean) -> Unit,
    onToggleTrustUserCAs: (Boolean) -> Unit,
    onToggleRelay: (Boolean) -> Unit,
    onRequestBatteryExemption: () -> Unit,
    onRequestNotifications: () -> Unit,
) {
    Column(
        modifier = Modifier
            .fillMaxSize()
            .verticalScroll(rememberScrollState())
            .padding(16.dp),
        verticalArrangement = Arrangement.spacedBy(12.dp),
    ) {
        // Primary Start / Stop hosting card
        Card(
            modifier = Modifier.fillMaxWidth(),
            colors = CardDefaults.cardColors(
                containerColor = if (state.daemonConnected) {
                    MaterialTheme.colorScheme.secondaryContainer
                } else {
                    MaterialTheme.colorScheme.surfaceVariant
                },
            ),
        ) {
            Column(
                modifier = Modifier.padding(16.dp),
                verticalArrangement = Arrangement.spacedBy(12.dp),
            ) {
                Row(
                    modifier = Modifier.fillMaxWidth(),
                    verticalAlignment = Alignment.CenterVertically,
                    horizontalArrangement = Arrangement.SpaceBetween,
                ) {
                    Column(modifier = Modifier.weight(1f)) {
                        Text(
                            text = when {
                                state.daemonConnected -> "Hosting Active"
                                state.hostingRequested -> "Starting Host…"
                                else -> "Hosting Stopped"
                            },
                            style = MaterialTheme.typography.titleLarge,
                            fontWeight = FontWeight.SemiBold,
                        )
                        Text(
                            text = when {
                                state.daemonConnected -> "Supervisor PID ${state.status?.supervisorPid ?: "—"} running in :host"
                                state.hostingRequested -> "Waiting for pack-headless daemon socket"
                                else -> "Tap Start Hosting to run encrypted push sidecars on this spare phone."
                            },
                            style = MaterialTheme.typography.bodySmall,
                            color = MaterialTheme.colorScheme.onSurfaceVariant,
                        )
                    }
                    Icon(
                        imageVector = if (state.daemonConnected) Icons.Filled.CheckCircle else Icons.Filled.Power,
                        contentDescription = null,
                        tint = if (state.daemonConnected) {
                            MaterialTheme.colorScheme.secondary
                        } else {
                            MaterialTheme.colorScheme.onSurfaceVariant
                        },
                    )
                }

                if (state.hostingRequested || state.daemonConnected) {
                    Button(
                        onClick = onStopHosting,
                        modifier = Modifier.fillMaxWidth(),
                        colors = ButtonDefaults.buttonColors(
                            containerColor = MaterialTheme.colorScheme.error,
                            contentColor = MaterialTheme.colorScheme.onError,
                        ),
                    ) {
                        Icon(Icons.Filled.Stop, contentDescription = null)
                        Spacer(Modifier.width(8.dp))
                        Text("Stop Hosting")
                    }
                } else {
                    Button(
                        onClick = onStartHosting,
                        modifier = Modifier.fillMaxWidth(),
                    ) {
                        Icon(Icons.Filled.PlayArrow, contentDescription = null)
                        Spacer(Modifier.width(8.dp))
                        Text("Start Hosting")
                    }
                }
            }
        }

        // Live status pills card
        Card(modifier = Modifier.fillMaxWidth()) {
            Column(
                modifier = Modifier.padding(16.dp),
                verticalArrangement = Arrangement.spacedBy(10.dp),
            ) {
                Text(
                    text = "Live Service Status",
                    style = MaterialTheme.typography.titleMedium,
                    fontWeight = FontWeight.SemiBold,
                )
                FlowRow(
                    horizontalArrangement = Arrangement.spacedBy(8.dp),
                    verticalArrangement = Arrangement.spacedBy(8.dp),
                ) {
                    StatusPill(
                        label = "Pack daemon",
                        value = if (state.daemonConnected) "running" else "stopped",
                        healthy = state.daemonConnected,
                    )
                    StatusPill(
                        label = "CollieSocket",
                        value = formatSidecar(state.status?.colliesocket),
                        healthy = state.status?.colliesocket?.state == "running",
                    )
                    val publicProvider = state.status?.remote?.provider
                    StatusPill(
                        label = "Whistle",
                        value = if (publicProvider != null) formatSidecar(publicProvider) else "off (public ntfy)",
                        healthy = publicProvider?.state == "running",
                    )
                    val tunnel = state.status?.remote?.tunnel
                    StatusPill(
                        label = "Tunnel",
                        value = if (tunnel != null) formatSidecar(tunnel) else if (state.status?.remote != null) "external" else "none",
                        healthy = tunnel?.state == "running" || (tunnel == null && state.status?.remote?.active == true),
                    )
                }

                val remote = state.status?.remote
                if (remote != null) {
                    HorizontalDivider()
                    Text(
                        text = "Public URL: ${remote.publicUrl}",
                        style = MaterialTheme.typography.bodyMedium,
                        fontWeight = FontWeight.Medium,
                    )
                    Row(
                        verticalAlignment = Alignment.CenterVertically,
                        horizontalArrangement = Arrangement.spacedBy(6.dp),
                    ) {
                        Icon(
                            imageVector = Icons.Filled.Security,
                            contentDescription = null,
                            tint = MaterialTheme.colorScheme.primary,
                        )
                        Text(
                            text = "TLS ends at: ${remote.tlsEnds} (push payloads stay E2EE)",
                            style = MaterialTheme.typography.bodySmall,
                            color = MaterialTheme.colorScheme.onSurfaceVariant,
                        )
                    }
                    if (!remote.active && !remote.startError.isNullOrBlank()) {
                        Text(
                            text = "Route error: ${remote.startError}",
                            style = MaterialTheme.typography.bodySmall,
                            color = MaterialTheme.colorScheme.error,
                        )
                    }
                }

                val status = state.status
                if (status != null && status.enrolled) {
                    HorizontalDivider()
                    Row(
                        modifier = Modifier.fillMaxWidth(),
                        verticalAlignment = Alignment.CenterVertically,
                        horizontalArrangement = Arrangement.SpaceBetween,
                    ) {
                        Column(modifier = Modifier.weight(1f)) {
                            Text("Relay forwarding", style = MaterialTheme.typography.bodyMedium)
                            Text(
                                text = "${status.devices.size} paired receiver(s)",
                                style = MaterialTheme.typography.bodySmall,
                                color = MaterialTheme.colorScheme.onSurfaceVariant,
                            )
                        }
                        Switch(
                            checked = status.relayEnabled,
                            onCheckedChange = onToggleRelay,
                        )
                    }
                }
            }
        }

        // Battery optimization exemption card
        if (!state.ignoringBatteryOptimizations) {
            Card(
                modifier = Modifier.fillMaxWidth(),
                colors = CardDefaults.cardColors(
                    containerColor = MaterialTheme.colorScheme.tertiaryContainer,
                ),
            ) {
                Column(
                    modifier = Modifier.padding(16.dp),
                    verticalArrangement = Arrangement.spacedBy(8.dp),
                ) {
                    Row(verticalAlignment = Alignment.CenterVertically) {
                        Icon(
                            imageVector = Icons.Filled.BatteryAlert,
                            contentDescription = null,
                            tint = MaterialTheme.colorScheme.onTertiaryContainer,
                        )
                        Spacer(Modifier.width(8.dp))
                        Text(
                            text = "Disable Battery Optimization",
                            style = MaterialTheme.typography.titleSmall,
                            fontWeight = FontWeight.SemiBold,
                            color = MaterialTheme.colorScheme.onTertiaryContainer,
                        )
                    }
                    Text(
                        text = "Android Doze can pause background sockets unless Collie Pack is exempt from battery optimizations.",
                        style = MaterialTheme.typography.bodySmall,
                        color = MaterialTheme.colorScheme.onTertiaryContainer,
                    )
                    OutlinedButton(onClick = onRequestBatteryExemption) {
                        Text("Allow unrestricted background")
                    }
                }
            }
        }

        // Notification permission card
        if (!state.notificationsGranted) {
            Card(
                modifier = Modifier.fillMaxWidth(),
                colors = CardDefaults.cardColors(
                    containerColor = MaterialTheme.colorScheme.errorContainer,
                ),
            ) {
                Column(
                    modifier = Modifier.padding(16.dp),
                    verticalArrangement = Arrangement.spacedBy(8.dp),
                ) {
                    Row(verticalAlignment = Alignment.CenterVertically) {
                        Icon(
                            imageVector = Icons.Filled.NotificationsOff,
                            contentDescription = null,
                            tint = MaterialTheme.colorScheme.onErrorContainer,
                        )
                        Spacer(Modifier.width(8.dp))
                        Text(
                            text = "Notification Permission Recommended",
                            style = MaterialTheme.typography.titleSmall,
                            fontWeight = FontWeight.SemiBold,
                            color = MaterialTheme.colorScheme.onErrorContainer,
                        )
                    }
                    Text(
                        text = "Hosting still works without notifications, but granting notification permission lets you see live relay status and stop hosting from the shade.",
                        style = MaterialTheme.typography.bodySmall,
                        color = MaterialTheme.colorScheme.onErrorContainer,
                    )
                    OutlinedButton(onClick = onRequestNotifications) {
                        Text("Grant Notification Permission")
                    }
                }
            }
        }

        // Host options card (Keep awake + debug CA toggle)
        Card(modifier = Modifier.fillMaxWidth()) {
            Column(
                modifier = Modifier.padding(16.dp),
                verticalArrangement = Arrangement.spacedBy(8.dp),
            ) {
                Text(
                    text = "Spare-Phone Host Settings",
                    style = MaterialTheme.typography.titleMedium,
                    fontWeight = FontWeight.SemiBold,
                )
                Row(
                    modifier = Modifier.fillMaxWidth(),
                    verticalAlignment = Alignment.CenterVertically,
                    horizontalArrangement = Arrangement.SpaceBetween,
                ) {
                    Column(modifier = Modifier.weight(1f)) {
                        Text("Keep CPU awake while hosting", style = MaterialTheme.typography.bodyMedium)
                        Text(
                            text = "Holds a PARTIAL_WAKE_LOCK while active so tunnels and push connections stay responsive.",
                            style = MaterialTheme.typography.bodySmall,
                            color = MaterialTheme.colorScheme.onSurfaceVariant,
                        )
                    }
                    Switch(
                        checked = state.keepAwake,
                        onCheckedChange = onToggleKeepAwake,
                    )
                }

                if (BuildConfig.DEBUG) {
                    HorizontalDivider()
                    Row(
                        modifier = Modifier.fillMaxWidth(),
                        verticalAlignment = Alignment.CenterVertically,
                        horizontalArrangement = Arrangement.SpaceBetween,
                    ) {
                        Column(modifier = Modifier.weight(1f)) {
                            Text("Trust user-installed CAs (Debug)", style = MaterialTheme.typography.bodyMedium)
                            Text(
                                text = "Includes Android user CA store in SSL_CERT_FILE for local sish/test relays.",
                                style = MaterialTheme.typography.bodySmall,
                                color = MaterialTheme.colorScheme.onSurfaceVariant,
                            )
                        }
                        Switch(
                            checked = state.trustUserCAs,
                            onCheckedChange = onToggleTrustUserCAs,
                        )
                    }
                }
            }
        }

        // Charger & reboot-unlock info card
        Card(
            modifier = Modifier.fillMaxWidth(),
            colors = CardDefaults.cardColors(containerColor = MaterialTheme.colorScheme.surfaceVariant),
        ) {
            Row(
                modifier = Modifier.padding(16.dp),
                horizontalArrangement = Arrangement.spacedBy(12.dp),
                verticalAlignment = Alignment.Top,
            ) {
                Icon(
                    imageVector = Icons.Filled.Info,
                    contentDescription = null,
                    tint = MaterialTheme.colorScheme.primary,
                )
                Column(verticalArrangement = Arrangement.spacedBy(4.dp)) {
                    Text(
                        text = "Charger & Reboot Tip",
                        style = MaterialTheme.typography.titleSmall,
                        fontWeight = FontWeight.SemiBold,
                    )
                    Text(
                        text = "Keep this spare phone plugged into power on reliable Wi-Fi. After a reboot, unlock the screen once so Android can automatically resume Collie Pack hosting.",
                        style = MaterialTheme.typography.bodySmall,
                        color = MaterialTheme.colorScheme.onSurfaceVariant,
                    )
                }
            }
        }

        Spacer(Modifier.height(8.dp))
    }
}

@Composable
private fun StatusPill(label: String, value: String, healthy: Boolean) {
    AssistChip(
        onClick = {},
        label = { Text("$label: $value") },
        leadingIcon = {
            Icon(
                imageVector = if (healthy) Icons.Filled.CheckCircle else Icons.Filled.ErrorOutline,
                contentDescription = null,
                tint = if (healthy) MaterialTheme.colorScheme.secondary else MaterialTheme.colorScheme.onSurfaceVariant,
            )
        },
        colors = AssistChipDefaults.assistChipColors(
            containerColor = if (healthy) {
                MaterialTheme.colorScheme.secondaryContainer
            } else {
                MaterialTheme.colorScheme.surfaceVariant
            },
        ),
    )
}

private fun formatSidecar(status: SidecarStatus?): String {
    if (status == null) return "stopped"
    return when {
        status.state == "running" && status.responding -> "running"
        status.state == "running" -> "starting"
        else -> status.state
    }
}
