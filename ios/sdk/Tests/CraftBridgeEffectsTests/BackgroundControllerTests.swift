// What an engine does when the app leaves the foreground: its GPU, and an export that is running.

import CraftBridge
import CraftBridgeEffects
import CraftBridgeFFI
import Foundation
import Testing
import UIKit
import os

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

/// An engine over a fake whose preview target attaches as the engine would, into its own slot and into a slot of
/// its own, refused for want of a device once the GPU is given up, listening to `host`'s notifications under the
/// default policy, and the host. A slot attach is recorded as `attachSlot`.
@MainActor
private func previewing(on host: FakeHost = FakeHost()) -> (engine: EffectsEngine, host: FakeHost, fake: FakeEngine) {
    let fake = FakeEngine()
    let target = PreviewTarget(
        engine: fake,
        attaching: { _, _ in
            try fake.previewsOnADevice()
            fake.holdsPreview = true
        },
        attachingSlot: { _, _ in
            try fake.previewsOnADevice()
            await fake.asked.record("attachSlot", .null)
            return FakeClaim(PreviewHandle(engine: 1, slot: 1))
        })
    return (EffectsEngine(engine: fake, host: host, previewTarget: target), host, fake)
}

/// ``previewing(on:)``'s engine, host and fake with a slot of its own, and the present into it that the fake holds, as
/// the engine holds one behind a long job, until `release` is finished.
@available(iOS 26.0, *)
@MainActor
private func previewingBehindAJob() async throws -> (
    engine: EffectsEngine, host: FakeHost, fake: FakeEngine, slot: PreviewSlot, present: Task<Presented, any Error>,
    release: AsyncStream<Void>.Continuation
) {
    let (engine, host, fake) = previewing()
    let slot = try await engine.attachPreviewSlot(CAMetalLayer())
    let (held, release) = AsyncStream<Void>.makeStream()
    fake.presentedAnswer = {
        for await _ in held {}
        return .shown
    }
    let present = Task.immediate { try await engine.previewShown(into: slot) }
    #expect(await eventually { await fake.asked.all.map(\.method) == ["attachSlot", "present_into"] })
    return (engine, host, fake, slot, present, release)
}

/// What a test attaches into a slot of its own: a layer, or a pixel buffer.
enum SlotObject: Sendable, CaseIterable {
    case layer, buffer

    /// Attaches a new layer or buffer into a slot of its own through `engine`, when there is one.
    @MainActor
    func attach(through engine: EffectsEngine?) async throws -> PreviewSlot? {
        switch self {
        case .layer: try await engine?.attachPreviewSlot(CAMetalLayer())
        case .buffer: try await engine?.attachPreviewSlot(try pixelBuffer(width: 4, height: 4))
        }
    }
}

/// A flag set once, from any thread: whether it was taken already.
private final class Once: Sendable {
    private let state = OSAllocatedUnfairLock(initialState: false)

    var taken: Bool { state.withLock { $0 } }

    /// Takes the flag, answering whether this call was the first.
    func take() -> Bool {
        state.withLock { taken in
            let first = !taken
            taken = true
            return first
        }
    }
}

/// What the app's own observer of the return starts, and the engine it starts it on.
@MainActor
private final class Redraw {
    var engine: EffectsEngine?
    var shown: Task<Presented, any Error>?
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
        #expect(fake.retired == 0, "the engine was told to use the GPU it keeps no more")
    }

    /// The engine is told to use its GPU no more before the system's callback returns: nothing the controller starts on
    /// the main actor runs between the notification and the look at the stand-in, which wait for nothing. It is told
    /// once each time the app leaves, and not as it returns.
    @Test func theEngineIsToldToUseItsGpuNoMoreBeforeTheCallbackReturns() async throws {
        let (engine, host, fake) = previewing()
        for leave in 1...2 {
            host.post(entering)
            #expect(fake.retired == leave, "the callback returned before the engine was told")
            host.post(returning)
            #expect(fake.retired == leave, "the engine was told to use no GPU as the app returned")
        }
        await engine.background.settled()
        #expect(engine.background.lastFailure == nil)
    }

    /// The word is said in the same step that takes the leave's places, under the lock a return's callback waits for:
    /// one said after that step could reach the engine once the return has asked for the GPU again, and leave an app in
    /// front without it.
    @Test func theWordIsOutBeforeAnotherCallbackCanTakeItsPlaces() async throws {
        let (engine, host, fake) = previewing()
        let heard = OSAllocatedUnfairLock<[Int]>(initialState: [])
        engine.background.reservationCheckpoint.withLock {
            $0 = { stage in
                if stage == .betweenLines { heard.withLock { $0.append(fake.retired) } }
            }
        }
        host.post(entering)
        host.post(returning)
        await engine.background.settled()
        #expect(heard.withLock { $0 } == [1, 1])
        #expect(fake.hasDevice, "the app is in front without a GPU")
    }

    @Test func aHandOverTheEngineRefusesIsKeptForTheApp() async throws {
        let fake = FakeEngine()
        fake.gpuRefusal = CraftError.Internal(detail: "the engine is closed")
        let (engine, host, _) = controlled(over: fake)
        host.post(entering)
        #expect(await eventually { engine.background.lastFailure != nil })
        #expect(engine.background.lastFailure as? CraftError == CraftError.Internal(detail: "the engine is closed"))
    }

    /// A preview the app starts the moment it hears it is back in the foreground — from its own observer of the
    /// return, heard before the controller's, in a task that runs at once up to its first wait — waits for the GPU
    /// the controller asks back, and is shown: the controller's resume took its place in the preview target's turn
    /// in the notification's own callback, before the preview reached that turn. The engine is asked once. The
    /// stand-in's resume gives way before it answers, so a preview not held behind it would find no device.
    @available(iOS 26.0, *)
    @Test func aPreviewStartedAsTheAppHearsItsReturnWaitsForTheGpuAndIsShown() async throws {
        let (host, redraw) = (FakeHost(), Redraw())
        let token = host.notifications.addObserver(forName: returning, object: nil, queue: nil) { _ in
            MainActor.assumeIsolated {
                guard let engine = redraw.engine else { return }
                redraw.shown = Task.immediate { try await engine.previewShown(into: CAMetalLayer()) }
            }
        }
        defer { host.notifications.removeObserver(token) }
        let (engine, _, fake) = previewing(on: host)
        redraw.engine = engine
        host.post(entering)
        #expect(await eventually { await fake.asked.all.map(\.method) == ["suspendGpu"] })
        await engine.background.settled()
        fake.resuming = { for _ in 0..<200 { await Task.yield() } }
        host.post(returning)
        let shown = try await redraw.shown?.value
        await engine.background.settled()
        #expect(shown == .shown)
        #expect(engine.background.lastFailure == nil)
        #expect(await fake.asked.all.map(\.method) == ["suspendGpu", "resumeGpu", "present_shown"])
    }

    /// A layer's and a buffer's slot attached the moment the app is heard back in the foreground wait for the GPU the
    /// controller asks back, and are attached on it: the controller's resume took its place in the preview target's
    /// turn in the notification's own callback, and each attach, started at once after it in a task that runs up to
    /// its first wait, took its place behind. The stand-in's resume is held until both attaches have been asked, so
    /// an attach not held behind it meets no device and is refused before the resume is let go.
    @available(iOS 26.0, *)
    @Test func aSlotAttachedAsTheAppReturnsWaitsForTheGpuAndIsAttachedOnIt() async throws {
        let (engine, host, fake) = previewing()
        host.post(entering)
        await engine.background.settled()
        try #require(!fake.hasDevice, "the GPU was given up for the background")
        let (held, release) = AsyncStream<Void>.makeStream()
        fake.resuming = { for await _ in held {} }
        host.post(returning)
        let buffer = try pixelBuffer(width: 4, height: 4)
        let attached = [
            Task.immediate { try await engine.attachPreviewSlot(CAMetalLayer()) },
            Task.immediate { try await engine.attachPreviewSlot(buffer) },
        ]
        release.finish()
        var slots: [PreviewSlot] = []
        for attach in attached { slots.append(try await attach.value) }
        await engine.background.settled()
        #expect(engine.background.lastFailure == nil)
        #expect(await fake.asked.all.map(\.method) == ["suspendGpu", "resumeGpu", "attachSlot", "attachSlot"])
        withExtendedLifetime(slots) {}
    }

    /// A slot attached while the app is away, with the GPU given up and no resume asked for, is refused for want of
    /// a device, as the engine refuses it, and attaches nothing.
    @Test func aSlotAttachedWhileTheAppIsAwayIsRefusedForWantOfADevice() async throws {
        let (engine, host, fake) = previewing()
        host.post(entering)
        await engine.background.settled()
        let refused = await #expect(throws: CraftError.self) { _ = try await engine.attachPreviewSlot(CAMetalLayer()) }
        #expect(refused?.gpuRefusal == .noDevice)
        #expect(await fake.asked.all.map(\.method) == ["suspendGpu"])
    }

    /// A slot's present made the moment the app is heard to leave, through the slot or through the effects engine,
    /// waits for the GPU's suspension, which took its place in the preview target's turn in the notification's own
    /// callback, and is refused for want of a device, never drawn on the GPU about to go. The stand-in's suspension is
    /// held once it has reached the engine, and let go only then. Each present is started at once after the
    /// notification, in a task that runs up to its first wait, so a present not held behind the suspension is sent to
    /// the stand-in before the controller's task has even begun, and is drawn there on the device it still has.
    @available(iOS 26.0, *)
    @Test func aSlotPresentMadeAsTheAppLeavesWaitsForTheSuspensionAndIsRefused() async throws {
        let (engine, host, fake) = previewing()
        let slot = try await engine.attachPreviewSlot(CAMetalLayer())
        let (reached, reaching) = AsyncStream<Void>.makeStream()
        let (held, release) = AsyncStream<Void>.makeStream()
        fake.suspending = {
            reaching.yield()
            for await _ in held {}
        }
        host.post(entering)
        let presents = [
            Task.immediate { try await slot.presentShown(params: "{}") },
            Task.immediate { try await engine.previewShown(into: slot) },
        ]
        for await _ in reached { break }
        release.finish()
        for present in presents {
            let refused = await #expect(throws: CraftError.self) { try await present.value }
            #expect(refused?.gpuRefusal == .noDevice)
        }
        await engine.background.settled()
        #expect(await fake.asked.all.map(\.method) == ["attachSlot", "suspendGpu"])
        withExtendedLifetime(slot) {}
    }

    /// The GPU's suspension passes a slot's present that the engine holds behind a long job, so it reaches an export
    /// that still waits for its GPU before that export begins. A present asked for before the app left whose turn had
    /// not come by then is refused for want of a device, and the resume waits for both. The stand-in holds the first
    /// present until the GPU is given up; one that held the suspension too would be let go by the test's own bound.
    @available(iOS 26.0, *)
    @Test func aSuspensionPassesTheSlotPresentsThatWaitBehindAJob() async throws {
        let (engine, host, fake, slot, first, release) = try await previewingBehindAJob()
        let second = Task.immediate { try await engine.previewShown(into: slot) }
        host.post(entering)
        host.post(returning)
        #expect(await eventually { !fake.hasDevice }, "the suspension waited for the present")
        #expect(await fake.asked.all.map(\.method) == ["attachSlot", "present_into", "suspendGpu"])
        release.finish()
        #expect(try await first.value == .shown)
        let refused = await #expect(throws: CraftError.self) { try await second.value }
        #expect(refused?.gpuRefusal == .noDevice)
        await engine.background.settled()
        #expect(engine.background.lastFailure == nil)
        #expect(await fake.asked.all.map(\.method) == ["attachSlot", "present_into", "suspendGpu", "resumeGpu"])
        withExtendedLifetime(slot) {}
    }

    /// An app that leaves again while its return still waits for a step behind a long job gives its GPU up at once, so
    /// an export that waits for the GPU does not take it in the background; and the return, whose turn comes with the
    /// app away, asks for none and says nothing of how the suspension went. The first return has no leave before it, as
    /// an app started in the background hears it.
    @available(iOS 26.0, *)
    @Test(arguments: [[returning, entering], [entering, returning, entering]], [false, true])
    func aSuspensionPassesAReturnThatWaitsBehindAJob(_ heard: [Notification.Name], refused: Bool) async throws {
        let (engine, host, fake, slot, first, release) = try await previewingBehindAJob()
        let refusal = refused ? CraftError.Internal(detail: "the engine is closed") : nil
        fake.gpuRefusal = refusal
        heard.forEach(host.post)
        let asked = ["attachSlot", "present_into"] + heard.filter { $0 == entering }.map { _ in "suspendGpu" }
        #expect(
            await eventually { await fake.asked.all.map(\.method) == asked }, "the suspension waited for the return")
        release.finish()
        #expect(try await first.value == .shown)
        await engine.background.settled()
        #expect(engine.background.lastFailure as? CraftError == refusal)
        #expect(await fake.asked.all.map(\.method) == asked, "the GPU was asked for with the app away")
        withExtendedLifetime(slot) {}
    }

    /// How the last hand-over went stands when an older one answers after it: a suspension passes one that the engine
    /// holds, and the failure the older one then ends in says nothing of it.
    @Test func anOlderSuspensionThatFailsLateLeavesTheLastOnesWord() async throws {
        let (engine, host, fake) = previewing()
        let (held, release) = AsyncStream<Void>.makeStream()
        fake.suspending = { for await _ in held {} }
        host.post(entering)
        #expect(await eventually { await fake.asked.all.map(\.method) == ["suspendGpu"] })
        fake.suspending = {}
        host.post(returning)
        host.post(entering)
        #expect(await eventually { !fake.hasDevice }, "the last suspension waited for the first")
        fake.gpuRefusal = CraftError.Internal(detail: "the engine is closed")
        release.finish()
        await engine.background.settled()
        #expect(engine.background.lastFailure == nil)
    }

    /// An app that leaves while the engine has yet to answer its return ends without a GPU, whichever of the two calls
    /// the engine takes first. The stand-in takes the suspension first.
    @Test func anAppThatLeavesWhileTheEngineAnswersItsReturnEndsWithoutAGpu() async throws {
        let (engine, host, fake) = previewing()
        let (held, release) = AsyncStream<Void>.makeStream()
        fake.resuming = { for await _ in held {} }
        host.post(returning)
        #expect(await eventually { await fake.asked.all.map(\.method) == ["resumeGpu"] })
        host.post(entering)
        #expect(await eventually { !fake.hasDevice }, "the suspension waited for the return")
        release.finish()
        await engine.background.settled()
        #expect(!fake.hasDevice, "the app is away with a GPU")
        #expect(fake.retired == 2, "the GPU the late resume brought may be drawn on until the suspension's turn comes")
        #expect(engine.background.lastFailure == nil)
    }

    /// A slot attached through the effects engine keeps the engine's background policy alive: with the effects engine
    /// let go and only the slot kept, the controller still hears the app leave and gives the GPU up, and a present into
    /// the slot made then is refused for want of a device, nothing drawn.
    @Test(arguments: SlotObject.allCases)
    func aSlotKeepsItsEnginesBackgroundPolicyOnceTheEngineIsLetGo(_ object: SlotObject) async throws {
        var engine: EffectsEngine?
        let host: FakeHost
        let fake: FakeEngine
        (engine, host, fake) = previewing()
        let slot = try #require(try await object.attach(through: engine))
        weak var controller = engine?.background
        engine = nil
        try #require(controller != nil, "the controller went with the effects engine, the slot still drawing")
        host.post(entering)
        await controller?.settled()
        let refused = await #expect(throws: CraftError.self) { try await slot.presentShown(params: "{}") }
        #expect(refused?.gpuRefusal == .noDevice)
        #expect(await fake.asked.all.map(\.method) == ["attachSlot", "suspendGpu"])
        withExtendedLifetime(slot) {}
    }

    /// A slot keeps its engine's policy alive and no longer: once the app lets go of the slot and the effects engine,
    /// the controller and the engine handle are freed, so a slot and the controller hold no cycle.
    @Test func aSlotAndItsEngineLetGoFreeTheControllerAndTheEngineHandle() async throws {
        weak var controller: BackgroundController?
        weak var handle: FakeEngine?
        do {
            let (engine, _, fake) = previewing()
            let slot = try await engine.attachPreviewSlot(CAMetalLayer())
            (controller, handle) = (engine.background, fake)
            withExtendedLifetime((engine, slot)) {}
        }
        #expect(await eventually { controller == nil && handle == nil }, "a slot let go keeps its controller or engine")
    }

    /// A preview made the moment the app is heard to leave waits for the GPU's suspension, which took its place in
    /// the notification's own callback, and is refused for want of a device, never drawn on the GPU about to go;
    /// nothing asks for the GPU back while the app is away.
    @Test func aPreviewMadeAsTheAppLeavesWaitsForTheSuspensionAndIsRefused() async throws {
        let (engine, host, fake) = previewing()
        host.post(entering)
        let refused = await #expect(throws: CraftError.self) { try await engine.previewShown(into: CAMetalLayer()) }
        await engine.background.settled()
        #expect(refused?.gpuRefusal == .noDevice)
        #expect(await fake.asked.all.map(\.method) == ["suspendGpu"])
    }

    /// A preview that does not wait, made as the app returns while a long job holds up the resume, is answered busy
    /// at the job's beat, the resume still held, rather than held behind it. Only the test lets the stand-in's resume
    /// go, once the preview has answered, so the device is still away when the answer is read however slowly the
    /// machine runs. A preview held behind the resume holds the test to its time limit instead, whose cancellation
    /// lets the resume go so that the test ends, failing by name.
    @Test(.timeLimit(.minutes(5))) func aPreviewThatDoesNotWaitIsAnsweredBusyBehindAResumeAJobHoldsUp() async throws {
        let (engine, host, fake) = previewing()
        host.post(entering)
        #expect(await eventually { await fake.asked.all.map(\.method) == ["suspendGpu"] })
        await engine.background.settled()
        let (held, release) = AsyncStream<Void>.makeStream()
        fake.resuming = { for await _ in held {} }
        let busyNow = CraftError.Busy(detail: "an export is running")
        fake.busy = busyNow
        host.post(returning)
        await withTaskCancellationHandler {
            await #expect(throws: busyNow) { try await engine.preview(into: CAMetalLayer(), turn: .unlessBusy) }
        } onCancel: {
            release.finish()
        }
        #expect(!fake.hasDevice, "the preview was held until the resume ended")
        release.finish()
        await engine.background.settled()
    }

    /// A place taken in line and never used holds no step behind it: the step behind it runs, where a place held
    /// for ever would leave a step that does not wait refused as busy.
    @Test func aPlaceTakenAndNeverUsedHoldsNoStepBehindIt() async throws {
        let (turns, fake) = (Turns(), FakeEngine())
        fake.busy = CraftError.Busy(detail: "held")
        _ = turns.reserve()
        #expect(try await turns.attempt(on: .unlessBusy, of: fake) { true })
    }

    /// Two notifications whose callbacks run at once on two threads each say whether the app left or returned and take
    /// a hand-over's two places as one step, so the last word is the last in the target's turn. The first callback, the
    /// leave's, is held between its two reservations, and the return's is let in. A return that got in there would take
    /// its place in the turn ahead of the leave's, and the app would be in the foreground with its GPU given up; the
    /// first is let go only once the second has taken both, so that order is the one taken.
    /// With the pair taken as one step the second cannot get in, and the first is let go at the end of a
    /// two-second hold instead. The verdict is the order the checkpoint heard the stages in: the second's either
    /// come between the first's two or after both. No delay can make a pair taken as one step fail, and a second
    /// that can get in is caught whenever it takes its two places within the first's hold. After the two
    /// hand-overs a preview is shown.
    @Test func twoCallbacksAtOnceTakeBothLinesInOneOrder() async throws {
        let (engine, host, fake) = previewing()
        let (firstHeld, secondTookBoth) = (DispatchSemaphore(value: 0), DispatchSemaphore(value: 0))
        let heard = OSAllocatedUnfairLock<[BackgroundController.ReservationStage]>(initialState: [])
        engine.background.reservationCheckpoint.withLock {
            $0 = { stage in
                let first = heard.withLock { stages in
                    stages.append(stage)
                    return stages == [.betweenLines]
                }
                if first {
                    firstHeld.signal()
                    _ = secondTookBoth.wait(timeout: .now() + .seconds(2))
                } else if stage == .afterBoth {
                    secondTookBoth.signal()
                }
            }
        }
        // Sendable, so that the main actor these tests run on is not assumed where the posting threads run them.
        await withCheckedContinuation { posted in
            let both = DispatchGroup()
            DispatchQueue.global().async(group: both) { @Sendable in host.post(entering) }
            DispatchQueue.global().async(group: both) { @Sendable in
                // Bounded, so that a first callback that never reaches its checkpoint fails the test below by name
                // rather than holding it: the return is posted either way.
                _ = firstHeld.wait(timeout: .now() + .seconds(5))
                host.post(returning)
            }
            both.notify(queue: .global()) { @Sendable in posted.resume() }
        }
        #expect(
            heard.withLock { $0 } == [.betweenLines, .afterBoth, .betweenLines, .afterBoth],
            "the two callbacks did not each take both places in turn")
        let ended = Once()
        Task { @MainActor in
            await engine.background.settled()
            _ = ended.take()
        }
        try #require(await eventually { ended.taken }, "the two hand-overs never ended")
        #expect(try await engine.previewShown(into: CAMetalLayer()) == .shown)
        #expect(await fake.asked.all.map(\.method) == ["suspendGpu", "resumeGpu", "present_shown"])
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
    /// What the word said on the line after the door answers shows wherever it was said: the engine took
    /// its own task beside the system's, and that task's expiry ends it as it comes, once, and leaves
    /// the job running. From the line the word stands on, not before it: `heldFromItsFirstMoment` below
    /// is what a job held before anything can see it shows.
    private func heldByTheWordAfter(through door: @MainActor (EffectsEngine) async throws -> ExportJob)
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

    @Test func theWordAfterTheExportDoorSurvivesTheEngineTaskExpiry() async throws {
        try await heldByTheWordAfter { try await $0.export(to: URL(filePath: "/tmp/card.mp4")) }
    }

    @Test func theWordAfterTheTemplateRenderDoorSurvivesTheEngineTaskExpiry() async throws {
        try await heldByTheWordAfter {
            try await $0.templates.render(URL(filePath: "/tmp/card.ectemplate"), to: URL(filePath: "/tmp/card.mp4"))
        }
    }

    @Test func theWordAfterTheJobDoorSurvivesTheEngineTaskExpiry() async throws {
        try await heldByTheWordAfter { try await $0.job("export", .object(["output": .string("/tmp/card.mp4")])) }
    }

    @Test func theWordAfterTheJobJSONDoorSurvivesTheEngineTaskExpiry() async throws {
        try await heldByTheWordAfter { try await $0.jobJSON("export", params: #"{"output": "/tmp/card.mp4"}"#) }
    }

    /// What a job started by a held door shows wherever it was started: the system granted the engine no
    /// task of its own, so an export not yet held would be cancelled by the app entering the background;
    /// this job stands, because the word reached the controller in the very step that took the job in,
    /// before anything could find it unprotected.
    private func heldFromItsFirstMoment(through door: @MainActor (EffectsEngine) async throws -> ExportJob)
        async throws
    {
        let (_, host, fake, job, finish) = try await busy(granting: false, via: door)
        #expect(host.begun.isEmpty, "the system granted the engine no task of its own")
        host.post(entering)
        #expect(await eventually { await fake.asked.all.map(\.method).contains("suspendGpu") })
        #expect(!job.isCancelled, "the entry passed the job by: it has been held since it was recorded")
        finish()
        _ = try await job.result
        #expect(!job.isCancelled, "and the export answers its own end")
    }

    @Test func theExportHeldDoorStartsAJobHeldFromItsFirstMoment() async throws {
        try await heldFromItsFirstMoment { try await $0.exportHeld(to: URL(filePath: "/tmp/card.mp4")) }
    }

    @Test func theTemplateRenderHeldDoorStartsAJobHeldFromItsFirstMoment() async throws {
        try await heldFromItsFirstMoment {
            try await $0.templates.renderHeld(
                URL(filePath: "/tmp/card.ectemplate"), to: URL(filePath: "/tmp/card.mp4"))
        }
    }

    @Test func theJobHeldDoorStartsAJobHeldFromItsFirstMoment() async throws {
        try await heldFromItsFirstMoment {
            try await $0.jobHeld("export", .object(["output": .string("/tmp/card.mp4")]))
        }
    }

    @Test func theJobJSONHeldDoorStartsAJobHeldFromItsFirstMoment() async throws {
        try await heldFromItsFirstMoment {
            try await $0.jobJSONHeld("export", params: #"{"output": "/tmp/card.mp4"}"#)
        }
    }

    /// A job the held door starts takes the engine's own task beside the system's, as one held after the
    /// door answers does: that task's expiry ends it, once, and leaves the held job running.
    @Test func theHeldDoorsJobEndsOnlyItsEngineTaskAtTheExpiry() async throws {
        let (_, host, _, job, finish) = try await busy {
            try await $0.exportHeld(to: URL(filePath: "/tmp/card.mp4"))
        }
        #expect(host.begun == [1], "the held door still takes the engine's own task beside the system's")
        host.expire(1)
        #expect(
            !job.isCancelled, "the engine's time running out does not end a job held from its first moment")
        #expect(host.ended == [1], "the task whose time ran out is ended as its expiry comes")
        finish()
        _ = try await job.result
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

    /// The word said after the door answers holds the job only from the line it is said on. Where the
    /// system granted the engine no task of its own, an app entering the background while that line is
    /// still behind the main actor's queue sees to the job unprotected and cancels it, and the word
    /// cannot undo the cancel. The held doors below start a job that nothing can find unprotected;
    /// this test proves the gap this word leaves, on the door as it stands.
    @Test func aHoldSaidAfterTheDoorAnswersMissesAnEntryThatCameInBetween() async throws {
        let (engine, host, fake, job, finish) = try await busy(granting: false) {
            try await $0.export(to: URL(filePath: "/tmp/card.mp4"))
        }
        #expect(host.begun.isEmpty, "the system granted the engine no task of its own")
        #expect(!job.isCancelled, "in the foreground nothing is wrong yet")
        host.post(entering)
        // The entry's step on the main actor was queued before the hold line ran, as an entry delivered
        // while the door's answer is still on its way is: yielding lets it come first, which is the gap.
        await Task.yield()
        #expect(await eventually { await fake.asked.all.map(\.method).contains("suspendGpu") })
        #expect(job.isCancelled, "the entry saw to the job the word had not yet covered: it held nothing")
        engine.background.systemHeld(job)
        #expect(job.isCancelled, "and the word after says no hold on a cancelled job: the cancel stands")
        finish()
        _ = try? await job.result
    }

    /// The system's expiry and the export's end can meet in either order: the one that comes second finds
    /// the task ended and ends nothing, and the host records the one end either way. The test waits on
    /// what the stand-in host records — the end of the task, and the asking of a new one — so it owns no
    /// timing: a queued step on the main actor runs before the next look at a record it would change,
    /// and nothing is guessed about the order of two steps that race.
    @Test func anExpiryMeetingTheExportsEndEndsItsTaskOnce() async throws {
        // The export's end first: the controller ends the held task as it notes the end, and the stand-in
        // host's record of that end is the point after that handling. The word taken back then, and the
        // expiry meeting the ended export after it, find nothing to end and ask nothing.
        let (engine, host, _, job, finish) = try await held()
        finish()
        #expect(await eventually { host.ended == [1] }, "the export's end ends its held task, once")
        host.expire(1)
        #expect(
            host.ended == [1],
            "an expiry meeting the ended export ends nothing: UIKit calls no handler for a task that has ended"
        )
        engine.background.systemHeldNoLonger(job)
        #expect(host.begun == [1], "and a job that has ended is asked for no new task, word back or not")
        // The expiry first: as the test holds the main actor between the two, its order is not a race. The
        // expiry ends the task as it comes; the job's end, which follows, finds it ended and ends nothing
        // — the same claim the two tests of the word taken back after a task ran out hold turn by turn,
        // where the step the end queues must have run before the next record is read.
        let (_, host2, _, job2, finish2) = try await held()
        finish2()
        host2.expire(1)
        #expect(host2.ended == [1], "the expiry that comes first ends the task as it comes")
        _ = try await job2.result
        #expect(!job2.isCancelled, "and the export it was held under answers its own end")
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
