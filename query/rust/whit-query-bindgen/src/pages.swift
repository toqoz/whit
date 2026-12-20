// Reached without a module name: Swift _Concurrency QueryDriver ObservedQuery Subscription QueryFrame QuerySession QueryWindow

private final class @NAME@DriverWake: @NAME@Wake, @unchecked Swift.Sendable {
    private weak var driver: QueryDriver?
    init(_ driver: QueryDriver) { self.driver = driver }
    func wake() { driver?.wake() }
}

@IF_POSITION@
// Reached without a module name: QueryPosition
public typealias @NAME@Position = QueryPosition
@ELSE_POSITION@
@END_POSITION@
public typealias @NAME@Model = ObservedQuery<@KEY@, [@VALUE@], @ERROR@>

@_Concurrency.MainActor
public final class @NAME@Queries {
    /// Name the application's types through UniFFI's own declarations, so the
    /// file never spells them and follows any uniffi.toml rename.
    public protocol Store {
        associatedtype WhitFilter
        associatedtype WhitAnchor
        associatedtype WhitHandle
        func observeAt(⟪_ ⟫filter: WhitFilter, ⟪_ ⟫anchor: WhitAnchor?) -> WhitHandle
    }
    public protocol Rows {
        associatedtype WhitRow
        var items: [WhitRow] { get }
    }
    public protocol Snapshot {
        associatedtype WhitFailure
        var error: WhitFailure? { get }
    }

    private let store: @NAME@Store
    private let driver: QueryDriver
    private let defaultDebounce: Swift.UInt32
    private let defaultKeep: Swift.Bool
    private let defaultDelay: Swift.Duration

    public init(_ store: @NAME@Store, parallelism: Swift.Int = 2) {
        self.store = store
        defaultDebounce = store.defaultDebounceMs()
        defaultKeep = store.defaultKeepPrevious()
        defaultDelay = .milliseconds(store.defaultLoadingDelayMs())
        driver = QueryDriver(parallelism: parallelism, runOne: { store.runOne() }, wakeAfterMs: { store.wakeAfterMs() },
                             takeChanged: { store.takeChanged() })
        store.setWaker(⟨callback: ⟩@NAME@DriverWake(driver))
    }

    public func discard() { store.discard(); driver.wake() }
    public func refresh() { store.refresh(); driver.wake() }
    public func wake() { driver.wake() }
    public func setPaused(_ paused: Swift.Bool) { store.setPaused(⟨paused: ⟩paused); driver.wake() }

    public func observed(_ key: @KEY@, anchor: @ANCHOR@ = nil,
                         debounceMs: Swift.UInt32? = nil, keepPrevious: Swift.Bool? = nil,
                         placeholder: [@VALUE@]? = nil, loadingDelay: Swift.Duration? = nil) -> @NAME@Model {
        let debounceMs = debounceMs ?? defaultDebounce
        let keepPrevious = keepPrevious ?? defaultKeep
        let loadingDelay = loadingDelay ?? defaultDelay
        let initialKey = key
@IF_POSITION@
        return @NAME@Model(key: key, placeholder: placeholder, loadingDelay: loadingDelay,
                           openWithPosition: { [store, driver] key, saved in
            let restored = saved.flatMap { store.positionAnchor(⟨filter: ⟩key, ⟨token: ⟩$0.token) }
            let initialPosition = restored != nil ? saved : nil
            let handle = store.observeAt(⟨filter: ⟩key, ⟨anchor: ⟩restored ?? (key == initialKey ? anchor : nil))
            let session = handle.token()
@ELSE_POSITION@
        return @NAME@Model(key: key, placeholder: placeholder, loadingDelay: loadingDelay) { [store, driver] key in
            let handle = store.observeAt(⟨filter: ⟩key, ⟨anchor: ⟩key == initialKey ? anchor : nil)
@END_POSITION@
            let subscription: Subscription<@NAME@Model.Frame> = driver.observe(token: handle.token(), read: { old in
                guard let next = handle.snapshot(⟨applied: ⟩old?.revision) else { return nil }
                let cached = old?.revision == next.revision ? old : nil
                let window = next.updated.map {
                    QueryWindow(anchorIndex: $0.anchorIndex.map(Swift.Int.init), hasBefore: $0.hasBefore,
@IF_POSITION@
                                hasAfter: $0.hasAfter, anchorExact: $0.anchorExact,
                                initialPosition: initialPosition, session: session)
@ELSE_POSITION@
                                hasAfter: $0.hasAfter, anchorExact: $0.anchorExact)
@END_POSITION@
                } ?? cached?.window
                return QueryFrame(revision: next.revision, data: next.updated?.items ?? cached?.data,
                                  error: next.error, isFetching: next.loading,
                                  isPreviousData: next.previous, readerPanicked: next.readerPanicked, window: window)
            }, release: { handle.unsubscribe() })
            return QuerySession(subscription: subscription, setKey: { filter in
                handle.switchFilter(⟨filter: ⟩filter, ⟨keepPrevious: ⟩keepPrevious, ⟨debounceMs: ⟩debounceMs)
                driver.wake()
            }, visible: driver.viewport { revision, range in
                handle.visible(⟨revision: ⟩revision, ⟨start: ⟩Swift.UInt32(range.lowerBound), ⟨end: ⟩Swift.UInt32(range.upperBound))
@IF_POSITION@
            }, positionAt: { revision, index in
                handle.positionAt(⟨revision: ⟩revision, ⟨index: ⟩Swift.UInt32(index))
@ELSE_POSITION@
@END_POSITION@
            })
@IF_POSITION@
        })
@ELSE_POSITION@
        }
@END_POSITION@
    }
}

extension @NAME@Store: @NAME@Queries.Store {}
extension @NAME@Rows: @NAME@Queries.Rows {}
extension @NAME@Snapshot: @NAME@Queries.Snapshot {}
