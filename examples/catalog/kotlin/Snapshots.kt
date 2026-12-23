import kotlinx.coroutines.*
import whit.query.SnapshotObserver

fun checkSnapshots() = runBlocking {
    val ui = Thread.currentThread()
    val shown = mutableListOf<ULong>()
    lateinit var observer: SnapshotObserver<ULong>
    observer = SnapshotObserver(this, { it }) { value ->
        check(Thread.currentThread() === ui)
        if (value == 2uL) {
            observer.accept(3uL)
            observer.accept(4uL)
            observer.accept(3uL)
        }
        shown += value
    }
    var listener: ((ULong) -> Unit)? = null
    var released = 0
    observer.start(read = {
        check(listener != null)
        0uL
    }) { send ->
        listener = send
        return@start { released++ }
    }
    observer.start(read = { error("Second read") }) { error("Second subscription") }
    val send = checkNotNull(listener)
    send(1uL) // In flight when the synchronous reply arrives.
    observer.accept(2uL)
    observer.accept(4uL)
    check(shown == listOf(0uL, 2uL, 4uL))
    withContext(Dispatchers.Default) { send(5uL) }
    withTimeout(5_000) { while (shown.last() != 5uL) yield() }

    // A second surface stays subscribed when the first closes.
    val other = mutableListOf<ULong>()
    lateinit var siblingSend: (ULong) -> Unit
    val sibling = SnapshotObserver<ULong>(this, { it }) { other += it }
    sibling.start(read = { 5uL }) { notify ->
        siblingSend = notify
        return@start { released++ }
    }
    send(6uL)
    observer.close()
    observer.close()
    send(7uL)
    observer.accept(8uL)
    siblingSend(7uL)
    withTimeout(5_000) { while (other.last() != 7uL) yield() }
    check(other == listOf(5uL, 7uL))
    check(shown == listOf(0uL, 2uL, 4uL, 5uL) && released == 1)

    sibling.close()
    check(released == 2)

    // The source advanced to 8 while detached, then changed during subscription.
    val resumed = SnapshotObserver<ULong>(this, { it }) { shown += it }
    resumed.start(read = { 8uL }) { notify ->
        notify(9uL)
        return@start { released++ }
    }
    withTimeout(5_000) { while (shown.last() != 9uL) yield() }
    val lateReply = resumed::accept
    resumed.close()
    check(released == 3)

    // The same document key now names a new source. A late direct reply
    // belongs to the observer captured when the old request started.
    val reopened = SnapshotObserver<ULong>(this, { it }) { shown += it }
    reopened.start(read = { 1uL }) { { released++ } }
    lateReply(10uL)
    reopened.accept(2uL)
    check(shown == listOf(0uL, 2uL, 4uL, 5uL, 8uL, 9uL, 1uL, 2uL))
    reopened.close()
    check(released == 4)

    val failed = SnapshotObserver<ULong>(this, { it }) { error("Unexpected snapshot") }
    val failure = runCatching {
        failed.start(read = { error("Read failed") }) { { released++ } }
    }
    failed.close()
    check(failure.exceptionOrNull()?.message == "Read failed" && released == 5)

    val closed = SnapshotObserver<ULong>(this, { it }) { error("Already closed") }
    closed.start(read = { error("Read after close") }) {
        closed.close()
        return@start { released++ }
    }
    check(released == 6)
    println("Kotlin snapshot ordering and release passed")
}
