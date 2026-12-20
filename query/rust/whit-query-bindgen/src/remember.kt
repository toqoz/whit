import androidx.compose.runtime.Composable
import androidx.compose.runtime.remember

@Composable
fun @NAME@Command.rememberAction() = remember(this) { @NAME@Action(this) }
