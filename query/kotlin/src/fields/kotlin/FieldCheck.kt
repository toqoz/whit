@file:OptIn(ExperimentalTestApi::class)

import androidx.compose.foundation.text.BasicTextField
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.setValue
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.testTag
import androidx.compose.ui.semantics.SemanticsActions
import androidx.compose.ui.semantics.SemanticsProperties
import androidx.compose.ui.test.ComposeUiTest
import androidx.compose.ui.test.ExperimentalTestApi
import androidx.compose.ui.test.onNodeWithTag
import androidx.compose.ui.test.performClick
import androidx.compose.ui.test.runComposeUiTest
import androidx.compose.ui.text.AnnotatedString
import whit.query.rememberEdit

/** A hand-written model. It keeps a change that the edit had not seen. */
private class Draft {
    var text by mutableStateOf("前")
    var busy = false

    fun editText(new: String, from: String): Boolean {
        if (busy || from != text) return false
        text = new
        return true
    }
}

private fun check(actual: String, expected: String) = check(actual == expected) { "$actual, not $expected" }

private fun ComposeUiTest.shown() =
    onNodeWithTag("field").fetchSemanticsNode().config[SemanticsProperties.EditableText].text

/** Type into the field without letting Compose draw first. */
private fun ComposeUiTest.type(vararg texts: String, before: () -> Unit = {}) {
    val insert = onNodeWithTag("field").fetchSemanticsNode().config[SemanticsActions.InsertTextAtCursor].action!!
    runOnUiThread {
        before()
        texts.forEach { insert(AnnotatedString(it)) }
    }
}

private fun field(content: @Composable (Draft) -> Unit, test: ComposeUiTest.(Draft) -> Unit) = runComposeUiTest {
    val draft = Draft()
    setContent { content(draft) }
    onNodeWithTag("field").performClick()
    waitForIdle()
    test(draft)
}

/** A real BasicTextField, drawn by Compose. */
fun main() {
    val edited = @Composable { draft: Draft ->
        BasicTextField(draft.text, rememberEdit(draft.text, draft::editText), Modifier.testTag("field"))
    }
    val bound = @Composable { draft: Draft ->
        BasicTextField(draft.text, { draft.text = it }, Modifier.testTag("field"))
    }

    // The gap: the model changed, and Compose has not drawn the field again.
    field(bound) { draft ->
        type("東京") { draft.text = "外" }
        waitForIdle()
        check(draft.text, "前東京")
    }
    field(edited) { draft ->
        // The second input must not pass as current because of the first.
        type("東京", "都") { draft.text = "外" }
        waitForIdle()
        check(draft.text, "外")
        check(shown(), "外")
        type("国")
        waitForIdle()
        check(draft.text, "外国")
        check(shown(), "外国")
    }

    // Refused without a change to the model, so nothing recomposes the caller.
    field(edited) { draft ->
        type("東") { draft.busy = true }
        waitForIdle()
        check(shown(), "前")
        type("京") { draft.busy = false }
        waitForIdle()
        check(draft.text, "前京")
        check(shown(), "前京")
    }

    // Several edits before one frame.
    field(edited) { draft ->
        type("a", "b")
        waitForIdle()
        check(draft.text, "前ab")
    }
    println("A Compose field kept the changes it had not drawn")
}
