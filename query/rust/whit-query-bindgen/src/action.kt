import kotlin.Any
import kotlin.Boolean
import kotlin.Long
import kotlin.synchronized
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.currentCoroutineContext
import kotlinx.coroutines.ensureActive
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.withContext

/**
 * Wrap [command]. The type arguments come from UniFFI's own declarations,
 * so this file never spells the application's types.
 */
fun @NAME@Action(command: @NAME@Command) =
    @NAME@Action(command, command::runCommand, @TRACED_REF@@NAME@Outcome.Failed::reason)

class @NAME@Action<@TYPES@> internal constructor(
    command: @NAME@Command,
    private val run: (@INPUT@) -> @NAME@Outcome,
@TRACED_PARAM@    private val reason: (@NAME@Outcome.Failed) -> @ERROR@,
) {
    private val rejectsOverlap = command.rejectsOverlap()
    private val lock = Any()
    private var pending = 0
    private var generation = 0L
    private val running = MutableStateFlow(false)
    private val failure = MutableStateFlow<@ERROR@?>(null)
    val isRunning = running.asStateFlow()
    val error = failure.asStateFlow()

    suspend operator fun invoke(input: @INPUT@): @NAME@Outcome {
        currentCoroutineContext().ensureActive()
        val ticket = synchronized(lock) {
            if (rejectsOverlap && pending > 0) return @NAME@Outcome.Busy
            pending++
            val id = ++generation
            running.value = true
            if (generation == id) failure.value = null
            id
        }
        try {
            return withContext(Dispatchers.IO) {
                @CAPTURE@val result = @CALL@
                if (result is @NAME@Outcome.Failed) synchronized(lock) {
                    if (generation == ticket) failure.value = reason(result)
                }
                result
            }
        } finally {
            synchronized(lock) {
                pending--
                running.value = pending > 0
            }
        }
    }
}
