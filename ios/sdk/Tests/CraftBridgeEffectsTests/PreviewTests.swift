// A preview into the app's `CAMetalLayer`, on the simulator's real Metal device: the layer attaches, draws,
// and attaches again once the GPU the app gave up for the background is back.

import CraftBridge
import CraftBridgeEffects
import CraftBridgeFFI
import Foundation
import QuartzCore
import Testing
import UIKit
import os

/// What a present answers once the layer's size is not the one its surface was configured for: Metal never
/// says so itself, so reading it is the only proof the frame went through a surface made from this layer.
private let outdated = CraftError.Gpu(
    detail: "the preview surface changed size or format; it is configured again, so the next frame draws")
private let noSurface = CraftError.Gpu(detail: "no surface")
/// What a present answers once the GPU is given up: the device goes first, and the surface with it.
private let noDevice = CraftError.Gpu(detail: "there is no device to preview on")
/// What the engine answers a preview call that does not wait, made while an export runs.
private let busyExporting = CraftError.Busy(
    detail: "the engine is running `export`, and this call asked not to wait behind it")
/// What the stand-in engine answers an attach of a layer or buffer it cannot take, as the boundary refuses one.
private let cannotTake = CraftError.InvalidParams(detail: "the stand-in refuses this attach")

/// A refusal an attach meets, and whether the attach it refused ran: one refused as busy, or for a layer or buffer
/// the boundary cannot take, ran nothing, and any other came from an attach the engine ran, or from an engine whose
/// state cannot be known.
struct Refusal: Sendable {
    let error: CraftError
    let ran: Bool

    /// One of each kind.
    static let kinds = [
        Refusal(error: busyExporting, ran: false), Refusal(error: cannotTake, ran: false),
        Refusal(error: .Gpu(detail: "the layer cannot become a preview surface: the stand-in refuses it"), ran: true),
        Refusal(error: .Internal(detail: "the engine is closed"), ran: true),
    ]
}

/// The targets a stand-in engine was attached to, layers or buffers, the last of which it holds, and the targets
/// its presents drew into, each in order.
private actor Held {
    private(set) var attached: [ObjectIdentifier] = []
    private(set) var presentedInto: [ObjectIdentifier?] = []
    /// The target whose attach the stand-in refuses, and how, as the engine refuses a buffer it cannot draw into.
    private var refused: (target: ObjectIdentifier, refusal: CraftError)?

    var target: ObjectIdentifier? { attached.last }

    func refuse(_ target: ObjectIdentifier?, with refusal: CraftError = cannotTake) {
        refused = target.map { ($0, refusal) }
    }

    func attach(_ target: ObjectIdentifier) throws {
        if let refused, refused.target == target { throw refused.refusal }
        attached.append(target)
    }

    func presented(into drawn: ObjectIdentifier?) { presentedInto.append(drawn) }
}

/// What happened, in the order it happened.
private actor Order {
    private(set) var events: [String] = []

    func add(_ event: String) { events.append(event) }
}

/// An engine over a stand-in no layer or buffer can be attached to, and its preview target, which gives way once
/// before each attach, so another call has its chance to come between, and then records what it attached in
/// `held`, or refuses it as `held` says.
@MainActor
private func recordingAttaches() -> (held: Held, fake: FakeEngine, target: PreviewTarget, engine: EffectsEngine) {
    let (held, fake) = (Held(), FakeEngine())
    let target = PreviewTarget(engine: fake) { attached, _ in
        await Task.yield()
        try await held.attach(attached.object)
    }
    return (held, fake, target, EffectsEngine(engine: fake, host: FakeHost(), previewTarget: target))
}

/// What a preview of these tests draws into.
enum TargetKind: Sendable, CaseIterable {
    case layer, buffer, bufferByText
}

/// A way into the engine's preview slot: a target's own attach, or a preview of the effects engine, which attaches
/// through its target.
enum SlotRoute: Sendable, CaseIterable {
    case target, effectsEngine

    /// The preview into `layer` this way makes, on `turn`.
    @MainActor
    func preview(
        _ layer: CAMetalLayer, on turn: PreviewTurn, of engine: EffectsEngine, through target: PreviewTarget
    ) async throws {
        switch self {
        case .target: try await target.attach(layer, turn: turn)
        case .effectsEngine: try await engine.preview(into: layer, turn: turn)
        }
    }
}

/// What a call made in a task of its own answered, read while that task may still be waiting.
@MainActor
private final class Answered {
    private(set) var outcome: Result<Void, any Error>?

    func run(_ call: @MainActor () async throws -> Void) async {
        do {
            try await call()
            outcome = .success(())
        } catch {
            outcome = .failure(error)
        }
    }
}

/// Makes calls of the engine that are in its hands once ``make(_:)`` returns, in the order they are made, as a coroutine
/// started undispatched does in Kotlin: a call reaches the engine as it is first polled, which is before its first wait,
/// and each task runs up to that wait on this executor's one queue, which ``make(_:)`` waits for.
@available(iOS 18.0, *)
private final class Caller: TaskExecutor {
    private let queue = DispatchQueue(label: "calls of the engine")

    func enqueue(_ job: consuming ExecutorJob) {
        let job = UnownedJob(job)
        queue.async { job.runSynchronously(on: self.asUnownedTaskExecutor()) }
    }

    func make<Answer: Sendable>(_ call: @escaping @Sendable () async throws -> Answer) -> Task<Answer, any Error> {
        let made = Task(executorPreference: self, operation: call)
        queue.sync {}
        return made
    }
}

/// Holds exports at their progress reports. The engine makes each report from inside the export, so while one is held
/// the export neither moves on nor ends, and a call made of the engine is answered at the next one or after the export.
private final class HeldReports: Sendable {
    private let goes = DispatchSemaphore(value: 0)
    /// Whether a report is held now, and whether every report from now on goes by.
    private let state = OSAllocatedUnfairLock(initialState: (held: false, open: false))

    var isHeld: Bool { state.withLock { $0.held } }

    /// Holds the report being made until the test lets it go, or for a minute, so a test that failed leaves no engine
    /// held.
    func hold() {
        let waits = state.withLock { state in
            state.held = !state.open
            return state.held
        }
        if waits { _ = goes.wait(timeout: .now() + 60) }
    }

    /// Lets the report held now go, where one is, so the engine runs on to its next, and is held there.
    func letOneGo() {
        let held = state.withLock { state in
            defer { state.held = false }
            return state.held
        }
        if held { goes.signal() }
    }

    /// Lets the exports run on.
    func letAllGo() {
        state.withLock { $0.open = true }
        letOneGo()
    }
}

/// An engine held in an export for as long as the test asks calls of it, however quickly an export ends.
///
/// The export held makes another report once let go, or ends, and then the one waiting behind it makes its first, which
/// every export makes before it writes a file. One waits there always, ahead of any call made meanwhile, since
/// ``letOneGo()`` puts another behind it first. So the engine reaches every call at a report and never between two
/// exports, the exports are of one frame, and nothing here rests on how long one lasts.
@available(iOS 18.0, *)
@MainActor
private final class HeldExports {
    /// Makes the exports, and the calls the test wants behind the ones made so far.
    let caller = Caller()
    private let engine: Engine
    private let container: URL
    private let reports = HeldReports()
    private var exports: [Task<String, any Error>] = []
    private var made: [Task<Void, Never>] = []

    /// Holds `engine` at the first report of an export into its container in `folders`.
    init(of engine: Engine, in folders: Folders) async throws {
        self.engine = engine
        container = URL(filePath: folders.container)
        try await engine.exec([
            ("comp.new", ["name": "Reel", "width": 64, "height": 36, "duration": .number(1.0 / 30), "frameRate": 30])
        ])
        try queueOne()
        try queueOne()
        try #require(await eventually { reports.isHeld }, "the export never made a report")
    }

    private func queueOne() throws {
        let output = container.appending(path: "busy/reel-\(exports.count).png").path(percentEncoded: false)
        let params = try JSONValue.object(["comp": "Reel", "output": .string(output)]).jsonText()
        let (engine, listener) = (engine, ClosureProgressListener { [reports] _, _, _ in reports.hold() })
        exports.append(
            caller.make {
                try await engine.requestWithProgress(
                    method: "export", params: params, listener: listener, cancel: CancelToken())
            })
    }

    /// Lets the engine run on to its next report, where it is held.
    func letOneGo() throws {
        guard reports.isHeld else { return }
        try queueOne()
        reports.letOneGo()
    }

    /// Makes `call`, which does not wait, and expects the engine to refuse it as busy at a report. Reports go until it has
    /// its answer, since the engine may be handed the call only after the next.
    func refuses(
        _ call: @escaping @MainActor () async throws -> Void, sourceLocation: SourceLocation = #_sourceLocation
    ) async throws {
        let answered = Answered()
        made.append(Task { await answered.run(call) })
        _ = try await eventually {
            if answered.outcome == nil { try letOneGo() }
            return answered.outcome != nil
        }
        #expect(throws: busyExporting, sourceLocation: sourceLocation) { try answered.outcome?.get() }
    }

    /// Lets every export run to its end, and returns once each has.
    func end() async throws {
        reports.letAllGo()
        for export in exports { _ = try await export.value }
        for call in made { await call.value }
    }
}

/// A new layer or buffer of `kind` to preview into.
@MainActor
private func newTarget(_ kind: TargetKind) throws -> PreviewTarget.Attachment {
    switch kind {
    case .layer: .layer(layer())
    case .buffer, .bufferByText: .buffer(try pixelBuffer(width: 16, height: 13))
    }
}

extension PreviewTarget.Attachment {
    /// The layer or buffer the target hands the engine, as the stand-in tells one from another.
    fileprivate var object: ObjectIdentifier {
        switch self {
        case .layer(let layer): ObjectIdentifier(layer)
        case .buffer(let buffer): ObjectIdentifier(buffer)
        }
    }

    /// `engine`'s preview into this layer or buffer that answers what became of its frame, through the buffer's
    /// JSON text form when `byText` says so.
    @MainActor
    fileprivate func previewShown(by engine: EffectsEngine, byText: Bool = false) async throws -> Presented {
        switch self {
        case .layer(let layer): try await engine.previewShown(into: layer)
        case .buffer(let buffer) where byText: try await engine.previewShownJSON(params: "{}", into: buffer)
        case .buffer(let buffer): try await engine.previewShown(into: buffer)
        }
    }

    /// `engine`'s preview into this layer or buffer that answers nothing, through the buffer's JSON text form
    /// when `byText` says so.
    @MainActor
    fileprivate func preview(by engine: EffectsEngine, byText: Bool = false) async throws {
        switch self {
        case .layer(let layer): try await engine.preview(into: layer)
        case .buffer(let buffer) where byText: try await engine.previewJSON(params: "{}", into: buffer)
        case .buffer(let buffer): try await engine.preview(into: buffer)
        }
    }

    /// The attach of this layer or buffer through `target`.
    @MainActor
    fileprivate func attach(through target: PreviewTarget) async throws {
        switch self {
        case .layer(let layer): try await target.attach(layer)
        case .buffer(let buffer): try await target.attach(buffer)
        }
    }
}

/// The containers of this suite's engines, removed when the suite ends.
private let previewFolders = "preview"

/// An engine on the GPU in `folders`, whose active comp is a translucent veil to preview.
private func started(in folders: Folders = .isolated(previewFolders)) async throws -> Engine {
    let engine = try startEffectsEngine(folders: folders, gpu: .preferred)
    try await engine.veil("Veil", width: 64, height: 36, color: "#c84d21", opacity: 50)
    return engine
}

/// Draws the frame `request` fitted into a buffer of the size it says, and answers what became of it.
@MainActor
private func shown(
    _ request: PreviewRequest, by engine: EffectsEngine, turn: PreviewTurn
) async throws -> Presented {
    let buffer = try pixelBuffer(width: request.contentWidth, height: request.contentHeight)
    return try await engine.previewShownJSON(params: request.requestText, into: buffer, turn: turn)
}

/// What an attach of a layer or buffer `slot` holds is refused with: the core's words, naming the slot.
private func heldIn(_ slot: PreviewSlot) -> CraftError {
    CraftError.InvalidParams(detail: "the object is attached already, in handled slot \(slot.handle.slot)")
}

/// A layer 32 points wide and as high, at twice the scale, as an app's view makes one.
@MainActor
private func layer(side points: CGFloat = 32) -> CAMetalLayer {
    let layer = CAMetalLayer()
    layer.contentsScale = 2
    layer.bounds = CGRect(x: 0, y: 0, width: points, height: points)
    return layer
}

/// Draws on `layer`, which has been resized, and shows the frame went through its surface: the first present
/// after a resize is the outdated answer, and the next draws.
@MainActor
private func drawsOn(_ layer: CAMetalLayer, through present: () async throws -> Void) async throws {
    layer.bounds = CGRect(
        x: 0, y: 0, width: layer.bounds.width > 28 ? 24 : 32, height: layer.bounds.width > 28 ? 24 : 32)
    await #expect(throws: outdated) { try await present() }
    try await present()
}

/// What `call` refuses with, in the words the app's user is shown, or `no error`.
@MainActor
private func words(_ call: () async throws -> Void) async -> String {
    do {
        try await call()
        return "no error"
    } catch {
        return (error as? CraftError)?.errorDescription ?? "\(error)"
    }
}

/// How a test draws a composition into a buffer's slot: the core engine's slot attached and presented into, or the
/// effects engine's slot drawn into by its preview, the plain one or the one that answers what became of its frame.
enum SlotPreview: Sendable, CaseIterable {
    case present, preview, previewShown

    /// Attaches `buffer` into a slot of its own this way: through the core engine `raw`, or the effects engine over it.
    @MainActor
    func attach(_ buffer: CVPixelBuffer, through engine: EffectsEngine, _ raw: Engine) async throws -> PreviewSlot {
        self == .present ? try await raw.attachPixelBufferSlot(buffer) : try await engine.attachPreviewSlot(buffer)
    }

    /// Draws the composition `comp` into `slot` this way, and answers once the call that draws it has.
    @MainActor
    func draw(_ comp: String, into slot: PreviewSlot, through engine: EffectsEngine) async throws {
        switch self {
        case .present: try await slot.present(params: #"{"comp":"\#(comp)"}"#)
        case .preview: try await engine.preview(.name(comp), into: slot)
        case .previewShown: #expect(try await engine.previewShown(.name(comp), into: slot) == .shown)
        }
    }
}

@Suite(Removing(name: previewFolders)) @MainActor struct PreviewTests {
    @Test func aPreviewDrawsOnTheAppsLayer() async throws {
        let engine = try await started()
        let target = layer()
        try await engine.attachMetalLayer(target)
        try await engine.present(params: "{}")
        try await drawsOn(target) { try await engine.present(params: "{}") }
        try await engine.shutDown()
    }

    /// Each refusal of the preview carries its reason on the simulator's real engine: a present after the layer
    /// changed size answers `surfaceChanged` and the next one draws, a present after the GPU was given up answers
    /// `noDevice` and one after it came back `noSurface`, and an attach on an engine started on the CPU answers
    /// `noDevice`. Metal never reports a layer
    /// lost, and the engine keeps a retain of its own, so a layer the app has let go of is still drawn on: iOS
    /// answers no `surfaceLost`.
    @Test func eachRefusalOfThePreviewCarriesItsReason() async throws {
        let engine = try await started()
        do {
            let target = layer()
            try await engine.attachMetalLayer(target)
            try await engine.present(params: "{}")
            target.bounds = CGRect(x: 0, y: 0, width: 24, height: 24)
            let changed = await #expect(throws: CraftError.self) { try await engine.present(params: "{}") }
            #expect(changed?.gpuRefusal == .surfaceChanged)
            try await engine.present(params: "{}")
        }
        try await engine.present(params: "{}")
        try await engine.suspendGpu()
        let given = await #expect(throws: CraftError.self) { try await engine.present(params: "{}") }
        #expect(given?.gpuRefusal == .noDevice)
        #expect(try await engine.resumeGpu() == nil, "the simulator's device is back")
        let back = await #expect(throws: CraftError.self) { try await engine.present(params: "{}") }
        #expect(back?.gpuRefusal == .noSurface)
        try await engine.shutDown()
        let cpu = try startEffectsEngine(folders: .isolated(previewFolders), gpu: .cpuOnly)
        let none = await #expect(throws: CraftError.self) { try await cpu.attachMetalLayer(layer()) }
        #expect(none?.gpuRefusal == .noDevice)
        try await cpu.shutDown()
    }

    @Test func theLayerIsAttachedAgainAfterTheGpuIsGivenUpAndAskedForAgain() async throws {
        let engine = try await started()
        let target = layer()
        try await engine.attachMetalLayer(target)
        try await engine.present(params: "{}")
        try await engine.suspendGpu()
        await #expect(throws: noDevice) { try await engine.present(params: "{}") }
        #expect(try await engine.resumeGpu() == nil, "the simulator's device is back")
        await #expect(throws: noSurface) { try await engine.present(params: "{}") }
        try await engine.attachMetalLayer(target)
        try await engine.present(params: "{}")
        try await drawsOn(target) { try await engine.present(params: "{}") }
        try await engine.shutDown()
    }

    @Test func aPreviewThroughTheEngineAttachesTheLayerOnceAndAgainAfterTheBackground() async throws {
        let raw = try await started()
        let host = FakeHost()
        let engine = EffectsEngine(engine: raw, host: host)
        let target = layer()
        try await engine.preview(into: target)
        try await engine.preview("Veil", into: target, at: .seconds(0.5))
        try await drawsOn(target) { try await engine.preview(into: target) }

        host.post(UIApplication.didEnterBackgroundNotification)
        #expect(
            await eventually { (try? await raw.present(params: "{}")) == nil }, "the GPU and the surface were given up")
        await #expect(throws: noDevice) { try await raw.present(params: "{}") }

        host.post(UIApplication.willEnterForegroundNotification)
        #expect(
            await eventually { (try? await raw.present(params: "{}")) != nil },
            "the controller attached the layer again")
        await engine.background.settled()
        #expect(engine.background.lastFailure == nil)
        try await drawsOn(target) { try await raw.present(params: "{}") }
        try await raw.shutDown()
    }

    /// The engine is the one that reports whether it holds the preview surface: the preview attaches
    /// its layer only when the engine is not already previewing into it, which shows as the first
    /// present finding the resized layer rather than the preview's attach reconfiguring it. A layer
    /// that is not the held one is attached as soon as it is named, and the preview after an ending
    /// attaches afresh.
    @Test func aPreviewAttachesTheLayerOnlyWhileTheEngineDoesNotHoldIt() async throws {
        let raw = try await started()
        let engine = EffectsEngine(engine: raw, host: FakeHost())
        let target = layer()
        #expect(!(try await raw.hasPreviewSurface()), "nothing is held before the first preview")
        try await engine.preview(into: target)
        #expect(try await raw.hasPreviewSurface(), "the preview attached the layer, and the engine holds it")
        try await drawsOn(target) { try await engine.preview(into: target) }
        let second = layer()
        try await engine.preview(into: second)
        try await drawsOn(second) { try await engine.preview(into: second) }
        try await engine.endPreview()
        #expect(!(try await raw.hasPreviewSurface()), "ending the preview gave the surface up")
        await #expect(throws: noSurface) { try await raw.present(params: "{}") }
        try await engine.preview(into: second)
        try await drawsOn(second) { try await engine.preview(into: second) }
        try await raw.shutDown()
    }

    /// Two previews into two layers made at once take turns, so the engine ends on the layer the target
    /// remembers, the one whose turn came last: a preview into that layer then costs no attach and draws
    /// into it, which shows as the raw present after it finding that layer resized.
    @Test func twoPreviewsIntoTwoLayersAtOnceLeaveTheEngineOnTheLayerTheTargetRemembers() async throws {
        let raw = try await started()
        let engine = EffectsEngine(engine: raw, host: FakeHost())
        let (first, second) = (layer(), layer())
        let early = Task { try await engine.preview(into: first) }
        try await engine.preview(into: second)
        try await early.value
        try await engine.preview(into: first)
        try await drawsOn(first) { try await raw.present(params: "{}") }
        try await raw.shutDown()
    }

    /// A buffer attached through the target — by the core engine's caller, or by the effects engine's buffer
    /// preview — takes the slot from the target's layer, so the next preview of that layer attaches it again and
    /// draws into it, never into the buffer. The buffer, which a present drew into while it held the slot and which
    /// then holds 9 in every byte again, still does after the layer's preview, and the layer's own surface is the
    /// one that draws, which shows as the present after a resize finding it outdated.
    @Test(arguments: BufferPreview.allCases)
    func aLayerPreviewAfterABufferAttachAttachesTheLayerAgainAndDrawsIntoIt(_ drawing: BufferPreview) async throws {
        let raw = try await started()
        let target = PreviewTarget(engine: raw)
        let engine = EffectsEngine(engine: raw, host: FakeHost(), previewTarget: target)
        let shown = layer()
        try await engine.preview(into: shown)
        let buffer = try pixelBuffer(width: 64, height: 36)
        let untouched = bytes(of: buffer)
        try await drawing.draw(raw, into: buffer, through: target)
        try #require(bytes(of: buffer) != untouched, "the buffer held the slot, and a present drew into it")
        fill(buffer, with: 9)
        try await engine.preview(into: shown)
        #expect(bytes(of: buffer) == untouched, "the layer's preview drew into the buffer")
        try await drawsOn(shown) { try await engine.preview(into: shown) }
        try await raw.shutDown()
    }

    /// The layer a restoration after the GPU came back attaches is read in the restoration's own turn, so a buffer
    /// attached in a turn before it keeps the slot: by its turn the target has forgotten the layer, so it attaches
    /// nothing, and the next present draws into the buffer. The layer's attach holds the turn open, through the
    /// target's stand-in for the engine's attaches, which hands each to the engine once released, while the
    /// buffer's attach and then the restoration are asked for behind it, in that order, since tasks the main actor
    /// starts run on it in the order they are made.
    @Test func aRestorationAskedForBehindABufferAttachLeavesTheBufferAttached() async throws {
        let raw = try await started()
        let (attaching, attachingNow) = AsyncStream<Void>.makeStream()
        let (held, release) = AsyncStream<Void>.makeStream()
        let target = PreviewTarget(engine: raw) { attached, turn in
            attachingNow.yield()
            for await _ in held {}
            try await attached.attach(to: raw, turn: turn)
        }
        let shown = layer()
        let first = Task { try await target.attach(shown) }
        for await _ in attaching { break }
        let buffer = try pixelBuffer(width: 64, height: 36)
        let untouched = bytes(of: buffer)
        let attachingBuffer = Task { try await target.attach(buffer) }
        let restoring = Task { try await target.reattach() }
        release.finish()
        try await first.value
        try await attachingBuffer.value
        try await restoring.value
        try await raw.present(params: "{}")
        #expect(bytes(of: buffer) != untouched, "the restoration took the slot from the buffer attached before it")
        // The app keeps its layer, so the target forgets it for the buffer's sake, not because it was freed.
        withExtendedLifetime(shown) {}
        try await raw.shutDown()
    }

    /// The engine trusts the class of the object the address names, so the wrapper takes a `CAMetalLayer`
    /// and nothing wider, beside its turn: the type of the method is pinned, since no call site could show a
    /// wider one.
    @Test func theWrapperTakesACAMetalLayerAndNothingWider() {
        let expected = (@Sendable (Engine) -> @MainActor @Sendable (CAMetalLayer, PreviewTurn) async throws -> Void)
            .self
        #expect(type(of: Engine.attachMetalLayer) == expected)
    }

    /// The address is passed unretained and the engine takes a retain of its own, so once the app has let go
    /// of the layer and the engine is done with it, nothing holds it: a retain the wrapper took on top would
    /// keep it for ever.
    @Test func aLayerTheEngineAndTheAppAreDoneWithIsFreed() async throws {
        let engine = try await started()
        weak var watched: CAMetalLayer?
        do {
            let target = layer()
            watched = target
            try await engine.attachMetalLayer(target)
            try await engine.present(params: "{}")
        }
        try await engine.shutDown()
        #expect(await eventually { watched == nil }, "the layer is still held")
    }

    /// The request is the `frame` call's own: the composition and the time in seconds, each left out when the
    /// caller left it out, so the engine's own defaults, the active comp and its current time, apply. The time
    /// is the nearest double to the duration's seconds, the one a `frame` call names the moment by and the one
    /// Kotlin's preview asks for, below a millisecond and below zero too, and a duration past what the engine
    /// reaches is still a time, in whole seconds.
    @Test func aPreviewAsksForTheCompAndTheTimeItWasGiven() {
        let engine = EffectsEngine(engine: FakeEngine(), host: FakeHost())
        #expect(engine.presentRequest(comp: "Veil", at: .seconds(2)) == ["comp": "Veil", "time": 2])
        #expect(engine.presentRequest(comp: 3, at: .milliseconds(500)) == ["comp": 3, "time": 0.5])
        #expect(engine.presentRequest(comp: nil, at: nil) == [:])
        #expect(engine.presentRequest(comp: nil, at: .milliseconds(9)) == ["time": 0.009])
        #expect(engine.presentRequest(comp: nil, at: .microseconds(1)) == ["time": 0.000001])
        #expect(engine.presentRequest(comp: nil, at: .nanoseconds(-1_500_000_001)) == ["time": -1.500000001])
        #expect(engine.presentRequest(comp: nil, at: .seconds(0.1)) == ["time": 0.1])
        #expect(engine.presentRequest(comp: nil, at: .seconds(Int64.max)) == ["time": .number(Double(Int64.max))])
    }

    /// What `preview` hands the engine's `present` is the request the call builds, in every spelling of the time:
    /// no second conversion of the duration sits in the call, which only a read of the call's own request shows,
    /// since the conversion above is pinned on the request builder alone.
    @Test func aPreviewHandsTheEngineTheRequestItBuilds() async throws {
        let requests = Requests()
        let fake = FakeEngine(recording: requests)
        let engine = EffectsEngine(
            engine: fake, host: FakeHost(), previewTarget: PreviewTarget(engine: fake) { _, _ in })
        let target = layer()
        let named: [(Duration?, JSONValue)] = [
            (.milliseconds(9), ["comp": "Veil", "time": 0.009]),
            (.microseconds(1), ["comp": "Veil", "time": 0.000001]),
            (.nanoseconds(-1_500_000_001), ["comp": "Veil", "time": -1.500000001]),
            (.seconds(2), ["comp": "Veil", "time": 2]),
            (nil, ["comp": "Veil"]),
        ]
        for (time, request) in named {
            try await engine.preview("Veil", into: target, at: time)
            #expect(request == engine.presentRequest(comp: "Veil", at: time), "the test expects the builder's request")
            #expect(await requests.all.last?.method == "present")
            #expect(
                await requests.all.last?.params == request,
                "\(String(describing: time)) reached the engine as another time")
        }
    }

    /// The layer's answer reaches the app: a frame the layer takes answers shown, and the same layer, once it has
    /// no size to show a frame on, answers skipped, the skip caused by the test resizing the layer to nothing.
    @Test func aPreviewFrameTheLayerTookAnswersShownAndOneItCouldNotShowAnswersSkipped() async throws {
        let raw = try await started()
        let engine = EffectsEngine(engine: raw, host: FakeHost())
        let target = layer()
        #expect(try await engine.previewShown(into: target) == .shown, "the first frame on a sized layer")
        #expect(try await engine.previewShown("Veil", into: target, at: .seconds(0.5)) == .shown)
        target.bounds = .zero
        #expect(try await engine.previewShown(into: target) == .skipped, "a layer with no size shows nothing")
        target.bounds = CGRect(x: 0, y: 0, width: 32, height: 32)
        #expect(try await engine.previewShown(into: target) == .shown, "the layer is drawn on again once it has a size")
        try await raw.shutDown()
    }

    /// The existing preview answers nothing and refuses nothing, for a frame the layer takes and for one it
    /// skips, as it did before the answer was asked for.
    @Test func aPreviewThatAsksNothingAnswersAsItDidForAFrameShownAndOneSkipped() async throws {
        let raw = try await started()
        let engine = EffectsEngine(engine: raw, host: FakeHost())
        let target = layer()
        try await engine.preview(into: target)
        try await raw.present(params: "{}")
        target.bounds = .zero
        try await engine.preview(into: target)
        try await raw.present(params: "{}")
        target.bounds = CGRect(x: 0, y: 0, width: 32, height: 32)
        try await engine.preview(into: target)
        try await drawsOn(target) { try await engine.preview(into: target) }
        try await raw.shutDown()
    }

    /// The answer a preview asks for is the engine's own, whichever it is, and reaches the engine as the request
    /// the plain preview makes, under the call that asks: the plain preview never asks.
    @Test func aPreviewShownAsksTheEngineWhatBecameOfItsFrameAndAnswersWhatItAnswered() async throws {
        let requests = Requests()
        let fake = FakeEngine(recording: requests)
        let engine = EffectsEngine(
            engine: fake, host: FakeHost(), previewTarget: PreviewTarget(engine: fake) { _, _ in })
        let target = layer()
        for answer in [Presented.skipped, .shown] {
            fake.presentedAnswer = { answer }
            #expect(try await engine.previewShown("Veil", into: target, at: .seconds(2)) == answer)
            #expect(await requests.all.last?.method == "present_shown")
            #expect(await requests.all.last?.params == engine.presentRequest(comp: "Veil", at: .seconds(2)))
        }
        try await engine.preview("Veil", into: target, at: .seconds(2))
        #expect(await requests.all.last?.method == "present", "a preview that asks nothing is a present")
    }

    /// The JSON text forms hand the engine's `present` the text exactly as written, unparsed and in the spelling
    /// the caller wrote it, a time that is no whole nanosecond included, under the call that asks what became of
    /// the frame or not, and attach the buffer first.
    @Test func aBufferPreviewByTextHandsTheEngineItsTextAsWritten() async throws {
        let (held, fake, _, engine) = recordingAttaches()
        let text = #"{ "comp" : "Veil", "time":0.041666666666666664 }"#
        try await engine.previewJSON(params: text, into: try pixelBuffer(width: 16, height: 13))
        #expect(await fake.asked.all.last?.method == "present")
        #expect(await fake.asked.texts.last == text, "the plain form changed the text")
        #expect(try await engine.previewShownJSON(params: text, into: try pixelBuffer(width: 16, height: 13)) == .shown)
        #expect(await fake.asked.all.last?.method == "present_shown")
        #expect(await fake.asked.texts == [text, text], "the asking form changed the text")
        #expect(await held.attached.count == 2, "each call attaches its own buffer")
    }

    /// Two previews of one engine into two targets at once — two layers, or a layer and a buffer in either order,
    /// the buffer drawn through the typed call or through its JSON text, the second asking what became of its
    /// frame or not — each draw into their own target, and each answer is its
    /// own target's: the frame of the one that attached first is presented while the other waits for its turn,
    /// however long the present takes. The stand-in's present, a plain one's too, gives the other call every chance
    /// to attach first, and answers by the target the engine holds when the present arrives.
    @Test(arguments: [
        (TargetKind.layer, TargetKind.layer, true), (.layer, .buffer, true), (.buffer, .layer, true),
        (.layer, .layer, false), (.layer, .buffer, false), (.buffer, .layer, false),
        (.layer, .bufferByText, true), (.bufferByText, .layer, true), (.bufferByText, .buffer, true),
        (.layer, .bufferByText, false), (.bufferByText, .layer, false), (.buffer, .bufferByText, false),
    ])
    func twoPreviewsIntoTwoTargetsAtOnceEachDrawIntoTheirOwnTarget(
        _ firstKind: TargetKind, _ secondKind: TargetKind, _ secondAsks: Bool
    ) async throws {
        let (held, fake, _, engine) = recordingAttaches()
        let (first, second) = (try newTarget(firstKind), try newTarget(secondKind))
        let firstTarget = first.object
        fake.presentedAnswer = {
            for _ in 0..<200 { await Task.yield() }
            let target = await held.target
            await held.presented(into: target)
            return target == firstTarget ? .shown : .skipped
        }
        let early = Task { try await first.previewShown(by: engine, byText: firstKind == .bufferByText) }
        let late = Task { () async throws -> Presented? in
            guard secondAsks else {
                try await second.preview(by: engine, byText: secondKind == .bufferByText)
                return nil
            }
            return try await second.previewShown(by: engine, byText: secondKind == .bufferByText)
        }
        let (answeredFirst, answeredSecond) = try await (early.value, late.value)
        #expect(answeredFirst == .shown, "the call for the first target was answered for another target")
        #expect(
            answeredSecond == (secondAsks ? .skipped : nil),
            "the call for the second target was answered for another target")
        // The two tasks may enter the turn in either order, which the contract leaves open: the answers above say
        // whose target each present found, and the targets drawn into are each call's own, once each.
        let drawn = await held.presentedInto
        #expect(
            drawn.count == 2 && Set(drawn.compactMap { $0 }) == [first.object, second.object],
            "a frame was drawn into the target of another call: \(drawn)")
    }

    /// An ending of the preview asked while a preview's attach is held is answered only after that preview's
    /// present, which draws into the surface the attach made: the ending comes after the preview, never between
    /// its attach and its present. The stand-in's attach asks for the ending and gives it every chance to enter
    /// before the attach ends, and its present gives it every chance again, and answers by whether the engine
    /// still holds a surface when it is done.
    @Test func anEndingAskedDuringAPreviewsAttachWaitsForItsPresent() async throws {
        let (fake, log) = (FakeEngine(), Order())
        var engine: EffectsEngine?
        var ending: Task<Void, any Error>?
        let target = PreviewTarget(engine: fake) { _, _ in
            ending = Task { try await engine?.endPreview() }
            for _ in 0..<200 { await Task.yield() }
            fake.holdsPreview = true
        }
        engine = EffectsEngine(engine: fake, host: FakeHost(), previewTarget: target)
        fake.presentedAnswer = {
            for _ in 0..<200 { await Task.yield() }
            await log.add("presented")
            return fake.holdsPreview == true ? .shown : .skipped
        }
        fake.ended = { await log.add("ended") }
        let shown = try await engine?.previewShown(into: try pixelBuffer(width: 16, height: 13))
        try await ending?.value
        #expect(shown == .shown, "the ending took the surface between the attach and the present")
        #expect(await log.events == ["presented", "ended"], "the ending was answered before the present")
    }

    /// A preview into a buffer attaches it on every call, the one the engine holds already included, where a
    /// preview into a layer the engine holds attaches nothing: the engine says it holds a surface throughout. The
    /// layer previewed after the buffer is attached again, since the buffer took the slot from it.
    @Test func aBufferIsAttachedOnEveryPreviewWhereALayerTheEngineHoldsIsNot() async throws {
        let (held, fake, _, engine) = recordingAttaches()
        fake.holdsPreview = true
        let (shown, drawn) = (try newTarget(.layer), try newTarget(.buffer))
        try await shown.preview(by: engine)
        _ = try await shown.previewShown(by: engine)
        try await drawn.preview(by: engine)
        _ = try await drawn.previewShown(by: engine)
        try await shown.preview(by: engine)
        #expect(
            await held.attached == [shown.object, drawn.object, drawn.object, shown.object],
            "the attaches the previews made, layer and buffer, were not each one's own")
    }

    /// What the target remembers after a refused attach is what the refusal says the attach did: one that ran
    /// nothing leaves the layer remembered before, and one that ran leaves what was named, a layer to try again or
    /// no layer for a buffer. The stand-in engine still holds a surface after each refusal, which the target does
    /// not ask about. A restoration once the engine holds nothing, as after the GPU came back, shows which: it
    /// attaches the layer remembered, or nothing.
    @Test(arguments: TargetKind.allCases, Refusal.kinds)
    func aRefusedAttachLeavesTheTargetRememberingWhatItsRefusalSays(
        _ refusedKind: TargetKind, _ refused: Refusal
    ) async throws {
        let (held, fake, target, _) = recordingAttaches()
        let (shown, named) = (try newTarget(.layer), try newTarget(refusedKind))
        try await shown.attach(through: target)
        await held.refuse(named.object, with: refused.error)
        fake.holdsPreview = true
        await #expect(throws: refused.error) { try await named.attach(through: target) }
        await held.refuse(nil)
        fake.holdsPreview = false
        try await target.reattach()
        let restored = !refused.ran ? [shown.object] : refusedKind == .layer ? [named.object] : []
        #expect(await held.attached == [shown.object] + restored, "the restoration attached another target")
    }

    /// A buffer attach refused as busy while the slot is empty, as after the GPU was given up for the background,
    /// ran nothing: the target still remembers the layer it attached before, and the resume of the GPU attaches it
    /// again. The engine holds no surface as the refusal comes, which the target does not ask about.
    @Test func aBusyRefusalWhileTheSlotIsEmptyLeavesTheLayerForTheResume() async throws {
        let (held, _, target, _) = recordingAttaches()
        let (shown, refused) = (try newTarget(.layer), try newTarget(.buffer))
        try await shown.attach(through: target)
        try await target.suspendGpu()
        await held.refuse(refused.object, with: busyExporting)
        await #expect(throws: busyExporting) { try await refused.attach(through: target) }
        await held.refuse(nil)
        #expect(try await target.resumeGpu() == nil, "the GPU did not come back")
        #expect(await held.attached == [shown.object, shown.object], "the layer was not attached again")
    }

    /// The app's entry into the background, arriving while a buffer attach is being refused, gives the GPU up only
    /// once the attach's turn has ended: the refusal ran nothing, so the target keeps the layer the engine held,
    /// and the return to the foreground attaches it again. The stand-in hands the entry to the controller as it
    /// refuses the buffer, and gives the suspension every chance to land before the attach's turn ends.
    @Test func anEntryIntoTheBackgroundDuringARefusedBufferAttachLeavesTheLayerToComeBack() async throws {
        let (held, fake, host) = (Held(), FakeEngine(), FakeHost())
        let (shown, refused) = (try newTarget(.layer), try newTarget(.buffer))
        let refusedBuffer = refused.object
        let target = PreviewTarget(engine: fake) { attached, _ in
            if attached.object == refusedBuffer {
                host.post(UIApplication.didEnterBackgroundNotification)
                for _ in 0..<200 { await Task.yield() }
                throw CraftError.InvalidParams(detail: "the stand-in refuses this buffer")
            }
            try await held.attach(attached.object)
        }
        let engine = EffectsEngine(engine: fake, host: host, previewTarget: target)
        try await shown.attach(through: target)
        fake.holdsPreview = true
        await #expect(throws: CraftError.self) { try await refused.attach(through: target) }
        #expect(await eventually { await fake.asked.all.map(\.method) == ["suspendGpu"] }, "the GPU was not given up")
        await engine.background.settled()
        await engine.background.returnedToForeground()
        #expect(engine.background.lastFailure == nil)
        #expect(await held.attached == [shown.object, shown.object], "the layer was not attached again")
    }

    /// A buffer the engine refuses before it lets go of the layer it draws into, here one in another format,
    /// leaves that layer attached and remembered, so the controller attaches it again once the GPU comes back
    /// from the background, and the layer's own surface draws.
    @Test func aRefusedBufferLeavesTheLayerToComeBackAfterTheBackground() async throws {
        let raw = try await started()
        let engine = EffectsEngine(engine: raw, host: FakeHost())
        let shown = layer()
        try await engine.preview(into: shown)
        let refused = try pixelBuffer(width: 64, height: 36, format: kCVPixelFormatType_32ARGB)
        await #expect(throws: CraftError.self) { try await engine.preview(into: refused) }
        await engine.background.enteredBackground()
        await engine.background.returnedToForeground()
        #expect(engine.background.lastFailure == nil)
        try await drawsOn(shown) { try await raw.present(params: "{}") }
        try await raw.shutDown()
    }

    /// With no job running, a preview that does not wait answers as one that waits: through either turn the
    /// layer is attached and drawn on, and the ending gives the surface up.
    @Test func withNoJobRunningAPreviewThatDoesNotWaitAnswersAsOneThatWaits() async throws {
        let raw = try await started()
        let engine = EffectsEngine(engine: raw, host: FakeHost())
        for turn in [PreviewTurn.inOrder, .unlessBusy] {
            let target = layer()
            try await engine.preview(into: target, turn: turn)
            #expect(try await raw.hasPreviewSurfaceWithTurn(turn: turn), "\(turn): the preview attached the layer")
            try await drawsOn(target) { try await engine.preview(into: target, turn: turn) }
            try await engine.endPreview(turn: turn)
            await #expect(throws: noSurface) { try await raw.presentWithTurn(params: "{}", turn: turn) }
        }
        try await raw.shutDown()
    }

    /// A preview call made while the engine is held in an export: each that does not wait is refused as busy, and
    /// leaves the layer the engine held attached; the one that waits is answered once the export has ended.
    @available(iOS 18.0, *)
    @Test func aPreviewThatDoesNotWaitIsRefusedBusyDuringAnExportAndOneThatWaitsIsAnsweredAfterIt() async throws {
        let folders = Folders.isolated(previewFolders)
        let raw = try await started(in: folders)
        let slot = PreviewTarget(engine: raw)
        let engine = EffectsEngine(engine: raw, host: FakeHost(), previewTarget: slot)
        let target = layer()
        try await engine.preview(into: target)
        let exports = try await HeldExports(of: raw, in: folders)
        // The present that waits goes to the engine itself: through the target it would hold the target's
        // turn, which the calls below take after it.
        let waiting = Task { try await raw.present(params: "{}") }
        let buffer = try pixelBuffer(width: 64, height: 36)
        try await exports.refuses { try await engine.preview(into: target, turn: .unlessBusy) }
        try await exports.refuses { try await raw.attachMetalLayer(layer(), turn: .unlessBusy) }
        try await exports.refuses { try await engine.endPreview(turn: .unlessBusy) }
        try await exports.refuses { try await slot.attach(buffer, turn: .unlessBusy) }
        try await exports.end()
        try await waiting.value
        #expect(try await raw.hasPreviewSurface(), "a refused call let the layer go")
        try await raw.shutDown()
    }

    /// A whole frame shown as a binding shows it: the request that says the buffer's size, then the present of its
    /// text. While the engine is held in an export, a frame that does not wait is refused as busy at that first call,
    /// and so is the request alone as JSON text, where one that waits, made before them, has no answer; it is drawn
    /// once the exports ahead of it have ended.
    @available(iOS 18.0, *)
    @Test func aFrameThatDoesNotWaitIsRefusedBusyAtItsRequestDuringAJobAndOneThatWaitsIsDrawnAfterIt() async throws {
        let folders = Folders.isolated(previewFolders)
        let raw = try await started(in: folders)
        let engine = EffectsEngine(engine: raw, host: FakeHost())
        let exports = try await HeldExports(of: raw, in: folders)
        let fitted = OSAllocatedUnfairLock(initialState: false)
        let show: @Sendable (PreviewTurn) async throws -> Presented = { turn in
            let request = try await engine.previewRequest("Veil", width: 32, height: 32, turn: turn)
            fitted.withLock { $0 = true }
            return try await shown(request, by: engine, turn: turn)
        }
        let asked = #"{"comp":"Veil","width":32,"height":32}"#
        // Each frame's first call is its request, so all three are in the engine's hands before the report goes.
        let waiting = exports.caller.make { try await show(.inOrder) }
        let frame = exports.caller.make { try await show(.unlessBusy) }
        let text = exports.caller.make {
            try await engine.requestJSONWithTurn("previewRequest", params: asked, turn: .unlessBusy)
        }
        try exports.letOneGo()
        await #expect(throws: busyExporting) { try await frame.value }
        await #expect(throws: busyExporting) { try await text.value }
        #expect(!fitted.withLock { $0 }, "the frame that waits was answered while an export was held")
        try await exports.end()
        #expect(try await waiting.value == .shown, "the frame that waited was not drawn")
        try await raw.shutDown()
    }

    /// Every call a preview makes of the engine takes the turn the preview was given: the query and the attach
    /// of its target, then its present, and a preview that names none waits. A buffer preview asks no query, since
    /// its buffer is attached on every call, whether its request is typed or JSON text.
    @Test func aPreviewHandsTheEngineTheTurnItWasGiven() async throws {
        let fake = FakeEngine(recording: Requests())
        var attached: [PreviewTurn] = []
        let target = PreviewTarget(engine: fake) { _, turn in attached.append(turn) }
        let engine = EffectsEngine(engine: fake, host: FakeHost(), previewTarget: target)
        try await engine.preview(into: layer(), turn: .unlessBusy)
        _ = try await engine.previewShown(into: layer(), turn: .unlessBusy)
        try await engine.preview(into: try pixelBuffer(width: 16, height: 13), turn: .unlessBusy)
        _ = try await engine.previewShown(into: try pixelBuffer(width: 16, height: 13), turn: .unlessBusy)
        try await engine.previewJSON(params: "{}", into: try pixelBuffer(width: 16, height: 13), turn: .unlessBusy)
        _ = try await engine.previewShownJSON(
            params: "{}", into: try pixelBuffer(width: 16, height: 13), turn: .unlessBusy)
        try await engine.preview(into: layer())
        let busy = PreviewTurn.unlessBusy
        #expect(
            fake.turns == [busy, busy, busy, busy, busy, busy, busy, busy, .inOrder, .inOrder],
            "the query and the present of each preview")
        #expect(attached == [busy, busy, busy, busy, busy, busy, .inOrder], "the attach of each preview")
    }

    /// A preview call that does not wait, made while a call ahead of it through the same target or engine waits
    /// behind a long job, is answered busy as the engine answers it, without waiting for the call ahead. The
    /// stand-in target holds the call ahead in its attach, as the engine holds one behind a job, and the stand-in
    /// engine refuses every call that does not wait meanwhile, as the engine does while a job runs.
    @Test(arguments: SlotRoute.allCases)
    func aCallThatDoesNotWaitIsAnsweredBusyWhileACallAheadWaitsBehindAJob(_ route: SlotRoute) async throws {
        let fake = FakeEngine()
        let (entered, entering) = AsyncStream<Void>.makeStream()
        let (held, release) = AsyncStream<Void>.makeStream()
        let target = PreviewTarget(engine: fake) { _, _ in
            entering.yield()
            for await _ in held {}
        }
        let engine = EffectsEngine(engine: fake, host: FakeHost(), previewTarget: target)
        let ahead = Task { try await route.preview(layer(), on: .inOrder, of: engine, through: target) }
        for await _ in entered { break }
        fake.busy = busyExporting
        let refused = Answered()
        let made = Task {
            await refused.run { try await route.preview(layer(), on: .unlessBusy, of: engine, through: target) }
        }
        let promptly = await eventually { refused.outcome != nil }
        release.finish()
        try await ahead.value
        await made.value
        #expect(promptly, "the call that does not wait waited for the call ahead")
        #expect(throws: busyExporting) { try refused.outcome?.get() }
    }

    /// A comp the engine does not have is refused in the `frame` call's words, which name it.
    @Test func aPreviewOfACompTheEngineLacksIsRefusedNamingIt() async throws {
        let raw = try await started()
        let engine = EffectsEngine(engine: raw, host: FakeHost())
        let target = layer()
        let missing = await words { try await engine.preview("Nowhere", into: target) }
        #expect(missing.contains("Nowhere"), "the comp was named in the request: \(missing)")
        try await raw.shutDown()
    }

    /// Ending a preview empties the surface and is not undone by a trip to the background, and the layer is
    /// attached afresh by the next preview.
    @Test func aPreviewEndedIsAttachedAgainByTheNextOne() async throws {
        let raw = try await started()
        let host = FakeHost()
        let engine = EffectsEngine(engine: raw, host: host)
        let target = layer()
        try await engine.preview(into: target)
        try await engine.endPreview()
        await #expect(throws: noSurface) { try await raw.present(params: "{}") }
        try await engine.endPreview()
        await engine.background.enteredBackground()
        await engine.background.returnedToForeground()
        #expect(engine.background.lastFailure == nil)
        await #expect(throws: noSurface) { try await raw.present(params: "{}") }
        try await engine.preview(into: target)
        try await drawsOn(target) { try await raw.present(params: "{}") }
        try await raw.shutDown()
    }

    @Test func theGpuComingBackWithNoLayerShownAttachesNothing() async throws {
        let raw = try await started()
        let host = FakeHost()
        let engine = EffectsEngine(engine: raw, host: host)
        await engine.background.enteredBackground()
        await engine.background.returnedToForeground()
        #expect(engine.background.lastFailure == nil)
        await #expect(throws: noSurface) { try await raw.present(params: "{}") }
        try await raw.shutDown()
    }

    /// Two layers attached into slots of their own each draw through their own slot, presents into the two
    /// alternating with no attach between them: resized in turn, each layer's slot finds the surface its attach
    /// configured outdated, which no other layer's surface answers and which an attach between would have
    /// configured afresh, while the present into the other slot, made just before, draws on its own layer. The
    /// default slot holds nothing all the while.
    @Test func twoLayersAttachedIntoSlotsEachDrawThroughTheirOwnSlotWithNoAttachBetween() async throws {
        let engine = try await started()
        let layers = [layer(), layer(side: 40)]
        let slots = [
            try await engine.attachMetalLayerSlot(layers[0]), try await engine.attachMetalLayerSlot(layers[1]),
        ]
        #expect(slots[0].handle != slots[1].handle, "each attach answers a slot of its own")
        for (resized, other) in [(0, 1), (1, 0)] {
            layers[resized].bounds = CGRect(x: 0, y: 0, width: 24, height: 24)
            #expect(try await slots[other].presentShown(params: "{}") == .shown, "slot \(other) draws on its own layer")
            await #expect(throws: outdated) { try await slots[resized].present(params: "{}") }
            #expect(try await slots[resized].presentShown(params: "{}") == .shown)
        }
        #expect(try await engine.hasPreviewSurface() == false, "a slot is no default slot")
        try await engine.shutDown()
    }

    /// Two buffers attached into slots of their own each hold their own present's frame, read through their memory
    /// as soon as the present answers, and nothing of the other's: presents into the two alternate with no attach
    /// between them, through the slot's own present or through the effects engine's preview into the slot. Once one
    /// slot is detached the other still draws, while the one detached answers not held, its present no surface,
    /// and a second detach no error.
    @Test(arguments: SlotPreview.allCases)
    func twoBuffersInSlotsHoldTheirOwnFramesAndOneDetachedLeavesTheOther(_ drawing: SlotPreview) async throws {
        let raw = try startEffectsEngine(folders: .isolated(previewFolders), gpu: .preferred)
        let comps = [("Wide", 16, 8, "#c84d21"), ("Tall", 8, 12, "#2d6fd0")]
        var frames: [[UInt8]] = []
        var buffers: [CVPixelBuffer] = []
        for (comp, width, height, color) in comps {
            try await raw.veil(comp, width: width, height: height, color: color, opacity: 50)
            let frame = try await raw.frame(
                params: #"{"comp":"\#(comp)","transparent":true}"#, format: .bgra8Premultiplied)
            frames.append([UInt8](frame.data))
            buffers.append(try pixelBuffer(width: width, height: height))
        }
        let unwritten = buffers.map(bytes(of:))
        let held = { buffers.map(bytes(of:)) }
        let unwrite = { for buffer in buffers { fill(buffer, with: 9) } }
        let engine = EffectsEngine(engine: raw, host: FakeHost())
        var slots: [PreviewSlot] = []
        for buffer in buffers { slots.append(try await drawing.attach(buffer, through: engine, raw)) }
        try await drawing.draw("Wide", into: slots[0], through: engine)
        #expect(held() == [frames[0], unwritten[1]], "the first slot's present wrote its own buffer alone")
        try await drawing.draw("Tall", into: slots[1], through: engine)
        #expect(held() == frames, "the second slot's present wrote its own buffer alone")
        unwrite()
        try await drawing.draw("Wide", into: slots[0], through: engine)
        #expect(held() == [frames[0], unwritten[1]], "the first slot, after the second, drew into its own buffer")
        try await slots[0].detach()
        unwrite()
        try await drawing.draw("Tall", into: slots[1], through: engine)
        #expect(held() == [unwritten[0], frames[1]], "the slot left drew once the other was detached")
        #expect(try await [slots[0].holdsSurface(), slots[1].holdsSurface()] == [false, true])
        let gone = await #expect(throws: noSurface) { try await drawing.draw("Wide", into: slots[0], through: engine) }
        #expect(gone?.gpuRefusal == .noSurface)
        try await slots[0].detach()
        try await raw.shutDown()
    }

    /// The effects engine draws into a slot through itself, so a slot another engine attached is refused in the
    /// core's words, by its preview and the one that answers what became of its frame.
    @Test func aSlotOfAnotherEngineIsRefusedByTheEffectsEnginesPreview() async throws {
        let (raw, other) = (try await started(), try await started())
        let slot = try await other.attachMetalLayerSlot(layer())
        let engine = EffectsEngine(engine: raw, host: FakeHost())
        let refusal = CraftError.InvalidParams(detail: "the preview handle names a slot of another engine")
        await #expect(throws: refusal) { try await engine.preview(into: slot) }
        await #expect(throws: refusal) { _ = try await engine.previewShown(into: slot) }
        try await raw.shutDown()
        try await other.shutDown()
    }

    /// The slot calls take the turn they are given. While the engine is held in an export, each that does not wait is
    /// refused as busy and attaches, draws or lets go of nothing: the slot attaches of the core engine and of the
    /// effects engine, a slot's presents, holding check and detach, and the effects engine's previews into a slot. A
    /// present into the slot that names no turn waits, and is answered once the export has ended; the slot still holds
    /// its layer then.
    @available(iOS 18.0, *)
    @Test func aSlotCallThatDoesNotWaitIsRefusedBusyDuringAnExportAndOneThatWaitsIsAnsweredAfterIt() async throws {
        let folders = Folders.isolated(previewFolders)
        let raw = try await started(in: folders)
        let engine = EffectsEngine(engine: raw, host: FakeHost())
        let slot = try await raw.attachMetalLayerSlot(layer())
        let exports = try await HeldExports(of: raw, in: folders)
        let waiting = Task { try await slot.present(params: "{}") }
        let buffer = try pixelBuffer(width: 64, height: 36)
        try await exports.refuses { _ = try await raw.attachMetalLayerSlot(layer(), turn: .unlessBusy) }
        try await exports.refuses { _ = try await raw.attachPixelBufferSlot(buffer, turn: .unlessBusy) }
        try await exports.refuses { _ = try await engine.attachPreviewSlot(layer(), turn: .unlessBusy) }
        try await exports.refuses { _ = try await engine.attachPreviewSlot(buffer, turn: .unlessBusy) }
        try await exports.refuses { try await slot.present(params: "{}", turn: .unlessBusy) }
        try await exports.refuses { _ = try await slot.presentShown(params: "{}", turn: .unlessBusy) }
        try await exports.refuses { _ = try await slot.holdsSurface(turn: .unlessBusy) }
        try await exports.refuses { try await slot.detach(turn: .unlessBusy) }
        try await exports.refuses { try await engine.preview(into: slot, turn: .unlessBusy) }
        try await exports.refuses { _ = try await engine.previewShown(into: slot, turn: .unlessBusy) }
        try await exports.end()
        try await waiting.value
        #expect(try await slot.holdsSurface(), "a refused call let the slot's layer go")
        try await raw.shutDown()
    }

    /// A layer the app lets go of while a slot holds it stays held, the engine keeping a retain of its own: the
    /// slot still answers held and draws, and only its detach lets the layer go, which nothing holds then.
    @Test func aLayerTheAppLetsGoOfStaysHeldByItsSlotUntilItsDetach() async throws {
        let engine = try await started()
        weak var watched: CAMetalLayer?
        let slot: PreviewSlot
        do {
            let target = layer()
            watched = target
            slot = try await engine.attachMetalLayerSlot(target)
        }
        #expect(try await slot.holdsSurface(), "the slot let the layer go with the app")
        #expect(try await slot.presentShown(params: "{}") == .shown)
        try await slot.detach()
        #expect(try await slot.holdsSurface() == false)
        #expect(await eventually { watched == nil }, "the layer is still held once its slot let it go")
        try await engine.shutDown()
    }

    /// A slot the app lets go of without a detach detaches itself as it is released, its claim handing the engine the
    /// detach before any later call: the engine answers its handle not held at once, and the layer it held is
    /// attached into a new slot, rather than refused naming the old one, and draws there.
    @Test func aSlotLetGoOfWithoutADetachLeavesNoSlotHeld() async throws {
        let engine = try await started()
        let target = layer()
        var slot: PreviewSlot? = try await engine.attachMetalLayerSlot(target)
        let handle = try #require(slot?.handle)
        try await slot?.present(params: "{}")
        slot = nil
        #expect(try await engine.holdsPreviewSlot(handle: handle, turn: .inOrder) == false, "the slot is still held")
        let again = try await engine.attachMetalLayerSlot(target)
        try await again.present(params: "{}")
        try await drawsOn(target) { try await again.present(params: "{}") }
        try await engine.shutDown()
    }

    /// A layer a slot holds is refused by every other slot as `InvalidParams` naming the slot that holds it, the
    /// default slot both ways round, and the slot that holds it still draws into it.
    @Test func aLayerAnotherSlotHoldsIsRefusedNamingThatSlot() async throws {
        let engine = try await started()
        let (held, shown) = (layer(), layer())
        let slot = try await engine.attachMetalLayerSlot(held)
        let inSlot = heldIn(slot)
        await #expect(throws: inSlot) { _ = try await engine.attachMetalLayerSlot(held) }
        await #expect(throws: inSlot) { try await engine.attachMetalLayer(held) }
        try await engine.attachMetalLayer(shown)
        await #expect(throws: CraftError.InvalidParams(detail: "the object is attached already, in the default slot")) {
            _ = try await engine.attachMetalLayerSlot(shown)
        }
        try await drawsOn(held) { try await slot.present(params: "{}") }
        try await engine.shutDown()
    }

    /// A target's attach of a layer a slot holds is refused before the engine lets go of the target's own layer, so
    /// the target still holds that layer, and knows it does: naming it again attaches nothing, which shows as the
    /// present after a resize finding the surface the first attach configured outdated, and the next drawing.
    @Test func aTargetRefusedALayerASlotHoldsKeepsItsOwnLayerAndKnowsIt() async throws {
        let engine = try await started()
        let target = PreviewTarget(engine: engine)
        let (own, slotted) = (layer(), layer())
        try await target.attach(own)
        let slot = try await engine.attachMetalLayerSlot(slotted)
        await #expect(throws: heldIn(slot)) { try await target.attach(slotted) }
        withExtendedLifetime(slot) {}
        try await drawsOn(own) {
            try await target.attach(own)
            try await engine.present(params: "{}")
        }
        try await engine.shutDown()
    }

    /// The GPU given up and asked for again lets every slot go: a layer's slot and a buffer's both answer not held,
    /// and their presents no device while the GPU is away, the engine asking for a device before a surface, and no
    /// surface once it is back; a slot attach while the GPU is away is refused for want of a device; and the layer
    /// and the buffer attached again into new slots each draw.
    @Test func afterTheGpuIsGivenUpAndBackBothSlotsAnswerNotHeldAndANewAttachOfEachDraws() async throws {
        let engine = try await started()
        let (target, buffer) = (layer(), try pixelBuffer(width: 64, height: 36))
        let frame = try await engine.frame(params: #"{"transparent":true}"#, format: .bgra8Premultiplied)
        let slots = [try await engine.attachMetalLayerSlot(target), try await engine.attachPixelBufferSlot(buffer)]
        for slot in slots { try await slot.present(params: "{}") }
        try await engine.suspendGpu()
        let away = await #expect(throws: noDevice) { _ = try await engine.attachMetalLayerSlot(layer()) }
        #expect(away?.gpuRefusal == .noDevice)
        for (refusal, back) in [(noDevice, false), (noSurface, true)] {
            if back { #expect(try await engine.resumeGpu() == nil, "the simulator's device is back") }
            for slot in slots {
                #expect(try await slot.holdsSurface() == false)
                await #expect(throws: refusal) { try await slot.present(params: "{}") }
            }
        }
        let again = (try await engine.attachMetalLayerSlot(target), try await engine.attachPixelBufferSlot(buffer))
        try await again.0.present(params: "{}")
        try await drawsOn(target) { try await again.0.present(params: "{}") }
        fill(buffer, with: 9)
        try await again.1.present(params: "{}")
        #expect(bytes(of: buffer) == [UInt8](frame.data), "the buffer attached again holds no new frame")
        try await engine.shutDown()
    }

    /// A slot attach whose task is cancelled while it runs leaves no slot without an owner: the claim the attach made
    /// holds the slot from the moment the engine fills it, whatever the call does, so once the cancelled task and
    /// what it answered are let go, the layer is free, and attaches into a new slot and draws there.
    @Test func aCancelledSlotAttachLeavesNoSlotWithoutAnOwner() async throws {
        let engine = try await started()
        let target = layer()
        weak var answered: PreviewSlot?
        do {
            let attach = Task { try await engine.attachMetalLayerSlot(target) }
            attach.cancel()
            answered = try? await attach.value
        }
        #expect(await eventually { answered == nil }, "the cancelled attach's slot is still kept")
        let again = try await engine.attachMetalLayerSlot(target)
        try await drawsOn(target) { try await again.present(params: "{}") }
        try await engine.shutDown()
    }

    /// The slot attaches trust the class of the object the address names, as the default ones do, so each takes a
    /// `CAMetalLayer` or a `CVPixelBuffer` and nothing wider, beside its turn, and answers the slot.
    @Test func theSlotAttachesTakeALayerAndABufferAndNothingWider() {
        typealias Attach<Object> =
            @Sendable (Engine) ->
            @MainActor @Sendable (Object, PreviewTurn) async throws
            -> PreviewSlot
        #expect(type(of: Engine.attachMetalLayerSlot) == Attach<CAMetalLayer>.self)
        #expect(type(of: Engine.attachPixelBufferSlot) == Attach<CVPixelBuffer>.self)
    }
}
