package dev.collie.pack.ui

import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.selection.selectable
import androidx.compose.foundation.selection.selectableGroup
import androidx.compose.foundation.text.selection.SelectionContainer
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.filled.ContentCopy
import androidx.compose.material3.AlertDialog
import androidx.compose.material3.Button
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.RadioButton
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.semantics.LiveRegionMode
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.liveRegion
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.text.input.KeyboardType
import androidx.compose.ui.unit.dp
import dev.collie.pack.proto.EndpointPolicy
import dev.collie.pack.proto.RemoteStatus
import dev.collie.pack.proto.RouteValidator

/** Everything the public access form can change. */
class AccessActions(
    val selectOption: (RouteOption) -> Unit,
    val tunsUser: (String) -> Unit,
    val tunsName: (String) -> Unit,
    val sishHost: (String) -> Unit,
    val sishPort: (String) -> Unit,
    val sishUser: (String) -> Unit,
    val sishDomain: (String) -> Unit,
    val sishSubdomain: (String) -> Unit,
    val sishHostKey: (String) -> Unit,
    val cloudflareHostname: (String) -> Unit,
    val cloudflareToken: (String) -> Unit,
    val ownUrl: (String) -> Unit,
    val setPolicy: (EndpointPolicy) -> Unit,
    val loadSshKey: () -> Unit,
    val save: () -> Unit,
    val discard: () -> Unit,
    val turnOff: () -> Unit,
    val check: () -> Unit,
    val loadCredentials: () -> Unit,
    val copy: (label: String, text: String, sensitive: Boolean) -> Unit,
)

@Composable
fun AccessScreen(state: PackUiState, actions: AccessActions) = ScreenColumn {
    var editing by rememberSaveable { mutableStateOf(false) }
    val remote = state.status?.remote

    // Saving closes the form; a rejected form stays open with what was typed.
    var saving by remember { mutableStateOf(false) }
    LaunchedEffect(state.savingRoute) {
        if (state.savingRoute) saving = true
        else if (saving) {
            saving = false
            if (state.errorMessage == null) editing = false
        }
    }

    Note(PackText.Access.lede, Modifier.padding(horizontal = 4.dp))
    when {
        editing -> AccessForm(state, actions, isNew = remote == null) { editing = false; actions.discard() }
        remote != null -> CurrentAccess(remote, state, actions) { editing = true }
        else -> SectionCard {
            Text(tr("Public server is off"), style = MaterialTheme.typography.titleLarge)
            Note(tr("Your devices use the push server chosen in their own app, such as ntfy.sh. You do not need to set up anything here."))
            Button(
                onClick = { actions.selectOption(RouteOption.TUNS); editing = true },
                enabled = state.daemonConnected,
                modifier = Modifier.fillMaxWidth().heightIn(min = 48.dp),
            ) { Text(tr("Set up a public server")) }
            if (!state.daemonConnected) Note(tr("Start Pack on the Overview tab first."))
        }
    }
    Gap()
}

@Composable
private fun CurrentAccess(remote: RemoteStatus, state: PackUiState, actions: AccessActions, onEdit: () -> Unit) {
    var confirmOff by remember { mutableStateOf(false) }
    if (confirmOff) {
        AlertDialog(
            onDismissRequest = { confirmOff = false },
            title = { Text("${PackText.Access.turnOff}?") },
            text = { Text(tr("Devices that use this server stop getting notifications until they are paired with another one.")) },
            confirmButton = {
                TextButton(onClick = { confirmOff = false; actions.turnOff() }) {
                    Text(tr("Turn off"), color = MaterialTheme.colorScheme.error)
                }
            },
            dismissButton = { TextButton(onClick = { confirmOff = false }) { Text(tr("Cancel")) } },
        )
    }

    SectionCard(PaddingValues(0.dp)) {
        Column {
            StatusRow(tr("Public server"), remote.startError ?: sidecarText(remote.provider), if (remote.startError != null) Health.BAD else sidecarHealth(remote.provider))
            RowDivider()
            Fact(PackText.Access.serverUrl, remote.publicUrl, mono = true) { actions.copy(tr("Server URL"), remote.publicUrl, false) }
            RowDivider()
            val credentials = state.providerCredentials
            if (credentials == null) {
                Column(Modifier.padding(16.dp), verticalArrangement = Arrangement.spacedBy(8.dp)) {
                    Text(tr("Sign-in for subscribers"), style = MaterialTheme.typography.bodyLarge)
                    SecondaryButton(tr("Show username and password"), actions.loadCredentials, enabled = state.daemonConnected)
                }
            } else {
                Fact(PackText.Access.username, credentials.user, mono = true) { actions.copy(tr("Username"), credentials.user, false) }
                RowDivider()
                Fact(PackText.Access.password, credentials.password, mono = true) { actions.copy(tr("Password"), credentials.password, true) }
                Note(PackText.Access.credentialsNote, Modifier.padding(start = 16.dp, end = 16.dp, bottom = 8.dp))
                Note(PackText.Access.credentialsNoteFetch, Modifier.padding(start = 16.dp, end = 16.dp, bottom = 16.dp))
            }
            RowDivider()
            Fact(PackText.Access.httpsEnds, remote.tlsEnds)
        }
    }

    state.routeCheckResult?.let { result ->
        val ok = result.reachable && result.subscribersNeedToken
        SectionCard {
            Column(Modifier.semantics { liveRegion = LiveRegionMode.Polite }) {
                Text(
                    text = if (ok) tr("The public URL works") else tr("The public URL needs attention"),
                    style = MaterialTheme.typography.titleMedium,
                    color = if (ok) MaterialTheme.colorScheme.secondary else MaterialTheme.colorScheme.error,
                )
                Note(result.detail)
            }
        }
    }

    Button(
        onClick = actions.check,
        enabled = state.daemonConnected && !state.checkingRoute,
        modifier = Modifier.fillMaxWidth().heightIn(min = 48.dp),
    ) { Text(if (state.checkingRoute) tr("Checking…") else PackText.Access.check) }
    SecondaryButton(PackText.Access.edit, onEdit, Modifier.fillMaxWidth(), state.daemonConnected)
    SecondaryButton(PackText.Access.turnOff, { confirmOff = true }, Modifier.fillMaxWidth(), state.daemonConnected && !state.savingRoute)
    Disclosure(tr("What the check tells you")) { Note(PackText.Access.checkNote) }
}

@Composable
private fun Fact(label: String, value: String, mono: Boolean = false, onCopy: (() -> Unit)? = null) {
    Row(Modifier.fillMaxWidth().padding(start = 16.dp, top = 12.dp, bottom = 12.dp, end = 4.dp), verticalAlignment = Alignment.CenterVertically) {
        Column(Modifier.weight(1f)) {
            Note(label)
            SelectionContainer {
                Text(value, style = MaterialTheme.typography.bodyLarge, fontFamily = if (mono) FontFamily.Monospace else null)
            }
        }
        if (onCopy != null) {
            IconButton(onClick = onCopy) { Icon(Icons.Filled.ContentCopy, contentDescription = tr("Copy {label}", "label" to label)) }
        }
    }
}

@Composable
private fun AccessForm(state: PackUiState, actions: AccessActions, isNew: Boolean, onCancel: () -> Unit) {
    val option = state.routeOption
    SectionCard(PaddingValues(vertical = 12.dp)) {
        Column(Modifier.selectableGroup()) {
            RouteGroup(PackText.Access.managed, listOf(RouteOption.TUNS, RouteOption.CLOUDFLARE, RouteOption.SISH), option, actions.selectOption)
            RouteGroup(PackText.Access.external, listOf(RouteOption.OWN_URL), option, actions.selectOption)
        }
    }

    SectionTitle(option.label)
    SectionCard {
        when (option) {
            RouteOption.TUNS -> {
                Note(tr("1. Run ssh pico.sh on a computer, create an account, and subscribe to pico+.\n2. Open Manage keys, press c, and add the key below.\n3. Enter your username and a tunnel name."))
                SshKey(state, actions)
                Field(tr("pico.sh username"), state.tunsUser, actions.tunsUser)
                val user = state.tunsUser.trim().lowercase().ifEmpty { "user" }
                val name = state.tunsName.trim().lowercase().ifEmpty { "collie" }
                Field(tr("Tunnel name"), state.tunsName, actions.tunsName, note = tr("Your server URL: https://{user}-{name}.tuns.sh", "user" to user, "name" to name))
            }
            RouteOption.CLOUDFLARE -> {
                Note(tr("1. In Cloudflare Zero Trust, create a tunnel and choose cloudflared.\n2. Under Published Application Routes, point a hostname to http://127.0.0.1:18081."))
                Field(
                    label = tr("Tunnel token"),
                    value = state.cloudflareToken,
                    onChange = actions.cloudflareToken,
                    keyboard = KeyboardType.Password,
                    note = if (isNew) tr("Pack stores the token privately on this phone.") else tr("Leave blank to keep the saved token."),
                )
                Field(tr("Public hostname"), state.cloudflareHostname, actions.cloudflareHostname, placeholder = "push.example.org")
            }
            RouteOption.SISH -> {
                Note(tr("Use an SSH relay you run with sish. Add the key below to the relay first."))
                SshKey(state, actions)
                Field(tr("Relay hostname"), state.sishHost, actions.sishHost, placeholder = "relay.example.org")
                Row(horizontalArrangement = Arrangement.spacedBy(12.dp)) {
                    Field(tr("SSH user"), state.sishUser, actions.sishUser, Modifier.weight(1.4f))
                    Field(tr("Port"), state.sishPort, actions.sishPort, Modifier.weight(1f), keyboard = KeyboardType.Number)
                }
                Field(tr("Domain"), state.sishDomain, actions.sishDomain, placeholder = "example.org")
                val hostname = RouteValidator.composeSishHostname(state.sishSubdomain, state.sishDomain)
                Field(
                    tr("Subdomain"),
                    state.sishSubdomain,
                    actions.sishSubdomain,
                    placeholder = "push",
                    note = if (hostname.isEmpty()) null else tr("Your server URL: https://{hostname}", "hostname" to hostname),
                )
                Field(
                    tr("Relay’s SSH host key"),
                    state.sishHostKey,
                    actions.sishHostKey,
                    placeholder = "ssh-ed25519 AAAA…",
                    lines = 2,
                    note = tr("Pack connects only to a relay with this key."),
                )
            }
            RouteOption.OWN_URL, RouteOption.PUBLIC_NTFY -> {
                Note(tr("Point your HTTPS proxy, for example Caddy or Nginx, at http://127.0.0.1:18081 on this phone. Then enter its address."))
                Field(tr("HTTPS address"), state.ownUrl, actions.ownUrl, placeholder = "https://push.example.org")
            }
        }
        Note(option.httpsNote)
    }

    SectionCard(PaddingValues(0.dp)) {
        SwitchRow(
            title = PackText.Access.allowExternal,
            note = PackText.Access.allowExternalNote,
            checked = state.endpointPolicy == EndpointPolicy.ALLOW_EXTERNAL,
            onChange = { actions.setPolicy(if (it) EndpointPolicy.ALLOW_EXTERNAL else EndpointPolicy.SELF_HOSTED_ONLY) },
        )
    }
    Button(
        onClick = actions.save,
        enabled = state.daemonConnected && !state.savingRoute,
        modifier = Modifier.fillMaxWidth().heightIn(min = 48.dp),
    ) { Text(if (state.savingRoute) tr("Saving…") else if (isNew) PackText.Access.enable else tr("Save")) }
    TextButton(onClick = onCancel, enabled = !state.savingRoute, modifier = Modifier.fillMaxWidth().heightIn(min = 48.dp)) { Text(tr("Cancel")) }
}

@Composable
private fun RouteGroup(title: String, options: List<RouteOption>, selected: RouteOption, onSelect: (RouteOption) -> Unit) {
    Text(title, style = MaterialTheme.typography.titleSmall, modifier = Modifier.padding(horizontal = 16.dp, vertical = 8.dp))
    options.forEach { option ->
        Row(
            modifier = Modifier
                .fillMaxWidth()
                .selectable(selected == option, role = Role.RadioButton) { onSelect(option) }
                .heightIn(min = 56.dp)
                .padding(horizontal = 16.dp, vertical = 6.dp),
            verticalAlignment = Alignment.CenterVertically,
            horizontalArrangement = Arrangement.spacedBy(12.dp),
        ) {
            RadioButton(selected = selected == option, onClick = null)
            Column(Modifier.weight(1f)) {
                Text(option.label, style = MaterialTheme.typography.bodyLarge)
                option.note?.let { Note(it) }
            }
        }
    }
}

@Composable
private fun SshKey(state: PackUiState, actions: AccessActions) {
    LaunchedEffect(state.daemonConnected) {
        if (state.daemonConnected && state.sshPublicKey == null) actions.loadSshKey()
    }
    val key = state.sshPublicKey
    if (key == null) {
        Note(tr("Loading this phone’s SSH key…"))
    } else {
        Note(tr("This phone’s SSH public key"))
        SelectionContainer { Text(key, style = MaterialTheme.typography.bodySmall, fontFamily = FontFamily.Monospace) }
        SecondaryButton(tr("Copy key"), { actions.copy(tr("SSH public key"), key, false) })
    }
}
