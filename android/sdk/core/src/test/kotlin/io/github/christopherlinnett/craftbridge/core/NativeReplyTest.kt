// The native door hands its reply over or frees it, counted at the reply's own free: the generated
// class's `destroy`, which `close` calls. No native library sits under these tests.

package io.github.christopherlinnett.craftbridge.core

import io.github.christopherlinnett.craftbridge.ffi.core.NativeReply
import io.github.christopherlinnett.craftbridge.ffi.core.NoHandle
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.CompletableDeferred
import kotlinx.coroutines.awaitCancellation
import kotlinx.coroutines.launch
import kotlinx.coroutines.runBlocking
import java.util.concurrent.atomic.AtomicInteger
import kotlin.test.Test
import kotlin.test.assertEquals
import kotlin.test.assertIs
import kotlin.test.assertSame
import kotlin.test.assertTrue

/**
 * [answeredInto] is the whole of the door's own work on the Kotlin side: the reply the engine answers
 * into is handed to the caller, or freed before the call throws. That the reply's memory is the reply's
 * alone, whatever becomes of the call, is the native library's to hold, and its tests hold it.
 */
class NativeReplyTest {
    /** A reply with no native memory under it, counting how often it is freed. */
    private class CountedReply : NativeReply(NoHandle) {
        val frees = AtomicInteger()

        override fun destroy() {
            frees.incrementAndGet()
        }
    }

    @Test
    fun aReplyTheEngineAnsweredIntoIsHandedOverAndNotFreed(): Unit =
        runBlocking {
            val made = CountedReply()
            val handed = answeredInto(made) { into -> assertSame(made, into, "the call was handed another reply") }
            assertSame(made, handed)
            assertEquals(0, made.frees.get(), "the reply was freed before the caller it was handed to was done with it")
        }

    @Test
    fun aCallTheEngineRefusedFreesItsReplyOnceAndThrowsTheRefusal(): Unit =
        runBlocking {
            // The refusal as the core throws it once mapped: mapping a boundary refusal asks the native
            // library for its words, and none sits under these tests; CraftExceptionTest holds the mapping.
            val refusal = NotFoundException("no method missing", "the engine has no method missing")
            val made = CountedReply()
            val refused = runCatching { answeredInto(made) { throw refusal } }
            assertSame(refusal, refused.exceptionOrNull(), "the call did not throw the engine's refusal")
            assertEquals(1, made.frees.get(), "a reply no caller was handed did not come to its one free")
        }

    @Test
    fun aCallCancelledWhileTheEngineAnswersFreesItsReplyOnceAndEndsCancelled(): Unit =
        runBlocking {
            val made = CountedReply()
            val waiting = CompletableDeferred<Unit>()
            val ended = CompletableDeferred<Throwable?>()
            val caller =
                launch {
                    ended.complete(
                        runCatching {
                            answeredInto(made) {
                                waiting.complete(Unit)
                                awaitCancellation()
                            }
                        }.exceptionOrNull(),
                    )
                }
            waiting.await() // the call stands where the test puts it: waiting on the engine's answer
            caller.cancel() // and its caller walks away
            val cancelled = assertIs<CancellationException>(ended.await())
            // The end is the wait's own cancel: the only cause it carries is a cancel, never an answer
            // the engine gave after the caller left — the end a cancelled plain request has as well.
            assertTrue(
                cancelled.cause == null || cancelled.cause is CancellationException,
                "the ended call carried a cause that is no cancel: " + cancelled.cause,
            )
            assertEquals(1, made.frees.get(), "a reply no caller was handed did not come to its one free")
        }
}
