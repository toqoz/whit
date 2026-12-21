// Reached without a module name: Swift _Concurrency os TaskLocal

public enum WhitTracing {
    // The macro's expansion names TaskLocal without its module, so the
    // component cannot have a type named TaskLocal.
    @TaskLocal public static var current: WhitTrace?

    public static func event(_ name: Swift.String) {
        current?.event(⟨name: ⟩name)
    }

    public static func withSpan<T>(
        _ name: Swift.String,
        isolation: isolated (any _Concurrency.Actor)? = #isolation,
        _ work: () async throws -> T
    ) async rethrows -> T {
        let span = WhitTrace(⟨operation: ⟩name, ⟨parent: ⟩current)
        return try await $current.withValue(span, operation: work, isolation: isolation)
    }
}

#if canImport(OSLog)
import OSLog

public final class WhitSystemLog: WhitLogSink, Swift.Sendable {
    private let logger: os.Logger
    public init(subsystem: Swift.String) {
        logger = os.Logger(subsystem: subsystem, category: "whit")
    }

    /// Ordinary trace lines can contain arbitrary application fields.
    public func writeLine(⟪_ ⟫line: Swift.String) {
        logger.info("\(line, privacy: .private)")
    }

    /// Use only for lines delivered directly by the Rust PanicReporter.
    /// Publish frame identifiers for offline symbolication, never the payload or symbols.
    public func writePanicLine(_ line: Swift.String) {
        if line == "rust.panic" {
            logger.error("rust.panic")
        } else if line.hasPrefix("rust.panic ") {
            let details = Swift.String(line.dropFirst("rust.panic ".count))
            logger.error("rust.panic \(details, privacy: .private)")
        } else if let (marker, details) = Self.panicFrame(line) {
            if details.isEmpty {
                logger.notice("\(marker, privacy: .public)")
            } else {
                logger.notice("\(marker, privacy: .public) \(details, privacy: .private)")
            }
        } else {
            logger.info("\(line, privacy: .private)")
        }
    }

    // Rebuild the marker from a closed set of fields. A prefix or closing
    // bracket alone could include a message, symbol, or source path.
    static func panicFrame(_ line: Swift.String) -> (marker: Swift.String, details: Swift.String)? {
        guard line.utf8.prefix(1025).count <= 1024 else { return nil }
        let parts = line.split(separator: "]", maxSplits: 1, omittingEmptySubsequences: false)
        guard parts.count == 2, parts[1].isEmpty || parts[1].hasPrefix(" ") else { return nil }
        let fields = parts[0].split(separator: " ", omittingEmptySubsequences: false)
        guard fields.count == 8, fields[0] == "rust.backtrace",
              let index = Swift.UInt8(fields[1].dropLast()), index < 128, fields[1] == "\(index):",
              fields[2] == "[whit:v2", fields[3] == "component" || fields[3] == "external",
              fields[4] == "macho", fields[5].utf8.count == 32,
              fields[5].contains(where: { $0 != "0" }),
              fields[5].allSatisfy({ $0.isASCII && $0.isHexDigit }),
              ["aarch64", "x86_64", "arm", "x86"].contains(fields[6]),
              fields[7].hasPrefix("0x"), (3...18).contains(fields[7].utf8.count),
              fields[7].dropFirst(2).allSatisfy({ $0.isASCII && $0.isHexDigit })
        else { return nil }
        let marker = "rust.backtrace \(index): [whit:v2 \(fields[3]) macho \(fields[5]) \(fields[6]) \(fields[7])]"
        return (marker, Swift.String(parts[1].dropFirst()))
    }
}
#endif
