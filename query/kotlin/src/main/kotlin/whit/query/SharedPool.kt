package whit.query

import java.util.IdentityHashMap

/**
 * Keep one instance per key and [release] it once when its last user leaves.
 * Unlike a usual pool, every screen using a key gets the same instance, and
 * nothing stays behind for later. Screens, and the app itself if it wants to
 * keep an instance, count through [acquire]. Work that continues after the
 * last screen leaves, such as a save, counts through [hold].
 *
 * [reusable] decides whether an instance may be given to another screen. A
 * replaced instance stays alive until its own users finish. Use one pool per
 * account or other owner, on the UI thread only. The callbacks must not
 * throw, and create must not acquire the same key.
 */
class SharedPool<K : Any, V : Any>(
    private val reusable: (V) -> Boolean = { true },
    private val release: (V) -> Unit,
) : AutoCloseable {
    private class Entry<K, V>(val key: K, val value: V) {
        var leases = 0
        var holds = 0
    }

    /** The instance a new screen gets. */
    private val current = HashMap<K, Entry<K, V>>()
    /** Every instance not yet released, including replaced ones. */
    private val live = IdentityHashMap<V, Entry<K, V>>()
    private var closed = false

    /**
     * The instance for [key], created if there is none to reuse. Null once
     * this is closed: a last render can race with signing out.
     */
    fun acquire(key: K, create: () -> V): Lease<V>? {
        if (closed) return null
        val entry = current[key]?.takeIf { reusable(it.value) }
            ?: Entry(key, create()).also {
                check(live.put(it.value, it) == null) { "create returned an instance already in use" }
                current[key] = it
            }
        entry.leases++
        return Lease(entry.value) {
            entry.leases--
            releaseIfUnused(entry)
        }
    }

    /**
     * Keep [value] until the result is closed, even after its last screen
     * leaves or the owner closes. Null if [value] is already released.
     *
     * Close it on the UI thread in a finally block. Start the coroutine with
     * CoroutineStart.UNDISPATCHED: one cancelled before it starts never
     * reaches its finally block, and the instance would never be released.
     */
    fun hold(value: V): AutoCloseable? {
        val entry = live[value] ?: return null
        entry.holds++
        return Lease(value) {
            entry.holds--
            releaseIfUnused(entry)
        }
    }

    /** Refuse new screens and stop waiting for open ones. Holds still finish. */
    override fun close() {
        if (closed) return
        closed = true
        current.clear()
        live.values.toList().forEach(::releaseIfUnused)
    }

    private fun releaseIfUnused(entry: Entry<K, V>) {
        if (entry.holds > 0 || (entry.leases > 0 && !closed)) return
        if (live.remove(entry.value) == null) return
        if (current[entry.key] === entry) current.remove(entry.key)
        release(entry.value)
    }

    /** One use of a shared [value]. Closing it again does nothing. */
    class Lease<out V> internal constructor(val value: V, private val end: () -> Unit) : AutoCloseable {
        private var ended = false

        override fun close() {
            if (ended) return
            ended = true
            end()
        }
    }
}
