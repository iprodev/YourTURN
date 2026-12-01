package dev.iprodev.yourturn.ui

import android.Manifest
import android.annotation.SuppressLint
import android.content.ClipData
import android.content.ClipDescription
import android.content.ClipboardManager
import android.content.Context
import android.content.Intent
import android.content.pm.PackageManager
import android.net.Uri
import android.os.Build
import android.os.PersistableBundle
import android.os.PowerManager
import android.provider.Settings
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.setValue
import androidx.core.content.ContextCompat
import dev.iprodev.yourturn.NativeBridge
import dev.iprodev.yourturn.Prefs
import dev.iprodev.yourturn.TurnService
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.Job
import kotlinx.coroutines.delay
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext
import org.json.JSONObject

data class Notice(val text: String, val error: Boolean = false)

/** UI state and actions. Lives as long as the activity. */
class AppState(private val context: Context, private val scope: CoroutineScope) {
    var page by mutableStateOf(Page.Home)
    var status by mutableStateOf(StatusUi.Stopped)
        private set
    var config by mutableStateOf(ConfigUi.fromJson(NativeBridge.loadConfig()))
        private set
    var configError by mutableStateOf<FieldError?>(null)
        private set
    var preview by mutableStateOf<InfoUi?>(null)
        private set
    var logs by mutableStateOf(emptyList<LogLineUi>())
        private set
    var lanIp by mutableStateOf<String?>(null)
        private set
    var addresses by mutableStateOf(emptyList<LocalAddress>())
        private set
    var showPassword by mutableStateOf(false)
    var showSecret by mutableStateOf(false)
    var detectingPublicIp by mutableStateOf(false)
        private set
    var startOnBoot by mutableStateOf(Prefs.startOnBoot(context))
        private set
    var notice by mutableStateOf<Notice?>(null)
        private set
    var backgroundAllowed by mutableStateOf(true)
        private set
    var notificationsOn by mutableStateOf(true)
        private set
    var yourfileOpen by mutableStateOf(false)
    var yourfile by mutableStateOf<YourfileLink?>(null)
        private set
    var qrCode by mutableStateOf<QrCode?>(null)
        private set
    private var qrFor: String? = null

    private var logsGeneration = -1L
    private var noticeJob: Job? = null

    init {
        refreshNetwork()
        validateAndSave(config)
        refresh()
    }

    /** Called about once per second while the app is visible. */
    fun refresh() {
        status = StatusUi.fromJson(NativeBridge.status())
        backgroundAllowed = ignoringBatteryOptimizations()
        notificationsOn = notificationsAllowed()
        if (yourfileOpen) refreshYourfile()
        val o = JSONObject(NativeBridge.logs(logsGeneration))
        logsGeneration = o.optLong("generation", logsGeneration)
        o.optJSONArray("lines")?.let { arr ->
            logs = List(arr.length()) { i ->
                val l = arr.getJSONObject(i)
                LogLineUi(l.optString("time"), l.optString("level"), l.optString("message"))
            }
        }
    }

    val editable get() = status.state == ServerState.Stopped || status.state == ServerState.Failed

    /** Info of the running server or a preview of the settings. */
    val info: InfoUi? get() = status.info ?: preview

    fun toggle(requestNotificationPermission: () -> Unit) {
        when (status.state) {
            ServerState.Running -> TurnService.stop(context)
            ServerState.Stopped, ServerState.Failed -> {
                val error = configError
                if (error != null) {
                    page = Page.Settings
                    show(error.message, error = true)
                    return
                }
                if (!notificationsAllowed()) requestNotificationPermission()
                TurnService.start(context)
                status = status.copy(state = ServerState.Starting)
            }
            else -> Unit
        }
    }

    fun updateConfig(new: ConfigUi) {
        config = new
        validateAndSave(new)
    }

    private fun validateAndSave(cfg: ConfigUi) {
        val json = cfg.toJson()
        val result = JSONObject(NativeBridge.saveConfig(json))
        if (result.has("error")) {
            configError = FieldError(result.optString("field"), result.optString("error"))
            preview = null
        } else {
            configError = null
            val p = JSONObject(NativeBridge.preview(json))
            preview = if (p.has("error")) null else InfoUi.fromJson(p)
        }
    }

    fun generatePassword() = updateConfig(config.copy(password = NativeBridge.generatePassword()))

    fun resetDefaults() {
        updateConfig(ConfigUi.fromJson(NativeBridge.defaults()))
        show("Defaults restored")
    }

    fun refreshNetwork() {
        val o = JSONObject(NativeBridge.network())
        lanIp = o.optString("lanIp").takeIf { it.isNotEmpty() && it != "null" }
        val arr = o.optJSONArray("addresses")
        addresses = if (arr == null) emptyList() else List(arr.length()) { i ->
            val a = arr.getJSONObject(i)
            LocalAddress(a.optString("ip"), a.optString("interface"))
        }
        if (editable) validateAndSave(config)
    }

    fun detectPublicIp() {
        if (detectingPublicIp) return
        detectingPublicIp = true
        scope.launch {
            val o = withContext(Dispatchers.IO) { JSONObject(NativeBridge.detectPublicIp()) }
            detectingPublicIp = false
            val ip = o.optString("ip")
            if (ip.isNotEmpty()) {
                updateConfig(config.copy(publicIp = ip))
                show("Public IP: $ip")
            } else {
                show("Could not detect the public IP", error = true)
            }
        }
    }

    /** [sensitive] hides the text in Android's clipboard preview (passwords, links). */
    fun copy(what: String, text: String, sensitive: Boolean = false) {
        val clip = ClipData.newPlainText(what, text)
        if (sensitive) {
            val key = if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.TIRAMISU) {
                ClipDescription.EXTRA_IS_SENSITIVE
            } else {
                "android.content.extra.IS_SENSITIVE"
            }
            clip.description.extras = PersistableBundle().apply { putBoolean(key, true) }
        }
        context.getSystemService(ClipboardManager::class.java).setPrimaryClip(clip)
        show("Copied $what")
    }

    // --------------------------------------------------------- yourfile.here

    fun openYourfile() {
        yourfileOpen = true
        refreshYourfile()
    }

    fun setYourfileMode(mode: RelayMode) {
        updateConfig(config.copy(yourfileMode = mode.value))
        refreshYourfile()
    }

    private fun refreshYourfile() {
        val o = JSONObject(NativeBridge.yourfileLink(config.yourfileMode))
        val link = o.optString("link").takeIf { it.isNotEmpty() }
        yourfile = YourfileLink(
            link = link,
            address = o.optString("address"),
            auto = o.optBoolean("auto"),
            error = o.optString("error").takeIf { it.isNotEmpty() },
            off = o.optBoolean("off"),
        )
        if (link != qrFor) {
            qrFor = link
            qrCode = link?.let { parseQr(NativeBridge.qr(it)) }
        }
    }

    private fun parseQr(json: String): QrCode? {
        val o = JSONObject(json)
        val size = o.optInt("size")
        val modules = o.optString("modules")
        if (size == 0 || modules.length != size * size) return null
        return QrCode(size, BooleanArray(modules.length) { modules[it] == '1' })
    }

    fun shareLink(link: String) {
        val send = Intent(Intent.ACTION_SEND)
            .setType("text/plain")
            .putExtra(Intent.EXTRA_TEXT, link)
        context.startActivity(
            Intent.createChooser(send, "Share yourfile.here link").addFlags(Intent.FLAG_ACTIVITY_NEW_TASK),
        )
    }

    fun copyLogs() = copy("logs", NativeBridge.logsText())

    fun clearLogs() {
        NativeBridge.clearLogs()
        refresh()
    }

    fun changeStartOnBoot(value: Boolean) {
        Prefs.setStartOnBoot(context, value)
        startOnBoot = value
    }

    fun ignoringBatteryOptimizations(): Boolean =
        context.getSystemService(PowerManager::class.java).isIgnoringBatteryOptimizations(context.packageName)

    @SuppressLint("BatteryLife")
    fun requestIgnoreBatteryOptimizations() {
        val intent = Intent(Settings.ACTION_REQUEST_IGNORE_BATTERY_OPTIMIZATIONS)
            .setData(Uri.parse("package:${context.packageName}"))
            .addFlags(Intent.FLAG_ACTIVITY_NEW_TASK)
        runCatching { context.startActivity(intent) }.onFailure {
            context.startActivity(
                Intent(Settings.ACTION_IGNORE_BATTERY_OPTIMIZATION_SETTINGS).addFlags(Intent.FLAG_ACTIVITY_NEW_TASK),
            )
        }
    }

    fun notificationsAllowed(): Boolean =
        Build.VERSION.SDK_INT < Build.VERSION_CODES.TIRAMISU ||
            ContextCompat.checkSelfPermission(context, Manifest.permission.POST_NOTIFICATIONS) ==
            PackageManager.PERMISSION_GRANTED

    fun show(text: String, error: Boolean = false) {
        notice = Notice(text, error)
        noticeJob?.cancel()
        noticeJob = scope.launch {
            delay(if (error) 5000 else 1800)
            notice = null
        }
    }
}
