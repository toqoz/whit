package whit.tracing

import android.content.ClipData
import android.content.ClipDescription
import android.content.ClipboardManager
import android.os.Build
import android.os.PersistableBundle
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.semantics.LiveRegionMode
import androidx.compose.ui.semantics.liveRegion
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import androidx.compose.ui.window.Dialog
import androidx.compose.ui.window.DialogProperties

/** Place above content in a Box. No Activity or composition escapes into the sink. */
@Composable
fun WhitLogBox.Overlay() {
    val history by state.collectAsState()
    if (!history.visible) return
    val entries = history.entries
    val latest = entries.last()
    var selected by remember { mutableStateOf<Long?>(null) }
    val colors = MaterialTheme.colorScheme
    Box(Modifier.fillMaxSize().safeDrawingPadding(), contentAlignment = Alignment.BottomCenter) {
        Surface(
            modifier = Modifier.padding(12.dp).widthIn(max = 560.dp).fillMaxWidth(),
            color = if (latest.title == "Warning") colors.tertiaryContainer else colors.errorContainer,
            shape = RoundedCornerShape(12.dp),
            shadowElevation = 6.dp,
        ) {
            Row(verticalAlignment = Alignment.CenterVertically) {
                Column(
                    Modifier.weight(1f)
                        .semantics { liveRegion = LiveRegionMode.Polite }
                        .clickable(onClickLabel = "Show details") { selected = latest.id }
                        .padding(12.dp),
                ) {
                    Text("Whit LogBox  ·  ${latest.title}  ·  ${entries.size}", style = MaterialTheme.typography.labelLarge)
                    Text(latest.message, maxLines = 2, overflow = TextOverflow.Ellipsis)
                }
                TextButton(onClick = ::dismiss) { Text("Hide") }
            }
        }
    }
    val id = selected ?: return
    // Keep reading the same report when another arrives, unless it was evicted.
    val index = entries.indexOfFirst { it.id == id }.takeIf { it >= 0 } ?: entries.lastIndex
    val event = entries[index]
    var expanded by remember(event.id) { mutableStateOf(false) }
    var showEarlier by remember(event.id) { mutableStateOf(false) }
    var copied by remember(event.id, event.frames.size) { mutableStateOf(false) }
    val close = { selected = null }
    Dialog(onDismissRequest = close, properties = DialogProperties(usePlatformDefaultWidth = false)) {
        Surface(
            modifier = Modifier.safeDrawingPadding().padding(12.dp).widthIn(max = 600.dp)
                .fillMaxWidth().fillMaxHeight(0.9f),
            shape = RoundedCornerShape(20.dp),
        ) {
            Column(Modifier.padding(horizontal = 14.dp, vertical = 8.dp)) {
                Row(verticalAlignment = Alignment.CenterVertically) {
                    TextButton({ selected = entries[index - 1].id }, enabled = index > 0) { Text("Previous") }
                    Spacer(Modifier.weight(1f))
                    Text("${index + 1} of ${entries.size}")
                    Spacer(Modifier.weight(1f))
                    TextButton({ selected = entries[index + 1].id }, enabled = index < entries.lastIndex) { Text("Next") }
                }
                HorizontalDivider()
                key(event.id) {
                    LazyColumn(Modifier.weight(1f).fillMaxWidth(), verticalArrangement = Arrangement.spacedBy(8.dp)) {
                        item { Text(event.title, style = MaterialTheme.typography.titleMedium) }
                        item { Text(event.message, style = MaterialTheme.typography.titleLarge) }
                        if (event.location.isNotEmpty()) {
                            item { Text(event.location, fontFamily = FontFamily.Monospace) }
                        }
                        if (event.frames.isNotEmpty()) {
                            item {
                                TextButton(onClick = { expanded = !expanded }) {
                                    Text("Rust backtrace (${event.frames.size})")
                                }
                            }
                            if (expanded) {
                                val earlier = event.leadingFrameCount
                                if (earlier > 0) {
                                    item {
                                        TextButton(onClick = { showEarlier = !showEarlier }) {
                                            val action = if (showEarlier) "Hide" else "Show"
                                            Text("$action earlier frames ($earlier)")
                                        }
                                    }
                                }
                                items(if (showEarlier) event.frames else event.frames.drop(earlier)) { frame ->
                                    Text(
                                        displayFrame(frame),
                                        fontFamily = FontFamily.Monospace,
                                        style = MaterialTheme.typography.bodySmall,
                                    )
                                }
                            }
                        }
                    }
                }
                HorizontalDivider()
                val context = LocalContext.current
                Row(Modifier.fillMaxWidth(), horizontalArrangement = Arrangement.SpaceBetween) {
                    TextButton(onClick = {
                        val clip = ClipData.newPlainText("Whit report", event.text())
                        if (Build.VERSION.SDK_INT >= 33) {
                            clip.description.extras = PersistableBundle().apply {
                                putBoolean(ClipDescription.EXTRA_IS_SENSITIVE, true)
                            }
                        }
                        context.getSystemService(ClipboardManager::class.java)?.let {
                            it.setPrimaryClip(clip)
                            copied = true
                        }
                    }) { Text(if (copied) "Copied" else "Copy") }
                    TextButton(onClick = { selected = null; clear() }) { Text("Clear all") }
                    TextButton(onClick = close) { Text("Close") }
                }
            }
        }
    }
}
