package dev.iprodev.yourturn

import android.app.Notification
import android.app.PendingIntent
import android.app.Service
import android.content.Context
import android.content.Intent
import android.content.pm.ServiceInfo
import android.net.ConnectivityManager
import android.net.LinkProperties
import android.net.Network
import android.net.wifi.WifiManager
import android.os.Build
import android.os.IBinder
import android.os.PowerManager
import androidx.core.app.NotificationCompat
import androidx.core.app.ServiceCompat
import androidx.core.content.ContextCompat
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.Job
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.cancel
import kotlinx.coroutines.delay
import kotlinx.coroutines.isActive
import kotlinx.coroutines.launch
import org.json.JSONObject

/**
 * Foreground service that keeps the TURN server running while the app is in
 * the background or the screen is off. The server itself runs inside the
 * Rust engine; this service keeps the process alive, holds CPU/Wi-Fi locks,
 * shows the ongoing notification and restarts the server when the device's
 * network address changes.
 */
class TurnService : Service() {

    companion object {
        const val CHANNEL_ID = "server"
        private const val NOTIFICATION_ID = 1
        private const val ACTION_START = "dev.iprodev.yourturn.action.START"
        private const val ACTION_STOP = "dev.iprodev.yourturn.action.STOP"

        fun start(context: Context) {
            val intent = Intent(context, TurnService::class.java).setAction(ACTION_START)
            ContextCompat.startForegroundService(context, intent)
        }

        fun stop(context: Context) {
            val intent = Intent(context, TurnService::class.java).setAction(ACTION_STOP)
            context.startService(intent)
        }
    }

    private val scope = CoroutineScope(SupervisorJob() + Dispatchers.Default)
    private var monitor: Job? = null
    private var restartJob: Job? = null
    private var wakeLock: PowerManager.WakeLock? = null
    private var wifiLock: WifiManager.WifiLock? = null
    private var networkCallback: ConnectivityManager.NetworkCallback? = null
    private var lastRelayIp: String? = null

    override fun onBind(intent: Intent?): IBinder? = null

    override fun onStartCommand(intent: Intent?, flags: Int, startId: Int): Int {
        // A null intent means the system restarted us (START_STICKY): resume.
        return when (intent?.action ?: ACTION_START) {
            ACTION_STOP -> {
                shutdown()
                START_NOT_STICKY
            }
            else -> {
                startServer()
                START_STICKY
            }
        }
    }

    private fun startServer() {
        showForeground(notification(getString(R.string.notification_starting), null))
        Prefs.setWanted(this, true)
        acquireLocks()
        registerNetworkCallback()
        monitor?.cancel()
        monitor = scope.launch {
            val error = NativeBridge.start()
            if (error.isNotEmpty()) {
                fail(error)
                return@launch
            }
            watchStatus()
        }
    }

    /** Updates the notification and reacts to the server stopping or failing. */
    private suspend fun watchStatus() {
        var seenRunning = false
        var tick = 0
        while (scope.isActive) {
            val status = JSONObject(NativeBridge.status())
            when (status.optString("state")) {
                "running" -> {
                    seenRunning = true
                    val info = status.getJSONObject("info")
                    val stats = status.getJSONObject("stats")
                    lastRelayIp = info.optString("relayIp")
                    // Turning the hotspot on or off doesn't change the default
                    // network, so also look at the address every 10 seconds.
                    if (++tick % 5 == 0 && restartJob?.isActive != true) scheduleRestartIfAddressChanged()
                    val sessions = stats.optInt("sessions")
                    val text = "${info.optString("address")} · $sessions session" +
                        (if (sessions == 1) "" else "s") + " · ${stats.optString("traffic")}"
                    updateNotification(notification(getString(R.string.notification_running), text))
                }
                "failed" -> {
                    fail(status.optString("error"))
                    return
                }
                "stopped" -> if (seenRunning && restartJob?.isActive != true) {
                    // Stopped from elsewhere: nothing left to keep alive.
                    finish()
                    return
                }
            }
            delay(2000)
        }
    }

    private fun fail(message: String) {
        Prefs.setWanted(this, false)
        val n = NotificationCompat.Builder(this, CHANNEL_ID)
            .setSmallIcon(R.drawable.ic_stat_yourturn)
            .setContentTitle(getString(R.string.notification_failed))
            .setContentText(message)
            .setStyle(NotificationCompat.BigTextStyle().bigText(message))
            .setContentIntent(openAppIntent())
            .setAutoCancel(true)
            .build()
        releaseResources()
        ServiceCompat.stopForeground(this, ServiceCompat.STOP_FOREGROUND_REMOVE)
        getSystemService(android.app.NotificationManager::class.java).notify(NOTIFICATION_ID + 1, n)
        stopSelf()
    }

    private fun shutdown() {
        Prefs.setWanted(this, false)
        monitor?.cancel()
        restartJob?.cancel()
        scope.launch {
            NativeBridge.stop()
            waitForState("stopped", 6000)
            finish()
        }
    }

    private fun finish() {
        releaseResources()
        ServiceCompat.stopForeground(this, ServiceCompat.STOP_FOREGROUND_REMOVE)
        stopSelf()
    }

    private suspend fun waitForState(state: String, timeoutMs: Long) {
        val until = System.currentTimeMillis() + timeoutMs
        while (System.currentTimeMillis() < until) {
            val current = JSONObject(NativeBridge.status()).optString("state")
            if (current == state || (state == "stopped" && current == "failed")) return
            delay(100)
        }
    }

    // ------------------------------------------------------------ network

    /** Restart when the LAN address changes so clients get the new address. */
    private fun registerNetworkCallback() {
        if (networkCallback != null) return
        val cm = getSystemService(ConnectivityManager::class.java)
        val callback = object : ConnectivityManager.NetworkCallback() {
            override fun onLinkPropertiesChanged(network: Network, linkProperties: LinkProperties) {
                scheduleRestartIfAddressChanged()
            }

            override fun onLost(network: Network) {
                scheduleRestartIfAddressChanged()
            }
        }
        runCatching { cm.registerDefaultNetworkCallback(callback) }
            .onSuccess { networkCallback = callback }
    }

    private fun scheduleRestartIfAddressChanged() {
        restartJob?.cancel()
        restartJob = scope.launch {
            delay(3000) // let the network settle
            val status = JSONObject(NativeBridge.status())
            if (status.optString("state") != "running") return@launch
            // Only an auto-detected address follows the network.
            if (status.optJSONObject("info")?.optBoolean("relayIpAuto") != true) return@launch
            val lanIp = JSONObject(NativeBridge.network()).optString("lanIp", "")
            if (lanIp.isEmpty() || lanIp == "null" || lanIp == lastRelayIp) return@launch
            NativeBridge.stop()
            waitForState("stopped", 6000)
            val error = NativeBridge.start()
            if (error.isNotEmpty()) fail(error)
        }
    }

    // -------------------------------------------------------------- locks

    private fun acquireLocks() {
        if (wakeLock == null) {
            wakeLock = getSystemService(PowerManager::class.java)
                .newWakeLock(PowerManager.PARTIAL_WAKE_LOCK, "YourTURN::server")
                .apply { setReferenceCounted(false); acquire() }
        }
        if (wifiLock == null) {
            val mode = if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.Q) {
                WifiManager.WIFI_MODE_FULL_LOW_LATENCY
            } else {
                @Suppress("DEPRECATION")
                WifiManager.WIFI_MODE_FULL_HIGH_PERF
            }
            wifiLock = applicationContext.getSystemService(WifiManager::class.java)
                ?.createWifiLock(mode, "YourTURN::server")
                ?.apply { setReferenceCounted(false); acquire() }
        }
    }

    private fun releaseResources() {
        networkCallback?.let {
            runCatching { getSystemService(ConnectivityManager::class.java).unregisterNetworkCallback(it) }
        }
        networkCallback = null
        wakeLock?.takeIf { it.isHeld }?.release()
        wakeLock = null
        wifiLock?.takeIf { it.isHeld }?.release()
        wifiLock = null
    }

    override fun onDestroy() {
        restartJob?.cancel()
        monitor?.cancel()
        scope.cancel()
        releaseResources()
        super.onDestroy()
    }

    // ------------------------------------------------------- notification

    private fun showForeground(n: Notification) {
        val type = if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.UPSIDE_DOWN_CAKE) {
            ServiceInfo.FOREGROUND_SERVICE_TYPE_SPECIAL_USE
        } else {
            0
        }
        ServiceCompat.startForeground(this, NOTIFICATION_ID, n, type)
    }

    private fun updateNotification(n: Notification) {
        getSystemService(android.app.NotificationManager::class.java).notify(NOTIFICATION_ID, n)
    }

    private fun openAppIntent(): PendingIntent = PendingIntent.getActivity(
        this,
        0,
        Intent(this, MainActivity::class.java).addFlags(Intent.FLAG_ACTIVITY_SINGLE_TOP),
        PendingIntent.FLAG_IMMUTABLE or PendingIntent.FLAG_UPDATE_CURRENT,
    )

    private fun notification(title: String, text: String?): Notification {
        val stop = PendingIntent.getService(
            this,
            1,
            Intent(this, TurnService::class.java).setAction(ACTION_STOP),
            PendingIntent.FLAG_IMMUTABLE or PendingIntent.FLAG_UPDATE_CURRENT,
        )
        return NotificationCompat.Builder(this, CHANNEL_ID)
            .setSmallIcon(R.drawable.ic_stat_yourturn)
            .setColor(0xFF276BFC.toInt())
            .setContentTitle(title)
            .setContentText(text)
            .setOngoing(true)
            .setOnlyAlertOnce(true)
            .setSilent(true)
            .setCategory(NotificationCompat.CATEGORY_SERVICE)
            .setForegroundServiceBehavior(NotificationCompat.FOREGROUND_SERVICE_IMMEDIATE)
            .setContentIntent(openAppIntent())
            .addAction(0, getString(R.string.action_turn_off), stop)
            .build()
    }
}
