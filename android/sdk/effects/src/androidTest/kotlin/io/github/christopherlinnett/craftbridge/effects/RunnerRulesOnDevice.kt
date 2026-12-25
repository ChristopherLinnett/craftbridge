// What every runner of the corpus holds alike: each table of `runner-rules.toml` made through this runner's own code,
// as the desktop's and Swift's tests make it through theirs.

package io.github.christopherlinnett.craftbridge.effects

import android.content.Context
import io.github.christopherlinnett.craftbridge.core.JSONValue

private const val RUNNER_RULES = "runner-rules.toml"

private val tables = setOf("value", "folder", "figure", "container", "same", "failure", "answer")

/**
 * The rows of the table [name] of `runner-rules.toml` beside the corpus, which says what each of its tables holds, each
 * with every key of [keys] and none beside them but [optional].
 */
internal fun runnerRules(
    context: Context,
    name: String,
    vararg keys: String,
    optional: Set<String> = emptySet(),
): List<Table> {
    val rows =
        Table(tomlDocument(assetText(context, RUNNER_RULES), RUNNER_RULES), tables).tables(name) { value ->
            val row = Table(value, setOf(*keys) + optional)
            val missing = keys.firstOrNull { row.value(it) == null }
            if (missing != null) throw RunnerFailure("$RUNNER_RULES: a row of the table `$name` lacks the key `$missing`")
            row
        }
    return rows.ifEmpty { throw RunnerFailure("$RUNNER_RULES: the table `$name` holds nothing") }
}

private val valueCheck =
    Case("every value is written as the table says") { context ->
        for (case in runnerRules(context, "value", "json", "text")) {
            agreed(jsonValueOf(case.text("json")).shown, case.text("text"), case.text("json"))
        }
    }

private val folderCheck =
    Case("every folder rule is held as the table says") { context ->
        for (case in runnerRules(context, "folder", "names", "rule", optional = setOf("fails"))) {
            val names = case.texts("names").orEmpty()
            agreed(ScenarioRunner.failure(decodeFolder(case.required("rule")), names), case.textOrNull("fails"), "$names")
        }
    }

private val figureCheck =
    Case("every figure is read as the table says") { context ->
        for (case in runnerRules(context, "figure", "figures", "expect", optional = setOf("equals", "length", "fails"))) {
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

private val sameCheck =
    Case("every pointer of a comparison is read as the table says") { context ->
        for (table in runnerRules(context, "same", "corpus", "cases")) {
            corpusOf(table.text("corpus"))
            for (case in table.tables("cases") { Table(it, setOf("rule", "refused")) }) {
                agreed(refusal(table.text("corpus") + case.text("rule")), case.text("refused"), case.text("rule"))
            }
        }
    }

/** The documents a step of a case prints, each of which the table holds as its text. */
private fun documentsOf(step: JSONValue): List<JSONValue> =
    (step as JSONValue.Array).values.map { jsonValueOf((it as JSONValue.Text).value) }

private val answerCheck =
    Case("every answer is judged as the table says") { context ->
        val reported = ReportedFailures(context)
        for (case in runnerRules(context, "answer", "prints", optional = setOf("says", "step", "output", "own", "beside"))) {
            val outputs = case.tables("prints", ::documentsOf)
            val said = listOfNotNull(case.textOrNull("says"))
            val judged = { pointer: String ->
                val (step, output) = listOf("step", "output").map { num(case.number(it) ?: 0.0) }
                val expect = decodeExpect(obj("step" to step, "output" to output, "pointer" to str(pointer)))
                reported.unstated(listOf(expect), outputs)
            }
            agreed(reported.unstated(emptyList(), outputs), said, "$said, stated nowhere")
            for (pointer in case.texts("own").orEmpty()) {
                agreed(judged(pointer), emptyList(), "$said, stated at `$pointer`")
            }
            for (pointer in case.texts("beside").orEmpty()) {
                agreed(judged(pointer), said, "`$pointer`, which states nothing of the failure")
            }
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
internal val runnerRulesChecks: List<Case> = listOf(valueCheck, folderCheck, figureCheck, sameCheck, answerCheck, containerCheck)
