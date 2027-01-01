#if canImport(WhitQuery)
import WhitQuery
#endif

// A direct UniFFI reader for comparing the same list and rendering code.
@MainActor
final class ManualDirectory {
    private let session: CatalogSession
    private let delay: Duration
    private var reload: (() -> Void)?
    private let reads = Reads()
    // The revision of the last rows it read. The model shows them a little later.
    var revision: UInt64? { reads.revision }
    var isReading: Bool { reads.requested != reads.finished }

    // On its own, so that the closures below do not keep the driver in memory.
    @MainActor
    private final class Reads {
        var requested = 0
        var finished = 0
        var revision: UInt64?
    }

    // A test can delay each read.
    init(_ session: CatalogSession, delay: Duration = .zero) {
        self.session = session
        self.delay = delay
    }
    func refresh() { reload?() }

    func observed() -> DirectoryModel {
        DirectoryModel(key: "") { [self, reads] initial in
            let (values, output) = AsyncStream<DirectoryModel.Frame>.makeStream(bufferingPolicy: .bufferingNewest(1))
            var filter = initial
            var current: DirectoryRows?
            var top: UInt32? = initial.isEmpty ? 100500 : nil
            let (requests, input) = AsyncStream<(Int, String, UInt32?)>.makeStream(bufferingPolicy: .bufferingNewest(1))
            @MainActor func request(_ text: String, _ anchor: UInt32?) {
                reads.requested += 1
                input.yield((reads.requested, text, anchor))
            }
            let worker = Task { [session, delay] in
                for await (number, text, anchor) in requests {
                    if delay > .zero { try? await Task.sleep(for: delay) }
                    let rows = await Task.detached(priority: .userInitiated) {
                        session.manualWindow(filter: text, anchor: anchor)
                    }.value
                    guard !Task.isCancelled, text == filter else { continue }
                    current = rows
                    reads.revision = rows.revision
                    reads.finished = number
                    let window = QueryWindow(anchorIndex: rows.anchorIndex.map(Int.init),
                                             hasBefore: rows.hasBefore, hasAfter: rows.hasAfter)
                    output.yield(QueryFrame(revision: rows.revision, data: rows.items, error: nil,
                                            isFetching: false, isPreviousData: false, window: window))
                }
            }
            let subscription = Subscription(values: values) {
                input.finish()
                worker.cancel()
                output.finish()
            }
            reload = { request(filter, top) }
            reload?()
            return QuerySession(subscription: subscription, setKey: { next in
                filter = next
                current = nil
                top = nil
                request(filter, nil)
            }, visible: { revision, range in
                guard let rows = current, rows.revision == revision, range.upperBound <= rows.items.count else { return }
                top = range.lowerBound == 0 && !rows.hasBefore ? nil : rows.items[range.lowerBound].id
                if (rows.hasBefore && range.lowerBound <= 15) ||
                    (rows.hasAfter && rows.items.count - range.upperBound <= 15) {
                    current = nil
                    request(filter, rows.items[range.lowerBound + range.count / 2].id)
                }
            })
        }
    }
}
