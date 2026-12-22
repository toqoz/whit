import Dispatch

@MainActor
func checkSnapshots() async {
    var shown: [UInt64] = []
    weak var current: SnapshotObserver<UInt64>?
    let observer = SnapshotObserver<UInt64>(sequence: { $0 }) { value in
        if value == 2 {
            current?.accept(3)
            current?.accept(4)
            current?.accept(3)
        }
        shown.append(value)
    }
    current = observer
    var listener: (@Sendable (UInt64) -> Void)?
    let released = DispatchSemaphore(value: 0)
    observer.start(read: {
        precondition(listener != nil)
        return 0
    }) { send in
        listener = send
        return { released.signal() }
    }
    observer.start(read: { fatalError() }) { _ in fatalError() }
    let send = listener!
    send(1) // In flight when the synchronous reply arrives.
    observer.accept(2)
    observer.accept(4)
    precondition(shown == [0, 2, 4])
    await Task.detached { send(5) }.value
    let deadline = ContinuousClock.now + .seconds(5)
    while shown.last != 5 {
        precondition(ContinuousClock.now < deadline)
        await Task.yield()
    }

    // A second surface stays subscribed when the first closes.
    var other: [UInt64] = []
    var siblingSend: (@Sendable (UInt64) -> Void)?
    let sibling = SnapshotObserver<UInt64>(sequence: { $0 }) { other.append($0) }
    sibling.start(read: { 5 }) { notify in
        siblingSend = notify
        return { released.signal() }
    }
    send(6)
    observer.close()
    observer.close()
    send(7)
    observer.accept(8)
    siblingSend!(7)
    while other.last != 7 {
        precondition(ContinuousClock.now < deadline)
        await Task.yield()
    }
    precondition(other == [5, 7])
    precondition(shown == [0, 2, 4, 5])
    precondition(released.wait(timeout: .now()) == .success)
    precondition(released.wait(timeout: .now()) == .timedOut)

    sibling.close()
    precondition(released.wait(timeout: .now()) == .success)

    // The source advanced to 8 while detached, then changed during subscription.
    let resumed = SnapshotObserver<UInt64>(sequence: { $0 }) { shown.append($0) }
    resumed.start(read: { 8 }) { notify in
        notify(9)
        return { released.signal() }
    }
    while shown.last != 9 {
        precondition(ContinuousClock.now < deadline)
        await Task.yield()
    }
    let lateReply = resumed.accept
    resumed.close()
    precondition(released.wait(timeout: .now()) == .success)

    // The same document key now names a new source. A late direct reply
    // belongs to the observer captured when the old request started.
    let reopened = SnapshotObserver<UInt64>(sequence: { $0 }) { shown.append($0) }
    reopened.start(read: { 1 }) { _ in { released.signal() } }
    lateReply(10)
    reopened.accept(2)
    precondition(shown == [0, 2, 4, 5, 8, 9, 1, 2])
    reopened.close()
    precondition(released.wait(timeout: .now()) == .success)
    precondition(released.wait(timeout: .now()) == .timedOut)

    // Even a source that retains its listener cannot keep the observer alive.
    var temporary: SnapshotObserver<UInt64>? = SnapshotObserver(sequence: { $0 }, apply: { _ in })
    temporary?.start(read: { 0 }) { send in
        listener = send
        return { released.signal() }
    }
    temporary = nil
    precondition(released.wait(timeout: .now()) == .success)
    listener?(1)

    let closed = SnapshotObserver<UInt64>(sequence: { $0 }) { _ in fatalError() }
    closed.start(read: { fatalError("Read after close") }) { _ in
        closed.close()
        return { released.signal() }
    }
    precondition(released.wait(timeout: .now()) == .success)
    print("Swift snapshot ordering and release passed")
}
