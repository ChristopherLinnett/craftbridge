// A card's media control refusing a file on the simulator, through a real engine: a file that does not
// import, and one that imports as no footage, are refused in the template runner's words, and the card's
// project, controls and history stay as they were.

import CraftBridge
import CraftBridgeEffects
import CraftBridgeFFI
import Foundation
import Testing

/// The containers of this suite's engines, removed when the suite ends.
private let mediaFoldersName = "templatemedia"

@Suite(Removing(name: mediaFoldersName)) struct TemplateMediaTests {
    @Test func aMediaFileThatDoesNotImportIsRefusedInTheRunnersWordsAndChangesNothing() async throws {
        let (engine, dir, card) = try await openedCard(mediaFoldersName)
        let missing = dir.appending(path: "none.png")
        let empty = dir.appending(path: "empty", directoryHint: .isDirectory)
        try FileManager.default.createDirectory(at: empty, withIntermediateDirectories: false)
        let before = try await state(of: card, in: engine)
        #expect(before.count == 3, "the state reads")
        let refusals = [
            (missing, "control `Photo`: cannot import \(missing.path(percentEncoded: false)): "),
            (empty, "control `Photo`: \(empty.path(percentEncoded: false)) did not import as footage"),
        ]
        for (file, words) in refusals {
            do {
                try await card.set("Photo", media: file)
                Issue.record("\(file.path) was taken")
            } catch CraftError.CommandFailed(let command, let detail, let step) {
                #expect(command == "file.import" && step == nil, "\(file.path): refused by \(command)")
                #expect(detail.hasPrefix(words), "\(file.path): refused as \(detail)")
                #expect(file != empty || detail == words, "\(file.path): refused as \(detail)")
            }
            #expect(try await state(of: card, in: engine) == before, "the refusal of \(file.path) changed the project")
        }
        try await engine.shutDown()
    }
}
