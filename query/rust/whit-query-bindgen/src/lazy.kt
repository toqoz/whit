import androidx.compose.foundation.lazy.LazyListState
import androidx.compose.runtime.Composable
import androidx.compose.runtime.MutableState
import androidx.compose.runtime.SideEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberUpdatedState
import androidx.lifecycle.Lifecycle
import androidx.lifecycle.compose.LocalLifecycleOwner
import kotlin.Any
import kotlin.Boolean
import kotlin.Long
import kotlin.UInt
import kotlin.collections.List
import kotlinx.coroutines.flow.MutableSharedFlow
import kotlinx.coroutines.flow.MutableStateFlow
import whit.query.PositionAccess
import whit.query.QueryState
import whit.query.Viewport
import whit.query.queryPositionLayout
import whit.query.queryPositionSaver
import whit.query.rememberQueryPosition
import whit.query.rememberQueryState
import whit.query.rememberViewport
import whit.query.restoreViewport

@IF_POSITION@

val @NAME@PositionSaver = queryPositionSaver
@ELSE_POSITION@
@END_POSITION@

@Composable
fun <@TYPES@> @NAME@Queries<@TYPES@>.rememberQuery(
    filter: @KEY@,
    listState: LazyListState,
    itemKey: (@VALUE@) -> Any,
    anchor: @ANCHOR@ = null,
    placeholder: List<@VALUE@>? = null,
    debounceMs: UInt = defaultDebounceMs,
    keepPrevious: Boolean = defaultKeepPrevious,
    loadingDelayMillis: Long = defaultLoadingDelayMillis,
    lifecycle: Lifecycle = LocalLifecycleOwner.current.lifecycle,
@IF_POSITION@
    restoring: MutableState<@NAME@Position?>? = null,
@ELSE_POSITION@
@END_POSITION@
): QueryState<List<@VALUE@>, @ERROR@> {
    val filters = remember(this, listState, anchor) { MutableStateFlow(filter) }
    SideEffect { filters.value = filter }
    val ranges = remember(this, listState, anchor) { MutableSharedFlow<Viewport>(replay = 1) }
@IF_POSITION@
    val access = remember(this, listState, ranges) { PositionAccess() }
    val latestSaved by rememberUpdatedState(restoring)
@ELSE_POSITION@
@END_POSITION@
    val results = remember(this, ranges, debounceMs, keepPrevious, placeholder) {
@IF_POSITION@
        observePositionedFilters(filters, ranges, anchor, debounceMs, keepPrevious, placeholder, itemKey,
            savedPosition = { latestSaved?.value }, positionAccess = access)
@ELSE_POSITION@
        observeFilters(filters, ranges, anchor, debounceMs, keepPrevious, placeholder, itemKey)
@END_POSITION@
    }
    val latestKey by rememberUpdatedState(itemKey)
@IF_POSITION@
    val layout = queryPositionLayout()
@ELSE_POSITION@
@END_POSITION@
    val state = results.rememberQueryState(lifecycle, loadingDelayMillis) { old, next ->
@IF_POSITION@
        restoreViewport(old, next, listState, layout, latestKey)
@ELSE_POSITION@
        restoreViewport(old, next, listState, latestKey)
@END_POSITION@
    }
    rememberViewport(state, listState, ranges, itemKey)
@IF_POSITION@
    rememberQueryPosition(state, listState, access, restoring, itemKey, layout, lifecycle, filter)
@ELSE_POSITION@
@END_POSITION@
    return state
}
