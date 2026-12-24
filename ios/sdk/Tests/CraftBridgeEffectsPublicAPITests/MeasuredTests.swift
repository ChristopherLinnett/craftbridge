// The comparison the door tests hold two makings of one scenario to, on answers written here as EffectCraft
// gives them: what two makings may differ in and still compare alike, and what still tells them apart. No
// engine runs.

import CraftBridge
import Testing

/// What `essential.instance` answers of the card's one instance, whose identity EffectCraft drew as
/// `identity`.
private func card(_ identity: Double) -> JSONValue {
    ["comp": 2, "layer": 53, "name": "Card", "instance": .number(identity)]
}

/// Whether each answer of one making compares alike with the other making's answer to the same call, the
/// answers held to each other in the order given, as the door tests hold them: each is the call's name, the
/// first making's answer and the other's.
private func alike(_ answers: [(call: String, made: JSONValue, other: JSONValue)]) -> [Bool] {
    var comparison = Comparison(by: Measured(by: []))
    return answers.map { answer in
        let (made, other) = comparison.comparable(answer.made, answer.other, of: answer.call)
        return made == other
    }
}

@Suite struct MeasuredTests {
    /// Two makings in one process name the same instances by different identities, the later making's
    /// drawn after the earlier's, and compare alike when each names its instances in the same pattern: an
    /// instance named twice in one step, then a new one in the next.
    @Test func instancesNamedInTheSamePatternCompareAlike() {
        let compared = alike([
            ("exec", card(10), card(23)),
            ("exec", card(10), card(23)),
            ("exec", card(12), card(25)),
        ])
        #expect(compared == [true, true, true])
    }

    /// An answer that names an instance an earlier answer of its making named, where the other making names
    /// a new one, differs; so does one that names a new instance where the other names the one before.
    @Test func anAnswerThatNamesAnotherInstanceDiffers() {
        #expect(alike([("exec", card(10), card(23)), ("exec", card(10), card(25))]) == [true, false])
        #expect(alike([("exec", card(10), card(23)), ("exec", card(12), card(23))]) == [true, false])
    }

    /// The identities a `run` answers in its steps, and those `comp.info` answers for its layers, are
    /// numbered with every other answer of their making's.
    @Test func theStepsOfARunAndTheLayersOfACompNameInstancesToo() {
        let run = { (identity: Double) -> JSONValue in
            [["command": "layer.addItem", "result": ["layer": 2, "instance": .number(identity)]]]
        }
        let info = { (identity: Double) -> JSONValue in
            ["id": 52, "layers": [["id": 53, "index": 1, "instance": .number(identity)]]]
        }
        let compared = alike([
            ("run", run(9), run(31)),
            ("exec", info(9), info(31)),
            ("exec", info(9), info(32)),
        ])
        #expect(compared == [true, true, false])
    }

    /// `template.open` answers under `instance` the identity of the instance it made, numbered with every
    /// other answer of its making's: a later answer naming that instance compares alike, and one naming
    /// another differs. The plug-in's other methods answer no identity, so a number there is compared as it is.
    @Test func theIdentityAnOpenAnswersIsNumberedWithTheOthers() {
        let open = { (identity: Double) -> JSONValue in ["comp": 52, "instance": .number(identity), "warnings": []] }
        #expect(alike([("template.open", open(10), open(23)), ("exec", card(10), card(23))]) == [true, true])
        #expect(alike([("template.open", open(10), open(23)), ("exec", card(11), card(23))]) == [true, false])
        #expect(alike([("template.setMedia", open(10), open(23))]) == [false])
    }

    /// Under `instance` only a number is an identity: a value of any other kind is compared as it is.
    @Test func aValueUnderTheKeyThatIsNoNumberIsComparedAsItIs() {
        #expect(alike([("exec", ["instance": nil], ["instance": 1])]) == [false])
        #expect(alike([("exec", ["instance": "1"], ["instance": 1])]) == [false])
        #expect(alike([("exec", ["instance": true], ["instance": false])]) == [false])
        #expect(alike([("exec", ["instance": true], ["instance": true])]) == [true])
    }

    /// The instances one answer names are numbered in the order of its keys, so two makings of one answer
    /// are numbered alike whatever order their dictionaries keep the keys in: here one is built with room
    /// for many more keys, and filled from the other end.
    @Test func oneAnswersInstancesAreNumberedInTheOrderOfItsKeys() {
        let keys = (0..<26).map { JSONKey("layer \($0)") }
        var made: [JSONKey: JSONValue] = [:]
        var other = [JSONKey: JSONValue](minimumCapacity: 1024)
        for (at, key) in keys.enumerated() {
            made[key] = ["instance": .number(Double(at + 1))]
        }
        for (at, key) in keys.enumerated().reversed() {
            other[key] = ["instance": .number(Double(at + 101))]
        }
        #expect(alike([("exec", .object(made), .object(other))]) == [true])
    }
}
