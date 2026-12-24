// Reached without a module name: Swift _Concurrency

/// Keep one instance per key and let it go when its last user leaves.
/// Unlike a usual pool, every screen using a key gets the same instance, and
/// nothing stays behind for later. Instances are held weakly: a view, a
/// running task or the app itself uses one by referring to it. Release its
/// resources in deinit, which can run on any thread. Use one pool per account or other owner. Dropping the
/// pool does not end instances still in use, so stop their work separately if
/// it must end with the owner.
@_Concurrency.MainActor
public final class SharedPool<Key: Swift.Hashable, Value: Swift.AnyObject> {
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
    /// call from a view's init, where SwiftUI may discard the result. Keep
    /// create cheap for the same reason, and start work in a task.
    public func using(_ key: Key, create: () -> Value) -> Value {
        if let value = entries[key]?.value, reusable(value) { return value }
        let value = create()
        entries = entries.filter { $0.value.value != nil }
        entries[key] = Entry(value: value)
        return value
    }
}
