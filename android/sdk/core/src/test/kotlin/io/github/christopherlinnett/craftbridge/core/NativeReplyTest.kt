// The native block door frees exactly once on every path, counted at the door's own free seam: no
// native library sits under these tests, and what the seam counts is what a real boundary frees.

package io.github.christopherlinnett.craftbridge.core

import io.github.christopherlinnett.craftbridge.ffi.core.NativeReplyBlock
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.CompletableDeferred
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Job
import kotlinx.coroutines.currentCoroutineContext
import kotlinx.coroutines.job
import kotlinx.coroutines.launch
import kotlinx.coroutines.runBlocking
import kotlin.test.Test
import kotlin.test.assertEquals
import kotlin.test.assertIs
import kotlin.test.assertNull

/**
 * [nativeReply] is all the door that answers in a native block is: the reply crosses as a block or it
 * does not, and a block that was made comes to its one free on every path. The door's own free seam
 * stands in for the boundary's free and counts every block that passes it, so a missing free, or a
 * second one, is named by a count here; the free itself, and the heap a block keeps off, are the
 * device's to measure.
 */
class NativeReplyTest {
    /** One block as a boundary would answer it: an address no engine holds, and a size. */
    private fun madeBlock(size: ULong = 42uL) = NativeReplyBlock(address = 0xC0FFEEuL, size)

    /**
     * A door call stood waiting on the engine's answer: [reached] completes the moment the call is
     * waiting, [answer] is the engine's still-pending answer, [outcome] how the call ended, and
     * [caller] the call's own coroutine — the one a test cancels mid-answer.
     */
    private class Waiting(
        val reached: CompletableDeferred<Unit>,
        val answer: CompletableDeferred<NativeReplyBlock>,
        val outcome: CompletableDeferred<Throwable?>,
        val caller: Job,
    )

    /** Stand one door call waiting on the engine's answer, freeing through [free] however it ends. */
    private fun CoroutineScope.callWaitingOnTheAnswer(free: (NativeReplyBlock) -> Unit): Waiting {
        val reached = CompletableDeferred<Unit>()
        val answer = CompletableDeferred<NativeReplyBlock>()
        val outcome = CompletableDeferred<Throwable?>()
        val caller =
            launch {
                outcome.complete(
                    runCatching {
                        nativeReply(
                            ask = {
                                reached.complete(Unit)
                                answer.await()
                            },
                            free = free,
                        )
                    }.exceptionOrNull(),
                )
            }
        return Waiting(reached, answer, outcome, caller)
    }

    @Test
    fun aReplyTakenOverCarriesItsBlockAndFreesItOnceAndNeverAgain(): Unit =
        runBlocking {
            val made = madeBlock()
            val freed = mutableListOf<NativeReplyBlock>()
            val reply = nativeReply(ask = { made }, free = { freed += it })
            assertEquals(made.address, reply.address)
            assertEquals(made.size, reply.size)
            assertEquals(emptyList<NativeReplyBlock>(), freed, "the block was freed while the side it was handed to still held it")
            reply.close()
            assertEquals(listOf(made), freed)
            reply.close()
            assertEquals(listOf(made), freed, "the same block was freed twice")
        }

    @Test
    fun aReplyTakenButNeverReadIsFreedOnceByItsClose(): Unit =
        runBlocking {
            val made = madeBlock()
            val freed = mutableListOf<NativeReplyBlock>()
            nativeReply(ask = { made }, free = { freed += it }).close()
            assertEquals(listOf(made), freed, "a reply nobody read did not come to its one free")
        }

    @Test
    fun aCallTheEngineRefusedMadeNoBlockToFree(): Unit =
        runBlocking {
            val freed = mutableListOf<NativeReplyBlock>()
            val refused =
                runCatching {
                    nativeReply(ask = { throw CancelledException("the engine was stopped") }, free = { freed += it })
                }
            assertIs<CancelledException>(refused.exceptionOrNull())
            assertEquals(emptyList<NativeReplyBlock>(), freed, "a call that answered no block had nothing to free")
        }

    @Test
    fun aCallerCancelledBeforeTheCallStillFreesTheBlockThatArrivedToNobody(): Unit =
        runBlocking {
            val made = madeBlock()
            val freed = mutableListOf<NativeReplyBlock>()
            val ended = CompletableDeferred<Throwable?>()
            launch {
                ended.complete(
                    runCatching {
                        currentCoroutineContext().job.cancel()
                        nativeReply(ask = { made }, free = { freed += it })
                    }.exceptionOrNull(),
                )
            }
            assertIs<CancellationException>(ended.await())
            assertEquals(listOf(made), freed, "a block that reached nobody did not come to its one free")
        }

    @Test
    fun aCallerCancelledWhileTheReplyWasAnsweredIsToldTheCancelAndTheBlockIsFreedOnce(): Unit =
        runBlocking {
            val made = madeBlock()
            val freed = mutableListOf<NativeReplyBlock>()
            val waiting = callWaitingOnTheAnswer { freed += it }
            waiting.reached.await() // the call stands where the test puts it: waiting on the engine's answer
            waiting.caller.cancel() // and the caller walks away while the engine is still answering
            waiting.answer.complete(made) // the engine answers, and nobody is there to take the reply
            val told = waiting.outcome.await()
            assertIs<CancellationException>(told)
            assertNull(told.cause, "the engine answered a reply; the cancel carries nothing else")
            assertEquals(listOf(made), freed, "a block that reached nobody did not come to its one free")
        }

    @Test
    fun aFailureUnderTheCallersCancelEndsAsTheCancelCarryingTheFailureAndFreeingNothing(): Unit =
        runBlocking {
            val freed = mutableListOf<NativeReplyBlock>()
            val waiting = callWaitingOnTheAnswer { freed += it }
            waiting.reached.await()
            waiting.caller.cancel()
            waiting.answer.completeExceptionally(CancelledException("the engine was stopped"))
            val stopped = waiting.outcome.await()
            assertIs<CancellationException>(stopped)
            assertIs<CancelledException>(stopped.cause, "the engine's own answer is the cause the cancel carries")
            assertEquals(emptyList<NativeReplyBlock>(), freed, "a call that answered no block had nothing to free")
        }
}
