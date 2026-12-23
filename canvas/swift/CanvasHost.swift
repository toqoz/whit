import SwiftUI

/// A screen can return a plain layout or include its own slot content alongside it.
protocol CanvasOutput {
    var canvas: CanvasFrame { get }
}

extension CanvasFrame: CanvasOutput {
    var canvas: CanvasFrame { self }
}

protocol CanvasScreen: AnyObject {
    associatedtype Output: CanvasOutput
    func resize(width: Double, height: Double, pixelsPerUnit: Double) -> Output?
    func adopt(revision: Int64) -> Output?
    func reconnect() -> Output?
    func stop() -> Output?
}

protocol CanvasHorizontalScreen: CanvasScreen {
    func begin(revision: Int64, x: Double, y: Double) -> Int64
    func drag(operation: Int64, revision: Int64, x: Double) -> Output?
    func endDrag(operation: Int64, revision: Int64, x: Double) -> Output?
    func cancel(operation: Int64) -> Output?
}

/// Retain one host in SwiftUI state per interactive stage.
@MainActor @Observable
final class CanvasHost<Screen: CanvasScreen> {
    let screen: Screen
    private(set) var frame: Screen.Output?
    fileprivate(set) var dragging = false

    // Offering a frame and mounting it in the UI are separate events.
    @ObservationIgnored fileprivate var mounted: Int64?
    @ObservationIgnored fileprivate var input: (id: Int64, cancel: (Int64) -> Screen.Output?)?
    @ObservationIgnored private var attached = false

    init(_ screen: Screen) { self.screen = screen }

    func apply(_ next: Screen.Output?) {
        if let next { frame = next }
    }

    fileprivate func resize(_ size: CGSize, scale: CGFloat) {
        cancelTouch()
        let next = screen.resize(width: size.width, height: size.height, pixelsPerUnit: scale)
        // On return, replace any frame left waiting on the previous attachment.
        apply(!attached && frame != nil ? screen.reconnect() : next)
        attached = true
    }

    fileprivate func adopt(_ revision: Int64) {
        guard attached, frame?.canvas.revision == revision else { return }
        mounted = revision
        apply(screen.adopt(revision: revision))
    }

    fileprivate func cancelTouch() {
        guard let input else { return }
        self.input = nil
        dragging = false
        apply(input.cancel(input.id))
    }

    fileprivate func detach() {
        guard attached else { return }
        attached = false
        mounted = nil
        cancelTouch()
        apply(screen.stop())
    }
}

/// Supply size and style at the call site. Each mounted stage has its own coordinate space.
struct CanvasStage<Screen: CanvasScreen, Slot: View>: View {
    @Environment(\.displayScale) private var scale
    @Environment(\.scenePhase) private var phase
    let host: CanvasHost<Screen>
    @ViewBuilder let slot: (Screen.Output, String, CanvasRect) -> Slot

    private struct Viewport: Equatable {
        let size: CGSize
        let scale: CGFloat
        let active: Bool
    }

    var body: some View {
        GeometryReader { proxy in
            let viewport = Viewport(size: proxy.size, scale: scale, active: phase == .active)
            ZStack(alignment: .topLeading) {
                if let frame = host.frame {
                    let revision = frame.canvas.revision
                    WhitCanvas(frame: frame.canvas) { id, rect in
                        slot(frame, id, rect)
                    }
                    // Adoption may produce another frame. Avoid re-entering an
                    // onChange pass in the middle of a synchronous animation tick.
                    .task(id: revision) {
                        if !Task.isCancelled { host.adopt(revision) }
                    }
                }
            }
            .frame(width: proxy.size.width, height: proxy.size.height)
            .coordinateSpace(name: ObjectIdentifier(host))
            .onChange(of: viewport, initial: true) { _, viewport in
                if viewport.active {
                    host.resize(viewport.size, scale: viewport.scale)
                } else {
                    host.detach()
                }
            }
            .onChange(of: proxy.frame(in: .global).origin) { _, _ in host.cancelTouch() }
            .onDisappear { host.detach() }
        }
        .id(ObjectIdentifier(host))
    }
}

extension View {
    /// Add horizontal dragging to a slot. Vertical motion stays with the surrounding scroll view.
    @MainActor
    func canvasHorizontalInput<Screen: CanvasHorizontalScreen>(
        _ host: CanvasHost<Screen>,
        tap: ((Int64, Int64, CGPoint) -> Screen.Output?)? = nil
    ) -> some View {
        modifier(CanvasHorizontalInput(host: host, tap: tap))
    }
}

private struct CanvasHorizontalInput<Screen: CanvasHorizontalScreen>: ViewModifier {
    @GestureState private var touching = false
    @State private var operation: Int64?
    let host: CanvasHost<Screen>
    let tap: ((Int64, Int64, CGPoint) -> Screen.Output?)?

    func body(content: Content) -> some View {
        content
            .simultaneousGesture(pan)
            .onChange(of: touching) { _, active in
                if !active { cancel() }
            }
            .onDisappear { cancel() }
    }

    private func cancel() {
        if let operation, operation == host.input?.id { host.cancelTouch() }
        operation = nil
    }

    private var pan: some Gesture {
        DragGesture(minimumDistance: 0, coordinateSpace: .named(ObjectIdentifier(host)))
            .updating($touching) { _, state, _ in state = true }
            .onChanged { value in
                if operation == nil {
                    // A rejected or cancelled touch stays ignored until lift.
                    operation = 0
                    guard host.input == nil, let revision = host.mounted else { return }
                    let p = value.startLocation
                    let id = host.screen.begin(revision: revision, x: p.x, y: p.y)
                    guard id != 0 else { return }
                    operation = id
                    host.input = (id, host.screen.cancel)
                }
                guard let operation, operation == host.input?.id, let revision = host.mounted else { return }
                if !host.dragging {
                    let dx = abs(value.translation.width), dy = abs(value.translation.height)
                    guard max(dx, dy) >= 8 else { return }
                    guard dx > dy else { return host.cancelTouch() }
                    host.dragging = true
                }
                host.apply(host.screen.drag(operation: operation, revision: revision, x: value.location.x))
            }
            .onEnded { value in
                defer { operation = nil }
                guard let operation, operation == host.input?.id, let revision = host.mounted else { return }
                let dx = abs(value.translation.width), dy = abs(value.translation.height)
                if !host.dragging, dy >= 8, dy >= dx { return host.cancelTouch() }
                if host.dragging || dx >= 8 {
                    host.apply(host.screen.endDrag(operation: operation, revision: revision, x: value.location.x))
                } else if let tap {
                    host.apply(tap(operation, revision, value.location))
                } else {
                    return host.cancelTouch()
                }
                host.input = nil
                host.dragging = false
            }
    }
}
