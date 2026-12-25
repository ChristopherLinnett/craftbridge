// What the runner reads of the corpus, and how: the model refuses what it does not read, as the desktop
// runner's does, so a check the corpus gains is never silently left unrun; TOML's values become the JSON
// the engine takes; and a pointer and a fraction mean what they do on the desktop.

import CraftBridge
import CraftBridgeEffectsConformance
import Foundation
import Testing

@Suite struct CorpusModelTests {
    /// A corpus of one scenario and one step, with `rest` after the step's own keys.
    private func corpus(_ rest: String = "", step: String = "") -> String {
        """
        [[scenario]]
        id = "X"
        title = "x"
        [[scenario.step]]
        \(step)
        [[scenario.step.call]]
        kind = "request"
        method = "info"
        \(rest)

        """
    }

    /// Why a corpus is refused, or nil when it parses.
    private func refusal(of text: String) -> String? {
        do {
            _ = try Corpus(toml: text)
            return nil
        } catch {
            return String(describing: error)
        }
    }

    @Test func aCorpusOfOneScenarioReadsWithItsDefaults() throws {
        let scenario = try #require(try Corpus(toml: corpus()).scenarios.first)
        #expect((scenario.id, scenario.title, scenario.sides) == ("X", "x", .both))
        #expect(scenario.steps.count == 1 && scenario.expects.isEmpty && scenario.folders.isEmpty)
        let step = try #require(scenario.steps.first)
        #expect(step.host == nil && step.stdin.isEmpty && step.calls.count == 1)
        guard case .request("info", let params, let files, let stop, let fromAnswer)? = step.calls.first else {
            Issue.record("the step's call is not the request of `info`: \(step.calls)")
            return
        }
        #expect(params == [:] && files.isEmpty && stop == nil && fromAnswer.isEmpty)
    }

    @Test func aKeyOrAKindTheRunnerDoesNotReadIsRefusedNotIgnored() {
        let unread = "the runner does not read the key"
        let slash = "it neither is empty nor starts with a slash"
        let escape = "a ~ in it is followed by neither 0 nor 1"
        let refused: [(text: String, why: String)] = [
            (corpus().replacingOccurrences(of: "title =", with: "titel ="), "\(unread) `titel`"),
            (corpus(step: "surplus = 1"), "\(unread) `surplus`"),
            (corpus("surplus = 1"), "\(unread) `surplus`"),
            (corpus("progress = { cancel_after = 0.5 }"), "\(unread) `cancel_after`"),
            (corpus("[scenario.step.host]\nsurplus = 1\n"), "\(unread) `surplus`"),
            (
                corpus().replacingOccurrences(of: "kind = \"request\"\nmethod", with: "kind = \"mcp\"\nmethod"),
                "\(unread) `method`"
            ),
            (
                corpus().replacingOccurrences(of: "method = \"info\"", with: "method = \"info\"\nformat = \"png\""),
                "\(unread) `format`"
            ),
            (
                corpus() + "[[scenario.expect]]\nstep = 0\npointer = \"\"\nlength = 1\nsurplus = 1\n",
                "\(unread) `surplus`"
            ),
            (corpus() + "[[scenario.folder]]\npath = \".\"\nholds = []\nsurplus = 1\n", "\(unread) `surplus`"),
            (corpus() + "[[scenario.fixture]]\nfrom = \"a\"\nto = \"b\"\nsurplus = 1\n", "\(unread) `surplus`"),
            (corpus() + "[[scenario.same]]\nkind = \"timings\"\nstep = 0\nomit = []\n", "\(unread) `omit`"),
            (
                corpus()
                    + "[[scenario.compare]]\nkind = \"identical\"\nactual = \"a\"\nreference = \"b\"\nexact = true\n",
                "\(unread) `exact`"
            ),
            (corpus().replacingOccurrences(of: "kind = \"request\"", with: "kind = \"launch\""), "launch"),
            (corpus() + "[[scenario.compare]]\nkind = \"similar\"\nactual = \"a\"\nreference = \"b\"\n", "similar"),
            ("surplus = 1\n" + corpus(), "\(unread) `surplus`"),
            // An argument's name outside ASCII, a top key of the parameters or of a frame's, and a call that takes
            // from an answer first in its step or after a line of MCP, each as the table words it.
            (corpus(#"params = { "\u00E9" = 1 }"#), "`info`: the parameter name \"\u{e9}\" is not ASCII"),
            (
                corpus(#"from_answer = { at = "" }"#),
                "`info`: a call takes from an answer only straight after a request"
            ),
            (
                corpus(#"from_answer = { at = "" }"#).replacingOccurrences(
                    of: "[[scenario.step.call]]\nkind = \"request\"",
                    with: "[[scenario.step.call]]\nkind = \"mcp\"\n[[scenario.step.call]]\nkind = \"request\""),
                "`info`: a call takes from an answer only straight after a request"
            ),
            (
                corpus().replacingOccurrences(
                    of: "kind = \"request\"\nmethod = \"info\"",
                    with: #"kind = "frame"\#nformat = "png"\#nout = "a.png"\#nparams = { "\u00E9" = 1 }"#),
                "`frame`: the parameter name \"\u{e9}\" is not ASCII"
            ),
            // A pointer RFC 6901 does not allow, wherever the corpus holds one the runner reads, naming the scenario
            // and where it stands: what a call takes from an answer by, as the table words it, what an expectation
            // reads and what a comparison sets aside.
            (
                corpus(
                    #"from_answer = { at = "/a~2" }"#,
                    step: "[[scenario.step.call]]\nkind = \"request\"\nmethod = \"info\""),
                "X: step 0, call 1: `info`: the parameter \"at\": \"/a~2\" is no RFC 6901 pointer: \(escape)"
            ),
            (
                corpus() + "[[scenario.expect]]\nstep = 0\npointer = \"a\"\nlength = 1\n",
                "X: the expectation of step 0: \"a\" is no RFC 6901 pointer: \(slash)"
            ),
            (
                corpus() + "[[scenario.expect]]\nstep = 0\npointer = \"\"\nequals_figure = \"effects\"\n",
                "X: the expectation of step 0: no figure of the pin is named \"effects\""
            ),
            (
                corpus() + "[[scenario.same]]\nkind = \"output\"\nstep = 0\n"
                    + "within = [{ pointer = \"\", omit = [], key = \"id\" }]\n",
                "\(unread) `key`"
            ),
            // An expectation of an empty text, which would check nothing.
            (
                corpus() + "[[scenario.expect]]\nstep = 0\npointer = \"\"\ncontains = \"\"\n",
                "X: the expectation of step 0: `contains` is empty, which every string holds"
            ),
        ]
        for (text, why) in refused {
            let said = refusal(of: text)
            #expect(
                said?.contains(why) == true, "expected a refusal naming \(why), got \(said ?? "none") for:\n\(text)")
        }
    }

    @Test func theKeysEachKindOfCheckHasAreRead() throws {
        let text =
            corpus(
                "progress = { cancel_at = 0.5 }\nfiles = { script = \"a.jsonl\" }\nfrom_answer = { comp = \"/comp\" }",
                // The call that takes from an answer comes straight after a request, as the reader asks.
                step:
                    "args = [\"x\"]\nfails = true\nunder_way = 2\nstdin = [\"l\"]\n[[scenario.step.call]]\nkind = \"request\"\nmethod = \"info\""
            )
                + """
                [[scenario.expect]]
                step = 0
                output = 1
                pointer = "/a"
                equals = 90
                [[scenario.same]]
                kind = "output"
                step = 0
                omit = ["/a"]
                entries = [{ pointer = "", key = "id", prefix = "x", omit = ["/b"] }]
                within = [{ pointer = "/t", omit = ["/c"] }]
                [[scenario.compare]]
                kind = "pixels"
                actual = "a.png"
                reference = "b.png"
                tolerance = 1
                allowed_fraction = 0.003
                cap = 4
                [[scenario.compare]]
                kind = "frames"
                actual = "a.mp4"
                reference = "b.png"
                reference_frame = 0
                exact = true
                [[scenario.folder]]
                path = "."
                holds = ["a"]
                [[scenario.fixture]]
                from = "a"
                to = "b"
                names_container = true
                """
        let scenario = try #require(try Corpus(toml: text).scenarios.first)
        let step = try #require(scenario.steps.first)
        #expect(step.stdin == ["l"])
        guard case .request(_, _, let files, let stop, let fromAnswer)? = step.calls.last else {
            Issue.record("no request: \(step.calls)")
            return
        }
        #expect(files == ["script": "a.jsonl"] && stop?.cancelAt == 0.5 && fromAnswer == ["comp": "/comp"])
        let expect = try #require(scenario.expects.first)
        #expect((expect.step, expect.output, expect.pointer, expect.equals) == (0, 1, "/a", 90))
        #expect(scenario.sames.count == 1 && scenario.compares.map(\.actual) == ["a.png", "a.mp4"])
        #expect(scenario.compares.map(\.pixels) == [Tolerance(levels: 1, allowedFraction: 0.003, cap: 4), nil])
        let plain = try #require(
            try Corpus(
                toml: corpus()
                    + "[[scenario.compare]]\nkind = \"pixels\"\nactual = \"a\"\nreference = \"a\"\ntolerance = 2\n"
            ).scenarios.first?.compares.first)
        #expect(
            plain.pixels == Tolerance(levels: 2, allowedFraction: 0, cap: 2), "the cap is the tolerance unless named")
        #expect(scenario.folders.first?.holds == ["a"] && scenario.fixtures.first?.namesContainer == true)
    }

    @Test func tomlValuesBecomeTheJSONTheEngineTakes() throws {
        let scenario = try #require(
            try Corpus(
                toml: corpus(
                    """
                    params = { a = 1, b = 0.5, c = true, d = "t", e = [1, "x"], f = { g = 2 } }
                    """
                )
            ).scenarios.first
        )
        guard case .request(_, let params, _, _, _)? = scenario.steps.first?.calls.first else {
            Issue.record("no request")
            return
        }
        #expect(params == ["a": 1, "b": 0.5, "c": true, "d": "t", "e": [1, "x"], "f": ["g": 2]])
        let date = refusal(of: corpus("params = { when = 1979-05-27 }"))
        #expect(date?.contains("the corpus holds a TOML value JSON has none for") == true, "\(date ?? "")")
    }

    /// Every case of `from-answer.toml` comes out as it says, word for word, through the refusal the corpus's
    /// reader makes and then the carry both Swift runners make: the table the desktop and Kotlin runners' tests
    /// hold theirs to as well. Every reference taken goes out as an integer, as the SDK writes it: `JSONValue`'s
    /// `==` holds a negative zero equal to 0, which `JSONEncoder` writes `-0`, so the table's `sent` alone would
    /// not tell them apart.
    @Test func everyCaseOfWhatACallTakesFromTheAnswerBeforeItComesOutAsTheTableSays() throws {
        let cases = try AnswerCases(file: AnswerCases.file).cases
        #expect(!cases.isEmpty, "\(AnswerCases.file.lastPathComponent) holds no case")
        for one in cases {
            let made: Result<JSONValue, RunnerFailure>
            switch one.call {
            case .failure(let refused):
                // The corpus is refused before any call is made, so a name it refuses is the case's outcome.
                made = .failure(refused)
            case .success(.request(let method, let params, let files, _, let fromAnswer)):
                let folder = FileManager.default.temporaryDirectory
                do {
                    let sent = try Call.parameters(
                        of: method, params, files: files, in: folder, taking: fromAnswer, from: one.answer)
                    let fields: [JSONKey: JSONValue] = if case .object(let fields) = sent { fields } else { [:] }
                    for name in fromAnswer.keys {
                        let written = try fields[JSONKey(name)].map { try $0.jsonText() } ?? ""
                        #expect(
                            !written.isEmpty && written.allSatisfy { $0.isASCII && $0.isNumber },
                            "\(one.name): \(name) goes out as \(written), where a reference goes as an integer")
                    }
                    made = .success(sent)
                } catch let failure as RunnerFailure {
                    made = .failure(failure)
                }
            case .success:
                Issue.record("\(one.name): the call is no request")
                continue
            }
            #expect(made == one.outcome, "\(one.name)")
        }
    }

    /// The folder goes where a text's Unicode scalars say `<container>`, as the desktop runner and Kotlin write
    /// it, one that a combining mark follows included, in every string of the parameters and in a line.
    @Test func theFolderGoesWhereTheScalarsOfTheMarkerAre() {
        let params: JSONValue = ["path": "<container>\u{301}/a", "paths": ["<container>/b"]]
        #expect(params.replacing(containerMarker, with: "/c") == ["path": "/c\u{301}/a", "paths": ["/c/b"]])
        #expect("x <container>\u{301}".replacingScalars(of: containerMarker, with: "/c") == "x /c\u{301}")
    }

    @Test func aCallIsStoppedAtTheFractionOfItsFramesAndNeverBeforeItHasSaidHowManyItHas() throws {
        func stop(_ fraction: String) throws -> Stop {
            let scenario = try #require(try Corpus(toml: corpus("progress = \(fraction)")).scenarios.first)
            guard case .request(_, _, _, let stop?, _)? = scenario.steps.first?.calls.first else {
                throw RunnerFailure(description: "no stop in \(fraction)")
            }
            return stop
        }
        let none = try stop("{}")
        #expect(!none.stops(done: 100, total: 100))
        let half = try stop("{ cancel_at = 0.5 }")
        #expect(
            !half.stops(done: 49, total: 100) && half.stops(done: 50, total: 100) && half.stops(done: 51, total: 100))
        #expect(!half.stops(done: 0, total: 0), "a call that has not said how many frames it has is not stopped")
        let whole = try stop("{ cancel_at = 1 }")
        #expect(whole.stops(done: 10, total: 10) && !whole.stops(done: 9, total: 10))
    }
}
