// What every runner of the corpus holds alike: each table of `runner-rules.toml` made through this runner's own code,
// as the desktop's and Kotlin's tests make it through theirs. A line is held to the table's scalar for scalar, as
// `JSONKey` compares texts, where `String`'s own equality takes two spellings of an accent as one.

import CraftBridge
import CraftBridgeEffectsConformance
import Foundation
import Testing

/// The name this suite's folders are made under and removed under together.
private let scenarioFoldersName = "runner-rules"

@Suite(Removing(name: scenarioFoldersName)) struct RunnerRulesTests {
    @Test func everyValueIsWrittenAsTheTableSays() throws {
        struct Case: Decodable { let json, text: String }
        for one in try runnerRules("value") as [Case] {
            #expect(JSONKey(try JSONValue(jsonText: one.json).shown) == JSONKey(one.text), "\(one.json)")
        }
    }

    @Test func everyFolderRuleIsHeldAsTheTableSays() throws {
        struct Case: Decodable {
            let names: [String]
            let rule: Folder
            let fails: String?
        }
        for one in try runnerRules("folder") as [Case] {
            let failure = ScenarioRunner.failure(of: one.rule, holding: one.names)
            #expect(failure.map { JSONKey($0) } == one.fails.map { JSONKey($0) }, "\(one.names)")
        }
    }

    @Test func everyFigureIsReadAsTheTableSays() throws {
        struct Case: Decodable {
            let figures: JSONValue
            let expect: Expect
            let equals: JSONValue?
            let length: Int?
            let fails: String?
        }
        for one in try runnerRules("figure") as [Case] {
            switch Result(catching: { try one.expect.resolved(one.figures) }) {
            case .success(let expect):
                #expect(one.fails == nil && expect.equals == one.equals && expect.length == one.length, "\(one.expect)")
            case .failure(let refused):
                let wanted = one.fails.map { RunnerFailure(description: $0) }
                #expect(refused as? RunnerFailure == wanted, "\(one.expect)")
            }
        }
    }

    @Test func everyPointerOfAComparisonIsReadAsTheTableSays() throws {
        struct Case: Decodable {
            let rule, refused: String

            private enum Keys: String, CodingKey, CaseIterable {
                case rule, refused
            }

            init(from decoder: any Decoder) throws {
                let row = try decoder.table(Keys.self, allowing: names(Keys.self))
                rule = try row.decode(String.self, forKey: .rule)
                refused = try row.decode(String.self, forKey: .refused)
            }
        }
        struct Table: Decodable {
            let corpus: String
            let cases: [Case]

            private enum Keys: String, CodingKey, CaseIterable {
                case corpus, cases
            }

            init(from decoder: any Decoder) throws {
                let row = try decoder.table(Keys.self, allowing: names(Keys.self))
                corpus = try row.decode(String.self, forKey: .corpus)
                cases = try row.decode([Case].self, forKey: .cases)
            }
        }
        for table in try runnerRules("same") as [Table] {
            #expect(throws: Never.self) { try Corpus(toml: table.corpus) }
            for one in table.cases {
                #expect(throws: RunnerFailure(description: one.refused)) { try Corpus(toml: table.corpus + one.rule) }
            }
        }
    }

    @Test func everyAnswerIsJudgedAsTheTableSays() throws {
        struct Case: Decodable {
            let prints: [[String]]
            let says: String?
            let step, output: Int?
            let own, beside: [String]?

            private enum Keys: String, CodingKey, CaseIterable {
                case prints, says, step, output, own, beside
            }

            init(from decoder: any Decoder) throws {
                let row = try decoder.table(Keys.self, allowing: names(Keys.self))
                prints = try row.decode([[String]].self, forKey: .prints)
                says = try row.decodeIfPresent(String.self, forKey: .says)
                step = try row.decodeIfPresent(Int.self, forKey: .step)
                output = try row.decodeIfPresent(Int.self, forKey: .output)
                own = try row.decodeIfPresent([String].self, forKey: .own)
                beside = try row.decodeIfPresent([String].self, forKey: .beside)
            }
        }
        for one in try runnerRules("answer") as [Case] {
            let outputs = try one.prints.map { try $0.map { try JSONValue(jsonText: $0) } }
            let said = one.says.map { [$0] } ?? []
            func judged(_ pointer: String) throws -> [String] {
                let expect: JSONValue = [
                    "step": .number(Double(one.step ?? 0)), "output": .number(Double(one.output ?? 0)),
                    "pointer": .string(pointer), "length": 1,
                ]
                let read = try JSONDecoder().decode(Expect.self, from: Data(try expect.jsonText().utf8))
                return try ReportedFailure.unstated(by: [read], in: outputs)
            }
            #expect(try ReportedFailure.unstated(by: [], in: outputs) == said, "\(one.prints), stated nowhere")
            for pointer in one.own ?? [] {
                #expect(try judged(pointer).isEmpty, "\(one.prints), stated at `\(pointer)`")
            }
            for pointer in one.beside ?? [] {
                #expect(try judged(pointer) == said, "\(one.prints): `\(pointer)` states nothing of the failure")
            }
        }
    }

    @Test func aPathUnderTheContainerIsReadAndWrittenInTheScenariosFolder() async throws {
        for one in try runnerRules("container") as [[String: String]] {
            let corpus = try Corpus(toml: try #require(one["corpus"]))
            let scenario = try #require(corpus.scenarios.first)
            let outcome = await ScenarioRunner(root: runFolder(scenarioFoldersName)).run(scenario)
            #expect(outcome.failures.isEmpty && outcome.steps == 1, "\(outcome.failures)")
        }
    }
}
