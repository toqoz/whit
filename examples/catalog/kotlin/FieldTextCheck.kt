import whit.query.FieldText

/**
 * One field over a model that lags the editor, as DraftModel lags Rust. The
 * editor keeps a change from outside, refuses input during an operation and
 * takes it again before the field hears of the result.
 */
private class FieldSetup(val revertsRefusedText: Boolean) {
    var latest = "m"
    var model = "m"
    /** What the person really sees. The checks trust this and not [field]. */
    var screen = "m"
    /** The last text the person saw that the editor also had. */
    var seen = "m"
    var busy = false
    val field = FieldText("m")
    var keys = 0
    var changes = 0
    var undo = 0
    /** The text of the newest insertion. */
    var proposed: String? = null
    val completed = mutableSetOf<String>()
    /** Finished insertions whose completion has not reached the field. */
    val outcomes = ArrayDeque<Pair<String, Boolean>>()
    var insertions = 0
    /** The insertion is the editor's newest change and is not drawn yet. */
    var owed = false

    fun type() {
        val text = screen + "abc"[keys++]
        val taken = field.typed(text) { new, from ->
            val ok = !busy && from == latest
            check(ok == (!busy && seen == latest)) { "typed $text over $seen, editor had $latest" }
            if (ok) {
                seen = new
                latest = new
                owed = false
            }
            model = latest
            ok
        }
        if (taken || !revertsRefusedText) screen = text
    }

    fun change(text: String) {
        changes++
        latest = text
        owed = false
    }

    fun draw() {
        if (!field.follow(model)) {
            screen = model
            seen = model
            field.drew(model)
        } else if (field.shown == model) screen = model
    }

    fun insert() {
        val text = "$screen+${insertions++}"
        val sent = seen
        // Submitting also brings the model up to date.
        model = latest
        busy = true
        proposed = text
        field.expect(text) {
            check(seen == sent && model == text && text !in completed) { "$text was drawn over $seen for $model" }
            owed = false
            undo++
            screen = text
            seen = text
            field.drew(text)
            true
        }
    }

    fun finish(ok: Boolean) {
        busy = false
        outcomes += proposed!! to ok
        if (ok) {
            latest = proposed!!
            owed = true
        }
    }

    fun complete() {
        val (text, ok) = outcomes.removeFirst()
        model = latest
        if (ok) draw()
        field.stopExpecting(text)
        completed += text
    }

    fun steps(): List<() -> Unit> = buildList {
        if (keys < 3) add(::type)
        // An operation holds the editor, so nothing else changes its text.
        if (changes < 2 && !busy) {
            add { change("xy"[changes].toString()) }
            // Another screen can also arrive at the text this field proposed.
            proposed?.let { add { change(it) } }
        }
        if (model != latest) add { model = latest }
        if (field.shown != model || screen != model) add(::draw)
        if (!busy && insertions < 2 && screen == latest && field.shown == latest) add(::insert)
        if (busy) {
            add { finish(true) }
            add { finish(false) }
        }
        if (outcomes.isNotEmpty()) add(::complete)
    }

    fun settle() {
        if (busy) finish(true)
        while (outcomes.isNotEmpty()) complete()
        model = latest
        draw()
        check(screen == latest && field.shown == latest) { "$screen is not $latest" }
        check(!owed) { "an insertion was not drawn as the field's own" }
        val text = screen + "z"
        check(field.typed(text) { _, from -> from == latest }) { "a current field was refused" }
    }
}

/** Every order of up to ten steps, for a field that drops refused input and one that keeps it. */
fun checkFieldText() {
    var orders = 0
    fun explore(reverts: Boolean, path: List<Int>) {
        fun replay() = FieldSetup(reverts).also { s -> path.forEach { s.steps()[it]() } }
        orders++
        val choices = replay().steps().size
        replay().settle()
        if (path.size < 10) repeat(choices) { explore(reverts, path + it) }
    }
    for (reverts in listOf(true, false)) explore(reverts, emptyList())
    println("A field kept every change it had not shown in $orders orders")
}
