// An export carried into the background on the acceptance iPhone, which no fake host can stand in for: the app
// leaves the foreground while it renders, and what the system then does to it is the system's. Each export ends
// in a `CraftError` or finishes, never a crash; the background task's expiry cancels it before the system stops
// the app; and a GPU export is finished or cancelled, and one that finishes has every picture as in front, since it
// takes none of the GPU's once the app is away. And an export at the size that keeps the phone's GPU and its encoder
// busiest, over a movie that is already there.

import AVFoundation
import CraftBridge
import CraftBridgeEffects
import CraftBridgeEffectsConformance
import Foundation
import QuartzCore
import Testing
import UIKit
import os

/// What EffectCraft says drew the pictures of `export`. It draws the first ones on both compositors, where it has the threads
/// to, and goes on with the faster, so an export of an engine that holds a GPU may be the CPU's.
private func compositor(of export: ExportJob) async throws -> String {
    guard case .string(let name) = try await export.result.value(at: "/rendered/0/timing/renderer") else {
        return "a compositor EffectCraft does not name"
    }
    return name
}

@Suite(.serialized) @MainActor struct RealAppExportTests {
    @Test(.needsTheDeviceRunner)
    func anExportRunningAsTheAppGoesToTheBackgroundFinishesOrEndsInACraftErrorAndTheEngineAnswersAfterIt() async throws
    {
        let (engine, folder, shutDown) = try await startedEngine()
        defer { removeRunFolder(folder) }
        try await addComp(of: 20, to: engine)
        let pictures = folder.appending(path: "away", directoryHint: .isDirectory)
        let carried = try await exportCarriedIntoTheBackground(of: engine, in: folder, for: 8) {
            try await exportingPictures(of: engine, into: pictures, progress: $0)
        }
        let written = try FileManager.default.contentsOfDirectory(atPath: pictures.path(percentEncoded: false)).count
        if carried.ending.failure == nil {
            #expect(written == 600, "a finished export wrote every picture: \(written)")
        }
        #expect(
            try await engine.request("info", [:]).value(at: "/engine") == "effectcraft",
            "the engine answers after the trip")
        try await shutDown()
    }

    @Test(.needsTheDeviceRunner)
    func theSystemsExpiryOfTheBackgroundTaskCancelsTheExportBeforeTheAppIsStopped() async throws {
        let host = RecordingHost()
        let (engine, folder, shutDown) = try await startedEngine(host: host)
        defer { removeRunFolder(folder) }
        // One movie of more frames than the app renders in the background before its time is up, so only
        // the cancel ends it, and one file, so the export is rendering when the warning comes: an export of
        // thousands of files can spend that long before its first frame.
        try await addComp(of: 200, to: engine)
        let carried = try await exportCarriedIntoTheBackground(of: engine, in: folder, for: 75) {
            try await engine.export(to: folder.appending(path: "long.mp4"), format: .h264, progress: $0)
        }
        let (began, expired, ended) = (host.time(of: "began"), host.time(of: "expired"), host.time(of: "ended"))
        print("the task's events: \(host.events.map { "\($0.what) at \($0.at.timeIntervalSince(began ?? $0.at))" })")

        #expect(began != nil, "the export ran under a background task")
        #expect(expired != nil, "the system told the app its time was up")
        #expect(carried.ending.failure == .Cancelled, "the expiry cancelled the export: \(carried.ending)")
        #expect(carried.job.isCancelled)
        if let expired, let ended {
            let done = carried.headway.done(at: expired)
            print("the export had made \(done) frames when the system's warning came")
            #expect(done > 0, "the export was rendering when the system's warning came")
            #expect(ended >= expired, "the task ended after the system's warning")
            #expect(
                ended.timeIntervalSince(expired) < 10,
                "the task ended \(ended.timeIntervalSince(expired)) s after the warning")
        } else {
            Issue.record("the task never ended")
        }
        try await shutDown()
    }

    @Test(.needsTheDeviceRunner)
    func aGpuExportCarriedIntoTheBackgroundFinishesWithEveryPictureOrIsCancelledAndTheGpuIsBackAfterIt() async throws {
        let (engine, folder, shutDown) = try await startedEngine(gpu: .preferred)
        defer { removeRunFolder(folder) }
        _ = try await engine.exec("file.openDemoProject")
        let device = try await adapter(of: engine)
        guard case .string = device else {
            Issue.record("the engine renders on the CPU, so no GPU export is carried into the background")
            return
        }
        let kept = folder.appending(path: "foreground", directoryHint: .isDirectory)
        let inFront = try await compositor(of: exportingPictures(of: engine, into: kept))

        let pictures = folder.appending(path: "away", directoryHint: .isDirectory)
        let carried = try await exportCarriedIntoTheBackground(of: engine, in: folder, for: 8) {
            try await exportingPictures(of: engine, into: pictures, progress: $0)
        }
        await engine.background.settled()
        #expect(engine.background.lastFailure == nil, "the engine's hand-over across the trip failed")
        if let failure = carried.ending.failure {
            #expect(
                failure == .Cancelled,
                "a GPU export that does not finish is cancelled, not refused by Metal: \(failure)")
        } else {
            let across = try await compositor(of: carried.job)
            print("the pictures were drawn by \(inFront), and across the trip by \(across)")
            try expectTheSamePictures(in: pictures, as: kept)
        }
        #expect(try await adapter(of: engine) == device, "the engine renders on the GPU it had before the trip")
        try await shutDown()
    }

    @Test(.needsTheDeviceRunner)
    func aGpuExportAt4KCarriedIntoTheBackgroundHasEveryPictureOfTheForegrounds() async throws {
        try await exportAt4KInFrontAndAway {
            try await exportingPictures(of: $0, into: $1, progress: $2)
        } compare: { _, away, foreground in
            try expectTheSamePictures(in: away, as: foreground)
        }
    }

    /// The phone's encoder makes the movie, and the system may take it from the app meanwhile.
    @Test(.needsTheDeviceRunner)
    func aGpuExportAt4KToAMovieCarriedIntoTheBackgroundHasEveryPictureOfTheForegrounds() async throws {
        let name = "card.mp4"
        try await exportAt4KInFrontAndAway { engine, folder, progress in
            try FileManager.default.createDirectory(at: folder, withIntermediateDirectories: true)
            return try await engine.export(
                to: folder.appending(path: name), format: .h264, progress: progress, extra: ["hardware": true])
        } compare: { engine, away, foreground in
            print("the encoders of both exports and any before them: \(try await Encoding(of: engine))")
            let (ours, theirs) = (away.appending(path: name), foreground.appending(path: name))
            #expect(abs(try await seconds(of: ours) - 2) < 0.1, "the movie is whole")
            for frame in 0..<60 {
                let psnr = try await lowestPSNR(
                    of: ours, against: theirs, atFrames: [frame],
                    reading: .stillsWithin(CGSize(width: 960, height: 540)))
                print("frame \(frame): \(psnr) dB")
                #expect(psnr > 45, "frame \(frame) is \(psnr) dB from the foreground's")
            }
        }
    }

    /// The system's callback that says the app has left holds nothing up while an export draws at 4K, though the engine
    /// hears in it that it is to use its GPU no more. The app stays in front, a stand-in for the system posting the
    /// notification, so the time is the callback's own.
    @Test(.needsTheDeviceRunner)
    func theCallbackOfAnAppThatLeavesReturnsWithinMillisecondsWhileAnExportDrawsAt4K() async throws {
        let host = FakeHost()
        let (engine, folder, shutDown) = try await startedEngine(host: host, gpu: .preferred)
        defer { removeRunFolder(folder) }
        let device = try await adapter(of: engine)
        try await addMoving4KComp(of: 2, to: engine)
        let headway = Headway()
        let job = try await exportingPictures(
            of: engine, into: folder.appending(path: "told", directoryHint: .isDirectory), progress: headway.handler)
        #expect(await within(seconds: 60) { headway.done(at: Date()) > 0 }, "the export made a picture")
        let took = ContinuousClock().measure { host.post(UIApplication.didEnterBackgroundNotification) }
        print("the callback returned after \(took), \(headway.done(at: Date())) pictures made")
        #expect(took < .milliseconds(50), "the callback took \(took)")
        let answer = try await job.result
        try expectDrawnOnTheGPU(answer)
        #expect(leftToTheCPU(answer) > 0, "the export drew every picture on the GPU")
        host.post(UIApplication.willEnterForegroundNotification)
        await engine.background.settled()
        #expect(try await adapter(of: engine) == device, "the engine renders on the GPU it had before")
        try await shutDown()
    }

    @Test(.needsTheDeviceRunner)
    func aGpuExportAt4KLeavesAnEarlierMovieInItsPlaceUntilItsOwnIsWhole() async throws {
        let (engine, folder, shutDown) = try await startedEngine(gpu: .preferred)
        defer { removeRunFolder(folder) }
        guard case .string = try await adapter(of: engine) else {
            Issue.record("the engine renders on the CPU, so no GPU export is made")
            return
        }
        let movie = folder.appending(path: "card.mp4")
        try await addComp(of: 4, width: 3840, height: 2160, to: engine)
        _ = try await engine.export(to: movie, format: .h264, extra: ["end": 1, "resolution": "quarter"]).result
        let earlier = try Data(contentsOf: movie)

        // The counts are the process's, so an earlier test's movies are in them.
        let before = try await Encoding(of: engine)
        // What stood at the output at each report, and how much of the new movie was drawn beside it by then.
        let seen = OSAllocatedUnfairLock(initialState: [(there: Data?, drawn: Int)]())
        let job = try await engine.export(
            to: movie, format: .h264,
            progress: { _, _, _ in
                let sizes = rendering(in: folder).compactMap {
                    try? $0.resourceValues(forKeys: [.fileSizeKey]).fileSize
                }
                let there = try? Data(contentsOf: movie)
                seen.withLock { $0.append((there, sizes.max() ?? 0)) }
            },
            extra: ["hardware": true])
        _ = try await job.result
        let new = try Data(contentsOf: movie)
        let reports = seen.withLock { $0 }
        let during = reports.filter { $0.drawn > 0 }
        let encoding = try await Encoding(of: engine)
        print(
            "4K over an earlier movie: \(reports.count) reports, \(during.count) as the new one grew to "
                + "\(during.map(\.drawn).max() ?? 0) bytes, \(new.count) bytes over \(earlier.count), \(encoding)")

        #expect(during.contains { $0.there == earlier }, "nobody looked at the output while the new movie grew")
        #expect(
            reports.allSatisfy { $0.there == earlier || $0.there == new },
            "the output held neither the earlier movie nor the new one, whole")
        #expect(
            encoding.hardwarePictures - before.hardwarePictures >= 120 && encoding.fallbacks == before.fallbacks,
            "the phone's encoder made the movie")
        let track = try #require(try await AVURLAsset(url: movie).loadTracks(withMediaType: .video).first)
        #expect(try await track.load(.naturalSize) == CGSize(width: 3840, height: 2160))
        #expect(abs(try await seconds(of: movie) - 4) < 0.1, "the new movie is whole")
        #expect(rendering(in: folder).isEmpty, "the export left what it rendered in")
        try await shutDown()
    }
}

/// Has `start` export a composition of 60 pictures at 4K into a folder, once in front and once as the app goes to the
/// background and comes back, has `compare` hold the second folder against the first, and expects the engine to have its
/// GPU again. At that size the phone's memory leaves an export one thread, on which the engine measures no compositor
/// against the other and draws on its GPU, so Metal would refuse what the export handed it while the app is away.
@MainActor
private func exportAt4KInFrontAndAway(
    _ start: (EffectsEngine, URL, @escaping ProgressHandler) async throws -> ExportJob,
    compare: (EffectsEngine, _ away: URL, _ foreground: URL) async throws -> Void
) async throws {
    let (engine, folder, shutDown) = try await startedEngine(gpu: .preferred)
    defer { removeRunFolder(folder) }
    let device = try await adapter(of: engine)
    try await addMoving4KComp(of: 2, to: engine)
    let foreground = folder.appending(path: "foreground", directoryHint: .isDirectory)
    try expectDrawnOnTheGPU(try await start(engine, foreground) { _, _, _ in }.result)

    let away = folder.appending(path: "away", directoryHint: .isDirectory)
    let carried = try await exportCarriedIntoTheBackground(of: engine, in: folder, for: 8) {
        try await start(engine, away, $0)
    }
    let answer = try await carried.job.result
    try expectDrawnOnTheGPU(answer)
    #expect(leftToTheCPU(answer) > 0, "the export drew every picture on the GPU, so the app was never away for one")
    try await compare(engine, away, foreground)

    await engine.background.settled()
    #expect(engine.background.lastFailure == nil, "the engine's hand-over across the trip failed")
    #expect(try await adapter(of: engine) == device, "the engine renders on the GPU it had before the trip")
    let layer = CAMetalLayer()
    layer.bounds = CGRect(x: 0, y: 0, width: 64, height: 64)
    #expect(try await engine.previewShown(into: layer) == .shown, "a preview is drawn on that GPU")
    try await shutDown()
}

/// How far EffectCraft lets a picture of its GPU compositor be from its CPU's at 8 bits a channel (`check` in its
/// `crates/gpu/src/tests.rs`): what an export may change by where the CPU takes over part way.
private let compositorsTolerance = Tolerance(levels: 1, allowedFraction: 0.003, cap: 4)

/// A composition of `seconds` at 4K, the engine's active one: a solid that moves with motion blur, under a blurred one
/// that begins a little after the first second. That one stands still, so the engine draws it once and keeps it for
/// every later picture: one drawn wrong would be wrong in all of them.
@MainActor
private func addMoving4KComp(of seconds: Int, to engine: EffectsEngine) async throws {
    try await addComp(of: seconds, width: 3840, height: 2160, to: engine)
    func solid(_ name: JSONValue, _ color: JSONValue) -> (command: String, params: JSONValue) {
        (command: "layer.newSolid", params: ["name": name, "color": color, "width": 1600, "height": 900])
    }
    func position(_ value: JSONValue, at time: Int) -> (command: String, params: JSONValue) {
        (
            command: "prop.addKey",
            params: ["layer": "Moving", "path": "transform/position", "time": .number(Double(time)), "value": value]
        )
    }
    _ = try await engine.run([
        solid("Moving", "#ff8040"), position([900, 1500], at: 0), position([2900, 700], at: seconds),
        (command: "layer.setSwitch", params: ["layers": ["Moving"], "switch": "motionBlur", "value": true]),
        (command: "comp.setSwitch", params: ["switch": "motionBlur", "value": true]),
        solid("Blurred", "#40ff80"), (command: "layer.timing", params: ["layers": ["Blurred"], "in": 1.2]),
        (command: "effect.apply", params: ["layers": ["Blurred"], "effect": "ec.blur.gaussian"]),
        (command: "prop.set", params: ["layer": "Blurred", "path": "effects/#1/blurriness", "value": 40]),
    ])
}

/// Expects an export's `answer` to say that the engine drew it on the GPU as it began.
private func expectDrawnOnTheGPU(_ answer: JSONValue, sourceLocation: SourceLocation = #_sourceLocation) throws {
    print("the export: \(answer.value(at: "/rendered/0/timingSummary")?.shown ?? "no timing")")
    let renderer = try #require(answer.value(at: "/rendered/0/timing/renderer")?.shown, sourceLocation: sourceLocation)
    #expect(renderer.contains("GPU"), "the export began on: \(renderer)", sourceLocation: sourceLocation)
}

/// How many pictures of an export the CPU drew because its GPU was gone, as its `answer` counts them.
private func leftToTheCPU(_ answer: JSONValue) -> Int {
    guard case .number(let pictures)? = answer.value(at: "/rendered/0/timing/gpu_fallback_frames") else { return 0 }
    return Int(pictures)
}

/// Holds the pictures of `folder` to those of `reference`: an export told part way to use the GPU no more has some of
/// either compositor, so its pictures may differ by what EffectCraft lets those two differ by, and by no more.
private func expectTheSamePictures(
    in folder: URL, as reference: URL, sourceLocation: SourceLocation = #_sourceLocation
) throws {
    let differ = try picturesThatDiffer(in: folder, from: reference)
    #expect(
        differ.isEmpty, "\(differ.count) pictures differ:\n\(differ.joined(separator: "\n"))",
        sourceLocation: sourceLocation)
}

/// The pictures of `folder` that are further from the picture of the same name in `reference` than EffectCraft lets
/// its two compositors be from each other, each with how far, and those only one of the two folders holds.
private func picturesThatDiffer(in folder: URL, from reference: URL) throws -> [String] {
    let (ours, theirs) = (try fingerprints(ofFilesIn: folder), try fingerprints(ofFilesIn: reference))
    return Set(ours.keys).union(theirs.keys).sorted().compactMap { name in
        guard let ours = ours[name], let theirs = theirs[name] else { return "\(name): only one export wrote it" }
        if ours == theirs { return nil }
        let failures = pixels(
            folder.appending(path: name), against: reference.appending(path: name), within: compositorsTolerance)
        return failures.isEmpty ? nil : "\(name): \(failures.joined(separator: "; "))"
    }
}
