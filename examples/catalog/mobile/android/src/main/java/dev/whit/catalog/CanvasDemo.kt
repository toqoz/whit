package dev.whit.catalog

import android.view.Surface
import androidx.compose.foundation.AndroidEmbeddedExternalSurface
import androidx.compose.foundation.Canvas
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.ui.AbsoluteAlignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clipToBounds
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.geometry.Size
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.semantics.*
import androidx.compose.ui.text.input.TextFieldValue
import androidx.compose.ui.unit.IntOffset
import androidx.compose.ui.unit.dp
import kotlin.math.roundToInt
import kotlinx.coroutines.delay
import uniffi.whit_catalog.CanvasFrame
import uniffi.whit_catalog.CanvasLayer
import uniffi.whit_catalog.CanvasSlot
import uniffi.whit_catalog.canvasFrame

@Composable
internal fun CanvasDemo() {
    var inFront by remember { mutableStateOf(true) }
    var scheduled by remember { mutableStateOf(false) }
    var surfaces by remember { mutableIntStateOf(0) }
    var taps by remember { mutableIntStateOf(0) }

    // Leave focus with the field while the IME is composing text.
    LaunchedEffect(scheduled) {
        if (scheduled) {
            delay(5_000)
            inFront = !inFront
            scheduled = false
        }
    }
    Column(
        Modifier.fillMaxSize().safeDrawingPadding().imePadding()
            .verticalScroll(rememberScrollState()).padding(16.dp),
        verticalArrangement = Arrangement.spacedBy(12.dp),
    ) {
        Text("Canvas layers", style = MaterialTheme.typography.headlineSmall)
        Text("Panel taps: $taps   Surfaces created: $surfaces")
        BoxWithConstraints(
            Modifier.fillMaxWidth().height(240.dp).clipToBounds().semantics { isTraversalGroup = true },
            contentAlignment = AbsoluteAlignment.TopLeft,
        ) {
            val width = constraints.maxWidth
            val height = constraints.maxHeight
            // Keep the same slots mounted through a transient empty layout.
            var lastFrame by remember { mutableStateOf<CanvasFrame?>(null) }
            val next = remember(width, height, inFront) {
                canvasFrame(width.toDouble(), height.toDouble(), inFront)
            }
            if (next != null) SideEffect { lastFrame = next }
            val frame = next ?: lastFrame ?: return@BoxWithConstraints

            // Box paints siblings in emission order. Only the stateless runs use an index.
            frame.layers.forEachIndexed { index, layer ->
                key((layer as? CanvasLayer.Slot)?.id ?: index) {
                    when (layer) {
                        is CanvasLayer.Draw -> Canvas(Modifier.matchParentSize()) {
                            for (paint in layer.commands) {
                                val r = paint.rect
                                drawRect(
                                    Color(paint.argb.toInt()),
                                    Offset(r.left.toFloat(), r.top.toFloat()),
                                    Size(r.width.toFloat(), r.height.toFloat()),
                                )
                            }
                        }
                        is CanvasLayer.Slot -> DemoSlot(
                            layer, frame.readingOrder.indexOf(layer.id).toFloat(),
                            onCreated = { surfaces++ }, onTap = { taps++ },
                        )
                    }
                }
            }
        }
        Button(onClick = {
            scheduled = false
            inFront = !inFront
        }) { Text(if (inFront) "Move stripe behind" else "Bring stripe forward") }
        OutlinedButton(onClick = { scheduled = !scheduled }) {
            Text(if (scheduled) "Cancel switch" else "Switch in 5 seconds")
        }
        Text("Tap the stripe over the panel. Schedule a switch, then type without committing the text.")
    }
}

@Composable
private fun DemoSlot(layer: CanvasLayer.Slot, order: Float, onCreated: () -> Unit, onTap: () -> Unit) {
    val r = layer.rect
    val bounds = with(LocalDensity.current) {
        Modifier.absoluteOffset { IntOffset(r.left.roundToInt(), r.top.roundToInt()) }
            .size(r.width.toFloat().toDp(), r.height.toFloat().toDp())
            .clipToBounds()
    }
    when (layer.id) {
        CanvasSlot.PANEL -> Box(bounds) {
            AndroidEmbeddedExternalSurface(Modifier.matchParentSize()) {
                onSurface { surface, w, h ->
                    onCreated()
                    surface.onChanged { width, height -> drawPanel(surface, width, height) }
                    drawPanel(surface, w, h)
                }
            }
            Box(
                Modifier.matchParentSize().semantics {
                    contentDescription = "Teal panel"
                    traversalIndex = order
                }.clickable(role = Role.Button, onClick = onTap),
            )
        }
        CanvasSlot.ANSWER -> {
            var answer by remember { mutableStateOf(TextFieldValue()) }
            TextField(
                value = answer, onValueChange = { answer = it },
                modifier = bounds.semantics { traversalIndex = order },
                singleLine = true, label = { Text("Answer") },
            )
        }
    }
}

// Paint only on creation or resize. No background render loop outlives the surface.
private fun drawPanel(surface: Surface, width: Int, height: Int) {
    if (width <= 0 || height <= 0 || !surface.isValid) return
    val canvas = surface.lockHardwareCanvas()
    try {
        canvas.drawColor(0xFF086769.toInt())
    } finally {
        surface.unlockCanvasAndPost(canvas)
    }
}
