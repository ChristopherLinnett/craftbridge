// The app really entering the background and returning, which only the device runner can arrange: a package's
// tests have no UI to press Home with and no XCTest to automate one, so a test that needs the app in the
// background prints the request the runner gave it and waits for the system's own notifications.

import CraftBridge
import CraftBridgeEffects
import Foundation
import QuartzCore
import Testing
import UIKit

@Suite(.serialized) @MainActor struct RealAppBackgroundTests {
    /// An engine started as the app leaves the foreground, whose GPU has a fresh install's shaders to compile, seconds
    /// of work, when the app enters the background moments later: it previews at once, gives the GPU up without waiting
    /// for the rest of them, renders on the CPU while the app is away and has its GPU once the app is back. Were iOS to
    /// end the app meanwhile, this run would end with it. Where an engine of the same install has compiled the shaders
    /// the GPU may have started by then, so the run says which it was.
    @Test(.needsTheDeviceRunner)
    func anEngineStartedAsTheAppLeavesGivesItsStartingGpuUpAndHasItOnceTheAppIsBack() async throws {
        let trip = BackgroundTrip(seconds: 6)
        trip.ask()
        #expect(await within(seconds: 120) { UIApplication.shared.applicationState != .active })
        let (engine, container, shutDown) = try await startedEngine(gpu: .preferred)
        defer { removeRunFolder(container) }
        _ = try await engine.exec("comp.new", params: ["name": "Card", "width": 64, "height": 64])
        _ = try await engine.exec("layer.newSolid", params: ["name": "Red", "color": "#ff0000"])
        let layer = CAMetalLayer()
        layer.bounds = CGRect(x: 0, y: 0, width: 64, height: 64)
        #expect(try await engine.previewShown(into: layer) == .shown)
        let leaving = try await engine.request("info", [:]).value(at: "/gpu")
        #expect(trip.entered == 0, "the app entered the background before the preview was drawn")
        print("as the app left, info.gpu said: \(leaving?.shown ?? "nothing")")

        #expect(await trip.left(), "the app entered the background after the request")
        await engine.background.settled()
        #expect(
            try await engine.request("info", [:]).value(at: "/gpu") == "the GPU was detached; renders run on the CPU",
            "the starting GPU was given up")
        let away = try await engine.frame(format: .png)
        #expect((away.width, away.height) == (64, 64), "a frame renders while the app is away")

        #expect(await trip.cameBack(), "the app came back to the foreground")
        await engine.background.settled()
        #expect(engine.background.lastFailure == nil, "the engine's hand-over across the trip failed")
        guard case .string = try await adapter(of: engine) else {
            Issue.record("the engine renders on the CPU after the trip")
            return
        }
        #expect(try await engine.previewShown(into: layer) == .shown)
        try await shutDown()
    }

    @Test(.needsTheDeviceRunner)
    func theAppEntersTheBackgroundAndReturnsWhenTheRunnerAsksAndAnEngineRendersOnItsGpuAgainAfterTheTrip()
        async throws
    {
        // The GPU, so the trip hands a real device over: the policy gives it up in the background and takes
        // it back on the return.
        let (engine, container, shutDown) = try await startedEngine(gpu: .preferred)
        defer { removeRunFolder(container) }
        let before = try await adapter(of: engine)
        let trip = BackgroundTrip(seconds: 6)
        guard case .string = before else {
            Issue.record("the engine renders on the CPU before the trip, so no GPU is handed over")
            return
        }

        trip.ask()
        #expect(await trip.left(), "the app entered the background after the request")
        #expect(await trip.cameBack(), "the app came back to the foreground")
        #expect(UIApplication.shared.applicationState == .active, "the app is active again")
        await engine.background.settled()
        #expect(engine.background.lastFailure == nil, "the engine's hand-over across the trip failed")
        #expect(try await adapter(of: engine) == before, "the engine renders on the GPU it had before the trip")
        try await shutDown()
    }
}
