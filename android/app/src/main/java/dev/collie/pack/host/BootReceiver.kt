package dev.collie.pack.host

import android.content.BroadcastReceiver
import android.content.Context
import android.content.Intent
import android.util.Log
import androidx.core.content.ContextCompat

/**
 * Resumes [PackHostService] automatically after device reboot (post-first-unlock) or app update
 * when the user previously enabled hosting.
 */
class BootReceiver : BroadcastReceiver() {
    override fun onReceive(context: Context, intent: Intent?) {
        val action = intent?.action ?: return
        if (action != Intent.ACTION_BOOT_COMPLETED && action != Intent.ACTION_MY_PACKAGE_REPLACED) {
            return
        }
        val prefs = HostPrefsStore.forContext(context).load()
        if (!prefs.hostingRequested) {
            return
        }
        try {
            ContextCompat.startForegroundService(context, PackHostService.startIntent(context))
        } catch (e: Exception) {
            Log.w(TAG, "Unable to auto-resume hosting on $action: ${e.javaClass.simpleName}")
        }
    }

    companion object {
        private const val TAG = "PackBootReceiver"
    }
}
