import @PACKAGE@.@NAME@ as @HANDLE@
import java.lang.ref.WeakReference
import kotlin.Any
import kotlin.Boolean
import kotlin.Int
import kotlin.String
import kotlin.UInt
import kotlin.Unit
import kotlin.collections.List
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.flow.Flow
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.flow
import kotlinx.coroutines.flow.map
import whit.query.PageSlice
import whit.query.PositionAccess
import whit.query.QueryDriver
import whit.query.QueryPosition
import whit.query.QueryResult
import whit.query.Viewport
import whit.query.WindowInfo
import whit.query.pages
import whit.query.reuseRows

private class @NAME@DriverWake(driver: QueryDriver) : @NAME@Wake {
    private val target = WeakReference(driver)
    override fun wake() { target.get()?.wake() }
}
@IF_POSITION@

typealias @NAME@Position = QueryPosition
@ELSE_POSITION@
@END_POSITION@

/**
 * Create the queries for [store]. The type arguments come from UniFFI's
 * own declarations, so this file never spells the application's types.
 */
fun @NAME@Queries(scope: CoroutineScope, store: @NAME@Store, parallelism: Int = 2) = @NAME@Queries(
    scope, store, parallelism, store::observeAt,
@IF_POSITION@
    store::positionAnchor,
@ELSE_POSITION@
@END_POSITION@
    @HANDLE@::switchFilter, @NAME@Rows::items, @NAME@Snapshot::error,
)

class @NAME@Queries<@TYPES@> internal constructor(
    scope: CoroutineScope,
    private val store: @NAME@Store,
    parallelism: Int,
    private val open: (@KEY@, @ANCHOR@) -> @HANDLE@,
@IF_POSITION@
    private val anchorAt: (@KEY@, String) -> @ANCHOR@,
@ELSE_POSITION@
@END_POSITION@
    private val switchTo: (@HANDLE@, @KEY@, Boolean, UInt) -> Unit,
    private val rows: (@NAME@Rows) -> List<@VALUE@>,
    private val failure: (@NAME@Snapshot) -> @ERROR@?,
) {
    val defaultDebounceMs = store.defaultDebounceMs()
    val defaultKeepPrevious = store.defaultKeepPrevious()
    val defaultLoadingDelayMillis = store.defaultLoadingDelayMs().toLong()
    private val driver = QueryDriver(scope, store::runOne, store::wakeAfterMs, store::takeChanged, parallelism = parallelism)
    init { store.setWaker(@NAME@DriverWake(driver)) }
    fun wake() = driver.wake()
    fun discard() { store.discard(); wake() }
    fun refresh() { store.refresh(); wake() }
    fun setPaused(paused: Boolean) { store.setPaused(paused); wake() }
    suspend fun stop() { store.clearWaker(); driver.stop() }

    fun observe(
        filter: @KEY@,
        ranges: Flow<Viewport>,
        anchor: @ANCHOR@ = null,
        placeholder: List<@VALUE@>? = null,
        itemKey: (@VALUE@) -> Any,
    ): Flow<QueryResult<List<@VALUE@>, @ERROR@>> =
        observeFilters(MutableStateFlow(filter), ranges, anchor, placeholder = placeholder, itemKey = itemKey)

    fun observeFilters(
        filters: StateFlow<@KEY@>,
        ranges: Flow<Viewport>,
        anchor: @ANCHOR@ = null,
        debounceMs: UInt = defaultDebounceMs,
        keepPrevious: Boolean = defaultKeepPrevious,
        placeholder: List<@VALUE@>? = null,
        itemKey: (@VALUE@) -> Any,
@IF_POSITION@
    ): Flow<QueryResult<List<@VALUE@>, @ERROR@>> = observePositionedFilters(
        filters, ranges, anchor, debounceMs, keepPrevious, placeholder, itemKey, null, null)

    fun observePositionedFilters(
        filters: StateFlow<@KEY@>,
        ranges: Flow<Viewport>,
        anchor: @ANCHOR@ = null,
        debounceMs: UInt = defaultDebounceMs,
        keepPrevious: Boolean = defaultKeepPrevious,
        placeholder: List<@VALUE@>? = null,
        itemKey: (@VALUE@) -> Any,
        savedPosition: (() -> QueryPosition?)?,
        positionAccess: PositionAccess?,
@ELSE_POSITION@
@END_POSITION@
    ): Flow<QueryResult<List<@VALUE@>, @ERROR@>> {
        val original = filters.value
        return flow {
            val initial = filters.value
@IF_POSITION@
            val saved = savedPosition?.invoke()
            val restored = saved?.let { anchorAt(initial, it.token) }
            val initialPosition = saved.takeIf { restored != null }
@ELSE_POSITION@
@END_POSITION@
            val stream = driver.pages<@HANDLE@, @VALUE@, @ERROR@>(
                ranges = ranges,
@IF_POSITION@
                open = {
                    open(initial, restored ?: if (original == initial) anchor else null).also { handle ->
                        positionAccess?.attach(handle.token()) { revision, index ->
                            handle.positionAt(revision, index.toUInt())
                        }
                    }
                },
@ELSE_POSITION@
                open = { open(initial, if (original == initial) anchor else null) },
@END_POSITION@
                edits = { handle ->
                    filters.collect { filter ->
                        switchTo(handle, filter, keepPrevious, debounceMs)
                        wake()
                    }
                },
                token = { it.token() },
@IF_POSITION@
                visible = { handle, v ->
                    (v.session == null || v.session == handle.token()) &&
                        handle.visible(v.revision, v.start.toUInt(), v.end.toUInt())
                },
@ELSE_POSITION@
                visible = { handle, v -> handle.visible(v.revision, v.start.toUInt(), v.end.toUInt()) },
@END_POSITION@
                read = { handle, last ->
                    handle.snapshot(last?.revision)?.let { s ->
                        val rows = s.updated
                        val cached = last?.takeIf { it.revision == s.revision }
                        PageSlice(
                            s.revision,
                            rows?.let(this@@NAME@Queries.rows)?.reuseRows(last?.items, itemKey) ?: cached?.items.orEmpty(),
                            s.loading, failure(s),
                            rows?.hasBefore ?: cached?.hasBefore ?: false,
                            rows?.hasAfter ?: cached?.hasAfter ?: false,
                            if (rows != null) rows.anchorIndex?.toInt() else cached?.anchorIndex,
                            s.previous, s.readerPanicked, rows?.anchorExact ?: cached?.anchorExact ?: false,
@IF_POSITION@
                            initialPosition, handle.token(),
@ELSE_POSITION@
@END_POSITION@
                        )
                    }
                },
@IF_POSITION@
                release = {
                    positionAccess?.detach(it.token())
                    try { it.unsubscribe() } finally { it.close() }
                },
@ELSE_POSITION@
                release = { try { it.unsubscribe() } finally { it.close() } },
@END_POSITION@
            ).map { page ->
                QueryResult(page.revision, page.items.takeIf { page.revision != null },
                    page.loading, page.previous, page.error,
@IF_POSITION@
                    WindowInfo(page.anchorIndex, page.hasBefore, page.hasAfter, page.anchorExact, page.initialPosition, page.session), readerPanicked = page.readerPanicked)
@ELSE_POSITION@
                    WindowInfo(page.anchorIndex, page.hasBefore, page.hasAfter, page.anchorExact), readerPanicked = page.readerPanicked)
@END_POSITION@
            }
            var preview = placeholder.takeIf { original == initial }
            if (preview != null) emit(QueryResult(null, preview, true, false, null, isPlaceholderData = true))
            stream.collect { result ->
                if (filters.value != initial || result.revision != null) preview = null
                emit(if (preview == null) result else result.copy(data = preview, isPlaceholderData = true))
            }
        }
    }
}
