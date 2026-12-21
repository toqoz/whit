package whit.tracing

import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.flow.update

// The marker is useful offline but can take several lines on a phone.
private val markedFrame = Regex("""(\d+: )(\[whit:v2 [^\]]+\])(?: (.*))?""")
private val panicLocation = Regex("""rust\.panic file=(.+) line=([0-9]+) column=([0-9]+)""")

internal fun displayFrame(line: String): String {
    val text = line.removePrefix("rust.backtrace ")
    val (number, marker, symbol) = markedFrame.matchEntire(text)?.destructured ?: return text
    return number + if (symbol.isBlank() || symbol == "<unknown>") marker else symbol
}

/** One process-local history per panic sink. Only include this source in Debug. */
class WhitLogBox {
    internal data class Entry(
        val id: Long,
        val title: String,
        val line: String,
        val frames: List<String> = emptyList(),
    ) {
        val message get() = if (title == PANIC) line.substringAfter(" message=", PANIC) else line
        private val site get() = if (title == PANIC) {
            panicLocation.matchEntire(line.substringBefore(" message="))?.destructured
        } else null
        val location get() = site?.let { (file, row, column) -> "$file:$row:$column" }.orEmpty()

        // Symbols can be inlined. Only fold when exactly one frame matches
        // the panic site, including after more frames arrive from the worker.
        val leadingFrameCount: Int get() {
            val (file, row) = site ?: return 0
            val suffix = " at $file:$row"
            val inline = "$suffix <- "
            return frames.indices.singleOrNull {
                frames[it].endsWith(suffix) || frames[it].contains(inline)
            } ?: 0
        }

        fun text() = (listOf(line) + frames).joinToString("\n")
    }

    internal data class State(
        val entries: List<Entry> = emptyList(),
        val visible: Boolean = false,
        val nextId: Long = 0,
    )

    private val history = MutableStateFlow(State())
    internal val state = history.asStateFlow()

    /** Feed lines in order from one PanicReporter worker. Ignore unrelated text. */
    fun report(line: String) {
        when {
            line == "rust.panic" || line.startsWith("rust.panic ") -> add(PANIC, line)
            line.startsWith("rust.backtrace ") -> history.update { state ->
                // A native warning may arrive in the middle of a Rust stack.
                val index = state.entries.indexOfLast { it.title == PANIC }
                if (index < 0) return@update state
                val event = state.entries[index]
                if (event.frames.size >= 128) return@update state
                val entries = state.entries.toMutableList()
                entries[index] = event.copy(frames = event.frames + bounded(line))
                state.copy(entries = entries)
            }
        }
    }

    fun warning(message: String) = add("Warning", message)
    fun error(message: String) = add("Error", message)

    /** Hide until the next event. Trailing frames never reopen the banner. */
    fun dismiss() = history.update { it.copy(visible = false) }

    fun clear() = history.update { State(nextId = it.nextId) }

    private fun add(title: String, line: String) {
        val text = bounded(line)
        history.update {
            val entry = Entry(it.nextId, title, text)
            State(it.entries.takeLast(19) + entry, true, it.nextId + 1)
        }
    }

    // Bound work before encoding even if a caller passes a very large message.
    private fun bounded(line: String): String {
        val bytes = line.take(1024).encodeToByteArray()
        if (bytes.size <= 1024) return bytes.decodeToString()
        var end = 1021
        while ((bytes[end].toInt() and 0xc0) == 0x80) end--
        return bytes.decodeToString(0, end) + "…"
    }

    private companion object {
        const val PANIC = "Rust panic"
    }
}
