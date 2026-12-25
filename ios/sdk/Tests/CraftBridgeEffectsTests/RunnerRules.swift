// What every runner of the corpus holds alike, `runner-rules.toml` beside the corpus, as this runner and its tests read
// it, and the one rule of that file a runner reads as it runs: what a failure inside an answer is, and what states it.

import CraftBridge
import CraftBridgeEffectsConformance
import Foundation

/// A row of a table of `runner-rules.toml`, whose `CodingKeys` are every key it may hold.
protocol RunnerRow: Decodable {
    associatedtype CodingKeys: CodingKey, CaseIterable
}

/// A row read as strictly as a table of the corpus is: one with a key its `CodingKeys` do not name is refused.
struct StrictRow<Row: RunnerRow>: Decodable {
    let row: Row

    init(from decoder: any Decoder) throws {
        _ = try decoder.table(Row.CodingKeys.self, allowing: names(Row.CodingKeys.self))
        row = try Row(from: decoder)
    }
}

/// The rows of the table `name` of `runner-rules.toml`, which says what each of its tables holds. A table that is not
/// there or that holds nothing is refused.
func runnerRules<Row: RunnerRow>(_ name: String) throws -> [Row] {
    let text = try String(contentsOf: conformanceFile("runner-rules.toml"), encoding: .utf8)
    let table = try JSONValue(toml: text, of: "runner-rules.toml").value(at: "/\(name)") ?? []
    let rows = try JSONDecoder().decode([StrictRow<Row>].self, from: Data(try table.jsonText().utf8))
    if rows.isEmpty { throw RunnerFailure(description: "runner-rules.toml: the table `\(name)` holds nothing") }
    return rows.map(\.row)
}

/// A failure a step can answer inside its output: a row of the table `failure`, which says how one is reported and
/// where it is stated.
struct ReportedFailure: RunnerRow {
    enum CodingKeys: CodingKey, CaseIterable { case reports, fields }

    private let reports: [String: String]
    private let fields: [String]

    /// The rows of the table, read once, or why they do not read: a runner without them can judge no step.
    private static let rows = Result { try runnerRules("failure") as [ReportedFailure] }

    /// The failures `document` reports, each as its own fields, with the index of its answer in front where the
    /// document is a list of them.
    static func reported(by document: JSONValue) throws -> [[String]] {
        let rows = try rows.get()
        let answers: [(at: String, answer: JSONValue)] =
            if case .array(let members) = document {
                members.enumerated().map { ("/\($0)", $1) }
            } else {
                [("", document)]
            }
        return answers.flatMap { at, answer in
            rows.filter { $0.isReported(by: answer) }.map { row in row.fields.map { at + $0 } }
        }
    }

    private func isReported(by answer: JSONValue) -> Bool {
        reports.allSatisfy { pointer, holds in
            switch (holds, answer.value(at: pointer)) {
            case (_, nil): false
            case ("any", _), ("string", .string): true
            case (_, let found?): found.shown == holds
            }
        }
    }

    /// The failures `outputs`, the documents each step printed, report that no expectation of `expects` states, each
    /// naming its step. What is held of one document says nothing of another.
    static func unstated(by expects: [Expect], in outputs: [[JSONValue]]) throws -> [String] {
        var failures: [String] = []
        for (step, documents) in outputs.enumerated() {
            for (output, document) in documents.enumerated() {
                let held = expects.filter { ($0.step, $0.output) == (step, output) }.map(\.pointer)
                let stated = { (fields: [String]) in
                    try fields.contains { field in try held.contains { try isStated($0, by: field) } }
                }
                if try !reported(by: document).allSatisfy(stated) {
                    let what = "the answer reports a failure the scenario states nothing of"
                    failures.append("step \(step): \(what): \(document.shown)")
                }
            }
        }
        return failures
    }

    /// Whether an expectation of `pointer` is at the failure's own `field` or below it. One above it, or beside it,
    /// is at a field a successful answer would hold as well.
    private static func isStated(_ pointer: String, by field: String) throws -> Bool {
        let (tokens, wanted) = (try JSONValue.pointerTokens(pointer), try JSONValue.pointerTokens(field))
        return tokens.count >= wanted.count && zip(tokens, wanted).allSatisfy { $1 == "*" || $0 == $1 }
    }
}
