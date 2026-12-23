import Foundation

let catalog = SearchStore(idleLimit: 8)
let a = catalog.observe(key: "ru", debounceMs: 0, keepPrevious: true)
precondition(catalog.runOne())
let initial = a.snapshot(applied: nil)!
precondition(initial.payload == .updated(value: ["Ruby", "Rust"]))
precondition(initial.phase == .idle)
let revision = initial.revision!

a.setKey(key: "rust")
let b = catalog.observe(key: "rust", debounceMs: 0, keepPrevious: true)
let pending = a.snapshot(applied: revision)!
precondition(pending.previous && pending.payload == .unchanged)
precondition(b.snapshot(applied: nil)?.payload == .missing)
precondition(catalog.runOne() && !catalog.runOne())
precondition(Set(catalog.takeChanged()) == Set([a.token(), b.token()]))

let current = b.snapshot(applied: nil)!
precondition(current.payload == .updated(value: ["Rust"]))
precondition(a.snapshot(applied: revision)?.payload == current.payload)
catalog.refresh()
precondition(catalog.runOne())
precondition(b.snapshot(applied: current.revision)?.payload == .unchanged)
precondition(b.snapshot(applied: nil)?.payload == current.payload)

a.setKey(key: String(repeating: "x", count: 65))
precondition(catalog.runOne())
let failed = a.snapshot(applied: current.revision)!
precondition(failed.previous && failed.error == .prefixTooLong && failed.payload == .unchanged)
a.unsubscribe()
b.unsubscribe()
catalog.refresh()
precondition(a.snapshot(applied: nil) == nil)
precondition(catalog.takeChanged().isEmpty && catalog.wakeAfterMs() == nil)
precondition(catalog.prefetch(key: "sw"))
precondition(catalog.runOne())
let warm = catalog.observe(key: "sw", debounceMs: 0, keepPrevious: false)
precondition(warm.snapshot(applied: nil)?.payload == .updated(value: ["Swift"]))
precondition(!catalog.runOne())
warm.unsubscribe()
print("Swift bridge passed")
#if canImport(OSLog)
checkPanicLog()
#endif
try await checkReactive()
await checkSnapshots()
await checkPool()
try await checkLiveModel()
try await checkCommands()
await checkWorkers()
try await checkStartup()
try await checkPaging()
try await checkPosition()
try await checkForward()
checkDirectory()
try await checkManualModel()
try await checkLoading()
#if canImport(SwiftUI) || WHIT_OBSERVATION
checkObservation()
#endif

private func checkCanvasLayers() {
    let screen = PrismScreen()
    let initial = screen.resize(width: 360, height: 240, pixelsPerUnit: 2)!
    let front = initial.canvas
    precondition(screen.adopt(revision: front.revision) == nil)
    let toggled = screen.toggle()!
    let back = toggled.canvas
    precondition(front.readingOrder == ["panel", "answer"] && front.readingOrder == back.readingOrder)
    guard front.layers.count == 4, back.layers.count == 3,
          case .draw(let background) = front.layers[0],
          case .draw(let stripe) = front.layers[2],
          case .draw(let merged) = back.layers[0] else { preconditionFailure() }
    precondition(merged == background + stripe)
    precondition(front.layers[1] == back.layers[1] && front.layers[3] == back.layers[2])
    precondition(!initial.triangles.isEmpty && initial.triangles == toggled.triangles)
    // The host is still showing front. Finish before it applies back.
    let press = screen.begin(revision: front.revision, x: 180, y: 84)
    precondition(press != 0 && screen.endDrag(operation: press, revision: front.revision, x: 225) == nil)
    let final = screen.adopt(revision: back.revision)!
    precondition(final.angle == 2 && !final.front && final.triangles != toggled.triangles)
    precondition(screen.adopt(revision: final.canvas.revision) == nil)
    let next = screen.reset()!.canvas
    precondition(next.scope != final.canvas.scope && screen.adjust(scope: final.canvas.scope, delta: 1) == nil)
    precondition(screen.adopt(revision: next.revision) == nil)

    // Reverse 9 points into a turn. Taking control must not finish the turn.
    let turn = screen.activate(scope: next.scope, nowMs: 0, reduceMotion: false)!
    precondition(screen.adopt(revision: turn.canvas.revision) == nil)
    let partial = screen.tick(nowMs: 40, reduceMotion: false)!
    precondition(screen.adopt(revision: partial.canvas.revision) == nil)
    let drag = screen.begin(revision: partial.canvas.revision, x: 180, y: 84)
    let reversed = screen.drag(operation: drag, revision: partial.canvas.revision, x: 171)!
    precondition(!reversed.animating)
    precondition(screen.adopt(revision: reversed.canvas.revision) == nil)
    let target = screen.cancel(operation: drag)!
    precondition(target.angle == 1 && target.triangles != reversed.triangles)
}

private func checkPendingTurn() {
    let screen = PrismScreen()
    let initial = screen.resize(width: 360, height: 240, pixelsPerUnit: 2)!.canvas
    precondition(screen.adopt(revision: initial.revision) == nil)
    let turn = screen.activate(scope: initial.scope, nowMs: 0, reduceMotion: false)!
    precondition(screen.adopt(revision: turn.canvas.revision) == nil)
    let partial = screen.tick(nowMs: 40, reduceMotion: false)!
    precondition(screen.adopt(revision: partial.canvas.revision) == nil)

    // The turn's final pose reaches the screen between touch-down and the first move.
    let final = screen.tick(nowMs: 320, reduceMotion: false)!
    let op = screen.begin(revision: partial.canvas.revision, x: 180, y: 84)
    precondition(op != 0 && screen.adopt(revision: final.canvas.revision) == nil)
    let moved = screen.drag(operation: op, revision: final.canvas.revision, x: 189) ?? final
    precondition(moved.angle == 1 && moved.triangles == final.triangles)
    if moved.canvas.revision != final.canvas.revision {
        precondition(screen.adopt(revision: moved.canvas.revision) == nil)
    }
    precondition(screen.endDrag(operation: op, revision: moved.canvas.revision, x: 225)?.angle == 3)
}

private func checkFields() {
    func top(_ frame: CanvasFrame, _ field: String) -> Double {
        for case let .slot(id, rect) in frame.layers where id == field { return rect.top }
        preconditionFailure("Missing field " + field)
    }

    let screen = FieldsScreen()
    let initial = screen.resize(width: 360, height: 240, pixelsPerUnit: 2)!.canvas
    precondition(initial == FieldsPreview.frame)
    precondition(initial.readingOrder == ["a", "divider", "b"] && top(initial, "a") < top(initial, "b"))
    precondition(screen.adopt(revision: initial.revision) == nil)
    let lost = screen.swap()!.canvas
    let retry = screen.discard(revision: lost.revision)!.canvas
    precondition(retry.revision > lost.revision && retry.readingOrder == initial.readingOrder)
    precondition(top(retry, "a") > top(retry, "b"))
    precondition(screen.adopt(revision: lost.revision) == nil)
    precondition(screen.adopt(revision: retry.revision) == nil)

    let hidden = screen.toggleFirst()!.canvas
    let fresh = screen.reconnect()!.canvas
    precondition(fresh.revision > hidden.revision && fresh.readingOrder == ["divider", "b"])
    precondition(screen.adopt(revision: hidden.revision) == nil)
    precondition(screen.toggleFirst() == nil) // The fresh frame is still pending.
    let restored = screen.adopt(revision: fresh.revision)!.canvas
    precondition(restored.readingOrder == initial.readingOrder)
    precondition(screen.adopt(revision: restored.revision) == nil)
}

checkCanvasLayers()
checkPendingTurn()
checkFields()

if ProcessInfo.processInfo.environment["WHIT_BENCH"] == "1" {
    let screen = PrismScreen()
    let frame = screen.resize(width: 360, height: 240, pixelsPerUnit: 2)!.canvas
    precondition(screen.adopt(revision: frame.revision) == nil)
    let op = screen.begin(revision: frame.revision, x: 180, y: 84)
    var shown = frame.revision
    var changed: [UInt64] = [], unchanged: [UInt64] = []
    for i in 0..<4_000 {
        let x = i.isMultiple(of: 2) ? 225.0 : 180.0
        let start = DispatchTime.now().uptimeNanoseconds
        let next = screen.drag(operation: op, revision: shown, x: x)!
        precondition(screen.adopt(revision: next.canvas.revision) == nil)
        let end = DispatchTime.now().uptimeNanoseconds
        shown = next.canvas.revision
        precondition(!next.triangles.isEmpty)
        let repeatStart = DispatchTime.now().uptimeNanoseconds
        precondition(screen.drag(operation: op, revision: shown, x: x) == nil)
        let repeatEnd = DispatchTime.now().uptimeNanoseconds
        changed.append(end - start)
        unchanged.append(repeatEnd - repeatStart)
    }
    precondition(screen.endDrag(operation: op, revision: shown, x: 180) == nil)
    for (name, samples) in [("drag + adopt", changed), ("unchanged drag", unchanged)] {
        let t = samples.dropFirst(1_000).sorted()
        print("Swift \(name) p50/p95/p99 ns: \(t[1499])/\(t[2849])/\(t[2969])")
    }
}
