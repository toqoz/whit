package dev.whit.catalog

import androidx.compose.foundation.layout.*
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.focus.onFocusChanged
import androidx.compose.ui.layout.onSizeChanged
import androidx.compose.ui.platform.*
import androidx.compose.ui.semantics.*
import androidx.compose.ui.text.input.TextFieldValue
import androidx.compose.ui.tooling.preview.Preview
import androidx.compose.ui.unit.dp
import kotlinx.coroutines.delay
import uniffi.whit_canvas.CanvasFrame
import uniffi.whit_catalog.FieldsFrame
import uniffi.whit_catalog.FieldsScreen
import whit.canvas.WhitCanvas

@Composable
internal fun FieldsDemo() {
    val host = rememberCanvasHost(
        ::FieldsScreen, FieldsFrame::canvas, FieldsScreen::adopt, FieldsScreen::reconnect,
    )
    val frame = host.frame
    val active = LocalWindowInfo.current.isWindowFocused
    val focus = LocalFocusManager.current
    val keyboard = LocalSoftwareKeyboardController.current
    var editingFirst by remember { mutableStateOf(false) }
    var scheduled by remember { mutableStateOf(false) }

    fun dismiss() {
        focus.clearFocus(force = true)
        keyboard?.hide()
    }

    LaunchedEffect(active, scheduled) {
        if (!active) {
            scheduled = false
            host.update { stop() }
        } else if (scheduled) {
            delay(5_000)
            host.update { swap() }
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
            Text("Fields", Modifier.weight(1f), style = MaterialTheme.typography.headlineLarge)
            Text("Split: ${frame?.split ?: 0}", style = MaterialTheme.typography.titleMedium)
        }
        Row(line, horizontalArrangement = Arrangement.spacedBy(8.dp)) {
            Button(onClick = {
                scheduled = false
                host.update { swap() }
            }) { Text("Swap") }
            OutlinedButton(onClick = {
                scheduled = false
                if (editingFirst) dismiss()
                host.update { toggleFirst() }
            }) { Text(if (frame?.showFirst == false) "Show A" else "Hide A") }
            OutlinedButton(onClick = {
                scheduled = false
                dismiss()
                host.update { reset() }
            }) { Text("Reset") }
        }
        val stage = line.aspectRatio(1.5f).onSizeChanged {
            host.update { resize(it.width.toDouble(), it.height.toDouble(), 1.0) }
        }
        val input = if (frame == null) Modifier else Modifier.horizontalInput(
            frame.canvas,
            begin = { rev, p -> host.begin { begin(rev, p.x.toDouble(), p.y.toDouble()) } },
            move = { op, x -> host.update { drag(op, x) } },
            end = { op, x -> host.update { endDrag(op, x) } },
            cancel = { op -> host.update { cancel(op) } },
        )
        FieldsStage(
            frame?.canvas, frame?.split ?: 0, stage.then(input),
            onFirstFocus = { editingFirst = it },
            adjust = { scope, delta -> host.update { adjust(scope, delta) } },
        )
        OutlinedButton(modifier = line, onClick = { scheduled = !scheduled }) {
            Text(if (scheduled) "Cancel swap" else "Swap in 5 seconds")
        }
        Text("Drag the divider. Schedule a swap, then keep typing as the fields change places.", line)
    }
}

@Composable
private fun FieldsStage(
    frame: CanvasFrame?, split: Int, modifier: Modifier,
    onFirstFocus: (Boolean) -> Unit, adjust: (Long, Int) -> Unit,
) {
    WhitCanvas(
        frame, modifier.clip(RoundedCornerShape(16.dp)).semantics { testTagsAsResourceId = true },
    ) { layer, bounds, order ->
        when (layer.id) {
            "a", "b" -> {
                var value by remember { mutableStateOf(TextFieldValue()) }
                TextField(
                    value = value, onValueChange = { value = it }, singleLine = true,
                    label = { Text(if (layer.id == "a") "Field A" else "Field B") },
                    modifier = bounds.testTag("field-${layer.id}").semantics { traversalIndex = order }
                        .onFocusChanged { if (layer.id == "a") onFirstFocus(it.isFocused) },
                )
            }
            "divider" -> {
                val scope = checkNotNull(frame).scope
                Surface(
                    bounds.testTag("divider").semantics {
                        contentDescription = "Divider"
                        stateDescription = "$split of 10"
                        traversalIndex = order
                        customActions = listOf(
                            CustomAccessibilityAction("Move left") { adjust(scope, -1); true },
                            CustomAccessibilityAction("Move right") { adjust(scope, 1); true },
                        )
                    },
                    color = MaterialTheme.colorScheme.primary,
                    shape = CircleShape,
                ) {
                    Box(contentAlignment = Alignment.Center) {
                        Text("↔", Modifier.clearAndSetSemantics {}, style = MaterialTheme.typography.titleLarge)
                    }
                }
            }
        }
    }
}

// Prepared for a 720 x 480 pixel viewport. Layoutlib never starts a Rust screen.
@Preview(device = "spec:width=360dp,height=240dp,dpi=320", showBackground = true)
@Composable
private fun FieldsPreview() {
    MaterialTheme {
        if (LocalDensity.current.density != 2f) {
            Text("Use a 320 dpi preview for this frame.")
        } else {
            FieldsStage(fieldsPreviewFrame, 5, Modifier.size(360.dp, 240.dp), {}, { _, _ -> })
        }
    }
}
