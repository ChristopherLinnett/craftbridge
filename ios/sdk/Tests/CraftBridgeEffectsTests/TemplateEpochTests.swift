// Uses of an opened card after its project was replaced, on the simulator through a real engine: the
// epoch every state read answers pins an instance to its project, the same use before a replacement is
// taken as today, and a replaced project refuses each door by name and sends nothing.

import CraftBridge
import CraftBridgeEffects
import CraftBridgeFFI
import Foundation
import Testing

/// The containers of this suite's engines, removed when the suite ends.
private let epochFoldersName = "templateepoch"

/// The sentence a refused use answers with, pinned word for word beside Kotlin's.
private let replacedWords =
    "the project this instance was opened in has been replaced: the ids it holds now name another project's items, or nothing"

@Suite(Removing(name: epochFoldersName)) struct TemplateEpochTests {
    @Test func aUseAfterTheProjectWasReplacedNamesTheReplacementAndSendsNothing() async throws {
        let folders = Folders.isolated(epochFoldersName)
        let engine = try await EffectsEngine.start(folders: folders, gpu: .cpuOnly)
        let dir = URL(filePath: folders.container, directoryHint: .isDirectory)
        let card = try await engine.templates.open(
            try await makeCardTemplate(engine, in: dir, width: 32, height: 18, seconds: 1)
        )
        // The same use before any replacement is taken as today: the control takes the value.
        try await card.set("Name", "Sam")
        #expect(try await controls(of: card, in: engine)["Name"] == .string("Sam"))
        _ = try await engine.file.newProject()
        let untouched = try await engine.exec("edit.history.list")
        // The text door refuses by name, in the pinned sentence, and sends nothing: the new project's
        // history stands as it stood before the refusal.
        do {
            try await card.set("Name", "Wilma")
            Issue.record("a use after the replacement was taken")
        } catch let refusal as CraftError.ProjectReplaced {
            #expect(refusal.errorDescription == replacedWords, "refused as \(refusal.errorDescription ?? "")")
        }
        #expect(try await engine.exec("edit.history.list") == untouched, "the refused use sent something")
        // The media door refuses the same way, before its file is ever looked at.
        await #expect(throws: CraftError.ProjectReplaced.self) {
            try await card.set("Photo", media: dir.appending(path: "none.png"))
        }
        #expect(try await engine.exec("edit.history.list") == untouched, "the refused media use sent something")
        try await engine.shutDown()
    }
}
