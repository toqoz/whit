package whit.canvas

import androidx.compose.foundation.Canvas
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.absoluteOffset
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.wrapContentSize
import androidx.compose.runtime.Composable
import androidx.compose.runtime.key
import androidx.compose.runtime.remember
import androidx.compose.ui.AbsoluteAlignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clipToBounds
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.geometry.Size
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.semantics.isTraversalGroup
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.unit.IntOffset
import kotlin.math.roundToInt
import uniffi.whit_canvas.CanvasFrame
import uniffi.whit_canvas.CanvasLayer
import uniffi.whit_canvas.CanvasRect

val CanvasRect.width: Double get() = right - left
val CanvasRect.height: Double get() = bottom - top

/**
 * Draw a prepared frame at its measured pixel size. Apply the supplied modifier
 * to the slot's root and the reading index to its accessible control.
 * The single keyed call site keeps a slot alive across moves and reordering.
 */
@Composable
fun WhitCanvas(
    frame: CanvasFrame?,
    modifier: Modifier = Modifier,
    slot: @Composable (CanvasLayer.Slot, Modifier, Float) -> Unit,
) {
    Box(
        modifier.clipToBounds().semantics { isTraversalGroup = true },
        contentAlignment = AbsoluteAlignment.TopLeft,
    ) {
        if (frame == null) return@Box
        val order = remember(frame.readingOrder) {
            frame.readingOrder.withIndex().associate { it.value to it.index.toFloat() }
        }
        val density = LocalDensity.current
        frame.layers.forEachIndexed { index, layer ->
            // Slot IDs are strings. Only stateless paint runs use an integer key.
            key(frame.scope, (layer as? CanvasLayer.Slot)?.id ?: index) {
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
                    is CanvasLayer.Slot -> {
                        val r = layer.rect
                        val bounds = with(density) {
                            Modifier.absoluteOffset { IntOffset(r.left.roundToInt(), r.top.roundToInt()) }
                                .wrapContentSize(AbsoluteAlignment.TopLeft, unbounded = true)
                                .size(r.width.toFloat().toDp(), r.height.toFloat().toDp())
                                .clipToBounds()
                        }
                        slot(layer, bounds, order.getValue(layer.id))
                    }
                }
            }
        }
    }
}
