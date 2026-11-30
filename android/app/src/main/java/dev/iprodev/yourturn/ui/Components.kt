package dev.iprodev.yourturn.ui

import androidx.compose.animation.core.RepeatMode
import androidx.compose.animation.core.animateFloat
import androidx.compose.animation.core.animateFloatAsState
import androidx.compose.animation.core.infiniteRepeatable
import androidx.compose.animation.core.rememberInfiniteTransition
import androidx.compose.animation.core.tween
import androidx.compose.foundation.Canvas
import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.clickable
import androidx.compose.foundation.interaction.MutableInteractionSource
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.ColumnScope
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.text.BasicTextField
import androidx.compose.foundation.text.KeyboardOptions
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.remember
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.draw.shadow
import androidx.compose.ui.geometry.CornerRadius
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.geometry.Size
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.Path
import androidx.compose.ui.graphics.SolidColor
import androidx.compose.ui.graphics.StrokeCap
import androidx.compose.ui.graphics.StrokeJoin
import androidx.compose.ui.graphics.drawscope.DrawScope
import androidx.compose.ui.graphics.drawscope.Stroke
import androidx.compose.ui.graphics.drawscope.rotate
import androidx.compose.ui.graphics.lerp
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.TextStyle
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.input.KeyboardType
import androidx.compose.ui.text.input.PasswordVisualTransformation
import androidx.compose.ui.text.input.VisualTransformation
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.Dp
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import androidx.compose.material3.Text
import kotlin.math.PI
import kotlin.math.abs
import kotlin.math.asin
import kotlin.math.cos
import kotlin.math.pow
import kotlin.math.sign
import kotlin.math.sin

// ------------------------------------------------------------------ layout

@Composable
fun Card(modifier: Modifier = Modifier, fill: Color? = null, content: @Composable ColumnScope.() -> Unit) {
    val p = LocalPalette.current
    val shape = RoundedCornerShape(14.dp)
    Column(
        modifier
            .fillMaxWidth()
            .then(if (p.dark) Modifier else Modifier.shadow(3.dp, shape, ambientColor = Color(0x22000000), spotColor = Color(0x22000000)))
            .clip(shape)
            .background(fill ?: p.surface)
            .border(1.dp, p.border, shape)
            .padding(16.dp),
        content = content,
    )
}

@Composable
fun SectionTitle(text: String) {
    Text(text, color = LocalPalette.current.text, fontWeight = FontWeight.SemiBold, fontSize = 15.sp)
}

@Composable
fun Pill(text: String, fg: Color, bg: Color) {
    Row(
        Modifier.clip(RoundedCornerShape(50)).background(bg).padding(horizontal = 10.dp, vertical = 4.dp),
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.spacedBy(6.dp),
    ) {
        Canvas(Modifier.size(7.dp)) { drawCircle(fg) }
        Text(text, color = fg, fontSize = 12.sp, fontWeight = FontWeight.SemiBold)
    }
}

// ----------------------------------------------------------------- buttons

@Composable
fun PrimaryButton(text: String, modifier: Modifier = Modifier, onClick: () -> Unit) {
    val p = LocalPalette.current
    Box(
        modifier.height(44.dp).clip(RoundedCornerShape(10.dp)).background(p.accent)
            .clickable(role = Role.Button, onClick = onClick),
        contentAlignment = Alignment.Center,
    ) {
        Text(text, color = p.onAccent, fontWeight = FontWeight.SemiBold, fontSize = 14.sp)
    }
}

@Composable
fun SecondaryButton(text: String, modifier: Modifier = Modifier, enabled: Boolean = true, onClick: () -> Unit) {
    val p = LocalPalette.current
    Box(
        modifier.height(44.dp).clip(RoundedCornerShape(10.dp)).background(p.surfaceAlt)
            .clickable(enabled = enabled, role = Role.Button, onClick = onClick),
        contentAlignment = Alignment.Center,
    ) {
        Text(text, color = if (enabled) p.text else p.muted, fontWeight = FontWeight.SemiBold, fontSize = 14.sp)
    }
}

@Composable
fun SmallButton(text: String, enabled: Boolean = true, onClick: () -> Unit) {
    val p = LocalPalette.current
    Box(
        Modifier.height(38.dp).clip(RoundedCornerShape(8.dp)).background(p.surfaceAlt)
            .clickable(enabled = enabled, role = Role.Button, onClick = onClick)
            .padding(horizontal = 12.dp),
        contentAlignment = Alignment.Center,
    ) {
        Text(text, color = if (enabled) p.text else p.muted, fontSize = 13.sp)
    }
}

@Composable
fun IconButton(icon: Glyph, description: String, onClick: () -> Unit) {
    val p = LocalPalette.current
    Box(
        Modifier.size(36.dp).clip(RoundedCornerShape(8.dp))
            .clickable(role = Role.Button, onClick = onClick)
            .semantics { contentDescription = description },
        contentAlignment = Alignment.Center,
    ) {
        GlyphIcon(icon, p.muted, 18.dp)
    }
}

// ------------------------------------------------------------ power button

@Composable
fun PowerButton(on: Boolean, busy: Boolean, onClick: () -> Unit) {
    val p = LocalPalette.current
    val t by animateFloatAsState(if (on) 1f else 0f, label = "power")
    val transition = rememberInfiniteTransition(label = "pulse")
    val pulse by transition.animateFloat(
        initialValue = 0f,
        targetValue = 1f,
        animationSpec = infiniteRepeatable(tween(1400), RepeatMode.Reverse),
        label = "pulse",
    )
    val spin by transition.animateFloat(
        initialValue = 0f,
        targetValue = 360f,
        animationSpec = infiniteRepeatable(tween(900)),
        label = "spin",
    )
    val description = if (on) "Turn the TURN server off" else "Turn the TURN server on"
    Canvas(
        Modifier.size(176.dp)
            .clip(RoundedCornerShape(50))
            .clickable(
                interactionSource = remember { MutableInteractionSource() },
                indication = null,
                enabled = !busy,
                role = Role.Switch,
                onClick = onClick,
            )
            .semantics { contentDescription = description },
    ) {
        val c = center
        val r = 74.dp.toPx()
        val ring = 14.dp.toPx()
        if (t > 0f) {
            drawCircle(p.accent.copy(alpha = (0.10f + 0.06f * pulse) * t), r + ring * (0.55f + 0.45f * pulse), c)
            drawCircle(p.accent.copy(alpha = 0.14f * t), r + ring * 0.45f, c)
        }
        drawCircle(Color.Black.copy(alpha = if (p.dark) 0.16f else 0.07f), r, c + Offset(0f, 3.dp.toPx()))
        drawCircle(lerp(p.surface, p.accent, t), r, c)
        if (t < 1f) drawCircle(p.border.copy(alpha = 1f - t), r, c, style = Stroke(2.dp.toPx()))
        val symbol = lerp(p.muted, p.onAccent, t)
        val sw = r * 0.075f
        if (busy) {
            val rr = r * 0.36f
            drawArc(
                symbol, spin, 235f, false,
                topLeft = Offset(c.x - rr, c.y - rr), size = Size(rr * 2, rr * 2),
                style = Stroke(sw, cap = StrokeCap.Round),
            )
        } else {
            val rr = r * 0.34f
            drawArc(
                symbol, -47f, 274f, false,
                topLeft = Offset(c.x - rr, c.y - rr), size = Size(rr * 2, rr * 2),
                style = Stroke(sw, cap = StrokeCap.Round),
            )
            drawLine(symbol, Offset(c.x, c.y - rr * 1.15f), Offset(c.x, c.y - rr * 0.25f), sw, StrokeCap.Round)
        }
    }
}

// ------------------------------------------------------------ small parts

@Composable
fun StatTile(label: String, value: String, modifier: Modifier = Modifier) {
    val p = LocalPalette.current
    val shape = RoundedCornerShape(12.dp)
    Column(
        modifier.clip(shape).background(p.surface).border(1.dp, p.border, shape)
            .padding(horizontal = 14.dp, vertical = 12.dp),
    ) {
        Text(label, color = p.muted, fontSize = 12.sp, maxLines = 1)
        Text(
            value, color = p.text, fontSize = 18.sp, fontWeight = FontWeight.SemiBold,
            maxLines = 1, overflow = TextOverflow.Ellipsis,
        )
    }
}

/** `label   value…   [eye] [copy]` */
@Composable
fun KvRow(
    label: String,
    value: String,
    onCopy: () -> Unit,
    secretShown: Boolean? = null,
    onToggleSecret: () -> Unit = {},
) {
    val p = LocalPalette.current
    val shown = if (secretShown == false) "•".repeat(minOf(value.length, 14)) else value
    Row(Modifier.fillMaxWidth().height(40.dp), verticalAlignment = Alignment.CenterVertically) {
        Text(label, color = p.muted, fontSize = 13.sp, modifier = Modifier.width(86.dp))
        Text(
            shown, color = p.text, fontSize = 13.sp, fontFamily = FontFamily.Monospace,
            maxLines = 1, overflow = TextOverflow.Ellipsis, modifier = Modifier.weight(1f),
        )
        if (secretShown != null) {
            IconButton(if (secretShown) Glyph.EyeOff else Glyph.Eye, if (secretShown) "Hide" else "Show", onToggleSecret)
        }
        IconButton(Glyph.Copy, "Copy ${label.lowercase()}", onCopy)
    }
}

/** Single-line input in the app's style. */
@Composable
fun FieldBox(
    value: String,
    onValueChange: (String) -> Unit,
    modifier: Modifier = Modifier,
    hint: String = "",
    enabled: Boolean = true,
    isError: Boolean = false,
    password: Boolean = false,
    number: Boolean = false,
) {
    val p = LocalPalette.current
    val shape = RoundedCornerShape(8.dp)
    BasicTextField(
        value = value,
        onValueChange = onValueChange,
        enabled = enabled,
        singleLine = true,
        textStyle = TextStyle(
            color = if (isError) p.danger else if (enabled) p.text else p.muted,
            fontSize = 14.sp,
            fontFamily = Inter,
        ),
        cursorBrush = SolidColor(p.accent),
        visualTransformation = if (password) PasswordVisualTransformation() else VisualTransformation.None,
        keyboardOptions = if (number) KeyboardOptions(keyboardType = KeyboardType.Number) else KeyboardOptions.Default,
        modifier = modifier.height(38.dp),
        decorationBox = { inner ->
            Box(
                Modifier.clip(shape).background(p.surfaceAlt)
                    .border(1.dp, if (isError) p.danger else Color.Transparent, shape)
                    .padding(horizontal = 10.dp),
                contentAlignment = Alignment.CenterStart,
            ) {
                if (value.isEmpty()) Text(hint, color = p.muted, fontSize = 14.sp, maxLines = 1)
                inner()
            }
        },
    )
}

@Composable
fun FieldLabel(text: String) {
    Text(
        text, color = LocalPalette.current.muted, fontSize = 12.5.sp,
        modifier = Modifier.padding(top = 10.dp, bottom = 4.dp),
    )
}

// ------------------------------------------------------------------- icons

enum class Glyph { Copy, Eye, EyeOff, Home, Settings, Logs }

@Composable
fun GlyphIcon(glyph: Glyph, color: Color, size: Dp) {
    Canvas(Modifier.size(size)) { drawGlyph(glyph, color) }
}

/** Line icons drawn on a 16×16 grid, like the desktop app. */
private fun DrawScope.drawGlyph(glyph: Glyph, color: Color) {
    val s = this.size.width / 16f
    fun at(x: Float, y: Float) = Offset(x * s, y * s)
    val stroke = Stroke(1.6f * s, cap = StrokeCap.Round, join = StrokeJoin.Round)
    when (glyph) {
        Glyph.Copy -> {
            drawRoundRect(color, at(1.5f, 1.5f), Size(9f * s, 9f * s), CornerRadius(2f * s), style = stroke)
            drawRoundRect(color, at(5.5f, 5.5f), Size(9f * s, 9f * s), CornerRadius(2f * s), style = stroke)
        }
        Glyph.Eye, Glyph.EyeOff -> {
            val path = Path().apply {
                moveTo(1f * s, 8f * s)
                quadraticTo(8f * s, -0.5f * s, 15f * s, 8f * s)
                quadraticTo(8f * s, 16.5f * s, 1f * s, 8f * s)
                close()
            }
            drawPath(path, color, style = stroke)
            drawCircle(color, 2.2f * s, at(8f, 8f), style = stroke)
            if (glyph == Glyph.EyeOff) drawLine(color, at(2f, 14f), at(14f, 2f), 1.6f * s, StrokeCap.Round)
        }
        Glyph.Home -> {
            val path = Path().apply {
                moveTo(1.5f * s, 7.5f * s); lineTo(8f * s, 2f * s); lineTo(14.5f * s, 7.5f * s)
                moveTo(3.5f * s, 6f * s); lineTo(3.5f * s, 14f * s); lineTo(12.5f * s, 14f * s); lineTo(12.5f * s, 6f * s)
                moveTo(6.5f * s, 14f * s); lineTo(6.5f * s, 10f * s); lineTo(9.5f * s, 10f * s); lineTo(9.5f * s, 14f * s)
            }
            drawPath(path, color, style = stroke)
        }
        Glyph.Settings -> for ((y, knob) in listOf(3.5f to 10.5f, 8f to 5f, 12.5f to 9f)) {
            drawLine(color, at(1.5f, y), at(14.5f, y), 1.6f * s, StrokeCap.Round)
            drawCircle(color, 2.4f * s, at(knob, y))
        }
        Glyph.Logs -> for (y in listOf(3.5f, 8f, 12.5f)) {
            drawCircle(color, 1.2f * s, at(2.5f, y))
            drawLine(color, at(5.5f, y), at(14.5f, y), 1.6f * s, StrokeCap.Round)
        }
    }
}

// -------------------------------------------------------------------- logo

/** The app icon: blue squircle with the ring-and-arrows glyph. */
@Composable
fun AppLogo(size: Dp) {
    Canvas(Modifier.size(size)) {
        val side = this.size.minDimension
        val c = center
        val n = 2.65f
        val half = side / 2f
        val squircle = Path().apply {
            for (i in 0 until 96) {
                val t = 2f * PI.toFloat() * i / 96f
                val cs = cos(t)
                val sn = sin(t)
                val x = c.x + half * sign(cs) * abs(cs).pow(2f / n)
                val y = c.y + half * sign(sn) * abs(sn).pow(2f / n)
                if (i == 0) moveTo(x, y) else lineTo(x, y)
            }
            close()
        }
        drawPath(squircle, Brand)
        brandGlyph(c, side, Color.White)
    }
}

fun DrawScope.brandGlyph(center: Offset, size: Float, color: Color) {
    val r = 0.3023f * size
    val w = 0.0592f * size
    val dy = 0.0712f * size
    val tip = Offset(center.x - 0.012f * size, center.y - dy)
    val leg = 0.0583f * size
    val a0 = (6.0 * PI / 180.0).toFloat()
    val a1 = (PI - asin((dy / r).toDouble())).toFloat()
    val half = Path().apply {
        for (i in 0..48) {
            val a = a0 + (a1 - a0) * i / 48f
            val x = center.x + r * cos(a)
            val y = center.y - r * sin(a)
            if (i == 0) moveTo(x, y) else lineTo(x, y)
        }
        lineTo(tip.x, tip.y)
        moveTo(tip.x - leg, tip.y - leg)
        lineTo(tip.x, tip.y)
        lineTo(tip.x - leg, tip.y + leg)
    }
    val stroke = Stroke(w, cap = StrokeCap.Round, join = StrokeJoin.Round)
    drawPath(half, color, style = stroke)
    rotate(180f, pivot = center) { drawPath(half, color, style = stroke) }
}
