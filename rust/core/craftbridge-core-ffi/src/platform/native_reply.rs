//! A reply's UTF-8 as a block of native memory the foreign caller takes over.
//!
//! [`crate::Engine::request_to_native`] answers a call with one: the reply's bytes already in a block this
//! crate made, crossing as nothing but the block's address and its length, so the text sits in neither
//! language's garbage-collected heap and no copy is made on the way out. Who frees the block, and how,
//! is one rule, held by the door's own documentation and stated in full in `docs/integration-android.md`:
//! whoever the call handed a block to frees it exactly once, and every path where a block was made but
//! handed to nobody frees it itself before it ends. The free is this folder's own: §4 keeps hand-written
//! `unsafe` to this folder, and a block's free belongs beside the hand that gives the block away.
//!
//! The block takes over the reply's own bytes — the engine has already built the reply's text to answer
//! with — so it adds a length and an address to what the plain answer already needed, not a second
//! whole copy, and it returns them to the allocator they came from.

/// A reply's UTF-8 in a native block the caller owns, as [`crate::Engine::request_to_native`] answers it.
#[derive(Debug, uniffi::Record)]
pub struct NativeReplyBlock {
    /// The block's first byte. Zero only if the allocator ever answers an empty reply with no address;
    /// an empty reply has no bytes to read either way.
    pub address: u64,
    /// The block's length: the bytes of UTF-8 the reply is. Nothing sits past it, and its bytes are
    /// exactly what the plain door's answer text holds, byte for byte.
    pub size: u64,
}

/// The block of `text`'s bytes, handed over: whoever this answers owns the block and frees it exactly
/// once with [`free_native_reply`].
///
/// No copy is made where the string's own buffer already holds exactly its bytes: `into_bytes` and
/// `into_boxed_slice` move the engine's answer, and only a string whose spare capacity outlives its
/// length shrinks itself first. The answer's size stays the engine's own to bound; this adds no cap
/// because it adds no room the plain [`crate::Engine::request`] did not already need.
pub(crate) fn to_reply_block(text: String) -> NativeReplyBlock {
    let bytes: Box<[u8]> = text.into_bytes().into_boxed_slice();
    let size = bytes.len() as u64;
    // `Box::into_raw` is [`free_native_reply`]'s `Box::from_raw` seen from the other side: the same
    // fat pointer, thinned to the address and length it carries, from the same allocator.
    let address = Box::into_raw(bytes) as *mut u8;
    NativeReplyBlock { address: address as u64, size }
}

/// Give the block back to the allocator its bytes came from.
///
/// The one free of a block, by whoever its call handed it to. A block the caller was never handed is
/// freed by the call that made it, so a block reaches this exactly once on every path.
#[uniffi::export]
pub fn free_native_reply(block: NativeReplyBlock) {
    let NativeReplyBlock { address, size } = block;
    // SAFETY: `address` and `size` came from `to_reply_block`, which made them with `Box::into_raw`
    // of a `Box<[u8]>` of exactly `size` bytes at `address`, and this call takes the block over:
    // reaching it twice with one block, or once with an address this crate never answered, is a
    // double free or a wild one. That is the door's one rule, and the one thing this side cannot
    // read, so the foreign types hold it on its behalf: each frees at most once, and every path that
    // discards a block frees it. Rebuilding the fat pointer and dropping the `Box` returns those
    // bytes, and nothing past them, to the allocator that made them.
    let bytes: Box<[u8]> = unsafe { Box::from_raw(std::ptr::slice_from_raw_parts_mut(address as *mut u8, size as usize)) };
    drop(bytes);
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::surface_tests::engine;
    use std::slice;

    /// The block's bytes, read back where they lie. Test-only: production reads them on the far side
    /// of the boundary, and nothing here has a reason to look after the free above.
    pub(crate) fn read_reply_block(block: &NativeReplyBlock) -> Vec<u8> {
        let NativeReplyBlock { address, size } = *block;
        // SAFETY: these tests answer an address and a length this module just made, read them before
        // giving the block back, and never after a free.
        unsafe { slice::from_raw_parts(address as *const u8, size as usize).to_vec() }
    }

    #[test]
    fn a_block_carries_the_reply_text_byte_for_byte() {
        // Text of every shape a reply holds: bare JSON, JSON escapes of quotes, tabs and multi-byte
        // script, which is what JSON answers a control character or an astral pair with.
        for text in [
            "null",
            r#"{"ok":true,"note":"a \"quoted\" mark, a tab \t and 日本語"}"#,
            r#"{"s":"😀🚀"}"#,
            r#"{"s":"a very long reply indeed, long past any prefix"}"#,
            "",
        ] {
            let block = to_reply_block(text.to_string());
            assert_eq!(block.size as usize, text.len(), "{text:?}");
            assert_eq!(read_reply_block(&block), text.as_bytes(), "{text:?}");
            free_native_reply(block);
        }
    }

    #[test]
    fn a_native_block_crosses_as_the_plain_doors_answer_itself() {
        let engine = engine();
        let ask = "\"日本語 \\u0001 text\"";
        let text = pollster::block_on(engine.request("echo".into(), ask.into())).expect("the probe echoes");
        let block = pollster::block_on(engine.request_to_native("echo".into(), ask.into())).expect("the block crosses");
        assert_eq!(block.size as usize, text.len(), "the block is the answer's length");
        assert_eq!(read_reply_block(&block), text.as_bytes(), "the block is the answer's bytes");
        free_native_reply(block);
    }

    #[test]
    fn a_refused_call_makes_no_block_to_free() {
        let engine = engine();
        let refused = pollster::block_on(engine.request_to_native("nosuchmethod".into(), "{}".into()));
        assert!(refused.is_err(), "a call the engine refused answered a failure, not a block: {refused:?}");
    }
}
