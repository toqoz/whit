import androidx.compose.runtime.Composable
import androidx.compose.runtime.SideEffect
import androidx.compose.runtime.remember
import androidx.lifecycle.Lifecycle
import androidx.lifecycle.compose.LocalLifecycleOwner
import kotlin.Boolean
import kotlin.Long
import kotlin.UInt
import kotlinx.coroutines.flow.MutableStateFlow
import whit.query.QueryState
import whit.query.rememberQueryState

@Composable
fun <@TYPES@> @NAME@Queries<@TYPES@>.rememberQuery(
    key: @KEY@,
    debounceMs: UInt = defaultDebounceMs,
    keepPrevious: Boolean = defaultKeepPrevious,
    @ITEM_KEY@
    placeholder: @PLACEHOLDER@ = null,
    loadingDelayMillis: Long = defaultLoadingDelayMillis,
    lifecycle: Lifecycle = LocalLifecycleOwner.current.lifecycle,
): QueryState<@VALUE@, @ERROR@> {
    val keys = remember(this, placeholder) { MutableStateFlow(key) }
    SideEffect { keys.value = key }
    val preview = remember(this, key) { placeholder }
    val results = remember(this, keys, debounceMs, keepPrevious, preview) {
        observe(keys, debounceMs, keepPrevious@PASS_KEY@, placeholder = preview)
    }
    return results.rememberQueryState(lifecycle, loadingDelayMillis)
}
