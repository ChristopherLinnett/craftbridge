// An export carried into the background on the acceptance iPhone, which no fake host can stand in for: the app
// leaves the foreground while it renders, and what the system then does to it is the system's. Each export ends
// in a `CraftError` or finishes, never a crash; the background task's expiry cancels it before the system stops
// the app; and a GPU export is finished or cancelled with no GPU work submitted once Metal refuses it. And an export at
// the size that keeps the phone's GPU and its encoder busiest, over a movie that is already there.

import AVFoundation
import CraftBridge
import CraftBridgeEffects
import Foundation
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
        let reference = try fingerprints(ofFilesIn: kept)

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
            let written = try fingerprints(ofFilesIn: pictures)
            #expect(written.count == reference.count, "the export wrote every picture")
            let others = written.filter { reference[$0.key] != $0.value }.keys.sorted()
            #expect(
                others.isEmpty,
                "\(others.count) of \(reference.count) pictures are not the foreground's, \(others.first ?? "") to \(others.last ?? "")"
            )
        }
        #expect(try await adapter(of: engine) == device, "the engine renders on the GPU it had before the trip")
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
        #expect(encoding.hardwarePictures >= 120 && encoding.fallbacks == 0, "the phone's encoder made the movie")
        let track = try #require(try await AVURLAsset(url: movie).loadTracks(withMediaType: .video).first)
        #expect(try await track.load(.naturalSize) == CGSize(width: 3840, height: 2160))
        #expect(abs(try await seconds(of: movie) - 4) < 0.1, "the new movie is whole")
        #expect(rendering(in: folder).isEmpty, "the export left what it rendered in")
        try await shutDown()
    }
}
