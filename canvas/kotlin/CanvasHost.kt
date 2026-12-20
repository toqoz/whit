package whit.canvas

import androidx.compose.foundation.gestures.awaitEachGesture
import androidx.compose.foundation.gestures.awaitFirstDown
import androidx.compose.runtime.*
import androidx.compose.ui.Modifier
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.input.pointer.PointerEventPass
import androidx.compose.ui.input.pointer.pointerInput
import androidx.compose.ui.layout.onGloballyPositioned
import androidx.compose.ui.layout.onSizeChanged
import androidx.compose.ui.layout.positionInWindow
import androidx.compose.ui.platform.LocalWindowInfo
import androidx.compose.ui.unit.IntSize
import kotlin.math.abs
import uniffi.whit_canvas.CanvasFrame

/** A screen and its latest complete output. All updates run on the UI thread. */
class CanvasHost<S : AutoCloseable, F : Any> internal constructor(
    private var screen: S?,
    private val frameOf: (F) -> CanvasFrame,
    private val resize: S.(Double, Double, Double) -> F?,
    private val adopt: S.(Long) -> F?,
    private val reconnect: S.() -> F?,
    private val stop: S.() -> F?,
) {
    private var paused = false
    var frame by mutableStateOf<F?>(null)
        private set
    val canvas: CanvasFrame? get() = frame?.let(frameOf)

    /** Apply the screen's reply immediately. A null reply leaves the mounted tree intact. */
    fun update(request: S.() -> F?) {
        screen?.request()?.let { frame = it }
    }

    internal fun measure(size: IntSize) =
        update { resize(size.width.toDouble(), size.height.toDouble(), 1.0) }

    internal fun begin(request: S.() -> Long) = screen?.request() ?: 0L

    internal fun commit(revision: Long?) {
        if (paused) {
            paused = false
            update(reconnect)
        } else if (revision != null && revision == canvas?.revision) {
            update { adopt(revision) }
        }
    }

    internal fun pause() {
        if (paused) return
        paused = true
        update(stop)
    }

    internal fun dispose() {
        val current = screen ?: return
        screen = null
        current.use { if (!paused) it.stop() }
    }
}

/**
 * Own one screen for the lifetime of this composition. Supply generated method
 * references and use [canvasViewport] on the stage. Use a Compose key to switch
 * screens. Reattachment requests a complete frame while preserving slot scope.
 */
@Composable
fun <S : AutoCloseable, F : Any> rememberCanvasHost(
    create: () -> S,
    frameOf: (F) -> CanvasFrame,
    resize: S.(Double, Double, Double) -> F?,
    adopt: S.(Long) -> F?,
    reconnect: S.() -> F?,
    stop: S.() -> F?,
): CanvasHost<S, F> {
    val host = remember { CanvasHost(create(), frameOf, resize, adopt, reconnect, stop) }
    DisposableEffect(host) { onDispose { host.dispose() } }
    return host
}

/** Measure and acknowledge one stage. The screen may outlive this subtree. */
@Composable
fun Modifier.canvasViewport(host: CanvasHost<*, *>): Modifier {
    val active = LocalWindowInfo.current.isWindowFocused
    val revision = host.canvas?.revision
    DisposableEffect(host) { onDispose { host.pause() } }
    // Adoption can return a deferred change, including the final drag position.
    LaunchedEffect(host, active, revision) {
        if (active) host.commit(revision) else host.pause()
    }
    return onSizeChanged(remember(host) { host::measure })
}

/**
 * Attach to the stage for a moving control, or give a fixed slot's [origin] in
 * stage pixels. A reorder or a new pose changes the mounted revision without
 * restarting the gesture. Focus loss, scroll and scope changes cancel it.
 */
@Composable
fun <S : AutoCloseable, F : Any> Modifier.horizontalCanvasInput(
    host: CanvasHost<S, F>,
    begin: S.(Long, Double, Double) -> Long,
    drag: S.(Long, Long, Double) -> F?,
    endDrag: S.(Long, Long, Double) -> F?,
    cancel: S.(Long) -> F?,
    origin: Offset = Offset.Zero,
    tap: (S.(Long, Long, Double, Double) -> F?)? = null,
): Modifier {
    val frame = host.canvas ?: return this
    val shown by rememberUpdatedState(frame.revision)
    val currentTap by rememberUpdatedState(tap)
    val active = LocalWindowInfo.current.isWindowFocused
    var windowOrigin by remember { mutableStateOf(Offset.Unspecified) }
    return onGloballyPositioned { windowOrigin = it.positionInWindow() }
        .pointerInput(host, frame.scope, origin, windowOrigin, active) {
            if (!active) return@pointerInput
            awaitEachGesture {
                val down = awaitFirstDown()
                val start = origin + down.position
                val op = host.begin { begin(shown, start.x.toDouble(), start.y.toDouble()) }
                if (op == 0L) return@awaitEachGesture
                var dragging = false
                var finished = false
                try {
                    while (true) {
                        val change = awaitPointerEvent().changes.singleOrNull() ?: break
                        if (change.id != down.id || change.isConsumed) break
                        val delta = change.position - down.position
                        if (!dragging && delta.getDistance() >= viewConfiguration.touchSlop) {
                            if (abs(delta.y) >= abs(delta.x)) break // Let the parent scroll.
                            dragging = true
                        }
                        val p = origin + change.position
                        if (!change.pressed) {
                            change.consume()
                            val finishTap = currentTap
                            host.update {
                                when {
                                    dragging -> endDrag(op, shown, p.x.toDouble())
                                    finishTap != null -> finishTap(op, shown, p.x.toDouble(), p.y.toDouble())
                                    else -> cancel(op)
                                }
                            }
                            finished = true
                            break
                        }
                        if (dragging) {
                            change.consume()
                            host.update { drag(op, shown, p.x.toDouble()) }
                        } else if (awaitPointerEvent(PointerEventPass.Final).changes.any { it.isConsumed }) break
                    }
                } finally {
                    if (!finished) host.update { cancel(op) }
                }
            }
        }
}
