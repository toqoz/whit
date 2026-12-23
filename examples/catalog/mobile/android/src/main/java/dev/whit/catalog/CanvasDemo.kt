package dev.whit.catalog

import android.animation.ValueAnimator
import android.graphics.Paint
import android.graphics.Path
import android.os.SystemClock.uptimeMillis
import androidx.compose.foundation.AndroidEmbeddedExternalSurface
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
import androidx.compose.ui.platform.*
import androidx.compose.ui.semantics.*
import androidx.compose.ui.text.input.TextFieldValue
import androidx.compose.ui.unit.IntSize
import androidx.compose.ui.unit.dp
import kotlinx.coroutines.delay
import uniffi.whit_canvas.CanvasRect
import uniffi.whit_catalog.*
import whit.canvas.*

@Composable
internal fun CanvasDemo() {
    val host = rememberCanvasHost(
        ::PrismScreen, PrismFrame::canvas, PrismScreen::resize,
        PrismScreen::adopt, PrismScreen::reconnect, PrismScreen::stop,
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
                .canvasViewport(host),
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
        }.horizontalCanvasInput(
            host, PrismScreen::begin, PrismScreen::drag, PrismScreen::endDrag, PrismScreen::cancel,
            origin = Offset(rect.left.toFloat(), rect.top.toFloat()),
            tap = { op, revision, x, y ->
                finishTap(op, revision, x, y, uptimeMillis(), !ValueAnimator.areAnimatorsEnabled())
            },
        ),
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
