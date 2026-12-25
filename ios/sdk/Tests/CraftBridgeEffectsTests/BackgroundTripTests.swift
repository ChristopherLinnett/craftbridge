// What a test that runs only when asked for by name reads of the run's arguments, and the frame a render is held at.

import CraftBridge
import CraftBridgeEffects
import Foundation
import Testing

@Suite @MainActor struct HeldFrameTests {
    @Test(.limitsTheWholeProcess)
    func aRenderStandsAtTheHeldFrameUntilItIsLetGoAndItsPicturesAreTheOnesItMakesWithoutIt() async throws {
        let (engine, folder, shutDown) = try await startedEngine()
        defer { removeRunFolder(folder) }
        try await addComp(of: 2, to: engine)
        let plain = folder.appending(path: "plain", directoryHint: .isDirectory)
        let began = Date()
        _ = try await exportingPictures(of: engine, into: plain).result
        let whole = Date().timeIntervalSince(began)
        let expected = try fingerprints(ofFilesIn: plain)

        let held = try await HeldFrame(in: nil, of: engine, folder: folder)
        let pictures = folder.appending(path: "held", directoryHint: .isDirectory)
        let export = try await exportingPictures(of: engine, into: pictures)
        // Longer than the export takes with nothing to hold it.
        try await Task.sleep(for: .seconds(2 * whole + 1))
        // The export draws each picture in a folder of its own beside the output and moves them only when the
        // whole sequence is whole, so what it has made so far is there, and nothing has reached the output yet.
        let made = rendering(in: pictures).count
        let waiting = try FileManager.default.contentsOfDirectory(
            at: pictures, includingPropertiesForKeys: nil, options: .skipsHiddenFiles
        )
        #expect((1...30).contains(made), "while it stands, only frames of the first second are made: \(made) of 60")
        #expect(waiting.isEmpty, "nothing of the sequence stands at its output while the render stands: \(waiting)")

        held.letGo()
        // The second begins once the frame was let go, and comes to it too: the composition keeps the layer.
        let later = folder.appending(path: "later", directoryHint: .isDirectory)
        for (export, pictures) in [(export, pictures), (try await exportingPictures(of: engine, into: later), later)] {
            // Required, since the end of an export that still stands never comes.
            try #require(
                await within(seconds: 60) { (try? fingerprints(ofFilesIn: pictures))?.count == expected.count },
                "a render stands at a frame that was let go")
            #expect(try await Ending(export).failure == nil, "the export finishes once its render is let go")
            #expect(try fingerprints(ofFilesIn: pictures) == expected, "every picture is the same")
        }
        try await shutDown()
    }
}

@Suite struct AskedByNameTests {
    @Test func aFilterThatIsTheNameAsksForIt() {
        #expect(askedByName("RealAppPhotosTests", in: ["host", "--no-parallel", "--filter", "RealAppPhotosTests"]))
        #expect(askedByName("RealAppPhotosTests", in: ["--filter", "RealApp", "--filter", "RealAppPhotosTests"]))
    }

    @Test func aRunWithNoFilterOrAnotherOneDoesNotAskForIt() {
        #expect(!askedByName("RealAppPhotosTests", in: ["host", "--no-parallel"]))
        #expect(!askedByName("RealAppPhotosTests", in: ["--filter", "MovieTracksTests"]))
        #expect(!askedByName("RealAppPhotosTests", in: ["--filter"]))
        #expect(!askedByName("RealAppPhotosTests", in: ["--skip", "RealAppPhotosTests"]))
        #expect(!askedByName("RealAppPhotosTests", in: ["RealAppPhotosTests"]))
    }

    @Test func aFilterThatReachesTheSuiteWithoutBeingItsNameDoesNotAskForIt() {
        // The filters other rounds run the device runner with, and every other way a filter takes the suite in.
        for filter in [
            "RealApp", "RealAppPhotos", "Photos", "RealAppPhotosTests|RealAppSpineTests", ".*RealAppPhotosTests.*",
            "RealAppPhotosTests/theRunningExamplesMovieWithSoundIsSavedToPhotosForAPersonToWatch()",
            "CraftBridgeEffectsTests.RealAppPhotosTests", "CraftBridgeEffectsTests", "realappphotostests",
            "RealAppPhotosTests ",
        ] {
            #expect(!askedByName("RealAppPhotosTests", in: ["--filter", filter]), "--filter \(filter) asks for it")
        }
    }

    @Test(.needsNoDeviceRunner)
    func theTraitLeavesTheTestOutOfARunThatIsNotTheRunnersEvenWhenItAsksByName() async throws {
        // Nothing in this run is the device runner's, which the trait and the test's own guard need before they
        // look at the arguments.
        #expect(!deviceRunAsks(for: "AskedByNameTests"), "a run with no runner asks for a test by name")
        let trait: ConditionTrait = .needsTheDeviceRunner(askedFor: "AskedByNameTests")
        #expect(try await trait.evaluate() == false, "a run with no runner left the test in")
    }
}
