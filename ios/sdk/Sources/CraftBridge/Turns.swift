// Steps that reach an engine one at a time, in the order they were asked for.

import CraftBridgeFFI
import os

/// How long a step whose calls of the engine do not wait gives the steps ahead of it to end before it asks the
/// engine whether a long job holds them up: the engine's own progress beat. A step's ordinary work — an attach, a
/// frame drawn — ends within it, so the engine is seldom asked, and a step that does not wait hears a job no later
/// than this bound and one beat after it begins to wait.
package let busyBound = Duration.milliseconds(100)

/// Runs steps on the main actor one at a time, each once every step handed in before it has ended, but for one that
/// takes its place and runs ahead of them (``Ticket/runAhead(_:)``).
///
/// An actor alone lets another call in at every `await`, so two steps that each ask the engine something
/// and then hand it something can interleave there, and what they hand it can reach it in either order:
/// a step that remembers what it handed over would then remember what the engine did not take last.
@MainActor
package final class Turns {
    /// The end of every step handed in so far, which the next step waits for: behind a lock, since a place is
    /// also taken from whatever thread ``reserve()`` is called on.
    private nonisolated let last = OSAllocatedUnfairLock<Task<Void, Never>?>(initialState: nil)

    /// Turns with no step handed in yet.
    package nonisolated init() {}

    /// Runs `step` once every step handed in before it has ended, and answers what it answered.
    package func run<Answer: Sendable>(_ step: @escaping @MainActor () async -> Answer) async -> Answer {
        await handIn { ahead in
            await ahead?.value
            return await step()
        }
    }

    /// Runs `step` as ``run(_:)`` does, and throws what it threw. Its calls of `engine` take `turn`, and so does
    /// its wait for the steps ahead of it: on ``PreviewTurn/unlessBusy`` a step ahead may be waiting behind a long
    /// job the engine runs, so each time they have not ended within ``busyBound`` the step asks `engine`, on that
    /// turn, whether it holds a preview surface. The engine refuses that question as busy while a job runs, and
    /// the refusal is the step's answer, the step not run.
    package func attempt<Answer: Sendable>(
        on turn: PreviewTurn, of engine: Engine, _ step: @escaping @MainActor () async throws -> Answer
    ) async throws -> Answer {
        let outcome = await handIn { ahead -> Result<Answer, any Error> in
            do {
                if let ahead {
                    if turn == .unlessBusy {
                        try await Self.waitUnlessBusy(for: ahead, of: engine)
                    } else {
                        await ahead.value
                    }
                }
                return .success(try await step())
            } catch {
                return .failure(error)
            }
        }
        return try outcome.get()
    }

    /// Waits until every step handed in so far has ended.
    package func settled() async {
        await last.withLock { $0 }?.value
    }

    /// Takes a place in line at once, from any thread, for a step that runs later through the ticket's
    /// ``Ticket/run(_:)``: every step handed in after this call waits for it, as for one handed in now. A step
    /// whose place must be its caller's moment, not the moment its task runs, takes it so.
    package nonisolated func reserve() -> Ticket {
        let (ended, end) = AsyncStream<Void>.makeStream()
        return last.withLock { last in
            let before = last
            last = Task {
                await before?.value
                for await _ in ended {}
            }
            return Ticket(ahead: before, end: end)
        }
    }

    /// Hands `step` in behind every step handed in before it, giving it the last of them to wait for, and answers
    /// what it answered. The next step handed in waits for this one and for those before it, since a step that
    /// does not wait can end before them.
    private func handIn<Answer: Sendable>(
        _ step: @escaping @MainActor (_ ahead: Task<Void, Never>?) async -> Answer
    ) async -> Answer {
        let mine = last.withLock { last in
            let before = last
            let mine = Task { @MainActor in await step(before) }
            last = Task {
                await before?.value
                _ = await mine.value
            }
            return mine
        }
        return await mine.value
    }

    /// Waits for `ahead` a bound at a time, asking `engine` between bounds, as ``attempt(on:of:_:)`` says.
    private static func waitUnlessBusy(for ahead: Task<Void, Never>, of engine: Engine) async throws {
        let ending = Ending(of: ahead)
        while await !ending.ended(within: busyBound) {
            _ = try await engine.hasPreviewSurfaceWithTurn(turn: .unlessBusy)
        }
    }
}

/// A place in line that ``Turns/reserve()`` took: the step that holds it runs once, once the steps ahead of it
/// have ended, and the place is given up when it has, or when the ticket goes unused.
package final class Ticket: Sendable {
    private let ahead: Task<Void, Never>?
    private let end: AsyncStream<Void>.Continuation

    fileprivate init(ahead: Task<Void, Never>?, end: AsyncStream<Void>.Continuation) {
        self.ahead = ahead
        self.end = end
    }

    // A place never used would hold every step behind it for ever.
    deinit { end.finish() }

    /// Runs `step` once every step handed in before the place was taken has ended, gives the place up, and answers
    /// what `step` answered or throws what it threw.
    @MainActor
    package func run<Answer: Sendable>(_ step: @MainActor () async throws -> Answer) async rethrows -> Answer {
        await ahead?.value
        return try await runAhead(step)
    }

    /// Runs `step` as ``run(_:)`` does, but now, whatever the steps handed in before the place was taken wait for.
    /// Every step handed in after it still waits for those and for this one.
    @MainActor
    package func runAhead<Answer: Sendable>(_ step: @MainActor () async throws -> Answer) async rethrows -> Answer {
        defer { end.finish() }
        return try await step()
    }
}

/// The end of the steps ahead of a step that does not wait, which that step waits for a bound at a time.
@MainActor
private final class Ending {
    private var ended = false
    private var waiting: CheckedContinuation<Void, Never>?

    /// The end of `steps`.
    init(of steps: Task<Void, Never>) {
        Task {
            await steps.value
            self.ended = true
            self.wake()
        }
    }

    /// Whether the steps have ended, once they have or `bound` has passed.
    func ended(within bound: Duration) async -> Bool {
        if !ended {
            await withCheckedContinuation { continuation in
                waiting = continuation
                Task {
                    try? await Task.sleep(for: bound)
                    self.wake()
                }
            }
        }
        return ended
    }

    private func wake() {
        waiting?.resume()
        waiting = nil
    }
}
