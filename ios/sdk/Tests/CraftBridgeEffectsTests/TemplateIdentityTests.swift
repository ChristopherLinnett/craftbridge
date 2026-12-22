// A use of an opened card whose instance has gone, on the simulator through a real engine: a use before the
// instance goes is taken, and once its project is replaced each door is refused as the engine refuses the
// instance's own identity, not found and in the engine's words, and changes nothing.

import CraftBridge
import CraftBridgeEffects
import Foundation
import Testing

/// The containers of this suite's engines, removed when the suite ends.
private let identityFoldersName = "templateidentity"

@Suite(Removing(name: identityFoldersName)) struct TemplateIdentityTests {
    @Test func aUseOfAnInstanceWhoseProjectWasReplacedIsRefusedAsTheEngineRefusesItsIdentity() async throws {
        let folders = Folders.isolated(identityFoldersName)
        let engine = try await EffectsEngine.start(folders: folders, gpu: .cpuOnly)
        let dir = URL(filePath: folders.container, directoryHint: .isDirectory)
        let card = try await engine.templates.open(
            try await makeCardTemplate(engine, in: dir, width: 32, height: 18, seconds: 1)
        )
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
}
