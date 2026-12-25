// An export carried into the background on the acceptance iPhone, which no fake host can stand in for: the app
// leaves the foreground while it renders, and what the system then does to it is the system's. Each export ends
// in a `CraftError` or finishes, never a crash; the background task's expiry cancels it before the system stops
// the app; and a GPU export is finished or cancelled with no GPU work submitted once Metal refuses it.

import CraftBridge
import CraftBridgeEffects
import Foundation
import Testing
import UIKit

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
        _ = try await exportingPictures(of: engine, into: kept).result
        let reference = try fingerprints(ofFilesIn: kept)

        let pictures = folder.appending(path: "away", directoryHint: .isDirectory)
        let ending = try await exportCarriedIntoTheBackground(of: engine, in: folder, for: 8) {
            try await exportingPictures(of: engine, into: pictures, progress: $0)
        }.ending
        await engine.background.settled()
        #expect(engine.background.lastFailure == nil, "the engine's hand-over across the trip failed")
        if let failure = ending.failure {
            #expect(
                failure == .Cancelled,
                "a GPU export that does not finish is cancelled, not refused by Metal: \(failure)")
        } else {
            #expect(try fingerprints(ofFilesIn: pictures) == reference, "every picture is the foreground's")
        }
        #expect(try await adapter(of: engine) == device, "the engine renders on the GPU it had before the trip")
        try await shutDown()
    }
}
