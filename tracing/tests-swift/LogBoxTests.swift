#if DEBUG
import Testing
@testable import WhitLogBox

@MainActor
struct LogBoxTests {
    private let marker = "[whit:v2 component macho 00112233445566778899aabbccddeeff aarch64 0x147]"

    private func waitUntil(_ predicate: () -> Bool) async throws {
        let end = ContinuousClock.now + .seconds(5)
        while !predicate(), ContinuousClock.now < end {
            try await Task.sleep(for: .milliseconds(5))
        }
        try #require(predicate())
    }

    @Test func workerReportsStayTogetherAndCopyKeepsFrameIdentity() async throws {
        let box = WhitLogBox()
        let panic = "rust.panic file=lib.rs line=7 column=13 message=invalid line=5 message=value"
        let frame = "rust.backtrace 0: \(marker) <unknown>"
        await Task.detached {
            box.report("rust.backtrace 0: orphan")
            box.report("trace message=rust.panic")
            box.report(panic)
            box.warning("An explicit warning")
            box.report(frame)
        }.value
        try await waitUntil { box.entries.first?.frames.count == 1 }
        #expect(box.entries.count == 2)
        let first = try #require(box.entries.first)
        #expect(first.kind == .panic)
        #expect(first.message == "invalid line=5 message=value")
        #expect(first.location == "lib.rs:7:13")
        #expect(first.report == panic + "\n" + frame)
        #expect(box.banner?.kind == .warning)
    }

    @Test func keepTheFirstMatchWhenCallersRepeatThePanicSite() {
        let panic = "rust.panic file=note.rs line=12 column=4 message=write failed"
        let first = "rust.backtrace 0: \(marker) <unknown>"
        let hook = "rust.backtrace 1: \(marker) app::hook at note.rs:123"
        let other = "rust.backtrace 2: \(marker) app::other at other_note.rs:12"
        let origin = "rust.backtrace 3: \(marker) app::write at note.rs:12 <- app::run"
        let caller = "rust.backtrace 4: \(marker) app::run at note.rs:12"
        let recursive = "rust.backtrace 5: \(marker) app::run at note.rs:12"
        var entry = Entry(kind: .panic, header: panic, frames: [first, hook, other])
        #expect(entry.leadingFrameCount == 0)
        entry.frames.append(origin)
        #expect(entry.leadingFrameCount == 3)
        entry.frames += [caller, recursive]
        #expect(entry.leadingFrameCount == 3)
        #expect(entry.displayFrame(at: entry.leadingFrameCount) == "3: app::write at note.rs:12 <- app::run")
        #expect(entry.report == [panic, first, hook, other, origin, caller, recursive].joined(separator: "\n"))
    }

    @Test func missingOrIncompleteLocationKeepsAllFrames() {
        let frames = ["rust.backtrace 0: \(marker)", "rust.backtrace 1: \(marker) app::write at note.rs:12"]
        for header in ["rust.panic message=file=note.rs line=12 column=4", "rust.panic file=note.rs line=12"] {
            #expect(Entry(kind: .panic, header: header, frames: frames).leadingFrameCount == 0)
        }
    }

    @Test func hiddenBannerWaitsForAnotherIncident() async throws {
        let box = WhitLogBox()
        box.report("rust.panic")
        try await waitUntil { box.banner != nil }
        #expect(box.banner?.location == nil)
        box.hide()
        box.report("rust.backtrace 0: example")
        try await waitUntil { box.entries.last?.frames.count == 1 }
        #expect(box.banner == nil)
        box.error("rust.panic message=literal text")
        try await waitUntil { box.banner?.kind == .error }
        #expect(box.banner?.message == "rust.panic message=literal text")
        #expect(box.banner?.location == nil)
    }

    @Test func clearingAlsoDropsQueuedMessagesAndLateFrames() async throws {
        let box = WhitLogBox()
        box.report("rust.panic message=old")
        box.clear()
        box.report("rust.backtrace 0: late")
        box.report("rust.panic message=new")
        box.report("rust.backtrace 0: current")
        try await waitUntil { box.entries.last?.frames.count == 1 }
        #expect(box.entries.count == 1)
        #expect(box.entries.first?.report == "rust.panic message=new\nrust.backtrace 0: current")
    }

    @Test func burstsAreBoundedWhileTheMainActorIsBusy() async throws {
        let box = WhitLogBox()
        for n in 0..<40 { box.warning("Item \(n)") }
        box.report("rust.panic message=" + String(repeating: "🦀", count: 512))
        for n in 0..<200 { box.report("rust.backtrace \(n): " + String(repeating: "x", count: 2000)) }
        try await waitUntil { box.banner != nil }
        #expect(box.entries.count == 20)
        #expect(box.entries.first?.message == "Item 21")
        let last = try #require(box.entries.last)
        #expect(last.frames.count == 128)
        #expect(last.header.utf8.count <= 1024)
        #expect(last.message.hasSuffix("🦀…"))
        #expect(last.frames.allSatisfy { $0.utf8.count <= 1024 })
    }
}
#endif
