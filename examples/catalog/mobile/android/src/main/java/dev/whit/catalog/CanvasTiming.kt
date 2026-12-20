package dev.whit.catalog

import android.util.Log
import androidx.compose.foundation.background
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.requiredSize
import androidx.compose.runtime.*
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.platform.LocalDensity
import uniffi.whit_canvas.CanvasFrame
import uniffi.whit_canvas.CanvasLayer
import uniffi.whit_catalog.canvasLoad
import whit.canvas.WhitCanvas

// Debug emulator smoke test. Measure Compose clock intervals, not GPU time.
// Alternate two preloaded Rust frames to exclude generation and FFI from the loop.
@Composable
internal fun CanvasTiming() {
    var frame by remember { mutableStateOf<CanvasFrame?>(null) }
    val stage = with(LocalDensity.current) { Modifier.requiredSize(720.toDp(), 480.toDp()) }
    WhitCanvas(frame, stage) { _, bounds, _ ->
        Box(bounds.background(Color.White))
    }
    LaunchedEffect(Unit) {
        for (slots in listOf(0, 1, 16, 64, 256)) {
            for (alternate in listOf(false, true)) {
                if (alternate && slots == 0) continue
                val phases = List(2) { canvasLoad(slots, alternate, it) }
                check(phases[0].layers != phases[1].layers)
                val draws = phases.first().layers.filterIsInstance<CanvasLayer.Draw>()
                check(draws.sumOf { it.commands.size } == 256)
                check(phases.first().layers.size == slots + draws.size)
                val intervals = LongArray(100)
                var previous = 0L
                for (i in -12..intervals.lastIndex) {
                    val now = withFrameNanos { timestamp ->
                        frame = phases[i and 1]
                        timestamp
                    }
                    if (i >= 0) intervals[i] = (now - previous) / 1_000
                    previous = now
                }
                intervals.sort()
                val order = if (alternate) "interleaved" else "grouped"
                Log.i("WhitCanvasTiming", "slots=$slots order=$order runs=${draws.size} " +
                    "p50/p95/p99 us=${intervals[49]}/${intervals[94]}/${intervals[98]}")
            }
        }
    }
}
