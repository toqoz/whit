#if DEBUG
import Testing
@testable import WhitLogBox

@MainActor
struct LogBoxTests {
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
        let frame = "rust.backtrace 0: [whit:v1 macho abc123 aarch64 0x147] <unknown>"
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
