package dev.collie.pack.ui

import androidx.compose.foundation.horizontalScroll
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.lazy.rememberLazyListState
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.text.selection.SelectionContainer
import androidx.compose.material3.FilterChip
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.ui.Modifier
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.unit.dp
import java.time.Instant
import java.time.ZoneId
import java.time.format.DateTimeFormatter

private val LOG_TIME = DateTimeFormatter.ofPattern("d MMM HH:mm:ss")
private val UNIX_SECONDS = Regex("^\\d{10}(?= )")

/** Pack's own log starts each line with Unix seconds; show those as local time. */
internal fun readableLogLine(line: String, zone: ZoneId = ZoneId.systemDefault()): String =
    UNIX_SECONDS.replace(line) { LOG_TIME.format(Instant.ofEpochSecond(it.value.toLong()).atZone(zone)) }

@Composable
fun LogsScreen(
    state: PackUiState,
    onSelectService: (LogServiceOption) -> Unit,
    onRefreshLogs: () -> Unit,
    onShareLogs: () -> Unit,
) {
    LaunchedEffect(state.daemonConnected, state.selectedLogService) {
        if (state.daemonConnected) onRefreshLogs()
    }
    val tail = state.logTail
    val list = rememberLazyListState()
    LaunchedEffect(tail) { if (!tail?.lines.isNullOrEmpty()) list.scrollToItem(tail!!.lines.lastIndex) }

    Column(Modifier.fillMaxSize().padding(vertical = 8.dp), verticalArrangement = Arrangement.spacedBy(8.dp)) {
        Row(
            modifier = Modifier.fillMaxWidth().horizontalScroll(rememberScrollState()).padding(horizontal = 16.dp),
            horizontalArrangement = Arrangement.spacedBy(8.dp),
        ) {
            LogServiceOption.entries.forEach { option ->
                FilterChip(
                    selected = state.selectedLogService == option,
                    onClick = { onSelectService(option) },
                    label = { Text(option.label) },
                )
            }
        }
        Surface(Modifier.fillMaxWidth().weight(1f), color = MaterialTheme.colorScheme.surfaceContainer) {
            if (state.daemonConnected && !tail?.lines.isNullOrEmpty()) {
                SelectionContainer {
                    LazyColumn(state = list, modifier = Modifier.fillMaxSize().padding(horizontal = 16.dp, vertical = 8.dp)) {
                        items(tail!!.lines) { line ->
                            Text(readableLogLine(line), style = MaterialTheme.typography.bodySmall, fontFamily = FontFamily.Monospace)
                        }
                    }
                }
            } else {
                Note(
                    when {
                        !state.daemonConnected -> tr("Start Pack to see its logs.")
                        state.loadingLogs || tail == null -> tr("Loading…")
                        else -> tr("Nothing logged yet.")
                    },
                    Modifier.padding(16.dp),
                )
            }
        }
        Row(Modifier.padding(horizontal = 16.dp), horizontalArrangement = Arrangement.spacedBy(8.dp)) {
            SecondaryButton(tr("Refresh"), onRefreshLogs, enabled = state.daemonConnected && !state.loadingLogs)
            SecondaryButton(tr("Share"), onShareLogs, enabled = tail != null)
        }
    }
}
