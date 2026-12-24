/// One field over a model that lags the editor, as DraftModel lags Rust. The
/// editor keeps a change from outside, refuses input during an operation and
/// takes it again before the field hears of the result.
@MainActor
private final class FieldSetup {
    let revertsRefusedText: Bool
    var latest = "m"
    var model = "m"
    /// What the person really sees. The checks trust this and not `field`.
    var screen = "m"
    /// The last text the person saw that the editor also had.
    var seen = "m"
    var busy = false
    let field = FieldText("m")
    var keys = 0
    var changes = 0
    /// The text of the newest insertion.
    var proposed: String?
    var completed: Set<String> = []
    /// Finished insertions whose completion has not reached the field.
    var outcomes: [(text: String, ok: Bool)] = []
    var insertions = 0
    /// The insertion is the editor's newest change and is not drawn yet.
    var owed = false

    init(revertsRefusedText: Bool) { self.revertsRefusedText = revertsRefusedText }

    func type() {
        let text = screen + ["a", "b", "c"][keys]
        keys += 1
        let taken = field.typed(text) { new, from in
            let ok = !busy && from == latest
            precondition(ok == (!busy && seen == latest), "typed \(text) over \(seen), editor had \(latest)")
            if ok {
                seen = new
                latest = new
                owed = false
            }
            model = latest
            return ok
        }
        if taken || !revertsRefusedText { screen = text }
    }

    func change(_ text: String) {
        changes += 1
        latest = text
        owed = false
    }

    func draw() {
        if !field.follow(model) {
            screen = model
            seen = model
            field.drew(model)
        } else if field.shown == model {
            screen = model
        }
    }

    func insert() {
        let text = "\(screen)+\(insertions)"
        insertions += 1
        let sent = seen
        // Submitting also brings the model up to date.
        model = latest
        busy = true
        proposed = text
        field.expect(text) { [unowned self] in
            precondition(seen == sent && model == text && !completed.contains(text), "\(text) was drawn over \(seen) for \(model)")
            owed = false
            screen = text
            seen = text
            field.drew(text)
            return true
        }
    }

    func finish(_ ok: Bool) {
        busy = false
        outcomes.append((proposed!, ok))
        if ok {
            latest = proposed!
            owed = true
        }
    }

    func complete() {
        let (text, ok) = outcomes.removeFirst()
        model = latest
        if ok { draw() }
        field.stopExpecting(text)
        completed.insert(text)
    }

    func steps() -> [() -> Void] {
        var out: [() -> Void] = []
        if keys < 3 { out.append(type) }
        // An operation holds the editor, so nothing else changes its text.
        if changes < 2 && !busy {
            out.append { self.change(["x", "y"][self.changes]) }
            // Another screen can also arrive at the text this field proposed.
            if let proposed { out.append { self.change(proposed) } }
        }
        if model != latest { out.append { self.model = self.latest } }
        if field.shown != model || screen != model { out.append(draw) }
        if !busy && insertions < 2 && screen == latest && field.shown == latest { out.append(insert) }
        if busy { out += [{ self.finish(true) }, { self.finish(false) }] }
        if !outcomes.isEmpty { out.append(complete) }
        return out
    }

    func settle() {
        if busy { finish(true) }
        while !outcomes.isEmpty { complete() }
        model = latest
        draw()
        precondition(screen == latest && field.shown == latest, "\(screen) is not \(latest)")
        precondition(!owed, "an insertion was not drawn as the field's own")
        precondition(field.typed(screen + "z") { _, from in from == latest }, "a current field was refused")
    }
}

/// Every order of up to seven steps, for a field that drops refused input and
/// one that keeps it. The Kotlin check runs ten.
@MainActor
func checkFieldText() {
    var orders = 0
    func explore(_ reverts: Bool, _ path: [Int]) {
        func replay() -> FieldSetup {
            let setup = FieldSetup(revertsRefusedText: reverts)
            for step in path { setup.steps()[step]() }
            return setup
        }
        orders += 1
        let choices = replay().steps().count
        replay().settle()
        if path.count < 7 { for step in 0..<choices { explore(reverts, path + [step]) } }
    }
    for reverts in [true, false] { explore(reverts, []) }

    // The same letter in another Unicode spelling is a change.
    let field = FieldText("\u{e9}")
    precondition(!field.follow("e\u{301}") && field.follow("\u{e9}"))
    print("A field kept every change it had not shown in \(orders) orders")
}
