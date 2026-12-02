package dev.iprodev.yourturn.ui

import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.navigationBarsPadding
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.statusBarsPadding
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.lazy.rememberLazyListState
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.Checkbox
import androidx.compose.material3.CheckboxDefaults
import androidx.compose.material3.CircularProgressIndicator
import androidx.compose.material3.DropdownMenu
import androidx.compose.material3.DropdownMenuItem
import androidx.compose.material3.HorizontalDivider
import androidx.compose.material3.Scaffold
import androidx.compose.material3.Switch
import androidx.compose.material3.SwitchDefaults
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.text.SpanStyle
import androidx.compose.ui.text.buildAnnotatedString
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.text.withStyle
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp

@Composable
fun YourTurnScreen(state: AppState, requestNotifications: () -> Unit) {
    val p = LocalPalette.current
    Scaffold(
        containerColor = p.bg,
        topBar = { Header(state) },
        bottomBar = { BottomBar(state) },
    ) { padding ->
        Box(Modifier.padding(padding).fillMaxSize()) {
            when (state.page) {
                Page.Home -> HomePage(state, requestNotifications)
                Page.Settings -> SettingsPage(state)
                Page.Logs -> LogsPage(state)
            }
        }
    }
    if (state.yourfileOpen) YourfileSheet(state)
}

@Composable
private fun Header(state: AppState) {
    val p = LocalPalette.current
    Row(
        Modifier.fillMaxWidth().background(p.bg).statusBarsPadding()
            .padding(start = 20.dp, end = 20.dp, top = 14.dp, bottom = 10.dp),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        AppLogo(30.dp)
        Spacer(Modifier.width(10.dp))
        val title = when (state.page) {
            Page.Home -> "YourTURN"
            Page.Settings -> "Settings"
            Page.Logs -> "Logs"
        }
        Text(title, color = p.text, fontSize = 18.sp, fontWeight = FontWeight.SemiBold)
        Spacer(Modifier.weight(1f))
        state.notice?.let {
            Text(
                it.text, color = if (it.error) p.danger else p.success, fontSize = 13.sp,
                fontWeight = FontWeight.SemiBold, maxLines = 1,
            )
        }
    }
}

@Composable
private fun BottomBar(state: AppState) {
    val p = LocalPalette.current
    Column(Modifier.fillMaxWidth().background(p.surface)) {
        HorizontalDivider(color = p.border, thickness = 1.dp)
        Row(Modifier.fillMaxWidth().navigationBarsPadding().height(64.dp)) {
            for ((glyph, label, page) in listOf(
                Triple(Glyph.Home, "Home", Page.Home),
                Triple(Glyph.Settings, "Settings", Page.Settings),
                Triple(Glyph.Logs, "Logs", Page.Logs),
            )) {
                val selected = state.page == page
                val color = if (selected) p.accent else p.muted
                Column(
                    Modifier.weight(1f).fillMaxSize().clickable(role = Role.Tab) { state.page = page },
                    horizontalAlignment = Alignment.CenterHorizontally,
                    verticalArrangement = Arrangement.Center,
                ) {
                    Box(
                        Modifier.size(width = 56.dp, height = 28.dp).clip(RoundedCornerShape(14.dp))
                            .background(if (selected) p.accentSoft else p.surface),
                        contentAlignment = Alignment.Center,
                    ) { GlyphIcon(glyph, color, 18.dp) }
                    Spacer(Modifier.height(4.dp))
                    Text(
                        label, color = color, fontSize = 12.sp,
                        fontWeight = if (selected) FontWeight.SemiBold else FontWeight.Normal,
                    )
                }
            }
        }
    }
}

// --------------------------------------------------------------------- home

@Composable
private fun HomePage(state: AppState, requestNotifications: () -> Unit) {
    val p = LocalPalette.current
    val status = state.status
    Column(
        Modifier.fillMaxSize().verticalScroll(rememberScrollState()).padding(horizontal = 20.dp),
        horizontalAlignment = Alignment.CenterHorizontally,
    ) {
        Spacer(Modifier.height(4.dp))
        PowerButton(on = status.running, busy = status.busy) { state.toggle(requestNotifications) }
        val (title, subtitle) = when (status.state) {
            ServerState.Stopped -> "Server is off" to "Tap the button to start"
            ServerState.Starting -> "Starting…" to "Opening the port"
            ServerState.Stopping -> "Stopping…" to "Closing sessions"
            ServerState.Failed -> "Could not start" to (status.error ?: "")
            ServerState.Running ->
                "Server is running" to "${status.info?.address ?: ""} · ${status.info?.transports ?: "UDP"}"
        }
        Text(title, color = p.text, fontSize = 21.sp, fontWeight = FontWeight.SemiBold)
        Text(
            subtitle, color = if (status.state == ServerState.Failed) p.danger else p.muted,
            fontSize = 13.5.sp, textAlign = TextAlign.Center,
        )

        Spacer(Modifier.height(18.dp))
        val stats = status.stats
        Row(Modifier.fillMaxWidth(), horizontalArrangement = Arrangement.spacedBy(10.dp)) {
            StatTile("Uptime", stats?.uptime ?: "—", Modifier.weight(1f))
            StatTile("Sessions", stats?.sessions?.toString() ?: "—", Modifier.weight(1f))
            StatTile("Traffic", stats?.traffic ?: "—", Modifier.weight(1f))
        }

        Spacer(Modifier.height(14.dp))
        Card {
            Row(verticalAlignment = Alignment.CenterVertically) {
                SectionTitle("Connection")
                Spacer(Modifier.weight(1f))
                if (!status.running) Pill("Preview", p.muted, p.surfaceAlt)
            }
            Spacer(Modifier.height(4.dp))
            val info = state.info
            if (info == null) {
                Text(
                    state.configError?.message ?: "Fix the settings to see the connection details.",
                    color = p.warning, fontSize = 14.sp,
                )
            } else {
                KvRow("TURN URL", info.turnUrl, { state.copy("TURN URL", info.turnUrl) })
                info.tcpUrl?.let { url -> KvRow("TURN (TCP)", url, { state.copy("TURN TCP URL", url) }) }
                info.turnsUrl?.let { url -> KvRow("TURN (TLS)", url, { state.copy("TURN TLS URL", url) }) }
                KvRow("STUN URL", info.stunUrl, { state.copy("STUN URL", info.stunUrl) })
                KvRow("Username", info.username, { state.copy("username", info.username) })
                KvRow(
                    "Password", info.password, { state.copy("password", info.password, sensitive = true) },
                    secretShown = state.showPassword, onToggleSecret = { state.showPassword = !state.showPassword },
                )
                info.alsoOn?.let {
                    Spacer(Modifier.height(6.dp))
                    Text(
                        "Also on $it: each device is served on the network it is on.",
                        color = p.muted, fontSize = 12.sp, lineHeight = 16.sp,
                    )
                }
                Spacer(Modifier.height(10.dp))
                Row(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                    PrimaryButton("Copy iceServers", Modifier.weight(1f)) {
                        state.copy("iceServers JSON", info.iceServers)
                    }
                    SecondaryButton("Copy JavaScript", Modifier.weight(1f)) {
                        state.copy("JavaScript snippet", info.js)
                    }
                }
                Spacer(Modifier.height(8.dp))
                SecondaryButton("yourfile.here", Modifier.fillMaxWidth()) { state.openYourfile() }
                Spacer(Modifier.height(10.dp))
                val hint = if (info.lanOnly) {
                    "Reachable from your local network (Wi-Fi). For internet clients, forward UDP port " +
                        "${info.port} (and the relay ports) on your router and set the Public IP in Settings. " +
                        "Mobile data networks usually block incoming connections."
                } else {
                    "Make sure UDP port ${info.port} and the relay ports are reachable."
                }
                Text(hint, color = p.muted, fontSize = 12.sp, lineHeight = 16.sp)
                info.warning?.let {
                    Spacer(Modifier.height(4.dp))
                    Text(it, color = p.warning, fontSize = 12.sp, lineHeight = 16.sp)
                }
            }
        }
        Spacer(Modifier.height(16.dp))
    }
}

// ----------------------------------------------------------------- settings

@Composable
private fun SettingsPage(state: AppState) {
    val p = LocalPalette.current
    val c = state.config
    val enabled = state.editable
    val error = state.configError
    fun bad(field: String) = error?.field == field

    Column(
        Modifier.fillMaxSize().verticalScroll(rememberScrollState()).padding(horizontal = 20.dp),
        verticalArrangement = Arrangement.spacedBy(12.dp),
    ) {
        if (!enabled) {
            Card(fill = p.accentSoft) {
                Text(
                    "Turn the server off to change settings.", color = p.accent,
                    fontWeight = FontWeight.SemiBold, fontSize = 13.sp,
                )
            }
        }

        Card {
            SectionTitle("Network")
            FieldLabel("Listen on")
            Row(verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                FieldBox(
                    c.listenAddress, { state.updateConfig(c.copy(listenAddress = it)) },
                    Modifier.weight(1f), hint = "0.0.0.0", enabled = enabled, isError = bad("ListenAddress"),
                )
                ChooseMenu(
                    enabled = enabled,
                    options = listOf("0.0.0.0" to "All IPv4 interfaces", "::" to "All IPv6 interfaces") +
                        state.addresses.map { it.ip to it.label },
                ) { state.updateConfig(c.copy(listenAddress = it)) }
            }
            FieldLabel("Port")
            Row(verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(6.dp)) {
                FieldBox(
                    c.port, { v -> state.updateConfig(c.copy(port = v.filter(Char::isDigit).take(5))) },
                    Modifier.width(120.dp), enabled = enabled, isError = bad("Port"), number = true,
                )
                Checkbox(
                    checked = c.tcp,
                    enabled = enabled,
                    onCheckedChange = { on -> state.updateConfig(c.copy(tcp = on)) },
                    colors = CheckboxDefaults.colors(checkedColor = p.accent),
                )
                Text("Also over TCP", color = p.text, fontSize = 14.sp)
            }
            Text(
                "TCP helps on networks that block UDP.",
                color = p.muted, fontSize = 12.sp, lineHeight = 16.sp,
            )
            FieldLabel("Public IP")
            Row(verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                FieldBox(
                    c.publicIp, { state.updateConfig(c.copy(publicIp = it.trim())) }, Modifier.weight(1f),
                    hint = state.lanIp?.let { "auto ($it)" } ?: "auto", enabled = enabled, isError = bad("PublicIp"),
                )
                ChooseMenu(
                    enabled = enabled,
                    options = listOf("" to "Auto-detect (LAN IP)") + state.addresses.map { it.ip to it.label },
                ) { state.updateConfig(c.copy(publicIp = it)) }
                if (state.detectingPublicIp) {
                    CircularProgressIndicator(Modifier.size(22.dp), color = p.accent, strokeWidth = 2.dp)
                } else {
                    SmallButton("Detect", enabled = enabled) { state.detectPublicIp() }
                }
            }
            FieldLabel("Relay ports")
            Row(verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(6.dp)) {
                Checkbox(
                    checked = c.relayLimited,
                    enabled = enabled,
                    onCheckedChange = { on ->
                        state.updateConfig(
                            if (on) c.copy(relayPortMin = "49152", relayPortMax = "65535")
                            else c.copy(relayPortMin = "0", relayPortMax = "0"),
                        )
                    },
                    colors = CheckboxDefaults.colors(checkedColor = p.accent),
                )
                if (c.relayLimited) {
                    FieldBox(
                        c.relayPortMin, { v -> state.updateConfig(c.copy(relayPortMin = v.filter(Char::isDigit).take(5))) },
                        Modifier.weight(1f), enabled = enabled, isError = bad("RelayPorts"), number = true,
                    )
                    Text("–", color = p.muted)
                    FieldBox(
                        c.relayPortMax, { v -> state.updateConfig(c.copy(relayPortMax = v.filter(Char::isDigit).take(5))) },
                        Modifier.weight(1f), enabled = enabled, isError = bad("RelayPorts"), number = true,
                    )
                } else {
                    Text("Any port", color = p.muted, fontSize = 14.sp)
                }
            }
        }

        Card {
            SectionTitle("Authentication")
            FieldLabel("Username")
            FieldBox(
                c.username, { state.updateConfig(c.copy(username = it)) }, Modifier.fillMaxWidth(),
                hint = "username", enabled = enabled, isError = bad("Username"),
            )
            FieldLabel("Password")
            Row(verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                FieldBox(
                    c.password, { state.updateConfig(c.copy(password = it)) }, Modifier.weight(1f),
                    enabled = enabled, isError = bad("Password"), password = !state.showPassword,
                )
                SmallButton(if (state.showPassword) "Hide" else "Show") { state.showPassword = !state.showPassword }
                SmallButton("Generate", enabled = enabled) { state.generatePassword() }
            }
            FieldLabel("Realm")
            FieldBox(
                c.realm, { state.updateConfig(c.copy(realm = it)) }, Modifier.fillMaxWidth(),
                hint = "yourturn", enabled = enabled, isError = bad("Realm"),
            )
            FieldLabel("Shared secret (optional)")
            Row(verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                FieldBox(
                    c.sharedSecret, { state.updateConfig(c.copy(sharedSecret = it)) }, Modifier.weight(1f),
                    hint = "disabled", enabled = enabled, isError = bad("SharedSecret"), password = !state.showSecret,
                )
                SmallButton(if (state.showSecret) "Hide" else "Show") { state.showSecret = !state.showSecret }
            }
        }

        Card {
            SectionTitle("yourfile.here")
            FieldLabel("App address")
            val badUrl = !(c.yourfileUrl.trim().startsWith("https://") || c.yourfileUrl.trim().startsWith("http://")) ||
                c.yourfileUrl.trim().trimEnd('/').substringAfter("://").isEmpty()
            FieldBox(
                c.yourfileUrl, { state.updateConfig(c.copy(yourfileUrl = it.trim())) }, Modifier.fillMaxWidth(),
                hint = "https://yourfile.here", enabled = enabled, isError = badUrl,
            )
            Text(
                if (badUrl) "Use an address that starts with https://" else "Change it only for a self-hosted copy.",
                color = if (badUrl) p.danger else p.muted, fontSize = 12.sp, modifier = Modifier.padding(top = 6.dp),
            )
        }

        if (error != null) Text(error.message, color = p.danger, fontSize = 14.sp)

        Card {
            SectionTitle("Running in the background")
            Spacer(Modifier.height(8.dp))
            Row(verticalAlignment = Alignment.CenterVertically) {
                Column(Modifier.weight(1f)) {
                    Text("Start after reboot", color = p.text, fontSize = 14.sp)
                    Text("Turns the server back on if it was on", color = p.muted, fontSize = 12.sp)
                }
                Switch(
                    checked = state.startOnBoot,
                    onCheckedChange = state::changeStartOnBoot,
                    colors = SwitchDefaults.colors(checkedTrackColor = p.accent),
                )
            }
            Spacer(Modifier.height(10.dp))
            if (state.backgroundAllowed) {
                Text("Battery optimization is off for YourTURN — it can run all day.", color = p.success, fontSize = 13.sp)
            } else {
                Text(
                    "Android may pause the server to save battery. Allow YourTURN to run in the background:",
                    color = p.muted, fontSize = 13.sp,
                )
                Spacer(Modifier.height(8.dp))
                SmallButton("Allow background use") { state.requestIgnoreBatteryOptimizations() }
            }
            if (!state.notificationsOn) {
                Spacer(Modifier.height(10.dp))
                Text(
                    "Notifications are off. The server still runs, but its status notification is hidden.",
                    color = p.muted, fontSize = 13.sp,
                )
            }
        }

        Row(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
            SmallButton("Reset to defaults", enabled = enabled) { state.resetDefaults() }
            SmallButton("Refresh network") { state.refreshNetwork() }
        }
        Spacer(Modifier.height(8.dp))
    }
}

@Composable
private fun ChooseMenu(enabled: Boolean, options: List<Pair<String, String>>, onPick: (String) -> Unit) {
    var open by remember { mutableStateOf(false) }
    Box {
        SmallButton("Choose", enabled = enabled) { open = true }
        DropdownMenu(expanded = open, onDismissRequest = { open = false }) {
            for ((value, label) in options) {
                DropdownMenuItem(
                    text = { Text(if (value.isEmpty()) label else "$value — $label") },
                    onClick = {
                        open = false
                        onPick(value)
                    },
                )
            }
        }
    }
}

// --------------------------------------------------------------------- logs

@Composable
private fun LogsPage(state: AppState) {
    val p = LocalPalette.current
    val list = rememberLazyListState()
    LaunchedEffect(state.logs.size) {
        if (state.logs.isNotEmpty()) list.scrollToItem(state.logs.size - 1)
    }
    Column(Modifier.fillMaxSize().padding(start = 20.dp, end = 20.dp, bottom = 16.dp)) {
        Card(Modifier.weight(1f)) {
            Row(verticalAlignment = Alignment.CenterVertically) {
                SectionTitle("Activity")
                Spacer(Modifier.weight(1f))
                SmallButton("Clear") { state.clearLogs() }
                IconButton(Glyph.Copy, "Copy all logs") { state.copyLogs() }
            }
            Spacer(Modifier.height(6.dp))
            LazyColumn(state = list, modifier = Modifier.fillMaxSize()) {
                items(state.logs) { line ->
                    val color = when (line.level) {
                        "ERROR" -> p.danger
                        "WARN" -> p.warning
                        "INFO" -> p.text
                        else -> p.muted
                    }
                    Text(
                        buildAnnotatedString {
                            withStyle(SpanStyle(color = p.muted)) { append(line.time) }
                            append("  ")
                            withStyle(SpanStyle(color = color)) { append(line.message) }
                        },
                        fontFamily = FontFamily.Monospace,
                        fontSize = 12.sp,
                        lineHeight = 16.sp,
                        modifier = Modifier.padding(vertical = 2.dp),
                    )
                }
            }
        }
    }
}
