import CraftBridge
import CraftBridgeFFI
import Foundation
import Testing
import os

/// The containers of this suite's engines, removed when the suite ends.
private let jobFolders = "exportjob"

@Suite(Removing(name: jobFolders)) struct ExportJobTests {
    /// Cancelling the task that awaits an export's result sets the job's cancel token, and the engine
    /// stops the export and answers `Cancelled`.
    @Test func cancellingTheTaskAwaitingAnExportCancelsIt() async throws {
        let rig = try await Rig(seconds: 60, folders: .isolated(jobFolders))
        let first = FirstReport()
        let job = try ExportJob(engine: rig.engine, method: "export", params: rig.export, progress: first.handler)
        let awaiting = Task { try await job.result }
        await first.wait(for: job)
        #expect(!job.isCancelled)
        awaiting.cancel()
        await #expect(throws: CraftError.Cancelled) { try await awaiting.value }
        #expect(job.isCancelled)
        try await rig.finish()
    }

    @Test func cancelStopsAnExport() async throws {
        let rig = try await Rig(seconds: 60, folders: .isolated(jobFolders))
        let first = FirstReport()
        let job = try ExportJob(engine: rig.engine, method: "export", params: rig.export, progress: first.handler)
        await first.wait(for: job)
        job.cancel()
        #expect(job.isCancelled)
        await #expect(throws: CraftError.Cancelled) { try await job.result }
        try await rig.finish()
    }

    @Test func anExportLeftAloneAnswersWhatItRendered() async throws {
        let folders = Folders.isolated(jobFolders)
        let rig = try await Rig(seconds: 1, folders: folders)
        let job = try ExportJob(engine: rig.engine, method: "export", params: rig.export)
        let answer = try await job.result
        #expect(
            !FileManager.default.fileExists(atPath: "\(folders.config)/pending-exports.json"),
            "the app has its files, and a kill would still have them deleted")
        guard case .object(let fields) = answer, case .array(let rendered) = fields["rendered"] else {
            Issue.record("the export answered \(answer)")
            return
        }
        #expect(rendered.count == 1)
        #expect(!job.isCancelled)
        #expect(try await job.result == answer, "a result can be awaited again")
        try await rig.finish()
    }

    /// A cancel that finds the export finished, its answer held on the way to the job, ends the job cancelled and
    /// deletes the files the job wrote, never those a later export finished at the same path meanwhile.
    @Test(arguments: [false, true]) func aCancelThatFindsTheExportFinishedTakesItsFilesBack(later: Bool) async throws {
        let rig = try await Rig(seconds: 1, folders: .isolated(jobFolders))
        let arrived = Latch()
        let release = Latch()
        // The job waits for its answer whatever ends this test, a failure before the cancel among it.
        defer { release.open() }
        let held = gatedEngine(arrived: arrived, release: release) { "{}" }
        held.behind = rig.engine
        let output = rig.output.path(percentEncoded: false)
        let files = { try FileManager.default.contentsOfDirectory(atPath: output).count }
        let job = try ExportJob(engine: held, method: "export", params: rig.export)
        // An export that fails has no answer to hold, and fails the test below instead of leaving it waiting.
        Task {
            _ = try? await job.result
            arrived.open()
        }
        await arrived.wait()
        #expect(try files() == 30, "the export had not finished when its answer was held")
        if later {
            _ = try await ExportJob(engine: rig.engine, method: "export", params: rig.export).result
        }
        job.cancel()
        release.open()
        await #expect(throws: CraftError.Cancelled) { try await job.result }
        #expect(try files() == (later ? 30 : 0))
        try await rig.finish()
    }
}

@Suite struct ExportJobCrossingTests {
    @Test func aJobHandsItsMethodAndParametersToTheEngineAndItsProgressToItsHandler() async throws {
        let engine = FakeEngine()
        engine.answer = { _, _ in #"{"rendered":[{"comp":"Card"}]}"# }
        let heard = OSAllocatedUnfairLock<[String]>(initialState: [])
        let job = try ExportJob(engine: engine, method: "template.render", params: ["template": "Card"]) {
            done, total, secondsLeft in
            heard.withLock { $0.append("\(done)/\(total) \(secondsLeft.map { "\($0)" } ?? "-")") }
        }
        #expect(try await job.result == ["rendered": [["comp": "Card"]]])
        let calls = await engine.asked.all
        #expect(calls.map(\.method) == ["template.render"])
        #expect(calls.map(\.params) == [["template": "Card"]])
        #expect(heard.withLock { $0 } == ["1/2 0.5"], "the engine reported before it answered")
    }

    @Test func parametersJSONCannotCarryStartNothing() async throws {
        let engine = FakeEngine()
        let refusal = CraftError.InvalidParams(
            detail: "the parameters hold NaN or an infinity, which JSON has no number for")
        #expect(throws: refusal) { try ExportJob(engine: engine, method: "export", params: ["end": .number(.nan)]) }
        #expect(await engine.asked.all.isEmpty)
    }

    @Test func anAnswerThatIsNotJSONIsTheEnginesOwnFailure() async throws {
        let engine = FakeEngine()
        engine.answer = { _, _ in "{" }
        let job = try ExportJob(engine: engine, method: "export", params: [:])
        await #expect(throws: CraftError.Internal(detail: "the engine answered with text that is not JSON")) {
            try await job.result
        }
    }

    @Test func aCancelTheEngineReadsAsItAnswersEndsTheJobCancelled() async throws {
        let arrived = Latch()
        let release = Latch()
        let engine = gatedEngine(arrived: arrived, release: release) { #"{"rendered":[{"comp":"Card"}]}"# }
        let job = try ExportJob(engine: engine, method: "export", params: [:])
        await arrived.wait()
        job.cancel()
        release.open()
        await #expect(throws: CraftError.Cancelled) { try await job.result }
        #expect(job.isCancelled)
    }

    @Test func aCancelThatReachesTheJobOnlyAfterItAnsweredChangesNothing() async throws {
        let arrived = Latch()
        let release = Latch()
        let engine = gatedEngine(arrived: arrived, release: release) { #"{"rendered":[{"comp":"Card"}]}"# }
        let job = try ExportJob(engine: engine, method: "export", params: [:])
        await arrived.wait()
        release.open()
        let answer = try await job.result
        job.cancel()
        #expect(job.isCancelled)
        #expect(try await job.result == answer, "the cancel found the call already answered: the answer stands")
    }

    @Test func theEnginesOwnFailureStandsAgainstACancelThatMeetsIt() async throws {
        let arrived = Latch()
        let release = Latch()
        let refusal = CraftError.Io(detail: "the disk is full")
        let engine = gatedEngine(arrived: arrived, release: release) { throw refusal }
        let job = try ExportJob(engine: engine, method: "export", params: [:])
        await arrived.wait()
        job.cancel()
        release.open()
        await #expect(throws: refusal) { try await job.result }
    }
}

/// An engine that answers only when the test opens `release`, opening `arrived` on its way in:
/// the test holds the answer and the cancel in either order. `answer` says what it answers then.
private func gatedEngine(
    arrived: Latch,
    release: Latch,
    answer: @escaping @Sendable () async throws -> String
) -> FakeEngine {
    let engine = FakeEngine()
    engine.answer = { _, _ in
        arrived.open()
        await release.wait()
        return try await answer()
    }
    return engine
}

/// A gate for the order a test puts things in: whoever waits passes when the test opens it, and a
/// test that opens it before anyone waits lets whoever waits after pass at once.
private final class Latch: Sendable {
    /// Who waits, or nil once it is open.
    private let waiters = OSAllocatedUnfairLock<[CheckedContinuation<Void, Never>]?>(initialState: [])

    func wait() async {
        await withCheckedContinuation { waiter in
            let isOpen = waiters.withLock { waiting in
                waiting?.append(waiter)
                return waiting == nil
            }
            if isOpen { waiter.resume() }
        }
    }

    func open() {
        let waited = waiters.withLock { waiting in
            defer { waiting = nil }
            return waiting ?? []
        }
        for waiter in waited { waiter.resume() }
    }
}
