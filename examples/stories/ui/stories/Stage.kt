package stories

import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.padding
import androidx.compose.runtime.Composable
import androidx.compose.ui.Modifier
import androidx.compose.ui.unit.dp

/** Around every story. This is the place for your theme. */
@Composable
fun Stage(content: @Composable () -> Unit) {
    Box(Modifier.padding(16.dp)) { content() }
}
