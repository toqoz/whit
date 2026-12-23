// Reached without a module name: Swift _Concurrency

/// Merge complete snapshots returned by calls and delivered by a listener.
/// Use one observer per source with a strictly increasing sequence. Capture
/// the owner weakly in apply if it keeps the observer alive.
@_Concurrency.MainActor
public final class SnapshotObserver<Value: Swift.Sendable> {
    private let sequence: (Value) -> Swift.UInt64
    private let apply: (Value) -> Swift.Void
    private var release: (@Sendable () -> Swift.Void)?
    private var started = false
    private var closed = false
    private var latest: Swift.UInt64?
    private var pending: Value?
    private var delivering = false

    public init(sequence: @escaping (Value) -> Swift.UInt64, apply: @escaping (Value) -> Swift.Void) {
        self.sequence = sequence
        self.apply = apply
    }

    /// Subscribe once before reading the initial snapshot. The listener can
    /// run on any thread. Return a thread-safe unsubscribe function.
    public func start(
        read: () -> Value,
        subscribe: (@escaping @Sendable (Value) -> Swift.Void) -> @Sendable () -> Swift.Void
    ) {
        guard !started, !closed else { return }
        started = true
        let stop = subscribe { [weak self] value in
            _Concurrency.Task { @_Concurrency.MainActor [weak self] in self?.accept(value) }
        }
        guard !closed else { stop(); return }
        release = stop
        accept(read())
    }

    /// Apply a synchronous result immediately. If rendering calls back in,
    /// finish that render first and then apply the newest complete snapshot.
    public func accept(_ value: Value) {
        guard started, !closed else { return }
        let next = sequence(value)
        if let latest, next <= latest { return }
        latest = next
        pending = value
        guard !delivering else { return }
        delivering = true
        defer { delivering = false }
        while let value = pending {
            pending = nil
            apply(value)
        }
    }

    /// Unsubscribe once and ignore even notifications already in flight.
    public func close() {
        guard !closed else { return }
        closed = true
        pending = nil
        let stop = release
        release = nil
        stop?()
    }

    deinit { release?() }
}
