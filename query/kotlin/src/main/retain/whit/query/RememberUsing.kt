package whit.query

import androidx.compose.runtime.Composable
import androidx.compose.runtime.remember
import androidx.compose.runtime.retain.RetainObserver
import androidx.compose.runtime.retain.retain

/**
 * The instance for [key], shared with every other screen on [pool] and
 * kept while the Activity is recreated. Null once [pool] is closed.
 *
 * A screen that comes back after a recreation gets a new instance if the old
 * one is no longer reusable. Start and end work with an effect after this
 * call. Its onDispose runs before the instance is let go, so it can still
 * [hold][SharedPool.hold] it:
 *
 * ```
 * DisposableEffect(model) { model.open(); onDispose { model.flush() } }
 * ```
 *
 * [pool] and [key] are retained too and must not refer to an Activity.
 */
@Composable
fun <K : Any, V : Any> rememberUsing(pool: SharedPool<K, V>, key: K, create: () -> V): V? {
    val use = retain(pool, key) { PoolUse(pool, key) }
    return remember(use) { use.enter(create) }
}

private class PoolUse<K : Any, V : Any>(
    private val pool: SharedPool<K, V>,
    private val key: K,
) : RetainObserver {
    private var lease: SharedPool.Lease<V>? = null
    private val previous = mutableListOf<SharedPool.Lease<V>>()

    /** Once per composition. Take the new lease before giving up the old one. */
    fun enter(create: () -> V): V? {
        lease?.let(previous::add)
        lease = null
        return pool.acquire(key, create).also { lease = it }?.value
    }

    override fun onRetained() = Unit
    override fun onEnteredComposition() = endPrevious()
    override fun onExitedComposition() = Unit
    override fun onRetired() = end()
    /** A discarded render never entered the composition. */
    override fun onUnused() = end()

    private fun end() {
        lease?.let(previous::add)
        lease = null
        endPrevious()
    }

    private fun endPrevious() {
        previous.toList().also { previous.clear() }.forEach { it.close() }
    }
}
