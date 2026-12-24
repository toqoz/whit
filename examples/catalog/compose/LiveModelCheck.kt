import java.util.concurrent.CountDownLatch
import kotlinx.coroutines.*
import uniffi.whit_catalog.*
import whit.query.SharedPool

fun checkLiveModel() = runBlocking {
    val notes = Notes()
    val scope = CoroutineScope(coroutineContext + SupervisorJob())
    val pool = SharedPool<UInt, NoteModel>({ it.reusable }) { it.close() }
    fun using(id: UInt) = pool.acquire(id) { NoteModel(scope, pool::hold) { notes.editor(id) } }!!
    suspend fun until(done: () -> Boolean) = withTimeout(5_000) { while (!done()) delay(1) }

    // Two screens open one editor. Input before that is ignored.
    val list = using(1u)
    val detail = using(1u)
    val model = list.value
    check(model === detail.value)
    model.title = "Too early"
    check(model.title == "" && model.state == null && !model.submit(NoteOp.TIDY))
    model.open()
    model.open()
    until { model.state != null }
    check(model.title == "First" && !model.pinned && notes.openEditors() == 1u)

    // Typing shows at once and reaches a model outside the pool.
    val window = NoteModel(scope, { AutoCloseable {} }) { notes.editor(1u) }
    window.open()
    until { window.state != null }
    model.title = "Te"
    model.pinned = true
    check(model.title == "Te" && model.pinned && model.state?.title == "Te")
    until { window.title == "Te" && window.pinned }

    // Every order of typing and redrawing in two fields that lag behind.
    for (merge in listOf(false, true)) {
        notes.mergeTitles(merge)
        for (path in 0 until 1024) {
            window.title = "m"
            until { model.title == "m" }
            val models = listOf(model, window)
            val held = arrayOf("m", "m")
            var typed = 0
            for (step in generateSequence(path) { it / 4 }.take(5)) {
                val field = step % 2
                val shown = models[field]
                if (step / 2 % 2 == 0) {
                    held[field] = shown.title
                    continue
                }
                val latest = models.maxBy { it.state!!.sequence }.title
                val key = 'a' + typed++
                val next = held[field] + key
                shown.editTitle(next, from = held[field])
                val got = shown.title
                when {
                    held[field] == latest -> check(got == next)
                    merge -> check(got.toSet() == latest.toSet() + key && got.length == latest.length + 1)
                    else -> check(got == latest)
                }
                held[field] = next
            }
            until { model.title == window.title }
        }
    }
    notes.mergeTitles(false)
    window.title = "Te"
    until { model.title == "Te" }

    // A model that has not heard the new title sets only the pin.
    model.title = "Tea"
    window.pinned = false
    check(window.title == "Tea" && !window.pinned)
    until { !model.pinned }
    model.pinned = true
    until { window.pinned }

    // An operation refuses input and other operations until it ends.
    model.title = " Tea "
    notes.holdWrites(true)
    var outcome: NoteOutcome? = null
    check(model.submit(NoteOp.TIDY) {
        check(model.title == "Tea" && model.state?.busy == false)
        outcome = it
    })
    check(model.state?.busy == true && !model.submit(NoteOp.DELETE) { error("Refused") })
    model.pinned = false
    check(model.pinned)
    notes.holdWrites(false)
    until { outcome != null }
    check(outcome is NoteOutcome.Success && notes.savedTitle(1u) == "Tea")

    // A save finishes after the last screen left, and reopening finds it.
    window.close()
    window.close()
    model.title = "Coffee"
    notes.holdWrites(true)
    model.flush { throw it }
    list.close()
    detail.close()
    check(model.reusable && using(1u).also { it.close() }.value === model)
    notes.holdWrites(false)
    until { !model.reusable }
    check(notes.savedTitle(1u) == "Coffee" && notes.openEditors() == 0u)
    model.title = "Released"
    model.flush { throw it }
    check(!model.submit(NoteOp.TIDY) && notes.savedTitle(1u) == "Coffee")

    // A failed save keeps the input and tells the caller.
    val again = using(1u)
    again.value.open()
    until { again.value.state != null }
    again.value.title = ""
    var failure: Exception? = null
    again.value.flush { failure = it }
    until { failure != null }
    check(failure is NoteFailure.EmptyTitle && again.value.title == "" && again.value.reusable)

    // An operation finishes after its screen left. A deleted note and one
    // that never opened are not given out again.
    var deleted = false
    check(again.value.submit(NoteOp.DELETE) { deleted = it is NoteOutcome.Success })
    again.close()
    until { deleted }
    val missing = using(1u)
    check(missing.value !== again.value)
    missing.value.open()
    until { missing.value.openError != null }
    check(missing.value.openError is NoteFailure.Missing && missing.value.source == null)
    val retry = using(1u)
    check(retry.value !== missing.value)

    // Leaving while it opens releases the late handle. Blocking this thread
    // keeps the editor from arriving before the model closes.
    val other = Notes()
    val made = CountDownLatch(1)
    val late = NoteModel(scope, { null }) { other.editor(1u).also { made.countDown() } }
    late.open()
    yield()
    made.await()
    late.close()
    pool.close()
    scope.coroutineContext.job.children.forEach { it.join() }
    check(other.openEditors() == 0u && notes.openEditors() == 0u && late.state == null)
    scope.cancel()
    println("Compose live model passed")
}
