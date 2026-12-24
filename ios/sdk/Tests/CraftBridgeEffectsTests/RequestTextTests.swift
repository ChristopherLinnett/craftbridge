// The text each kind of request reaches the engine as. A number's spelling and a string's escapes are part of what
// the engine is asked, and a request compared as a value holds however they are written, so they are held as text.

import CraftBridge
import CraftBridgeEffects
import Foundation
import Testing

/// One kind of request: the call that makes it last, and the text it is sent as, its keys in any order.
private struct Asked: Sendable, CustomTestStringConvertible {
    let testDescription: String
    let text: String
    let call: @Sendable (EffectsEngine) async throws -> Void

    init(_ kind: String, _ text: String, _ call: @escaping @Sendable (EffectsEngine) async throws -> Void) {
        testDescription = kind
        self.text = text
        self.call = call
    }
}

/// Every value a writer can spell in more than one way: a quote, a backslash, a slash, a line's end, a control
/// character, an accent spelt both ways and a letter outside the basic plane; a whole number, a fraction, numbers
/// spelt with an exponent and a negative zero; and the values that hold nothing.
private let odd: JSONValue = [
    "text": "\"a\\b/c\"\n\u{1}\u{7f} Caf\u{e9} Cafe\u{301} \u{1f600}",
    "numbers": [2, 0.1, -12.5, 1e-7, 1e21, 9_007_199_254_740_993, 5e-324, -0.0, 0.0003541895400970233],
    "others": [nil, true, false, [:], []],
]

/// ``odd`` as the engine is sent it.
private let oddText = [
    #"{"text":"\"a\\b\/c\"\n\u0001"#, "\u{7f} Caf\u{e9} Cafe\u{301} \u{1f600}",
    #"","numbers":[2,0.1,-12.5,1e-07,1e+21,9007199254740992,5e-324,-0,0.0003541895400970233],"#,
    #""others":[null,true,false,{},[]]}"#,
].joined()

private let card = URL(fileURLWithPath: "/t/card.ectemplate")
private let movie = URL(fileURLWithPath: "/tmp/card.mp4")

private let kinds: [Asked] = [
    Asked("exec", #"{"command":"layer.newText","params":\#(oddText)}"#) {
        _ = try await $0.exec("layer.newText", params: odd)
    },
    Asked(
        "a typed command",
        #"{"command":"layer.newText","params":"#
            + #"{"name":"Title","position":[10.5,0.1],"stray":[1,"x"],"text":"Hi\/there"}}"#
    ) {
        _ = try await $0.layer.newText(
            text: "Hi/there", name: "Title", position: Vec2(10.5, 0.1), extra: ["stray": [1, "x"]])
    },
    Asked(
        "a command that takes references", ##"{"command":"edit.splitLayer","params":{"layers":["Bg",2,"#1","@7"]}}"##
    ) {
        _ = try await $0.edit.splitLayer(layers: ["Bg", 2, .place(1), .id(7)])
    },
    Asked(
        "run",
        #"{"steps":[{"command":"comp.new","params":{"name":"A"}},"#
            + #"{"command":"layer.newSolid","params":\#(oddText)}]}"#
    ) {
        _ = try await $0.run([(command: "comp.new", params: ["name": "A"]), (command: "layer.newSolid", params: odd)])
    },
    Asked(
        "a batch",
        #"{"command":"engine.batch","params":{"atomic":false,"label":"Typed","#
            + #""steps":[{"command":"layer.newSolid","params":{"name":"Bg"}}]}}"#
    ) {
        _ = try await $0.engine.batchSteps(
            [RunStep("layer.newSolid", params: ["name": "Bg"])], label: "Typed", atomic: false)
    },
    Asked("props", #"{"comp":"Card","depth":2,"flat":true,"layer":3,"time":0.25}"#) {
        _ = try await $0.props(layer: 3, comp: "Card", flat: true, time: 0.25, depth: 2)
    },
    Asked("get", #"{"layer":"Name","path":"text\/sourceText","time":1}"#) {
        _ = try await $0.get(path: "text/sourceText", layer: "Name", at: 1)
    },
    Asked("set", #"{"layer":"Name","path":"transform\/position","value":[1,2.5]}"#) {
        _ = try await $0.set("transform/position", to: [1, 2.5], layer: "Name")
    },
    Asked("frame", #"{"comp":1,"frame":45,"maxSide":64,"scale":0.5,"time":1.5,"transparent":false}"#) {
        _ = try await $0.frame(comp: 1, at: 1.5, frame: 45, maxSide: 64, scale: 0.5)
    },
    Asked("previewRequest", #"{"comp":"Main","height":360,"time":1e-07,"width":640}"#) {
        _ = try await $0.previewRequest("Main", at: .nanoseconds(100), width: 640, height: 360)
    },
    Asked("export", #"{"comp":7,"format":"h264","fps":29.97,"hardware":true,"output":"\/tmp\/card.mp4"}"#) {
        _ = try await $0.export(7, to: movie, format: .h264, extra: ["fps": 29.97, "hardware": true]).result
    },
    Asked("template.open", #"{"template":"\/t\/card.ectemplate","values":{"Name":"Sam","Size":1.5}}"#) {
        _ = try await $0.templates.open(card, values: ["Name": "Sam", "Size": 1.5])
    },
    Asked("template.setMedia", #"{"instance":3,"control":"Photo","path":"\/t\/sam.png"}"#) {
        try await $0.templates.open(card).set("Photo", media: URL(fileURLWithPath: "/t/sam.png"))
    },
    Asked(
        "template.render",
        #"{"output":{"end":4,"output":"\/tmp\/card.mp4"},"template":"\/t\/card.ectemplate","values":{"Name":"Sam"}}"#
    ) {
        _ = try await $0.templates.render(card, values: ["Name": "Sam"], to: movie, extra: ["end": 4]).result
    },
    Asked("replay", #"{"keepGoing":true,"script":"{\"start\": \"new\"}\n"}"#) {
        _ = try await $0.replay("{\"start\": \"new\"}\n", keepGoing: true)
    },
    Asked("timings", #"{"comp":"Card","gpu":false,"play":12,"runs":3,"scale":0.25,"time":0.5}"#) {
        _ = try await $0.timings(comp: "Card", time: 0.5, scale: 0.25, runs: 3, play: 12)
    },
]

/// Holds `text` to `expected` byte for byte but for the order of an object's keys, which no writing fixes: every key and
/// value is spelt alike in the same place, and the two hold the same bytes, so neither holds more beside them.
private func expectSameText(_ text: String, _ expected: String) throws {
    #expect(text.utf8.sorted() == expected.utf8.sorted(), "sent \(text)")
    #expect(try spelt(text) == spelt(expected), "sent \(text)")
}

/// The JSON `text` with every key, string, number and word in it held as its own spelling, which the value it says does
/// not keep. A spelling is held in base 64, since two that differ in how an accent is composed are one `String`.
private func spelt(_ text: String) throws -> JSONValue {
    let spelling = /"(?:[^"\\]|\\.)*"|[^\s"{}\[\]:,]+/.matchingSemantics(.unicodeScalar)
    return try JSONValue(jsonText: text.replacing(spelling) { "\"\(Data($0.output.utf8).base64EncodedString())\"" })
}

@Suite struct RequestTextTests {
    @Test(arguments: kinds) private func aRequestIsSentAsTheTextItAlwaysWas(_ kind: Asked) async throws {
        let requests = Requests()
        let fake = FakeEngine(recording: requests)
        fake.answer = { method, _ in
            switch method {
            case "template.open": #"{"comp": 12, "instance": 3, "warnings": []}"#
            case "previewRequest": #"{"request": {}, "requestText": "{}", "contentWidth": 1, "contentHeight": 1}"#
            default: "null"
            }
        }
        try await kind.call(EffectsEngine(engine: fake))
        try expectSameText(try #require(await requests.texts.last), kind.text)
    }

    /// The request a preview's present carries, which reaches the engine through a call of its own.
    @Test func aPresentIsSentAsTheTextItAlwaysWas() throws {
        let request = engine(recording: Requests()).presentRequest(comp: "Card", at: .milliseconds(9))
        try expectSameText(try request.jsonText(), #"{"time":0.009,"comp":"Card"}"#)
    }

    /// Two texts of the same bytes are told apart by all but the order of an object's keys: how a number, an accent or a
    /// slash is spelt, whether a word is a string, and the order of an array.
    @Test func textIsTheSameOnlyWhereEverySpellingStandsInItsPlace() throws {
        #expect(try spelt(#"{"a":[1,"x"],"b":{"c":null,"d":2}}"#) == spelt(#"{"b":{"d":2,"c":null},"a":[1,"x"]}"#))
        for (one, other) in [
            ("[1e-07,1e+21]", "[1e-7,1e+021]"), ("[\"\u{e9}\",\"e\u{301}\"]", "[\"e\u{301}\",\"\u{e9}\"]"),
            ("[\"\u{301}\",\"\"]", "[\"\",\"\u{301}\"]"), (#"["\/","/"]"#, #"["/","\/"]"#), (#"["1",1]"#, #"[1,"1"]"#),
            ("[1,2]", "[2,1]"), (#"{"a":1,"b":2}"#, #"{"a":2,"b":1}"#),
        ] {
            #expect(one.utf8.sorted() == other.utf8.sorted(), "the control: \(one) and \(other) hold the same bytes")
            #expect(try spelt(one) != spelt(other), "\(one) and \(other)")
        }
    }
}
