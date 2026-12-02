package dev.iprodev.yourturn.ui

import org.json.JSONObject

enum class Page { Home, Settings, Logs }

enum class ServerState { Stopped, Starting, Running, Stopping, Failed }

/**
 * Editable settings. Numbers are kept as text while typing. [base] is the JSON
 * the settings were loaded from, so fields this screen doesn't show (TURN over
 * TLS, for example) are saved back unchanged.
 */
data class ConfigUi(
    val listenAddress: String = "0.0.0.0",
    val port: String = "3478",
    val publicIp: String = "",
    val username: String = "",
    val password: String = "",
    val realm: String = "yourturn",
    val relayPortMin: String = "0",
    val relayPortMax: String = "0",
    val sharedSecret: String = "",
    val yourfileMode: String = "alongside",
    val yourfileUrl: String = "https://yourfile.here",
    val tcp: Boolean = true,
    val base: String = "{}",
) {
    val relayLimited: Boolean get() = (relayPortMin.toIntOrNull() ?: 0) != 0 || (relayPortMax.toIntOrNull() ?: 0) != 0

    fun toJson(): String = JSONObject(base).apply {
        put("listen_address", listenAddress)
        put("port", port.asPort())
        put("public_ip", publicIp)
        put("username", username)
        put("password", password)
        put("realm", realm)
        put("relay_port_min", relayPortMin.asPort())
        put("relay_port_max", relayPortMax.asPort())
        put("shared_secret", sharedSecret)
        put("yourfile_mode", yourfileMode)
        put("yourfile_url", yourfileUrl)
        put("tcp", tcp)
    }.toString()

    companion object {
        /** Out-of-range numbers become 0 so validation reports a readable error. */
        private fun String.asPort(): Int = trim().toIntOrNull()?.takeIf { it in 0..65535 } ?: 0

        fun fromJson(text: String): ConfigUi {
            val o = JSONObject(text)
            return ConfigUi(
                listenAddress = o.optString("listen_address", "0.0.0.0"),
                port = o.optInt("port", 3478).toString(),
                publicIp = o.optString("public_ip", ""),
                username = o.optString("username", ""),
                password = o.optString("password", ""),
                realm = o.optString("realm", "yourturn"),
                relayPortMin = o.optInt("relay_port_min", 0).toString(),
                relayPortMax = o.optInt("relay_port_max", 0).toString(),
                sharedSecret = o.optString("shared_secret", ""),
                yourfileMode = o.optString("yourfile_mode", "alongside"),
                yourfileUrl = o.optString("yourfile_url", "https://yourfile.here"),
                tcp = o.optBoolean("tcp", true),
                base = text,
            )
        }
    }
}

data class FieldError(val field: String, val message: String)

data class InfoUi(
    val address: String,
    val turnUrl: String,
    val stunUrl: String,
    val username: String,
    val password: String,
    val port: Int,
    val iceServers: String,
    val js: String,
    val summary: String,
    val lanOnly: Boolean,
    /** TURN over TCP and over TLS, if they are on. */
    val tcpUrl: String? = null,
    val turnsUrl: String? = null,
    /** "UDP + TCP" */
    val transports: String = "UDP",
    /** Port-forwarding advice when the server is probably behind a router. */
    val warning: String? = null,
    /** This device's addresses on other networks, served at the same time. */
    val alsoOn: String? = null,
) {
    companion object {
        fun fromJson(o: JSONObject) = InfoUi(
            address = o.optString("address"),
            turnUrl = o.optString("turnUrl"),
            stunUrl = o.optString("stunUrl"),
            username = o.optString("username"),
            password = o.optString("password"),
            port = o.optInt("port"),
            iceServers = o.optString("iceServers"),
            js = o.optString("js"),
            summary = o.optString("summary"),
            lanOnly = o.optBoolean("lanOnly"),
            tcpUrl = o.optStringOrNull("tcpUrl"),
            turnsUrl = o.optStringOrNull("turnsUrl"),
            transports = o.optString("transports", "UDP"),
            warning = o.optStringOrNull("warning"),
            alsoOn = o.optStringOrNull("alsoOn"),
        )
    }
}

/** The string at [key], or null when it is missing or JSON null. */
fun JSONObject.optStringOrNull(key: String): String? =
    if (isNull(key)) null else optString(key).takeIf { it.isNotEmpty() }

data class StatsUi(val uptime: String, val sessions: Int, val traffic: String)

data class StatusUi(
    val state: ServerState,
    val error: String? = null,
    val info: InfoUi? = null,
    val stats: StatsUi? = null,
) {
    val running get() = state == ServerState.Running
    val busy get() = state == ServerState.Starting || state == ServerState.Stopping

    companion object {
        val Stopped = StatusUi(ServerState.Stopped)

        fun fromJson(text: String): StatusUi {
            val o = JSONObject(text)
            val state = when (o.optString("state")) {
                "running" -> ServerState.Running
                "starting" -> ServerState.Starting
                "stopping" -> ServerState.Stopping
                "failed" -> ServerState.Failed
                else -> ServerState.Stopped
            }
            val stats = o.optJSONObject("stats")?.let {
                StatsUi(it.optString("uptime"), it.optInt("sessions"), it.optString("traffic"))
            }
            return StatusUi(
                state = state,
                error = o.optString("error").takeIf { it.isNotEmpty() },
                info = o.optJSONObject("info")?.let { InfoUi.fromJson(it) },
                stats = stats,
            )
        }
    }
}

data class LogLineUi(val time: String, val level: String, val message: String)

data class LocalAddress(val ip: String, val iface: String, val virtual: Boolean = false) {
    /** Interface name, with a note for VPN and virtual interfaces. */
    val label: String get() = if (virtual) "$iface (VPN/virtual)" else iface
}

/** How yourfile.here uses the relay, with the line shown next to each choice. */
enum class RelayMode(val value: String, val label: String, val description: String) {
    Alongside(
        "alongside", "Alongside",
        "yourfile.here uses this relay or its own when devices can't connect directly.",
    ),
    Instead(
        "instead", "Instead",
        "When devices can't connect directly, yourfile.here uses this relay only, never its own.",
    ),
    Always(
        "always", "Always",
        "Everything goes through this relay, even when devices could connect directly. " +
            "The other device doesn't see this one's address.",
    ),
    ;

    companion object {
        fun of(value: String) = entries.firstOrNull { it.value == value } ?: Alongside
    }
}

/** A yourfile.here link for the running server, or why there is none. */
data class YourfileLink(
    val link: String?,
    val address: String = "",
    val auto: Boolean = false,
    val error: String? = null,
    val off: Boolean = false,
)

/** QR code modules, `dark[y * size + x]`. */
class QrCode(val size: Int, val dark: BooleanArray)
