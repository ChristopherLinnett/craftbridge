// The generated steps: a step holds what the call of its command sends, for every command the conformance
// corpus runs, and the batch command takes typed steps, and lists that mix them with hand-made ones.

package io.github.christopherlinnett.craftbridge.effects

import io.github.christopherlinnett.craftbridge.core.JSONValue
import io.github.christopherlinnett.craftbridge.core.Vec2
import io.github.christopherlinnett.craftbridge.core.jsonValue
import org.tomlj.Toml
import org.tomlj.TomlArray
import org.tomlj.TomlTable
import java.nio.file.Path
import kotlin.test.Test
import kotlin.test.assertEquals
import kotlin.test.assertTrue

/** A command's typed call and its step, given the same arguments. */
private class Spelling(
    val call: suspend (EffectsEngine) -> JSONValue,
    val step: RunStep,
)

private fun n(value: Int): JSONValue = JSONValue.Number(value.toDouble())

private fun t(value: String): JSONValue = JSONValue.Text(value)

private val STRAY = mapOf("stray" to true.jsonValue)

private val TWO_KEYS = JSONValue.Array(listOf(n(1), n(2)))

/** Every command the corpus's requests run, spelled as a call and as a step. The corpus names the commands:
 * a command it gains and this table lacks fails the test that reads both. */
private val spellings: Map<String, Spelling> =
    mapOf(
        "comp.info" to Spelling({ it.comp.info(comp = ItemReference.Number(1)) }, CompCommands.infoStep(comp = ItemReference.Number(1))),
        "comp.new" to
            Spelling(
                { it.comp.new(name = t("T3"), width = n(640), height = n(360), frameRate = n(30), duration = 3.0) },
                CompCommands.newStep(name = t("T3"), width = n(640), height = n(360), frameRate = n(30), duration = 3.0),
            ),
        "comp.open" to
            Spelling(
                { it.comp.open(comp = ItemReference.Name("First 2")) },
                CompCommands.openStep(comp = ItemReference.Name("First 2")),
            ),
        "edit.history.list" to Spelling({ it.edit.history.list() }, EditHistoryCommands.listStep()),
        "edit.purgeUndo" to Spelling({ it.edit.purgeUndo() }, EditCommands.purgeUndoStep()),
        "edit.undo" to Spelling({ it.edit.undo(steps = n(2)) }, EditCommands.undoStep(steps = n(2))),
        "editor.state" to Spelling({ it.editor.state() }, EditorCommands.stateStep()),
        "effect.apply" to
            Spelling(
                { it.effect.apply(effect = ItemReference.Name("Gaussian Blur"), layers = t("Title")) },
                EffectCommands.applyStep(effect = ItemReference.Name("Gaussian Blur"), layers = t("Title")),
            ),
        "effect.plugins.load" to
            Spelling({ it.effect.plugins.load(path = t("/p/probe.wasm")) }, EffectPluginsCommands.loadStep(path = t("/p/probe.wasm"))),
        "essential.addMedia" to
            Spelling(
                { it.essential.addMedia(layer = ItemReference.Name("photo.png"), name = t("Photo")) },
                EssentialCommands.addMediaStep(layer = ItemReference.Name("photo.png"), name = t("Photo")),
            ),
        "essential.addProperty" to
            Spelling(
                {
                    it.essential.addProperty(
                        comp = ItemReference.Number(1),
                        layer = ItemReference.Name("Name"),
                        path = t("text/sourceText"),
                        name = t("Name"),
                    )
                },
                EssentialCommands.addPropertyStep(
                    comp = ItemReference.Number(1),
                    layer = ItemReference.Name("Name"),
                    path = t("text/sourceText"),
                    name = t("Name"),
                ),
            ),
        "essential.exportTemplate" to
            Spelling(
                { it.essential.exportTemplate(comp = t("Card"), path = t("/t/card.ectemplate")) },
                EssentialCommands.exportTemplateStep(comp = t("Card"), path = t("/t/card.ectemplate")),
            ),
        "essential.instance" to Spelling({ it.essential.instance(layer = n(7)) }, EssentialCommands.instanceStep(layer = n(7))),
        "file.import" to
            Spelling(
                { it.file.import(paths = JSONValue.Array(listOf(t("a.png"))), sequence = false, extra = STRAY) },
                FileCommands.importStep(paths = JSONValue.Array(listOf(t("a.png"))), sequence = false, extra = STRAY),
            ),
        "file.newProject" to Spelling({ it.file.newProject() }, FileCommands.newProjectStep()),
        "file.open" to Spelling({ it.file.open(path = t("/t/a.ecproj")) }, FileCommands.openStep(path = t("/t/a.ecproj"))),
        "file.openDemoProject" to Spelling({ it.file.openDemoProject() }, FileCommands.openDemoProjectStep()),
        "file.save" to Spelling({ it.file.save(path = t("/t/a.ecproj")) }, FileCommands.saveStep(path = t("/t/a.ecproj"))),
        "file.saveAs" to Spelling({ it.file.saveAs(path = t("/t/b.ecproj")) }, FileCommands.saveAsStep(path = t("/t/b.ecproj"))),
        "layer.addItem" to
            Spelling(
                { it.layer.addItem(item = ItemReference.Name("photo.png"), position = JSONValue.Array(listOf(n(76), n(116)))) },
                LayerCommands.addItemStep(item = ItemReference.Name("photo.png"), position = JSONValue.Array(listOf(n(76), n(116)))),
            ),
        "layer.addMask" to
            Spelling(
                { it.layer.addMask(layer = ItemReference.Name("Plate"), mode = t("Subtract")) },
                LayerCommands.addMaskStep(layer = ItemReference.Name("Plate"), mode = t("Subtract")),
            ),
        "layer.newSolid" to
            Spelling({ it.layer.newSolid(name = t("Bg"), width = n(640)) }, LayerCommands.newSolidStep(name = t("Bg"), width = n(640))),
        "layer.newText" to
            Spelling(
                { it.layer.newText(text = t("Hello"), name = t("Title"), position = Vec2(10.0, 20.0)) },
                LayerCommands.newTextStep(text = t("Hello"), name = t("Title"), position = Vec2(10.0, 20.0)),
            ),
        "layer.sceneEditDetection" to
            Spelling(
                { it.layer.sceneEditDetection(layer = ItemReference.Name("Inner"), mode = LayerCommands.SceneEditDetectionMode.split) },
                LayerCommands.sceneEditDetectionStep(
                    layer = ItemReference.Name("Inner"),
                    mode = LayerCommands.SceneEditDetectionMode.split,
                ),
            ),
        "layer.setTrackMatte" to
            Spelling(
                { it.layer.setTrackMatte(layer = t("Plate"), matte = t("Matte"), kind = LayerCommands.SetTrackMatteKind.luma) },
                LayerCommands.setTrackMatteStep(layer = t("Plate"), matte = t("Matte"), kind = LayerCommands.SetTrackMatteKind.luma),
            ),
        "layer.tree" to
            Spelling(
                { it.layer.tree(layer = ItemReference.Name("Plate"), depth = n(2)) },
                LayerCommands.treeStep(layer = ItemReference.Name("Plate"), depth = n(2)),
            ),
        "mask.selectVertices" to
            Spelling(
                { it.mask.selectVertices(vertices = JSONValue.Array(listOf(n(28)))) },
                MaskCommands.selectVerticesStep(vertices = JSONValue.Array(listOf(n(28)))),
            ),
        "project.duplicate" to
            Spelling(
                { it.project.duplicate(items = listOf(ItemReference.Number(1))) },
                ProjectCommands.duplicateStep(items = listOf(ItemReference.Number(1))),
            ),
        "prop.addKey" to
            Spelling(
                { it.prop.addKey(layer = ItemReference.Name("Plate"), path = t("transform/opacity"), time = n(3), value = n(50)) },
                PropCommands.addKeyStep(layer = ItemReference.Name("Plate"), path = t("transform/opacity"), time = n(3), value = n(50)),
            ),
        "prop.get" to
            Spelling(
                { it.prop.get(layer = ItemReference.Name("Plate"), path = t("transform/opacity")) },
                PropCommands.getStep(layer = ItemReference.Name("Plate"), path = t("transform/opacity")),
            ),
        "prop.select" to
            Spelling(
                { it.prop.select(layer = ItemReference.Name("Plate"), path = t("transform/opacity"), selectKeys = true.jsonValue) },
                PropCommands.selectStep(layer = ItemReference.Name("Plate"), path = t("transform/opacity"), selectKeys = true.jsonValue),
            ),
        "prop.set" to
            Spelling(
                { it.prop.set(layer = ItemReference.Name("Box"), path = t("transform/opacity"), value = n(50)) },
                PropCommands.setStep(layer = ItemReference.Name("Box"), path = t("transform/opacity"), value = n(50)),
            ),
        "prop.setExpression" to
            Spelling(
                { it.prop.setExpression(layer = ItemReference.Name("Plate"), path = t("transform/rotation"), expression = t("nope")) },
                PropCommands.setExpressionStep(layer = ItemReference.Name("Plate"), path = t("transform/rotation"), expression = t("nope")),
            ),
        "renderQueue.add" to
            Spelling(
                { it.renderQueue.add(comp = ItemReference.Number(1), format = RenderQueueCommands.AddFormat.h264) },
                RenderQueueCommands.addStep(comp = ItemReference.Number(1), format = RenderQueueCommands.AddFormat.h264),
            ),
        "renderQueue.setRender" to
            Spelling(
                { it.renderQueue.setRender(item = n(1), render = true) },
                RenderQueueCommands.setRenderStep(item = n(1), render = true),
            ),
        "time.set" to Spelling({ it.time.set(time = n(1)) }, TimeCommands.setStep(time = n(1))),
        "track.mask" to
            Spelling(
                { it.track.mask(layer = ItemReference.Name("Inner 2"), method = TrackCommands.MaskMethod.position) },
                TrackCommands.maskStep(layer = ItemReference.Name("Inner 2"), method = TrackCommands.MaskMethod.position),
            ),
        // The two the issue names beside `comp.open`, one with an enum key and one with a list of references.
        "edit.splitLayer" to
            Spelling(
                { it.edit.splitLayer(layers = listOf(ItemReference.Name("Bg"))) },
                EditCommands.splitLayerStep(layers = listOf(ItemReference.Name("Bg"))),
            ),
        "keys.select" to
            Spelling(
                { it.keys.select(keys = JSONValue.Array(listOf(n(1), n(2))), timeBase = KeysCommands.SelectTimeBase.layer, extra = STRAY) },
                KeysCommands.selectStep(
                    keys = JSONValue.Array(listOf(n(1), n(2))),
                    timeBase = KeysCommands.SelectTimeBase.layer,
                    extra = STRAY,
                ),
            ),
    )

/** The corpus, from the repository's conformance folder, which a unit test of this module runs from two folders down. */
private val corpus: TomlTable =
    Toml.parse(Path.of("../../../conformance/effects/corpus.toml")).also { check(!it.hasErrors()) { "${it.errors()}" } }

private fun tables(array: TomlArray?): List<TomlTable> = (0 until (array?.size() ?: 0)).mapNotNull { array?.getTable(it) }

/** Every command a request of the corpus runs, directly or as a step of a `run`. */
private fun corpusCommands(): Set<String> {
    val commands = mutableSetOf<String>()
    val steps = tables(corpus.getArray("scenario")).flatMap { tables(it.getArray("step")) }
    for (call in steps.flatMap { tables(it.getArray("call")) }) {
        val params = call.getTable("params") ?: continue
        when (call.getString("method")) {
            "exec" -> params.getString("command")?.let(commands::add)
            "run" -> tables(params.getArray("steps")).mapNotNull { it.getString("command") }.forEach(commands::add)
        }
    }
    return commands
}

class TypedStepsTest {
    @Test
    fun everyCommandTheCorpusRunsHasAStepThatSendsWhatItsCallSends() {
        val commands = corpusCommands()
        assertTrue(commands.size > 20, "the corpus names its commands: ${commands.size}")
        assertEquals(emptySet(), commands - spellings.keys, "commands with no spelling")
        for ((id, spelling) in spellings) {
            val asked = Asked()
            await { spelling.call(fakeEngine(asked)) }
            assertEquals(1, asked.all.size, "$id makes one request")
            assertEquals("exec", asked.all.first().first, id)
            assertEquals(spelling.step.envelope, asked.all.first().second, "$id: the step carries what the call sends")
            assertEquals(id, spelling.step.command)
        }
    }

    @Test
    fun theBatchCommandTakesTypedAndHandMadeStepsAsOneList() {
        val asked = Asked()
        val steps = listOf(CompCommands.newStep(name = t("B")), RunStep("layer.newSolid", mapOf("name" to t("Bg"))))
        await { fakeEngine(asked).engine.batchSteps(steps = steps, label = t("Typed"), atomic = false) }
        val expected =
            exec(
                "engine.batch",
                JSONValue.Object(
                    mapOf(
                        "steps" to JSONValue.Array(steps.map { exec(it.command, JSONValue.Object(it.params)) }),
                        "label" to t("Typed"),
                        "atomic" to JSONValue.Bool(false),
                    ),
                ),
            )
        assertEquals(expected, asked.all.first().second)
    }

    @Test
    fun runCarriesTypedAndHandMadeStepsAlike() {
        val asked = Asked()
        await { fakeEngine(asked).run(listOf(LayerCommands.newTextStep(text = t("Hi")), RunStep("layer.newSolid"))) }
        val steps =
            listOf(
                exec("layer.newText", JSONValue.Object(mapOf("text" to t("Hi")))),
                exec("layer.newSolid", JSONValue.Object(emptyMap())),
            )
        assertEquals(JSONValue.Object(mapOf("steps" to JSONValue.Array(steps))), asked.all.first().second)
    }
}
