// What an engine does when the app leaves the foreground: its GPU, and an export that is running.

import CraftBridge
import CraftBridgeEffects
import CraftBridgeFFI
import Foundation
import Testing
import UIKit

private let entering = UIApplication.didEnterBackgroundNotification
private let returning = UIApplication.willEnterForegroundNotification

/// An engine whose handle is a fake, listening to the host's notifications under `policy`, and the host.
@MainActor
private func controlled(
    _ policy: BackgroundPolicy = .cpuWhenBackgrounded,
    over fake: FakeEngine = FakeEngine()
) -> (engine: EffectsEngine, host: FakeHost, fake: FakeEngine) {
    let host = FakeHost()
    return (EffectsEngine(engine: fake, background: policy, host: host), host, fake)
}

@Suite @MainActor struct BackgroundPolicyTests {
    @Test func theDefaultGivesTheGpuUpInTheBackground() {
        #expect(BackgroundPolicy.default == .cpuWhenBackgrounded)
        #expect(controlled().engine.background.policy == .cpuWhenBackgrounded)
    }

    @Test func theGpuIsGivenUpOnEnteringTheBackgroundAndAskedForOnReturn() async throws {
        let (engine, host, fake) = controlled()
        host.post(entering)
        #expect(await eventually { await fake.asked.all.map(\.method) == ["suspendGpu"] })
        host.post(returning)
        #expect(await eventually { await fake.asked.all.map(\.method) == ["suspendGpu", "resumeGpu"] })
        await engine.background.settled()
        #expect(engine.background.lastFailure == nil)
    }

    @Test func aGpuKeptThroughTheBackgroundIsNeverGivenUp() async throws {
        let (engine, host, fake) = controlled(.keepGpu)
        host.post(entering)
        host.post(returning)
        await engine.background.settled()
        try await Task.sleep(for: .milliseconds(100))
        #expect(await fake.asked.all.isEmpty)
    }

    @Test func aHandOverTheEngineRefusesIsKeptForTheApp() async throws {
        let fake = FakeEngine()
        fake.gpuRefusal = CraftError.Internal(detail: "the engine is closed")
        let (engine, host, _) = controlled(over: fake)
        host.post(entering)
        #expect(await eventually { engine.background.lastFailure != nil })
        #expect(engine.background.lastFailure as? CraftError == CraftError.Internal(detail: "the engine is closed"))
    }

    @Test func aCpuNoteAfterTheResumeIsNoFailureAndAttachesNothing() async throws {
        let fake = FakeEngine()
        fake.resumeNote = "no adapter"
        let (engine, host, _) = controlled(over: fake)
        host.post(returning)
        #expect(await eventually { await fake.asked.all.map(\.method) == ["resumeGpu"] })
        await engine.background.settled()
        #expect(engine.background.lastFailure == nil)
    }
}

/// An engine whose job never answers by itself: the test settles it. The job is started through `start`,
/// and the system grants the tasks the engine begins from then on as `granted` says.
@MainActor
private func busy(
    _ policy: BackgroundPolicy = .cpuWhenBackgrounded,
    granting granted: Bool = true,
    via start: @MainActor (EffectsEngine) async throws -> ExportJob
) async throws -> (
    engine: EffectsEngine, host: FakeHost, fake: FakeEngine, job: ExportJob, finish: @Sendable () -> Void
) {
    let fake = FakeEngine()
    let (stream, finish) = AsyncStream<Void>.makeStream()
    fake.answer = { _, _ in
        for await _ in stream { break }
        return "null"
    }
    let (engine, host, _) = controlled(policy, over: fake)
    host.grant(granted)
    let job = try await start(engine)
    return (engine, host, fake, job, { finish.yield() })
}

/// A busy engine's export through `engine.export`.
@MainActor
private func running(
    _ policy: BackgroundPolicy = .cpuWhenBackgrounded,
    granting granted: Bool = true
) async throws -> (engine: EffectsEngine, host: FakeHost, job: ExportJob, finish: @Sendable () -> Void) {
    let (engine, host, _, job, finish) = try await busy(policy, granting: granted) {
        try await $0.export(to: URL(filePath: "/tmp/card.mp4"))
    }
    return (engine, host, job, finish)
}

/// A busy engine's job started through `door`, `engine.export` unless a test names another, and said held
/// by a task of the system on the main actor on the line after the door answers, with no suspension
/// between, as an app says it.
@MainActor
private func held(
    granting granted: Bool = true,
    through door: @MainActor (EffectsEngine) async throws -> ExportJob = {
        try await $0.export(to: URL(filePath: "/tmp/card.mp4"))
    }
) async throws -> (
    engine: EffectsEngine, host: FakeHost, fake: FakeEngine, job: ExportJob, finish: @Sendable () -> Void
) {
    let started = try await busy(granting: granted, via: door)
    started.engine.background.systemHeld(started.job)
    return started
}

/// Holds the main thread until `job` has answered, and a fifth of a second more, which gives the
/// controller's own wait for the job's end its time to come back to the main actor: that step then waits
/// there, queued, behind whatever the test does next, as when the system's word comes while the main actor
/// is busy.
@MainActor
private func holdingTheMainThread(until job: ExportJob) {
    let answered = DispatchSemaphore(value: 0)
    Task.detached {
        _ = try? await job.resultJSON
        answered.signal()
    }
    answered.wait()
    Thread.sleep(forTimeInterval: 0.2)
}

@Suite @MainActor struct BackgroundExportTests {
    @Test func anExportRunsUnderABackgroundTaskThatEndsWithIt() async throws {
        let (_, host, job, finish) = try await running()
        #expect(host.begun == [1], "the task began as the export did, in the foreground")
        #expect(host.ended.isEmpty)
        finish()
        _ = try await job.result
        #expect(await eventually { host.ended == [1] })
    }

    @Test func aRenderOfATemplateRunsUnderOneToo() async throws {
        let fake = FakeEngine()
        let (engine, host, _) = controlled(over: fake)
        let job = try await engine.templates.render(
            URL(filePath: "/tmp/card.ectemplate"), to: URL(filePath: "/tmp/card.mp4"))
        _ = try await job.result
        #expect(host.begun == [1])
        #expect(await eventually { host.ended == [1] })
    }

    /// An export handed to the controller again keeps the one task it holds: the system stops an app
    /// whose task is never ended, and a second task begun for the job would leave its first unended.
    @Test func anExportHandedOverAgainHoldsOneTask() async throws {
        let (engine, host, job, finish) = try await running()
        engine.background.protect(job)
        #expect(host.begun == [1])
        finish()
        _ = try await job.result
        #expect(await eventually { host.ended == host.begun })
    }

    /// The controller watches a job's end through its text, which it never reads as a value: an export the
    /// engine refuses, and one whose answer is not JSON, which only a read as a value would refuse, both
    /// end the task all the same.
    @Test func anExportTheEngineRefusesEndsItsTask() async throws {
        let refusal = CraftError.InvalidParams(detail: "the engine's refusal")
        let fake = FakeEngine()
        fake.answer = { _, _ in throw refusal }
        let (engine, host, _) = controlled(over: fake)
        let job = try await engine.export(to: URL(filePath: "/tmp/card.mp4"))
        await #expect(throws: refusal) { try await job.resultJSON }
        #expect(await eventually { host.ended == [1] })
    }

    @Test func anExportWhoseAnswerIsNotJSONEndsItsTask() async throws {
        let fake = FakeEngine()
        fake.answer = { _, _ in "{" }
        let (engine, host, _) = controlled(over: fake)
        let job = try await engine.export(to: URL(filePath: "/tmp/card.mp4"))
        #expect(try await job.resultJSON == "{")
        #expect(await eventually { host.ended == [1] })
    }

    @Test func aGpuKeptThroughTheBackgroundStillRunsItsExportsUnderATask() async throws {
        let (_, host, job, finish) = try await running(.keepGpu)
        #expect(host.begun == [1])
        finish()
        _ = try await job.result
    }

    @Test func theSystemAboutToStopTheAppCancelsTheExport() async throws {
        let (_, host, job, finish) = try await running()
        #expect(!job.isCancelled)
        host.expire(1)
        #expect(job.isCancelled, "the engine is told to stop before the app is suspended")
        #expect(host.ended.isEmpty, "the task ends with the export, not before it has stopped")
        finish()
        _ = try? await job.result
        #expect(await eventually { host.ended == [1] })
    }

    @Test func anExportTheSystemGrantedNoTimeIsCancelledOnEnteringTheBackground() async throws {
        let (_, host, job, finish) = try await running(granting: false)
        #expect(host.begun.isEmpty)
        #expect(!job.isCancelled, "in the foreground nothing is wrong yet")
        host.post(entering)
        #expect(await eventually { job.isCancelled })
        finish()
    }

    @Test func anExportTheSystemGrantsTimeOnEnteringTheBackgroundIsKept() async throws {
        let (_, host, job, finish) = try await running(granting: false)
        host.grant(true)
        host.post(entering)
        #expect(await eventually { host.begun == [1] })
        #expect(!job.isCancelled)
        finish()
        _ = try await job.result
        #expect(await eventually { host.ended == [1] })
    }
}

/// The host of a real app finds the application by Key-Value Coding, which raises an exception for a key
/// that names nothing, and no Swift code can catch one: where there is no application the host grants no task.
@Suite @MainActor struct UIKitHostTests {
    @Test func aKeyTheApplicationClassDoesNotAnswerGrantsNoTask() {
        let host = UIKitHost(applicationKey: "noSuchApplication")
        #expect(host.beginTask(named: "CraftBridge export") {} == nil)
        host.endTask(1)
    }

    /// The key the host reads the application by is the Objective-C name of `UIApplication.shared`, which the
    /// class answers. The package writes it as text, so the compiler checks it here, in a build no app
    /// extension links: a package's test process has no application, so a wrong key would grant no task
    /// there as the right one does, and only this tells them apart.
    @Test func theApplicationIsReadByTheSharedApplicationsOwnName() {
        #expect(UIKitHost.sharedApplicationKey == #keyPath(UIApplication.shared))
        #expect(UIApplication.responds(to: NSSelectorFromString(UIKitHost.sharedApplicationKey)))
        let host = UIKitHost()
        if let task = host.beginTask(named: "CraftBridge export", onExpiry: {}) {
            host.endTask(task)
        }
    }
}

/// The containers of this suite's rigs, removed when the suite ends.
private let engineExportFolders = "engineexport"

/// The two ends the system leaves an export that is running as the app goes to the background, on a real
/// engine: it finishes under its background task, or it is cancelled before the app is suspended.
@Suite(Removing(name: engineExportFolders)) @MainActor struct BackgroundExportOnTheEngineTests {
    /// The export of `rig`'s comp, started through an engine whose host is `host`, once it is rendering.
    private func rendering(_ rig: Rig, under host: FakeHost) async throws -> (engine: EffectsEngine, job: ExportJob) {
        let engine = EffectsEngine(engine: rig.engine, host: host)
        let first = FirstReport()
        let output = rig.output.appending(path: "card.png")
        let job = try await engine.export("Card", to: output, format: .png, progress: first.handler)
        await first.wait(for: job)
        return (engine, job)
    }

    @Test func anExportRunningAsTheAppEntersTheBackgroundFinishesUnderItsTask() async throws {
        let rig = try await Rig(seconds: 2, folders: .isolated(engineExportFolders))
        let host = FakeHost()
        let (engine, job) = try await rendering(rig, under: host)

        host.post(entering)
        #expect(host.begun == [1], "the export holds a task from its start")
        #expect(host.ended.isEmpty)
        let answer = try await job.result
        guard case .object(let fields) = answer, case .array(let rendered) = fields["rendered"] else {
            Issue.record("the export answered \(answer)")
            return
        }
        #expect(!rendered.isEmpty, "it ran to its end")
        #expect(await eventually { host.ended == [1] }, "the task ended with the export")
        await engine.background.settled()
        #expect(engine.background.lastFailure == nil, "the GPU was given up once the export was done")
        try await rig.finish()
    }

    @Test func anExportTheSystemIsAboutToStopIsCancelledAndEndsItsTask() async throws {
        let rig = try await Rig(seconds: 60, folders: .isolated(engineExportFolders))
        let host = FakeHost()
        let (engine, job) = try await rendering(rig, under: host)

        host.post(entering)
        host.expire(1)
        await #expect(throws: CraftError.Cancelled) { try await job.result }
        #expect(await eventually { host.ended == [1] })
        await engine.background.settled()
        try await rig.finish()
    }
}

/// An export the app says a task of the system holds: the engine's own task runs beside the system's and
/// ends at its own time without touching the export, until the app says the hold is gone.
@Suite @MainActor struct HeldExportTests {
    /// What a job held from its first moment shows wherever it was started: the engine took its own task
    /// beside the system's, and that task's expiry ends it as it comes, once, and leaves the job running.
    private func heldFromItsFirstMoment(through door: @MainActor (EffectsEngine) async throws -> ExportJob)
        async throws
    {
        let (_, host, _, job, finish) = try await held(through: door)
        #expect(host.begun == [1], "the door took the engine's own task beside the system's")
        host.expire(1)
        #expect(!job.isCancelled, "the engine's time running out does not end an export the system holds")
        #expect(host.ended == [1], "the task whose time ran out is ended as its expiry comes")
        finish()
        _ = try await job.result
        #expect(!job.isCancelled, "and the export answers its own end")
    }

    @Test func theExportDoorStartsAJobHeldFromItsFirstMoment() async throws {
        try await heldFromItsFirstMoment { try await $0.export(to: URL(filePath: "/tmp/card.mp4")) }
    }

    @Test func theTemplateRenderDoorStartsAJobHeldFromItsFirstMoment() async throws {
        try await heldFromItsFirstMoment {
            try await $0.templates.render(URL(filePath: "/tmp/card.ectemplate"), to: URL(filePath: "/tmp/card.mp4"))
        }
    }

    @Test func theJobDoorStartsAJobHeldFromItsFirstMoment() async throws {
        try await heldFromItsFirstMoment { try await $0.job("export", .object(["output": .string("/tmp/card.mp4")])) }
    }

    @Test func theJobJSONDoorStartsAJobHeldFromItsFirstMoment() async throws {
        try await heldFromItsFirstMoment { try await $0.jobJSON("export", params: #"{"output": "/tmp/card.mp4"}"#) }
    }

    @Test func enteringTheBackgroundWithNoTaskGrantedLeavesAHeldExportRunning() async throws {
        let (_, host, fake, job, finish) = try await held(granting: false)
        #expect(host.begun.isEmpty, "the system granted the engine no task of its own")
        host.post(entering)
        // The entry sees to the exports before it asks the engine to give its GPU up, so the hand-over asked
        // says the exports have been seen to.
        #expect(await eventually { await fake.asked.all.map(\.method).contains("suspendGpu") })
        #expect(!job.isCancelled, "the system will not stop an app it holds: entering the background cancels nothing")
        #expect(host.begun.isEmpty, "and no time of the engine's is asked for a held export")
        finish()
        _ = try await job.result
    }

    /// The system's expiry can come while the job's end waits its turn on the main actor: the task ends as
    /// its expiry comes, and the job's end, which comes second, finds it ended and ends nothing.
    @Test func anExpiryMeetingTheExportsEndEndsItsTaskOnce() async throws {
        let (engine, host, _, job, finish) = try await held()
        finish()
        holdingTheMainThread(until: job)
        host.expire(1)
        #expect(host.ended == [1], "the task ends as its expiry comes")
        // The test's own turn comes after what was queued on the main actor before it: the job's end.
        await Task.yield()
        #expect(host.ended == [1], "and the job's end, queued before the expiry came, does not end it again")
        // Taking the word back asks a task at once for a running job that holds none, and nothing for a job
        // that has ended: none asked here shows the job's end had run before the check above.
        engine.background.systemHeldNoLonger(job)
        #expect(host.begun == [1], "the job's end had come by the check above, so that check saw it")
    }

    /// The word taken back once the engine's own task has run out, as when the system's task expires after
    /// it: a new task of the engine's is asked at once, and that one's expiry cancels the export.
    @Test func aHeldExportSaidHeldNoLongerAfterItsTaskRanOutIsGivenANewOne() async throws {
        let (engine, host, _, job, finish) = try await held()
        host.expire(1)
        engine.background.systemHeldNoLonger(job)
        #expect(host.begun == [1, 2], "the word going back asks a task of the engine's at once")
        #expect(!job.isCancelled)
        host.expire(2)
        #expect(job.isCancelled, "and that task's expiry cancels the export, as a never-held export's")
        #expect(host.ended == [1], "the task it is cancelled under ends with it, not before it has stopped")
        finish()
        _ = try? await job.result
        #expect(await eventually { host.ended == [1, 2] }, "the task it was cancelled under ends with it")
    }

    @Test func aHeldExportSaidHeldNoLongerAfterItsTaskRanOutIsCancelledWhenTheSystemGrantsNone() async throws {
        let (engine, host, _, job, finish) = try await held()
        host.expire(1)
        host.grant(false)
        engine.background.systemHeldNoLonger(job)
        #expect(host.begun == [1], "no task can be had: none was begun")
        #expect(job.isCancelled, "and the export ends as one the system grants no time for")
        finish()
        _ = try? await job.result
    }

    @Test func aHeldExportSaidHeldNoLongerKeepsTheTaskItStillHoldsAsItsOwn() async throws {
        let (engine, host, _, job, finish) = try await held()
        engine.background.systemHeldNoLonger(job)
        #expect(host.begun == [1], "the live task becomes its own: no second one is asked")
        host.expire(1)
        #expect(job.isCancelled, "and that task's expiry cancels the export, as it does a never-held export's")
        #expect(host.ended.isEmpty, "the task ends with the export, not before it has stopped")
        finish()
        _ = try? await job.result
        #expect(await eventually { host.ended == [1] })
    }
}
