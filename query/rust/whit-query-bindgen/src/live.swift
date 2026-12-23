// Reached without a module name: Swift _Concurrency Foundation Observation SnapshotObserver

private final class @NAME@ModelRelay: @NAME@ModelListener, @unchecked Swift.Sendable {
    private let send: @Sendable (@SOURCE@.WhitState) -> Swift.Void
    init(_ send: @escaping @Sendable (@SOURCE@.WhitState) -> Swift.Void) { self.send = send }
    func changed(⟪_ ⟫state: @SOURCE@.WhitState) { send(state) }
}

/// Shows one @SOURCE@, which owns the state. Share it between the screens on
/// the same key with a SharedPool. Creating one is cheap: open it in a task.
#if canImport(SwiftUI) || WHIT_OBSERVATION
@Observation.Observable
#endif
@_Concurrency.MainActor
public final class @NAME@Model {
    /// Name the application's types through UniFFI's own declarations, so the
    /// file never spells them and follows any uniffi.toml rename.
    public protocol WhitSource {
        associatedtype WhitState: Swift.Sendable
        func state() -> WhitState
    }

    /// Nil until opened.
    public private(set) var state: @SOURCE@.WhitState?
    /// Why it could not be opened. The pool replaces such a model on next use.
    public private(set) var openError: (any Swift.Error)?
    /// The opened object, for calls the model does not make itself.
    public private(set) var source: @SOURCE@?
@INPUT_STORAGE@
    private let connect: @Sendable () throws -> @SOURCE@
    private var opening: _Concurrency.Task<Swift.Void, Swift.Never>?
    private var snapshots: SnapshotObserver<@SOURCE@.WhitState>?
@IF_COMMAND@
    private var action: @COMMAND@Action?
@END_COMMAND@

    /// connect finds or creates the Rust object. It runs once, on a worker.
    public init(_ connect: @escaping @Sendable () throws -> @SOURCE@) { self.connect = connect }

    /// Whether another screen can still use this model. Pass it to SharedPool.
    public var reusable: Swift.Bool { @REUSABLE@ }

    /// Connect once. Later calls wait for the same attempt.
    public func open() async {
        if let opening { return await opening.value }
        let connect = connect
        let task = _Concurrency.Task { @_Concurrency.MainActor in
            do {
                attach(try await Self.background(connect))
            } catch {
                openError = error
            }
        }
        opening = task
        await task.value
    }

    private func attach(_ source: @SOURCE@) {
        self.source = source
@IF_COMMAND@
        action = @COMMAND@Action(source.command())
@END_COMMAND@
        let snapshots = SnapshotObserver<@SOURCE@.WhitState>(sequence: { $0.sequence }) { [weak self] in self?.show($0) }
        self.snapshots = snapshots
        snapshots.start(read: { source.state() }) { send in
            let id = source.addModelListener(⟨listener: ⟩@NAME@ModelRelay(send))
            return { source.removeModelListener(⟨id: ⟩id) }
        }
    }

    private func show(_ next: @SOURCE@.WhitState) {
@SHOW_INPUTS@
        state = next
    }
@INPUTS@
@IF_FLUSH@

    /// Save now, when leaving the screen or the foreground. The running call
    /// keeps the model alive, and the save continues if its task is cancelled.
    public func flush() async throws {
        guard let source, let snapshots else { return }
        snapshots.accept(try await Self.background { try source.flush() })
    }
@END_FLUSH@
@IF_COMMAND@

    /// Capture input synchronously and run it to the end, even after the screen
    /// leaves. A refused submission returns false without a callback. The state
    /// includes the result before completion runs.
    @discardableResult
    public func submit(
        _ input: @COMMAND@Command.WhitInput,
        completion: @escaping @_Concurrency.MainActor (@COMMAND@Outcome) -> Swift.Void = { _ in }
    ) -> Swift.Bool {
        guard let source, let snapshots, let action else { return false }
        let accepted = action.submit(input) { [self] outcome in
            self.snapshots?.accept(source.state())
            completion(outcome)
        }
        snapshots.accept(source.state())
        return accepted
    }
@END_COMMAND@

    // Blocking work must not occupy the threads Swift concurrency shares.
    private static func background<T: Swift.Sendable>(_ work: @escaping @Sendable () throws -> T) async throws -> T {
        try await _Concurrency.withCheckedThrowingContinuation { continuation in
            Foundation.DispatchQueue.global(qos: .userInitiated).async {
                continuation.resume(with: Swift.Result(catching: work))
            }
        }
    }
}

extension @SOURCE@: @NAME@Model.WhitSource {}
