package whit.query

import androidx.compose.runtime.Composable
import androidx.compose.runtime.SideEffect
import androidx.compose.runtime.remember

/**
 * The onValueChange of a text field drawn from [text]. Each [edit] also gets
 * the text it was typed over and returns false if it refused the new one:
 *
 * ```
 * TextField(draft.text, rememberEdit(draft.text, draft::editText))
 * ```
 */
@Composable
fun rememberEdit(text: String, edit: (text: String, from: String) -> Boolean): (String) -> Unit {
    val field = remember { FieldText(text) }
    // The field in the same composition now shows this text.
    SideEffect { field.drew(text) }
    return { field.typed(it, edit) }
}
