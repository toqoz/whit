package dev.whit.catalog

import android.util.Log
import android.view.View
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
import kotlinx.coroutines.flow.first
import whit.query.rememberEdit

/** A hand-written model that keeps a change the edit had not seen. */
private class NoteDraft {
    var text by mutableStateOf("")
    var busy = false

    fun editText(new: String, from: String): Boolean {
        if (busy || from != text) {
            note("refused $new")
            return false
        }
        text = new
        note("typed $new")
        return true
    }
}

private fun note(event: String) = Log.i("NoteField", event)

/**
 * A field that another screen changes one second after the text first ends
 * with [after], which an IME test types and leaves unconfirmed. [step] is
 * late: change the text and let Compose draw it. early: also confirm the
 * conversion before that. busy: refuse the confirmation without changing the
 * text, then take more input. Not [edited] is a plain binding, to compare.
 */
@OptIn(ExperimentalComposeUiApi::class)
@Composable
internal fun NoteFieldDemo(edited: Boolean, step: String, after: String) {
    val draft = remember { NoteDraft() }
    val focus = remember { FocusRequester() }
    val view = LocalView.current
    LaunchedEffect(Unit) {
        focus.requestFocus()
        snapshotFlow { draft.text }.first { it.endsWith(after) }
        delay(1_000)
        // A frame cannot run before the next delay.
        if (step == "busy") draft.busy = true else draft.text = "Outside"
        note("changed")
        if (step != "late") view.confirm("東京")
        delay(1_000)
        if (step == "busy") {
            draft.busy = false
            view.confirm("都")
            delay(500)
        }
        note("done ${draft.text}")
    }
    val edit: (String) -> Unit = if (edited) rememberEdit(draft.text, draft::editText) else { text ->
        draft.text = text
        note("typed $text")
    }
    Column(
        Modifier.fillMaxSize().safeDrawingPadding().padding(16.dp).semantics { testTagsAsResourceId = true },
        verticalArrangement = Arrangement.spacedBy(8.dp),
    ) {
        BasicTextField(
            draft.text, edit, Modifier.fillMaxWidth().testTag("note-title").focusRequester(focus),
            singleLine = true,
        )
        Text("Model: ${draft.text}")
    }
}

private fun View.confirm(text: String) = onCreateInputConnection(EditorInfo())!!.commitText(text, 1)
