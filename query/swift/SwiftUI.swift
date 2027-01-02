// Reached without a module name: Swift _Concurrency SwiftUI UIKit
#if canImport(SwiftUI)
import SwiftUI
#if os(iOS)
import UIKit
#endif

/// The query lifetime follows the enclosing view. Create the model once per
/// identity, e.g. in @State, and mutate its key to reuse the observer.
@available(iOS 17, macOS 14, *)
@_Concurrency.MainActor
public struct QueryView<Key: Swift.Equatable, Value: Swift.Sendable, Content: SwiftUI.View>: SwiftUI.View {
    private let model: QueryModel<Key, Value>
    private let content: (Value?, Swift.Bool) -> Content

    public init(_ model: QueryModel<Key, Value>,
                @SwiftUI.ViewBuilder content: @escaping (Value?, Swift.Bool) -> Content) {
        self.model = model
        self.content = content
    }

    public var body: some SwiftUI.View {
        content(model.value, model.showLoading)
            .task(id: Swift.ObjectIdentifier(model)) { await model.run() }
    }
}

/// A seekable list with stable row identities. Scroll offsets remain native.
@available(iOS 18, macOS 15, *)
@_Concurrency.MainActor
public struct InfiniteQueryList<Key: Swift.Equatable, Row: Swift.Sendable, Failure: Swift.Sendable,
                                ID: Swift.Hashable & Swift.Sendable, Content: SwiftUI.View>: SwiftUI.View {
    private let identity: Swift.ObjectIdentifier
    private let run: @_Concurrency.MainActor (QueryPosition?) async -> Swift.Void
    private let reportRange: (Swift.UInt64, Swift.Range<Swift.Int>) -> Swift.Void
    private let read: () -> ListPage<Row>
    private let capture: (Swift.UInt64, Swift.Int) -> Swift.String?
    private let filter: () -> Key
    private let checkpoint: SwiftUI.Binding<QueryPosition?>?
    @SwiftUI.Environment(\.dynamicTypeSize) private var typeSize
    @SwiftUI.Environment(\.scenePhase) private var scenePhase
    private let loading: () -> Swift.Bool
    private let id: Swift.KeyPath<Row, ID>
    private let content: (Row) -> Content
    @SwiftUI.State private var position = SwiftUI.ScrollPosition(idType: ID.self)
    @SwiftUI.State private var tracking = RowTracking<ID>()
    @SwiftUI.State private var pending: ID?
    @SwiftUI.State private var interacting = false
    @SwiftUI.State private var idle = true
    @SwiftUI.State private var visibleIDs: [ID] = []
    // Row heights depend on the width (rotation, Split View, Stage Manager).
    @SwiftUI.State private var width = 0

    public init(_ model: QueryModel<Key, PageSlice<Row, Failure>>,
                id: Swift.KeyPath<Row, ID>, @SwiftUI.ViewBuilder content: @escaping (Row) -> Content) {
        identity = Swift.ObjectIdentifier(model)
        run = { _ in await model.run() }
        reportRange = { model.visible(revision: $0, range: $1) }
        read = { ListPage(revision: model.value?.revision, items: model.value?.items ?? [],
                          anchorIndex: model.value?.anchorIndex, hasBefore: model.value?.hasBefore ?? false) }
        capture = { _, _ in nil }
        filter = { model.key }
        checkpoint = nil
        loading = { model.showLoading }
        self.id = id
        self.content = content
    }

    public init(_ model: ObservedQuery<Key, [Row], Failure>,
                id: Swift.KeyPath<Row, ID>, restoring checkpoint: SwiftUI.Binding<QueryPosition?>? = nil,
                @SwiftUI.ViewBuilder content: @escaping (Row) -> Content) {
        identity = Swift.ObjectIdentifier(model)
        run = { await model.run(restoring: $0) }
        reportRange = { model.visible(revision: $0, range: $1) }
        read = { ListPage(revision: model.revision, items: model.data ?? [],
                          anchorIndex: model.window?.anchorIndex, anchorExact: model.window?.anchorExact ?? false,
                          hasBefore: model.window?.hasBefore ?? false, session: model.window?.session, initial: model.window?.initialPosition,
                          previous: model.isPreviousData || model.isPlaceholderData,
                          loading: model.isFetching) }
        capture = { model.positionAt(revision: $0, index: $1) }
        filter = { model.key }
        self.checkpoint = checkpoint
        loading = { model.showLoading }
        self.id = id
        self.content = content
    }

    private func report(_ ids: [ID], page: ListPage<Row>) {
        guard let revision = page.revision, !ids.isEmpty, pending == nil,
              tracking.page == page.identity, tracking.initialSession == page.session else { return }
        let visible = Swift.Set(ids)
        let indices = page.items.indices.filter { visible.contains(page.items[$0][keyPath: id]) }
        guard let first = indices.first, let last = indices.last,
              indices.count == visible.count else { return }
        if let target = tracking.settling {
            // Until the scroll takes effect these can be the rows at the old
            // offset, alone or together with the new ones. Reporting them
            // would load rows around the wrong place.
            guard visible.contains(target), last - first + 1 == indices.count else { return }
            tracking.settling = nil
        }
        tracking.reportedPage = page.identity
        reportRange(revision, first..<(last + 1))
    }

    // A scroll view keeps its offset, not its rows, when rows above change, so
    // the list follows its rows. iOS ignores a new position during a gesture,
    // so there the list moves the UIScrollView itself to keep a visible row.
    private var scrollsByPosition: Swift.Bool {
        #if os(macOS)
        true
        #else
        !interacting
        #endif
    }

    private var layout: Swift.String { "\(typeSize)/\(width)" }

    private func savePosition(_ page: ListPage<Row>) {
        guard let checkpoint, tracking.userMoved, pending == nil,
              !page.previous, !page.loading, tracking.page == page.identity,
              let revision = page.revision, let first = tracking.observedFirst,
              visibleIDs.contains(first),
              let index = page.items.firstIndex(where: { $0[keyPath: id] == first }),
              let token = capture(revision, index) else { return }
        let saved = QueryPosition(token: token, offset: Swift.Double(max(0, -tracking.observedOffset)), layout: layout)
        if saved != checkpoint.wrappedValue { checkpoint.wrappedValue = saved }
        tracking.userMoved = false
    }

    public var body: some SwiftUI.View {
        let page = read()
        SwiftUI.ScrollView {
            SwiftUI.LazyVStack(spacing: 0) {
                SwiftUI.ForEach(page.items, id: id) { item in
                    let key = item[keyPath: id]
                    let space = identity
                    let revision = page.identity
                    let restoring = pending == key
                    let atHead = !page.hasBefore && page.items.first.map { $0[keyPath: id] } == key
                    content(item)
                        .onGeometryChange(for: SwiftUI.CGFloat.self) { $0.size.height } action: { tracking.heights[key] = $0 }
                        .onGeometryChange(for: RowGeometry.self) { proxy in
                            let frame = proxy.frame(in: .scrollView)
                            if !restoring && ((!atHead && frame.minY > 0) || frame.maxY <= 0) {
                                return RowGeometry(revision: revision, y: 1, bottom: 1, contentY: 0)
                            }
                            return RowGeometry(revision: revision, y: frame.minY, bottom: frame.maxY,
                                               contentY: proxy.frame(in: .named(space)).minY)
                        } action: { geometry in
                            guard geometry.revision == tracking.page else { return }
                            if pending == key {
                                // The placeholder for a row out of view, from
                                // before this row was the target, has no position.
                                // Nor has a row that is still where the last page had it.
                                guard geometry.bottom > geometry.y, geometry.contentY != tracking.staleY else { return }
                                tracking.staleY = nil
                                // Apply the clipped-row offset only to an exact match,
                                // and clamp it to the current row height.
                                tracking.offset = max(tracking.offset, -max(0, geometry.bottom - geometry.y - 1))
                                pending = nil
                                if abs(geometry.y - tracking.offset) > 0.5 {
                                    if scrollsByPosition {
                                        position.scrollTo(y: max(0, geometry.contentY - tracking.offset))
                                    } else {
                                        tracking.scroll(by: geometry.y - tracking.offset)
                                    }
                                }
                                report(visibleIDs, page: page)
                            } else if pending == nil && (tracking.settling == nil || tracking.settling == key) && (geometry.y <= 0 || atHead) && geometry.bottom > 0 && geometry.bottom > geometry.y {
                                tracking.first = key
                                tracking.offset = geometry.y
                                tracking.contentY = geometry.contentY
                                tracking.observedFirst = key
                                tracking.observedOffset = geometry.y
                                if tracking.reportedPage != page.identity, visibleIDs.contains(key) {
                                    report(visibleIDs, page: page)
                                }
                                if idle { savePosition(read()) }
                            } else if tracking.observedFirst == key {
                                tracking.observedFirst = nil
                            }
                        }
                }
            }
            .coordinateSpace(name: identity)
            .scrollTargetLayout()
            #if os(iOS)
            .background(alignment: .top) { ScrollViewProbe(tracking: tracking).frame(width: 0, height: 0) }
            #endif
        }
        .scrollPosition($position, anchor: .top)
        .onGeometryChange(for: Swift.Int.self) { Swift.Int($0.size.width.rounded()) } action: { width = $0 }
        .onScrollPhaseChange { _, phase in
            idle = phase == .idle
            interacting = phase != .idle && phase != .animating
            if interacting {
                // The end of a scroll must not drop a position it still follows.
                if phase == .interacting {
                    pending = nil
                    tracking.settling = nil
                }
                if phase != .tracking { tracking.userMoved = true }
            } else if phase == .idle {
                // A row kept in place during the scroll that is not back yet.
                // macOS sometimes ignores a new position before the scroll ends.
                if let pending { position.scrollTo(id: pending, anchor: .top) }
                savePosition(read())
            }
        }
        .onScrollTargetVisibilityChange(idType: ID.self, threshold: 0.01) { ids in
            visibleIDs = ids
            report(ids, page: page)
            if idle { savePosition(page) }
        }
        .onChange(of: page.identity, initial: true) { old, identity in
            tracking.page = identity
            tracking.observedFirst = nil
            pending = nil
            let before = tracking.first.flatMap { tracking.ids.firstIndex(of: $0) }
            let previousIDs = tracking.ids
            tracking.ids = page.items.map { $0[keyPath: id] }
            tracking.staleY = nil
            if page.previous { report(visibleIDs, page: page); return }
            tracking.settling = nil
            let initial = page.session != nil && tracking.initialSession != page.session
            tracking.initialSession = page.session
            if page.revision == nil {
                position.scrollTo(edge: .top)
                tracking.first = nil
                tracking.offset = 0
            } else if let index = page.anchorIndex, page.items.indices.contains(index) {
                let fallback = page.items[index][keyPath: id]
                let retained = tracking.first.flatMap { first in
                    page.items.contains { $0[keyPath: id] == first } ? first : nil
                }
                if !scrollsByPosition {
                    // During a gesture only a row on screen can be kept in place.
                    if let retained, tracking.canScroll, let after = tracking.ids.firstIndex(of: retained) {
                        if let before, after != before {
                            tracking.staleY = tracking.contentY
                            // The row is now out of view. Bring it near, and
                            // its geometry then puts it back exactly.
                            tracking.scroll(by: tracking.height(of: tracking.ids[..<after])
                                - tracking.height(of: previousIDs[..<before]))
                        }
                        pending = retained
                        tracking.settling = retained
                    }
                } else if initial, let saved = page.initial {
                    tracking.userMoved = false
                    tracking.offset = -SwiftUI.CGFloat(saved.offset(in: layout, exact: page.anchorExact))
                    tracking.first = fallback
                    pending = fallback
                    tracking.settling = fallback
                    position.scrollTo(id: fallback, anchor: .top)
                } else if (old.revision == nil && index > 0) || (old.revision != nil && tracking.first != nil) {
                    let target = retained ?? fallback
                    if retained == nil {
                        tracking.offset = 0
                    } else if let before, tracking.ids.firstIndex(of: target) != before {
                        tracking.staleY = tracking.contentY
                    }
                    tracking.first = target
                    pending = target
                    tracking.settling = target
                    position.scrollTo(id: target, anchor: .top)
                }
            }
            let kept = Swift.Set(tracking.ids)
            tracking.heights = tracking.heights.filter { kept.contains($0.key) }
            report(visibleIDs, page: page)
        }
        .onChange(of: filter()) { _, _ in tracking.userMoved = false }
        .onChange(of: page.loading) { _, value in
            if !value && idle { savePosition(read()) }
        }
        .onChange(of: scenePhase) { _, phase in
            if phase != .active { savePosition(read()) }
        }
        .overlay { if loading() { SwiftUI.ProgressView() } }
        .task(id: identity) { await run(checkpoint?.wrappedValue) }
    }
}
private struct PageIdentity: Swift.Equatable, Swift.Sendable {
    let revision: Swift.UInt64?
    let session: Swift.UInt64?
    let previous: Swift.Bool
}
private struct ListPage<Row> {
    let revision: Swift.UInt64?
    let items: [Row]
    let anchorIndex: Swift.Int?
    var anchorExact = false
    var hasBefore = false
    var session: Swift.UInt64? = nil
    var initial: QueryPosition? = nil
    var previous = false
    var loading = false
    var identity: PageIdentity { PageIdentity(revision: revision, session: session, previous: previous) }
}
private struct RowGeometry: Swift.Equatable, Swift.Sendable {
    let revision: PageIdentity
    let y: SwiftUI.CGFloat
    let bottom: SwiftUI.CGFloat
    let contentY: SwiftUI.CGFloat
}

// Updating the saved offset must not invalidate the view on every pixel.
private final class RowTracking<ID: Swift.Hashable> {
    var page: PageIdentity?
    var reportedPage: PageIdentity?
    var initialSession: Swift.UInt64?
    // The row a scroll was requested to, until it is seen in place.
    var settling: ID?
    var ids: [ID] = []
    // Where the first visible row was in the content, on this page and, until
    // the layout of a page that moves it arrives, on the last one.
    var contentY: SwiftUI.CGFloat = 0
    var staleY: SwiftUI.CGFloat?
    var userMoved = false
    var observedFirst: ID?
    var observedOffset: SwiftUI.CGFloat = 0
    var first: ID?
    var offset: SwiftUI.CGFloat = 0
    // The measured height of each row of this page.
    var heights: [ID: SwiftUI.CGFloat] = [:]
    #if os(iOS)
    weak var scrollView: UIKit.UIScrollView?
    #endif

    // The height of these rows. One not measured counts as the average of the
    // measured ones, as it has no frame yet.
    func height(of rows: Swift.ArraySlice<ID>) -> SwiftUI.CGFloat {
        let estimate = heights.isEmpty ? 0 : heights.values.reduce(0, +) / SwiftUI.CGFloat(heights.count)
        return rows.reduce(0) { $0 + (heights[$1] ?? estimate) }
    }

    var canScroll: Swift.Bool {
        #if os(iOS)
        scrollView != nil
        #else
        false
        #endif
    }

    // Moves the content up by distance, also while the person drags it.
    @_Concurrency.MainActor
    func scroll(by distance: SwiftUI.CGFloat) {
        #if os(iOS)
        guard let scrollView else { return }
        var offset = scrollView.contentOffset
        offset.y += distance
        scrollView.contentOffset = offset
        #endif
    }
}

#if os(iOS)
// Finds the UIScrollView of the list, which iOS lets the list move during a gesture.
private struct ScrollViewProbe<ID: Swift.Hashable>: SwiftUI.UIViewRepresentable {
    let tracking: RowTracking<ID>

    func makeUIView(context: SwiftUI.UIViewRepresentableContext<Self>) -> ProbeView<ID> {
        let view = ProbeView<ID>()
        view.isUserInteractionEnabled = false
        view.tracking = tracking
        return view
    }

    func updateUIView(_ view: ProbeView<ID>, context: SwiftUI.UIViewRepresentableContext<Self>) {
        view.tracking = tracking
        view.find()
    }
}

private final class ProbeView<ID: Swift.Hashable>: UIKit.UIView {
    weak var tracking: RowTracking<ID>?

    override func didMoveToWindow() {
        super.didMoveToWindow()
        find()
    }

    // SwiftUI puts the content of a ScrollView in a UIScrollView subclass on
    // iOS 18 and later. If it stops doing so, this finds none, and a window
    // that moves during a gesture skips rows again.
    func find() {
        var view = superview
        while let current = view, !(current is UIKit.UIScrollView) { view = current.superview }
        tracking?.scrollView = view as? UIKit.UIScrollView
    }
}
#endif
#endif
