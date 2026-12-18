// Steps that reach an engine one at a time, in the order they were asked for.

/// Runs steps on the main actor one at a time, each once every step handed in before it has ended.
///
/// An actor alone lets another call in at every `await`, so two steps that each ask the engine something
/// and then hand it something can interleave there, and what they hand it can reach it in either order:
/// a step that remembers what it handed over would then remember what the engine did not take last.
@MainActor
package final class Turns {
    private var last: Task<Void, Never>?

    /// Turns with no step handed in yet.
    package nonisolated init() {}

    /// Runs `step` once every step handed in before it has ended, and answers what it answered.
    package func run<Answer: Sendable>(_ step: @escaping @MainActor () async -> Answer) async -> Answer {
        let before = last
        let mine = Task {
            await before?.value
            return await step()
        }
        last = Task { _ = await mine.value }
        return await mine.value
    }

    /// Runs `step` as ``run(_:)`` does, and throws what it threw.
    package func attempt<Answer: Sendable>(
        _ step: @escaping @MainActor () async throws -> Answer
    ) async throws -> Answer {
        let outcome = await run { () async -> Result<Answer, any Error> in
            do {
                return .success(try await step())
            } catch {
                return .failure(error)
            }
        }
        return try outcome.get()
    }

    /// Waits until every step handed in so far has ended.
    package func settled() async {
        await last?.value
    }
}
