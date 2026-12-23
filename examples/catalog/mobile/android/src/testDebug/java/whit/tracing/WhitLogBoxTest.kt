package whit.tracing

import org.junit.Assert.*
import org.junit.Test

class WhitLogBoxTest {
    private val box = WhitLogBox()
    private val state get() = box.state.value
    private val report = "rust.panic file=note.rs line=12 column=4 message=write failed"
    private val marker = "[whit:v2 component elf abcd aarch64 0x24]"
    private val frame = "rust.backtrace 0: $marker <unknown>"

    @Test fun showNamesFirstAndKeepMarkersForOfflineDecoding() {
        val external = "[whit:v2 external elf deab aarch64 0x40]"
        val name = "sample::write at note.rs:12 <- sample::run"
        val named = "rust.backtrace 2: $marker $name"
        box.report(report)
        box.report(named)
        assertEquals("2: $name", displayFrame(state.entries.single().frames.single()))
        assertEquals("$report\n$named", state.entries.single().text())
        assertEquals("3: $external", displayFrame("rust.backtrace 3: $external <unknown>"))
        assertEquals("4: $marker", displayFrame("rust.backtrace 4: $marker"))
        assertEquals("0: $marker", displayFrame(frame))
        assertEquals("5: $name", displayFrame("rust.backtrace 5: $name"))
        assertEquals("6: [whit:v2 truncated", displayFrame("rust.backtrace 6: [whit:v2 truncated"))
    }

    @Test fun keepTheFirstMatchWhenCallersRepeatThePanicSite() {
        val hook = "rust.backtrace 1: $marker app::hook at note.rs:123"
        val other = "rust.backtrace 2: $marker app::other at other_note.rs:12"
        val origin = "rust.backtrace 3: $marker app::write at note.rs:12 <- app::run"
        val caller = "rust.backtrace 4: $marker app::run at note.rs:12"
        val recursive = "rust.backtrace 5: $marker app::run at note.rs:12"
        listOf(report, frame, hook, other).forEach(box::report)
        assertEquals(0, state.entries.single().leadingFrameCount)
        box.report(origin)
        assertEquals(3, state.entries.single().leadingFrameCount)
        box.report(caller)
        box.report(recursive)
        val entry = state.entries.single()
        assertEquals(3, entry.leadingFrameCount)
        assertEquals("3: app::write at note.rs:12 <- app::run", displayFrame(entry.frames[entry.leadingFrameCount]))
        assertEquals("$report\n$frame\n$hook\n$other\n$origin\n$caller\n$recursive", entry.text())
    }

    @Test fun missingOrIncompleteLocationKeepsAllFrames() {
        for (header in listOf("rust.panic message=file=note.rs line=12 column=4", "rust.panic file=note.rs line=12")) {
            box.report(header)
            box.report(frame)
            box.report("rust.backtrace 1: $marker app::write at note.rs:12")
            assertEquals(0, state.entries.last().leadingFrameCount)
        }
    }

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
