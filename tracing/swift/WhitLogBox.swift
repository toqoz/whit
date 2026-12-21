#if DEBUG
import Foundation
import Observation

/// A local, in-memory Debug console. Give each panic reporter its own box.
@MainActor @Observable
public final class WhitLogBox {
    private nonisolated let inbox = Inbox()
    private(set) var entries: [Entry] = []
    private var hidden: Entry.ID?

    public init() {}

    /// Forward lines from the panic reporter on its original worker thread.
    public nonisolated func report(_ line: String) {
        if line == "rust.panic" || line.hasPrefix("rust.panic ") {
            receive(.entry(.panic, clipped(line)))
        } else if line.hasPrefix("rust.backtrace ") {
            receive(.frame(clipped(line)))
        }
    }

    /// Only send messages that are safe to display on a developer device.
    public nonisolated func warning(_ message: String) {
        receive(.entry(.warning, clipped(message)))
    }

    public nonisolated func error(_ message: String) {
        receive(.entry(.error, clipped(message)))
    }

    public func clear() {
        inbox.clear()
        entries = []
        hidden = nil
    }

    var banner: Entry? {
        entries.last?.id == hidden ? nil : entries.last
    }

    func hide() {
        hidden = entries.last?.id
    }

    private nonisolated func receive(_ item: Item) {
        guard inbox.append(item) else { return }
        Task { @MainActor [weak self] in
            guard let self else { return }
            self.entries = self.inbox.snapshot()
        }
    }
}

struct Entry: Identifiable, Sendable {
    enum Kind: String, Sendable { case panic = "Rust panic", warning = "Warning", error = "Error" }

    let id = UUID()
    let kind: Kind
    let header: String
    var frames: [String] = []

    var message: String {
        guard kind == .panic else { return header }
        guard let marker = header.range(of: " message="), marker.upperBound < header.endIndex else {
            return "No message"
        }
        return String(header[marker.upperBound...])
    }

    private var site: (file: Substring, line: Substring, column: Substring)? {
        guard kind == .panic else { return nil }
        let end = header.range(of: " message=")?.lowerBound ?? header.endIndex
        guard let match = header[..<end].wholeMatch(of: /rust\.panic file=(.+) line=([0-9]+) column=([0-9]+)/)
        else { return nil }
        return (match.1, match.2, match.3)
    }

    var location: String? {
        guard let site else { return nil }
        return "\(site.file):\(site.line):\(site.column)"
    }

    // Match inlined symbols too. A later frame can make the site ambiguous.
    var leadingFrameCount: Int {
        guard let site else { return 0 }
        let suffix = " at \(site.file):\(site.line)"
        let inline = suffix + " <- "
        var match: Int?
        for (index, frame) in frames.enumerated() where frame.hasSuffix(suffix) || frame.contains(inline) {
            guard match == nil else { return 0 }
            match = index
        }
        return match ?? 0
    }

    // Put resolved names first in the narrow sheet. Keep the entire marker
    // for unresolved frames and always copy the original, unmodified lines.
    func displayFrame(at index: Int) -> String {
        let raw = frames[index].dropFirst("rust.backtrace ".count)
        guard let marker = raw.range(of: ": [whit:v2 "),
              let end = raw[marker.upperBound...].firstIndex(of: "]") else { return String(raw) }
        let symbol = raw[end...].dropFirst(2)
        guard !symbol.isEmpty, symbol != "<unknown>" else { return String(raw[...end]) }
        return "\(raw[..<marker.lowerBound]): \(symbol)"
    }

    var report: String { ([header] + frames).joined(separator: "\n") }
}

private enum Item {
    case entry(Entry.Kind, String)
    case frame(String)
}

// The worker may send an entire stack while the UI is busy. Keep the bounded
// history here and schedule at most one pending main-actor update. All mutable
// state is protected by the lock. No callbacks run inside it.
private final class Inbox: @unchecked Sendable {
    private let lock = NSLock()
    private var entries: [Entry] = []
    private var pending = false

    func append(_ item: Item) -> Bool {
        lock.withLock {
            switch item {
            case let .entry(kind, header):
                if entries.count == 20 { entries.removeFirst() }
                entries.append(Entry(kind: kind, header: header))
            case .frame(let line):
                // A warning can arrive between a panic and its stack. A frame
                // without a preceding panic, e.g. after Clear, is discarded.
                guard let index = entries.lastIndex(where: { $0.kind == .panic }),
                      entries[index].frames.count < 128 else { return false }
                entries[index].frames.append(line)
            }
            guard !pending else { return false }
            pending = true
            return true
        }
    }

    func clear() {
        lock.withLock { entries.removeAll() }
    }

    func snapshot() -> [Entry] {
        lock.withLock {
            pending = false
            return entries
        }
    }
}

private func clipped(_ text: String) -> String {
    let bytes = text.utf8
    guard bytes.prefix(1025).count > 1024 else { return text }
    var end = bytes.index(bytes.startIndex, offsetBy: 1021)
    while bytes[end] & 0xc0 == 0x80 { bytes.formIndex(before: &end) }
    return String(decoding: bytes[..<end], as: UTF8.self) + "…"
}
#endif
