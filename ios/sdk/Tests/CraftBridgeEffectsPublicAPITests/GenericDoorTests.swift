// The generic door from outside the package: `request(_:_:)`, `frame(params:format:)` and
// `job(_:_:progress:)` each answer what the typed call answers for the same request. The requests are the
// conformance corpus's. Every scenario's steps are made twice over one folder, first with every call through
// the door and then with each call through the typed call that spells it, and the two answers of each such
// call are held to each other; a step that can be made only once in a process is made through the door
// alone. What the corpus expects of an answer is the conformance suite's to check; here the two ways to ask
// are held to say the same.

import CraftBridge
import CraftBridgeEffects
import CraftBridgeEffectsConformance
import Foundation
import Testing

/// Which of the three doors a call of the corpus goes through.
enum Door: String, CaseIterable, Sendable {
    case request = "request(_:_:)"
    case frame = "frame(params:format:)"
    case job = "job(_:_:progress:)"
}

/// What a frame call asks for in the tally of the calls made, where a request has its method's name.
private let frameMethod = "frame"

/// How a scenario's calls reach the engine: all through the generic door's `JSONValue` forms, all through its
/// JSON text forms, or each through the typed call that spells it, where there is one.
enum Route: Sendable {
    case door
    case text
    case typed
}

/// What one call answered. A refusal is an answer too: the two ways to ask must refuse alike.
enum Answer: Equatable, Sendable, CustomStringConvertible {
    case reply(JSONValue)
    case picture(width: UInt32, height: UInt32, format: String, bytes: Data)
    case refused(CraftError)

    var description: String {
        switch self {
        case .reply(let reply): (try? reply.writtenAsJSON()) ?? "a reply JSON cannot hold"
        case .picture(let width, let height, let format, let bytes):
            "a \(width) by \(height) \(format) frame of \(bytes.count) bytes, hashing to \(bytes.hashValue)"
        case .refused(let error): "refused: \(error)"
        }
    }

    /// The reply, or nil for a picture or a refusal: what a call after it takes from.
    var reply: JSONValue? {
        guard case .reply(let reply) = self else { return nil }
        return reply
    }

    /// Whether the engine refused the call.
    var isRefusal: Bool {
        guard case .refused = self else { return false }
        return true
    }
}

/// One call as it was made: the door it goes through, the method it asks, what the corpus's rules name its
/// answer by, whether a typed call made it, and what it answered.
struct Made: Sendable {
    let door: Door
    let method: String
    let measuredAs: String
    let typed: Bool
    let answer: Answer

    /// Records an issue unless `other`, the same call made as `how` names, answered what this one did, the two
    /// replies held to each other by `comparison`, which the two makings' earlier answers went through in turn.
    /// A refusal or a picture is compared as it is.
    func expectSame(as other: Made, how: String, scenario: Scenario, step: Int, comparison: inout Comparison) {
        var (ours, theirs) = (answer, other.answer)
        if case .reply(let reply) = answer, case .reply(let otherReply) = other.answer {
            let (comparable, otherComparable) = comparison.comparable(reply, otherReply, of: measuredAs)
            (ours, theirs) = (.reply(comparable), .reply(otherComparable))
        }
        #expect(
            ours == theirs,
            """
            \(scenario.id), step \(step): \(door.rawValue) answered `\(method)` with \(answer), \
            and \(how) with \(other.answer)
            """)
    }
}

/// A scenario's calls made over `container`, each step on an engine started afresh there, as the corpus
/// has every step start: what one step leaves for the next is in the folder's files.
private struct Replay {
    let container: URL
    let route: Route
    /// Whether a making through the door leaves out a step that can be made only once in a process, as it
    /// must when another test's making through the door is the one that makes it.
    var leavesOutStepsMadeOnce = false

    /// What every call of every step answered, or nil for a step left out: one that can be made only once
    /// in a process, which one making through the door has made by the time any other comes to it.
    func answers(of scenario: Scenario) async throws -> [[Made]?] {
        try FileManager.default.createDirectory(at: container, withIntermediateDirectories: true)
        for fixture in scenario.fixtures { try fixture.place(in: container) }
        var answers: [[Made]?] = []
        for (index, step) in scenario.steps.enumerated() {
            let leftOut = (route != .door || leavesOutStepsMadeOnce) && step.isMadeOncePerProcess
            answers.append(leftOut ? nil : try await self.answers(of: step, at: "\(scenario.id), step \(index)"))
        }
        return answers
    }

    /// One step's calls, in order, up to the first the engine refuses, which ends the step. Every step
    /// renders on the CPU, whatever its host asks: where a frame renders is no part of how it was asked
    /// for, and two renders of one request are the same bytes on the CPU, which two on a GPU need not be.
    /// The engine is shut down before the step answers, so the next step's engine starts over the folder
    /// of one that has ended. `place` names the step in what a check records.
    private func answers(of step: Step, at place: String) async throws -> [Made] {
        let plain = engineFolders(in: container)
        let folders = step.host?.plugins.map { plain.allowingPlugins(in: $0) } ?? plain
        let engine = try await EffectsEngine.start(folders: folders, gpu: .cpuOnly)
        var made: [Made] = []
        do {
            for call in step.doorCalls {
                guard let one = try await make(call, on: engine, after: made.last?.answer.reply, at: place) else {
                    continue
                }
                made.append(one)
                if case .refused = one.answer { break }
            }
        } catch {
            try? await engine.shutDown()
            throw error
        }
        try await engine.shutDown()
        return made
    }

    /// What `call` answers, the engine's refusal being an answer.
    private func answered(_ call: () async throws -> Answer) async throws -> Answer {
        do {
            return try await call()
        } catch let error as CraftError {
            return .refused(error)
        }
    }

    /// The parameters a door is handed: `params` through JSON text and back, the round the parameters of a
    /// binding's call make on their way to it.
    private func handed(_ params: JSONValue) throws -> JSONValue {
        try JSONValue(readingJSON: try params.writtenAsJSON())
    }

    /// `call` as it was made on `engine` after the call that answered `before`, or nil for a call that goes
    /// through no door. Whether the typed calls cover it is judged from the corpus alone, for every call it
    /// declares; what is judged here, on every making, is what that judgement cannot see: the values an
    /// answer gave the call, which exist only once that answer does. A typed call must spell the call as it
    /// was sent exactly when it spells the call the corpus declares, which an issue at `place` records
    /// otherwise; but where a typed argument refuses the type of a value the answer gave, which the corpus
    /// cannot declare and the carry hands on as it is, no typed call spells the call as it was sent, and the
    /// engine must refuse that value too.
    private func make(_ call: Call, on engine: EffectsEngine, after before: JSONValue?, at place: String)
        async throws -> Made?
    {
        guard let (door, method) = door(of: call), let measuredAs = call.measuredAs,
            let (answer, spelt, refusesCarried) = try await answer(to: call, on: engine, after: before)
        else { return nil }
        if refusesCarried {
            #expect(
                answer.isRefusal,
                """
                \(place): a typed argument of `\(method)` refuses a value the answer before it gave, \
                so the engine must refuse it too, and it answered \(answer)
                """)
        } else {
            let declared = try isSpelt(call)
            let judged = "a typed call \(declared ? "spells" : "does not spell") the `\(method)` request as declared"
            #expect(
                spelt == declared, "\(place): \(judged), and \(spelt ? "spells" : "does not spell") it as it was sent")
        }
        return Made(door: door, method: method, measuredAs: measuredAs, typed: spelt && route == .typed, answer: answer)
    }

    /// What `call` answers on `engine` after the call that answered `before`; whether a typed call spells it with
    /// the parameters it was sent, which on the typed route is the call that made it; and whether a typed argument
    /// refuses the type of a value the answer gave it, so that a typed call spells it with each such value standing
    /// for one of its argument's type and not with the value itself. Nil for a call that goes through no door.
    private func answer(to call: Call, on engine: EffectsEngine, after before: JSONValue?) async throws
        -> (Answer, spelt: Bool, refusesCarried: Bool)?
    {
        switch call {
        case .request(let method, let params, let files, nil, let fromAnswer):
            let sent = try Call.parameters(
                of: method, params, files: files, in: container, taking: fromAnswer, from: before)
            let spelling = typedRequest(method, sent)
            let refusesCarried = spelling == nil && typedRequest(method, sent, carrying: Set(fromAnswer.keys)) != nil
            let typed = route == .typed ? spelling : nil
            let answer = try await answered {
                if let typed { return .reply(try await typed(engine)) }
                if route == .text {
                    return .reply(
                        try JSONValue(
                            readingJSON: try await engine.requestJSON(method, params: try sent.writtenAsJSON())))
                }
                return .reply(try await engine.request(method, try handed(sent)))
            }
            return (answer, spelling != nil, refusesCarried)
        case .request(let method, let params, let files, let stop?, let fromAnswer):
            let sent = try Call.parameters(
                of: method, params, files: files, in: container, taking: fromAnswer, from: before)
            let spelling = typedJob(method, sent)
            let refusesCarried = spelling == nil && typedJob(method, sent, carrying: Set(fromAnswer.keys)) != nil
            let typed = route == .typed ? spelling : nil
            let hearing = Hearing(stop: stop)
            let progress: ProgressHandler = { done, total, _ in hearing.hear(done: done, total: total) }
            let answer = try await answered {
                let job =
                    if let typed {
                        try await typed(engine, progress)
                    } else if route == .text {
                        try await engine.jobJSON(method, params: try sent.writtenAsJSON(), progress: progress)
                    } else {
                        try await engine.job(method, try handed(sent), progress: progress)
                    }
                hearing.take(job)
                if route == .text { return .reply(try JSONValue(readingJSON: try await job.resultJSON)) }
                return .reply(try await job.result)
            }
            return (answer, spelling != nil, refusesCarried)
        case .frame(let params, let format, _):
            let sent = params.replacing(containerMarker, with: container.path(percentEncoded: false))
            let spelling = TypedFrame(sent)
            let typed = route == .typed ? spelling : nil
            let layout: PixelFormat = format == .png ? .png : .rgba8Straight
            let answer = try await answered {
                let frame: FrameBytes =
                    if let typed {
                        try await engine.frame(
                            comp: typed.comp, at: typed.time, frame: typed.frame, maxSide: typed.maxSide,
                            scale: typed.scale, transparent: typed.transparent, format: layout)
                    } else if route == .text {
                        try await engine.frameJSON(params: try sent.writtenAsJSON(), format: layout)
                    } else {
                        try await engine.frame(params: try handed(sent), format: layout)
                    }
                return .picture(
                    width: frame.width, height: frame.height, format: "\(frame.format)", bytes: frame.data)
            }
            // A frame takes nothing from an answer.
            return (answer, spelling != nil, false)
        case .mcp:
            return nil
        }
    }
}

/// The methods of the corpus's requests a typed call covers. The list stands apart from the typed calls'
/// spelling in `TypedCalls.swift` because that spelling is what it is held to: a method left out there by
/// mistake is then a request this list says a typed call must spell.
private let coveredMethods: Set<String> = [
    "exec", "run", "props", "get", "set", "replay", "timings", "previewRequest", "export", "template.render",
]

/// The door a call goes through, and the method it asks, or nil for a line of MCP, which goes through none.
private func door(of call: Call) -> (door: Door, method: String)? {
    switch call {
    case .request(let method, _, _, nil, _): (.request, method)
    case .request(let method, _, _, _?, _): (.job, method)
    case .frame: (.frame, frameMethod)
    case .mcp: nil
    }
}

/// A folder to read a call's parameters in when only what they name matters, and not where.
private let anywhere = URL(filePath: "/", directoryHint: .isDirectory)

/// Whether a typed call spells `call`, read from the corpus alone, so that every call it declares is judged,
/// one after a refusal that ends its step among them: a parameter a file holds is a text, whatever the file
/// says, and one an answer gives is named by the corpus while its value exists only once that answer does,
/// so it stands for a value of the type the typed call's argument of its name takes.
private func isSpelt(_ call: Call) throws -> Bool {
    switch call {
    case .request(let method, let params, let files, let stop, let fromAnswer):
        let sent = try Call.parameters(of: method, params, files: files, in: anywhere, taking: [:], from: nil) {
            _ in ""
        }
        let carried = Set(fromAnswer.keys)
        return stop == nil
            ? typedRequest(method, sent, carrying: carried) != nil : typedJob(method, sent, carrying: carried) != nil
    case .frame(let params, _, _):
        return TypedFrame(params) != nil
    case .mcp:
        return false
    }
}

/// What is wrong with how the typed calls cover `call`, judged from the corpus alone: nil when a typed call
/// spells it exactly when the typed calls cover it, and for a line of MCP, which goes through no door.
private func misjudged(_ call: Call) throws -> String? {
    guard let (_, method) = door(of: call) else { return nil }
    let spelt = try isSpelt(call)
    let why = whyTheDoorAlone(makes: call)
    guard spelt != (why == nil) else { return nil }
    return "a typed call \(spelt ? "spells" : "does not spell") a `\(method)` request\(why.map { ", and \($0)" } ?? "")"
}

/// Why no typed call spells `call`, for the requests the typed calls do not cover, which is what the door
/// is for; or nil for a request a typed call must spell, so that one it does not is a failure of these
/// tests or of the typed call, and never a request quietly held to nothing. It reads only which parameters
/// the call names, whether the corpus writes one, a file gives it or an answer does, so it is known before
/// the call is made.
private func whyTheDoorAlone(makes call: Call) -> String? {
    switch call {
    case .request(let method, _, _, _, _) where !coveredMethods.contains(method):
        "no typed call asks `\(method)`"
    case .request("export", let params, let files, _, let fromAnswer)
    where params["output"] == nil && files["output"] == nil && fromAnswer["output"] == nil:
        "the typed `export` names the file it writes, and an export of the project's own queue names none"
    case .frame(let params, _, _) where params["template"] != nil:
        "the typed `frame` has no argument for a template"
    default:
        nil
    }
}

@Suite(.serialized, .timeLimit(.minutes(10))) struct GenericDoorTests {
    /// Every door has requests of the corpus that a typed call spells, so no door is held to nothing; and
    /// the requests no typed call spells are exactly those the typed calls do not cover, judged for every
    /// call the corpus declares, whether or not a replay makes it.
    @Test func everyDoorHasRequestsOfTheCorpusThatATypedCallSpells() throws {
        let corpus = try DoorCorpus.read.get()
        #expect(!corpus.scenarios.isEmpty, "the corpus holds scenarios that make a call through a door")
        var held: [Door: Int] = [:]
        var notHeld: [String] = []
        for scenario in corpus.scenarios {
            for (index, step) in scenario.steps.enumerated() {
                for call in step.doorCalls {
                    guard let (door, method) = door(of: call) else { continue }
                    let wrong = try misjudged(call)
                    #expect(wrong == nil, "\(scenario.id), step \(index): \(wrong ?? "")")
                    let why = whyTheDoorAlone(makes: call)
                    if step.isMadeOncePerProcess {
                        notHeld.append("\(scenario.id) `\(method)`: its step can be made once in a process")
                    } else if let why {
                        notHeld.append("\(scenario.id) `\(method)`: \(why)")
                    } else {
                        held[door, default: 0] += 1
                    }
                }
            }
        }
        for door in Door.allCases {
            #expect(held[door, default: 0] > 0, "no request of the corpus holds \(door.rawValue) to a typed call")
        }
        let counts = Door.allCases.map { "\(held[$0, default: 0]) through \($0.rawValue)" }.joined(separator: ", ")
        print("the corpus holds \(counts) to a typed call, and makes through the door alone:")
        for one in notHeld { print("  \(one)") }
    }

    @Test(arguments: DoorCorpus.scenarios)
    func everyDoorAnswersWhatTheTypedCallAnswers(_ scenario: Scenario) async throws {
        var comparison = Comparison(by: try DoorCorpus.read.get().measured)
        let container = scratchFolder("door")
        defer { try? FileManager.default.removeItem(at: container) }
        let door = try await Replay(container: container, route: .door).answers(of: scenario).compactMap { $0 }
        // The second making starts where the first did: in the same folder, emptied, so an answer that
        // names a path names the same one.
        try FileManager.default.removeItem(at: container)
        let typed = try await Replay(container: container, route: .typed).answers(of: scenario)

        #expect(door.count == typed.count, "\(scenario.id): the two makings took as many steps")
        var held = 0
        for (step, (asked, spelt)) in zip(door, typed).enumerated() {
            guard let spelt else { continue }
            #expect(
                asked.count == spelt.count,
                "\(scenario.id), step \(step): the two ways to ask made as many calls")
            for (through, other) in zip(asked, spelt) where other.typed {
                held += 1
                through.expectSame(
                    as: other, how: "the typed call", scenario: scenario, step: step, comparison: &comparison)
            }
        }
        // A reply is JSON a binding hands on: written as text and read back, it is the reply.
        for case .reply(let reply) in door.joined().map(\.answer) {
            #expect(try JSONValue(readingJSON: try reply.writtenAsJSON()) == reply)
        }
        print("\(scenario.id): \(door.joined().count) calls through the door, \(held) held to their typed calls")
    }

    /// Over the corpus each text form answers what the `JSONValue` form of the same call answers, a refusal
    /// being an answer too: the text a binding is handed is read back as a value to be held to it.
    @Test(arguments: DoorCorpus.scenarios)
    func everyTextDoorAnswersWhatItsJSONValueDoorAnswers(_ scenario: Scenario) async throws {
        var comparison = Comparison(by: try DoorCorpus.read.get().measured)
        let container = scratchFolder("text-door")
        defer { try? FileManager.default.removeItem(at: container) }
        let value = try await Replay(container: container, route: .door, leavesOutStepsMadeOnce: true)
            .answers(of: scenario)
        try FileManager.default.removeItem(at: container)
        let text = try await Replay(container: container, route: .text).answers(of: scenario)

        #expect(value.count == text.count, "\(scenario.id): the two makings took as many steps")
        var held = 0
        for (step, (asked, texted)) in zip(value, text).enumerated() {
            guard let asked, let texted else { continue }
            #expect(asked.count == texted.count, "\(scenario.id), step \(step): the two forms made as many calls")
            for (through, other) in zip(asked, texted) {
                held += 1
                through.expectSame(
                    as: other, how: "the text form", scenario: scenario, step: step, comparison: &comparison)
            }
        }
        print("\(scenario.id): \(held) calls held to their text forms")
    }

    /// The round a binding's call makes: its parameters arrive as JSON text, and its reply leaves as JSON
    /// text, through nothing but `Codable`.
    @Test func aCallGoesInAsJSONTextAndItsReplyComesBackAsJSONText() async throws {
        try await withEngine("text") { engine, _ in
            let made = try JSONValue(
                readingJSON: #"{"command":"comp.new","params":{"name":"Card","width":64,"height":36}}"#)
            _ = try await engine.request("exec", made)
            let asked = try JSONValue(readingJSON: #"{"command":"comp.info","params":{"comp":"Card"}}"#)
            let text = try await engine.request("exec", asked).writtenAsJSON()
            let reply = try JSONValue(readingJSON: text)
            #expect(!reply.fields.isEmpty, "the reply's text holds the composition the first call made: \(text)")
            let typed = try await engine.exec("comp.info", params: ["comp": "Card"])
            #expect(reply == typed, "the text read back is what the typed call answers")
            // A number is a `Double` on its way through, so a whole one is written without a fraction.
            #expect(try JSONValue(readingJSON: "3.0").writtenAsJSON() == "3")
        }
    }

    /// The engine answers each method at one door alone, and a binding must send it there: `request` refuses
    /// a method that reports progress, and a frame, and a job of a method that reports none is refused, each
    /// as `Unsupported` in words that name the method asked.
    @Test func everyDoorRefusesAMethodAnotherDoorAnswers() async throws {
        try await withEngine("doors") { engine, _ in
            let export = await #expect(throws: CraftError.self) { try await engine.request("export", [:]) }
            let frame = await #expect(throws: CraftError.self) { try await engine.request("frame", [:]) }
            let info = await #expect(throws: CraftError.self) { try await engine.job("info", [:]).result }
            for (refusal, method) in [(export, "export"), (frame, "frame"), (info, "info")] {
                expectUnsupported(refusal, method: method)
            }
        }
    }

    /// Parameters JSON cannot carry are refused at each door before anything reaches the engine, in the
    /// words every call's parameters are refused with.
    @Test func parametersJSONCannotCarryAreRefusedAtEveryDoor() async throws {
        let refused = CraftError.InvalidParams(
            detail: "the parameters hold NaN or an infinity, which JSON has no number for")
        let unwritable: JSONValue = ["time": .number(.nan)]
        try await withEngine("refused") { engine, _ in
            await #expect(throws: refused) { try await engine.request("info", unwritable) }
            await #expect(throws: refused) { _ = try await engine.frame(params: unwritable, format: .png) }
            await #expect(throws: refused) { _ = try await engine.job("export", unwritable) }
        }
    }

    /// A pointer a rule of the corpus sets aside names an item of an array as RFC 6901 names one, and a key by
    /// its Unicode scalars, as the desktop runner's comparison reads both: `2` names the third item, and `01`,
    /// `+1` and `-0` name none; a composed accent names its key, and a decomposed one names none.
    @Test func aPointerSetAsideNamesAnItemAsRFC6901Does() {
        let answer: JSONValue = ["list": [10, 11, 12]]
        #expect(answer.omitting("/list/2") == ["list": [10, 11, .null]])
        for none in ["/list/01", "/list/+1", "/list/-0"] {
            #expect(answer.omitting(none) == answer, "\(none)")
        }
        let accented: JSONValue = ["\u{e9}": 1, "a": 2]
        #expect(accented.omitting("/\u{e9}") == ["a": 2])
        #expect(accented.omitting("/e\u{301}") == accented)
    }

    /// A parameter a request takes from the answer before it counts as one the corpus wrote: a `props` request
    /// that writes no layer, and takes the one `layer.newText` answered just before it, is one a typed call
    /// spells, and the typed making makes it through that call.
    @Test func aRequestThatTakesAnArgumentFromTheAnswerBeforeItIsJudgedByWhatItIsSent() async throws {
        let text = """
            [[scenario]]
            id = "carried"
            title = "a layer taken from the answer before the call"
            sides = "plugin"
            [[scenario.step]]
            [[scenario.step.call]]
            kind = "request"
            method = "exec"
            params = { command = "comp.new", params = { name = "Card", width = 8, height = 6 } }
            [[scenario.step.call]]
            kind = "request"
            method = "exec"
            params = { command = "layer.newText", params = { comp = 1, text = "Hi" } }
            [[scenario.step.call]]
            kind = "request"
            method = "props"
            params = { comp = 1 }
            from_answer = { layer = "/layer" }
            """
        let scenario = try #require(try Corpus(toml: text).scenarios.first)
        let container = scratchFolder("carried")
        defer { try? FileManager.default.removeItem(at: container) }
        let made = try await Replay(container: container, route: .typed).answers(of: scenario)
        let step = try #require(made.first ?? nil)
        let props = try #require(step.last)
        #expect(props.method == "props" && props.typed, "`props` is made through its typed call: \(props.answer)")
        #expect(props.answer.reply != nil, "the typed `props` answers for the layer it took: \(props.answer)")
    }

    /// A refusal the corpus expects ends its step, so no replay makes a call after it, and the cover of such
    /// a call is judged all the same: one no typed call can spell, for a key no argument takes, is reported,
    /// and one whose layer an answer gives is judged by the names it carries.
    @Test func aCoveredCallAfterARefusalIsJudgedThoughNoReplayMakesIt() async throws {
        let text = """
            [[scenario]]
            id = "after"
            title = "covered calls after a refusal that ends the step"
            sides = "plugin"
            [[scenario.step]]
            [[scenario.step.call]]
            kind = "request"
            method = "exec"
            params = { command = "comp.new", params = { name = "Card", width = 8, height = 6 } }
            [[scenario.step.call]]
            kind = "request"
            method = "previewRequest"
            params = { width = 0, height = 6 }
            [[scenario.step.call]]
            kind = "request"
            method = "props"
            params = { comp = 1 }
            from_answer = { layer = "/layer" }
            [[scenario.step.call]]
            kind = "request"
            method = "props"
            params = { comp = 1, layer = 1, colour = "red" }
            """
        let scenario = try #require(try Corpus(toml: text).scenarios.first)
        let container = scratchFolder("after")
        defer { try? FileManager.default.removeItem(at: container) }
        let made = try #require(try await Replay(container: container, route: .door).answers(of: scenario).first ?? nil)
        #expect(made.map(\.method) == ["exec", "previewRequest"], "the refusal ends the replay: \(made.map(\.answer))")
        guard case .refused? = made.last?.answer else {
            Issue.record("`previewRequest` of no width is refused: \(made.map(\.answer))")
            return
        }
        let judged = try #require(scenario.steps.first).doorCalls.map(misjudged)
        #expect(judged == [nil, nil, nil, "a typed call does not spell a `props` request"], "\(judged)")
    }

    /// An argument an answer gives stands for a value of its own type when the corpus is judged: the output a
    /// `template.render` takes from the export before it is an object holding its file, as the typed render reads
    /// it, so a typed call spells the render. A key no typed argument takes is still no spelling.
    @Test func aCarriedOutputStandsForAnOutputOfItsOwnShape() throws {
        let text = """
            [[scenario]]
            id = "carried-output"
            title = "a render's output taken from the export before it"
            sides = "plugin"
            [[scenario.step]]
            [[scenario.step.call]]
            kind = "request"
            method = "export"
            params = { output = "a.mp4" }
            progress = {}
            [[scenario.step.call]]
            kind = "request"
            method = "template.render"
            params = { template = "card.ectemplate" }
            progress = {}
            from_answer = { output = "/rendered/0" }
            [[scenario.step.call]]
            kind = "request"
            method = "template.render"
            params = { template = "card.ectemplate", colour = "red" }
            progress = {}
            from_answer = { output = "/rendered/0" }
            """
        let scenario = try #require(try Corpus(toml: text).scenarios.first)
        let judged = try #require(scenario.steps.first).doorCalls.map(misjudged)
        #expect(judged == [nil, nil, "a typed call does not spell a `template.render` request"], "\(judged)")
    }
}
