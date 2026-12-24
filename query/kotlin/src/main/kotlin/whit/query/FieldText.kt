package whit.query

/**
 * The text one field shows, which can be older than its model's text until
 * the field is drawn again. Give each field its own. A field that draws
 * itself uses this directly. rememberEdit does it for a Compose field.
 * Main thread only.
 */
class FieldText(shown: String = "") {
    private class Expected(val text: String, val draw: () -> Boolean)

    /** What the field shows now. */
    var shown: String = shown
        private set
    private var expected: Expected? = null
    /** Whether an operation of this field has yet to finish or be drawn. */
    val expecting: Boolean get() = expected != null

    /**
     * Pass on what the person typed, with the text it was typed over. [edit]
     * returns false if it refused the text. The field then still counts as
     * showing the old text, so draw that or the model's text again.
     */
    fun typed(text: String, edit: (text: String, from: String) -> Boolean): Boolean {
        if (!edit(text, shown)) return false
        drew(text)
        return true
    }

    /**
     * An operation of this field will put [text] in the model. [follow] then
     * calls [draw] once, instead of treating it as a change from outside.
     * [draw] returns false if the field can no longer draw it as its own change.
     */
    fun expect(text: String, draw: () -> Boolean) {
        expected = Expected(text, draw)
    }

    /**
     * The operation for [text] is over. [follow] the model's text first if it
     * succeeded. A later operation's expectation stays.
     */
    fun stopExpecting(text: String) {
        if (expected?.text == text) expected = null
    }

    /** Whether [follow] would keep the field: it shows [text] or expects it. */
    fun knows(text: String): Boolean = shown == text || expected?.text == text

    /**
     * Call when the model's text may have changed. False means that it came
     * from outside: replace what the field shows and call [drew].
     */
    fun follow(text: String): Boolean {
        if (shown == text) return true
        val own = expected?.takeIf { it.text == text } ?: return false
        expected = null
        return own.draw()
    }

    /** The field now shows [text]. */
    fun drew(text: String) {
        if (shown == text) return
        shown = text
        expected = null
    }
}
