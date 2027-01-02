// Reached without a module name: Swift _Concurrency

/// The text one field shows, which can be older than its model's text until
/// the field is drawn again. Give each field its own. A field that draws
/// itself uses this directly. EditBinding wraps a SwiftUI field.
@_Concurrency.MainActor
public final class FieldText {
    /// What the field shows now.
    public private(set) var shown: Swift.String
    /// Whether an operation of this field has yet to finish or be drawn.
    public var expecting: Swift.Bool { expected != nil }
    /// Whether edit refused the last input.
    fileprivate var refused = false
    private var expected: (text: Swift.String, draw: () -> Swift.Bool)?

    public init(_ shown: Swift.String = "") { self.shown = shown }

    /// Pass on what the person typed, with the text it was typed over. edit
    /// returns false if it refused the text. The field then still counts as
    /// showing the old text, so draw that or the model's text again.
    @discardableResult
    public func typed(
        _ text: Swift.String, edit: (_ text: Swift.String, _ from: Swift.String) -> Swift.Bool
    ) -> Swift.Bool {
        refused = !edit(text, shown)
        guard !refused else { return false }
        drew(text)
        return true
    }

    /// An operation of this field will put text in the model. follow then
    /// calls draw once, instead of treating it as a change from outside. draw
    /// returns false if the field can no longer draw it as its own change.
    public func expect(_ text: Swift.String, draw: @escaping () -> Swift.Bool) {
        expected = (text, draw)
    }

    /// The operation for text is over. Follow the model's text first if it
    /// succeeded. A later operation's expectation stays.
    public func stopExpecting(_ text: Swift.String) {
        if let own = expected, same(own.text, text) { expected = nil }
    }

    /// Whether follow would keep the field: it shows text or expects it.
    public func knows(_ text: Swift.String) -> Swift.Bool {
        same(shown, text) || expected.map { same($0.text, text) } == true
    }

    /// Call when the model's text may have changed. False means that it came
    /// from outside: replace what the field shows and call drew.
    public func follow(_ text: Swift.String) -> Swift.Bool {
        if same(shown, text) { return true }
        guard let own = expected, same(own.text, text) else { return false }
        expected = nil
        return own.draw()
    }

    /// The field now shows text.
    public func drew(_ text: Swift.String) {
        if same(shown, text) { return }
        shown = text
        expected = nil
    }

    // == would also accept another Unicode spelling of the same text.
    private func same(_ a: Swift.String, _ b: Swift.String) -> Swift.Bool { a.utf8.elementsEqual(b.utf8) }
}

#if canImport(SwiftUI)
import SwiftUI

/// Binds a SwiftUI field to a model's text and gives each edit the text it
/// was typed over: `EditBinding(draft.text, edit: draft.editText) { TextField("Title", text: $0) }`
public struct EditBinding<Content: SwiftUI.View>: SwiftUI.View {
    private let text: Swift.String
    private let edit: (Swift.String, Swift.String) -> Swift.Bool
    private let content: (SwiftUI.Binding<Swift.String>) -> Content
    @SwiftUI.State private var field = FieldText()
    @SwiftUI.State private var redraws = 0

    public init(
        _ text: Swift.String,
        edit: @escaping (_ text: Swift.String, _ from: Swift.String) -> Swift.Bool,
        @SwiftUI.ViewBuilder content: @escaping (SwiftUI.Binding<Swift.String>) -> Content
    ) {
        self.text = text
        self.edit = edit
        self.content = content
    }

    public var body: some SwiftUI.View {
        // SwiftUI draws the field from this text before it takes more input.
        let _ = field.drew(text)
        let _ = redraws
        // A TextEditor reads the binding back right after an edit, before this
        // body runs again. The text from before the edit would end a conversion.
        content(SwiftUI.Binding(get: { field.shown }, set: { field.typed($0, edit: edit) }))
            // If a change and a refusal come before the next drawing, a
            // TextField ignores the change in that drawing and keeps the
            // refused text. It takes the change when it is drawn once more.
            .onChange(of: text) {
                guard field.refused else { return }
                field.refused = false
                redraws += 1
            }
    }
}
#endif
