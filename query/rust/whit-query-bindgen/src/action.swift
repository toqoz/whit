// Reached without a module name: Swift _Concurrency Foundation Observation

public enum @NAME@ActionError: Swift.Error {
    case busy
    case failed(@ERROR@)
}

#if canImport(SwiftUI) || WHIT_OBSERVATION
@Observation.Observable
#endif
@_Concurrency.MainActor
public final class @NAME@Action {
    /// Name the application's types through UniFFI's own declarations, so the
    /// file never spells them and follows any uniffi.toml rename.
    public protocol Command {
        associatedtype WhitInput
        func runCommand(⟪_ ⟫input: WhitInput) -> @NAME@Outcome
    }
    public protocol Outcome {
        associatedtype WhitFailure
        static func failed(reason: WhitFailure) -> Self
@OUTPUT_REQUIREMENT@    }

    private let command: @NAME@Command
    private let rejectsOverlap: Swift.Bool
    private var pending = 0
    private var generation: Swift.UInt64 = 0
    public var isRunning: Swift.Bool { pending > 0 }
    public private(set) var error: @ERROR@?

    public init(_ command: @NAME@Command) {
        self.command = command
        rejectsOverlap = command.rejectsOverlap()
    }

    public func callAsFunction(_ input: @INPUT@) async throws(@NAME@ActionError) -> @OUTPUT@ {
        guard !rejectsOverlap || pending == 0 else { throw .busy }
        pending += 1
        defer { pending -= 1 }
        generation &+= 1
        let ticket = generation
        error = nil
        @CAPTURE@let outcome: @NAME@Outcome = await withCheckedContinuation { continuation in
            Foundation.DispatchQueue.global(qos: .userInitiated).async { [command] in
                continuation.resume(returning: @CALL@)
            }
        }
        switch outcome {
        @SUCCESS@
        case .busy: throw .busy
        case .failed(let reason):
            if ticket == generation { error = reason }
            throw .failed(reason)
        }
    }
}

extension @NAME@Command: @NAME@Action.Command {}
extension @NAME@Outcome: @NAME@Action.Outcome {}
