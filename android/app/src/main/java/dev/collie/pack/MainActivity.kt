package dev.collie.pack

import android.Manifest
import android.content.ClipData
import android.content.ClipDescription
import android.content.ClipboardManager
import android.content.Context
import android.content.Intent
import android.content.pm.PackageManager
import android.net.Uri
import android.os.Build
import android.os.Bundle
import android.os.PersistableBundle
import android.os.PowerManager
import android.provider.Settings
import androidx.activity.ComponentActivity
import androidx.activity.compose.rememberLauncherForActivityResult
import androidx.activity.compose.setContent
import androidx.activity.enableEdgeToEdge
import androidx.activity.result.contract.ActivityResultContracts
import androidx.activity.viewModels
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.padding
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.automirrored.filled.AltRoute
import androidx.compose.material.icons.automirrored.filled.Article
import androidx.compose.material.icons.filled.Devices
import androidx.compose.material.icons.filled.Router
import androidx.compose.material3.CenterAlignedTopAppBar
import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.compose.material3.Icon
import androidx.compose.material3.NavigationBar
import androidx.compose.material3.NavigationBarItem
import androidx.compose.material3.Scaffold
import androidx.compose.material3.SnackbarHost
import androidx.compose.material3.SnackbarHostState
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.setValue
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.vector.ImageVector
import androidx.core.content.ContextCompat
import androidx.lifecycle.Lifecycle
import androidx.lifecycle.compose.LocalLifecycleOwner
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import androidx.lifecycle.repeatOnLifecycle
import dev.collie.pack.host.HostPaths
import dev.collie.pack.host.HostPrefs
import dev.collie.pack.host.HostPrefsStore
import dev.collie.pack.host.PackHostService
import dev.collie.pack.proto.LocalSocketSupervisorClient
import dev.collie.pack.ui.ColliePackTheme
import dev.collie.pack.ui.DevicesScreen
import dev.collie.pack.ui.HostController
import dev.collie.pack.ui.HostScreen
import dev.collie.pack.ui.LogsScreen
import dev.collie.pack.ui.PackViewModel
import dev.collie.pack.ui.RouteScreen
import kotlinx.coroutines.delay
import kotlinx.coroutines.isActive
import kotlinx.coroutines.launch

private enum class PackTab(val label: String, val icon: ImageVector) {
    HOST("Host", Icons.Filled.Router),
    ROUTE("Route", Icons.AutoMirrored.Filled.AltRoute),
    DEVICES("Devices", Icons.Filled.Devices),
    LOGS("Logs", Icons.AutoMirrored.Filled.Article),
}

class MainActivity : ComponentActivity() {

    private val viewModel: PackViewModel by viewModels {
        val appCtx = applicationContext
        val paths = HostPaths.fromContext(appCtx)
        val client = LocalSocketSupervisorClient(paths.socketFile.absolutePath)
        val controller = AndroidHostController(appCtx, HostPrefsStore(paths.prefsFile))
        PackViewModel.Factory(client, controller)
    }

    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)
        enableEdgeToEdge()
        setContent {
            ColliePackTheme {
                PackAppScaffold(
                    viewModel = viewModel,
                    onRequestBatteryExemption = ::launchBatteryExemptionIntent,
                    onCopyText = ::copyToClipboard,
                    onShareLogs = ::shareLogText,
                )
            }
        }
    }

    private fun launchBatteryExemptionIntent() {
        val intent = Intent(Settings.ACTION_REQUEST_IGNORE_BATTERY_OPTIMIZATIONS).apply {
            data = Uri.parse("package:$packageName")
        }
        try {
            startActivity(intent)
        } catch (_: Exception) {
            try {
                startActivity(Intent(Settings.ACTION_IGNORE_BATTERY_OPTIMIZATION_SETTINGS))
            } catch (_: Exception) {
            }
        }
    }

    private fun copyToClipboard(label: String, text: String, sensitive: Boolean) {
        val cm = getSystemService(CLIPBOARD_SERVICE) as? ClipboardManager ?: return
        val clip = ClipData.newPlainText(label, text)
        if (sensitive && Build.VERSION.SDK_INT >= Build.VERSION_CODES.TIRAMISU) {
            clip.description.extras = PersistableBundle().apply {
                putBoolean(ClipDescription.EXTRA_IS_SENSITIVE, true)
            }
        }
        cm.setPrimaryClip(clip)
    }

    private fun shareLogText(text: String) {
        val sendIntent = Intent(Intent.ACTION_SEND).apply {
            type = "text/plain"
            putExtra(Intent.EXTRA_SUBJECT, "Collie Pack Android Logs")
            putExtra(Intent.EXTRA_TEXT, text)
        }
        startActivity(Intent.createChooser(sendIntent, "Share Collie Pack Logs"))
    }
}

private class AndroidHostController(
    private val context: Context,
    private val prefsStore: HostPrefsStore,
) : HostController {

    override fun loadPrefs(): HostPrefs = prefsStore.load()

    override fun startHosting() {
        prefsStore.update { it.copy(hostingRequested = true) }
        ContextCompat.startForegroundService(context, PackHostService.startIntent(context))
    }

    override fun stopHosting() {
        prefsStore.update { it.copy(hostingRequested = false) }
        try {
            context.startService(PackHostService.stopIntent(context))
        } catch (_: IllegalStateException) {
            // Service is not currently running.
        }
    }

    override fun setKeepAwake(enabled: Boolean): HostPrefs {
        val updated = prefsStore.update { it.copy(keepAwake = enabled) }
        if (updated.hostingRequested) {
            try {
                context.startService(PackHostService.refreshPrefsIntent(context))
            } catch (_: IllegalStateException) {
            }
        }
        return updated
    }

    override fun setTrustUserCAs(enabled: Boolean): HostPrefs {
        val updated = prefsStore.update { it.copy(trustUserCAs = enabled) }
        if (updated.hostingRequested) {
            try {
                context.startService(PackHostService.refreshPrefsIntent(context))
            } catch (_: IllegalStateException) {
            }
        }
        return updated
    }

    override fun isIgnoringBatteryOptimizations(): Boolean {
        val pm = context.getSystemService(Context.POWER_SERVICE) as? PowerManager ?: return true
        return pm.isIgnoringBatteryOptimizations(context.packageName)
    }

    override fun isNotificationsGranted(): Boolean {
        if (Build.VERSION.SDK_INT < Build.VERSION_CODES.TIRAMISU) return true
        return ContextCompat.checkSelfPermission(
            context,
            Manifest.permission.POST_NOTIFICATIONS,
        ) == PackageManager.PERMISSION_GRANTED
    }

    override fun defaultHostLabel(): String {
        val model = Build.MODEL?.trim().orEmpty()
        val sanitized = model.filter { c ->
            c.isLetterOrDigit() || c in setOf(' ', '.', '_', ':', '-')
        }.trim().take(64)
        return sanitized.ifEmpty { "Collie Pack Android" }
    }
}

@OptIn(ExperimentalMaterial3Api::class)
@Composable
private fun PackAppScaffold(
    viewModel: PackViewModel,
    onRequestBatteryExemption: () -> Unit,
    onCopyText: (label: String, text: String, sensitive: Boolean) -> Unit,
    onShareLogs: (String) -> Unit,
) {
    val state by viewModel.uiState.collectAsStateWithLifecycle()
    var selectedTab by rememberSaveable { mutableStateOf(PackTab.HOST) }
    val snackbarHostState = remember { SnackbarHostState() }
    val scope = rememberCoroutineScope()
    val lifecycleOwner = LocalLifecycleOwner.current

    val notificationPermissionLauncher = rememberLauncherForActivityResult(
        contract = ActivityResultContracts.RequestPermission(),
    ) {
        viewModel.refreshSystemChecks()
    }

    // Pause status polling automatically whenever MainActivity is not STARTED/RESUMED.
    LaunchedEffect(lifecycleOwner, viewModel) {
        lifecycleOwner.lifecycle.repeatOnLifecycle(Lifecycle.State.STARTED) {
            while (isActive) {
                viewModel.refreshStatus()
                delay(2_500L)
            }
        }
    }

    LaunchedEffect(state.errorMessage, state.infoMessage) {
        val msg = state.errorMessage ?: state.infoMessage ?: return@LaunchedEffect
        snackbarHostState.showSnackbar(msg)
        viewModel.clearMessages()
    }

    Scaffold(
        topBar = {
            CenterAlignedTopAppBar(
                title = { Text("Collie Pack") },
            )
        },
        snackbarHost = { SnackbarHost(snackbarHostState) },
        bottomBar = {
            NavigationBar {
                PackTab.entries.forEach { tab ->
                    NavigationBarItem(
                        selected = selectedTab == tab,
                        onClick = { selectedTab = tab },
                        icon = { Icon(tab.icon, contentDescription = tab.label) },
                        label = { Text(tab.label) },
                    )
                }
            }
        },
    ) { innerPadding ->
        Box(
            modifier = Modifier
                .fillMaxSize()
                .padding(innerPadding),
        ) {
            when (selectedTab) {
                PackTab.HOST -> HostScreen(
                    state = state,
                    onStartHosting = viewModel::startHosting,
                    onStopHosting = viewModel::stopHosting,
                    onToggleKeepAwake = viewModel::setKeepAwake,
                    onToggleTrustUserCAs = viewModel::setTrustUserCAs,
                    onToggleRelay = viewModel::setRelayEnabled,
                    onRequestBatteryExemption = onRequestBatteryExemption,
                    onRequestNotifications = {
                        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.TIRAMISU) {
                            notificationPermissionLauncher.launch(Manifest.permission.POST_NOTIFICATIONS)
                        }
                    },
                )
                PackTab.ROUTE -> RouteScreen(
                    state = state,
                    onSelectOption = viewModel::selectRouteOption,
                    onTunsUserChange = viewModel::updateTunsUser,
                    onTunsNameChange = viewModel::updateTunsName,
                    onSishHostChange = viewModel::updateSishHost,
                    onSishPortChange = viewModel::updateSishPort,
                    onSishUserChange = viewModel::updateSishUser,
                    onSishDomainChange = viewModel::updateSishDomain,
                    onSishSubdomainChange = viewModel::updateSishSubdomain,
                    onSishHostKeyChange = viewModel::updateSishHostKey,
                    onCloudflareHostnameChange = viewModel::updateCloudflareHostname,
                    onCloudflareTokenChange = viewModel::updateCloudflareToken,
                    onOwnUrlChange = viewModel::updateOwnUrl,
                    onSaveRoute = viewModel::saveRoute,
                    onCheckRoute = viewModel::checkRoute,
                    onFetchSshKey = viewModel::fetchSshPublicKey,
                    onFetchCredentials = viewModel::fetchProviderCredentials,
                    onSetEndpointPolicy = viewModel::setEndpointPolicy,
                    onCopyText = { label, text, sensitive ->
                        onCopyText(label, text, sensitive)
                        scope.launch {
                            snackbarHostState.showSnackbar("Copied $label")
                        }
                    },
                )
                PackTab.DEVICES -> DevicesScreen(
                    state = state,
                    onStartPairing = { intent -> viewModel.startPairing(intent) },
                    onCancelPairing = viewModel::cancelPairing,
                    onSealedRequestChange = viewModel::updateSealedRequestInput,
                    onSubmitSealedRequest = viewModel::submitSealedPairingRequest,
                    onRevokeReceiver = viewModel::revokeReceiver,
                    onCopyText = { label, text, sensitive ->
                        onCopyText(label, text, sensitive)
                        scope.launch {
                            snackbarHostState.showSnackbar("Copied $label")
                        }
                    },
                )
                PackTab.LOGS -> LogsScreen(
                    state = state,
                    onSelectService = viewModel::selectLogService,
                    onRefreshLogs = { viewModel.loadLogs() },
                    onShareLogs = { onShareLogs(viewModel.formatShareableLogs()) },
                )
            }
        }
    }
}
