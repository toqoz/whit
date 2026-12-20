import MetalKit
import SwiftUI
import UIKit

@MainActor
struct CanvasDemo: View {
    @State private var bandInFront = true
    @State private var scheduled = false
    @State private var display: CanvasFrame?
    @State private var taps = 0
    @State private var answer = ""
    @FocusState private var editing: Bool

    private struct Request: Equatable {
        let size: CGSize
        let front: Bool
    }

    var body: some View {
        ScrollView {
            VStack(alignment: .leading, spacing: 16) {
                Text("Canvas layers").font(.largeTitle.bold())
                Text("Panel taps: \(taps) · \(editing ? "Editing" : "Idle")")
                    .monospacedDigit()
                GeometryReader { geometry in
                    ZStack(alignment: .topLeading) {
                        if let frame = display {
                            let items = frame.layers.enumerated().map { Item(rank: $0.offset, layer: $0.element) }
                            ForEach(items) { item in
                                layer(item.layer, readingOrder: frame.readingOrder)
                                    .zIndex(Double(item.rank))
                            }
                        }
                    }
                    .frame(width: geometry.size.width, height: geometry.size.height, alignment: .topLeading)
                    .clipped()
                    .accessibilityElement(children: .contain)
                    .onChange(of: Request(size: geometry.size, front: bandInFront), initial: true) { _, request in
                        // Keep the same slots mounted through a transient empty layout.
                        if let frame = canvasFrame(width: request.size.width, height: request.size.height,
                                                   bandInFront: request.front) {
                            display = frame
                        }
                    }
                }
                .frame(height: 240)
                Button(bandInFront ? "Move stripe behind" : "Bring stripe forward") {
                    scheduled = false
                    bandInFront.toggle()
                }
                .buttonStyle(.borderedProminent)
                Button(scheduled ? "Cancel switch" : "Switch in 5 seconds") {
                    scheduled.toggle()
                }
                .task(id: scheduled) {
                    guard scheduled else { return }
                    do { try await Task.sleep(for: .seconds(5)) } catch { return }
                    guard scheduled && !Task.isCancelled else { return }
                    scheduled = false
                    bandInFront.toggle()
                }
                Text("Tap the panel through the stripe. Schedule a switch, then start composing text. Check that focus, marked text and the Metal view ID survive.")
                    .foregroundStyle(.secondary)
            }
            .padding()
        }
        .scrollDismissesKeyboard(.never)
    }

    // A slot can move when Rust merges adjacent draws. Only stateless canvases use rank as identity.
    private struct Item: Identifiable {
        enum ID: Hashable { case paint(Int), slot(CanvasSlot) }
        let rank: Int
        let layer: CanvasLayer

        var id: ID {
            switch layer {
            case .draw: .paint(rank)
            case .slot(let id, _): .slot(id)
            }
        }
    }

    @ViewBuilder
    private func layer(_ layer: CanvasLayer, readingOrder: [CanvasSlot]) -> some View {
        switch layer {
        case .draw(let commands):
            Canvas { context, _ in
                for paint in commands {
                    let argb = paint.argb
                    let color = Color(
                        red: Double((argb >> 16) & 255) / 255,
                        green: Double((argb >> 8) & 255) / 255,
                        blue: Double(argb & 255) / 255,
                        opacity: Double(argb >> 24) / 255
                    )
                    let r = paint.rect
                    context.fill(Path(CGRect(x: r.left, y: r.top, width: r.width, height: r.height)),
                                 with: .color(color))
                }
            }
            .allowsHitTesting(false)
            .accessibilityHidden(true)
        case .slot(let id, let rect):
            let index = readingOrder.firstIndex(of: id) ?? readingOrder.count
            slot(id)
                .frame(width: rect.width, height: rect.height)
                .clipped()
                .offset(x: rect.left, y: rect.top)
                .accessibilitySortPriority(-Double(index))
        }
    }

    @ViewBuilder
    private func slot(_ id: CanvasSlot) -> some View {
        switch id {
        case .panel:
            Button { taps += 1 } label: {
                Color.clear.contentShape(Rectangle())
            }
            .buttonStyle(.plain)
            .background { MetalPanel().allowsHitTesting(false) }
            .accessibilityLabel("Metal panel")
            .accessibilityValue("\(taps) taps")
        case .answer:
            TextField("Type here", text: $answer)
                .textFieldStyle(.roundedBorder)
                .focused($editing)
        }
    }
}

private struct MetalPanel: UIViewRepresentable {
    func makeUIView(context: Context) -> MTKView {
        let view = PanelView(frame: .zero, device: MTLCreateSystemDefaultDevice())
        view.isUserInteractionEnabled = false
        view.isPaused = true
        view.enableSetNeedsDisplay = true
        view.contentMode = .redraw
        view.isOpaque = true
        view.clearColor = MTLClearColorMake(0.03, 0.42, 0.47, 1)
        let badge = UILabel()
        badge.font = .monospacedSystemFont(ofSize: 13, weight: .medium)
        badge.textColor = .white
        badge.backgroundColor = .black
        badge.text = view.device == nil ? " Metal unavailable " : " Metal \(UUID().uuidString.prefix(6)) "
        badge.sizeToFit()
        badge.frame.origin = CGPoint(x: 8, y: 8)
        view.addSubview(badge)
        view.setNeedsDisplay()
        return view
    }

    func updateUIView(_ view: MTKView, context: Context) {}
}

// A clear pass exercises a real Metal drawable without shaders or a continuous draw loop.
private final class PanelView: MTKView {
    private lazy var queue = device?.makeCommandQueue()

    override func draw(_ rect: CGRect) {
        guard drawableSize.width > 0, drawableSize.height > 0,
              let pass = currentRenderPassDescriptor, let drawable = currentDrawable,
              let buffer = queue?.makeCommandBuffer(),
              let encoder = buffer.makeRenderCommandEncoder(descriptor: pass) else { return }
        encoder.endEncoding()
        buffer.present(drawable)
        buffer.commit()
    }
}
