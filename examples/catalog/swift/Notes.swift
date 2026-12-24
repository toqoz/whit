@MainActor
func checkLiveModel() async throws {
    let notes = Notes()
    var pool = SharedPool<UInt32, NoteModel> { $0.reusable }
    func using(_ id: UInt32) -> NoteModel {
        pool.using(id) { NoteModel { try notes.editor(id: id) } }
    }
    func until(_ done: () -> Bool) async {
        let deadline = ContinuousClock.now + .seconds(5)
        while !done() {
            precondition(ContinuousClock.now < deadline)
            await Task.yield()
        }
    }

    // Two screens open one editor. Input before that is ignored.
    var list: NoteModel? = using(1)
    var detail: NoteModel? = using(1)
    precondition(list === detail)
    list!.title = "Too early"
    precondition(list!.title == "" && list!.state == nil && !list!.submit(.tidy))
    async let first: Void = list!.open()
    await detail!.open()
    await first
    precondition(list!.title == "First" && list!.state?.pinned == false)

    // Typing shows at once and reaches a model outside the pool.
    let window = NoteModel { try notes.editor(id: 1) }
    await window.open()
    list!.title = "Te\u{301}"
    list!.pinned = true
    precondition(list!.title.utf8.elementsEqual("Te\u{301}".utf8) && list!.state?.title == list!.title)
    await until { window.title == "Te\u{301}" && window.pinned }
    // Swift calls these equal, but the text the field holds must follow Rust.
    window.title = "T\u{e9}"
    await until { list!.title.utf8.elementsEqual("T\u{e9}".utf8) }

    // Every order of typing and redrawing in two fields that lag behind.
    for merge in [false, true] {
        notes.mergeTitles(merge: merge)
        for path in 0..<1024 {
            window.title = "m"
            await until { list!.title == "m" }
            let models = [list!, window]
            var held = ["m", "m"]
            var typed: UInt8 = 0
            for place in 0..<5 {
                let step = (path >> (2 * place)) % 4
                let field = step % 2
                let shown = models[field]
                if step < 2 {
                    held[field] = shown.title
                    continue
                }
                let latest = models.max { $0.state!.sequence < $1.state!.sequence }!.title
                let key = Character(UnicodeScalar(UInt8(ascii: "a") + typed))
                typed += 1
                let next = held[field] + String(key)
                shown.editTitle(next, from: held[field])
                let got = shown.title
                if held[field] == latest {
                    precondition(got == next)
                } else if merge {
                    precondition(Set(got) == Set(latest).union([key]) && got.count == latest.count + 1)
                } else {
                    precondition(got == latest)
                }
                held[field] = next
            }
            await until { list!.title == window.title }
        }
    }
    notes.mergeTitles(merge: false)

    // A model that has not heard the new title sets only the pin.
    list!.title = "Tea"
    window.pinned = false
    precondition(window.title == "Tea" && !window.pinned)
    await until { !list!.pinned }
    list!.pinned = true
    await until { window.pinned }

    // An operation refuses input and other operations until it ends.
    list!.title = " Tea "
    notes.holdWrites(held: true)
    let outcome: NoteOutcome = await withCheckedContinuation { done in
        let model = list!
        let accepted = model.submit(.tidy) { outcome in
            precondition(model.title == "Tea" && model.state?.busy == false)
            done.resume(returning: outcome)
        }
        precondition(accepted && model.state?.busy == true)
        precondition(!model.submit(.delete) { _ in fatalError() })
        model.pinned = false
        precondition(model.pinned)
        notes.holdWrites(held: false)
    }
    precondition(outcome == .success && notes.savedTitle(id: 1) == "Tea")

    // A save finishes after the last screen left, and reopening finds it.
    list!.title = "Coffee"
    notes.holdWrites(held: true)
    let save = Task { [list] in try await list!.flush() }
    await Task.yield()
    save.cancel()
    weak var leaving = list
    list = nil
    detail = nil
    precondition(leaving != nil && using(1) === leaving)
    notes.holdWrites(held: false)
    try await save.value
    precondition(notes.savedTitle(id: 1) == "Coffee")
    await until { leaving == nil }

    // A failed save keeps the input and tells the caller.
    window.title = ""
    do {
        try await window.flush()
        fatalError("Saved an empty title")
    } catch let error as NoteFailure {
        precondition(error == .EmptyTitle && window.title == "" && window.reusable)
    }

    // A deleted note and one that never opened are not given out again.
    list = using(1)
    await list!.open()
    precondition(list!.submit(.delete))
    await until { list!.state?.closed == true }
    detail = using(1)
    precondition(!list!.reusable && detail !== list)
    await detail!.open()
    precondition(detail!.openError as? NoteFailure == .Missing && detail!.source == nil)
    precondition(!detail!.reusable && using(1) !== detail)
    list = nil
    detail = nil
    pool = SharedPool { $0.reusable }
    print("Swift live model passed")
}
