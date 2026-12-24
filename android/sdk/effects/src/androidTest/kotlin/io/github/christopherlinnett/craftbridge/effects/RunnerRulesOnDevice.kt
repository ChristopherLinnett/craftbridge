// What every runner of the corpus holds alike: each table of `runner-rules.toml` made through this runner's own code,
// as the desktop's and Swift's tests make it through theirs.

package io.github.christopherlinnett.craftbridge.effects

import android.content.Context

private const val RUNNER_RULES = "runner-rules.toml"

/**
 * The cases of the table [name] of `runner-rules.toml` beside the corpus, which says what each of its tables holds, none
 * with a key but [keys].
 */
private fun runnerRules(
    context: Context,
    name: String,
    vararg keys: String,
): List<Table> {
    val rules = Table(tomlDocument(assetText(context, RUNNER_RULES), RUNNER_RULES), setOf("value", "folder", "figure", "container"))
    val cases = rules.tables(name) { Table(it, setOf(*keys)) }
    require(cases.isNotEmpty()) { "the table `$name` holds no case" }
    return cases
}

private val valueCheck =
    Case("every value is written as the table says") { context ->
        for (case in runnerRules(context, "value", "json", "text")) {
            agreed(jsonValueOf(case.text("json")).shown, case.text("text"), case.text("json"))
        }
    }

private val folderCheck =
    Case("every folder rule is held as the table says") { context ->
        for (case in runnerRules(context, "folder", "names", "rule", "fails")) {
            val names = case.texts("names").orEmpty()
            agreed(ScenarioRunner.failure(decodeFolder(case.required("rule")), names), case.textOrNull("fails"), "$names")
        }
    }

private val figureCheck =
    Case("every figure is read as the table says") { context ->
        for (case in runnerRules(context, "figure", "figures", "expect", "equals", "length", "fails")) {
            val expect = decodeExpect(case.required("expect"))
            val read =
                try {
                    expect.resolved(case.required("figures")).let { listOf(it.equals, it.length, null) }
                } catch (refused: RunnerFailure) {
                    listOf(null, null, refused.description)
                }
            agreed(read, listOf(case.value("equals"), case.int("length"), case.textOrNull("fails")), "$expect")
        }
    }

private val containerCheck =
    Case("a path under the container is read and written in the scenario's folder") { context ->
        for (case in runnerRules(context, "container", "corpus")) {
            val outcome = outcomeOf(context, scenarioOf(case.text("corpus")))
            require(outcome.failures.isEmpty() && outcome.steps == 1) { "${outcome.failures}" }
        }
    }

/** The checks of what every runner holds alike. */
internal val runnerRulesChecks: List<Case> = listOf(valueCheck, folderCheck, figureCheck, containerCheck)
