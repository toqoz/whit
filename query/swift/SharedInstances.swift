// Reached without a module name: Swift _Concurrency

/// Give every screen that opens the same key the same instance.
/// Instances are held weakly, so one lives while a view or a running task
/// refers to it. Release its resources in deinit. Use one per account or other
/// owner, and reach it through the current owner so that signing out ends it.
@_Concurrency.MainActor
public final class SharedInstances<Key: Swift.Hashable, Value: Swift.AnyObject> {
    private struct Entry {
        weak var value: Value?
    }

    private let reusable: (Value) -> Swift.Bool
    private var entries: [Key: Entry] = [:]

    /// reusable decides whether an instance may be given to another screen.
    /// A replaced instance stays alive for the screens that already have it.
    public init(reusable: @escaping (Value) -> Swift.Bool = { _ in true }) {
        self.reusable = reusable
    }

    /// The instance for the key, created if there is none to reuse. Safe to
    /// call from a view's init, where SwiftUI may discard the result.
    public func value(for key: Key, create: () -> Value) -> Value {
        if let value = entries[key]?.value, reusable(value) { return value }
        let value = create()
        entries = entries.filter { $0.value.value != nil }
        entries[key] = Entry(value: value)
        return value
    }
}
