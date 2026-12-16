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
import androidx.compose.foundation.text.KeyboardOptions
import androidx.compose.foundation.verticalScroll
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.filled.CheckCircle
import androidx.compose.material.icons.filled.ContentCopy
import androidx.compose.material.icons.filled.ErrorOutline
import androidx.compose.material.icons.filled.Key
import androidx.compose.material.icons.filled.NetworkCheck
import androidx.compose.material.icons.filled.Security
import androidx.compose.material.icons.filled.Visibility
import androidx.compose.material.icons.filled.VisibilityOff
import androidx.compose.material3.Button
import androidx.compose.material3.Card
import androidx.compose.material3.CardDefaults
import androidx.compose.material3.CircularProgressIndicator
import androidx.compose.material3.HorizontalDivider
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.OutlinedButton
import androidx.compose.material3.OutlinedTextField
import androidx.compose.material3.RadioButton
import androidx.compose.material3.SegmentedButton
import androidx.compose.material3.SegmentedButtonDefaults
import androidx.compose.material3.SingleChoiceSegmentedButtonRow
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.input.KeyboardType
import androidx.compose.ui.text.input.PasswordVisualTransformation
import androidx.compose.ui.text.input.VisualTransformation
import androidx.compose.ui.unit.dp
import dev.collie.pack.proto.EndpointPolicy
import dev.collie.pack.proto.RouteValidator

@Composable
fun RouteScreen(
    state: PackUiState,
    onSelectOption: (RouteOption) -> Unit,
    onTunsUserChange: (String) -> Unit,
    onTunsNameChange: (String) -> Unit,
    onSishHostChange: (String) -> Unit,
    onSishPortChange: (String) -> Unit,
    onSishUserChange: (String) -> Unit,
    onSishDomainChange: (String) -> Unit,
    onSishSubdomainChange: (String) -> Unit,
    onSishHostKeyChange: (String) -> Unit,
    onCloudflareHostnameChange: (String) -> Unit,
    onCloudflareTokenChange: (String) -> Unit,
    onOwnUrlChange: (String) -> Unit,
    onSaveRoute: () -> Unit,
    onCheckRoute: () -> Unit,
    onFetchSshKey: () -> Unit,
    onFetchCredentials: () -> Unit,
    onSetEndpointPolicy: (EndpointPolicy) -> Unit,
    onCopyText: (label: String, text: String, sensitive: Boolean) -> Unit,
) {
    var showPassword by remember { mutableStateOf(false) }

    Column(
        modifier = Modifier
            .fillMaxSize()
            .verticalScroll(rememberScrollState())
            .padding(16.dp),
        verticalArrangement = Arrangement.spacedBy(12.dp),
    ) {
        if (!state.daemonConnected) {
            Card(
                modifier = Modifier.fillMaxWidth(),
                colors = CardDefaults.cardColors(containerColor = MaterialTheme.colorScheme.surfaceVariant),
            ) {
                Text(
                    text = "Start hosting on the Host tab before applying or checking routes.",
                    style = MaterialTheme.typography.bodyMedium,
                    modifier = Modifier.padding(16.dp),
                )
            }
        }

        // Provider & tunnel selector
        Card(modifier = Modifier.fillMaxWidth()) {
            Column(
                modifier = Modifier.padding(16.dp),
                verticalArrangement = Arrangement.spacedBy(8.dp),
            ) {
                Text(
                    text = "Push Provider & Tunnel Route",
                    style = MaterialTheme.typography.titleMedium,
                    fontWeight = FontWeight.SemiBold,
                )
                RouteOption.entries.forEach { option ->
                    Row(
                        modifier = Modifier.fillMaxWidth(),
                        verticalAlignment = Alignment.CenterVertically,
                    ) {
                        RadioButton(
                            selected = state.routeOption == option,
                            onClick = { onSelectOption(option) },
                        )
                        Column(modifier = Modifier.weight(1f)) {
                            Text(option.label, style = MaterialTheme.typography.bodyLarge)
                            Text(
                                text = option.subtitle,
                                style = MaterialTheme.typography.bodySmall,
                                color = MaterialTheme.colorScheme.onSurfaceVariant,
                            )
                        }
                    }
                }
            }
        }

        // TLS termination notice
        Card(
            modifier = Modifier.fillMaxWidth(),
            colors = CardDefaults.cardColors(containerColor = MaterialTheme.colorScheme.primaryContainer),
        ) {
            Row(
                modifier = Modifier.padding(14.dp),
                horizontalArrangement = Arrangement.spacedBy(10.dp),
                verticalAlignment = Alignment.Top,
            ) {
                Icon(
                    imageVector = Icons.Filled.Security,
                    contentDescription = null,
                    tint = MaterialTheme.colorScheme.onPrimaryContainer,
                )
                Column(verticalArrangement = Arrangement.spacedBy(4.dp)) {
                    Text(
                        text = "TLS Termination Notice",
                        style = MaterialTheme.typography.titleSmall,
                        fontWeight = FontWeight.SemiBold,
                        color = MaterialTheme.colorScheme.onPrimaryContainer,
                    )
                    Text(
                        text = state.routeOption.tlsNotice,
                        style = MaterialTheme.typography.bodySmall,
                        color = MaterialTheme.colorScheme.onPrimaryContainer,
                    )
                }
            }
        }

        // Route-specific configuration card
        if (state.routeOption != RouteOption.PUBLIC_NTFY) {
            Card(modifier = Modifier.fillMaxWidth()) {
                Column(
                    modifier = Modifier.padding(16.dp),
                    verticalArrangement = Arrangement.spacedBy(10.dp),
                ) {
                    Text(
                        text = "${state.routeOption.label} Configuration",
                        style = MaterialTheme.typography.titleMedium,
                        fontWeight = FontWeight.SemiBold,
                    )

                    when (state.routeOption) {
                        RouteOption.TUNS -> {
                            OutlinedTextField(
                                value = state.tunsUser,
                                onValueChange = onTunsUserChange,
                                label = { Text("pico.sh username") },
                                singleLine = true,
                                modifier = Modifier.fillMaxWidth(),
                            )
                            OutlinedTextField(
                                value = state.tunsName,
                                onValueChange = onTunsNameChange,
                                label = { Text("Tunnel name") },
                                singleLine = true,
                                modifier = Modifier.fillMaxWidth(),
                            )
                            val previewUser = state.tunsUser.trim().lowercase().ifEmpty { "<user>" }
                            val previewName = state.tunsName.trim().lowercase().ifEmpty { "<name>" }
                            Text(
                                text = "Public URL: https://$previewUser-$previewName.tuns.sh",
                                style = MaterialTheme.typography.bodySmall,
                                fontFamily = FontFamily.Monospace,
                            )
                            SshPublicKeySection(
                                sshPublicKey = state.sshPublicKey,
                                daemonConnected = state.daemonConnected,
                                onLoadKey = onFetchSshKey,
                                onCopyKey = { key -> onCopyText("SSH public key", key, false) },
                            )
                        }
                        RouteOption.SISH -> {
                            OutlinedTextField(
                                value = state.sishHost,
                                onValueChange = onSishHostChange,
                                label = { Text("SSH relay host") },
                                placeholder = { Text("relay.example.org") },
                                singleLine = true,
                                modifier = Modifier.fillMaxWidth(),
                            )
                            Row(
                                modifier = Modifier.fillMaxWidth(),
                                horizontalArrangement = Arrangement.spacedBy(8.dp),
                            ) {
                                OutlinedTextField(
                                    value = state.sishPort,
                                    onValueChange = onSishPortChange,
                                    label = { Text("SSH port") },
                                    keyboardOptions = KeyboardOptions(keyboardType = KeyboardType.Number),
                                    singleLine = true,
                                    modifier = Modifier.weight(1f),
                                )
                                OutlinedTextField(
                                    value = state.sishUser,
                                    onValueChange = onSishUserChange,
                                    label = { Text("SSH user") },
                                    singleLine = true,
                                    modifier = Modifier.weight(1f),
                                )
                            }
                            Row(
                                modifier = Modifier.fillMaxWidth(),
                                horizontalArrangement = Arrangement.spacedBy(8.dp),
                            ) {
                                OutlinedTextField(
                                    value = state.sishSubdomain,
                                    onValueChange = onSishSubdomainChange,
                                    label = { Text("Subdomain") },
                                    placeholder = { Text("push") },
                                    singleLine = true,
                                    modifier = Modifier.weight(1f),
                                )
                                OutlinedTextField(
                                    value = state.sishDomain,
                                    onValueChange = onSishDomainChange,
                                    label = { Text("Domain") },
                                    placeholder = { Text("example.org") },
                                    singleLine = true,
                                    modifier = Modifier.weight(1.5f),
                                )
                            }
                            val composedHost = RouteValidator.composeSishHostname(state.sishSubdomain, state.sishDomain)
                            if (composedHost.isNotEmpty()) {
                                Text(
                                    text = "Public URL: https://$composedHost",
                                    style = MaterialTheme.typography.bodySmall,
                                    fontFamily = FontFamily.Monospace,
                                )
                            }
                            OutlinedTextField(
                                value = state.sishHostKey,
                                onValueChange = onSishHostKeyChange,
                                label = { Text("Pinned OpenSSH host public key") },
                                placeholder = { Text("ssh-ed25519 AAAAC3NzaC1lZDI1NTE5AAAA...") },
                                minLines = 2,
                                maxLines = 3,
                                modifier = Modifier.fillMaxWidth(),
                            )
                            SshPublicKeySection(
                                sshPublicKey = state.sshPublicKey,
                                daemonConnected = state.daemonConnected,
                                onLoadKey = onFetchSshKey,
                                onCopyKey = { key -> onCopyText("SSH public key", key, false) },
                            )
                        }
                        RouteOption.CLOUDFLARE -> {
                            OutlinedTextField(
                                value = state.cloudflareHostname,
                                onValueChange = onCloudflareHostnameChange,
                                label = { Text("Tunnel hostname") },
                                placeholder = { Text("push.example.org") },
                                singleLine = true,
                                modifier = Modifier.fillMaxWidth(),
                            )
                            OutlinedTextField(
                                value = state.cloudflareToken,
                                onValueChange = onCloudflareTokenChange,
                                label = { Text("Cloudflare Tunnel token") },
                                placeholder = { Text("Leave blank to reuse saved token") },
                                singleLine = true,
                                visualTransformation = PasswordVisualTransformation(),
                                keyboardOptions = KeyboardOptions(
                                    keyboardType = KeyboardType.Password,
                                    autoCorrectEnabled = false,
                                ),
                                modifier = Modifier.fillMaxWidth(),
                            )
                        }
                        RouteOption.OWN_URL -> {
                            OutlinedTextField(
                                value = state.ownUrl,
                                onValueChange = onOwnUrlChange,
                                label = { Text("HTTPS origin URL") },
                                placeholder = { Text("https://push.example.org") },
                                singleLine = true,
                                modifier = Modifier.fillMaxWidth(),
                            )
                        }
                        RouteOption.PUBLIC_NTFY -> Unit
                    }
                }
            }
        }

        // Endpoint policy selector
        Card(modifier = Modifier.fillMaxWidth()) {
            Column(
                modifier = Modifier.padding(16.dp),
                verticalArrangement = Arrangement.spacedBy(8.dp),
            ) {
                Text(
                    text = "Endpoint Policy",
                    style = MaterialTheme.typography.titleMedium,
                    fontWeight = FontWeight.SemiBold,
                )
                Text(
                    text = "Choose whether paired phones may only use this Pack's push URL or may also use external push providers.",
                    style = MaterialTheme.typography.bodySmall,
                    color = MaterialTheme.colorScheme.onSurfaceVariant,
                )
                SingleChoiceSegmentedButtonRow(modifier = Modifier.fillMaxWidth()) {
                    SegmentedButton(
                        selected = state.endpointPolicy == EndpointPolicy.SELF_HOSTED_ONLY,
                        onClick = { onSetEndpointPolicy(EndpointPolicy.SELF_HOSTED_ONLY) },
                        shape = SegmentedButtonDefaults.itemShape(index = 0, count = 2),
                        label = { Text("Only Pack") },
                    )
                    SegmentedButton(
                        selected = state.endpointPolicy == EndpointPolicy.ALLOW_EXTERNAL,
                        onClick = { onSetEndpointPolicy(EndpointPolicy.ALLOW_EXTERNAL) },
                        shape = SegmentedButtonDefaults.itemShape(index = 1, count = 2),
                        label = { Text("Allow External") },
                    )
                }
            }
        }

        // Save + Check actions
        Row(
            modifier = Modifier.fillMaxWidth(),
            horizontalArrangement = Arrangement.spacedBy(10.dp),
        ) {
            Button(
                onClick = onSaveRoute,
                enabled = state.daemonConnected && !state.savingRoute,
                modifier = Modifier.weight(1f),
            ) {
                if (state.savingRoute) {
                    CircularProgressIndicator(strokeWidth = 2.dp, modifier = Modifier.height(18.dp).width(18.dp))
                    Spacer(Modifier.width(8.dp))
                }
                Text(if (state.routeOption == RouteOption.PUBLIC_NTFY) "Use Public ntfy" else "Save Route")
            }

            OutlinedButton(
                onClick = onCheckRoute,
                enabled = state.daemonConnected && state.status?.remote != null && !state.checkingRoute,
            ) {
                Icon(Icons.Filled.NetworkCheck, contentDescription = null)
                Spacer(Modifier.width(6.dp))
                Text(if (state.checkingRoute) "Checking…" else "Check Route")
            }
        }

        // Route check result card
        val check = state.routeCheckResult
        if (check != null) {
            val ok = check.reachable && check.subscribersNeedToken
            Card(
                modifier = Modifier.fillMaxWidth(),
                colors = CardDefaults.cardColors(
                    containerColor = if (ok) {
                        MaterialTheme.colorScheme.secondaryContainer
                    } else {
                        MaterialTheme.colorScheme.errorContainer
                    },
                ),
            ) {
                Column(
                    modifier = Modifier.padding(14.dp),
                    verticalArrangement = Arrangement.spacedBy(6.dp),
                ) {
                    Row(verticalAlignment = Alignment.CenterVertically) {
                        Icon(
                            imageVector = if (ok) Icons.Filled.CheckCircle else Icons.Filled.ErrorOutline,
                            contentDescription = null,
                        )
                        Spacer(Modifier.width(8.dp))
                        Text(
                            text = if (ok) "Route Check Passed" else "Route Check Needs Attention",
                            style = MaterialTheme.typography.titleSmall,
                            fontWeight = FontWeight.SemiBold,
                        )
                    }
                    Text(check.detail, style = MaterialTheme.typography.bodySmall)
                    if (check.healthResult.isNotEmpty() || check.anonymousResult.isNotEmpty()) {
                        Text(
                            text = "Health: ${check.healthResult} • Anonymous check: ${check.anonymousResult}",
                            style = MaterialTheme.typography.labelSmall,
                            fontFamily = FontFamily.Monospace,
                        )
                    }
                }
            }
        }

        // Whistle subscriber URL & credentials card
        if (state.status?.remote != null) {
            Card(modifier = Modifier.fillMaxWidth()) {
                Column(
                    modifier = Modifier.padding(16.dp),
                    verticalArrangement = Arrangement.spacedBy(8.dp),
                ) {
                    Row(
                        modifier = Modifier.fillMaxWidth(),
                        verticalAlignment = Alignment.CenterVertically,
                        horizontalArrangement = Arrangement.SpaceBetween,
                    ) {
                        Text(
                            text = "Whistle Subscriber Credentials",
                            style = MaterialTheme.typography.titleMedium,
                            fontWeight = FontWeight.SemiBold,
                        )
                        OutlinedButton(onClick = onFetchCredentials, enabled = state.daemonConnected) {
                            Text(if (state.providerCredentials == null) "Reveal" else "Refresh")
                        }
                    }

                    val creds = state.providerCredentials
                    if (creds != null) {
                        CredentialRow(
                            label = "Server URL",
                            value = creds.publicUrl,
                            masked = false,
                            onCopy = { onCopyText("Whistle URL", creds.publicUrl, false) },
                        )
                        HorizontalDivider()
                        CredentialRow(
                            label = "Username",
                            value = creds.user,
                            masked = false,
                            onCopy = { onCopyText("Whistle username", creds.user, false) },
                        )
                        HorizontalDivider()
                        Row(
                            modifier = Modifier.fillMaxWidth(),
                            verticalAlignment = Alignment.CenterVertically,
                        ) {
                            Column(modifier = Modifier.weight(1f)) {
                                Text("Password / Token", style = MaterialTheme.typography.labelSmall)
                                Text(
                                    text = if (showPassword) creds.password else "••••••••••••••••",
                                    style = MaterialTheme.typography.bodySmall,
                                    fontFamily = FontFamily.Monospace,
                                )
                            }
                            IconButton(onClick = { showPassword = !showPassword }) {
                                Icon(
                                    imageVector = if (showPassword) Icons.Filled.VisibilityOff else Icons.Filled.Visibility,
                                    contentDescription = if (showPassword) "Hide password" else "Show password",
                                )
                            }
                            IconButton(onClick = { onCopyText("Whistle password", creds.password, true) }) {
                                Icon(Icons.Filled.ContentCopy, contentDescription = "Copy password")
                            }
                        }
                    } else {
                        Text(
                            text = "Tap Reveal to load the subscriber URL and password for your phone's ntfy / Collie Fetch distributor.",
                            style = MaterialTheme.typography.bodySmall,
                            color = MaterialTheme.colorScheme.onSurfaceVariant,
                        )
                    }
                }
            }
        }

        Spacer(Modifier.height(8.dp))
    }
}

@Composable
private fun SshPublicKeySection(
    sshPublicKey: String?,
    daemonConnected: Boolean,
    onLoadKey: () -> Unit,
    onCopyKey: (String) -> Unit,
) {
    HorizontalDivider()
    Row(
        modifier = Modifier.fillMaxWidth(),
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.SpaceBetween,
    ) {
        Row(verticalAlignment = Alignment.CenterVertically) {
            Icon(Icons.Filled.Key, contentDescription = null)
            Spacer(Modifier.width(6.dp))
            Text("Pack SSH Public Key", style = MaterialTheme.typography.titleSmall)
        }
        if (sshPublicKey != null) {
            OutlinedButton(onClick = { onCopyKey(sshPublicKey) }) {
                Icon(Icons.Filled.ContentCopy, contentDescription = null)
                Spacer(Modifier.width(6.dp))
                Text("Copy Key")
            }
        } else {
            OutlinedButton(onClick = onLoadKey, enabled = daemonConnected) {
                Text("Load Key")
            }
        }
    }
    if (sshPublicKey != null) {
        Text(
            text = sshPublicKey,
            style = MaterialTheme.typography.bodySmall,
            fontFamily = FontFamily.Monospace,
        )
    }
}

@Composable
private fun CredentialRow(
    label: String,
    value: String,
    masked: Boolean,
    onCopy: () -> Unit,
) {
    Row(
        modifier = Modifier.fillMaxWidth(),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        Column(modifier = Modifier.weight(1f)) {
            Text(label, style = MaterialTheme.typography.labelSmall)
            Text(
                text = if (masked) "••••••••" else value,
                style = MaterialTheme.typography.bodySmall,
                fontFamily = FontFamily.Monospace,
            )
        }
        IconButton(onClick = onCopy) {
            Icon(Icons.Filled.ContentCopy, contentDescription = "Copy $label")
        }
    }
}
