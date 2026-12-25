import kotlinx.coroutines.*
import whit.query.SharedPool

private class Editor(val id: Int) {
    var usable = true
    var released = 0
}

private class Editors {
    val made = mutableListOf<Editor>()
    val shared = SharedPool<String, Editor>({ it.usable }) { it.released++ }
    fun open(key: String = "note") = shared.acquire(key) { Editor(made.size).also(made::add) }
}

/** Every order of up to eight steps on one key, against a plain list of who uses what. */
private fun checkEveryOrder(): Int {
    class Use(val editor: Editor, val end: AutoCloseable, val screen: Boolean)
    var orders = 0

    // Returns how many choices the state after [path] offers.
    fun replay(path: IntArray): Int {
        val editors = Editors()
        val uses = mutableListOf<Use>()
        var closed = false
        fun used(e: Editor) = uses.any { it.editor === e && (!it.screen || !closed) }
        fun steps(): List<() -> Unit> = buildList {
            add {
                val latest = editors.made.lastOrNull()
                val expected = latest?.takeIf { it.usable && it.released == 0 }
                val count = editors.made.size
                val lease = editors.open()
                if (closed) check(lease == null && editors.made.size == count)
                else {
                    val got = lease!!.value
                    if (expected != null) check(got === expected)
                    else check(got === editors.made.last() && editors.made.size == count + 1)
                    uses += Use(got, lease, true)
                }
            }
            editors.made.lastOrNull()?.let { latest ->
                add {
                    val hold = editors.shared.hold(latest)
                    check((hold == null) == (latest.released > 0))
                    if (hold != null) uses += Use(latest, hold, false)
                }
                if (latest.usable) add { latest.usable = false }
            }
            uses.toList().forEach { use -> add { uses -= use; use.end.close(); use.end.close() } }
            if (!closed) add { closed = true; editors.shared.close() }
        }
        for (choice in path) {
            steps()[choice]()
            for (e in editors.made) check(e.released == if (used(e)) 0 else 1) { path.joinToString() }
        }
        return steps().size
    }

    fun explore(path: IntArray) {
        orders++
        val choices = replay(path)
        if (path.size < 8) repeat(choices) { explore(path + it) }
    }
    explore(intArrayOf())
    return orders
}

fun checkPool() = runBlocking {
    // Two screens on one key share an instance. Other keys do not.
    Editors().run {
        val a = open()!!
        val b = open()!!
        val other = open("other")!!
        check(a.value === b.value && a.value !== other.value)
        a.close()
        check(made[0].released == 0)
        b.close()
        check(made[0].released == 1 && made[1].released == 0)
    }

    // A cancelled save still returns its hold.
    Editors().run {
        val screen = open()!!
        val save = launch(start = CoroutineStart.UNDISPATCHED) {
            shared.hold(screen.value)!!.use { awaitCancellation() }
        }
        screen.close()
        check(made[0].released == 0)
        val again = open()!!
        check(again.value === made[0])
        again.close()
        save.cancelAndJoin()
        check(made[0].released == 1 && shared.hold(made[0]) == null)
    }

    // So does a save that starts in a scope already cancelled.
    Editors().run {
        val screen = open()!!
        val hold = shared.hold(screen.value)!!
        screen.close()
        CoroutineScope(Job().apply { cancel() }).launch(Dispatchers.Default, CoroutineStart.UNDISPATCHED) {
            hold.use { yield() }
        }
        check(made[0].released == 1)
    }

    // The app keeps an instance longer with a use of its own. It survives with
    // no screen open, and ends with the app's use or with the owner.
    Editors().run {
        val app = open()!!
        open()!!.close()
        check(made[0].released == 0)
        val back = open()!!
        check(back.value === app.value)
        back.close()
        app.close()
        check(made[0].released == 1)
        val next = open()!!
        shared.close()
        check(made[1].released == 1)
        next.close()
        check(made[1].released == 1)
    }

    // A failed create leaves nothing behind.
    Editors().run {
        check(runCatching { shared.acquire("note") { error("no") } }.isFailure)
        check(open()!!.value === made[0])
    }
    println("Kotlin shared pool passed in ${checkEveryOrder()} orders")
}
