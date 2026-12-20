package dev.whit.catalog

import android.animation.ValueAnimator
import android.graphics.Paint
import android.graphics.Path
import android.os.SystemClock.uptimeMillis
import androidx.compose.foundation.AndroidEmbeddedExternalSurface
import androidx.compose.foundation.Canvas
import androidx.compose.foundation.gestures.awaitEachGesture
import androidx.compose.foundation.gestures.awaitFirstDown
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.ui.AbsoluteAlignment
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.draw.clipToBounds
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.geometry.Size
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.input.pointer.PointerEventPass
import androidx.compose.ui.input.pointer.pointerInput
import androidx.compose.ui.layout.onGloballyPositioned
import androidx.compose.ui.layout.onSizeChanged
import androidx.compose.ui.layout.positionInWindow
import androidx.compose.ui.platform.*
import androidx.compose.ui.semantics.*
import androidx.compose.ui.text.input.TextFieldValue
import androidx.compose.ui.unit.IntOffset
import androidx.compose.ui.unit.IntSize
import androidx.compose.ui.unit.dp
import kotlin.math.abs
import kotlin.math.roundToInt
import kotlinx.coroutines.delay
import uniffi.whit_catalog.*

// All calls, including disposal and pointer cancellation, run on the UI thread.
private class CanvasHost {
    private var screen: CanvasScreen? = CanvasScreen()
    var frame by mutableStateOf<CanvasFrame?>(null)
        private set

    fun update(request: CanvasScreen.() -> CanvasFrame?) {
        screen?.request()?.let { frame = it }
    }

    fun begin(revision: Long, p: Offset) =
        screen?.begin(revision, p.x.toDouble(), p.y.toDouble()) ?: 0L

    fun close() {
        screen?.close()
        screen = null
    }
}

@Composable
internal fun CanvasDemo() {
    val host = remember { CanvasHost() }
    DisposableEffect(host) { onDispose { host.close() } }
    val frame = host.frame
    val active = LocalWindowInfo.current.isWindowFocused
    val focus = LocalFocusManager.current
    val keyboard = LocalSoftwareKeyboardController.current
    var scheduled by remember { mutableStateOf(false) }
    var surfaces by remember { mutableIntStateOf(0) }

    // Acknowledge only after composition commits. An update while waiting may
    // already have produced the next frame, including a drag's final position.
    LaunchedEffect(frame?.revision) {
        if (frame != null) host.update { adopt(frame.revision) }
    }
    LaunchedEffect(active, frame?.animating) {
        if (!active) {
            scheduled = false
            host.update { stop() }
        } else {
            while (host.frame?.animating == true) {
                withFrameNanos { host.update { tick(uptimeMillis(), !ValueAnimator.areAnimatorsEnabled()) } }
            }
        }
    }
    LaunchedEffect(scheduled) {
        if (scheduled) {
            delay(5_000)
            if (scheduled) host.update { toggle() }
            scheduled = false
        }
    }

    Column(
        Modifier.fillMaxSize().safeDrawingPadding().imePadding()
            .verticalScroll(rememberScrollState()).padding(16.dp),
        horizontalAlignment = Alignment.CenterHorizontally,
        verticalArrangement = Arrangement.spacedBy(12.dp),
    ) {
        val line = Modifier.widthIn(max = 480.dp).fillMaxWidth()
        Row(line, verticalAlignment = Alignment.CenterVertically) {
            Text("Prism", Modifier.weight(1f), style = MaterialTheme.typography.headlineLarge)
            Text("Angle: ${(frame?.angle ?: 0) * 30}°", style = MaterialTheme.typography.titleMedium)
        }
        Text("Panel taps: ${frame?.taps ?: 0}   Surfaces created: $surfaces", line)
        Box(
            line.aspectRatio(1.5f).clip(RoundedCornerShape(16.dp)).semantics { isTraversalGroup = true }
                .onSizeChanged { host.update { resize(it.width.toDouble(), it.height.toDouble(), 1.0) } },
            contentAlignment = AbsoluteAlignment.TopLeft,
        ) {
            if (frame != null) Layers(frame) { layer, bounds, order ->
                when (layer.id) {
                    CanvasSlot.PANEL -> Box(bounds) {
                        PrismSurface(frame.triangles) { surfaces++ }
                        PrismInput(host, frame, layer.rect, order, active)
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
        }
        Text("Tap the prism to turn it, or drag sideways. Try tapping through the gold stripe.", line)
        Row(line, horizontalArrangement = Arrangement.spacedBy(8.dp)) {
            Button(modifier = Modifier.weight(1f), onClick = {
                scheduled = false
                host.update { toggle() }
            }) { Text(if (frame?.front != false) "Move stripe behind" else "Bring stripe forward") }
            OutlinedButton(onClick = {
                scheduled = false
                focus.clearFocus(force = true)
                keyboard?.hide()
                host.update { reset() }
            }) { Text("Reset") }
        }
        OutlinedButton(modifier = line, onClick = { scheduled = !scheduled }) {
            Text(if (scheduled) "Cancel switch" else "Switch in 5 seconds")
        }
        Text("Schedule a switch, then type in the field without committing the text.", line)
    }
}

// Every slot stays at one keyed call site. Only stateless canvas runs use their rank.
@Composable
private fun BoxScope.Layers(
    frame: CanvasFrame,
    slot: @Composable (CanvasLayer.Slot, Modifier, Float) -> Unit,
) {
    frame.layers.forEachIndexed { index, layer ->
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
                    val bounds = with(LocalDensity.current) {
                        Modifier.absoluteOffset { IntOffset(r.left.roundToInt(), r.top.roundToInt()) }
                            .size(r.width.toFloat().toDp(), r.height.toFloat().toDp())
                            .clipToBounds()
                    }
                    slot(layer, bounds, frame.readingOrder.indexOf(layer.id).toFloat())
                }
            }
        }
    }
}

@Composable
private fun BoxScope.PrismInput(
    host: CanvasHost, frame: CanvasFrame, rect: CanvasRect, order: Float, active: Boolean,
) {
    val shown by rememberUpdatedState(frame.revision)
    val scope = frame.scope
    var windowOrigin by remember { mutableStateOf(Offset.Unspecified) }
    Box(
        Modifier.matchParentSize().onGloballyPositioned { windowOrigin = it.positionInWindow() }.semantics {
            contentDescription = "Prism panel"
            stateDescription = "${frame.angle * 30} degrees"
            role = Role.Button
            traversalIndex = order
            onClick("Turn prism") {
                host.update { activate(scope, uptimeMillis(), !ValueAnimator.areAnimatorsEnabled()) }
                true
            }
            customActions = listOf(
                CustomAccessibilityAction("Decrease angle") {
                    host.update { adjust(scope, -1) }
                    true
                },
                CustomAccessibilityAction("Increase angle") {
                    host.update { adjust(scope, 1) }
                    true
                },
            )
        }.pointerInput(rect, windowOrigin, active) {
            if (!active) return@pointerInput
            // Track one pointer in stage coordinates. A new rect cancels the
            // operation, a newer pose on the same panel does not.
            val origin = Offset(rect.left.toFloat(), rect.top.toFloat())
            awaitEachGesture {
                val down = awaitFirstDown()
                val op = host.begin(shown, origin + down.position)
                if (op == 0L) return@awaitEachGesture
                var dragging = false
                var finished = false
                try {
                    while (true) {
                        val change = awaitPointerEvent().changes.singleOrNull() ?: break
                        if (change.id != down.id || change.isConsumed) break
                        val delta = change.position - down.position
                        if (!dragging && delta.getDistance() >= viewConfiguration.touchSlop) {
                            if (abs(delta.y) >= abs(delta.x)) break // Let the column scroll.
                            dragging = true
                        }
                        val p = origin + change.position
                        if (!change.pressed) {
                            change.consume()
                            host.update {
                                if (dragging) endDrag(op, p.x.toDouble())
                                else finishTap(op, shown, p.x.toDouble(), p.y.toDouble(),
                                    uptimeMillis(), !ValueAnimator.areAnimatorsEnabled())
                            }
                            finished = true
                            break
                        }
                        if (dragging) {
                            change.consume()
                            host.update { drag(op, p.x.toDouble()) }
                        } else if (awaitPointerEvent(PointerEventPass.Final).changes.any { it.isConsumed }) break
                    }
                } finally {
                    if (!finished) host.update { cancel(op) }
                }
            }
        },
    )
}

@Composable
private fun BoxScope.PrismSurface(mesh: List<CanvasTriangle>, onCreated: () -> Unit) {
    val current by rememberUpdatedState(mesh)
    AndroidEmbeddedExternalSurface(Modifier.matchParentSize()) {
        onSurface { surface, width, height ->
            onCreated()
            val paint = Paint(Paint.ANTI_ALIAS_FLAG)
            val path = Path()
            var size by mutableStateOf(IntSize(width, height))
            surface.onChanged { w, h -> size = IntSize(w, h) }
            // Compose cancels this collector when the surface is destroyed.
            // There is no render loop and no retained handle to a past surface.
            snapshotFlow { size to current }.collect { (bounds, triangles) ->
                if (bounds.width <= 0 || bounds.height <= 0 || !surface.isValid) return@collect
                val canvas = surface.lockHardwareCanvas()
                try {
                    canvas.drawColor(0xFF123047.toInt())
                    for (t in triangles) {
                        path.rewind()
                        path.moveTo(t.ax * canvas.width, t.ay * canvas.height)
                        path.lineTo(t.bx * canvas.width, t.by * canvas.height)
                        path.lineTo(t.cx * canvas.width, t.cy * canvas.height)
                        path.close()
                        paint.color = t.argb.toInt()
                        canvas.drawPath(path, paint)
                    }
                } finally {
                    surface.unlockCanvasAndPost(canvas)
                }
            }
        }
    }
}
