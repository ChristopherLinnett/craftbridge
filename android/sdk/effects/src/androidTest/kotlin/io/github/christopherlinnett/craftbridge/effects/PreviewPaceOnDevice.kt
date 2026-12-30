// Previews asked for as fast as they are answered, as a playing preview or a finger on a scrub bar asks for them: on a
// phone the frames the GPU has not finished would use up the memory the system has, and it would end the app. Each check
// says what its previews took on one line, whose figures are a measurement only when the check ran alone
// (`-e only '^previews asked for'`) on a phone.

package io.github.christopherlinnett.craftbridge.effects

import io.github.christopherlinnett.craftbridge.ffi.core.GpuChoice
import io.github.christopherlinnett.craftbridge.ffi.core.Presented
import kotlin.time.TimeSource

/** The previews a check asks for. */
private const val PREVIEWS = 300

/** The frames of the composition, no two of them the same, which the previews go through again and again. */
private const val FRAMES = 40

/** The least of the system's memory the previews may leave, on a device that has twice as much before them. */
private const val LEAST_LEFT = 1L shl 30

/**
 * The steps that make a comp of [width] by [height] of which each frame differs, so that each preview renders: a solid
 * that turns under one whose blur grows.
 */
private fun movingComp(
    width: Int,
    height: Int,
): String {
    fun grows(
        layer: String,
        path: String,
        first: Int,
        last: Int,
    ) = listOf(0 to first, FRAMES / 10 to last).joinToString(",") { (time, value) ->
        """{"command":"prop.addKey","params":{"layer":"$layer","path":"$path","time":$time,"value":$value}}"""
    }
    return """{"steps":[
        {"command":"comp.new","params":{"name":"Moving","width":$width,"height":$height,"duration":${FRAMES / 10},"frameRate":10}},
        {"command":"layer.newSolid","params":{"name":"Turning","color":"#2040ff"}},
        {"command":"prop.set","params":{"layer":"Turning","path":"transform/opacity","value":60}},
        ${grows("Turning", "transform/rotation", 0, 20)},
        {"command":"layer.newSolid","params":{"name":"Blurred","color":"#ff8040","width":${width / 2},"height":${height / 2}}},
        {"command":"effect.apply","params":{"layers":["Blurred"],"effect":"ec.blur.gaussian"}},
        ${grows("Blurred", "effects/#1/blurriness", 10, 60)}
    ]}"""
}

/** The check of previews of a composition of [width] by [height] pixels, [name] being what an app calls that size. */
private fun previewsLeaveMemory(
    name: String,
    width: Int,
    height: Int,
) = Case("previews asked for as fast as they are answered leave the device its memory: $name") { context ->
    keptAwake(context) {
        onEngine(context, GpuChoice.PREFERRED) { engine ->
            engine.request("run", movingComp(width, height))
            ShownSurface(width, height).use { target ->
                engine.attachPreview(target.surface)
                val before = memAvailable()
                var least = before
                var shown = 0
                val took =
                    List(PREVIEWS) { frame ->
                        val asked = TimeSource.Monotonic.markNow()
                        if (engine.presentShown("""{"comp":"Moving","frame":${frame % FRAMES}}""") == Presented.SHOWN) shown += 1
                        val millis = asked.elapsedNow().inWholeMicroseconds / 1000.0
                        least = minOf(least, memAvailable())
                        millis
                    }
                engine.detachPreview()
                say(
                    "$name: $PREVIEWS previews, $shown shown, the middle one %.1f ms, %.1f ms each; %d MiB available before, %d at the least"
                        .format(java.util.Locale.ROOT, median(took), took.average(), before shr 20, least shr 20),
                )
                // A frame may find no buffer free while the reader's thread waits for a core, and is skipped.
                require(shown > PREVIEWS / 2) { "the surface showed $shown of $PREVIEWS previews" }
                require(least >= minOf(LEAST_LEFT, before / 2)) { "the previews left the device ${least shr 20} MiB of ${before shr 20}" }
            }
        }
    }
}

internal val previewPaceChecks: List<Case> =
    listOf(previewsLeaveMemory("4K", 3840, 2160), previewsLeaveMemory("1080p", 1920, 1080))
