import CraftBridge
import CraftBridgeEffects
import Foundation
import Testing

@Suite struct JSONValueTests {
    @Test func everyKindOfJSONSurvivesAWriteAndARead() throws {
        let value: JSONValue = ["a": [1, 2.5, "x", true, nil], "b": ["c": false]]
        let data = try JSONEncoder().encode(value)
        #expect(try JSONDecoder().decode(JSONValue.self, from: data) == value)
    }

    @Test func aDocumentIsReadAsWhatItSays() throws {
        let data = Data(#"{"n":null,"t":true,"d":1.5,"s":"s","a":[],"o":{}}"#.utf8)
        let value = try JSONDecoder().decode(JSONValue.self, from: data)
        #expect(value == ["n": nil, "t": true, "d": 1.5, "s": "s", "a": [], "o": [:]])
    }

    @Test func theTypedValuesAreTheJSONTheEngineTakes() {
        #expect(Vec2(1, 2).jsonValue == [1, 2])
        #expect(Vec3(1, 2, 3).jsonValue == [1, 2, 3])
        #expect(CraftColor.rgb(1, 0.5, 0).jsonValue == [1, 0.5, 0])
        #expect(CraftColor.hex("#ff8800").jsonValue == "#ff8800")
        #expect(true.jsonValue == true)
        #expect(2.5.jsonValue == 2.5)
        #expect("a".jsonValue == "a")
    }

    @Test func aListOfValuesIsAJSONArrayOfEachInItsOrder() {
        let points = [Vec2(3, 4), Vec2(1, 2)]
        #expect(points.jsonValue == [[3, 4], [1, 2]])
        let references: [ItemReference] = [.name("Title"), .number(3)]
        #expect(references.jsonValue == ["Title", 3])
        #expect([ItemReference]().jsonValue == [])
    }

    @Test func aValueCrossesAsTheJSONTextItHolds() throws {
        let value: JSONValue = ["output": "/Library/Caches/card.mp4", "end": 4, "queue": false, "rendered": [nil]]
        #expect(try JSONValue(jsonText: try value.jsonText()) == value)
        #expect(try JSONValue(jsonText: #"{"rendered":[{"seconds":1.5}]}"#) == ["rendered": [["seconds": 1.5]]])
        // An answer is any JSON, a bare value too.
        #expect(try JSONValue(jsonText: "null") == .null)
        #expect(try JSONValue(jsonText: #""done""#) == "done")
    }

    @Test func parametersJSONHasNoNumberForAreRefusedAsTheCallsParameters() {
        let refusal = CraftError.InvalidParams(
            detail: "the parameters hold NaN or an infinity, which JSON has no number for")
        for value: JSONValue in [.number(.nan), ["end": [.number(.infinity)]], [.number(-.infinity)]] {
            #expect(throws: refusal) { try value.jsonText() }
        }
    }

    @Test func textThatIsNotJSONIsRefusedAndAnAnswerThatIsNoneIsTheEnginesOwnFailure() {
        let failure = CraftError.Internal(detail: "the engine answered with text that is not JSON")
        let whole = #"{"a":[-1.5e+3,"b\n",{}],"c":true}"#
        let cut = (0..<whole.count).map { String(whole.prefix($0)) }
        let numbers = ["01", "+1", ".5", "1.", "-", "1e", "1e+", "0x1", "NaN", "1e309", "-1e309"]
        let strings = [
            #""a"#, #""a\"#, #""\x""#, #""\u12""#, #""\uD800""#, "\"a\nb\"", "\"\\\n\"", "\"\\n\u{1}\"", "'a'",
        ]
        let shapes = [
            " ", "{\"rendered\": }", #"{"a" 1}"#, #"{"a":1,}"#, #"{,"a":1}"#, "{1:2}", "[1,]", "[,1]", "[1 2]", "[1}",
            "[1]]", "1 2", "True", "nulL", "\u{FEFF}{}", "\u{a0}1",
        ]
        for text in cut + numbers + strings + shapes {
            #expect(throws: CraftError.InvalidParams(detail: "the text is not JSON"), "\(text)") {
                try JSONValue(jsonText: text)
            }
            #expect(throws: failure, "\(text)") { try JSONValue(reply: text) }
        }
    }

    /// White space of each kind stands wherever JSON allows it, every escape is the scalar it names, and a key written
    /// twice keeps its last value, as the engine reads each.
    @Test func textIsReadAsTheEngineReadsIt() throws {
        let spaced = " \t\r\n{ \"a\"\n:\t[ 1 , { } ,[ ] ,true ] , \"b\" : null }\r\n"
        #expect(try JSONValue(jsonText: spaced) == ["a": [1, [:], [], true], "b": nil])
        let escaped = #""\"\\\/\b\f\n\r\t\u0000\u00e9e\u0301\uD83D\uDE00""#
        let meant = "\"\\/\u{8}\u{c}\n\r\t\0\u{e9}e\u{301}\u{1f600}"
        guard case .string(let read) = try JSONValue(jsonText: escaped) else {
            Issue.record("a string is read as something else")
            return
        }
        #expect(read.utf8.elementsEqual(meant.utf8))
        #expect(try JSONValue(jsonText: #"{"a":1,"b":2,"a":3}"#) == ["a": 3, "b": 2])
    }

    /// Arrays and objects stand at most 256 deep in one another, in text that is read and in a value that is written, so
    /// text that was written can be read. This test runs on a Swift task's thread, whose stack holds that many levels and
    /// not any number of them: deeper, a reading or a writing would end the process.
    @Test func aValueIsReadAndWrittenAsDeepAsTheStackAllowsAndRefusedPastThat() throws {
        let tooDeep = CraftError.InvalidParams(
            detail: "the parameters hold arrays and objects more than 256 deep in one another")
        let shapes: [(open: String, close: String, hold: (JSONValue) -> JSONValue)] = [
            ("[", "]", { [$0] }), (#"{"a":"#, "}", { ["a": $0] }),
        ]
        for shape in shapes {
            func text(_ levels: Int) -> String {
                String(repeating: shape.open, count: levels) + "1" + String(repeating: shape.close, count: levels)
            }
            func value(_ levels: Int) -> JSONValue {
                (0..<levels).reduce(1) { inner, _ in shape.hold(inner) }
            }
            #expect(try value(256).jsonText() == text(256))
            #expect(try JSONValue(jsonText: text(256)).jsonText() == text(256))
            for levels in [257, 1_000] {
                #expect(throws: tooDeep, "\(levels) levels") { try value(levels).jsonText() }
            }
            for levels in [257, 100_000] {
                #expect(throws: CraftError.InvalidParams(detail: "the text is not JSON"), "\(levels) levels") {
                    try JSONValue(jsonText: text(levels))
                }
            }
        }
    }

    /// Text is read as the number it says, to the nearest double and with its sign, however many digits spell it, and
    /// `true` and `false` are never read as 1 and 0.
    @Test func everyNumberIsReadAsTheDoubleNearestIt() throws {
        for text in [
            "0", "2.0", "-12.5", "0.1", "1e-7", "1E+21", "5e-324", "1.7976931348623157e308", "-0.0", "-0", "-0e5",
            "1e-400", "1.7976931348623158e308", "0.0003541895400970233", "-0.019466953644950991",
            "0.18795902491007288049", "9007199254740993",
            "-9223372036854775808", "18446744073709551615", "1312769008358419750013970477453942014278",
        ] {
            guard case .number(let read) = try JSONValue(jsonText: text) else {
                Issue.record("\(text) is read as no number")
                continue
            }
            #expect(read.bitPattern == Double(text)?.bitPattern, "\(text) is read as \(read)")
        }
        #expect(try JSONValue(jsonText: "[true,1,false,0,null]") == [true, 1, false, 0, nil])
        // `JSONEncoder` writes a negative zero so, and a value written and read again is the value.
        #expect(try JSONValue(jsonText: JSONValue.number(-0.0).jsonText()).jsonText() == "-0")
    }

    /// A byte order mark is a scalar like any other, though `JSONSerialization` drops one that opens a string or a key.
    /// It is kept wherever it stands and however it is spelt, and text that holds one still keeps both of two keys that
    /// are one `String`.
    @Test func aByteOrderMarkIsKeptAndSoIsEveryMemberBesideIt() throws {
        let places: [(String) -> String] = [
            { $0 }, { $0 + "x" }, { $0 + $0 + "x" }, { $0 + "\u{301}x" }, { "a" + $0 + "x" },
        ]
        for spelt in ["\u{FEFF}", #"\uFEFF"#, #"\ufeff"#, #"\uFeFf"#] {
            for place in places {
                let text = "{\"\(place(spelt))\":\"\(place(spelt))\",\"\u{e9}\":1,\"e\u{301}\":2}"
                let marked = place("\u{FEFF}")
                let meant: JSONValue = [marked: .string(marked), "\u{e9}": 1, "e\u{301}": 2]
                #expect(try JSONValue(jsonText: text) == meant, "\(text)")
            }
        }
    }

    /// `JSONEncoder` spells every value that holds no other, so the text says it as it always has.
    @Test func everyLeafIsWrittenAsJSONEncoderWritesIt() throws {
        let numbers = [2, 0.1, -12.5, 1e-7, 1e21, 9_007_199_254_740_992, 5e-324, -0.0, 0.0003541895400970233]
        for number in numbers {
            let written = String(decoding: try JSONEncoder().encode(number), as: UTF8.self)
            #expect(try JSONValue.number(number).jsonText() == written)
        }
        for text in ["", "a/b\\\"\n\r\t\u{8}\u{c}\u{1}\u{7f}", "Caf\u{e9} Cafe\u{301} \u{1f600} \u{2028}"] {
            let written = try JSONEncoder().encode(text)
            #expect(Data(try JSONValue.string(text).jsonText().utf8) == written)
            let member = try JSONValue.object([JSONKey(text): 1]).jsonText()
            #expect(Data(member.utf8) == Data("{".utf8) + written + Data(":1}".utf8))
        }
        #expect(try ([nil, true, false, [], [:]] as JSONValue).jsonText() == "[null,true,false,[],{}]")
    }
}
