// What every runner of the corpus holds alike: each table of `runner-rules.toml` made through this runner's own code,
// as the desktop's and Kotlin's tests make it through theirs. A line is held to the table's scalar for scalar, as
// `JSONKey` compares texts, where `String`'s own equality takes two spellings of an accent as one.

import CraftBridge
import CraftBridgeEffectsConformance
import Foundation
import Testing

/// The cases of the table `name` of `runner-rules.toml` beside the corpus, which says what each of its tables holds.
private func runnerRules<Case: Decodable>(_ name: String) throws -> [Case] {
    let text = try String(contentsOf: conformanceFile("runner-rules.toml"), encoding: .utf8)
    let table = try #require(try JSONValue(toml: text, of: "runner-rules.toml").value(at: "/\(name)"))
    let cases = try JSONDecoder().decode([Case].self, from: Data(try table.jsonText().utf8))
    try #require(!cases.isEmpty, "the table `\(name)` holds no case")
    return cases
}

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

    @Test func aPathUnderTheContainerIsReadAndWrittenInTheScenariosFolder() async throws {
        for one in try runnerRules("container") as [[String: String]] {
            let corpus = try Corpus(toml: try #require(one["corpus"]))
            let scenario = try #require(corpus.scenarios.first)
            let outcome = await ScenarioRunner(root: runFolder(scenarioFoldersName)).run(scenario)
            #expect(outcome.failures.isEmpty && outcome.steps == 1, "\(outcome.failures)")
        }
    }
}
