package whit.query

import java.lang.ref.WeakReference
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.launch

/**
 * Merge complete snapshots returned by calls and delivered by a listener.
 * Use one observer per source with a strictly increasing sequence. Call
 * [start], [accept] and [close] on the same UI thread as [scope].
 */
class SnapshotObserver<V : Any>(
    private val scope: CoroutineScope,
    private val sequence: (V) -> ULong,
    private val apply: (V) -> Unit,
) : AutoCloseable {
    private var release: (() -> Unit)? = null
    private var started = false
    private var closed = false
    private var latest: ULong? = null
    private var pending: V? = null
    private var delivering = false

    /**
     * Subscribe once before reading the initial snapshot. The listener can
     * run on any thread. Return an unsubscribe function and close the
     * observer when its owner is released.
     */
    fun start(read: () -> V, subscribe: ((V) -> Unit) -> () -> Unit) {
        if (started || closed) return
        started = true
        val owner = WeakReference(this)
        try {
            // The scope itself may be the screen model. Keep only a weak
            // reference both in the listener and while delivery is queued.
            val stop = subscribe { value ->
                owner.get()?.scope?.launch { owner.get()?.accept(value) }
            }
            if (closed) {
                stop()
                return
            }
            release = stop
            accept(read())
        } catch (error: Throwable) {
            close()
            throw error
        }
    }

    /** During a reentrant render, deliver only the newest snapshot after it finishes. */
    fun accept(value: V) {
        if (!started || closed) return
        val next = sequence(value)
        val previous = latest
        if (previous != null && next <= previous) return
        latest = next
        pending = value
        if (delivering) return
        delivering = true
        try {
            while (true) {
                val current = pending ?: break
                pending = null
                apply(current)
            }
        } finally {
            delivering = false
        }
    }

    /** Unsubscribe once and ignore even notifications already in flight. */
    override fun close() {
        if (closed) return
        closed = true
        pending = null
        val stop = release
        release = null
        stop?.invoke()
    }
}
