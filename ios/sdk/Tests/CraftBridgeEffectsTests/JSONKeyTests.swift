// An object's keys, told apart by their Unicode scalars wherever an object is read, built, looked in or sent: two
// spellings that Swift's `String` takes for one are two keys to the engine.

import CraftBridge
import CraftBridgeEffects
import Foundation
import Testing

/// One letter spelt as one scalar, and as an `e` with a combining accent: one `String` and two keys.
private let composed = "\u{e9}"
private let decomposed = "e\u{301}"

/// An object holding both, as an engine writes one.
private let bothText = "{\"\(composed)\":1,\"\(decomposed)\":2}"

/// The members of `value`, or none when it is no object.
private func members(_ value: JSONValue?) -> [JSONKey: JSONValue] {
    if case .object(let members)? = value { members } else { [:] }
}

/// Whether `value` is an object of the two keys, each with its own value.
private func holdsBoth(_ value: JSONValue?) -> Bool {
    let held = members(value)
    return held.count == 2 && held[JSONKey(composed)] == 1 && held[JSONKey(decomposed)] == 2
}

/// Whether `text` writes the object of the two keys, in either order, scalar for scalar.
private func writesBoth(_ text: String) -> Bool {
    let other = "{\"\(decomposed)\":2,\"\(composed)\":1}"
    return [bothText, other].contains { $0.utf8.elementsEqual(text.utf8) }
}

@Suite struct JSONKeyTests {
    /// The control: were the two spellings not one `String`, every other test here would hold of any key.
    @Test func theTwoSpellingsAreOneStringAndTwoKeys() {
        #expect(composed == decomposed)
        #expect(JSONKey(composed) != JSONKey(decomposed))
        #expect(JSONKey(composed) == JSONKey("\u{e9}") && JSONKey(composed).hashValue == JSONKey("\u{e9}").hashValue)
        #expect(Set([JSONKey(composed), JSONKey(decomposed), JSONKey(composed)]).count == 2)
        // The Kelvin sign reads as a K, and two marks on one letter read alike in either order.
        #expect(JSONKey("\u{212a}") != "K")
        #expect(JSONKey("a\u{323}\u{307}") != JSONKey("a\u{307}\u{323}"))
    }

    /// Keys hash apart as they compare apart, those that are one `String` too, for which a `String` has one hash: with
    /// one for all, each member of an object would be looked for among all the others. Keys that are equal hash alike,
    /// whatever holds their text, and where one key ends is hashed with it.
    @Test func keysHashApartAsTheyCompareApart() {
        let spellings = (0..<32).map { spelling in
            (0..<5).map { spelling >> $0 & 1 == 0 ? composed : decomposed }.joined()
        }
        #expect(Set(spellings).count == 1, "the control: the spellings are one `String`")
        #expect(Set(spellings.map { JSONKey($0).hashValue }).count == spellings.count)
        for spelling in spellings {
            #expect(JSONKey(NSString(string: spelling) as String).hashValue == JSONKey(spelling).hashValue)
        }
        #expect([JSONKey("ab"), "c"].hashValue != [JSONKey("a"), "bc"].hashValue)
    }

    @Test func aKeyIsItsTextAndALiteralIsAKey() {
        #expect(JSONKey(decomposed).text.utf8.elementsEqual(decomposed.utf8))
        #expect("\(JSONKey("name"))" == "name")
        let at = 3
        #expect("layer \(at)" as JSONKey == JSONKey("layer 3"))
    }

    /// The order is the scalars', in which `String`'s own would put the Kelvin sign at the K and leave the two
    /// spellings unordered.
    @Test func keysAreOrderedByTheirScalars() {
        let keys: [JSONKey] = ["\u{212a}", "Z", JSONKey(composed), "a", JSONKey(decomposed), "K", ""]
        #expect(keys.sorted() == ["", "K", "Z", "a", JSONKey(decomposed), JSONKey(composed), "\u{212a}"])
    }

    /// The name opens with a byte order mark, which the engine writes as it is for a layer an app named so.
    @Test func aReplyKeepsBothSpellingsAndIsWrittenBackWithBoth() async throws {
        let requests = Requests()
        let fake = FakeEngine(recording: requests)
        fake.answer = { _, _ in "{\"name\":\"\u{FEFF}Title\",\"values\":[\(bothText)]}" }
        let engine = EffectsEngine(engine: fake)
        let replies = [try await engine.request("info", [:]), try await engine.job("export", [:]).result]
        for reply in replies {
            #expect(members(reply)["name"] == "\u{FEFF}Title")
            guard case .array(let values)? = members(reply)["values"], let both = values.first else {
                Issue.record("the reply holds no values: \(reply)")
                continue
            }
            #expect(holdsBoth(both))
            #expect(writesBoth(try both.jsonText()))
        }
    }

    /// Every way an app hands an object over: a literal, a dictionary of keys, a command's untyped keys and a
    /// template's values, whose names a template's author writes.
    @Test func anObjectAnAppBuildsIsSentWithBothSpellings() async throws {
        let literal: JSONValue = ["\u{e9}": 1, "e\u{301}": 2]
        var built: [JSONKey: JSONValue] = [:]
        built[JSONKey(composed)] = 1
        built[JSONKey(decomposed)] = 2
        #expect(holdsBoth(literal) && holdsBoth(.object(built)))
        #expect(writesBoth(try literal.jsonText()))

        let requests = Requests()
        let engine = engine(recording: requests)
        _ = try await engine.time.forward10(extra: built)
        _ = try await engine.run([RunStep("time.forward10", params: literal)])
        _ = try await engine.templates.render(
            URL(fileURLWithPath: "/t/card.ectemplate"), values: built, to: URL(fileURLWithPath: "/tmp/card.mp4")
        ).result
        let sent = await requests.all.map(\.params)
        try #require(sent.count == 3)
        #expect(holdsBoth(members(sent[0])["params"]))
        guard case .array(let steps)? = members(sent[1])["steps"] else {
            Issue.record("the run sent no steps: \(sent[1])")
            return
        }
        #expect(holdsBoth(members(steps.first)["params"]))
        #expect(holdsBoth(members(sent[2])["values"]))
    }

    /// A lookup finds the member under the very scalars it names and no other, a call's typed keys among them: an
    /// untyped key spelt with the Kelvin sign, which reads as a K, is no `selectKeys`, and both are sent.
    @Test func aLookupNamesAKeyByItsScalars() async throws {
        let one = members(try JSONValue(jsonText: "{\"\(composed)\":1}"))
        #expect(one[JSONKey(composed)] == 1 && one[JSONKey(decomposed)] == nil)

        let requests = Requests()
        let stray: [JSONKey: JSONValue] = ["select\u{212a}eys": 1, "path": "stray"]
        _ = try await engine(recording: requests).prop.select(layer: 2, path: "p", selectKeys: true, extra: stray)
        let sent = members(await requests.params())["params"]
        #expect(sent == ["layer": 2, "path": "p", "selectKeys": true, "select\u{212a}eys": 1])
    }

    /// A key written twice is one key, and keeps the value a dictionary literal gives it last.
    @Test func aKeyWrittenTwiceKeepsItsLastValue() {
        #expect(["a": 1, "b": 2, "a": 3] as JSONValue == ["a": 3, "b": 2])
    }

    /// A `Decoder` and an `Encoder` name a member by a `String`, so neither can keep both: what is read holds one,
    /// and what would be written with one is refused.
    @Test func aCoderThatNamesAMemberByAStringKeepsOneSpellingAndNeverWritesOneForTwo() throws {
        let read = try JSONDecoder().decode(JSONValue.self, from: Data(bothText.utf8))
        #expect(members(read).count == 1)
        let both = try JSONValue(jsonText: bothText)
        for value in [both, [["a": both]]] {
            #expect {
                try JSONEncoder().encode(value)
            } throws: { error in
                guard case EncodingError.invalidValue(let refused, let context)? = error as? EncodingError else {
                    return false
                }
                return refused as? JSONValue == both
                    && context.debugDescription
                        == "the object holds two keys that are one `String`: `jsonText()` writes both"
            }
        }
    }
}
