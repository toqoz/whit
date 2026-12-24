import SwiftUI
import UIKit

/// A title field over the generated NoteModel. Another screen changes the
/// title one second after the field first ends with `after`, which an IME test
/// types and leaves unconfirmed. The log has each step in order.
struct NoteFieldDemo: View {
    /// Also confirm the conversion before SwiftUI can redraw the field.
    static let confirmsEarly = ProcessInfo.processInfo.arguments.contains("-note-confirm-early")

    static var requested: (based: Bool, after: String)? {
        let args = ProcessInfo.processInfo.arguments
        guard let at = args.firstIndex(of: "-note"), args.count > at + 2 else { return nil }
        return (args[at + 1] == "based", args[at + 2])
    }

    let based: Bool
    let after: String
    @State private var screen = NoteFieldScreen()
    @FocusState private var focused: Bool

    var body: some View {
        let shown = screen.model.title
        // What the field is drawn from. Its next input is based on this.
        let _ = screen.held = shown
        VStack(alignment: .leading, spacing: 12) {
            TextField("Title", text: Binding(
                get: { shown },
                set: { screen.type($0, based: based, after: after) }
            ))
            .textFieldStyle(.roundedBorder)
            .autocorrectionDisabled()
            .focused($focused)
            .accessibilityIdentifier("note-title")
            Text("Rust: \(screen.saved)").accessibilityIdentifier("note-saved")
            Text(screen.log.joined(separator: "\n"))
                .font(.caption2.monospaced())
                .accessibilityIdentifier("note-log")
            Spacer()
        }
        .padding()
        .task {
            await screen.open()
            focused = true
        }
        .onReceive(NotificationCenter.default.publisher(for: UITextField.textDidChangeNotification)) { event in
            screen.saw(event.object as? UITextField)
        }
    }
}

@MainActor @Observable
private final class NoteFieldScreen {
    let notes = Notes()
    let model: NoteModel
    private(set) var log: [String] = []
    private(set) var saved = ""
    @ObservationIgnored var held = ""
    @ObservationIgnored private var outside: NoteEditor?
    @ObservationIgnored private weak var field: UITextField?
    @ObservationIgnored private var changed = false
    @ObservationIgnored private let start = ContinuousClock.now

    init() {
        let notes = notes
        model = NoteModel { try notes.editor(id: 1) }
    }

    func open() async {
        outside = try? notes.editor(id: 1)
        if let outside { _ = outside.edit(baseTitle: outside.state().title, title: "", pinned: false) }
        await model.open()
    }

    func type(_ text: String, based: Bool, after: String) {
        if based {
            model.editTitle(text, from: held)
            held = text
        } else {
            model.title = text
        }
        note("typed \(text)")
        guard !changed, text.hasSuffix(after), let outside else { return }
        changed = true
        Task {
            try? await Task.sleep(for: .seconds(1))
            _ = outside.edit(baseTitle: outside.state().title, title: "Outside", pinned: false)
            note("changed")
            if NoteFieldDemo.confirmsEarly {
                // The listener posts to this actor. The next lines run before
                // the main run loop draws again.
                while model.title != "Outside" { await Task.yield() }
                saw(field)
                field?.insertText("東京")
                saw(field)
            }
            // Whether UIKit's field follows while the conversion is open.
            for wait in [50, 450, 1000] {
                try? await Task.sleep(for: .milliseconds(wait))
                saw(field)
            }
        }
    }

    func saw(_ field: UITextField?) {
        guard let field else { return }
        self.field = field
        note("field \(field.text ?? "") open=\(field.markedTextRange != nil)")
    }

    private func note(_ event: String) {
        saved = outside?.state().title ?? ""
        let time = (ContinuousClock.now - start) / .milliseconds(1)
        let line = "\(Int(time)) \(event) model=\(model.title) rust=\(saved)"
        print("NoteField", line)
        log.append(line)
    }
}
