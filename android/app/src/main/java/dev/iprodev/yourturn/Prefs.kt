package dev.iprodev.yourturn

import android.content.Context

/** Small Android-only preferences (the server settings live in the native config). */
object Prefs {
    private const val FILE = "yourturn"
    private const val START_ON_BOOT = "start_on_boot"
    private const val WANTED = "server_wanted"

    private fun prefs(context: Context) =
        context.getSharedPreferences(FILE, Context.MODE_PRIVATE)

    /** Start the server automatically after a reboot if it was on. */
    fun startOnBoot(context: Context) = prefs(context).getBoolean(START_ON_BOOT, false)

    fun setStartOnBoot(context: Context, value: Boolean) =
        prefs(context).edit().putBoolean(START_ON_BOOT, value).apply()

    /** Whether the user left the server turned on. */
    fun wanted(context: Context) = prefs(context).getBoolean(WANTED, false)

    fun setWanted(context: Context, value: Boolean) =
        prefs(context).edit().putBoolean(WANTED, value).apply()
}
