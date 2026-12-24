// Opening a template, filling its controls and what each call really sends: over a transport that
// answers the way the engine's `template.open`, `template.setMedia` and `essential.set` do.

package io.github.christopherlinnett.craftbridge.effects

import io.github.christopherlinnett.craftbridge.core.CommandFailedException
import io.github.christopherlinnett.craftbridge.core.InternalErrorException
import io.github.christopherlinnett.craftbridge.core.JSONValue
import io.github.christopherlinnett.craftbridge.core.NotFoundException
import io.github.christopherlinnett.craftbridge.core.jsonValue
import java.io.File
import kotlin.test.Test
import kotlin.test.assertEquals
import kotlin.test.assertIs
import kotlin.test.assertNull

/** An open whose answer is [answer], refused as the engine answering badly with [detail] as its detail and its message. */
private fun assertOpenRefused(
    answer: JSONValue,
    detail: String,
) {
    val asked = Asked(scripted = mapOf("template.open" to answer))
    val outcome = await { fakeEngine(asked).templates.open("/x.ectemplate") }
    val refusal = assertIs<InternalErrorException>(outcome.exceptionOrNull())
    assertEquals(detail, refusal.detail)
    assertEquals(refusal.detail, refusal.message)
}

class TemplatesCallTest {
    @Test
    fun openSendsTheTemplateAndItsValuesAndAnswersTheInstance() {
        val asked = Asked(scripted = mapOf("template.open" to openAnswer))
        val card = await { fakeEngine(asked).templates.open("/cards/birthday.ectemplate", mapOf("Name" to "Sam".jsonValue)) }.getOrThrow()
        val sent = asked.all
        assertEquals(
            JSONValue.Object(
                mapOf(
                    "template" to JSONValue.Text("/cards/birthday.ectemplate"),
                    "values" to JSONValue.Object(mapOf("Name" to JSONValue.Text("Sam"))),
                ),
            ),
            sent.single().second,
        )
        assertEquals("template.open", sent.single().first)
        assertEquals(JSONValue.Number(3.0), card.comp)
        assertEquals(1, card.warnings.size)
    }

    @Test
    fun anOpenThatAnswersNoCompositionIsTheEngineAnsweringBadly() {
        assertOpenRefused(JSONValue.Object(emptyMap()), "`template.open` answered no composition")
    }

    @Test
    fun anOpenThatAnswersNoInstanceIsTheEngineAnsweringBadly() {
        assertOpenRefused(JSONValue.Object(mapOf("comp" to JSONValue.Number(3.0))), "`template.open` answered no instance")
        val text = mapOf("comp" to JSONValue.Number(3.0), "instance" to JSONValue.Text("7"))
        assertOpenRefused(JSONValue.Object(text), "`template.open` answered no instance")
    }

    @Test
    fun settingAControlNamesTheInstanceTheOpenAnswered() {
        val asked = Asked(scripted = mapOf("template.open" to openAnswer))
        val card = await { fakeEngine(asked).templates.open("/cards/birthday.ectemplate") }.getOrThrow()
        await { card.set("Name", "Sam".jsonValue) }
        await { card.set("Name", "Wilma".jsonValue) }
        // The open, then one essential.set for each control written, naming the instance by its identity alone:
        // nothing is asked before a use, no `info` among it.
        val written = listOf(essentialSet("Name", JSONValue.Text("Sam")), essentialSet("Name", JSONValue.Text("Wilma")))
        assertEquals(listOf("template.open", "exec", "exec"), asked.all.map { it.first })
        assertEquals(written, asked.all.drop(1).map { it.second })
    }

    @Test
    fun settingAMediaControlIsOneRequestThatAnswersTheEnginesSet() {
        val set = JSONValue.Object(mapOf("control" to JSONValue.Number(2.0), "item" to JSONValue.Number(9.0)))
        val asked = Asked(scripted = mapOf("template.open" to openAnswer, "template.setMedia" to set))
        val card = await { fakeEngine(asked).templates.open("/cards/birthday.ectemplate") }.getOrThrow()
        val answer = await { card.set("Photo", File("/sdcard/Download/dog.mp4")) }.getOrThrow()
        val sent =
            JSONValue.Object(
                mapOf(
                    "instance" to JSONValue.Number(7.0),
                    "control" to JSONValue.Text("Photo"),
                    "path" to JSONValue.Text("/sdcard/Download/dog.mp4"),
                ),
            )
        assertEquals(listOf("template.setMedia" to sent), asked.all.drop(1))
        assertEquals(set, answer)
    }

    @Test
    fun aCardWithNoIdentityRefusesEveryUseAsNotFound() {
        // A template none of whose controls an instance can set opens with no identity: every use is refused
        // in the words the engine refuses a control it lacks with, and sends nothing.
        val noIdentity = mapOf("comp" to JSONValue.Number(3.0), "instance" to JSONValue.Null, "warnings" to JSONValue.Array(emptyList()))
        val asked = Asked(scripted = mapOf("template.open" to JSONValue.Object(noIdentity)))
        val card = await { fakeEngine(asked).templates.open("/cards/note.ectemplate") }.getOrThrow()
        val text = assertIs<NotFoundException>(await { card.set("Name", "Sam".jsonValue) }.exceptionOrNull())
        assertEquals("essential.set: no control named `Name` (controls: )", text.detail)
        assertEquals(text.detail, text.message)
        val media = assertIs<NotFoundException>(await { card.set("Photo", File("/sdcard/Download/dog.mp4")) }.exceptionOrNull())
        assertEquals("essential.set: no control named `Photo` (controls: )", media.message)
        assertEquals(listOf("template.open"), asked.all.map { it.first })
    }

    @Test
    fun anInstanceThatHasGoneIsRefusedInTheEnginesWords() {
        // The core's answer to a use of an identity the engine says has gone reaches the app as it came.
        val words = "instance 7 no longer exists: its project was replaced, or an undo, a history jump or a delete removed it"
        val gone = NotFoundException(words, words)
        val engine =
            EffectsEngine(fakeCore()) { method, _, _ ->
                if (method != "template.open") throw gone
                openAnswer
            }
        val card = await { engine.templates.open("/cards/birthday.ectemplate") }.getOrThrow()
        assertEquals(gone, await { card.set("Name", "Sam".jsonValue) }.exceptionOrNull())
        assertEquals(gone, await { card.set("Photo", File("/sdcard/Download/dog.mp4")) }.exceptionOrNull())
    }

    @Test
    fun aRefusedMediaFileIsToldInTheImportsOwnDetail() {
        // The refusal the engine answers `template.setMedia` with, as the core reports it: the
        // command's own sentence standing in the message. The caller is told the import's detail.
        val detail = "control `Photo`: cannot import /sdcard/Download/gone.png: no such file (read roots: /sdcard/Download)"
        val card = refusedCard(CommandFailedException("file.import", detail, null, "file.import: $detail"))
        val refusal = assertIs<CommandFailedException>(await { card.set("Photo", File("/sdcard/Download/gone.png")) }.exceptionOrNull())
        assertEquals("file.import", refusal.command)
        assertEquals(detail, refusal.detail)
        assertNull(refusal.step)
        assertEquals(detail, refusal.message)
    }

    @Test
    fun aRefusalThatIsNotTheImportsKeepsTheCoresSentence() {
        val refusal =
            CommandFailedException(
                "essential.set",
                "replacement media must be footage with video",
                null,
                "essential.set: replacement media must be footage with video",
            )
        val card = refusedCard(refusal)
        val caught = assertIs<CommandFailedException>(await { card.set("Photo", File("/sdcard/Download/song.mp3")) }.exceptionOrNull())
        assertEquals(refusal.command, caught.command)
        assertEquals(refusal.detail, caught.detail)
        assertEquals(refusal.step, caught.step)
        assertEquals(refusal.message, caught.message)
    }
}

/** An open whose media set is always refused with [refused], however the refusal is worded. */
private fun refusedCard(refused: CommandFailedException): TemplateInstance {
    val asked = Asked(scripted = mapOf("template.open" to openAnswer))
    val engine =
        EffectsEngine(fakeCore()) { method, params, _ ->
            if (method == "template.setMedia") throw refused
            asked.record(method, params)
        }
    return await { engine.templates.open("/cards/birthday.ectemplate") }.getOrThrow()
}
