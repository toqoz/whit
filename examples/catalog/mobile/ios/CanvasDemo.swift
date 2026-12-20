import SwiftUI

@MainActor
struct CanvasDemo: View {
    @Environment(\.displayScale) private var scale
    @Environment(\.accessibilityReduceMotion) private var reduceMotion
    @Environment(\.scenePhase) private var phase
    @State private var screen = CanvasScreen()
    @State private var display: CanvasFrame?
    @State private var shown: Int64 = 0
    @State private var renderer = ""
    @State private var scheduled = false
    @FocusState private var editing: Bool

    @GestureState private var touching = false
    @State private var operation: Int64?
    @State private var dragging = false

    private struct Viewport: Equatable {
        let size: CGSize
        let scale: CGFloat
    }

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
                    Text("Panel taps: \(display?.taps ?? 0)")
                    Spacer()
                    Text("\((display?.angle ?? 0) * 30)°").bold()
                }
                .monospacedDigit()
                stage
                HStack {
                    Button(display?.front == false ? "Bring stripe forward" : "Move stripe behind") {
                        scheduled = false
                        apply(screen.toggle())
                    }
                    .buttonStyle(.borderedProminent)
                    .accessibilityIdentifier("prism-order")
                    Button("Reset") {
                        scheduled = false
                        editing = false
                        cancelTouch()
                        apply(screen.reset())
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
                    apply(screen.toggle())
                }
                Text("Tap through the stripe or drag sideways to turn the prism. Schedule a switch, then type in the field to check that the editor stays active.")
                    .foregroundStyle(.secondary)
            }
            .frame(maxWidth: 480)
            .padding()
        }
        .scrollDisabled(dragging)
        .scrollDismissesKeyboard(.never)
        .onChange(of: phase) { _, phase in
            if phase != .active { stop() }
        }
        .onDisappear { stop() }
    }

    private var stage: some View {
        GeometryReader { proxy in
            let viewport = Viewport(size: proxy.size, scale: scale)
            ZStack(alignment: .topLeading) {
                if let frame = display {
                    OrderedCanvas(frame: frame) { id in
                        switch id {
                        case .panel: panel(frame)
                        case .answer: AnswerSlot(focus: $editing)
                        }
                    }
                    // Acknowledgement can immediately yield a deferred frame. Keep
                    // it outside the synchronous onChange pass that drives animation.
                    .task(id: frame.revision) {
                        guard !Task.isCancelled, display?.revision == frame.revision else { return }
                        shown = frame.revision
                        apply(screen.adopt(revision: frame.revision))
                    }
                }
            }
            .frame(width: proxy.size.width, height: proxy.size.height, alignment: .topLeading)
            .coordinateSpace(name: "stage")
            .clipShape(RoundedRectangle(cornerRadius: 16))
            .onChange(of: viewport, initial: true) { _, viewport in
                cancelTouch()
                apply(screen.resize(width: viewport.size.width, height: viewport.size.height,
                                    pixelsPerUnit: viewport.scale))
            }
            .onChange(of: proxy.frame(in: .global).origin) { _, _ in cancelTouch() }
            .background {
                if display?.animating == true && phase == .active {
                    TimelineView(.animation) { clock in
                        Color.clear.onChange(of: clock.date) { _, _ in
                            apply(screen.tick(nowMs: nowMs, reduceMotion: reduceMotion))
                        }
                    }
                    .allowsHitTesting(false)
                }
            }
        }
        .aspectRatio(1.5, contentMode: .fit)
    }

    private func panel(_ frame: CanvasFrame) -> some View {
        Color.clear
            .background {
                PrismPanel(faces: frame.triangles) { renderer = $0 }
                    .allowsHitTesting(false)
            }
            .contentShape(Rectangle())
            .simultaneousGesture(pan)
            .onChange(of: touching) { _, active in
                if !active { cancelTouch() }
            }
            .accessibilityElement(children: .ignore)
            .accessibilityIdentifier("prism-panel")
            .accessibilityLabel("Prism panel")
            .accessibilityValue("\(frame.angle * 30) degrees")
            .accessibilityAddTraits(.isButton)
            .accessibilityAction {
                apply(screen.activate(scope: frame.scope, nowMs: nowMs, reduceMotion: reduceMotion))
            }
            .accessibilityAdjustableAction { direction in
                switch direction {
                case .increment: apply(screen.adjust(scope: frame.scope, delta: 1))
                case .decrement: apply(screen.adjust(scope: frame.scope, delta: -1))
                @unknown default: break
                }
            }
    }

    // Capture on touch-down. A vertical gesture belongs to the enclosing ScrollView.
    private var pan: some Gesture {
        DragGesture(minimumDistance: 0, coordinateSpace: .named("stage"))
            .updating($touching) { _, state, _ in state = true }
            .onChanged { value in
                if operation == nil {
                    let p = value.startLocation
                    operation = screen.begin(revision: shown, x: p.x, y: p.y)
                }
                guard let operation, operation != 0 else { return }
                let dx = abs(value.translation.width), dy = abs(value.translation.height)
                if !dragging {
                    guard max(dx, dy) >= 8 else { return }
                    guard dx > dy else { return cancelTouch() }
                    dragging = true
                }
                apply(screen.drag(operation: operation, x: value.location.x))
            }
            .onEnded { value in
                defer {
                    operation = nil
                    dragging = false
                }
                guard let operation, operation != 0 else { return }
                let dx = abs(value.translation.width), dy = abs(value.translation.height)
                if !dragging, dy >= 8, dy >= dx { return cancelTouch() }
                if dragging || dx >= 8 {
                    apply(screen.endDrag(operation: operation, x: value.location.x))
                } else {
                    apply(screen.finishTap(operation: operation, revision: shown,
                                           x: value.location.x, y: value.location.y,
                                           nowMs: nowMs, reduceMotion: reduceMotion))
                }
            }
    }

    private var nowMs: Int64 { Int64(ProcessInfo.processInfo.systemUptime * 1_000) }

    private func apply(_ next: CanvasFrame?) {
        // Nil also covers an empty viewport and a pending adoption. Keep all slots mounted.
        if let next { display = next }
    }

    private func cancelTouch() {
        if let operation, operation != 0 { apply(screen.cancel(operation: operation)) }
        // Ignore later updates from this touch if it was cancelled mid-gesture.
        operation = touching ? 0 : nil
        dragging = false
    }

    private func stop() {
        scheduled = false
        cancelTouch()
        apply(screen.stop())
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

// All slots stay under one parent even as adjacent draws merge or split.
struct OrderedCanvas<Slot: View>: View {
    @Environment(\.layoutDirection) private var slotDirection
    let frame: CanvasFrame
    @ViewBuilder let slot: (CanvasSlot) -> Slot

    private struct Item: Identifiable {
        enum ID: Hashable { case paint(Int), slot(Int64, CanvasSlot) }
        let rank: Int
        let scope: Int64
        let layer: CanvasLayer

        var id: ID {
            switch layer {
            case .draw: .paint(rank)
            case .slot(let id, _): .slot(scope, id)
            }
        }
    }

    var body: some View {
        let items = frame.layers.enumerated().map { Item(rank: $0.offset, scope: frame.scope, layer: $0.element) }
        ZStack(alignment: .topLeading) {
            ForEach(items) { item in
                layer(item.layer).zIndex(Double(item.rank))
            }
        }
        // Stage coordinates are absolute. Keep the locale inside native controls.
        .environment(\.layoutDirection, .leftToRight)
        .accessibilityElement(children: .contain)
    }

    @ViewBuilder
    private func layer(_ layer: CanvasLayer) -> some View {
        switch layer {
        case .draw(let commands):
            Canvas { context, _ in
                for paint in commands {
                    let r = paint.rect
                    context.fill(Path(CGRect(x: r.left, y: r.top, width: r.width, height: r.height)),
                                 with: .color(Color(argb: paint.argb)))
                }
            }
            .allowsHitTesting(false)
            .accessibilityHidden(true)
        case .slot(let id, let rect):
            let index = frame.readingOrder.firstIndex(of: id) ?? frame.readingOrder.count
            slot(id)
                .environment(\.layoutDirection, slotDirection)
                .frame(width: rect.width, height: rect.height)
                .clipped()
                .offset(x: rect.left, y: rect.top)
                .accessibilitySortPriority(-Double(index))
        }
    }
}

extension Color {
    init(argb: UInt32) {
        self.init(red: Double((argb >> 16) & 255) / 255,
                  green: Double((argb >> 8) & 255) / 255,
                  blue: Double(argb & 255) / 255,
                  opacity: Double(argb >> 24) / 255)
    }
}
