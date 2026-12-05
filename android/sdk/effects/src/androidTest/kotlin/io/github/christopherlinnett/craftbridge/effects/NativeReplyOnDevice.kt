// The native reply door on a real device: a reply at the size limit crosses as a native block while
// the Java heap is sampled for what it holds, beside the plain door's numbers from the same run. The
// plain door's reading is the foil: it has to show the whole reply on the Java heap, or the native
// door's small reading would prove nothing.

package io.github.christopherlinnett.craftbridge.effects

import android.os.Debug
import com.sun.jna.Pointer
import io.github.christopherlinnett.craftbridge.core.InternalErrorException
import kotlin.concurrent.thread
import kotlin.math.abs

/** The reply size the door is measured at: a reply at the 16 MiB limit the door is asked to hold. */
private const val REPLY_BYTES = 16L * 1024 * 1024

/** How far the reply may fall short of or exceed the limit and still be the limit's reply: the props
 * answer wraps the text in its property rows, whose width this constant covers. */
private const val TOLERANCE_BYTES = 64L * 1024

/** How much shorter than the reply the text is cut, so the wrapped answer lands on the limit instead
 * of past it; inside the tolerance, so the size test below is what tunes it, not a guess here. */
private const val TEXT_SHORT_BYTES = 4L * 1024

/** The reading of the heap a sampler that wakes this often cannot miss, in bytes: the whole reply. A
 * door that copies hands over the reply whole, so the heap holds it at least this long between wakes. */
private const val SAMPLE_MS = 2L

/** The reply every door in this check is asked for, on the comp the check builds. */
private const val PROPS_REQUEST = """{"comp":"bigreply","layer":"#1"}"""

/**
 * The highest `totalMemory - freeMemory` seen since the start, by a thread that wakes every
 * SAMPLE_MS to look. The wake is how a peak is caught, not a wait for anything: the test's own
 * assertions follow the call they measure, not the sleep.
 */
private class HeapPeak {
    private val runtime = Runtime.getRuntime()

    @Volatile
    private var sampling = true

    @Volatile
    var high = 0L
        private set

    /** The heap's used bytes now, with everything discardable given up first, and the sampler started. */
    fun start(): Long {
        runtime.gc()
        val before = used()
        high = before
        thread(name = "heap-peak-sampler") {
            while (sampling) {
                val now = used()
                if (now > high) {
                    high = now
                }
                Thread.sleep(SAMPLE_MS)
            }
        }
        return before
    }

    fun stop() {
        sampling = false
    }

    private fun used(): Long = runtime.totalMemory() - runtime.freeMemory()
}

private val REPLY_TEXT = "a".repeat((REPLY_BYTES - TEXT_SHORT_BYTES).toInt())

internal val nativeReplyChecks: List<Case> =
    listOf(
        Case("a reply at the size limit crosses the native door without whole copies on the Java heap") { context ->
            onEngine(context) { engine ->
                // One comp, one text layer: its text is the reply's bulk, and `props` answers it back
                // in its property rows, so the reply is as large as the text plus their wrapping.
                engine.request(
                    "run",
                    """{"steps":[{"command":"comp.new","params":{"name":"bigreply","width":64,"height":64,""" +
                        """"duration":1,"frameRate":30}},{"command":"layer.newText","params":{""" +
                        """"name":"t","text":"$REPLY_TEXT"}}]}""",
                )

                // The plain door first, same run: its answer is a Java String, so the heap must show
                // the reply whole — without this reading, the native door's small one would prove
                // nothing, and a heap that measured nothing would pass it.
                val plain = HeapPeak()
                val plainBefore = plain.start()
                var whole = engine.request("props", PROPS_REQUEST)
                val replyBytes = whole.toByteArray(Charsets.UTF_8).size.toLong()
                val firstByte = whole[0]
                val lastByte = whole[whole.lastIndex]
                val plainHeld = plain.high - plainBefore
                plain.stop()
                whole = ""
                say("native-plain-heap-delta-bytes=$plainHeld")
                say("native-reply-bytes=$replyBytes")
                require(abs(replyBytes - REPLY_BYTES) <= TOLERANCE_BYTES) {
                    "the reply this test measures is $replyBytes bytes, not the limit's $REPLY_BYTES"
                }
                require(plainHeld >= replyBytes) {
                    "the plain door kept only $plainHeld bytes on the Java heap for a $replyBytes-byte reply; " +
                        "this reading could not tell a door that copies from one that does not"
                }

                // The native door, same reply: sampled Java heap, and the native heap the block must
                // grow and shrink, so a block that only pretended to be native, or was never given
                // back, fails here too.
                val nativeBefore = Debug.getNativeHeapAllocatedSize()
                val peak = HeapPeak()
                val heapBefore = peak.start()
                val reply = engine.requestToNative("props", PROPS_REQUEST)
                val nativeHeld = Debug.getNativeHeapAllocatedSize() - nativeBefore
                require(reply.size.toLong() == replyBytes) {
                    "the block is ${reply.size} bytes, not the $replyBytes the plain door answered"
                }
                val bytes = Pointer(reply.address.toLong())
                require(bytes.getByte(0) == firstByte.code.toByte() && bytes.getByte(reply.size.toLong() - 1) == lastByte.code.toByte()) {
                    "the block does not hold the reply the plain door answered: it opens ${bytes.getByte(0)} and closes " +
                        "${bytes.getByte(reply.size.toLong() - 1)}, not $firstByte and $lastByte"
                }
                reply.close()
                val heapHeld = peak.high - heapBefore
                peak.stop()
                val nativeAfterFree = Debug.getNativeHeapAllocatedSize() - nativeBefore
                say("native-native-hold-bytes=$nativeHeld")
                say("native-heap-delta-bytes=$heapHeld")
                say("native-after-free-bytes=$nativeAfterFree")
                require(heapHeld < replyBytes / 2) {
                    "the Java heap held $heapHeld bytes beside its baseline while a $replyBytes-byte reply " +
                        "crossed the native door: something copied it there"
                }
                require(nativeHeld >= replyBytes / 2) {
                    "the reply did not sit in native memory at all: the native heap grew only $nativeHeld bytes"
                }
                require(nativeAfterFree < replyBytes / 2) {
                    "the reply's block was not given back: the native heap still held $nativeAfterFree extra bytes " +
                        "after the reply was closed"
                }

                // A closed engine refuses this door as it refuses the plain one, and makes no block
                // to free in the refusing.
                engine.shutDown()
                val refused = runCatching { engine.requestToNative("props", PROPS_REQUEST) }.exceptionOrNull()
                require(
                    refused is InternalErrorException && refused.detail == CLOSED_WORDS,
                ) { "the door on a shut-down engine answered $refused, not the core's Internal \"$CLOSED_WORDS\"" }
            }
        },
    )
