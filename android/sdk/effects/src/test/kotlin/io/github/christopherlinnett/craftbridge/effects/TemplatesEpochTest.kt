// Uses of an opened template instance after its project was replaced: the epoch `info` answers beside
// the reads decides, the same use before a replacement is taken as today, a replaced project refuses
// each door in the pinned sentence and sends nothing, and an answer with no epoch is the engine
// answering badly, the open's own guard and the uses' alike.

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

class TemplatesEpochTest {
    @Test
    fun aUseAfterTheProjectWasReplacedNamesTheReplacementAndSendsNothing() {
        val asked = Asked()
        var epoch = 1.0
        val engine =
            EffectsEngine(fakeCore()) { method, params ->
                // The engine's own answers: `info` carries the epoch of the project it reads, and the
                // project the transport sees replaced takes a new one, as a new project at the pin does.
                if ((params as? JSONValue.Object)?.entries?.get("command") == JSONValue.Text("file.newProject")) {
                    epoch += 1.0
                }
                asked.record(method, params)
                when (method) {
                    "template.open" -> openAnswer
                    "info" -> JSONValue.Object(mapOf("projectEpoch" to JSONValue.Number(epoch)))
                    else -> JSONValue.Text("done")
                }
            }
        val card = await { engine.templates.open("/cards/birthday.ectemplate") }.getOrThrow()
        // The same use before any replacement is taken as today: the essential.set stands and answers.
        await { card.set("Name", "Sam".jsonValue) }.getOrThrow()
        await { engine.exec("file.newProject") }.getOrThrow()
        // The text door refuses by name, in the pinned sentence its user is told.
        val textDoor = assertIs<ProjectReplacedException>(await { card.set("Name", "Wilma".jsonValue) }.exceptionOrNull())
        assertEquals(REPLACED_WORDS, textDoor.detail)
        assertEquals(REPLACED_WORDS, textDoor.message)
        // The media door refuses the same way, before its file is ever looked at.
        val mediaDoor = assertIs<ProjectReplacedException>(await { card.set("Photo", File("/sdcard/Download/dog.mp4")) }.exceptionOrNull())
        assertEquals(REPLACED_WORDS, mediaDoor.message)
        // Nothing was sent: the asks are the open, its epoch read, the one essential.set from before
        // the replacement, the replacing call itself, and one epoch read for each refusal — nothing else.
        assertEquals(
            listOf("template.open", "info", "info", "exec", "exec", "info", "info"),
            asked.all.map { it.first },
        )
        assertEquals(essentialSet("Name", JSONValue.Text("Sam")), asked.all.sends()[1].second)
    }

    @Test
    fun anOpenTheEngineAnswersNoEpochForIsTheEngineAnsweringBadly() {
        val asked = Asked(scripted = mapOf("template.open" to openAnswer))
        val refusal = assertIs<InternalErrorException>(await { fakeEngine(asked).templates.open("/x.ectemplate") }.exceptionOrNull())
        assertEquals("`info` answered no project epoch", refusal.detail)
        assertEquals(refusal.detail, refusal.message)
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
