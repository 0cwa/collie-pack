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
import androidx.activity.compose.BackHandler
import androidx.activity.compose.rememberLauncherForActivityResult
import androidx.activity.compose.setContent
import androidx.activity.enableEdgeToEdge
import androidx.activity.result.contract.ActivityResultContracts
import androidx.activity.viewModels
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.consumeWindowInsets
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.padding
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.automirrored.filled.ArrowBack
import androidx.compose.material.icons.filled.Devices
import androidx.compose.material.icons.filled.Home
import androidx.compose.material.icons.filled.Public
import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.NavigationBar
import androidx.compose.material3.NavigationBarItem
import androidx.compose.material3.Scaffold
import androidx.compose.material3.SnackbarDuration
import androidx.compose.material3.SnackbarHost
import androidx.compose.material3.SnackbarHostState
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.material3.TopAppBar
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
import androidx.compose.ui.text.style.TextAlign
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
import dev.collie.pack.ui.Translations
import dev.collie.pack.ui.AccessActions
import dev.collie.pack.ui.AccessScreen
import dev.collie.pack.ui.ColliePackTheme
import dev.collie.pack.ui.DevicesScreen
import dev.collie.pack.ui.HostController
import dev.collie.pack.ui.LogsScreen
import dev.collie.pack.ui.OverviewScreen
import dev.collie.pack.ui.PackText
import dev.collie.pack.ui.PackViewModel
import dev.collie.pack.ui.tr
import kotlinx.coroutines.delay
import kotlinx.coroutines.isActive
import kotlinx.coroutines.launch

/** The same three views as the desktop page, in the same order. */
private enum class PackTab(val icon: ImageVector) {
    OVERVIEW(Icons.Filled.Home),
    DEVICES(Icons.Filled.Devices),
    ACCESS(Icons.Filled.Public);

    val label: String get() = when (this) {
        OVERVIEW -> PackText.Nav.overview
        DEVICES -> PackText.Nav.devices
        ACCESS -> PackText.Nav.access
    }
    val shortLabel: String get() = if (this == DEVICES) tr("Devices") else label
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
        Translations.load(this)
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
            putExtra(Intent.EXTRA_SUBJECT, tr("Collie Pack logs"))
            putExtra(Intent.EXTRA_TEXT, text)
        }
        startActivity(Intent.createChooser(sendIntent, tr("Share logs")))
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
    var selectedTab by rememberSaveable { mutableStateOf(PackTab.OVERVIEW) }
    var showLogs by rememberSaveable { mutableStateOf(false) }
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
        snackbarHostState.showSnackbar(msg, duration = if (state.errorMessage != null) SnackbarDuration.Long else SnackbarDuration.Short)
        viewModel.clearMessages()
    }

    BackHandler(enabled = showLogs || selectedTab != PackTab.OVERVIEW) {
        if (showLogs) showLogs = false else selectedTab = PackTab.OVERVIEW
    }

    val copy = { label: String, text: String, sensitive: Boolean ->
        onCopyText(label, text, sensitive)
        // Android 13 and later show their own confirmation.
        if (Build.VERSION.SDK_INT < Build.VERSION_CODES.TIRAMISU) scope.launch { snackbarHostState.showSnackbar(tr("{label} copied", "label" to label)) }
    }

    Scaffold(
        topBar = {
            TopAppBar(
                title = { Text(if (showLogs) tr("Logs") else selectedTab.label) },
                navigationIcon = {
                    if (showLogs) {
                        IconButton(onClick = { showLogs = false }) {
                            Icon(Icons.AutoMirrored.Filled.ArrowBack, contentDescription = tr("Back"))
                        }
                    }
                },
                actions = {
                    if (!showLogs) TextButton(onClick = { showLogs = true }) { Text(tr("Logs")) }
                },
            )
        },
        snackbarHost = { SnackbarHost(snackbarHostState) },
        bottomBar = {
            if (!showLogs) {
                NavigationBar {
                    PackTab.entries.forEach { tab ->
                        NavigationBarItem(
                            selected = selectedTab == tab,
                            onClick = { selectedTab = tab },
                            icon = { Icon(tab.icon, contentDescription = null) },
                            label = { Text(tab.shortLabel, textAlign = TextAlign.Center) },
                        )
                    }
                }
            }
        },
    ) { innerPadding ->
        Box(
            modifier = Modifier
                .fillMaxSize()
                .padding(innerPadding)
                .consumeWindowInsets(innerPadding),
        ) {
            if (showLogs) {
                LogsScreen(
                    state = state,
                    onSelectService = viewModel::selectLogService,
                    onRefreshLogs = { viewModel.loadLogs() },
                    onShareLogs = { onShareLogs(viewModel.formatShareableLogs()) },
                )
                return@Box
            }
            when (selectedTab) {
                PackTab.OVERVIEW -> OverviewScreen(
                    state = state,
                    onStartHosting = viewModel::startHosting,
                    onStopHosting = viewModel::stopHosting,
                    onToggleKeepAwake = viewModel::setKeepAwake,
                    onToggleTrustUserCAs = viewModel::setTrustUserCAs,
                    onToggleNotifications = viewModel::setRelayEnabled,
                    onRequestBatteryExemption = onRequestBatteryExemption,
                    onRequestNotifications = {
                        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.TIRAMISU) {
                            notificationPermissionLauncher.launch(Manifest.permission.POST_NOTIFICATIONS)
                        }
                    },
                    onOpenDevices = { selectedTab = PackTab.DEVICES },
                    onOpenAccess = { selectedTab = PackTab.ACCESS },
                )
                PackTab.DEVICES -> DevicesScreen(
                    state = state,
                    onStartPairing = { intent -> viewModel.startPairing(intent) },
                    onCancelPairing = viewModel::cancelPairing,
                    onPairingRequestChange = viewModel::updateSealedRequestInput,
                    onSubmitPairingRequest = viewModel::submitSealedPairingRequest,
                    onRevoke = viewModel::revokeReceiver,
                    onCopyText = copy,
                )
                PackTab.ACCESS -> AccessScreen(
                    state = state,
                    actions = remember(viewModel) {
                        AccessActions(
                            selectOption = viewModel::selectRouteOption,
                            tunsUser = viewModel::updateTunsUser,
                            tunsName = viewModel::updateTunsName,
                            sishHost = viewModel::updateSishHost,
                            sishPort = viewModel::updateSishPort,
                            sishUser = viewModel::updateSishUser,
                            sishDomain = viewModel::updateSishDomain,
                            sishSubdomain = viewModel::updateSishSubdomain,
                            sishHostKey = viewModel::updateSishHostKey,
                            cloudflareHostname = viewModel::updateCloudflareHostname,
                            cloudflareToken = viewModel::updateCloudflareToken,
                            ownUrl = viewModel::updateOwnUrl,
                            setPolicy = viewModel::setEndpointPolicy,
                            loadSshKey = viewModel::fetchSshPublicKey,
                            save = viewModel::saveRoute,
                            discard = viewModel::discardRouteChanges,
                            turnOff = viewModel::turnOffPublicServer,
                            check = viewModel::checkRoute,
                            loadCredentials = viewModel::fetchProviderCredentials,
                            copy = copy,
                        )
                    },
                )
            }
        }
    }
}
