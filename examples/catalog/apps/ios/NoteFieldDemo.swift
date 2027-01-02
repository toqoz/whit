import SwiftUI
import UIKit
import WhitQuery

/// A field over a hand-written model that another screen changes one second
/// after the text first ends with `after`, which an IME test types and leaves
/// unconfirmed. The log has each step in order. After the change it appears
/// only at the end, as each line would draw the field once more.
struct NoteFieldDemo: View {
    struct Setup {
        /// EditBinding, or a plain binding to compare.
        let edited: Bool
        /// A TextEditor instead of a TextField.
        let multiline: Bool
        /// late: change the text and let SwiftUI draw it. early: also confirm
        /// the conversion before that. busy: refuse the confirmation without
        /// changing the text, then take more input.
        let step: String
        let after: String
    }

    static var requested: Setup? {
        let args = ProcessInfo.processInfo.arguments
        guard let at = args.firstIndex(of: "-note"), args.count > at + 4 else { return nil }
        return Setup(edited: args[at + 1] == "edited", multiline: args[at + 2] == "editor",
                     step: args[at + 3], after: args[at + 4])
    }

    let setup: Setup
    @State private var draft = NoteDraft()
    @FocusState private var focused: Bool

    var body: some View {
        VStack(alignment: .leading, spacing: 12) {
            if setup.edited {
                EditBinding(draft.text, edit: draft.editText) { input($0) }
            } else {
                input($draft.text)
            }
            Text("Model: \(draft.text)").accessibilityIdentifier("note-saved")
            Text(draft.log.joined(separator: "\n"))
                .font(.caption2.monospaced())
                .accessibilityIdentifier("note-log")
            Spacer()
        }
        .padding()
        .onAppear {
            draft.setup = setup
            focused = true
        }
        .onReceive(NotificationCenter.default.publisher(for: UITextField.textDidChangeNotification)) {
            draft.saw($0.object)
        }
        .onReceive(NotificationCenter.default.publisher(for: UITextView.textDidChangeNotification)) {
            draft.saw($0.object)
        }
    }

    @ViewBuilder
    private func input(_ text: Binding<String>) -> some View {
        Group {
            if setup.multiline {
                TextEditor(text: text).frame(height: 80).border(.gray)
            } else {
                TextField("Title", text: text).textFieldStyle(.roundedBorder)
            }
        }
        .autocorrectionDisabled()
        .focused($focused)
        .accessibilityIdentifier("note-title")
    }
}

@MainActor @Observable
private final class NoteDraft {
    var text = "" { didSet { note("model \(text)") } }
    private(set) var log: [String] = []
    @ObservationIgnored private var steps: [String] = []
    @ObservationIgnored var setup: NoteFieldDemo.Setup?
    @ObservationIgnored private var busy = false
    @ObservationIgnored private var started = false
    @ObservationIgnored private weak var field: (UIView & UITextInput)?

    func editText(_ new: String, from: String) -> Bool {
        guard !busy, from == text else {
            note("refused \(new)")
            return false
        }
        text = new
        return true
    }

    // The field's own text, because a TextEditor might not pass on
    // unconfirmed text.
    private func shows(_ shown: String) {
        guard !started, let setup, shown.hasSuffix(setup.after) else { return }
        started = true
        Task {
            try? await Task.sleep(for: .seconds(1))
            // SwiftUI cannot draw between the lines before the next sleep.
            if setup.step == "busy" { busy = true } else { text = "Outside" }
            note("changed")
            if setup.step != "late" { field?.insertText("東京") }
            for wait in [50, 950] {
                try? await Task.sleep(for: .milliseconds(wait))
                saw(field)
            }
            if setup.step == "busy" {
                busy = false
                field?.insertText("都")
                try? await Task.sleep(for: .milliseconds(500))
                saw(field)
            }
            note("done")
        }
    }

    func saw(_ object: Any?) {
        guard let field = object as? (UIView & UITextInput) else { return }
        self.field = field
        let shown = field.textRange(from: field.beginningOfDocument, to: field.endOfDocument).flatMap(field.text(in:)) ?? ""
        note("field \(shown) open=\(field.markedTextRange != nil)")
        shows(shown)
    }

    private func note(_ event: String) {
        print("NoteField", event)
        steps.append(event)
        if !started || event == "done" { log = steps }
    }
}
