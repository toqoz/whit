import kotlin.Boolean
import kotlin.Int
import kotlin.Long
import kotlin.Nothing
import kotlin.OptIn
import kotlin.collections.List
import kotlin.collections.listOf
import kotlinx.coroutines.ExperimentalForInheritanceCoroutinesApi
import kotlinx.coroutines.flow.FlowCollector
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.update
import kotlinx.coroutines.flow.updateAndGet

// Shared by the generated action classes. A collector can run inline and
// immediately resubmit from another thread. Never notify it under an action lock.
private class WhitActionState<E> {
    private data class Status<E>(val pending: Int, val generation: Long, val error: E?)
    private val status = MutableStateFlow(Status<E>(0, 0L, null))

    val isRunning = view { it.pending > 0 }
    val error = view { it.error }

    fun begin(): Long = status.updateAndGet {
        Status(it.pending + 1, it.generation + 1, null)
    }.generation

    fun failed(ticket: Long, reason: E) {
        status.update { if (it.generation == ticket) it.copy(error = reason) else it }
    }

    fun finish() {
        status.update { it.copy(pending = it.pending - 1) }
    }

    // Both synchronous reads and collectors use the same snapshot. No
    // background collection or additional scope outlives the action.
    @OptIn(ExperimentalForInheritanceCoroutinesApi::class)
    private fun <T> view(read: (Status<E>) -> T): StateFlow<T> = object : StateFlow<T> {
        override val value: T get() = read(status.value)
        override val replayCache: List<T> get() = listOf(value)
        override suspend fun collect(collector: FlowCollector<T>): Nothing {
            var first = true
            var previous: T? = null
            status.collect {
                val next = read(it)
                if (first || previous != next) {
                    first = false
                    previous = next
                    collector.emit(next)
                }
            }
        }
    }
}
