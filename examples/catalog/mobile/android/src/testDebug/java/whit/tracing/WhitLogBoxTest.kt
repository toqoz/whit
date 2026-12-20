package whit.tracing

import org.junit.Assert.*
import org.junit.Test

class WhitLogBoxTest {
    private val box = WhitLogBox()
    private val state get() = box.state.value
    private val report = "rust.panic file=note.rs line=12 column=4 message=write failed"
    private val frame = "rust.backtrace 0: [whit:v1 elf abcd aarch64 0x24] <unknown>"

    @Test fun retainRawFramesOnTheRightPanic() {
        box.report("log: $report")
        box.report(frame)
        assertFalse(state.visible)
        box.report(report)
        box.warning("low space")
        box.report(frame)
        box.error("rust.backtrace 1: not a frame")
        box.report("rust.panic message=second")
        box.report("rust.backtrace 0: caller")
        val first = state.entries.first()
        assertEquals("write failed", first.message)
        assertEquals("note.rs:12:4", first.location)
        assertEquals("$report\n$frame", first.text())
        assertEquals("Warning", state.entries[1].title)
        assertEquals("Error", state.entries[2].title)
        assertEquals("", state.entries.last().location)
        assertEquals(listOf("rust.backtrace 0: caller"), state.entries.last().frames)
    }

    @Test fun framesNeverReopenDismissedOrClearedReports() {
        box.report(report)
        assertTrue(state.visible)
        box.dismiss()
        box.report(frame)
        assertFalse(state.visible)
        assertEquals(1, state.entries.single().frames.size)
        box.warning("again")
        assertTrue(state.visible)
        box.clear()
        box.report(frame)
        assertFalse(state.visible)
        assertTrue(state.entries.isEmpty())
    }

    @Test fun retainOnlyBoundedUtf8AndFrames() {
        repeat(25) { box.error("error $it") }
        assertEquals(20, state.entries.size)
        assertEquals("error 5", state.entries.first().message)
        box.warning("a" + "🦀".repeat(1000))
        val text = state.entries.last().message
        assertEquals("a" + "🦀".repeat(255) + "…", text)
        box.report(report)
        repeat(150) { box.report(frame) }
        assertEquals(128, state.entries.last().frames.size)
    }
}
