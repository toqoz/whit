import androidx.compose.runtime.*
import androidx.compose.runtime.retain.*
import androidx.compose.runtime.snapshots.Snapshot
import kotlinx.coroutines.*
import whit.query.*

// Run rememberShared in real compositions. A ManagedRetainedValuesStore keeps
// values between two of them, as Compose UI does while an Activity is recreated.

private class Editor(val id: Int) {
    var usable = true
    val log = mutableListOf<String>()
    val released get() = log.count { it == "released" }
}

private class EmptyTree : AbstractApplier<Unit>(Unit) {
    override fun insertTopDown(index: Int, instance: Unit) {}
    override fun insertBottomUp(index: Int, instance: Unit) {}
    override fun remove(index: Int, count: Int) {}
    override fun move(from: Int, to: Int, count: Int) {}
    override fun onClear() {}
}

private class Host(private val recomposer: Recomposer) {
    val made = mutableListOf<Editor>()
    val shared = SharedInstances<String, Editor>({ it.usable }) { it.log += "released" }
    val store = ManagedRetainedValuesStore()
    var shown: Editor? = null
    var saveOnLeave = false
    var save: AutoCloseable? = null
    val visible = mutableStateOf(true)

    fun compose(screens: Int = 1, discard: Boolean = false) = Composition(EmptyTree(), recomposer).apply {
        setContent {
            LocalRetainedValuesStoreProvider(store) {
                if (visible.value) repeat(screens) { Screen() }
                if (discard) error("discarded render")
            }
        }
    }

    @Composable
    private fun Screen() {
        val editor = rememberShared(shared, "note") { Editor(made.size).also(made::add) }
        shown = editor
        if (editor != null) DisposableEffect(editor) {
            editor.log += "shown"
            onDispose {
                editor.log += "hidden"
                if (saveOnLeave) save = shared.hold(editor)!!
            }
        }
    }

    /** The recreated Activity finished its first frame, or is gone for good. */
    fun end() = store.dispose()
}

fun main() = runBlocking {
    val clock = BroadcastFrameClock()
    withContext(clock) {
        val recomposer = Recomposer(coroutineContext)
        val job = launch { recomposer.runRecomposeAndApplyChanges() }
        fun check(steps: Host.() -> Unit) = Host(recomposer).steps()

        // Two screens leave a composition that goes on. The effects end first.
        Host(recomposer).run {
            val composition = compose(screens = 2)
            visible.value = false
            Snapshot.sendApplyNotifications()
            withTimeout(5_000) {
                while (made[0].released == 0) { yield(); clock.sendFrame(0) }
            }
            check(made.single().log == listOf("shown", "shown", "hidden", "hidden", "released"))
            composition.dispose()
            end()
        }

        // Rotation returns the same instance.
        check {
            compose().dispose()
            val rotated = compose()
            check(shown === made.single() && made[0].released == 0)
            rotated.dispose()
            end()
            check(made[0].released == 1)
        }

        // Rotated away for good.
        check {
            compose().dispose()
            check(made[0].released == 0)
            end()
            check(made[0].released == 1)
        }

        // An instance that became unusable is replaced on return.
        check {
            compose().dispose()
            made[0].usable = false
            val rotated = compose()
            check(shown === made[1] && made[0].released == 1 && made[1].released == 0)
            rotated.dispose()
            end()
            check(made[1].released == 1)
        }

        // A save started while leaving keeps the instance until it finishes.
        check {
            saveOnLeave = true
            compose().dispose()
            end()
            check(made[0].released == 0)
            save!!.close()
            check(made[0].released == 1)
        }

        // The app's own use keeps it after the last screen is gone for good.
        check {
            val app = shared.acquire("note") { Editor(made.size).also(made::add) }!!
            compose().dispose()
            end()
            check(made.single().released == 0)
            app.close()
            check(made[0].released == 1)
        }

        // The account ended during the rotation.
        check {
            compose().dispose()
            shared.close()
            check(made[0].released == 1)
            val rotated = compose()
            check(shown == null && made.size == 1)
            rotated.dispose()
            end()
        }

        // A discarded first render returns its use without running effects.
        check {
            check(runCatching { compose(discard = true) }.isFailure)
            check(made.single().log == listOf("released"))
            end()
        }

        // retain drops a value whose returning render is discarded. The next
        // render makes a new instance, and the old one is released once.
        check {
            compose().dispose()
            check(runCatching { compose(discard = true) }.isFailure)
            check(made.single().released == 1)
            val rotated = compose()
            check(shown === made[1])
            rotated.dispose()
            end()
            check(made.all { it.released == 1 })
        }

        recomposer.cancel()
        job.join()
    }
    println("Compose shared instances and retention passed")
}
