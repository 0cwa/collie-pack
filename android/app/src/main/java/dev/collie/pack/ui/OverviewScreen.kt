package dev.collie.pack.ui

import androidx.compose.foundation.Image
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.size
import androidx.compose.material3.Button
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.res.painterResource
import androidx.compose.ui.semantics.LiveRegionMode
import androidx.compose.ui.semantics.liveRegion
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.unit.dp
import dev.collie.pack.BuildConfig
import dev.collie.pack.R
import dev.collie.pack.proto.PhoneProvider
import dev.collie.pack.proto.SidecarStatus

@Composable
fun OverviewScreen(
    state: PackUiState,
    onStartHosting: () -> Unit,
    onStopHosting: () -> Unit,
    onToggleKeepAwake: (Boolean) -> Unit,
    onToggleTrustUserCAs: (Boolean) -> Unit,
    onToggleNotifications: (Boolean) -> Unit,
    onRequestBatteryExemption: () -> Unit,
    onRequestNotifications: () -> Unit,
    onOpenDevices: () -> Unit,
    onOpenAccess: () -> Unit,
) = ScreenColumn {
    val status = state.status
    val on = state.hostingRequested || state.daemonConnected

    SectionCard(PaddingValues(20.dp)) {
        Row(verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(16.dp)) {
            Image(painterResource(R.drawable.collie_icon), contentDescription = null, modifier = Modifier.size(56.dp))
            Column(Modifier.weight(1f).semantics { liveRegion = LiveRegionMode.Polite }) {
                Text(
                    text = when {
                        state.daemonConnected -> tr("Pack is running")
                        on -> tr("Starting…")
                        else -> tr("Pack is off")
                    },
                    style = MaterialTheme.typography.headlineSmall,
                )
                Note(
                    when {
                        state.daemonConnected -> tr("This phone asks the push server to notify your devices.")
                        on -> tr("This can take a few seconds.")
                        else -> PackText.Home.purpose
                    },
                )
            }
        }
        if (on) {
            SecondaryButton(tr("Stop"), onStopHosting, Modifier.fillMaxWidth())
        } else {
            Button(onClick = onStartHosting, modifier = Modifier.fillMaxWidth().heightIn(min = 48.dp)) { Text(tr("Start")) }
        }
        if (status != null && status.devicesVerified && status.devices.none { it.active == true }) {
            RowDivider()
            Text(tr("Next, add your Signal account to get notifications."), style = MaterialTheme.typography.bodyLarge)
            Button(onClick = onOpenDevices, modifier = Modifier.fillMaxWidth().heightIn(min = 48.dp)) {
                Text(PackText.Devices.addAccount)
            }
        }
    }

    if (!state.ignoringBatteryOptimizations || !state.notificationsGranted) {
        SectionTitle(tr("Keep Pack running"))
        SectionCard {
            if (!state.ignoringBatteryOptimizations) {
                Text(tr("Android may pause Pack to save battery. Notifications then arrive late."), style = MaterialTheme.typography.bodyLarge)
                SecondaryButton(tr("Allow background use"), onRequestBatteryExemption)
            }
            if (!state.ignoringBatteryOptimizations && !state.notificationsGranted) RowDivider()
            if (!state.notificationsGranted) {
                Text(tr("Let Pack show a notification while it runs, so you can see if it stops."), style = MaterialTheme.typography.bodyLarge)
                SecondaryButton(tr("Allow notifications"), onRequestNotifications)
            }
        }
    }

    SectionTitle(tr("Services"))
    SectionCard(PaddingValues(0.dp)) {
        Column {
            val (socketText, socketHealth) = sidecarState(
                status?.colliesocket,
                paused = status?.enrolled == true && !status.relayEnabled,
            )
            StatusRow("CollieSocket", socketText, socketHealth, onOpenDevices)
            RowDivider()
            val remote = status?.remote
            StatusRow(
                title = "Collie Whistle",
                state = when {
                    remote == null -> tr("Off. No public server on this phone.")
                    !remote.startError.isNullOrBlank() -> remote.startError
                    else -> "${sidecarText(remote.provider)} · ${remote.publicUrl}"
                },
                health = when {
                    remote == null -> Health.OFF
                    !remote.startError.isNullOrBlank() -> Health.BAD
                    else -> sidecarHealth(remote.provider)
                },
                onClick = onOpenAccess,
            )
            RowDivider()
            val provider = status?.phoneProvider
            StatusRow(
                title = tr("Phone push server"),
                state = if (provider == null) tr("Pack is off") else PackText.Provider[provider.wire] ?: PackText.Provider.unverified,
                health = when (provider) {
                    PhoneProvider.THIS_COMPUTER -> Health.GOOD
                    PhoneProvider.DIFFERENT_ORIGIN, PhoneProvider.PUBLIC_UNAVAILABLE -> Health.BAD
                    PhoneProvider.EXTERNAL -> Health.GOOD
                    PhoneProvider.NO_ACTIVE_DEVICE, PhoneProvider.UNVERIFIED -> Health.WAITING
                    null -> Health.OFF
                },
                onClick = onOpenAccess,
            )
        }
    }

    SectionTitle(tr("Settings"))
    SectionCard(PaddingValues(0.dp)) {
        Column {
            if (status?.enrolled == true) {
                SwitchRow(
                    title = tr("Send notifications"),
                    note = tr("Turn off to pause notifications for every device."),
                    checked = status.relayEnabled,
                    onChange = onToggleNotifications,
                )
                RowDivider()
            }
            SwitchRow(
                title = tr("Keep this phone awake"),
                note = tr("More reliable, but uses more battery. Keep the phone plugged in."),
                checked = state.keepAwake,
                onChange = onToggleKeepAwake,
            )
            if (BuildConfig.DEBUG) {
                RowDivider()
                SwitchRow(
                    title = tr("Trust certificates added by the user"),
                    note = tr("Test builds only."),
                    checked = state.trustUserCAs,
                    onChange = onToggleTrustUserCAs,
                )
            }
        }
    }

    SectionCard(PaddingValues(horizontal = 16.dp, vertical = 4.dp)) {
        Column {
            Disclosure(tr("After a restart")) {
                Note(tr("Unlock this phone once after it restarts. Pack then starts again by itself."))
            }
            RowDivider()
            Disclosure(tr("How push privacy works")) { Note(PackText.Home.privacy) }
        }
    }
    Gap()
}

/** The same states and words as sidecarText in desktop/ui/app.js. */
internal fun sidecarState(status: SidecarStatus?, paused: Boolean = false): Pair<String, Health> = when {
    paused -> PackText.Service.paused to Health.OFF
    status == null || status.state == "stopped" -> PackText.Service.stopped to Health.OFF
    status.state == "not-enrolled" -> PackText.Service.notEnrolled to Health.WAITING
    status.state == "running" && status.responding -> PackText.Service.running to Health.GOOD
    status.state == "running" -> PackText.Service.starting to Health.WAITING
    !status.lastExit.isNullOrBlank() && status.lastExit != "stopped" -> PackText.Service.restarting to Health.BAD
    else -> PackText.Service.starting to Health.WAITING
}

internal fun sidecarText(status: SidecarStatus?): String = sidecarState(status).first

internal fun sidecarHealth(status: SidecarStatus?): Health = sidecarState(status).second
