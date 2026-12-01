package dev.iprodev.yourturn.ui

import androidx.compose.foundation.Canvas
import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.navigationBarsPadding
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.compose.material3.ModalBottomSheet
import androidx.compose.material3.Text
import androidx.compose.material3.rememberModalBottomSheetState
import androidx.compose.runtime.Composable
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.geometry.Size
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.drawscope.Stroke
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import kotlin.math.floor

/** Bottom sheet: choose how yourfile.here uses this relay, then scan, copy or share. */
@OptIn(ExperimentalMaterial3Api::class)
@Composable
fun YourfileSheet(state: AppState) {
    val p = LocalPalette.current
    ModalBottomSheet(
        onDismissRequest = { state.yourfileOpen = false },
        sheetState = rememberModalBottomSheetState(skipPartiallyExpanded = true),
        containerColor = p.surface,
    ) {
        YourfileSheetContent(state)
    }
}

/** Contents of the yourfile.here sheet. */
@Composable
fun YourfileSheetContent(state: AppState) {
    val p = LocalPalette.current
    run {
        Column(
            Modifier.fillMaxWidth().verticalScroll(rememberScrollState())
                .padding(horizontal = 20.dp).padding(bottom = 20.dp).navigationBarsPadding(),
        ) {
            Text("Use with yourfile.here", color = p.text, fontSize = 18.sp, fontWeight = FontWeight.SemiBold)
            Spacer(Modifier.height(12.dp))

            val y = state.yourfile
            if (y == null || y.off) {
                Text("Turn the server on first.", color = p.muted, fontSize = 14.sp)
                Spacer(Modifier.height(24.dp))
                return@Column
            }

            val selected = RelayMode.of(state.config.yourfileMode)
            for (mode in RelayMode.entries) {
                ModeOption(mode, mode == selected) { state.setYourfileMode(mode) }
                Spacer(Modifier.height(8.dp))
            }

            Spacer(Modifier.height(4.dp))
            Text(
                "Relay address: ${y.address}" + if (y.auto) " (auto-detected)" else "",
                color = p.text, fontSize = 13.sp, fontWeight = FontWeight.SemiBold,
            )
            Text(
                "On the wrong network (VPN, mobile data instead of Wi-Fi or hotspot)? Change the Public IP in Settings.",
                color = p.muted, fontSize = 12.sp, lineHeight = 16.sp,
            )
            Spacer(Modifier.height(10.dp))
            Text(
                "Anyone with this link or QR code can use your relay: it includes the password.",
                color = p.warning, fontSize = 12.5.sp, fontWeight = FontWeight.SemiBold, lineHeight = 17.sp,
            )
            Spacer(Modifier.height(2.dp))
            Text(
                "If a device can't reach it, make sure it's on the same Wi-Fi or hotspot as this phone.",
                color = p.muted, fontSize = 12.5.sp, lineHeight = 17.sp,
            )
            Spacer(Modifier.height(14.dp))

            val link = y.link
            if (link == null) {
                Text(y.error ?: "", color = p.danger, fontSize = 14.sp)
            } else {
                state.qrCode?.let { QrImage(it, Modifier.align(Alignment.CenterHorizontally)) }
                Spacer(Modifier.height(14.dp))
                Row(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                    PrimaryButton("Copy link", Modifier.weight(1f)) {
                        state.copy("yourfile.here link", link, sensitive = true)
                    }
                    SecondaryButton("Share", Modifier.weight(1f)) { state.shareLink(link) }
                }
            }
        }
    }
}

@Composable
private fun ModeOption(mode: RelayMode, selected: Boolean, onSelect: () -> Unit) {
    val p = LocalPalette.current
    val shape = RoundedCornerShape(10.dp)
    Row(
        Modifier.fillMaxWidth().clip(shape)
            .background(if (selected) p.accentSoft else p.surfaceAlt)
            .border(if (selected) 1.5.dp else 0.dp, if (selected) p.accent else Color.Transparent, shape)
            .clickable(role = Role.RadioButton, onClick = onSelect)
            .padding(horizontal = 12.dp, vertical = 10.dp),
        verticalAlignment = Alignment.Top,
    ) {
        Canvas(Modifier.padding(top = 2.dp).size(18.dp)) {
            val r = size.minDimension / 2f
            drawCircle(if (selected) p.accent else p.muted, r - 1.5.dp.toPx(), style = Stroke(1.6.dp.toPx()))
            if (selected) drawCircle(p.accent, r * 0.42f)
        }
        Spacer(Modifier.width(10.dp))
        Column {
            Text(mode.label, color = p.text, fontSize = 14.sp, fontWeight = FontWeight.SemiBold)
            Text(mode.description, color = p.muted, fontSize = 12.5.sp, lineHeight = 17.sp)
        }
    }
}

/** Dark modules on white with a quiet zone, whole pixels per module. */
@Composable
fun QrImage(qr: QrCode, modifier: Modifier = Modifier) {
    Canvas(
        modifier.size(260.dp).semantics { contentDescription = "QR code of the yourfile.here link" },
    ) {
        val total = qr.size + 8
        val cell = floor(size.minDimension / total)
        val side = cell * total
        val origin = Offset((size.width - side) / 2f, (size.height - side) / 2f)
        drawRect(Color.White, origin, Size(side, side))
        for (y in 0 until qr.size) {
            for (x in 0 until qr.size) {
                if (qr.dark[y * qr.size + x]) {
                    drawRect(
                        Color.Black,
                        origin + Offset((x + 4) * cell, (y + 4) * cell),
                        Size(cell, cell),
                    )
                }
            }
        }
    }
}
