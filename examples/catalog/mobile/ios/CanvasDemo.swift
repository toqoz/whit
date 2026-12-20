import SwiftUI

extension PrismFrame: CanvasOutput {}
extension PrismScreen: CanvasHorizontalScreen { typealias Output = PrismFrame }

@MainActor
struct CanvasDemo: View {
    @Environment(\.accessibilityReduceMotion) private var reduceMotion
    @Environment(\.scenePhase) private var phase
    @State private var host = CanvasHost(PrismScreen())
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
                CanvasStage(host: host) { frame, id, _ in
                    switch id {
                    case "panel": panel(frame)
                    case "answer": AnswerSlot(focus: $editing)
                    default: EmptyView()
                    }
                }
                .aspectRatio(1.5, contentMode: .fit)
                .clipShape(RoundedRectangle(cornerRadius: 16))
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
            .canvasHorizontalInput(host) { op, revision, point in
                host.screen.finishTap(operation: op, revision: revision, x: point.x, y: point.y,
                                      nowMs: nowMs, reduceMotion: reduceMotion)
            }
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
