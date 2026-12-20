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
    public func writeLine(⟪_ ⟫line: Swift.String) {
        logger.info("\(line, privacy: .private)")
    }
}
#endif
