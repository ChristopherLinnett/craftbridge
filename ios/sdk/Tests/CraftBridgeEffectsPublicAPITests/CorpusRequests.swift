// The conformance corpus's requests as these tests take them. The corpus is read by its one reader, the
// model of `CraftBridgeEffectsConformance` the conformance suite reads it by; what is here is what holding a
// door to its typed call needs on top of it: which of a scenario's calls go through a door, the JSON text a
// binding to another language carries a call's parameters and its reply as, and what two makings of one
// method's request may differ in: what the corpus's own rules say, and what one session or one process names
// on its own, which no rule can.

import CraftBridge
import CraftBridgeEffectsConformance
import Foundation

extension JSONValue {
    /// The value an object holds under `key`, or nil for a missing key or a value that is no object.
    subscript(key: String) -> JSONValue? {
        guard case .object(let fields) = self else { return nil }
        return fields[key]
    }

    /// The fields of an object, or none for any other value.
    var fields: [String: JSONValue] {
        guard case .object(let fields) = self else { return [:] }
        return fields
    }

    /// The value as the JSON text a binding hands on, through `JSONEncoder`: `JSONValue` is `Codable`, which
    /// is all another package has to write one with.
    func writtenAsJSON() throws -> String {
        String(decoding: try JSONEncoder().encode(self), as: UTF8.self)
    }

    /// The value JSON text holds, through `JSONDecoder`: how another package reads the parameters it is handed.
    init(readingJSON text: String) throws {
        self = try JSONDecoder().decode(JSONValue.self, from: Data(text.utf8))
    }

    /// The value with whatever `pointer` (RFC 6901) names taken out: a key of an object removed, an item of
    /// an array made null, so the items after it keep their places. A pointer that names nothing changes
    /// nothing.
    func omitting(_ pointer: String) -> JSONValue {
        guard let tokens = Self.pointerTokens(pointer) else { return self }
        return omitting(tokens[...])
    }

    private func omitting(_ tokens: ArraySlice<String>) -> JSONValue {
        guard let token = tokens.first else { return self }
        let rest = tokens.dropFirst()
        switch self {
        case .object(var fields):
            // The member is found by its key's scalars, as the pointer's token names it. The key found is the
            // dictionary's own, so the subscript then reaches that member and no other.
            guard let (key, inner) = Self.member(of: fields, named: token) else { return self }
            if rest.isEmpty {
                fields.removeValue(forKey: key)
            } else {
                fields[key] = inner.omitting(rest)
            }
            return .object(fields)
        case .array(var items):
            guard let at = Self.arrayIndex(token), items.indices.contains(at) else { return self }
            items[at] = rest.isEmpty ? .null : items[at].omitting(rest)
            return .array(items)
        default:
            return self
        }
    }

    /// The value with every number made zero: what is left says what was measured, and not how long it took.
    var unmeasured: JSONValue {
        switch self {
        case .number: .number(0)
        case .array(let items): .array(items.map(\.unmeasured))
        case .object(let fields): .object(fields.mapValues(\.unmeasured))
        default: self
        }
    }

    /// The undo states' ids taken out of an `edit.history.list` answer: the engine draws a state's id afresh
    /// for every session, so two makings of one step differ in these and in nothing else, and a state stands
    /// or falls by its label, its place and its current mark, which stay compared.
    var unstated: JSONValue {
        guard case .object(var fields) = self, case .array(let states)? = fields["states"] else { return self }
        fields["states"] = .array(
            states.map { state in
                guard case .object(var fields) = state, fields["id"] != nil else { return state }
                fields["id"] = nil
                return .object(fields)
            })
        return .object(fields)
    }
}

extension Call {
    /// What ``Measured`` names the call's answer by, or nil for a line of MCP, which goes through no door:
    /// a request's method, bar a method that reports progress, which answers the render's own report
    /// whichever method it is, so what a rule of the corpus says of one such method's answer it says of
    /// every such method's.
    var measuredAs: String? {
        switch self {
        case .request(let method, _, _, nil, _): method
        case .request: "a render"
        case .frame: "a frame"
        case .mcp: nil
        }
    }
}

extension Step {
    /// The step's calls that go through one of the three doors, in order: every call but a line of MCP,
    /// which `mcp(_:)` takes.
    var doorCalls: [Call] { calls.filter { $0.measuredAs != nil } }

    /// Whether the step can be made only once in a process. A step whose app names a plug-in folder loads its
    /// plug-in into EffectCraft's registry of effects, which is the process's and not the engine's, so the
    /// same load on a second engine of the process is refused: the effect's id is already registered.
    var isMadeOncePerProcess: Bool { host?.plugins != nil }
}

/// The template instances one making of a scenario's answers name, each numbered by the place it first took
/// among them. EffectCraft answers an instance's identity under `instance`: a number drawn from a count its
/// process keeps, for every instance an edit makes and every instance of a project it opens, and never drawn
/// twice in a process (`InstanceIds::mint` and `assign_instance_ids` at `crates/project/src/essential.rs:301-353`
/// of the pinned EffectCraft, called for an opened project at `crates/engine/src/session/edit.rs:297-301`).
/// Every step here opens its project on an engine of its own, and the two makings of a scenario run in one
/// process, so the later making names each instance by a later number than the earlier one did. An identity
/// says which instance an answer means and nothing more: two makings answer alike when each names its
/// instances in the same pattern, which these numbers show, so an answer that names an instance an earlier
/// answer of its making named, where the other making names a new one, still differs.
struct Instances: Sendable {
    /// The key EffectCraft's commands answer an instance's identity under (`comp.info` for each layer that
    /// is one, `essential.instance`, `essential.importTemplate` and `layer.addItem`).
    private static let key = "instance"
    /// The number each identity met so far was given, in the order they were met.
    private var numbers: [Double: Double] = [:]

    /// `answer` with every number under ``key``, at any depth, replaced by its identity's number: the one
    /// it was given when an earlier answer met it, or the next. An object's keys are read in their order,
    /// so one answer is numbered alike whatever order its dictionary keeps them in, and a value of any
    /// other kind under the key is no identity and stays as it is.
    mutating func numbered(_ answer: JSONValue) -> JSONValue {
        switch answer {
        case .array(let items):
            return .array(items.map { numbered($0) })
        case .object(let fields):
            var kept: [String: JSONValue] = [:]
            for key in fields.keys.sorted() {
                guard let value = fields[key] else { continue }
                if key == Self.key, case .number(let identity) = value {
                    kept[key] = .number(number(of: identity))
                } else {
                    kept[key] = numbered(value)
                }
            }
            return .object(kept)
        default:
            return answer
        }
    }

    /// The number of `identity`: the one it was given when it was first met, or the next one now.
    private mutating func number(of identity: Double) -> Double {
        if let number = numbers[identity] { return number }
        let next = Double(numbers.count + 1)
        numbers[identity] = next
        return next
    }
}

/// What the corpus's own rules say two makings of one method's request may differ in, so that what is
/// compared is what the engine answered and never how long this machine took over it.
struct Measured: Sendable {
    /// The methods whose answer is what EffectCraft's own commands answer: `exec` one command's, and `run`
    /// each of its steps'. Only there is an `instance` the identity ``Instances`` numbers; the plug-in's own
    /// `template.open` answers under that key the layer that holds the template, which every making names
    /// alike, so it is compared as it is.
    private static let answeringCommands: Set<String> = ["exec", "run"]
    /// The pointers of the values an answer measures rather than answers, such as a render's seconds, by
    /// what the answer is named by (`Call.measuredAs`).
    private var omitted: [String: Set<String>] = [:]
    /// The answers that are measurements throughout, by the same names: only what was measured is compared.
    private var throughout: Set<String> = []

    /// What the rules of `scenarios` say: a rule is about what its step prints, which is the answer to the
    /// step's last call.
    init(by scenarios: [Scenario]) {
        for scenario in scenarios {
            for rule in scenario.sames where scenario.steps.indices.contains(rule.step) {
                guard let call = scenario.steps[rule.step].calls.last?.measuredAs else { continue }
                switch rule.kind {
                case .timings: throughout.insert(call)
                case .output: omitted[call, default: []].formUnion(rule.omit)
                }
            }
        }
    }

    /// `answer`, the answer of a call named `call` here, with what the corpus says it measures taken out,
    /// with the undo states' session-drawn ids taken out whatever the call, and with the instances an answer
    /// of EffectCraft's commands names numbered by `instances`, those its making's answers named before it: a
    /// corpus rule names neither, for they are not what the step measures but what one session names its own
    /// history by, and one process its instances.
    func comparable(_ answer: JSONValue, of call: String, instances: inout Instances) -> JSONValue {
        if throughout.contains(call) { return answer.unmeasured }
        let kept = (omitted[call] ?? []).reduce(answer.unstated) { $0.omitting($1) }
        return Self.answeringCommands.contains(call) ? instances.numbered(kept) : kept
    }
}

/// Two makings of one scenario held to each other answer by answer, in the order both made them: each answer
/// with what the corpus's rules let differ taken out, and with the instances it names numbered among those its
/// own making's answers named before it, each making's apart from the other's.
struct Comparison: Sendable {
    /// What the corpus's rules let two makings of one request differ in.
    private let measured: Measured
    /// The instances the first making's answers named so far.
    private var made = Instances()
    /// The instances the other making's answers named so far.
    private var other = Instances()

    init(by measured: Measured) {
        self.measured = measured
    }

    /// The answers the two makings gave one call, named `call` as ``Call/measuredAs`` names it: `answer` the
    /// first making's and `otherAnswer` the other's, each as it is compared.
    mutating func comparable(_ answer: JSONValue, _ otherAnswer: JSONValue, of call: String) -> (JSONValue, JSONValue) {
        (
            measured.comparable(answer, of: call, instances: &made),
            measured.comparable(otherAnswer, of: call, instances: &other)
        )
    }
}

/// The corpus as these tests take it: the scenarios the plug-in runs that make a call through a door, in
/// the order the file has them, and what its rules say two makings of one request may differ in.
struct DoorCorpus: Sendable {
    let scenarios: [Scenario]
    let measured: Measured

    /// The corpus, or none of it when the file does not read, which ``GenericDoorTests`` reports.
    static let read = Result { try DoorCorpus() }

    /// The scenarios the parameterised test runs: none when the corpus does not read.
    static var scenarios: [Scenario] { (try? read.get())?.scenarios ?? [] }

    private init() throws {
        scenarios = try Corpus(file: Corpus.file).scenarios.filter { scenario in
            scenario.sides.runsPlugin && scenario.steps.contains { !$0.doorCalls.isEmpty }
        }
        measured = Measured(by: scenarios)
    }
}
