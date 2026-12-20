// Reached without a module name: Swift _Concurrency Foundation Observation

public enum @NAME@ActionError: Swift.Error {
    case busy
    case failed(@ERROR@)
    /// Check durable state before deciding whether to repeat the operation.
    case indeterminate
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
        func begin(⟪_ ⟫input: WhitInput) -> @NAME@Invocation?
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

    /// Capture input synchronously. A refused submission returns false without a callback.
    @discardableResult
    public func submit(
        _ input: @INPUT@,
        completion: @escaping @_Concurrency.MainActor (@NAME@Outcome) -> Swift.Void = { _ in }
    ) -> Swift.Bool {
        guard !rejectsOverlap || pending == 0,
              let invocation = command.begin(⟨input: ⟩input) else { return false }
        pending += 1
        generation &+= 1
        let ticket = generation
        error = nil
        @CAPTURE@_Concurrency.Task { @_Concurrency.MainActor in
            let outcome: @NAME@Outcome = await _Concurrency.withCheckedContinuation { continuation in
                Foundation.DispatchQueue.global(qos: .userInitiated).async {
                    continuation.resume(returning: @CALL@)
                }
            }
            if case .failed(let reason) = outcome, ticket == generation { error = reason }
            pending -= 1
            completion(outcome)
        }
        return true
    }

    public func callAsFunction(_ input: @INPUT@) async throws(@NAME@ActionError) -> @OUTPUT@ {
        let outcome: @NAME@Outcome = await _Concurrency.withCheckedContinuation { continuation in
            let accepted = submit(input) { continuation.resume(returning: $0) }
            if !accepted { continuation.resume(returning: .busy) }
        }
        switch outcome {
        @SUCCESS@
        case .busy: throw .busy
        case .failed(let reason): throw .failed(reason)
        case .indeterminate: throw .indeterminate
        }
    }
}

extension @NAME@Command: @NAME@Action.Command {}
extension @NAME@Outcome: @NAME@Action.Outcome {}
