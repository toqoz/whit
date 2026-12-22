import Testing
@testable import WhitRestore

/// Runs SavePolicy through every order of a bounded set of events and checks
/// each step against the write rules in the README. `Contract` records only
/// what a caller sees: changes, writes, outcomes and the clock.
struct SavePolicyModelTests {
    private static let start = ContinuousClock.now
    private static let debounce = 2, maximumDelay = 3, retryDelays = [1, 2]
    private static let lastTick = 9, lastChange: UInt64 = 4

    private enum Step: CaseIterable {
        case wait, timer, field, navigation, invalidNavigation, flush
        case saved, ioFailure, encodingFailure, close
    }

    private struct Contract: Hashable {
        var now = 0
        var latest: UInt64 = 0
        var saved: UInt64 = 0
        var encodable = true
        var closed = false
        // Changes not yet submitted to the writer, and when they must be.
        var firstChange: Int?
        var due: Int?
        var write: UInt64?
        var flushing = false
        var retried = false
        // Automatic retries used, and when the next one starts.
        var retries = 0
        var retryAt: Int?

        mutating func submit(flush: Bool = false, retry: Bool = false) {
            write = latest
            flushing = flush
            retried = retry
            firstChange = nil
            due = nil
            retryAt = nil
        }

        mutating func change(immediate: Bool) {
            latest += 1
            encodable = true
            // The pending retry writes the latest snapshot, so it covers this.
            if retryAt != nil { return }
            if let due, due <= now { return }
            let first = firstChange ?? now
            firstChange = first
            due = immediate ? now : min(now + debounce, first + maximumDelay)
        }

        mutating func complete(_ step: Step) -> SavePolicy.Report {
            guard let attempt = write else { return .unchanged }
            write = nil
            let current = attempt == latest
            switch step {
            case .saved:
                saved = attempt
                retries = 0
                return current ? .saved : .unchanged
            case .encodingFailure:
                retries = 0
            default:
                if flushing, !retried {
                    submit(flush: true, retry: true)
                } else if encodable || current, retries < retryDelays.count {
                    retryAt = now + retryDelays[retries]
                    retries += 1
                    firstChange = nil
                    due = nil
                } else {
                    // Changes made during the last attempt still form a batch.
                    retries = 0
                }
            }
            return current ? .failed : .unchanged
        }

        mutating func apply(_ step: Step) -> SavePolicy.Report {
            if step == .wait { now += 1; return .unchanged }
            if closed { return .unchanged }
            var report = SavePolicy.Report.unchanged
            switch step {
            case .wait, .timer: break
            case .field: change(immediate: false); report = .pending
            case .navigation: change(immediate: true); report = .pending
            case .invalidNavigation:
                latest += 1
                encodable = false
                firstChange = nil
                due = nil
                retryAt = nil
                retries = 0
                report = .failed
            case .flush:
                if write != nil { flushing = true }
                else if latest != saved { retries = 0; submit(flush: true) }
            case .saved, .ioFailure, .encodingFailure: report = complete(step)
            case .close: closed = true; write = nil; due = nil; retryAt = nil
            }
            if !closed, write == nil, let wake = retryAt ?? due, wake <= now { submit() }
            return report
        }
    }

    private struct State: Hashable {
        var policy: SavePolicy
        var contract = Contract()

        static func == (a: Self, b: Self) -> Bool {
            a.contract == b.contract && a.policy == b.policy
        }
        func hash(into hasher: inout Hasher) { hasher.combine(contract) }

        /// Returns nil when the step cannot happen.
        func after(_ step: Step) -> (state: State, matches: Bool)? {
            let event: SavePolicy.Event
            switch step {
            case .wait:
                if contract.now == lastTick { return nil }
                var next = self
                _ = next.contract.apply(step)
                return (next, true)
            case .timer: event = .timer
            case .field: event = .fieldChanged
            case .navigation: event = .navigationChanged
            case .invalidNavigation: event = .invalidNavigation
            case .flush: event = .flush
            case .saved: event = .completed(.saved)
            case .ioFailure: event = .completed(.ioFailure)
            case .encodingFailure: event = .completed(.encodingFailure)
            case .close: event = .close
            }
            if [.field, .navigation, .invalidNavigation].contains(step),
               contract.latest == lastChange { return nil }
            if [.saved, .ioFailure, .encodingFailure].contains(step),
               contract.write == nil { return nil }
            var next = self
            let expected = next.contract.apply(step)
            let (policy, report) = policy.transition(event, at: start + .seconds(contract.now))
            next.policy = policy
            let wake = next.contract.write == nil ? next.contract.retryAt ?? next.contract.due : nil
            return (next, report == expected
                && policy.write?.revision == next.contract.write
                && policy.deadline == wake.map { start + .seconds($0) })
        }

        /// A valid change is never left without a write, a timer or an attempt.
        func leavesNothingBehind(attempted: UInt64) -> Bool {
            contract.closed || !contract.encodable || attempted == contract.latest
                || policy.write != nil || policy.deadline != nil
        }
    }

    @Test func everyBoundedHistoryFollowsTheWriteRules() {
        struct Node: Hashable { var state: State; var attempted: UInt64 = 0 }
        let policy = SavePolicy(debounce: .seconds(Self.debounce),
                                maximumDelay: .seconds(Self.maximumDelay),
                                retryDelays: Self.retryDelays.map { .seconds($0) })
        let initial = Node(state: State(policy: policy))
        var seen: Set = [initial]
        var queue = [(node: initial, parent: -1, step: Step.wait)]
        var exhaustedWithChange = false
        var index = 0

        func history(_ index: Int, _ last: Step) -> [Step] {
            var steps = [last]
            var at = index
            while queue[at].parent >= 0 {
                steps.append(queue[at].step)
                at = queue[at].parent
            }
            return steps.reversed()
        }

        while index < queue.count {
            let node = queue[index].node
            for step in Step.allCases {
                guard let (state, matches) = node.state.after(step) else { continue }
                let next = Node(state: state,
                                attempted: max(node.attempted, state.policy.write?.revision ?? 0))
                guard matches, state.leavesNothingBehind(attempted: next.attempted) else {
                    Issue.record("\(history(index, step)): \(state)")
                    return
                }
                if step == .ioFailure, node.state.policy.write?.retries == Self.retryDelays.count,
                   state.policy.deadline != nil { exhaustedWithChange = true }
                if seen.insert(next).inserted { queue.append((next, index, step)) }
            }
            index += 1
        }
        #expect(exhaustedWithChange, "No change arrived during the last retry")
        print("SavePolicy: \(seen.count) states")
    }
}
