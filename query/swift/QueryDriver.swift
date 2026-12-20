// Reached without a module name: Swift _Concurrency Foundation
import Foundation

/// Serialize delivery and scheduling while independent keys read concurrently.
/// The event source coalesces wakeups, including those sent while a read runs.
public final class QueryDriver: @unchecked Swift.Sendable {
    private let queue = Foundation.DispatchQueue(label: "whit.query", qos: .userInitiated)
    private let signal: Foundation.DispatchSourceUserDataAdd
    private let timer: Foundation.DispatchSourceTimer
    private let parallelism: Swift.Int
    private var active = 0
    private let runOne: @Sendable () -> Swift.Bool
    private let deadline: @Sendable () -> Swift.UInt64?
    private let changed: @Sendable () -> [Swift.UInt64]
    private var readers: [Swift.UInt64: () -> Swift.Void] = [:]

    public init(
        parallelism: Swift.Int = 2,
        runOne: @escaping @Sendable () -> Swift.Bool,
        wakeAfterMs: @escaping @Sendable () -> Swift.UInt64?,
        takeChanged: @escaping @Sendable () -> [Swift.UInt64]
    ) {
        precondition(parallelism > 0)
        self.parallelism = parallelism
        self.runOne = runOne
        deadline = wakeAfterMs
        changed = takeChanged
        signal = Foundation.DispatchSource.makeUserDataAddSource(queue: queue)
        timer = Foundation.DispatchSource.makeTimerSource(queue: queue)
        signal.setEventHandler { [weak self] in self?.step() }
        timer.setEventHandler { [weak self] in self?.step() }
        timer.activate()
        signal.activate()
    }

    deinit {
        signal.cancel()
        timer.cancel()
    }

    public func wake() { signal.add(data: 1) }

    private func step() {
        for id in changed() { readers[id]?() }
        timer.schedule(deadline: .distantFuture)
        guard active < parallelism, let ms = deadline() else { return }
        if ms > 0 {
            timer.schedule(deadline: .now() + .milliseconds(Swift.Int(clamping: ms)))
            return
        }
        // Rust atomically claims a distinct ready key per worker.
        while active < parallelism {
            active += 1
            Foundation.DispatchQueue.global(qos: .userInitiated).async { [self] in
                _ = runOne()
                queue.async { [self] in
                    active -= 1
                    wake()
                }
            }
        }
    }

    /// Conflate pending scroll events per subscription, away from the UI.
    public func viewport(_ send: @escaping @Sendable (Swift.UInt64, Swift.Range<Swift.Int>) -> Swift.Bool)
        -> @Sendable (Swift.UInt64, Swift.Range<Swift.Int>) -> Swift.Void {
        let input = _Concurrency.AsyncStream<(Swift.UInt64, Swift.Range<Swift.Int>)>.makeStream(bufferingPolicy: .bufferingNewest(1))
        let sink = ViewportSink(input.continuation)
        _Concurrency.Task.detached(priority: .userInitiated) { [weak self, stream = input.stream] in
            for await (revision, range) in stream {
                if send(revision, range) { self?.wake() }
            }
        }
        return { revision, range in sink.output.yield((revision, range)) }
    }

    /// Merge transport deltas into complete values before buffering. A slow
    /// consumer can then skip intermediate emissions without losing data.
    public func observe<Value: Swift.Sendable>(
        token: Swift.UInt64,
        read: @escaping @Sendable (Value?) -> Value?,
        release: @escaping @Sendable () -> Swift.Void
    ) -> Subscription<Value> {
        let (stream, output) = _Concurrency.AsyncStream<Value>.makeStream(bufferingPolicy: .bufferingNewest(1))
        queue.async { [self] in
            precondition(readers[token] == nil, "Observer already registered")
            var last: Value?
            readers[token] = {
                guard let value = read(last) else {
                    output.finish()
                    return
                }
                last = value
                output.yield(value)
            }
            // A concurrent drain may have consumed the initial notification.
            readers[token]?()
            wake()
        }
        output.onTermination = { [weak self] _ in
            release()
            self?.detach(token)
        }
        return Subscription(values: stream, finish: { [self] in
            output.finish()
            wake()
        })
    }

    private func detach(_ token: Swift.UInt64) {
        queue.async { [self] in
            readers.removeValue(forKey: token)
            wake()
        }
    }
}

/// Keep this handle alive for the lifetime of one consumer.
public final class Subscription<Value: Swift.Sendable>: Swift.Sendable {
    public let values: _Concurrency.AsyncStream<Value>
    private let finish: @Sendable () -> Swift.Void

    public init(values: _Concurrency.AsyncStream<Value>, finish: @escaping @Sendable () -> Swift.Void) {
        self.values = values
        self.finish = finish
    }

    public func cancel() { finish() }
    deinit { finish() }
}

private final class ViewportSink: Swift.Sendable {
    typealias Output = _Concurrency.AsyncStream<(Swift.UInt64, Swift.Range<Swift.Int>)>.Continuation
    let output: Output
    init(_ output: Output) { self.output = output }
    deinit { output.finish() }
}
