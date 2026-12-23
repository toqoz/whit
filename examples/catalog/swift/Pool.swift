/// Only touched on the main actor here, where every last reference goes.
private final class Released: @unchecked Sendable {
    var count = 0
}

@MainActor
private final class Editor {
    var usable = true
    private let released: Released
    init(_ released: Released) { self.released = released }
    deinit { released.count += 1 }
    func save(_ gate: AsyncStream<Void>) async { for await _ in gate {} }
}

@MainActor
func checkPool() async {
    var made = 0
    let log = Released()
    var released: Int { log.count }
    let shared = SharedPool<String, Editor> { $0.usable }
    func open(_ key: String = "note") -> Editor? {
        shared.using(key) {
            made += 1
            return Editor(log)
        }
    }

    // Two screens on one key share an instance. Other keys do not.
    var a: Editor? = open()
    var b: Editor? = open()
    var other: Editor? = open("other")
    precondition(a === b && a !== other && made == 2)
    a = nil
    precondition(released == 0)
    b = nil
    precondition(released == 1)
    other = nil
    precondition(released == 2)

    // SwiftUI may run a view's init and discard the state it made.
    _ = open()
    precondition(made == 3 && released == 3)

    // A replaced instance lives as long as its screen, and releasing it
    // leaves the replacement alone.
    a = open()
    a?.usable = false
    b = open()
    precondition(a !== b && released == 3)
    a = nil
    precondition(released == 4 && open() === b)
    b = nil
    precondition(released == 5)

    // A save outlives its last screen, and reopening finds the same instance.
    let (gate, finish) = AsyncStream<Void>.makeStream()
    a = open()
    let id = ObjectIdentifier(a!)
    let save = Task { [a] in await a!.save(gate) }
    await Task.yield()
    a = nil
    precondition(released == 5)
    b = open()
    precondition(ObjectIdentifier(b!) == id)
    b = nil
    precondition(released == 5)
    finish.finish()
    await save.value
    let deadline = ContinuousClock.now + .seconds(5)
    while released == 5, ContinuousClock.now < deadline { await Task.yield() }
    precondition(released == 6 && made == 6)

    // The app keeps an instance longer with a strong reference of its own.
    var app: Editor? = open()
    a = open()
    a = nil
    precondition(released == 6 && open() === app && made == 7)
    app = nil
    precondition(released == 7)

    // Closing refuses new uses. The screen that has the instance keeps it.
    a = open()
    shared.close()
    precondition(open() == nil && open("other") == nil && made == 8 && released == 7)
    a = nil
    precondition(released == 8)
    print("Swift shared pool passed")
}
