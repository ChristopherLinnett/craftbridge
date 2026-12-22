// The uses of an opened card, on the simulator through a real engine: a use before the instance goes is
// taken, and once its project is replaced each door is refused as the engine refuses the instance's own
// identity, not found and in the engine's words, and changes nothing; an open the engine refuses replaces
// nothing, and both doors still set the instance by its identity.

import CraftBridge
import CraftBridgeEffects
import Foundation
import Testing

/// The containers of this suite's engines, removed when the suite ends.
private let identityFoldersName = "templateidentity"

@Suite(Removing(name: identityFoldersName)) struct TemplateIdentityTests {
    @Test func aUseOfAnInstanceWhoseProjectWasReplacedIsRefusedAsTheEngineRefusesItsIdentity() async throws {
        let (engine, dir, card) = try await openedCard(identityFoldersName)
        // A use before the instance goes is taken: the control takes the value.
        try await card.set("Name", "Sam")
        #expect(try await controls(of: card, in: engine)["Name"] == .string("Sam"))
        // The identity the engine gave the instance, as the wrapper's one layer answers it.
        let wrapper = try await engine.exec("comp.info", params: ["comp": card.comp.jsonValue])
        guard case .object(let fields) = wrapper, case .array(let layers)? = fields["layers"],
            case .object(let layer)? = layers.first, let identity = layer["instance"]
        else {
            Issue.record("the wrapper answered no instance: \(wrapper)")
            return
        }
        _ = try await engine.file.newProject()
        let history = try await engine.exec("edit.history.list")
        // The engine's own refusal of that identity, asked through the generic door.
        var gone: CraftError?
        do {
            _ = try await engine.exec("essential.set", params: ["instance": identity, "control": "Name", "value": "x"])
        } catch let refusal as CraftError {
            gone = refusal
        }
        guard let gone, case .NotFound = gone else {
            Issue.record("the engine took a gone instance's identity: \(String(describing: gone))")
            return
        }
        await #expect(throws: gone) { try await card.set("Name", "Wilma") }
        await #expect(throws: gone) { try await card.set("Photo", media: dir.appending(path: "photo.png")) }
        // A file the import would refuse on its own does not answer in the gone instance's place.
        await #expect(throws: gone) { try await card.set("Photo", media: dir.appending(path: "none.png")) }
        #expect(try await engine.exec("edit.history.list") == history, "a refused use changed the project")
        try await engine.shutDown()
    }

    /// An open the engine refuses — of a file that is not there, one that holds no text, or one whose text is
    /// no project — leaves the project, its history and the card's controls as they were, and the card's
    /// identity still sets a control through `essential.set` and a media control through `template.setMedia`.
    @Test func aRefusedOpenLeavesALiveInstanceLive() async throws {
        let (engine, dir, card) = try await openedCard(identityFoldersName)
        let note = dir.appending(path: "note.txt")
        try Data("no project".utf8).write(to: note)
        let before = try await state(of: card, in: engine)
        for file in [dir.appending(path: "none.ecproj"), dir.appending(path: "photo.png"), note] {
            do {
                _ = try await engine.file.open(path: .string(file.path(percentEncoded: false)))
                Issue.record("\(file.path) opened")
            } catch CraftError.Io, CraftError.CommandFailed("file.open", _, _) {
                // The engine's own refusal of the file: any other error fails the test as it is thrown.
            }
            #expect(
                try await state(of: card, in: engine) == before, "the refused open of \(file.path) changed the project")
        }
        try await card.set("Name", "Sam")
        #expect(try await controls(of: card, in: engine)["Name"] == .string("Sam"))
        let shown = try await controls(of: card, in: engine)["Photo"]
        let blue = dir.appending(path: "blue.png")
        try picture(.blue, to: blue)
        try await card.set("Photo", media: blue)
        #expect(
            try await controls(of: card, in: engine)["Photo"] != shown, "the media control shows the file it was set to"
        )
        try await engine.shutDown()
    }
}
