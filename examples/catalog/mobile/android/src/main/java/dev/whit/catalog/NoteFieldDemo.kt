package dev.whit.catalog

import android.os.SystemClock
import android.util.Log
import android.view.inputmethod.EditorInfo
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.text.BasicTextField
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.ui.*
import androidx.compose.ui.focus.*
import androidx.compose.ui.platform.*
import androidx.compose.ui.semantics.*
import androidx.compose.ui.unit.dp
import kotlinx.coroutines.*
import uniffi.whit_catalog.*

/**
 * A title field over the generated NoteModel. Another screen changes the title
 * one second after the field first ends with [after], which an IME test types
 * and leaves unconfirmed. With [early], the conversion is also confirmed before
 * Compose can redraw the field. The log has each step in order.
 */
@OptIn(ExperimentalComposeUiApi::class)
@Composable
internal fun NoteFieldDemo(based: Boolean, after: String, early: Boolean) {
    val scope = rememberCoroutineScope()
    val notes = remember { Notes() }
    val outside = remember { notes.editor(1u).apply { edit(state().title, "", false) } }
    val model = remember { NoteModel(scope, { AutoCloseable {} }) { notes.editor(1u) } }
    val log = remember { mutableStateListOf<String>() }
    val focus = remember { FocusRequester() }
    val view = LocalView.current
    var changed by remember { mutableStateOf(false) }
    val start = remember { SystemClock.uptimeMillis() }
    fun note(event: String) {
        val line = "${SystemClock.uptimeMillis() - start} $event"
        Log.i("NoteField", line)
        log += line
    }
    DisposableEffect(Unit) {
        model.open()
        onDispose { model.close(); outside.close(); notes.close() }
    }
    LaunchedEffect(model.state != null) { if (model.state != null) focus.requestFocus() }
    fun typed(text: String) {
        note("typed $text saved ${outside.state().title}")
        if (!changed && text.endsWith(after)) {
            changed = true
            scope.launch {
                delay(1_000)
                outside.edit(outside.state().title, "Outside", false)
                note("changed")
                if (early) {
                    // The listener posts to this scope. A frame cannot run
                    // between its delivery and the next lines.
                    while (model.title != "Outside") yield()
                    note("early")
                    view.onCreateInputConnection(EditorInfo())!!.commitText("東京", 1)
                }
            }
        }
    }
    val shown = model.title
    LaunchedEffect(shown) { note("model $shown") }
    val held = remember { arrayOf("") }
    val drawn = remember { arrayOf("") }
    SideEffect { held[0] = shown }
    Column(
        Modifier.fillMaxSize().safeDrawingPadding().padding(16.dp).semantics { testTagsAsResourceId = true },
        verticalArrangement = Arrangement.spacedBy(8.dp),
    ) {
        BasicTextField(shown, {
            if (based) {
                model.editTitle(it, from = held[0])
                held[0] = it
            } else model.title = it
            typed(it)
        }, Modifier.fillMaxWidth().testTag("note-title").focusRequester(focus), singleLine = true,
            onTextLayout = {
                val text = it.layoutInput.text.text
                if (text != drawn[0]) note("drawn $text")
                drawn[0] = text
            })
        Text("Rust: ${model.state?.title}", Modifier.testTag("note-saved"))
        Text(log.takeLast(12).joinToString("\n"), Modifier.testTag("note-log"), style = MaterialTheme.typography.bodySmall)
    }
}
