import androidx.compose.runtime.Stable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.setValue
import kotlin.AutoCloseable
import kotlin.Boolean
import kotlin.Exception
import kotlin.String
import kotlin.Unit
import kotlin.checkNotNull
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.CoroutineStart
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.Job
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext
import whit.query.SnapshotObserver

private class @NAME@ModelRelay(private val send: (@STATE@) -> Unit) : @NAME@ModelListener {
    override fun changed(state: @STATE@) = send(state)
}

/**
 * Shows one [@SOURCE@], which owns the state. Share it between the screens
 * on the same key with a SharedPool, which calls [close]. Main thread only.
 *
 * [scope] must use the main thread and outlive the screens. [hold] keeps the
 * model while a save runs: pass the hold function of its SharedPool.
 * [connect] finds or creates the Rust object. It runs once, on a worker.
 */
@Stable
class @NAME@Model(
    private val scope: CoroutineScope,
    private val hold: (@NAME@Model) -> AutoCloseable?,
    private val connect: () -> @SOURCE@,
) : AutoCloseable {
    /** Null until opened. */
    var state by mutableStateOf<@STATE@?>(null)
        private set
    /** Why it could not be opened. The pool replaces such a model on next use. */
    var openError by mutableStateOf<Exception?>(null)
        private set
    /** The opened object, for calls the model does not make itself. Do not close it. */
    var source: @SOURCE@? = null
        private set
@INPUT_STORAGE@
    private val snapshots = SnapshotObserver<@STATE@>(scope, { it.sequence }, ::show)
    private var opening: Job? = null
    private var closed = false
@IF_COMMAND@
    private var command: @COMMAND@Command? = null
    private var action: ((CoroutineScope, @INPUT@, (@COMMAND@Outcome) -> Unit) -> Boolean)? = null
@END_COMMAND@

    /** Whether another screen can still use this model. Pass it to SharedPool. */
    val reusable: Boolean get() = @REUSABLE@

    /** Connect once. */
    fun open() {
        if (opening != null || closed) return
        opening = scope.launch {
            var opened: @SOURCE@? = null
            try {
                withContext(Dispatchers.IO) { opened = connect() }
                val ready = checkNotNull(opened)
                opened = null
                attach(ready)
            } catch (e: CancellationException) {
                throw e
            } catch (e: Exception) {
                openError = e
            } finally {
                // A cancelled handoff would otherwise lose the handle.
                opened?.close()
            }
        }
    }

    private fun attach(source: @SOURCE@) {
        this.source = source
@IF_COMMAND@
        command = source.command().also { action = @COMMAND@Action(it)::submit }
@END_COMMAND@
        snapshots.start(read = source::state) { send ->
            val id = source.addModelListener(@NAME@ModelRelay(send))
            return@start { source.removeModelListener(id) }
        }
    }

    private fun show(next: @STATE@) {
@SHOW_INPUTS@
        state = next
    }
@INPUTS@
@IF_FLUSH@

    /**
     * Save now, when leaving the screen or the foreground. Call it before the
     * screen gives up its use. The save finishes after the screen has left.
     */
    fun flush(onFailure: (Exception) -> Unit) {
        val source = source ?: return
        val held = hold(this) ?: return
        // UNDISPATCHED, so that even a cancelled scope returns the hold.
        scope.launch(start = CoroutineStart.UNDISPATCHED) {
            try {
                snapshots.accept(withContext(Dispatchers.IO) { source.flush() })
            } catch (e: CancellationException) {
                throw e
            } catch (e: Exception) {
                onFailure(e)
            } finally {
                held.close()
            }
        }
    }
@END_FLUSH@
@IF_COMMAND@

    /**
     * Capture input now and run it to the end, even after the screen leaves.
     * Refusal returns false and skips [onResult]. The state includes the
     * result before [onResult] runs.
     */
    fun submit(input: @INPUT@, onResult: (@COMMAND@Outcome) -> Unit = {}): Boolean {
        val source = source ?: return false
        val action = action ?: return false
        val accepted = action(scope, input) { outcome ->
            if (!closed) snapshots.accept(source.state())
            onResult(outcome)
        }
        snapshots.accept(source.state())
        return accepted
    }
@END_COMMAND@

    /** Called by the pool once no screen or save uses this model. */
    override fun close() {
        if (closed) return
        closed = true
        opening?.cancel()
        snapshots.close()
@IF_COMMAND@
        action = null
        command?.close()
        command = null
@END_COMMAND@
        source?.close()
        source = null
    }
}
