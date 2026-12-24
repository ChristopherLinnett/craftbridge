// A project keeps its media once iOS has moved the app, on the simulator through a real engine: an update
// gives the app's container and its bundle new paths, while the project names every medium by the path it
// had. The test lays out both folders itself and moves them, as installing the app over itself would.

import CraftBridge
import CraftBridgeEffects
import CraftBridgeEffectsConformance
import CraftBridgeFFI
import Foundation
import Testing

/// The folder this suite's containers and bundles are in, removed when the suite ends.
private let movedAppName = "movedapp"

@Suite(Removing(name: movedAppName)) struct MovedAppTests {
    /// The media of a template imported from the bundle lie in the staged folder, outside the project's own,
    /// so EffectCraft's own check cannot find them again: the open finds them where they are now, with no
    /// undo step and no unsaved change, and the card draws as it did when it was saved.
    @Test func aTemplateOfTheBundleIsWholeOnceTheAppHasMoved() async throws {
        let root = runFolder(movedAppName)
        let files = FileManager.default
        func folder(_ name: String) -> URL { root.appending(path: name, directoryHint: .isDirectory) }
        func started(_ container: URL, _ bundle: URL?) async throws -> EffectsEngine {
            try await EffectsEngine.start(folders: engineFolders(container: container, bundle: bundle), gpu: .cpuOnly)
        }
        let maker = try await started(folder("maker"), nil)
        let made = try await makeCardTemplate(maker, in: folder("maker"), width: 32, height: 18, seconds: 1)
        try await maker.shutDown()
        let (container, bundle) = (folder("container-1"), folder("install-1/Card.app"))
        for made in [container.appending(path: "Documents"), bundle] {
            try files.createDirectory(at: made, withIntermediateDirectories: true)
        }
        let bundled = bundle.appending(path: "card.ectemplate")
        try files.moveItem(at: made, to: bundled)
        let before = try await started(container, bundle)
        let card = try await before.templates.open(bundled)
        let shown = try await before.frame(comp: card.comp, at: 0)
        let saved = "Documents/card.ecproj"
        _ = try await before.file.saveAs(path: .string(container.appending(path: saved).path(percentEncoded: false)))
        try await before.shutDown()

        let (moved, updated) = (folder("container-2"), folder("install-2/Card.app"))
        try files.createDirectory(at: folder("install-2"), withIntermediateDirectories: true)
        try files.moveItem(at: container, to: moved)
        try files.moveItem(at: bundle, to: updated)
        let after = try await started(moved, updated)
        _ = try await after.file.open(path: .string(moved.appending(path: saved).path(percentEncoded: false)))
        #expect(try await after.footage.missing().value(at: "/missing") == .array([]))
        let summary = try await after.project.summary()
        #expect(summary.value(at: "/undo") == .array([]) && summary.value(at: "/dirty") == .bool(false), "\(summary)")
        #expect(try await after.frame(comp: card.comp, at: 0) == shown, "the card draws as it did when it was saved")
        try await after.shutDown()
    }
}
