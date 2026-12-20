// Reached without a module name: Swift _Concurrency Observation
#if canImport(SwiftUI) || WHIT_OBSERVATION
import Observation
#endif

/// The binding for a single active view. Supply only the operations it needs.
@_Concurrency.MainActor
public struct QuerySession<Key, Value: Swift.Sendable> {
    public let subscription: Subscription<Value>
    public let setKey: (Key) -> Swift.Void
    public let visible: (Swift.UInt64, Swift.Range<Swift.Int>) -> Swift.Void
    public let positionAt: (Swift.UInt64, Swift.Int) -> Swift.String?

    public init(subscription: Subscription<Value>,
                setKey: @escaping (Key) -> Swift.Void,
                visible: @escaping (Swift.UInt64, Swift.Range<Swift.Int>) -> Swift.Void = { _, _ in },
                positionAt: @escaping (Swift.UInt64, Swift.Int) -> Swift.String? = { _, _ in nil }) {
        self.subscription = subscription
        self.setKey = setKey
        self.visible = visible
        self.positionAt = positionAt
    }
}

/// Own one model per view. Keep the store and driver shared across views.
#if canImport(SwiftUI) || WHIT_OBSERVATION
@Observation.Observable
#endif
@_Concurrency.MainActor
public final class QueryModel<Key: Swift.Equatable, Value: Swift.Sendable> {
    public private(set) var value: Value?
    public private(set) var showLoading = false
    public var key: Key {
        didSet {
            if oldValue != key { session?.setKey(key) }
        }
    }
    private let open: (Key, QueryPosition?) -> QuerySession<Key, Value>
    private let loading: (Value) -> Swift.Bool
    private let delay: Swift.Duration
    private var session: QuerySession<Key, Value>?
    var isRunning: Swift.Bool { session != nil }
    private var indicator: _Concurrency.Task<Swift.Void, Swift.Never>?

    public init(key: Key, loadingDelay: Swift.Duration = .milliseconds(150),
                loading: @escaping (Value) -> Swift.Bool,
                open: @escaping (Key) -> QuerySession<Key, Value>) {
        self.key = key
        self.open = { key, _ in open(key) }
        self.loading = loading
        self.delay = loadingDelay
    }

    public init(key: Key, loadingDelay: Swift.Duration = .milliseconds(150),
                loading: @escaping (Value) -> Swift.Bool,
                openWithPosition: @escaping (Key, QueryPosition?) -> QuerySession<Key, Value>) {
        self.key = key
        self.open = openWithPosition
        self.loading = loading
        self.delay = loadingDelay
    }

    public func positionAt(revision: Swift.UInt64, index: Swift.Int) -> Swift.String? {
        guard index >= 0, index <= Swift.Int(Swift.UInt32.max) else { return nil }
        return session?.positionAt(revision, index)
    }

    private func setLoading(_ active: Swift.Bool) {
        if !active {
            indicator?.cancel()
            indicator = nil
            if showLoading { showLoading = false }
        } else if indicator == nil {
            indicator = _Concurrency.Task { [weak self, delay] in
                do { try await _Concurrency.Task.sleep(for: delay) } catch { return }
                if !_Concurrency.Task.isCancelled { self?.showLoading = true }
            }
        }
    }

    public func visible(revision: Swift.UInt64, range: Swift.Range<Swift.Int>) {
        guard range.lowerBound >= 0, !range.isEmpty, range.upperBound <= Swift.Int(Swift.UInt32.max) else { return }
        session?.visible(revision, range)
    }

    /// Use from a structured view task. Cancellation releases the Rust handle.
    public func run() async {
        await consume { [weak self] value in self?.value = value }
    }

    func consume(restoring: QueryPosition? = nil, _ receive: (Value) -> Swift.Void) async {
        session?.subscription.cancel()
        setLoading(false)
        value = nil
        let current = open(key, restoring)
        session = current
        defer {
            current.subscription.cancel()
            if session?.subscription === current.subscription {
                session = nil
                setLoading(false)
            }
        }
        for await next in current.subscription.values {
            guard !_Concurrency.Task.isCancelled, session?.subscription === current.subscription else { break }
            receive(next)
            setLoading(loading(next))
        }
    }
}

public struct PageSlice<Row: Swift.Sendable, Failure: Swift.Sendable>: Swift.Sendable {
    public let revision: Swift.UInt64?
    public let items: [Row]
    public let loading: Swift.Bool
    public let error: Failure?
    public let anchorIndex: Swift.Int?
    public let hasBefore: Swift.Bool
    public let hasAfter: Swift.Bool

    public init(revision: Swift.UInt64?, items: [Row], loading: Swift.Bool, error: Failure?,
                anchorIndex: Swift.Int?, hasBefore: Swift.Bool, hasAfter: Swift.Bool) {
        self.revision = revision
        self.items = items
        self.loading = loading
        self.error = error
        self.anchorIndex = anchorIndex
        self.hasBefore = hasBefore
        self.hasAfter = hasAfter
    }
}
