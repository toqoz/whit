import @PACKAGE@.@NAME@ as @HANDLE@
import java.lang.ref.WeakReference
import kotlin.Any
import kotlin.Boolean
import kotlin.Int
import kotlin.UInt
import kotlin.Unit
import kotlin.checkNotNull
import kotlin.collections.List
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.NonCancellable
import kotlinx.coroutines.cancelAndJoin
import kotlinx.coroutines.flow.Flow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.channelFlow
import kotlinx.coroutines.flow.conflate
import kotlinx.coroutines.flow.flowOn
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext
import whit.query.QueryDriver
import whit.query.QueryResult
import whit.query.reuseRows

private class @NAME@DriverWake(driver: QueryDriver) : @NAME@Wake {
    private val target = WeakReference(driver)
    override fun wake() { target.get()?.wake() }
}

/**
 * Create the queries for [store]. The type arguments come from UniFFI's
 * own declarations, so this file never spells the application's types.
 */
fun @NAME@Queries(scope: CoroutineScope, store: @NAME@Store, parallelism: Int = 2) = @NAME@Queries(
    scope, store, parallelism, store::observe, store::invalidate, store::prefetch,
    @HANDLE@::setKey, @NAME@Payload.Updated::value, @NAME@Snapshot::error,
)

class @NAME@Queries<@TYPES@> internal constructor(
    scope: CoroutineScope,
    private val store: @NAME@Store,
    parallelism: Int,
    private val open: (@KEY@, UInt, Boolean) -> @HANDLE@,
    private val invalidateKey: (@KEY@) -> Unit,
    private val prefetchKey: (@KEY@) -> Boolean,
    private val setKey: (@HANDLE@, @KEY@) -> Unit,
    private val updated: (@NAME@Payload.Updated) -> @VALUE@,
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
    fun invalidate(key: @KEY@) { invalidateKey(key); wake() }
    fun prefetch(key: @KEY@) { if (prefetchKey(key)) wake() }
    fun setPaused(paused: Boolean) { store.setPaused(paused); wake() }
    suspend fun stop() { store.clearWaker(); driver.stop() }

    fun observe(
        keys: StateFlow<@KEY@>,
        debounceMs: UInt = defaultDebounceMs,
        keepPrevious: Boolean = defaultKeepPrevious,
        @ITEM_KEY@
        placeholder: @PLACEHOLDER@ = null,
    ): Flow<QueryResult<@VALUE@, @ERROR@>> {
        val original = keys.value
        return channelFlow {
            val initial = keys.value
            var preview = placeholder.takeIf { original == initial }
            if (preview != null) send(QueryResult<@VALUE@, @ERROR@>(null, preview, true, false, null, isPlaceholderData = true))
            val handle = open(initial, debounceMs, keepPrevious)
            val edits = launch {
                keys.collect { key -> setKey(handle, key); wake() }
            }
            try {
                driver.observe<@HANDLE@, QueryResult<@VALUE@, @ERROR@>>(
                    open = { handle },
                    token = { it.token() },
                    read = { h, old ->
                        h.snapshot(old?.revision)?.let { next ->
                            val value = when (val payload = next.payload) {
                                @NAME@Payload.Missing -> null
                                @NAME@Payload.Unchanged -> checkNotNull(old).data
                                is @NAME@Payload.Updated -> @UPDATED@
                            }
                            QueryResult(next.revision, value,
                                next.phase == @NAME@Phase.QUEUED || next.phase == @NAME@Phase.FETCHING,
                                next.previous, failure(next), readerPanicked = next.readerPanicked)
                        }
                    },
                    release = {},
                ).collect {
                    if (keys.value != initial || it.revision != null) preview = null
                    send(if (preview != null) it.copy(data = preview, isPlaceholderData = true) else it)
                }
            } finally {
                withContext(NonCancellable) { edits.cancelAndJoin() }
                try { handle.unsubscribe() } finally { handle.close() }
                wake()
            }
        }.flowOn(Dispatchers.IO).conflate()
    }
}
