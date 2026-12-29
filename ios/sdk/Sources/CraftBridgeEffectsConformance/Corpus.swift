// The conformance corpus as Swift reads it: `conformance/effects/corpus.toml`, the one file every runner
// reads, parsed by TOMLDecoder and never copied, so a scenario is written once. The model is strict, as
// the desktop runner's is: a key or a kind the runner does not read is refused, never ignored, so a check
// the corpus gains cannot go unrun here. It is a module of its own, in no product, because the package's
// test targets each read the corpus and a test target can share no source with another.

import CraftBridge
import Foundation
import TOMLDecoder

/// A failure of the runner, not of the plug-in: the scenario cannot be judged.
public struct RunnerFailure: Error, Equatable, CustomStringConvertible {
    /// Why the scenario cannot be judged.
    public let description: String

    /// The failure `description` says.
    public init(description: String) {
        self.description = description
    }

    /// Whether the two failures say the same words scalar for scalar, as every runner's are held to: `String`'s
    /// own equality takes a composed and a decomposed accent as one, so it would pass a failure that wrote a
    /// pointer in another spelling than the corpus's.
    public static func == (lhs: Self, rhs: Self) -> Bool {
        lhs.description.unicodeScalars.elementsEqual(rhs.description.unicodeScalars)
    }
}

/// A key of any table, so the table's own keys can be listed.
private struct AnyKey: CodingKey {
    let stringValue: String
    let intValue: Int? = nil

    init?(stringValue: String) { self.stringValue = stringValue }

    init?(intValue: Int) { nil }
}

extension Decoder {
    /// The container of the table being read, once every key it holds is one of `known`.
    public func table<Key: CodingKey>(_ keys: Key.Type, allowing known: Set<String>) throws
        -> KeyedDecodingContainer<Key>
    {
        let held = try container(keyedBy: AnyKey.self).allKeys.map(\.stringValue)
        if let unknown = held.filter({ !known.contains($0) }).min() {
            throw DecodingError.dataCorrupted(
                .init(codingPath: codingPath, debugDescription: "the runner does not read the key `\(unknown)`")
            )
        }
        return try container(keyedBy: keys)
    }
}

/// The keys a table's own `CodingKeys` name.
public func names<Key: CaseIterable & CodingKey>(_ keys: Key.Type) -> Set<String> {
    Set(keys.allCases.map(\.stringValue))
}

/// A file of `conformance/effects`, the data every platform reads. On a phone it is the copy the device runner
/// puts inside the app (`conformance/effects` at the bundle's root), since the machine that built the tests is
/// not there; everywhere else it is found from where the compiler read this source, which is the repository on
/// the machine that builds the tests, the simulator's host.
public func conformanceFile(_ name: String) -> URL {
    let bundled = Bundle.main.bundleURL.appending(path: "conformance/effects/\(name)")
    if FileManager.default.fileExists(atPath: bundled.path(percentEncoded: false)) { return bundled }
    return URL(filePath: #filePath)
        .deletingLastPathComponent().deletingLastPathComponent().deletingLastPathComponent()
        .deletingLastPathComponent().deletingLastPathComponent()
        .appending(path: "conformance/effects/\(name)")
}

extension Corpus {
    /// The corpus file the desktop runner reads.
    public static let file = conformanceFile("corpus.toml")

    /// The figures of the pinned EffectCraft the corpus names, which `cargo xtask generate` writes beside it.
    public static let figuresFile = conformanceFile("figures/generated/pin-figures.json")
}

/// Which sides run a scenario.
public enum Sides: String, Decodable, Sendable {
    /// The oracle and the plug-in both run it.
    case both
    /// The oracle alone runs it.
    case oracle
    /// The plug-in alone runs it.
    case plugin

    /// Whether the plug-in side, the one a phone runs, takes part.
    public var runsPlugin: Bool { self != .oracle }
}

/// The corpus: its scenarios, in the order the file has them.
public struct Corpus: Decodable, Sendable {
    /// The scenarios, in the order the file has them.
    public private(set) var scenarios: [Scenario]

    private enum CodingKeys: String, CodingKey, CaseIterable { case scenario }

    /// Reads the corpus's one table, refusing a key the runner does not read.
    public init(from decoder: any Decoder) throws {
        let table = try decoder.table(CodingKeys.self, allowing: names(CodingKeys.self))
        scenarios = try table.decode([Scenario].self, forKey: .scenario)
    }

    /// The corpus `text` holds, parsed as TOML, refused for its first expectation that does not resolve with `figures`
    /// (``Expect/resolved(_:)``), then for its first call that the reader refuses (see
    /// `refusal(ofCall:afterRequest:)`), then scenario by scenario for the first expectation whose pointer RFC 6901 does
    /// not allow (``JSONValue/pointerTokens(_:)``) or that looks for an empty text, and for the first such pointer of a
    /// comparison, each refusal naming its scenario and where in it the refused text stands. So no scenario meets a
    /// malformed pointer, or a figure's name for its value, when it runs, and none states an expectation that checks
    /// nothing.
    public init(toml text: String, figures: JSONValue = [:]) throws {
        self = try decoded(Corpus.self, toml: text, of: "the corpus")
        scenarios = try scenarios.map { try $0.resolved(figures) }
        for scenario in (try? TOMLTable(source: text).array(forKey: "scenario"))?.tables ?? [] {
            let id = (try? scenario.string(forKey: "id")) ?? ""
            for (index, step) in ((try? scenario.array(forKey: "step"))?.tables ?? []).enumerated() {
                let calls = (try? step.array(forKey: "call"))?.tables ?? []
                for (place, call) in calls.enumerated() {
                    let afterRequest = place > 0 && (try? calls[place - 1].string(forKey: "kind")) == "request"
                    if let line = try refusal(ofCall: call, afterRequest: afterRequest) {
                        throw RunnerFailure(description: "\(id): step \(index), call \(place): \(line)")
                    }
                }
            }
        }
        for scenario in scenarios {
            let read = try scenario.expects.flatMap { expect in
                let empty = expect.contains?.isEmpty == true ? "`contains` is empty, which every string holds" : nil
                return [try refusal(ofPointer: expect.pointer), empty].compactMap { $0 }
                    .map { "the expectation of step \(expect.step): \($0)" }
            }
            let setAside = try scenario.sames.flatMap { same in
                try same.pointers.compactMap(refusal(ofPointer:)).map { "the comparison of step \(same.step): \($0)" }
            }
            if let refused = (read + setAside).first {
                throw RunnerFailure(description: "\(scenario.id): \(refused)")
            }
        }
    }

    /// The corpus in `file`, with the figures in ``figuresFile``.
    public init(file: URL) throws {
        let figures = try JSONValue(jsonText: String(contentsOf: Self.figuresFile, encoding: .utf8))
        try self.init(toml: try String(contentsOf: file, encoding: .utf8), figures: figures)
    }
}

/// The cases of what a request takes from the answer of the request before it (`from_answer`), the file
/// `from-answer.toml` beside the corpus: every runner's tests make each case through their runner's own carry and
/// must give its outcome word for word, so the runners read a pointer and word a failure alike.
public struct AnswerCases: Decodable, Sendable {
    /// The cases, in the order the file has them.
    public let cases: [AnswerCase]

    private enum CodingKeys: String, CodingKey, CaseIterable { case cases = "case" }

    /// The file the cases are in.
    public static let file = conformanceFile("from-answer.toml")

    /// Reads the file's one table, refusing a key the runner does not read.
    public init(from decoder: any Decoder) throws {
        let table = try decoder.table(CodingKeys.self, allowing: names(CodingKeys.self))
        cases = try table.decode([AnswerCase].self, forKey: .cases)
    }

    /// The cases in `file`, each call refused as the corpus's reader refuses one: straight after a request when the
    /// case gives an answer and no `before`.
    public init(file: URL) throws {
        let text = try String(contentsOf: file, encoding: .utf8)
        let read = try decoded(AnswerCases.self, toml: text, of: "the cases")
        let calls = ((try? TOMLTable(source: text).array(forKey: "case"))?.tables ?? []).map {
            try? $0.table(forKey: "call")
        }
        cases = try zip(read.cases, calls).map { one, call in
            let afterRequest = one.answer != nil && one.before == nil
            guard let call, let line = try refusal(ofCall: call, afterRequest: afterRequest) else { return one }
            return one.refused(RunnerFailure(description: line))
        }
    }
}

/// One case: a request, the answer of the request before it, and what the request comes to.
public struct AnswerCase: Decodable, Sendable {
    /// What the case shows, which a failure names.
    public let name: String
    /// The request, as the corpus writes one, or the runner's refusal of it as it reads the corpus.
    public private(set) var call: Result<Call, RunnerFailure>
    /// What the request before the call answered, or nil when no request came before it: the case's `answer`, or
    /// its `printed` text read as the SDK reads an answer, for an answer TOML cannot write.
    public let answer: JSONValue?
    /// The parameters the request is then sent with, or the runner's failure, word for word.
    public let outcome: Result<JSONValue, RunnerFailure>

    /// The kind of the call just before it when that is no request, `frame` or `mcp`, or nil.
    public let before: String?

    private enum CodingKeys: String, CodingKey, CaseIterable { case name, call, answer, printed, before, sent, fails }

    /// Reads one case's table, refusing a key the runner does not read, a case that names both `answer` and
    /// `printed`, and one that names neither or both of `sent` and `fails`.
    public init(from decoder: any Decoder) throws {
        let table = try decoder.table(CodingKeys.self, allowing: names(CodingKeys.self))
        name = try table.decode(String.self, forKey: .name)
        call = .success(try table.decode(Call.self, forKey: .call))
        let written = try table.decodeIfPresent(JSONValue.self, forKey: .answer)
        let printed = try table.decodeIfPresent(String.self, forKey: .printed)
        if written != nil, printed != nil {
            let why = "the case `\(name)` names both `answer` and `printed`"
            throw DecodingError.dataCorrupted(.init(codingPath: decoder.codingPath, debugDescription: why))
        }
        answer = try printed.map { try JSONValue(jsonText: $0) } ?? written
        before = try table.decodeIfPresent(String.self, forKey: .before)
        if let before, before != "frame", before != "mcp" {
            let why = "the case `\(name)` says the call before it is \(before), where a frame or an mcp line is meant"
            throw DecodingError.dataCorrupted(.init(codingPath: decoder.codingPath, debugDescription: why))
        }
        let sent = try table.decodeIfPresent(JSONValue.self, forKey: .sent)
        let fails = try table.decodeIfPresent(String.self, forKey: .fails)
        switch (sent, fails) {
        case (let sent?, nil): outcome = .success(sent)
        case (nil, let fails?): outcome = .failure(RunnerFailure(description: fails))
        default:
            let why = "the case `\(name)` names neither or both of `sent` and `fails`"
            throw DecodingError.dataCorrupted(.init(codingPath: decoder.codingPath, debugDescription: why))
        }
    }

    /// The case with its call refused, as the corpus's reader refuses it.
    fileprivate func refused(_ refusal: RunnerFailure) -> AnswerCase {
        var refused = self
        refused.call = .failure(refusal)
        return refused
    }
}

/// Why every runner refuses the call `table` holds when it reads the corpus, if it does, where `afterRequest` says
/// whether the call just before it in its step, as the corpus writes the step, is a request.
/// - A call takes from an answer only there. So no runner tells at run time which call answered last, and one
///   that leaves a frame or a line of MCP out of a step cannot reach back past it.
/// - An argument's name is ASCII: a top key of its `params`, of its `from_answer` and of its `files`, whose keys
///   name the parameters the files' texts are given as. The first outside ASCII in the order of its Unicode
///   scalars is named. The names are read from the table the file holds, never from the call decoded out of it:
///   TOMLDecoder keeps two keys apart by their bytes, where a `String`-keyed dictionary takes two canonically equal
///   names for one, the Kelvin sign and `K` among them. A key inside an argument's value is data, and is read as
///   written.
/// - A pointer it takes from an answer by is one RFC 6901 allows (``JSONValue/pointerTokens(_:)``): the first that
///   is not, in the order of the names, which are ASCII by then, so TOMLDecoder looks each up by its own bytes.
///   So no runner meets a malformed pointer when it runs a step, and none reads one as a key that holds its text.
///
/// `from-answer.toml` beside the corpus holds the three refusals word for word, the first first.
private func refusal(ofCall table: TOMLTable, afterRequest: Bool) throws -> String? {
    let said = (try? table.string(forKey: "kind")) == "frame" ? "frame" : (try? table.string(forKey: "method")) ?? ""
    let taking = try? table.table(forKey: "from_answer")
    if !afterRequest, let taking, !taking.keys.isEmpty {
        return "`\(said)`: a call takes from an answer only straight after a request"
    }
    let names = ["params", "from_answer", "files"].flatMap { (try? table.table(forKey: $0))?.keys ?? [] }
    if let name = names.filter({ !$0.unicodeScalars.allSatisfy(\.isASCII) }).min(by: inScalarOrder) {
        return "`\(said)`: the parameter name \(try literal(name)) is not ASCII"
    }
    for name in (taking?.keys ?? []).sorted(by: inScalarOrder) {
        // A value that is no text is refused, by name, when the corpus is decoded.
        guard let pointer = try? taking?.string(forKey: name), let why = try refusal(ofPointer: pointer) else {
            continue
        }
        return "`\(said)`: the parameter \(try literal(name)): \(why)"
    }
    return nil
}

/// Why RFC 6901 refuses `pointer`, in ``JSONValue/pointerTokens(_:)``'s words, or nil when it allows it.
private func refusal(ofPointer pointer: String) throws -> String? {
    do {
        _ = try JSONValue.pointerTokens(pointer)
        return nil
    } catch let refused as RunnerFailure {
        return refused.description
    }
}

extension TOMLArray {
    /// The tables the array holds, in order.
    fileprivate var tables: [TOMLTable] { (0..<count).compactMap { try? table(atIndex: $0) } }
}

/// The model `text` holds, a TOML document read through the JSON it holds, as every file of the corpus's folder
/// is read, its refusals naming it as `file`.
private func decoded<Model: Decodable>(_ model: Model.Type, toml text: String, of file: String) throws -> Model {
    let json = try JSONValue(toml: text, of: file).jsonText()
    return try JSONDecoder().decode(model, from: Data(json.utf8))
}

extension JSONValue {
    /// The JSON value a TOML document holds, its refusals naming it as `file`. TOMLDecoder reads the document
    /// and gives each value its Swift type; a date or time, which JSON has no value for, is refused, neither the
    /// corpus nor the baseline having one.
    public init(toml text: String, of file: String = "the corpus") throws {
        self = try JSONValue(tomlValue: try [String: Any](TOMLTable(source: text)), of: file)
    }

    private init(tomlValue value: Any, of file: String) throws {
        switch value {
        case let value as Bool: self = .bool(value)
        case let value as Int64: self = .number(Double(value))
        case let value as Double: self = .number(value)
        case let value as String: self = .string(value)
        case let value as [Any]: self = .array(try value.map { try JSONValue(tomlValue: $0, of: file) })
        case let value as [String: Any]:
            self = .object(
                try value.reduce(into: [:]) { $0[JSONKey($1.key)] = try JSONValue(tomlValue: $1.value, of: file) })
        default: throw CraftError.InvalidParams(detail: "\(file) holds a TOML value JSON has none for: \(value)")
        }
    }
}

/// One scenario: its steps, and what to check after them.
public struct Scenario: Decodable, Sendable, CustomStringConvertible {
    /// The plan's identifier (`T5`), which every failure names.
    public let id: String
    /// What the scenario shows, in a line.
    public let title: String
    /// Which sides run it.
    public let sides: Sides
    /// Files put in the folder before the first step.
    public let fixtures: [Fixture]
    /// The steps, in the order they run.
    public let steps: [Step]
    /// Values the step outputs must hold.
    public private(set) var expects: [Expect]
    /// Outputs the two sides must print alike: the oracle's, so held on the desktop.
    public let sames: [Same]
    /// Files the sides must hold alike, the oracle's against the plug-in's: held on the desktop.
    public let compares: [Compare]
    /// The names the folders must hold.
    public let folders: [Folder]

    /// The id and the title, which a test log names the scenario's case by.
    public var description: String { "\(id): \(title)" }

    private enum CodingKeys: String, CodingKey, CaseIterable {
        case id, title, sides, fixture, step, expect, same, compare, folder
    }

    /// Reads one scenario's table, refusing a key the runner does not read.
    public init(from decoder: any Decoder) throws {
        let table = try decoder.table(CodingKeys.self, allowing: names(CodingKeys.self))
        id = try table.decode(String.self, forKey: .id)
        title = try table.decode(String.self, forKey: .title)
        sides = try table.decodeIfPresent(Sides.self, forKey: .sides) ?? .both
        fixtures = try table.decodeIfPresent([Fixture].self, forKey: .fixture) ?? []
        steps = try table.decodeIfPresent([Step].self, forKey: .step) ?? []
        expects = try table.decodeIfPresent([Expect].self, forKey: .expect) ?? []
        sames = try table.decodeIfPresent([Same].self, forKey: .same) ?? []
        compares = try table.decodeIfPresent([Compare].self, forKey: .compare) ?? []
        folders = try table.decodeIfPresent([Folder].self, forKey: .folder) ?? []
    }

    /// The scenario with each of its expectations resolved, a refusal naming the scenario and the step.
    fileprivate func resolved(_ figures: JSONValue) throws -> Scenario {
        var resolved = self
        resolved.expects = try expects.map { expect in
            do {
                return try expect.resolved(figures)
            } catch let refused as RunnerFailure {
                throw RunnerFailure(description: "\(id): the expectation of step \(expect.step): \(refused)")
            }
        }
        return resolved
    }
}

/// A file a scenario starts with.
public struct Fixture: Decodable, Sendable {
    /// Relative to the corpus file's folder.
    public let from: String
    /// Relative to the scenario's folder.
    public let to: String
    /// The file's text says `<container>` where the scenario's folder goes.
    public let namesContainer: Bool

    private enum CodingKeys: String, CodingKey, CaseIterable {
        case from, to
        case namesContainer = "names_container"
    }

    /// Reads one fixture's table, refusing a key the runner does not read.
    public init(from decoder: any Decoder) throws {
        let table = try decoder.table(CodingKeys.self, allowing: names(CodingKeys.self))
        from = try table.decode(String.self, forKey: .from)
        to = try table.decode(String.self, forKey: .to)
        namesContainer = try table.decodeIfPresent(Bool.self, forKey: .namesContainer) ?? false
    }
}

/// `path`, one the corpus names, as a path relative to the scenario's folder, which every one is: `<container>` in it
/// is that folder.
private func relative(_ path: String) -> String { path.replacingScalars(of: containerMarker, with: ".") }

/// How the plug-in's app is built for one step.
public struct Host: Decodable, Sendable {
    /// The plug-in folder the app names, relative to the scenario's folder; plug-ins are off without one.
    public let plugins: String?
    /// The app is handed the GPU.
    public let gpu: Bool

    private enum CodingKeys: String, CodingKey, CaseIterable { case plugins, gpu }

    /// Reads one host's table, refusing a key the runner does not read.
    public init(from decoder: any Decoder) throws {
        let table = try decoder.table(CodingKeys.self, allowing: names(CodingKeys.self))
        plugins = try table.decodeIfPresent(String.self, forKey: .plugins).map(relative)
        gpu = try table.decodeIfPresent(Bool.self, forKey: .gpu) ?? false
    }
}

/// One step: what the oracle runs (`args` and `fails`, which a phone does not read) and the calls the
/// plug-in makes to do the same. The background tasks its calls leave under way (`under_way`) are the desktop
/// runner's to hold, so a phone does not read their count either, and lets them run on.
public struct Step: Decodable, Sendable {
    /// Lines `mcp` answers.
    public let stdin: [String]
    /// How the plug-in's app is built for the step, when the step says.
    public let host: Host?
    /// The calls the plug-in makes, in order.
    public let calls: [Call]

    private enum CodingKeys: String, CodingKey, CaseIterable {
        case args, stdin, fails, host, call
        case underWay = "under_way"
    }

    /// Reads one step's table, refusing a key the runner does not read.
    public init(from decoder: any Decoder) throws {
        let table = try decoder.table(CodingKeys.self, allowing: names(CodingKeys.self))
        stdin = try table.decodeIfPresent([String].self, forKey: .stdin) ?? []
        host = try table.decodeIfPresent(Host.self, forKey: .host)
        calls = try table.decodeIfPresent([Call].self, forKey: .call) ?? []
    }
}

/// How a call that reports progress is stopped: the listener asks to stop once this fraction of the frames
/// is done, and without one the call runs to its end.
public struct Stop: Decodable, Sendable {
    /// The fraction of the frames at which the listener stops the call, if it does.
    public let cancelAt: Double?

    private enum CodingKeys: String, CodingKey, CaseIterable { case cancelAt = "cancel_at" }

    /// Reads one stop's table, refusing a key the runner does not read.
    public init(from decoder: any Decoder) throws {
        let table = try decoder.table(CodingKeys.self, allowing: names(CodingKeys.self))
        cancelAt = try table.decodeIfPresent(Double.self, forKey: .cancelAt)
    }

    /// Whether the listener stops the call at `done` of `total` frames. A call that has not said how many
    /// frames it has is not stopped, since half of nothing is no place to stop at.
    public func stops(done: UInt64, total: UInt64) -> Bool {
        guard let cancelAt, total > 0 else { return false }
        return Double(done) >= cancelAt * Double(total)
    }
}

/// A frame's format: PNG as the engine encodes it, or straight 8-bit RGBA written out as a PNG.
public enum FrameFormat: String, Decodable, Sendable {
    /// PNG, as the engine encodes it.
    case png
    /// Rows of straight 8-bit RGBA.
    case rgba8
}

/// One call on the plug-in's app.
public enum Call: Decodable, Sendable {
    /// A request of the engine's method table, with the files whose text it takes as parameters, the way
    /// its progress is heard when it reports any, and the parameters it takes from the answer of the request
    /// just before it in its step, each a reference by its pointer (RFC 6901) in that answer.
    case request(
        method: String, params: JSONValue, files: [String: String], progress: Stop?, fromAnswer: [String: String])
    /// A frame, written to `out`.
    case frame(params: JSONValue, format: FrameFormat, out: String)
    /// Every line of the step's input, each reply a document of the output.
    case mcp

    private enum CodingKeys: String, CodingKey, CaseIterable {
        case kind, method, params, files, progress, format, out
        case fromAnswer = "from_answer"
    }

    private enum Kind: String, Decodable { case request, frame, mcp }

    /// Reads one call's table, refusing a kind the runner does not make and a key its kind does not have.
    public init(from decoder: any Decoder) throws {
        let kind = try decoder.table(CodingKeys.self, allowing: names(CodingKeys.self)).decode(Kind.self, forKey: .kind)
        let known: Set<String>
        switch kind {
        case .request: known = ["kind", "method", "params", "files", "progress", "from_answer"]
        case .frame: known = ["kind", "params", "format", "out"]
        case .mcp: known = ["kind"]
        }
        let table = try decoder.table(CodingKeys.self, allowing: known)
        let params = try table.decodeIfPresent(JSONValue.self, forKey: .params) ?? [:]
        switch kind {
        case .request:
            self = .request(
                method: try table.decode(String.self, forKey: .method),
                params: params,
                files: (try table.decodeIfPresent([String: String].self, forKey: .files) ?? [:]).mapValues(relative),
                progress: try table.decodeIfPresent(Stop.self, forKey: .progress),
                fromAnswer: try table.decodeIfPresent([String: String].self, forKey: .fromAnswer) ?? [:]
            )
        case .frame:
            self = .frame(
                params: params,
                format: try table.decode(FrameFormat.self, forKey: .format),
                out: relative(try table.decode(String.self, forKey: .out))
            )
        case .mcp: self = .mcp
        }
    }
}

/// The value at a pointer (RFC 6901) in the JSON document a step printed equals `equals`, holds `length`
/// items, or is a string that holds the text `contains`. A figure of the pin is named in place of either of the
/// first two, and once the corpus is read its value is there (``resolved(_:)``).
public struct Expect: Decodable, Sendable {
    /// The step whose output is read, from 0.
    public let step: Int
    /// Which document of the step's output, from 0: `mcp` prints one per reply.
    public let output: Int
    /// Where in the document the value sits.
    public let pointer: String
    /// What the value must equal, when the expectation names a value.
    public private(set) var equals: JSONValue?
    /// How many items the value must hold, when the expectation names a count.
    public private(set) var length: Int?
    /// The text the value, a string, must hold, when the expectation names one.
    public let contains: String?
    /// The figures named in place of `equals` and of `length`.
    private let equalsFigure, lengthFigure: String?

    private enum CodingKeys: String, CodingKey, CaseIterable {
        case step, output, pointer, equals, length, contains
        case equalsFigure = "equals_figure"
        case lengthFigure = "length_figure"
    }

    /// Reads one expectation's table, refusing a key the runner does not read.
    public init(from decoder: any Decoder) throws {
        let table = try decoder.table(CodingKeys.self, allowing: names(CodingKeys.self))
        step = try table.decode(Int.self, forKey: .step)
        output = try table.decodeIfPresent(Int.self, forKey: .output) ?? 0
        pointer = try table.decode(String.self, forKey: .pointer)
        equals = try table.decodeIfPresent(JSONValue.self, forKey: .equals)
        length = try table.decodeIfPresent(Int.self, forKey: .length)
        contains = try table.decodeIfPresent(String.self, forKey: .contains)
        equalsFigure = try table.decodeIfPresent(String.self, forKey: .equalsFigure)
        lengthFigure = try table.decodeIfPresent(String.self, forKey: .lengthFigure)
    }

    /// The expectation, held to state one thing, with the value the object `figures` holds for a figure it names in
    /// ``equals`` or ``length``, so no check of a step knows of a figure. `runner-rules.toml` beside the corpus holds
    /// what is refused, word for word.
    public func resolved(_ figures: JSONValue) throws -> Expect {
        let given = [equals != nil, equalsFigure != nil, length != nil, lengthFigure != nil, contains != nil]
        guard given.filter({ $0 }).count == 1 else {
            let keys = "`equals`, `equals_figure`, `length`, `length_figure` and `contains`"
            throw RunnerFailure(description: "it needs exactly one of \(keys)")
        }
        func value(_ name: String) throws -> JSONValue {
            guard case .object(let named) = figures, let value = named[JSONKey(name)] else {
                throw RunnerFailure(description: "no figure of the pin is named \(try literal(name))")
            }
            return value
        }
        var resolved = self
        if let equalsFigure { resolved.equals = try value(equalsFigure) }
        if let lengthFigure {
            guard case .number(let count) = try value(lengthFigure), let items = Int(exactly: count), items >= 0 else {
                throw RunnerFailure(description: "the figure \(try literal(lengthFigure)) is no number of items")
            }
            resolved.length = items
        }
        return resolved
    }
}

/// The two sides' output of a step compared: the oracle's, so a phone has no side to compare with. What a
/// rule lets the two sides differ in is what a step's answer measures rather than answers, so it is also what
/// two makings of the step on one machine may differ in.
public struct Same: Decodable, Sendable {
    /// What a rule compares.
    public enum Kind: String, Decodable, Sendable {
        /// The documents the step printed, apart from what the rule leaves out.
        case output
        /// Which runs, layers, effects and playback a `timings` timed, and no measurement.
        case timings
    }

    /// What the rule compares.
    public let kind: Kind
    /// The step whose output is compared, from 0.
    public let step: Int
    /// The pointers (RFC 6901) of the values an `output` rule leaves out of the comparison.
    public let omit: [String]
    /// Every pointer the rule names: ``omit``, then where it looks for the entries of an array and for the document
    /// a string holds, each with what it leaves out there.
    let pointers: [String]

    private enum CodingKeys: String, CodingKey, CaseIterable { case kind, step, omit, entries, within }

    /// The keys of a rule for the entries of an array whose `key` starts with `prefix`.
    private enum EntriesKeys: String, PlaceKeys { case pointer, key, prefix, omit }

    /// The keys of a rule for the document a string holds.
    private enum WithinKeys: String, PlaceKeys { case pointer, omit }

    /// Reads one rule's table, refusing a key its kind does not have.
    public init(from decoder: any Decoder) throws {
        kind = try decoder.table(CodingKeys.self, allowing: names(CodingKeys.self)).decode(Kind.self, forKey: .kind)
        let table = try decoder.table(
            CodingKeys.self,
            allowing: kind == .output ? names(CodingKeys.self) : ["kind", "step"]
        )
        step = try table.decode(Int.self, forKey: .step)
        omit = try table.decodeIfPresent([String].self, forKey: .omit) ?? []
        let entries = try table.decodeIfPresent([Place<EntriesKeys>].self, forKey: .entries) ?? []
        let within = try table.decodeIfPresent([Place<WithinKeys>].self, forKey: .within) ?? []
        pointers = omit + entries.flatMap(\.pointers) + within.flatMap(\.pointers)
    }
}

/// The keys of a ``Place``, each but `omit` a text.
private protocol PlaceKeys: CodingKey, CaseIterable {
    static var pointer: Self { get }
    static var omit: Self { get }
}

/// Where in a document a comparison looks and what it leaves out there, as the pointers it names, in order.
private struct Place<Keys: PlaceKeys>: Decodable {
    let pointers: [String]

    init(from decoder: any Decoder) throws {
        let table = try decoder.table(Keys.self, allowing: names(Keys.self))
        for key in Keys.allCases where key.stringValue != Keys.omit.stringValue {
            _ = try table.decode(String.self, forKey: key)
        }
        pointers = [try table.decode(String.self, forKey: .pointer)] + (try table.decode([String].self, forKey: .omit))
    }
}

/// A comparison of two files the steps wrote: `reference` the oracle's, `actual` the plug-in's.
public struct Compare: Decodable, Sendable {
    /// The plug-in's file, relative to the scenario's folder.
    public let actual: String
    /// The two PNGs' pixels held to a tolerance, the compositor's rule for a render on the GPU against the
    /// CPU's, or nil for any other kind of comparison.
    public let pixels: Tolerance?

    private enum CodingKeys: String, CodingKey, CaseIterable {
        case kind, actual, reference
        case actualFrame = "actual_frame"
        case referenceFrame = "reference_frame"
        case exact, tolerance
        case allowedFraction = "allowed_fraction"
        case cap
    }

    private enum Kind: String, Decodable { case identical, frames, pixels, json }

    /// Reads one comparison's table, refusing a kind the runner does not know and a key its kind does not have.
    public init(from decoder: any Decoder) throws {
        let kind = try decoder.table(CodingKeys.self, allowing: names(CodingKeys.self)).decode(Kind.self, forKey: .kind)
        let known: Set<String>
        switch kind {
        case .identical, .json: known = ["kind", "actual", "reference"]
        case .frames: known = ["kind", "actual", "reference", "actual_frame", "reference_frame", "exact"]
        case .pixels: known = ["kind", "actual", "reference", "tolerance", "allowed_fraction", "cap"]
        }
        let table = try decoder.table(CodingKeys.self, allowing: known)
        actual = try table.decode(String.self, forKey: .actual)
        guard kind == .pixels else {
            pixels = nil
            return
        }
        let tolerance = try table.decodeIfPresent(UInt8.self, forKey: .tolerance) ?? 0
        pixels = Tolerance(
            levels: tolerance,
            allowedFraction: try table.decodeIfPresent(Double.self, forKey: .allowedFraction) ?? 0,
            cap: try table.decodeIfPresent(UInt8.self, forKey: .cap) ?? tolerance
        )
    }
}

/// How far two PNGs' straight RGBA pixels may be apart: a pixel is over when any channel is more than
/// `levels` from the reference's, no more than `allowedFraction` of the pixels may be over, and no channel
/// may be more than `cap` from it. The defaults are the corpus's, as the desktop runner reads them.
public struct Tolerance: Equatable, Sendable {
    /// How far a channel may be from the reference's before its pixel is over.
    public let levels: UInt8
    /// The fraction of the pixels that may be over.
    public let allowedFraction: Double
    /// How far any channel may be from the reference's at all.
    public let cap: UInt8

    /// A tolerance of `levels`, with `allowedFraction` of the pixels allowed over it and none past `cap`.
    public init(levels: UInt8, allowedFraction: Double, cap: UInt8) {
        self.levels = levels
        self.allowedFraction = allowedFraction
        self.cap = cap
    }
}

/// The names a folder holds when the steps are done, and no others.
public struct Folder: Decodable, Sendable {
    /// Relative to the scenario's folder, `.` the folder itself.
    public let path: String
    /// The names the folder holds, and no others.
    public let holds: [String]

    private enum CodingKeys: String, CodingKey, CaseIterable { case path, holds }

    /// Reads one folder rule's table, refusing a key the runner does not read.
    public init(from decoder: any Decoder) throws {
        let table = try decoder.table(CodingKeys.self, allowing: names(CodingKeys.self))
        path = try table.decode(String.self, forKey: .path)
        holds = try table.decode([String].self, forKey: .holds)
    }
}
