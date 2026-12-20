import SwiftUI

// Both demos return an app-specific record containing the same canvas layout.
protocol DemoFrame {
    var canvas: CanvasFrame { get }
}

protocol DemoScreen: AnyObject {
    associatedtype Output: DemoFrame
    func resize(width: Double, height: Double, pixelsPerUnit: Double) -> Output?
    func adopt(revision: Int64) -> Output?
    func reconnect() -> Output?
    func stop() -> Output?
    func begin(revision: Int64, x: Double, y: Double) -> Int64
    func drag(operation: Int64, x: Double) -> Output?
    func endDrag(operation: Int64, x: Double) -> Output?
    func cancel(operation: Int64) -> Output?
}

extension PrismFrame: DemoFrame {}
extension PrismScreen: DemoScreen { typealias Output = PrismFrame }

@MainActor @Observable
final class DemoHost<Screen: DemoScreen> {
    let screen: Screen
    private(set) var frame: Screen.Output?
    fileprivate var operation: Int64?
    fileprivate(set) var dragging = false

    init(_ screen: Screen) { self.screen = screen }

    func apply(_ next: Screen.Output?) {
        if let next { frame = next }
    }

    fileprivate func cancelTouch() {
        if let operation, operation != 0 { apply(screen.cancel(operation: operation)) }
        // Once a scroll or resize cancels this finger, ignore it until lift.
        if operation != nil { operation = 0 }
        dragging = false
    }

    fileprivate func stop() {
        cancelTouch()
        apply(screen.stop())
    }
}

struct DemoStage<Screen: DemoScreen, Slot: View>: View {
    @Environment(\.displayScale) private var scale
    @Environment(\.scenePhase) private var phase
    @State private var disconnected = false
    let host: DemoHost<Screen>
    @ViewBuilder let slot: (Screen.Output, String, CanvasRect) -> Slot

    private struct Viewport: Equatable {
        let size: CGSize
        let scale: CGFloat
    }

    var body: some View {
        GeometryReader { proxy in
            let viewport = Viewport(size: proxy.size, scale: scale)
            ZStack(alignment: .topLeading) {
                if let frame = host.frame {
                    let revision = frame.canvas.revision
                    WhitCanvas(frame: frame.canvas) { id, rect in
                        slot(frame, id, rect)
                    }
                    // Adoption can yield another frame. Keep it out of the
                    // synchronous onChange pass that drives animation.
                    .task(id: revision) {
                        guard !Task.isCancelled, !disconnected,
                              host.frame?.canvas.revision == revision else { return }
                        host.apply(host.screen.adopt(revision: revision))
                    }
                }
            }
            .frame(width: proxy.size.width, height: proxy.size.height)
            .coordinateSpace(name: "stage")
            .clipShape(RoundedRectangle(cornerRadius: 16))
            .onChange(of: viewport, initial: true) { _, viewport in
                if disconnected {
                    disconnected = false
                    host.apply(host.screen.reconnect())
                }
                host.cancelTouch()
                host.apply(host.screen.resize(width: viewport.size.width, height: viewport.size.height,
                                              pixelsPerUnit: viewport.scale))
            }
            .onChange(of: proxy.frame(in: .global).origin) { _, _ in host.cancelTouch() }
            .onChange(of: phase) { _, phase in
                if phase != .active { host.stop() }
            }
            .onDisappear {
                disconnected = true
                host.stop()
            }
        }
        .aspectRatio(1.5, contentMode: .fit)
    }
}

// Drag in stage coordinates even when the slot moves under the finger.
struct DemoPan<Screen: DemoScreen>: ViewModifier {
    @GestureState private var touching = false
    let host: DemoHost<Screen>
    let revision: Int64
    var tap: ((Int64, Int64, CGPoint) -> Screen.Output?)? = nil

    func body(content: Content) -> some View {
        content
            .simultaneousGesture(pan)
            .onChange(of: touching) { _, active in
                if !active {
                    host.cancelTouch()
                    host.operation = nil
                }
            }
            .onDisappear {
                host.cancelTouch()
                host.operation = nil
            }
    }

    private var pan: some Gesture {
        DragGesture(minimumDistance: 0, coordinateSpace: .named("stage"))
            .updating($touching) { _, state, _ in state = true }
            .onChanged { value in
                if host.operation == nil {
                    let p = value.startLocation
                    host.operation = host.screen.begin(revision: revision, x: p.x, y: p.y)
                }
                guard let operation = host.operation, operation != 0 else { return }
                if !host.dragging {
                    let dx = abs(value.translation.width), dy = abs(value.translation.height)
                    guard max(dx, dy) >= 8 else { return }
                    guard dx > dy else { return host.cancelTouch() }
                    host.dragging = true
                }
                host.apply(host.screen.drag(operation: operation, x: value.location.x))
            }
            .onEnded { value in
                defer {
                    host.operation = nil
                    host.dragging = false
                }
                guard let operation = host.operation, operation != 0 else { return }
                let dx = abs(value.translation.width), dy = abs(value.translation.height)
                if !host.dragging, dy >= 8, dy >= dx { return host.cancelTouch() }
                if host.dragging || dx >= 8 {
                    host.apply(host.screen.endDrag(operation: operation, x: value.location.x))
                } else if let tap {
                    host.apply(tap(operation, revision, value.location))
                } else {
                    host.cancelTouch()
                }
            }
    }
}

@MainActor
struct CanvasDemo: View {
    @Environment(\.accessibilityReduceMotion) private var reduceMotion
    @Environment(\.scenePhase) private var phase
    @State private var host = DemoHost(PrismScreen())
    @State private var renderer = ""
    @State private var scheduled = false
    @FocusState private var editing: Bool
    private var nowMs: Int64 { Int64(ProcessInfo.processInfo.systemUptime * 1_000) }

    var body: some View {
        ScrollView {
            VStack(alignment: .leading, spacing: 16) {
                HStack {
                    Text("Prism").font(.largeTitle.bold())
                    Spacer()
                    Text(renderer).font(.caption.monospaced()).foregroundStyle(.secondary)
                        .accessibilityIdentifier("prism-renderer")
                }
                HStack {
                    Text("Panel taps: \(host.frame?.taps ?? 0)")
                    Spacer()
                    Text("\((host.frame?.angle ?? 0) * 30)°").bold()
                }
                .monospacedDigit()
                DemoStage(host: host) { frame, id, _ in
                    switch id {
                    case "panel": panel(frame)
                    case "answer": AnswerSlot(focus: $editing)
                    default: EmptyView()
                    }
                }
                .background {
                    if host.frame?.animating == true && phase == .active {
                        TimelineView(.animation) { clock in
                            Color.clear.onChange(of: clock.date) { _, _ in
                                host.apply(host.screen.tick(nowMs: nowMs, reduceMotion: reduceMotion))
                            }
                        }
                        .allowsHitTesting(false)
                    }
                }
                HStack {
                    Button(host.frame?.front == false ? "Bring stripe forward" : "Move stripe behind") {
                        scheduled = false
                        host.apply(host.screen.toggle())
                    }
                    .buttonStyle(.borderedProminent)
                    .accessibilityIdentifier("prism-order")
                    Button("Reset") {
                        scheduled = false
                        editing = false
                        host.apply(host.screen.reset())
                    }
                    .buttonStyle(.bordered)
                }
                Button(scheduled ? "Cancel switch" : "Switch in 5 seconds") {
                    scheduled.toggle()
                }
                .task(id: scheduled) {
                    guard scheduled else { return }
                    do { try await Task.sleep(for: .seconds(5)) } catch { return }
                    guard scheduled && !Task.isCancelled else { return }
                    scheduled = false
                    host.apply(host.screen.toggle())
                }
                Text("Tap through the stripe or drag sideways to turn the prism. Schedule a switch, then type in the field to check that the editor stays active.")
                    .foregroundStyle(.secondary)
            }
            .frame(maxWidth: 480)
            .padding()
        }
        .scrollDisabled(host.dragging)
        .scrollDismissesKeyboard(.never)
        .onChange(of: phase) { _, phase in
            if phase != .active { scheduled = false }
        }
        .onDisappear { scheduled = false }
    }

    private func panel(_ frame: PrismFrame) -> some View {
        Color.clear
            .background {
                PrismPanel(faces: frame.triangles) { renderer = $0 }
                    .allowsHitTesting(false)
            }
            .contentShape(Rectangle())
            .modifier(DemoPan(host: host, revision: frame.canvas.revision) { op, revision, point in
                host.screen.finishTap(operation: op, revision: revision, x: point.x, y: point.y,
                                      nowMs: nowMs, reduceMotion: reduceMotion)
            })
            .accessibilityElement(children: .ignore)
            .accessibilityIdentifier("prism-panel")
            .accessibilityLabel("Prism panel")
            .accessibilityValue("\(frame.angle * 30) degrees")
            .accessibilityAddTraits(.isButton)
            .accessibilityAction {
                host.apply(host.screen.activate(scope: frame.canvas.scope, nowMs: nowMs,
                                                 reduceMotion: reduceMotion))
            }
            .accessibilityAdjustableAction { direction in
                switch direction {
                case .increment: host.apply(host.screen.adjust(scope: frame.canvas.scope, delta: 1))
                case .decrement: host.apply(host.screen.adjust(scope: frame.canvas.scope, delta: -1))
                @unknown default: break
                }
            }
    }
}

private struct AnswerSlot: View {
    let focus: FocusState<Bool>.Binding
    @State private var answer = ""

    var body: some View {
        TextField("Answer", text: $answer)
            .textFieldStyle(.roundedBorder)
            .focused(focus)
            .accessibilityIdentifier("prism-answer")
    }
}
