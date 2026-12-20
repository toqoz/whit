
public enum WhitTracing {
    // Spelled out rather than @TaskLocal, whose expansion names TaskLocal
    // without its module.
    private static let span = _Concurrency.TaskLocal<WhitTrace?>(wrappedValue: nil)

    public static var current: WhitTrace? { span.get() }

    public static func event(_ name: Swift.String) {
        current?.event(⟨name: ⟩name)
    }

    public static func withSpan<T>(
        _ name: Swift.String,
        isolation: isolated (any _Concurrency.Actor)? = #isolation,
        _ work: () async throws -> T
    ) async rethrows -> T {
        let child = WhitTrace(⟨operation: ⟩name, ⟨parent: ⟩current)
        return try await span.withValue(child, operation: work, isolation: isolation)
    }
}

#if canImport(OSLog)
import OSLog

public final class WhitSystemLog: WhitLogSink, Swift.Sendable {
    private let logger: os.Logger
    public init(subsystem: Swift.String) {
        logger = os.Logger(subsystem: subsystem, category: "whit")
    }
    public func writeLine(⟪_ ⟫line: Swift.String) {
        logger.info("\(line, privacy: .private)")
    }
}
#endif
