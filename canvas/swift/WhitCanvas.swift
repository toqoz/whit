import SwiftUI

extension CanvasRect {
    var width: Double { right - left }
    var height: Double { bottom - top }
}

/// Draw runs and native controls remain siblings as the paint order changes.
/// The host provides a frame in points, measured from the stage's top left.
struct WhitCanvas<Slot: View>: View {
    @Environment(\.layoutDirection) private var slotDirection
    let frame: CanvasFrame
    @ViewBuilder let slot: (String, CanvasRect) -> Slot

    // Swift String equality folds canonical Unicode equivalents. Slot identity
    // follows the Rust ID byte for byte, including composed and decomposed forms.
    private typealias SlotKey = [UInt8]

    private struct Item: Identifiable {
        enum ID: Hashable { case paint(Int), slot(Int64, SlotKey) }
        let rank: Int
        let scope: Int64
        let layer: CanvasLayer

        var id: ID {
            switch layer {
            case .draw: .paint(rank)
            case .slot(let id, _): .slot(scope, SlotKey(id.utf8))
            }
        }
    }

    var body: some View {
        let order = Dictionary(frame.readingOrder.enumerated().map { (SlotKey($0.element.utf8), $0.offset) },
                               uniquingKeysWith: { first, _ in first })
        let items = frame.layers.enumerated().map { Item(rank: $0.offset, scope: frame.scope, layer: $0.element) }
        ZStack(alignment: .topLeading) {
            ForEach(items) { item in
                layer(item.layer, order: order).zIndex(Double(item.rank))
            }
        }
        .frame(minWidth: 0, maxWidth: .infinity, minHeight: 0, maxHeight: .infinity, alignment: .topLeading)
        .clipped()
        // Leave the locale of native controls intact, even with absolute placement.
        .environment(\.layoutDirection, .leftToRight)
        .accessibilityElement(children: .contain)
    }

    @ViewBuilder
    private func layer(_ layer: CanvasLayer, order: [SlotKey: Int]) -> some View {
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
            slot(id, rect)
                .environment(\.layoutDirection, slotDirection)
                .frame(width: rect.width, height: rect.height)
                .clipped()
                .offset(x: rect.left, y: rect.top)
                .accessibilitySortPriority(-Double(order[SlotKey(id.utf8)] ?? order.count))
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
