package dev.whit.catalog

import android.animation.ValueAnimator
import android.graphics.Paint
import android.graphics.Path
import android.os.SystemClock.uptimeMillis
import androidx.compose.foundation.AndroidEmbeddedExternalSurface
import androidx.compose.foundation.gestures.awaitEachGesture
import androidx.compose.foundation.gestures.awaitFirstDown
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.input.pointer.PointerEventPass
import androidx.compose.ui.input.pointer.pointerInput
import androidx.compose.ui.layout.onGloballyPositioned
import androidx.compose.ui.layout.onSizeChanged
import androidx.compose.ui.layout.positionInWindow
import androidx.compose.ui.platform.*
import androidx.compose.ui.semantics.*
import androidx.compose.ui.text.input.TextFieldValue
import androidx.compose.ui.unit.IntSize
import androidx.compose.ui.unit.dp
import kotlin.math.abs
import kotlinx.coroutines.delay
import uniffi.whit_canvas.CanvasFrame
import uniffi.whit_canvas.CanvasRect
import uniffi.whit_catalog.*
import whit.canvas.WhitCanvas

// All calls, including disposal and pointer cancellation, run on the UI thread.
internal class CanvasHost<S : AutoCloseable, F : Any>(private var screen: S?) {
    var frame by mutableStateOf<F?>(null)
        private set

    fun update(request: S.() -> F?) {
        screen?.request()?.let { frame = it }
    }

    fun begin(request: S.() -> Long) = screen?.request() ?: 0L

    fun close() {
        screen?.close()
        screen = null
    }
}

@Composable
internal fun <S : AutoCloseable, F : Any> rememberCanvasHost(
    create: () -> S, frameOf: (F) -> CanvasFrame,
    adopt: S.(Long) -> F?, reconnect: S.() -> F?,
): CanvasHost<S, F> {
    val host = remember { CanvasHost<S, F>(create()) }
    DisposableEffect(host) { onDispose { host.close() } }
    val revision = host.frame?.let(frameOf)?.revision
    val active = LocalWindowInfo.current.isWindowFocused
    var disconnected by remember { mutableStateOf(false) }
    // Acknowledge only committed revisions. A lost candidate must not block
    // delivery on reattachment. The replacement keeps the same slot scope.
    LaunchedEffect(active, revision) {
        if (!active) {
            disconnected = true
        } else if (disconnected) {
            disconnected = false
            host.update(reconnect)
        } else if (revision != null && revision == host.frame?.let(frameOf)?.revision) {
            host.update { adopt(revision) }
        }
    }
    return host
}

@Composable
internal fun CanvasDemo() {
    val host = rememberCanvasHost(
        ::PrismScreen, PrismFrame::canvas, PrismScreen::adopt, PrismScreen::reconnect,
    )
    val frame = host.frame
    val active = LocalWindowInfo.current.isWindowFocused
    val focus = LocalFocusManager.current
    val keyboard = LocalSoftwareKeyboardController.current
    var scheduled by remember { mutableStateOf(false) }
    var surfaces by remember { mutableIntStateOf(0) }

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
        WhitCanvas(
            frame?.canvas,
            line.aspectRatio(1.5f).clip(RoundedCornerShape(16.dp))
                .onSizeChanged { host.update { resize(it.width.toDouble(), it.height.toDouble(), 1.0) } },
        ) { layer, bounds, order ->
            when (layer.id) {
                "panel" -> Box(bounds) {
                    checkNotNull(frame)
                    PrismSurface(frame.triangles) { surfaces++ }
                    PrismInput(host, frame, layer.rect, order)
                }
                "answer" -> {
                    var answer by remember { mutableStateOf(TextFieldValue()) }
                    TextField(
                        value = answer, onValueChange = { answer = it },
                        modifier = bounds.semantics { traversalIndex = order },
                        singleLine = true, label = { Text("Answer") },
                    )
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

@Composable
private fun BoxScope.PrismInput(
    host: CanvasHost<PrismScreen, PrismFrame>, frame: PrismFrame, rect: CanvasRect, order: Float,
) {
    val scope = frame.canvas.scope
    Box(
        Modifier.matchParentSize().semantics {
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
        }.horizontalInput(
            frame.canvas, Offset(rect.left.toFloat(), rect.top.toFloat()),
            begin = { rev, p -> host.begin { begin(rev, p.x.toDouble(), p.y.toDouble()) } },
            move = { op, x -> host.update { drag(op, x) } },
            end = { op, x -> host.update { endDrag(op, x) } },
            cancel = { op -> host.update { cancel(op) } },
            tap = { op, rev, p ->
                host.update {
                    finishTap(op, rev, p.x.toDouble(), p.y.toDouble(),
                        uptimeMillis(), !ValueAnimator.areAnimatorsEnabled())
                }
            },
        ),
    )
}

// Attach to a stable input region. For a moving thumb the region is the entire
// stage, so a new thumb position never changes the pointer's coordinate basis.
@Composable
internal fun Modifier.horizontalInput(
    frame: CanvasFrame,
    origin: Offset = Offset.Zero,
    begin: (Long, Offset) -> Long,
    move: (Long, Double) -> Unit,
    end: (Long, Double) -> Unit,
    cancel: (Long) -> Unit,
    tap: ((Long, Long, Offset) -> Unit)? = null,
): Modifier {
    val shown by rememberUpdatedState(frame.revision)
    val active = LocalWindowInfo.current.isWindowFocused
    var windowOrigin by remember { mutableStateOf(Offset.Unspecified) }
    return onGloballyPositioned { windowOrigin = it.positionInWindow() }
        .pointerInput(frame.scope, origin, windowOrigin, active) {
            if (!active) return@pointerInput
            awaitEachGesture {
                val down = awaitFirstDown()
                val op = begin(shown, origin + down.position)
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
                            if (dragging) end(op, p.x.toDouble())
                            else if (tap != null) tap(op, shown, p)
                            else cancel(op)
                            finished = true
                            break
                        }
                        if (dragging) {
                            change.consume()
                            move(op, p.x.toDouble())
                        } else if (awaitPointerEvent(PointerEventPass.Final).changes.any { it.isConsumed }) break
                    }
                } finally {
                    if (!finished) cancel(op)
                }
            }
        }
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
