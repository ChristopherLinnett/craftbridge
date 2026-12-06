// The native reply door on a real device: a reply at the size limit crosses into native memory while
// the Java heap is sampled for what it holds, beside the plain door's numbers from the same run. The
// plain door's reading is the foil: it has to show the whole reply on the Java heap, or the native
// door's small reading would prove nothing.

package io.github.christopherlinnett.craftbridge.effects

import android.os.Debug
import com.sun.jna.Pointer
import io.github.christopherlinnett.craftbridge.core.Engine
import io.github.christopherlinnett.craftbridge.core.InternalErrorException
import kotlin.concurrent.thread
import kotlin.math.abs

/** The reply size the door is measured at: the 16 MiB the door is asked to carry with no whole copy on the Java heap. */
private const val REPLY_BYTES = 16L * 1024 * 1024

/** How far the reply may fall short of or exceed the limit and still be the limit's reply: the props
 * answer wraps the text in its property rows, whose width this constant covers. */
private const val TOLERANCE_BYTES = 64L * 1024

/** How much shorter than the reply the text is cut, so the wrapped answer lands on the limit instead
 * of past it; inside the tolerance, so the size test below is what tunes it, not a guess here. */
private const val TEXT_SHORT_BYTES = 4L * 1024

/** How often a sampler reads the Java heap, in milliseconds. */
private const val SAMPLE_MS = 2L

/** The reply every door in this check is asked for, on the comp the check builds. */
private const val PROPS_REQUEST = """{"comp":"bigreply","layer":"#1"}"""

/**
 * The most Java heap in use while one measurement runs, above what was in use as it began, read by a
 * thread of its own that wakes every [SAMPLE_MS] to look. A copy of the reply shorter-lived than a wake
 * can slip between two readings, so a small peak is a reading, not a proof; the plain door's foil shows
 * that the copies a door makes live long enough to be read.
 */
private class HeapPeak {
    private val runtime = Runtime.getRuntime()

    @Volatile
    private var sampling = false

    @Volatile
    private var high = 0L

    private var sampler: Thread? = null

    /** The most heap above the measurement's start that the sampler read, once [during] has ended. */
    var held = 0L
        private set

    /** Whether the sampler thread still runs, which it does only while [during] does. */
    val running: Boolean
        get() = sampler?.isAlive == true

    /**
     * Answer what [measured] answers, sampling the heap while it runs, from a start with everything
     * discardable given up first. The sampler is stopped and joined however [measured] ends, before this
     * answers or throws, so no sampler outlives its measurement or reads through the next.
     */
    suspend fun <T> during(measured: suspend () -> T): T {
        runtime.gc()
        val before = used()
        high = before
        sampling = true
        val started =
            thread(name = "heap-peak-sampler") {
                while (sampling) {
                    val now = used()
                    if (now > high) {
                        high = now
                    }
                    Thread.sleep(SAMPLE_MS)
                }
            }
        sampler = started
        try {
            return measured()
        } finally {
            sampling = false
            started.join()
            held = high - before
        }
    }

    private fun used(): Long = runtime.totalMemory() - runtime.freeMemory()
}

/** Make the comp whose one text layer's text is the reply's bulk, which `props` answers back in its
 * property rows. The text is built here, so it is made only when this check runs and is no one's once
 * this returns. */
private suspend fun makeTheBigReplyComp(engine: Engine) {
    val text = "a".repeat((REPLY_BYTES - TEXT_SHORT_BYTES).toInt())
    engine.request(
        "run",
        """{"steps":[{"command":"comp.new","params":{"name":"bigreply","width":64,"height":64,""" +
            """"duration":1,"frameRate":30}},{"command":"layer.newText","params":{""" +
            """"name":"t","text":"$text"}}]}""",
    )
}

internal val nativeReplyChecks: List<Case> =
    listOf(
        Case("a reply at the size limit crosses the native door without whole copies on the Java heap") { context ->
            onEngine(context) { engine ->
                makeTheBigReplyComp(engine)

                // The plain door first, same run: its answer is a Java String, so the heap must show
                // the reply whole — without this reading, the native door's small one would prove
                // nothing, and a heap that measured nothing would pass it.
                val plain = HeapPeak()
                var whole = plain.during { engine.request("props", PROPS_REQUEST) }
                val replyBytes = whole.toByteArray(Charsets.UTF_8).size.toLong()
                val firstByte = whole[0]
                val lastByte = whole[whole.lastIndex]
                whole = ""
                say("native-plain-heap-delta-bytes=${plain.held}")
                say("native-reply-bytes=$replyBytes")
                require(abs(replyBytes - REPLY_BYTES) <= TOLERANCE_BYTES) {
                    "the reply this test measures is $replyBytes bytes, not the limit's $REPLY_BYTES"
                }
                require(plain.held >= replyBytes) {
                    "the plain door kept only ${plain.held} bytes on the Java heap for a $replyBytes-byte reply; " +
                        "this reading could not tell a door that copies from one that does not"
                }

                // The native door, same reply: sampled Java heap, and the native heap the reply must
                // grow and give back, so a reply that only pretended to be native, or was never freed,
                // fails here too. The reply is closed and the sampler ended whatever its checks find,
                // and both are known before a failed check is told.
                val nativeBefore = Debug.getNativeHeapAllocatedSize()
                val peak = HeapPeak()
                var nativeHeld = 0L
                val checked =
                    runCatching {
                        peak.during {
                            engine.requestToNative("props", PROPS_REQUEST).use { reply ->
                                nativeHeld = Debug.getNativeHeapAllocatedSize() - nativeBefore
                                val size = reply.size().toLong()
                                require(size == replyBytes) { "the reply is $size bytes, not the $replyBytes the plain door answered" }
                                val bytes = Pointer(reply.address().toLong())
                                val opens = bytes.getByte(0)
                                val closes = bytes.getByte(size - 1)
                                require(opens == firstByte.code.toByte() && closes == lastByte.code.toByte()) {
                                    "the reply does not hold what the plain door answered: it opens $opens and closes $closes, " +
                                        "not $firstByte and $lastByte"
                                }
                            }
                        }
                    }
                val nativeAfterFree = Debug.getNativeHeapAllocatedSize() - nativeBefore
                say("native-native-hold-bytes=$nativeHeld")
                say("native-heap-delta-bytes=${peak.held}")
                say("native-after-free-bytes=$nativeAfterFree")
                require(!peak.running) { "the heap sampler still ran after the measurement it sampled had ended" }
                require(nativeAfterFree < replyBytes / 2) {
                    "the reply's memory was not given back: the native heap still held $nativeAfterFree extra bytes " +
                        "after the reply was closed"
                }
                checked.getOrThrow()
                require(peak.held < replyBytes / 2) {
                    "the Java heap held ${peak.held} bytes beside its baseline while a $replyBytes-byte reply " +
                        "crossed the native door: something copied it there"
                }
                require(nativeHeld >= replyBytes / 2) {
                    "the reply did not sit in native memory at all: the native heap grew only $nativeHeld bytes"
                }

                // A closed engine refuses this door as it refuses the plain one.
                engine.shutDown()
                val refused = runCatching { engine.requestToNative("props", PROPS_REQUEST) }.exceptionOrNull()
                require(
                    refused is InternalErrorException && refused.detail == CLOSED_WORDS,
                ) { "the door on a shut-down engine answered $refused, not the core's Internal \"$CLOSED_WORDS\"" }
            }
        },
    )
