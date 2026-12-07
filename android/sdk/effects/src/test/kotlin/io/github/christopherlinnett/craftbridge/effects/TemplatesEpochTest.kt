// Uses of an opened template instance after its project was replaced: the epoch `info` answers beside
// the reads decides, the same use before a replacement is taken as today, a replaced project refuses
// each door in the pinned sentence and sends nothing, an open a replacement overtakes keeps the project
// before it, and an answer with no epoch is the engine answering badly, the open's own guard and the
// uses' alike.

package io.github.christopherlinnett.craftbridge.effects

import io.github.christopherlinnett.craftbridge.core.InternalErrorException
import io.github.christopherlinnett.craftbridge.core.JSONValue
import io.github.christopherlinnett.craftbridge.core.ProjectReplacedException
import io.github.christopherlinnett.craftbridge.core.jsonValue
import java.io.File
import kotlin.test.Test
import kotlin.test.assertEquals
import kotlin.test.assertIs

/** The sentence a refused use answers with, pinned word for word beside Swift's. */
private const val REPLACED_WORDS =
    "the project this instance was opened in has been replaced: the ids it holds now name another project's items, or nothing"

/** What a `template.open` of the card with no values sends. */
private val openCard =
    JSONValue.Object(mapOf("template" to JSONValue.Text("/cards/birthday.ectemplate"), "values" to JSONValue.Object(emptyMap())))

/** A transport that answers as the engine does, whose project is replaced once each request [replaces]
 * names has been answered: the epoch `info` answers then moves on, as a new project's does at the pin,
 * and every request after it reads the new project. */
private class Replacing(
    private val replaces: (method: String, params: JSONValue) -> Boolean,
) {
    val asked = Asked()
    private var epoch = 1.0
    val engine =
        EffectsEngine(fakeCore()) { method, params ->
            val answer =
                when (method) {
                    "template.open" -> openAnswer
                    "info" -> JSONValue.Object(mapOf("projectEpoch" to JSONValue.Number(epoch)))
                    else -> JSONValue.Text("done")
                }
            asked.record(method, params)
            if (replaces(method, params)) epoch += 1.0
            answer
        }
}

class TemplatesEpochTest {
    @Test
    fun aUseAfterTheProjectWasReplacedNamesTheReplacementAndSendsNothing() {
        // What the engine is sent to replace the project, which the stand-in replaces it on.
        val newProject = exec("file.newProject", JSONValue.Object(emptyMap()))
        val transport = Replacing { _, params -> params == newProject }
        val card = await { transport.engine.templates.open("/cards/birthday.ectemplate") }.getOrThrow()
        // The same use before any replacement is taken as today: the essential.set stands and answers.
        await { card.set("Name", "Sam".jsonValue) }.getOrThrow()
        await { transport.engine.file.newProject() }.getOrThrow()
        // The text door refuses by name, in the pinned sentence its user is told.
        val textDoor = assertIs<ProjectReplacedException>(await { card.set("Name", "Wilma".jsonValue) }.exceptionOrNull())
        assertEquals(REPLACED_WORDS, textDoor.detail)
        assertEquals(REPLACED_WORDS, textDoor.message)
        // The media door refuses the same way, before its file is ever looked at.
        val mediaDoor = assertIs<ProjectReplacedException>(await { card.set("Photo", File("/sdcard/Download/dog.mp4")) }.exceptionOrNull())
        assertEquals(REPLACED_WORDS, mediaDoor.message)
        // Nothing of the refused uses was sent: what went out is the open, the one essential.set from
        // before the replacement, and the replacing call itself.
        assertEquals(
            listOf("template.open" to openCard, "exec" to essentialSet("Name", JSONValue.Text("Sam")), "exec" to newProject),
            transport.asked.all.sends(),
        )
    }

    @Test
    fun anInstanceWhoseOpenAReplacementOvertookRefusesEveryUse() {
        // The project is replaced as `template.open` answers, so its ids are the old project's and every
        // request after it reads the new one: the instance must keep the epoch its ids came from.
        val transport = Replacing { method, _ -> method == "template.open" }
        val card = await { transport.engine.templates.open("/cards/birthday.ectemplate") }.getOrThrow()
        assertIs<ProjectReplacedException>(await { card.set("Name", "Sam".jsonValue) }.exceptionOrNull())
        assertIs<ProjectReplacedException>(await { card.set("Photo", File("/sdcard/Download/dog.mp4")) }.exceptionOrNull())
        assertEquals(listOf("template.open" to openCard), transport.asked.all.sends())
    }

    @Test
    fun anOpenTheEngineAnswersNoEpochForIsRefusedBeforeTheTemplateIsSent() {
        val asked = Asked(scripted = mapOf("template.open" to openAnswer, "info" to JSONValue.Object(emptyMap())))
        val refusal = assertIs<InternalErrorException>(await { fakeEngine(asked).templates.open("/x.ectemplate") }.exceptionOrNull())
        assertEquals("`info` answered no project epoch", refusal.detail)
        assertEquals(refusal.detail, refusal.message)
        // Nothing was imported: the refusal came before the open was sent.
        assertEquals(emptyList(), asked.all.sends())
    }

    @Test
    fun aUseTheEngineAnswersNoEpochForIsTheEngineAnsweringBadly() {
        val answers = ArrayDeque(listOf(epochAnswer, JSONValue.Text("done")))
        val engine =
            EffectsEngine(fakeCore()) { method, _ ->
                when (method) {
                    "template.open" -> openAnswer
                    "info" -> answers.removeFirst()
                    else -> JSONValue.Text("done")
                }
            }
        val card = await { engine.templates.open("/x.ectemplate") }.getOrThrow()
        val refusal = assertIs<InternalErrorException>(await { card.set("Name", "Sam".jsonValue) }.exceptionOrNull())
        assertEquals("`info` answered no project epoch", refusal.detail)
    }
}
