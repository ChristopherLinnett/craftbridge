// What the tests that run in the real app on the acceptance iPhone share: the trip to the background only the
// device runner can arrange, and the pieces a test needs to see what the engine did while it lasted.

import CraftBridge
import CraftBridgeEffects
import CraftBridgeFFI
import Foundation
import Testing
import UIKit
import os

/// What the device runner puts in the app's environment: the line a test prints to ask it to send the app to
/// the background. A run with no runner has none, which leaves out every test that needs the trip.
let backgroundRequest = ProcessInfo.processInfo.environment["CRAFTBRIDGE_RUNNER_BACKGROUND_REQUEST"]

/// Whether the device runner started this run: it is the only one that puts the request line in the environment.
let underTheDeviceRunner = backgroundRequest != nil

/// Whether the run's arguments, as the runner hands them on to Swift Testing, ask for the tests of `name` by a
/// `--filter` that is exactly `name`. Other rounds run the device runner with filters that reach a suite without
/// naming it, a prefix (`RealApp`), a pattern that takes others too (`RealAppPhotosTests|RealAppSpineTests`), one
/// of its tests or the whole target, and none of those asks.
func askedByName(_ name: String, in arguments: [String]) -> Bool {
    zip(arguments, arguments.dropFirst()).contains { flag, value in flag == "--filter" && value == name }
}

/// Whether this run is a device run that asks for the tests of `name` by name: what a test that leaves something
/// on the phone, or waits for a person, needs before it does either.
func deviceRunAsks(for name: String) -> Bool {
    underTheDeviceRunner && askedByName(name, in: CommandLine.arguments)
}

extension Trait where Self == ConditionTrait {
    /// A test that needs the app really sent to the background and brought back, which a package's tests have
    /// no UI to do: the device runner does it, so the test runs nowhere else.
    static var needsTheDeviceRunner: Self {
        enabled(if: underTheDeviceRunner, "only the device runner can send the app to the background")
    }

    /// A test of what a run with no runner does, which the device runner's own runs cannot show.
    static var needsNoDeviceRunner: Self {
        enabled(if: !underTheDeviceRunner, "the device runner started this run")
    }

    /// A test that leaves something behind on the phone, waits for a person to act on it, or may end the app where
    /// it fails, so it runs only when asked for by name (`tools/ios-device-test.sh --swift -- --filter <name>`)
    /// through the device runner, and in no default run of the suite, on the phone or anywhere else.
    static func needsTheDeviceRunner(askedFor name: String) -> Self {
        enabled(if: deviceRunAsks(for: name), "only a device run that asks for \(name) by name runs it")
    }

    /// A test whose figures are a measurement: it runs where it has a phone and an app of its own, the device
    /// runner's, or where the person measuring asks for it (`CRAFTBRIDGE_BASELINE` in the test's environment, which
    /// `xcodebuild test` passes on only as `TEST_RUNNER_CRAFTBRIDGE_BASELINE`), and never beside the suite's other
    /// tests in the gate, whose load would move its times and which it would load.
    static var measuresTheBaseline: Self {
        enabled(
            if: underTheDeviceRunner || ProcessInfo.processInfo.environment["CRAFTBRIDGE_BASELINE"] != nil,
            "only a device run or a run asked for measures the baseline")
    }
}

/// One stay of the app in the background that the device runner arranges when asked, counted by the system's
/// own notifications as the app leaves the foreground and comes back. A trip is complete once the app has
/// entered the background and become active after that, however many of each the system posts: a system
/// alert, for one, takes the app out of the active state and back without a trip, and a count held to exactly
/// one would never hold again.
@MainActor
final class BackgroundTrip {
    private(set) var entered = 0
    private(set) var returned = 0
    /// When the first notice that the app left the foreground came.
    private(set) var enteredAt: Date?
    private let seconds: Int

    /// Counts the notifications from now on; the runner keeps the app away for `seconds` once ``ask()`` is called.
    /// The center keeps the observers for the rest of the run, which count nothing once the trip is let go.
    init(seconds: Int) {
        self.seconds = seconds
        let center = NotificationCenter.default
        center.addObserver(forName: UIApplication.didEnterBackgroundNotification, object: nil, queue: .main) {
            [weak self] _ in
            MainActor.assumeIsolated {
                guard let self else { return }
                self.entered += 1
                self.enteredAt = self.enteredAt ?? Date()
                self.say("the app entered the background")
            }
        }
        center.addObserver(forName: UIApplication.didBecomeActiveNotification, object: nil, queue: .main) {
            [weak self] _ in
            MainActor.assumeIsolated {
                guard let self else { return }
                // Becoming active before the app has left is no return from the trip.
                if self.entered > 0 { self.returned += 1 }
                self.say("the app became active")
            }
        }
    }

    /// Says `what` happened, when, and the counts so far, so a trip that does not complete shows why.
    private func say(_ what: String) {
        print("\(what) at \(Date().timeIntervalSinceReferenceDate) (entered \(entered), active \(returned))")
        fflush(stdout)
    }

    /// Asks the runner, with the line it gave and the stay, for the trip to begin. An app that is not active by then
    /// fails its test in words that say what that is, since the phone may not bring such an app back in front.
    func ask() {
        #expect(
            UIApplication.shared.applicationState == .active,
            "before the trip something of the system's lay over the app, such as an alert, a call or the lock screen")
        print("\(backgroundRequest ?? "") for \(seconds) seconds")
        fflush(stdout)
    }

    /// Waits until the app has left the foreground, which takes the time the runner needs to launch its second
    /// app. Whether it did.
    func left() async -> Bool {
        await within(seconds: 120) { entered > 0 }
    }

    /// Waits until the app has come back, which takes the stay and the time the runner needs to launch the first
    /// app again. Whether it did.
    func cameBack() async -> Bool {
        await within(seconds: seconds + 120) { returned > 0 }
    }

    /// How many frames the export `headway` follows still had to make once the app had left the foreground,
    /// as its first report after leaving says: an export that then finishes made them after the app left.
    /// Zero when no report came after the app left, the export having ended first, or when the app never left.
    func framesCarried(by headway: Headway) -> UInt64 {
        guard let enteredAt, let report = headway.first(after: enteredAt) else { return 0 }
        return report.total - min(report.done, report.total)
    }

    /// Waits until the app has left the foreground and come back. Whether it did.
    func completed() async -> Bool {
        let away = await left()
        let back = await cameBack()
        return away && back
    }
}

/// A frame of a composition, one second in, at which its render stands still until ``letGo()``, so an export is still
/// under way for as long as a test needs it to be. The export's reports can hold no render: the engine's thread makes
/// them, and the frames are made on others.
///
/// The frame is the first to show a layer whose picture is a named pipe, and the open of a pipe waits for its other
/// end. The engine takes no picture from a pipe and leaves the layer out, so every frame is what it is without it.
///
/// While it stands, every other render of the process can stand still with it, another engine's too: they share their
/// threads, and each thread that comes to this frame or a later one waits here. So nothing may run beside a test that
/// holds one. The device runner runs one test at a time; anywhere else such a test needs `limitsTheWholeProcess`.
struct HeldFrame {
    private let pipe: String

    /// Adds the layer to `comp` of `engine`, the active composition when left out, with its file in `folder`.
    init(in comp: ItemReference?, of engine: EffectsEngine, folder: URL) async throws {
        let file = folder.appending(path: "held.png")
        pipe = file.path(percentEncoded: false)
        // Imported as a picture, since the engine imports nothing it cannot read.
        try picture(.clear, to: file)
        var layer: [JSONKey: JSONValue] = ["item": "held.png", "in": 1]
        layer["comp"] = comp?.jsonValue
        _ = try await engine.run([
            (command: "file.import", params: ["paths": [.string(pipe)]]),
            (command: "layer.addItem", params: .object(layer)),
        ])
        try FileManager.default.removeItem(at: file)
        try #require(mkfifo(pipe, 0o600) == 0, "no pipe could be made: errno \(errno)")
    }

    /// Lets the render go on, whether it stands at the frame or has yet to come to it, and every later render of the
    /// composition, which keeps the layer.
    func letGo() {
        // Opened for both, which waits for no one, and never closed, which costs a run one descriptor for each frame it
        // holds: with no writer left, the next render to open the pipe would wait for good.
        #expect(open(pipe, O_RDWR) >= 0, "the held frame could not be let go: errno \(errno)")
    }
}

/// What came of an export that was rendering as the app left the foreground.
struct Carried {
    let job: ExportJob
    let ending: Ending
    let headway: Headway
}

/// Has `start` begin an export of `comp`, the active composition when left out, sends the app to the background for
/// `seconds` once the export has made frames, and answers how it ended, with the app back in front. However long the
/// phone takes to send the app away, the export has frames left to make by then: its render stands at a
/// ``HeldFrame``, whose file is in `folder`, until the app has left.
@MainActor
func exportCarriedIntoTheBackground(
    _ comp: ItemReference? = nil, of engine: EffectsEngine, in folder: URL, for seconds: Int,
    _ start: (@escaping ProgressHandler) async throws -> ExportJob
) async throws -> Carried {
    let held = try await HeldFrame(in: comp, of: engine, folder: folder)
    let trip = BackgroundTrip(seconds: seconds)
    let headway = Headway()
    let job = try await start(headway.handler)
    #expect(await within(seconds: 60) { headway.done(at: Date()) > 0 }, "the export made a frame in the foreground")
    trip.ask()
    let left = await trip.left()
    held.letGo()
    let ending = try await Ending(job)
    #expect(left, "the app never left the foreground, and the export was held for it until the wait was over")
    if left { #expect(await trip.cameBack(), "the app came back to the foreground") }
    let carried = trip.framesCarried(by: headway)
    print("the export across the trip: \(ending), \(carried) frames still to make when the app left")
    #expect(carried > 0, "the export was still rendering once the app had left the foreground")
    return Carried(job: job, ending: ending, headway: headway)
}

/// The export of the active composition as a sequence of PNGs into `folder`, which it makes.
@MainActor
func exportingPictures(
    of engine: EffectsEngine,
    into folder: URL,
    progress: @escaping ProgressHandler = { _, _, _ in }
) async throws -> ExportJob {
    try FileManager.default.createDirectory(at: folder, withIntermediateDirectories: true)
    return try await engine.export(to: folder.appending(path: "card.png"), format: .png, progress: progress)
}

/// A composition of `seconds` at `width` by `height` and 30 frames a second, the engine's active one.
func addComp(of seconds: Int, width: Int = 1280, height: Int = 720, to engine: EffectsEngine) async throws {
    _ = try await engine.run([
        (
            command: "comp.new",
            params: [
                "name": "Card", "width": .number(Double(width)), "height": .number(Double(height)),
                "duration": .number(Double(seconds)), "frameRate": 30,
            ]
        ),
        (command: "layer.newSolid", params: ["comp": "Card", "name": "Background"]),
    ])
}

/// An export's progress reports as they came, so a test can say how far the export had come at a given
/// moment, and a line once a second saying where it is, so a run the system ends shows how far the export had
/// come, and whether it was still moving, when the app was stopped.
final class Headway: Sendable {
    /// One report: when it came, and `done` of `total`.
    struct Report: Sendable {
        let at: Date
        let done: UInt64
        let total: UInt64
    }

    private let kept = OSAllocatedUnfairLock(initialState: (reports: [Report](), said: Date.distantPast))

    /// The handler to give the export.
    var handler: ProgressHandler {
        { [kept] done, total, _ in
            let report = Report(at: Date(), done: done, total: total)
            let due = kept.withLock { kept in
                kept.reports.append(report)
                guard report.at.timeIntervalSince(kept.said) >= 1 else { return false }
                kept.said = report.at
                return true
            }
            guard due else { return }
            print("export progress \(done) of \(total) at \(report.at.timeIntervalSinceReferenceDate)")
            fflush(stdout)
        }
    }

    /// The frames done as the last report at or before `moment` says, or 0 when none came by then.
    func done(at moment: Date) -> UInt64 {
        kept.withLock { $0.reports.last { $0.at <= moment }?.done ?? 0 }
    }

    /// The first report that came after `moment`, or nil when none did.
    func first(after moment: Date) -> Report? {
        kept.withLock { $0.reports.first { $0.at > moment } }
    }
}

/// Waits until `condition` holds or `seconds` have passed.
@MainActor
func within(seconds: Int, _ condition: () -> Bool) async -> Bool {
    for _ in 0..<(seconds * 20) {
        if condition() { return true }
        try? await Task.sleep(for: .milliseconds(50))
    }
    return condition()
}

/// The real app's host, `UIKitHost`, that notes when each background task begins, is told the system is about
/// to stop the app, and ends, with the time of each.
final class RecordingHost: BackgroundHost, Sendable {
    /// What happened to the tasks, in order.
    struct Event: Sendable {
        let at: Date
        let what: String
    }

    private let real = UIKitHost()
    private let noted = OSAllocatedUnfairLock(initialState: [Event]())

    var notifications: NotificationCenter { real.notifications }

    /// The events so far.
    var events: [Event] { noted.withLock { $0 } }

    /// When the first event named `what` happened, or nil if none did.
    func time(of what: String) -> Date? { events.first { $0.what == what }?.at }

    private func note(_ what: String) {
        let event = Event(at: Date(), what: what)
        noted.withLock { $0.append(event) }
        // Said at once: the system may stop the app before the test reads the list.
        print("background task \(what) at \(event.at.timeIntervalSinceReferenceDate)")
        fflush(stdout)
    }

    @MainActor func beginTask(named name: String, onExpiry: @escaping @MainActor @Sendable () -> Void) -> Int? {
        let task = real.beginTask(named: name) { [self] in
            note("expired")
            onExpiry()
        }
        note(task == nil ? "refused" : "began")
        return task
    }

    @MainActor func endTask(_ token: Int) {
        note("ended")
        real.endTask(token)
    }
}

/// The adapter the engine renders on once a GPU that is starting has started, as its session records it, or nil
/// when it renders on the CPU.
@MainActor
func adapter(of engine: EffectsEngine) async throws -> JSONValue? {
    try await onceTheGPUStarted { try await engine.request("info", [:]) }.value(at: "/project/renderer/adapter")
}

/// An engine over `folders`, which no other test shares unless the caller names others, on `gpu`, with the
/// system as `host` has it; the container folder to put its files in, since the engine reads and writes only
/// inside it, which the caller removes (``removeRunFolder(_:)``); and the call that shuts the engine down.
@MainActor
func startedEngine(
    folders: Folders = .isolated(),
    host: any BackgroundHost = UIKitHost(),
    gpu: GpuChoice = .cpuOnly
) async throws -> (engine: EffectsEngine, container: URL, shutDown: @Sendable () async throws -> Void) {
    let container = URL(filePath: folders.container, directoryHint: .isDirectory)
    try FileManager.default.createDirectory(at: container, withIntermediateDirectories: true)
    let raw = try startEffectsEngine(folders: folders, gpu: gpu)
    return (EffectsEngine(engine: raw, host: host), container, { try await raw.shutDown() })
}

/// The counters `info` reports under `section`, in the order of `names`, each -1 when `info` does not report it.
func infoCounters(of engine: EffectsEngine, in section: String, _ names: [String]) async throws -> [Int] {
    let info = try await engine.request("info", [:])
    return names.map { name in
        guard case .number(let value)? = info.value(at: "/\(section)/\(name)") else { return -1 }
        return Int(value)
    }
}

/// What the hardware encoders and the software encoder behind them have done, as `info.encoding` counts it.
struct Encoding: CustomStringConvertible {
    let hardwarePictures: Int
    let softwarePictures: Int
    let fallbacks: Int
    /// The first frame the software encoder made in the latest switch, or nil before any.
    let lastFallbackFrame: Int?

    init(of engine: EffectsEngine) async throws {
        let counts = try await infoCounters(
            of: engine, in: "encoding", ["hardwarePictures", "softwarePictures", "fallbacks", "lastFallbackFrame"])
        (hardwarePictures, softwarePictures, fallbacks) = (counts[0], counts[1], counts[2])
        lastFallbackFrame = counts[3] < 0 ? nil : counts[3]
    }

    var description: String {
        "\(hardwarePictures) hardware pictures, \(softwarePictures) software pictures, \(fallbacks) fallbacks, "
            + "the latest switch at frame \(lastFallbackFrame.map(String.init) ?? "none")"
    }
}

/// How an export ended, and when: what it answered, or the `CraftError` it threw, which is the only way a job
/// fails.
struct Ending: CustomStringConvertible {
    /// The error the export failed with, or nil when it finished.
    let failure: CraftError?
    /// When the export's answer came.
    let at: Date

    init(_ job: ExportJob) async throws {
        do {
            _ = try await job.result
            failure = nil
        } catch let error as CraftError {
            failure = error
        }
        at = Date()
    }

    var description: String { failure.map { "failed with \($0)" } ?? "finished" }
}
