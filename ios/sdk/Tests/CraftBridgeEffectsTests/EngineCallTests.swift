// What each fixed-shape call asks the engine: the method of the engine's table it sends, the keys it
// puts in the params, and the reply it hands back. Everything here runs against the fake handle.

import CraftBridge
import CraftBridgeEffects
import CraftBridgeFFI
import Foundation
import Testing

/// What the template fake's media setting answers unless a test says: `essential.set`'s answer.
private let setMediaAnswer: @Sendable () throws -> String = { #"{"control": 2, "item": 66}"# }

/// What the template fake's open answers unless a test says: the composition 12, its instance layer 3,
/// and no font warnings.
private let cardOpened = #"{"comp": 12, "instance": 3, "warnings": []}"#

/// The project identity the template fake's `info` answers unless a test says: one project that stands.
private let standingProject = #"{"projectEpoch": 1}"#

/// The template fake: opening answers `opened`, a media setting answers `setMedia`, `info` answers
/// `epoch`, the identity the open and each use read, and every other request answers `"done"`.
private func templateEngine(
    recording requests: Requests,
    opened: String = cardOpened,
    setMedia: @escaping @Sendable () throws -> String = setMediaAnswer,
    epoch: @escaping @Sendable () async -> String = { standingProject }
) -> EffectsEngine {
    let fake = FakeEngine(recording: requests)
    fake.answer = { method, _ in
        switch method {
        case "template.open": return opened
        case "template.setMedia": return try setMedia()
        case "info": return await epoch()
        default: return "\"done\""
        }
    }
    return EffectsEngine(engine: fake)
}

/// An `info` that answers `answer` once `template.open` has been asked, and the standing project before:
/// the project the open's ids came from is gone by the next request.
private func afterTheOpen(_ requests: Requests, _ answer: String) -> @Sendable () async -> String {
    { await requests.all.contains { $0.method == "template.open" } ? answer : standingProject }
}

extension Requests {
    /// What the template calls sent, in order, without the epoch reads the open and each use make through
    /// `info`: what each template test here pins.
    fileprivate var sent: [(method: String, params: JSONValue)] {
        all.filter { $0.method != "info" }
    }
}

/// The card the template fake opens.
private func openCard(
    recording requests: Requests = Requests(),
    setMedia: @escaping @Sendable () throws -> String = setMediaAnswer
) async throws -> TemplateInstance {
    try await templateEngine(recording: requests, setMedia: setMedia).templates.open(
        URL(fileURLWithPath: "/t/card.ectemplate")
    )
}

@Suite struct EngineCallTests {
    @Test func execSendsTheExecMethodWithItsCommand() async throws {
        let requests = Requests()
        let reply = try await engine(recording: requests).exec("layer.newText", params: ["text": "Hi"])
        #expect(reply == "done")
        #expect(await requests.method() == "exec")
        #expect(await requests.params() == ["command": "layer.newText", "params": ["text": "Hi"]])
    }

    @Test func runSendsTheRunMethodWithItsSteps() async throws {
        let requests = Requests()
        _ = try await engine(recording: requests).run([
            (command: "comp.new", params: ["name": "A"]),
            (command: "layer.newSolid", params: ["comp": 1]),
        ])
        #expect(await requests.method() == "run")
        let expected: JSONValue = [
            "steps": [
                ["command": "comp.new", "params": ["name": "A"]],
                ["command": "layer.newSolid", "params": ["comp": 1]],
            ]
        ]
        #expect(await requests.params() == expected)
    }

    @Test func propsSendsItsOwnMethodAndOnlyNamedKeys() async throws {
        let requests = Requests()
        _ = try await engine(recording: requests).props(layer: 3)
        #expect(await requests.method() == "props")
        #expect(await requests.params() == ["layer": 3, "flat": false])
    }

    @Test func getSendsItsOwnMethodAndThePropertyParams() async throws {
        let requests = Requests()
        _ = try await engine(recording: requests).get(path: "text/sourceText", layer: "Name")
        #expect(await requests.method() == "get")
        #expect(await requests.params() == ["layer": "Name", "path": "text/sourceText"])
    }

    @Test func setSendsTheValueOrTheExpression() async throws {
        let requests = Requests()
        let engine = engine(recording: requests)
        _ = try await engine.set("text/sourceText", to: "Sam", layer: "Name")
        _ = try await engine.set("position", expression: "[50, 50]", layer: 2)
        #expect(await requests.method(1) == "set")
        #expect(await requests.params(0) == ["layer": "Name", "path": "text/sourceText", "value": "Sam"])
        #expect(await requests.params(1) == ["layer": 2, "path": "position", "expression": "[50, 50]"])
    }

    @Test func frameSendsTheParamsTextAndTheFormatSeparately() async throws {
        let fake = FakeEngine()
        fake.frameReply = FrameBytes(width: 7, height: 5, format: .png, data: Data([1]))
        let bytes = try await EffectsEngine(engine: fake).frame(
            at: 1.0,
            maxSide: 64,
            transparent: true,
            format: .png
        )
        #expect(bytes == fake.frameReply)
        #expect(await fake.asked.method() == "frame")
        #expect(
            await fake.asked.params() == [
                "params": ["time": 1, "maxSide": 64, "transparent": true], "format": "png",
            ])
    }

    @Test func exportRunsTheExportMethodAndCarriesTheReply() async throws {
        let fake = FakeEngine()
        fake.answer = { _, _ in #"{"rendered": [{"output": "/tmp/out.mp4"}]}"# }
        let job = try await EffectsEngine(engine: fake).export(
            7,
            to: URL(fileURLWithPath: "/tmp/out.mp4"),
            format: .h264,
            extra: ["hardware": true]
        )
        let answer = try await job.result
        #expect(await fake.asked.method() == "export")
        #expect(
            await fake.asked.params() == ["hardware": true, "comp": 7, "output": "/tmp/out.mp4", "format": "h264"]
        )
        #expect(answer == ["rendered": [["output": "/tmp/out.mp4"]]])
    }

    @Test func replaySendsTheScriptAsOneText() async throws {
        let requests = Requests()
        _ = try await engine(recording: requests).replay("{\"start\": \"new\"}", keepGoing: true)
        #expect(await requests.method() == "replay")
        #expect(await requests.params() == ["script": "{\"start\": \"new\"}", "keepGoing": true])
    }

    @Test func timingsSendsItsOwnMethodAndOnlyNamedKeys() async throws {
        let requests = Requests()
        let engine = engine(recording: requests)
        _ = try await engine.timings(runs: 1)
        _ = try await engine.timings(time: 0.5, play: 12, gpu: true)
        #expect(await requests.method() == "timings")
        #expect(await requests.params(0) == ["runs": 1, "gpu": false])
        #expect(await requests.params(1) == ["time": 0.5, "play": 12, "gpu": true])
    }

    /// The engine's answer to `previewRequest`, its keys not in the order of their names, with the request's
    /// text as the engine writes it: a tenth of a microsecond as `1e-7`, which Swift's own writer spells `1e-07`.
    private static let previewAnswer = #"""
        {"contentHeight": 720, "request": {"transparent": true, "maxSide": 640, "time": 1e-7, "comp": "Main"}, \#
        "requestText": "{\"comp\":\"Main\",\"maxSide\":640,\"time\":1e-7,\"transparent\":true}", "contentWidth": 1280}
        """#

    @Test func previewRequestSendsItsOwnMethodAndOnlyNamedKeysAndAnswersWhatTheEngineWrote() async throws {
        let requests = Requests()
        let fake = FakeEngine(recording: requests)
        fake.answer = { _, _ in Self.previewAnswer }
        let engine = EffectsEngine(engine: fake)
        let answer = try await engine.previewRequest(.name("Main"), at: .nanoseconds(100), width: 640, height: 640)
        #expect(await requests.method() == "previewRequest")
        #expect(await requests.params() == ["comp": "Main", "time": 1e-7, "width": 640, "height": 640])
        #expect(
            answer.request == ["comp": "Main", "maxSide": 640, "time": 1e-7, "transparent": true])
        #expect(answer.contentWidth == 1280)
        #expect(answer.contentHeight == 720)
        // The text is the engine's, as it wrote it: Swift writes it again nowhere, so Android, which takes the
        // same text, answers the same one.
        #expect(answer.requestText == #"{"comp":"Main","maxSide":640,"time":1e-7,"transparent":true}"#)
        _ = try await engine.previewRequest(width: 1, height: 2)
        #expect(await requests.params(1) == ["width": 1, "height": 2])
    }

    @Test func previewRequestRefusesAnAnswerThatIsNotItsShape() async throws {
        for answer in [
            "null", #"{"request": {}, "requestText": "{}", "contentWidth": 1}"#,
            #"{"request": 1, "requestText": "1", "contentWidth": 1, "contentHeight": 2}"#,
            #"{"request": {}, "requestText": "{}", "contentWidth": 1.5, "contentHeight": 2}"#,
            #"{"request": {}, "contentWidth": 1, "contentHeight": 2}"#,
            #"{"request": {}, "requestText": {}, "contentWidth": 1, "contentHeight": 2}"#,
        ] {
            let fake = FakeEngine(recording: Requests())
            fake.answer = { _, _ in answer }
            await #expect(
                throws: CraftError.Internal(
                    detail: "the engine's `previewRequest` answered a document without a request and a pixel size")
            ) {
                try await EffectsEngine(engine: fake).previewRequest(width: 4, height: 4)
            }
        }
    }

    @Test func mcpPassesTheLineThroughAndTheReplyBack() async throws {
        let fake = FakeEngine()
        fake.mcpReply = #"{"jsonrpc": "2.0"}"#
        let engine = EffectsEngine(engine: fake)
        let line = #"{"jsonrpc": "2.0", "id": 1, "method": "tools/list"}"#
        #expect(try await engine.mcp(line) == #"{"jsonrpc": "2.0"}"#)
        #expect(await fake.asked.method() == "mcp")
        #expect(await fake.asked.params() == .string(line))
        // A line that needs no reply, such as a notification, answers none.
        fake.mcpReply = nil
        #expect(try await engine.mcp(#"{"jsonrpc": "2.0", "method": "notifications/initialized"}"#) == nil)
    }

    @Test func openingATemplateTakesTheInstanceFromTheAnswer() async throws {
        let requests = Requests()
        let card = try await templateEngine(
            recording: requests,
            opened: #"{"comp": 12, "instance": 3, "warnings": ["font Avenir is missing"]}"#
        ).templates.open(URL(fileURLWithPath: "/t/card.ectemplate"), values: ["Name": "Sam"])
        let sent = await requests.sent
        #expect(
            sent.first?.params == [
                "template": "/t/card.ectemplate",
                "values": ["Name": "Sam"],
            ])
        // The open is the one request it sends: the answer names the instance the settings that follow name.
        #expect(sent.map(\.method) == ["template.open"])
        #expect(card.comp == .number(12))
        #expect(card.warnings == ["font Avenir is missing"])
    }

    @Test func openingLeavesOutNoValuesKeyWhenNoneAreGiven() async throws {
        let requests = Requests()
        _ = try await openCard(recording: requests)
        #expect(await requests.sent.first?.params == ["template": "/t/card.ectemplate"])
    }

    @Test func anOpenAnswerWithoutACompositionIsRefused() async {
        await #expect(
            throws: CraftError.Internal(detail: "`template.open`: the answer named no composition")
        ) {
            _ = try await templateEngine(recording: Requests(), opened: "null").templates.open(
                URL(fileURLWithPath: "/t/card.ectemplate")
            )
        }
    }

    @Test func anOpenAnswerWithoutAnInstanceIsRefused() async {
        await #expect(
            throws: CraftError.Internal(detail: "`template.open`: the answer named no instance")
        ) {
            _ = try await templateEngine(recording: Requests(), opened: #"{"comp": 12}"#).templates.open(
                URL(fileURLWithPath: "/t/card.ectemplate")
            )
        }
    }

    @Test func anOpenTheEngineAnswersNoEpochForIsRefusedBeforeTheTemplateIsSent() async {
        let requests = Requests()
        await #expect(
            throws: CraftError.Internal(detail: "`info`: the answer named no project epoch")
        ) {
            _ = try await templateEngine(recording: requests, epoch: { "{}" }).templates.open(
                URL(fileURLWithPath: "/t/card.ectemplate")
            )
        }
        // Nothing was imported: the refusal came before the open was sent.
        #expect(await requests.sent.isEmpty)
    }

    /// The project is replaced as `template.open` answers, so the instance's ids are the old project's and
    /// every request after it reads the new one: the instance keeps the epoch its ids came from.
    @Test func anInstanceWhoseOpenAReplacementOvertookRefusesEveryUse() async throws {
        let requests = Requests()
        let card = try await templateEngine(
            recording: requests, epoch: afterTheOpen(requests, #"{"projectEpoch": 2}"#)
        ).templates.open(URL(fileURLWithPath: "/t/card.ectemplate"))
        await #expect(throws: CraftError.ProjectReplaced.self) { try await card.set("Name", "Sam") }
        await #expect(throws: CraftError.ProjectReplaced.self) {
            try await card.set("Photo", media: URL(fileURLWithPath: "/t/sam.png"))
        }
        #expect(await requests.sent.map(\.method) == ["template.open"])
    }

    @Test func aUseTheEngineAnswersNoEpochForIsTheEngineAnsweringBadly() async throws {
        let requests = Requests()
        let card = try await templateEngine(recording: requests, epoch: afterTheOpen(requests, "{}")).templates.open(
            URL(fileURLWithPath: "/t/card.ectemplate"))
        await #expect(throws: CraftError.Internal(detail: "`info`: the answer named no project epoch")) {
            try await card.set("Name", "Sam")
        }
    }

    /// A setting names the instance's own composition with its layer, so it reaches this card whichever
    /// composition the session has open by then.
    @Test func aPlainSettingNamesTheInstanceItsCompositionAndTheControl() async throws {
        let requests = Requests()
        let card = try await openCard(recording: requests)
        try await card.set("Name", "Sam")
        #expect(
            await requests.sent.last?.params == [
                "command": "essential.set",
                "params": ["comp": 12, "layer": 3, "control": "Name", "value": "Sam"],
            ])
    }

    @Test func aMediaSettingIsTheOneRequestThatSetsTheControlFromTheFile() async throws {
        let requests = Requests()
        let card = try await openCard(recording: requests)
        try await card.set("Photo", media: URL(fileURLWithPath: "/t/sam.png"))
        let sent = await requests.sent
        #expect(sent.map(\.method) == ["template.open", "template.setMedia"])
        #expect(sent.last?.params == ["comp": 12, "layer": 3, "control": "Photo", "path": "/t/sam.png"])
    }

    /// The engine's refusal of a media file reaches the caller as the engine made it: the SDK writes no
    /// words of its own.
    @Test func aMediaFileTheEngineRefusesIsRefusedInTheEnginesWords() async throws {
        let refusal = CraftError.CommandFailed(command: "file.import", detail: "the engine's own words", step: nil)
        let card = try await openCard(setMedia: { throw refusal })
        await #expect(throws: refusal) {
            try await card.set("Photo", media: URL(fileURLWithPath: "/t/sam.png"))
        }
    }

    @Test func renderingSendsTheTemplateMethodWithItsOutputRequest() async throws {
        let fake = FakeEngine()
        let job = try await EffectsEngine(engine: fake).templates.render(
            URL(fileURLWithPath: "/t/card.ectemplate"),
            values: ["Name": "Sam"],
            to: URL(fileURLWithPath: "/tmp/card.mp4"),
            format: .h264
        )
        _ = try await job.result
        #expect(await fake.asked.method() == "template.render")
        let expected: JSONValue = [
            "template": "/t/card.ectemplate",
            "output": ["output": "/tmp/card.mp4", "format": "h264"],
            "values": ["Name": "Sam"],
        ]
        #expect(await fake.asked.params() == expected)
    }

    /// An export's and a render's other fields never replace the file and the format the call types,
    /// as no generated call's `extra` replaces a typed key.
    @Test func anExtraFieldNeverReplacesATypedOne() async throws {
        let fake = FakeEngine()
        let engine = EffectsEngine(engine: fake)
        let stray: [String: JSONValue] = ["output": "/elsewhere.mov", "format": "prores", "fps": 12]
        let card = URL(fileURLWithPath: "/tmp/card.mp4")
        _ = try await engine.export(to: card, format: .h264, extra: stray).result
        _ = try await engine.templates.render(
            URL(fileURLWithPath: "/t/card.ectemplate"), to: card, format: .h264, extra: stray
        ).result
        let request: JSONValue = ["output": "/tmp/card.mp4", "format": "h264", "fps": 12]
        #expect(await fake.asked.params(0) == request)
        #expect(await fake.asked.params(1) == ["template": "/t/card.ectemplate", "output": request])
    }
}
