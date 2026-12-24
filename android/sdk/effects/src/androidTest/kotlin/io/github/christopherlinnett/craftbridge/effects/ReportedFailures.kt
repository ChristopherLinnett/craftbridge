// The failures a step can answer inside its output, as every runner of the corpus judges them.

package io.github.christopherlinnett.craftbridge.effects

import android.content.Context
import io.github.christopherlinnett.craftbridge.core.JSONValue

/** The rows of the table `failure` of `runner-rules.toml`, which says how a failure is reported and where it is stated. */
internal class ReportedFailures(
    context: Context,
) {
    private class Row(
        private val reports: Map<String, String>,
        val fields: List<String>,
    ) {
        fun isReportedBy(answer: JSONValue): Boolean =
            reports.all { (pointer, what) ->
                val found = answer.valueAt(pointer)
                when (what) {
                    "string" -> found is JSONValue.Text
                    "any" -> found != null
                    else -> found?.shown == what
                }
            }
    }

    private val rows =
        runnerRules(context, "failure", "reports", "fields").map { row ->
            for (key in listOf("reports", "fields")) {
                if (row.value(key) == null) {
                    throw RunnerFailure("the table `failure` holds a row without the key `$key`")
                }
            }
            Row(row.textsOf("reports", "pointer", "a text"), row.texts("fields").orEmpty())
        }

    /**
     * The failures [document] reports, each as its own fields, with the index of its answer in front where the document
     * is a list of them.
     */
    fun reportedBy(document: JSONValue): List<List<String>> {
        val members = (document as? JSONValue.Array)?.values?.mapIndexed { index, member -> "/$index" to member }
        return (members ?: listOf("" to document)).flatMap { (at, answer) ->
            rows.filter { it.isReportedBy(answer) }.map { row -> row.fields.map { at + it } }
        }
    }

    /**
     * The failures [outputs], the documents each step printed, report that no expectation of [expects] states, each naming
     * its step. What is held of one document says nothing of another.
     */
    fun unstated(
        expects: List<Expect>,
        outputs: List<List<JSONValue>>,
    ): List<String> =
        outputs.flatMapIndexed { step, documents ->
            documents
                .filterIndexed { output, document ->
                    val held = expects.filter { it.step == step && it.output == output }.map { it.pointer }
                    !reportedBy(document).all { fields -> fields.any { field -> held.any { isStated(it, field) } } }
                }.map { "step $step: the answer reports a failure the scenario states nothing of: ${it.shown}" }
        }

    /**
     * Whether an expectation of [pointer] is at the failure's own [field] or below it. One above it, or beside it, is at a
     * field a successful answer would hold as well.
     */
    private fun isStated(
        pointer: String,
        field: String,
    ): Boolean {
        val (tokens, wanted) = pointerTokens(pointer) to pointerTokens(field)
        return tokens.size >= wanted.size && tokens.zip(wanted).all { (token, own) -> own == "*" || token == own }
    }
}
