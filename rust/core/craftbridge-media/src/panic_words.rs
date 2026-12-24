//! What a caught panic said, read in the one way every crate that answers one in an error reads it. It is here
//! because this crate is the lowest of those.

use std::any::Any;

/// The text of `caught`, a panic's payload, when it is a string, as `panic!` with a message makes it, and a fixed
/// sentence otherwise, since a payload of any other type holds nothing a user could read.
#[must_use]
pub fn panic_words(caught: &(dyn Any + Send)) -> &str {
    let text = caught.downcast_ref::<String>().map(String::as_str);
    text.or_else(|| caught.downcast_ref::<&str>().copied()).unwrap_or("a caught panic carried no message")
}
