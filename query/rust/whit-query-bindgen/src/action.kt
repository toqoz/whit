import java.util.concurrent.atomic.AtomicBoolean
import kotlin.Boolean
import kotlin.Long
import kotlin.Throwable
import kotlin.Unit
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.currentCoroutineContext
import kotlinx.coroutines.ensureActive
import kotlinx.coroutines.isActive
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext

/**
 * Wrap [command]. The type arguments come from UniFFI's own declarations,
 * so this file never spells the application's types.
 */
fun @NAME@Action(command: @NAME@Command) =
    @NAME@Action(command, command::begin, @NAME@Outcome.Failed::reason)

class @NAME@Action<@TYPES@> internal constructor(
    command: @NAME@Command,
    private val admit: (@INPUT@) -> @NAME@Invocation?,
    private val reason: (@NAME@Outcome.Failed) -> @ERROR@,
) {
    private val rejectsOverlap = command.rejectsOverlap()
    private val state = WhitActionState<@ERROR@>()
    val isRunning = state.isRunning
    val error = state.error

    private fun begin(input: @INPUT@): Call? {
        if (rejectsOverlap && isRunning.value) return null
        val invocation = admit(input) ?: return null
        return Call(invocation, state.begin())
    }

    private inner class Call(val invocation: @NAME@Invocation, val ticket: Long) {
        private val closed = AtomicBoolean()

        fun close() {
            if (!closed.compareAndSet(false, true)) return
            try {
                // Release an unstarted command before observers see an idle action.
                invocation.close()
            } finally {
                state.finish()
            }
        }

        suspend fun execute(): @NAME@Outcome = try {
            withContext(Dispatchers.IO) {
                @CAPTURE@val result = @CALL@
                if (result is @NAME@Outcome.Failed) {
                    state.failed(ticket, reason(result))
                }
                result
            }
        } finally {
            close()
        }
    }

    /** Capture now and deliver on scope. Refusal and cancellation skip onResult. */
    fun submit(
        scope: CoroutineScope,
        input: @INPUT@,
        onResult: (@NAME@Outcome) -> Unit = {},
    ): Boolean {
        if (!scope.isActive) return false
        val call = begin(input) ?: return false
        try {
            scope.launch {
                val result = call.execute()
                ensureActive()
                onResult(result)
            }.invokeOnCompletion {
                // A coroutine cancelled before launch never runs its finally block.
                call.close()
            }
        } catch (error: Throwable) {
            call.close()
            throw error
        }
        return true
    }

    suspend operator fun invoke(input: @INPUT@): @NAME@Outcome {
        currentCoroutineContext().ensureActive()
        return begin(input)?.execute() ?: @NAME@Outcome.Busy
    }
}
