// The generated steps: a step holds what the call of its command sends, for every command the conformance
// corpus runs, and `run` and the batch command run typed steps, and lists that mix them with hand-made ones,
// against a real engine.

import CraftBridge
import CraftBridgeEffects
import CraftBridgeEffectsConformance
import Foundation
import Testing

private let stepFolders = "typedsteps"

/// A command's typed call and its step, given the same arguments.
private typealias Spelling = (call: @Sendable (EffectsEngine) async throws -> JSONValue, step: RunStep)

private typealias Comp = EffectsEngine.CompCommands
private typealias Edit = EffectsEngine.EditCommands
private typealias File = EffectsEngine.FileCommands
private typealias Layer = EffectsEngine.LayerCommands
private typealias Essential = EffectsEngine.EssentialCommands
private typealias Prop = EffectsEngine.PropCommands

/// Every command the corpus's requests run, spelled as a call and as a step. The corpus names the commands:
/// a command it gains and this table lacks fails the test that reads both.
private let spellings: [String: Spelling] = [
    "comp.info": ({ try await $0.comp.info(comp: 1) }, Comp.infoStep(comp: 1)),
    "comp.new": (
        { try await $0.comp.new(name: "T3", width: 640, height: 360, frameRate: 30, duration: 3) },
        Comp.newStep(name: "T3", width: 640, height: 360, frameRate: 30, duration: 3)
    ),
    "comp.open": ({ try await $0.comp.open(comp: "First 2") }, Comp.openStep(comp: "First 2")),
    "edit.history.list": ({ try await $0.edit.history.list() }, EffectsEngine.EditHistoryCommands.listStep()),
    "edit.purgeUndo": ({ try await $0.edit.purgeUndo() }, Edit.purgeUndoStep()),
    "edit.undo": ({ try await $0.edit.undo(steps: 2) }, Edit.undoStep(steps: 2)),
    "editor.state": ({ try await $0.editor.state() }, EffectsEngine.EditorCommands.stateStep()),
    "effect.apply": (
        { try await $0.effect.apply(effect: "Gaussian Blur", layers: "Title") },
        EffectsEngine.EffectCommands.applyStep(effect: "Gaussian Blur", layers: "Title")
    ),
    "effect.plugins.load": (
        { try await $0.effect.plugins.load(path: "/p/probe.wasm") },
        EffectsEngine.EffectPluginsCommands.loadStep(path: "/p/probe.wasm")
    ),
    "essential.addMedia": (
        { try await $0.essential.addMedia(layer: "photo.png", name: "Photo") },
        Essential.addMediaStep(layer: "photo.png", name: "Photo")
    ),
    "essential.addProperty": (
        { try await $0.essential.addProperty(comp: 1, layer: "Name", path: "text/sourceText", name: "Name") },
        Essential.addPropertyStep(comp: 1, layer: "Name", path: "text/sourceText", name: "Name")
    ),
    "essential.exportTemplate": (
        { try await $0.essential.exportTemplate(comp: "Card", path: "/t/card.ectemplate") },
        Essential.exportTemplateStep(comp: "Card", path: "/t/card.ectemplate")
    ),
    "essential.instance": ({ try await $0.essential.instance(layer: 7) }, Essential.instanceStep(layer: 7)),
    "file.import": (
        { try await $0.file.import(paths: ["a.png"], sequence: false, extra: ["stray": true]) },
        File.importStep(paths: ["a.png"], sequence: false, extra: ["stray": true])
    ),
    "file.newProject": ({ try await $0.file.newProject() }, File.newProjectStep()),
    "file.open": ({ try await $0.file.open(path: "/t/a.ecproj") }, File.openStep(path: "/t/a.ecproj")),
    "file.openDemoProject": ({ try await $0.file.openDemoProject() }, File.openDemoProjectStep()),
    "file.save": ({ try await $0.file.save(path: "/t/a.ecproj") }, File.saveStep(path: "/t/a.ecproj")),
    "file.saveAs": ({ try await $0.file.saveAs(path: "/t/b.ecproj") }, File.saveAsStep(path: "/t/b.ecproj")),
    "layer.addItem": (
        { try await $0.layer.addItem(item: "photo.png", position: [76, 116]) },
        Layer.addItemStep(item: "photo.png", position: [76, 116])
    ),
    "layer.addMask": (
        { try await $0.layer.addMask(layer: "Plate", mode: "Subtract") },
        Layer.addMaskStep(layer: "Plate", mode: "Subtract")
    ),
    "layer.newSolid": (
        { try await $0.layer.newSolid(name: "Bg", width: 640) },
        Layer.newSolidStep(name: "Bg", width: 640)
    ),
    "layer.newText": (
        { try await $0.layer.newText(text: "Hello", name: "Title", position: Vec2(10, 20)) },
        Layer.newTextStep(text: "Hello", name: "Title", position: Vec2(10, 20))
    ),
    "layer.sceneEditDetection": (
        { try await $0.layer.sceneEditDetection(layer: "Inner", mode: .split) },
        Layer.sceneEditDetectionStep(layer: "Inner", mode: .split)
    ),
    "layer.setTrackMatte": (
        { try await $0.layer.setTrackMatte(layer: "Plate", matte: "Matte", kind: .luma) },
        Layer.setTrackMatteStep(layer: "Plate", matte: "Matte", kind: .luma)
    ),
    "layer.tree": (
        { try await $0.layer.tree(layer: "Plate", depth: 2) }, Layer.treeStep(layer: "Plate", depth: 2)
    ),
    "mask.selectVertices": (
        { try await $0.mask.selectVertices(vertices: [["layer": 28, "mask": 56, "index": 2]]) },
        EffectsEngine.MaskCommands.selectVerticesStep(vertices: [["layer": 28, "mask": 56, "index": 2]])
    ),
    "project.duplicate": (
        { try await $0.project.duplicate(items: [1]) }, EffectsEngine.ProjectCommands.duplicateStep(items: [1])
    ),
    "prop.addKey": (
        { try await $0.prop.addKey(layer: "Plate", path: "transform/opacity", time: 3, value: 50) },
        Prop.addKeyStep(layer: "Plate", path: "transform/opacity", time: 3, value: 50)
    ),
    "prop.get": (
        { try await $0.prop.get(layer: "Plate", path: "transform/opacity") },
        Prop.getStep(layer: "Plate", path: "transform/opacity")
    ),
    "prop.select": (
        { try await $0.prop.select(layer: "Plate", path: "transform/opacity", selectKeys: true) },
        Prop.selectStep(layer: "Plate", path: "transform/opacity", selectKeys: true)
    ),
    "prop.set": (
        { try await $0.prop.set(layer: "Box", path: "transform/opacity", value: 50) },
        Prop.setStep(layer: "Box", path: "transform/opacity", value: 50)
    ),
    "prop.setExpression": (
        { try await $0.prop.setExpression(layer: "Plate", path: "transform/rotation", expression: "nope") },
        Prop.setExpressionStep(layer: "Plate", path: "transform/rotation", expression: "nope")
    ),
    "renderQueue.add": (
        { try await $0.renderQueue.add(comp: 1, format: .h264) },
        EffectsEngine.RenderQueueCommands.addStep(comp: 1, format: .h264)
    ),
    "renderQueue.setRender": (
        { try await $0.renderQueue.setRender(item: 1, render: true) },
        EffectsEngine.RenderQueueCommands.setRenderStep(item: 1, render: true)
    ),
    "time.set": ({ try await $0.time.set(time: 1) }, EffectsEngine.TimeCommands.setStep(time: 1)),
    "track.mask": (
        { try await $0.track.mask(layer: "Inner 2", method: .position) },
        EffectsEngine.TrackCommands.maskStep(layer: "Inner 2", method: .position)
    ),
    // The two the issue names beside `comp.open`, with an enum key and with a list of references.
    "edit.splitLayer": ({ try await $0.edit.splitLayer(layers: ["Bg"]) }, Edit.splitLayerStep(layers: ["Bg"])),
    "keys.select": (
        { try await $0.keys.select(keys: [1, 2], timeBase: .layer, extra: ["stray": 1]) },
        EffectsEngine.KeysCommands.selectStep(keys: [1, 2], timeBase: .layer, extra: ["stray": 1])
    ),
]

/// Every command a request of the corpus runs, directly or as a step of a `run`.
private func corpusCommands() throws -> Set<String> {
    var commands: Set<String> = []
    for scenario in try Corpus(file: Corpus.file).scenarios {
        for case .request(let method, let params, _, _, _) in scenario.steps.flatMap(\.calls) {
            switch (method, params) {
            case ("exec", .object(let fields)):
                if case .string(let id)? = fields["command"] { commands.insert(id) }
            case ("run", .object(let fields)):
                guard case .array(let steps)? = fields["steps"] else { continue }
                for case .object(let step) in steps {
                    if case .string(let id)? = step["command"] { commands.insert(id) }
                }
            default: break
            }
        }
    }
    return commands
}

@Suite(Removing(name: stepFolders)) struct TypedStepsTests {
    @Test func everyCommandTheCorpusRunsHasAStepThatSendsWhatItsCallSends() async throws {
        let commands = try corpusCommands()
        #expect(commands.count > 20, "the corpus names its commands: \(commands.count)")
        #expect(
            commands.subtracting(spellings.keys).isEmpty,
            "commands with no spelling: \(commands.subtracting(spellings.keys))")
        for (id, spelling) in spellings {
            let requests = Requests()
            _ = try await spelling.call(engine(recording: requests))
            #expect(await requests.all.count == 1, "\(id) makes one request")
            #expect(await requests.method() == "exec", "\(id)")
            #expect(
                ["command": .string(spelling.step.command), "params": spelling.step.params]
                    == (await requests.params()), "\(id): the step carries what the call sends")
            #expect(spelling.step.command == id, "\(id)")
        }
    }

    @Test func aRunOfTypedStepsAndAListMixingThemAreRunByTheEngine() async throws {
        let engine = try await EffectsEngine.start(folders: .isolated(stepFolders), gpu: .cpuOnly)
        let typed = try await engine.run([
            Comp.newStep(name: "Steps", width: 320, height: 180, frameRate: 30, duration: 2),
            Layer.newSolidStep(name: "Bg", color: .hex("#cc4d1a")),
            Comp.openStep(comp: "Steps"),
        ])
        #expect(
            try ranCommands(typed) == ["comp.new", "layer.newSolid", "comp.open"], "every typed step ran, in order")
        let mixed = try await engine.run([
            Layer.newTextStep(text: "Hello", name: "Title"),
            RunStep("layer.newSolid", params: ["name": "Second"]),
            Prop.setStep(layer: "Title", path: "transform/opacity", value: 40),
        ])
        #expect(
            try ranCommands(mixed) == ["layer.newText", "layer.newSolid", "prop.set"],
            "a list that mixes typed and untyped steps ran whole, in order")
        try await engine.shutDown()
    }

    @Test func theBatchCommandTakesTypedStepsAsOneUndoStep() async throws {
        let engine = try await EffectsEngine.start(folders: .isolated(stepFolders), gpu: .cpuOnly)
        let reply = try await engine.engine.batchSteps(
            [
                Comp.newStep(name: "Batch", width: 320, height: 180, frameRate: 30, duration: 2),
                RunStep("layer.newSolid", params: ["name": "Bg"]),
            ],
            label: "Typed"
        )
        #expect(try batchResultCount(reply) == 2)
        let states = try await engine.edit.history.list()
        #expect(try historyLabels(states).contains("Typed"), "the batch is one undo step named as asked")
        try await engine.shutDown()
    }
}

/// The field `key` of an object reply, or the reply's shape named when it is no object holding it.
private func field(_ key: JSONKey, of reply: JSONValue) throws -> JSONValue {
    guard case .object(let fields) = reply, let value = fields[key] else { throw ReplyShape(reply: reply) }
    return value
}

private func items(_ key: JSONKey, of reply: JSONValue) throws -> [JSONValue] {
    guard case .array(let items) = try field(key, of: reply) else { throw ReplyShape(reply: reply) }
    return items
}

/// The commands a `run` answered for, in order: its reply is the list of its steps' replies.
private func ranCommands(_ reply: JSONValue) throws -> [String] {
    guard case .array(let replies) = reply else { throw ReplyShape(reply: reply) }
    return try replies.map { step in
        guard case .string(let command) = try field("command", of: step) else { throw ReplyShape(reply: step) }
        return command
    }
}

/// How many results a batch answered.
private func batchResultCount(_ reply: JSONValue) throws -> Int {
    try items("results", of: reply).count
}

/// The labels of the undo states an `edit.history.list` answered.
private func historyLabels(_ reply: JSONValue) throws -> [String] {
    try items("states", of: reply).map { state in
        guard case .string(let label) = try field("label", of: state) else { throw ReplyShape(reply: state) }
        return label
    }
}

private struct ReplyShape: Error { let reply: JSONValue }
