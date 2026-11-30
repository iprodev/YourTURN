package dev.iprodev.yourturn

import android.app.Application
import android.app.NotificationChannel
import android.app.NotificationManager
import android.os.Build

class YourTurnApp : Application() {
    override fun onCreate() {
        super.onCreate()
        NativeBridge.init(filesDir.absolutePath)
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.O) {
            val channel = NotificationChannel(
                TurnService.CHANNEL_ID,
                getString(R.string.channel_name),
                NotificationManager.IMPORTANCE_LOW,
            ).apply {
                description = getString(R.string.channel_description)
                setShowBadge(false)
            }
            getSystemService(NotificationManager::class.java).createNotificationChannel(channel)
        }
    }
}
