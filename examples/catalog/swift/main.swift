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
try await checkReactive()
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
    let screen = CanvasScreen()
    let front = screen.resize(width: 360, height: 240, pixelsPerUnit: 2)!
    precondition(screen.adopt(revision: front.revision) == nil)
    let back = screen.toggle()!
    precondition(front.readingOrder == [.panel, .answer] && back.readingOrder == front.readingOrder)
    guard front.layers.count == 4, back.layers.count == 3,
          case .draw(let background) = front.layers[0],
          case .draw(let stripe) = front.layers[2],
          case .draw(let merged) = back.layers[0] else { preconditionFailure() }
    precondition(merged == background + stripe)
    precondition(front.layers[1] == back.layers[1] && front.layers[3] == back.layers[2])
    precondition(!front.triangles.isEmpty && front.triangles == back.triangles)
    // The host is still showing front. Finish before it applies back.
    let press = screen.begin(revision: front.revision, x: 180, y: 84)
    precondition(press != 0 && screen.endDrag(operation: press, x: 225) == nil)
    let final = screen.adopt(revision: back.revision)!
    precondition(final.angle == 2 && !final.front && final.triangles != back.triangles)
    precondition(screen.adopt(revision: final.revision) == nil)
    let next = screen.reset()!
    precondition(next.scope != final.scope && screen.adjust(scope: final.scope, delta: 1) == nil)
    precondition(screen.adopt(revision: next.revision) == nil)
}
checkCanvasLayers()

if ProcessInfo.processInfo.environment["WHIT_BENCH"] == "1" {
    let screen = CanvasScreen()
    let frame = screen.resize(width: 360, height: 240, pixelsPerUnit: 2)!
    precondition(screen.adopt(revision: frame.revision) == nil)
    let op = screen.begin(revision: frame.revision, x: 180, y: 84)
    var changed: [UInt64] = [], unchanged: [UInt64] = []
    for i in 0..<4_000 {
        let x = i.isMultiple(of: 2) ? 225.0 : 180.0
        let start = DispatchTime.now().uptimeNanoseconds
        let next = screen.drag(operation: op, x: x)!
        precondition(screen.adopt(revision: next.revision) == nil)
        let end = DispatchTime.now().uptimeNanoseconds
        precondition(!next.triangles.isEmpty)
        let repeatStart = DispatchTime.now().uptimeNanoseconds
        precondition(screen.drag(operation: op, x: x) == nil)
        let repeatEnd = DispatchTime.now().uptimeNanoseconds
        changed.append(end - start)
        unchanged.append(repeatEnd - repeatStart)
    }
    precondition(screen.endDrag(operation: op, x: 180) == nil)
    for (name, samples) in [("drag + adopt", changed), ("unchanged drag", unchanged)] {
        let t = samples.dropFirst(1_000).sorted()
        print("Swift \(name) p50/p95/p99 ns: \(t[1499])/\(t[2849])/\(t[2969])")
    }
}
