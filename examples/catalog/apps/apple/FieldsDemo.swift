import SwiftUI

extension FieldsFrame: CanvasOutput {}
extension FieldsScreen: CanvasHorizontalScreen { typealias Output = FieldsFrame }

struct FieldsDemo: View {
    @Environment(\.scenePhase) private var phase
    @State private var host = CanvasHost(FieldsScreen())
    @State private var scheduled = false
    @FocusState private var editing: String?

    var body: some View {
        ScrollView {
            VStack(alignment: .leading, spacing: 16) {
                HStack {
                    Text("Fields").font(.largeTitle.bold())
                    Spacer()
                    Text("Split: \(host.frame?.split ?? 0)").monospacedDigit()
                }
                HStack {
                    Button("Swap") {
                        scheduled = false
                        host.apply(host.screen.swap())
                    }
                    .buttonStyle(.borderedProminent)
                    Button(host.frame?.showFirst == false ? "Show A" : "Hide A") {
                        scheduled = false
                        if editing == "a" { editing = nil }
                        host.apply(host.screen.toggleFirst())
                    }
                    .accessibilityIdentifier("fields-visibility")
                    Button("Reset") {
                        scheduled = false
                        editing = nil
                        host.apply(host.screen.reset())
                    }
                }
                .buttonStyle(.bordered)
                CanvasStage(host: host) { frame, id, _ in
                    switch id {
                    case "a", "b": Editor(id: id, focus: $editing)
                    case "divider": divider(frame)
                    default: EmptyView()
                    }
                }
                .aspectRatio(1.5, contentMode: .fit)
                .clipShape(RoundedRectangle(cornerRadius: 16))
                Button(scheduled ? "Cancel swap" : "Swap in 5 seconds") {
                    scheduled.toggle()
                }
                .task(id: scheduled) {
                    guard scheduled else { return }
                    do { try await Task.sleep(for: .seconds(5)) } catch { return }
                    guard !Task.isCancelled && scheduled else { return }
                    scheduled = false
                    host.apply(host.screen.swap())
                }
                Text("Drag the divider. Schedule a swap, then keep typing as the fields change places.")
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

    private func divider(_ frame: FieldsFrame) -> some View {
        Knob()
            .contentShape(Rectangle())
            .canvasHorizontalInput(host)
            .accessibilityElement(children: .ignore)
            .accessibilityIdentifier("field-divider")
            .accessibilityLabel("Divider")
            .accessibilityValue("\(frame.split) of 10")
            .accessibilityAdjustableAction { direction in
                switch direction {
                case .increment: host.apply(host.screen.adjust(scope: frame.canvas.scope, delta: 1))
                case .decrement: host.apply(host.screen.adjust(scope: frame.canvas.scope, delta: -1))
                @unknown default: break
                }
            }
    }
}

private struct Knob: View {
    var body: some View {
        Circle().fill(Color.accentColor)
            .overlay { Image(systemName: "arrow.left.and.right").bold().foregroundStyle(.white) }
    }
}

// Local state follows (scope, id). Removing one field drops only its draft.
private struct Editor: View {
    let id: String
    let focus: FocusState<String?>.Binding
    @State private var text = ""

    var body: some View {
        TextField(id == "a" ? "Field A" : "Field B", text: $text)
            .textFieldStyle(.roundedBorder)
            .focused(focus, equals: id)
            .accessibilityIdentifier("field-\(id)")
            .onSubmit { focus.wrappedValue = nil }
    }
}

// Use a fixed Rust-produced frame. No live handle or native library call.
private struct FieldLayoutPreview: View {
    @FocusState private var editing: String?

    var body: some View {
        WhitCanvas(frame: FieldsPreview.frame) { id, _ in
            switch id {
            case "a", "b": Editor(id: id, focus: $editing)
            case "divider": Knob()
            default: EmptyView()
            }
        }
        .frame(width: 360, height: 240)
        .environment(\.displayScale, 2)
    }
}

#Preview("Fields", traits: .fixedLayout(width: 360, height: 240)) {
    FieldLayoutPreview()
}
