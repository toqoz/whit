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
    send(6uL)
    observer.close()
    observer.close()
    send(7uL)
    observer.accept(8uL)
    yield()
    check(shown == listOf(0uL, 2uL, 4uL, 5uL) && released == 1)

    val failed = SnapshotObserver<ULong>(this, { it }) { error("Unexpected snapshot") }
    val failure = runCatching {
        failed.start(read = { error("Read failed") }) { { released++ } }
    }
    failed.close()
    check(failure.exceptionOrNull()?.message == "Read failed" && released == 2)

    val closed = SnapshotObserver<ULong>(this, { it }) { error("Already closed") }
    closed.start(read = { error("Read after close") }) {
        closed.close()
        return@start { released++ }
    }
    check(released == 3)
    println("Kotlin snapshot ordering and release passed")
}
