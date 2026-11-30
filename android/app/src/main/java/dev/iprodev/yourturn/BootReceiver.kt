package dev.iprodev.yourturn

import android.content.BroadcastReceiver
import android.content.Context
import android.content.Intent

/** Restarts the server after a reboot or app update if the user left it on. */
class BootReceiver : BroadcastReceiver() {
    override fun onReceive(context: Context, intent: Intent) {
        val action = intent.action ?: return
        if (action != Intent.ACTION_BOOT_COMPLETED && action != Intent.ACTION_MY_PACKAGE_REPLACED) return
        if (Prefs.startOnBoot(context) && Prefs.wanted(context)) {
            TurnService.start(context)
        }
    }
}
