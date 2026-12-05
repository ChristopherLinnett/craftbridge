// The reply a door answers in native memory: who owns the block, and how it comes to be freed once.

package io.github.christopherlinnett.craftbridge.core

import io.github.christopherlinnett.craftbridge.ffi.core.NativeReplyBlock
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.NonCancellable
import kotlinx.coroutines.currentCoroutineContext
import kotlinx.coroutines.isActive
import kotlinx.coroutines.withContext
import java.util.concurrent.atomic.AtomicBoolean

/**
 * One reply's UTF-8 in a native block, as [Engine.requestToNative] answers it: [size] bytes beginning at
 * [address], read where they lie and copied to no heap on the way — JNA's
 * `Pointer(address.toLong()).getByteBuffer(0, size.toLong())` reads them as they stand.
 *
 * The one rule of the block — who frees it, and how — is stated in full in the Android guide's
 * "Big replies". Held here in short: [close] gives the block back to the native allocator and does so
 * once however often it is called, so a reply read and a reply never read both come to its one free at
 * [close], and nothing of the block is read after it is closed.
 */
public class NativeReply internal constructor(
    /** The block's first byte, as the boundary answered it. */
    public val address: ULong,
    /** The block's length: the bytes of UTF-8 the reply is, with nothing past it. */
    public val size: ULong,
    private val release: (NativeReplyBlock) -> Unit,
) : AutoCloseable {
    private val freed = AtomicBoolean(false)

    /**
     * Give the block back to the native allocator: the one free of a reply's block, by whoever the call
     * handed it to, as the Android guide's "Big replies" states in full. However many times this is
     * called, only the first reaches the allocator, so a `use` block and a later call together still
     * free the block exactly once.
     */
    override fun close() {
        if (freed.compareAndSet(false, true)) {
            release(NativeReplyBlock(address, size))
        }
    }
}

/**
 * The one flow of a door that answers in a native block: make [ask]'s call, hand its block over as a
 * [NativeReply] on the only path that ends with a reply in someone's hands, and free it through [free]
 * on every path that ends without one.
 *
 * The call is waited for whatever the caller does, because a call made over the boundary cannot be cut
 * short from here: once made, it answers whether or not anyone is left to take the answer, and a block
 * it answers then stands until someone frees it. So a caller cancelled while the engine was answering
 * is told its cancel only after the answer arrives — as a cancelled coroutine is, a
 * [CancellationException] carrying the engine's failure as its cause when the engine answered a failure
 * and nothing when it answered a reply — and the block that arrives to nobody is freed before the wait
 * ends, so no second free of it can ever follow: nobody outside ever held it.
 *
 * [free] is this door's own seam: the SDK frees through the boundary's free, and the tests of these
 * paths count there what a real boundary would free, with no native library under them.
 */
internal suspend fun nativeReply(
    ask: suspend () -> NativeReplyBlock,
    free: (NativeReplyBlock) -> Unit,
): NativeReply {
    val answered = withContext(NonCancellable) { runCatching { mapped { ask() } } }
    if (!currentCoroutineContext().isActive) {
        val cancelled = CancellationException("the call was cancelled while the engine was answering")
        answered.exceptionOrNull()?.let { failure -> cancelled.initCause(failure) }
        answered.onSuccess(free)
        throw cancelled
    }
    val block = answered.getOrThrow()
    return NativeReply(block.address, block.size, free)
}
