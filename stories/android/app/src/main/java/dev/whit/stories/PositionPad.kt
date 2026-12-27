package dev.whit.stories

import android.graphics.Paint
import android.graphics.Typeface
import android.view.MotionEvent
import androidx.compose.foundation.Canvas
import androidx.compose.foundation.layout.size
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableIntStateOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.ExperimentalComposeUiApi
import androidx.compose.ui.Modifier
import androidx.compose.ui.geometry.CornerRadius
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.geometry.Size
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.nativeCanvas
import androidx.compose.ui.input.pointer.pointerInteropFilter
import androidx.compose.ui.layout.onSizeChanged
import androidx.compose.ui.unit.IntSize
import androidx.compose.ui.unit.dp
import java.util.Locale

class PositionPadState {
    val point = mutableStateOf(Offset(.5f, .5f))
    val marker = mutableStateOf(Color(0xFF659FFF))
}

@OptIn(ExperimentalComposeUiApi::class)
@Composable
fun PositionPad(modifier: Modifier, state: PositionPadState, onContact: (phase: Char, x: Float, y: Float) -> Unit) {
    var bounds by remember { mutableStateOf(IntSize.Zero) }
    var active by remember { mutableIntStateOf(-1) }
    var point by state.point
    var marker by state.marker
    val text = remember {
        Paint(Paint.ANTI_ALIAS_FLAG).apply {
            typeface = Typeface.MONOSPACE
            textAlign = Paint.Align.CENTER
            color = 0xFFD8DBE4.toInt()
        }
    }

    fun contact(phase: Char, x: Float, y: Float) {
        point = Offset((x / bounds.width).coerceIn(0f, 1f), (y / bounds.height).coerceIn(0f, 1f))
        val ended = phase == 'E' || phase == 'C'
        if (ended) active = -1
        marker = if (ended) Color(0xFFFF925C) else Color(0xFF45F0AF)
        onContact(phase, point.x, point.y)
    }

    Canvas(
        modifier.size(STAGE_WIDTH.dp, STAGE_HEIGHT.dp)
            .onSizeChanged { bounds = it }
            .pointerInteropFilter { event ->
                // Keep the original finger even when Android reorders pointer indices.
                when (event.actionMasked) {
                    MotionEvent.ACTION_DOWN -> {
                        active = event.getPointerId(0)
                        contact('B', event.x, event.y)
                    }
                    MotionEvent.ACTION_MOVE -> {
                        val i = event.findPointerIndex(active)
                        if (i >= 0) {
                            for (h in 0 until event.historySize) {
                                contact('M', event.getHistoricalX(i, h), event.getHistoricalY(i, h))
                            }
                            contact('M', event.getX(i), event.getY(i))
                        }
                    }
                    MotionEvent.ACTION_UP, MotionEvent.ACTION_POINTER_UP -> {
                        val i = event.actionIndex
                        if (event.getPointerId(i) == active) contact('E', event.getX(i), event.getY(i))
                    }
                    MotionEvent.ACTION_CANCEL -> if (active >= 0) {
                        contact('C', point.x * bounds.width, point.y * bounds.height)
                    }
                }
                true
            },
    ) {
        drawRect(Color(0xFF101725))
        for (y in 16 until STAGE_HEIGHT step 16) for (x in 16 until STAGE_WIDTH step 16) {
            drawCircle(Color(0xFF364156), .8f * density, Offset(x * density, y * density))
        }
        // Only the rendered dot is inset. The trace preserves contacts at the edges.
        val inset = 10.dp.toPx()
        val x = (point.x * size.width).coerceIn(inset, size.width - inset)
        val y = (point.y * size.height).coerceIn(inset, size.height - inset)
        val line = Color(0xFF536079)
        drawLine(line, Offset(x, 0f), Offset(x, size.height), .5f * density)
        drawLine(line, Offset(0f, y), Offset(size.width, y), .5f * density)
        val top = if (y < 44.dp.toPx()) size.height - 36.dp.toPx() else 12.dp.toPx()
        drawRoundRect(
            Color(0xFF1F2A3E), Offset(12.dp.toPx(), top), Size(128.dp.toPx(), 24.dp.toPx()),
            CornerRadius(6.dp.toPx()),
        )
        text.textSize = 11.dp.toPx()
        val label = String.format(Locale.ROOT, "X %.3f   Y %.3f", x / size.width, y / size.height)
        val baseline = top + 12.dp.toPx() - (text.ascent() + text.descent()) / 2
        drawContext.canvas.nativeCanvas.drawText(label, 76.dp.toPx(), baseline, text)
        drawCircle(marker, 9.dp.toPx(), Offset(x, y))
    }
}
