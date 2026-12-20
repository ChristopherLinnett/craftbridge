//! JSON pointers (RFC 6901), read one way wherever the runner reads one: [`parse`] reads a pointer's text into the
//! keys it names and refuses a text RFC 6901 does not allow, and [`resolve`] finds what those keys name in a
//! document. The corpus's reader parses every pointer the corpus holds when it reads the corpus, so no scenario
//! meets a malformed one when it runs. `conformance/effects/from-answer.toml` holds the reading case by case, which
//! the Swift and Kotlin runners' tests hold their own one parser and one resolver to as well.

use serde_json::Value;

/// The reference tokens `pointer` names, in order, each with its escapes read; or, word for word as every runner
/// words it, why RFC 6901 refuses the text. The empty pointer names the whole document and has none. Any other
/// starts with a slash, and each slash begins a token. In a token a `~` stands only in `~0`, a tilde, and `~1`, a
/// slash, so a `~` followed by anything else or by nothing is refused rather than read as itself, which would let
/// a malformed pointer name a key that holds that text. `~1` is read before `~0`, as RFC 6901 §4 orders it, so
/// `~01` is the key `~1`. The text is read as its Unicode scalars: a slash or an escape before a combining mark
/// is still one.
pub(crate) fn parse(pointer: &str) -> Result<Vec<String>, String> {
    let refused = |why: &str| format!("{} is no RFC 6901 pointer: {why}", Value::from(pointer));
    let Some(tokens) = pointer.strip_prefix('/') else {
        return if pointer.is_empty() { Ok(Vec::new()) } else { Err(refused("it neither is empty nor starts with a slash")) };
    };
    tokens
        .split('/')
        .map(|token| {
            let escaped = token.split('~').skip(1).all(|after| after.starts_with(['0', '1']));
            if escaped { Ok(token.replace("~1", "/").replace("~0", "~")) } else { Err(refused("a ~ in it is followed by neither 0 nor 1")) }
        })
        .collect()
}

/// What `tokens`, as [`parse`] reads them, name in `document`, or none: a member of an object by its key, whose
/// bytes are its Unicode scalars, and an item of an array by its [`index`]. It hands the value back in place, so
/// the one walk serves a comparison that sets a value aside as well as a reader, which hands it a document of its
/// own.
pub(crate) fn resolve<'a>(document: &'a mut Value, tokens: &[String]) -> Option<&'a mut Value> {
    tokens.iter().try_fold(document, |value, token| match value {
        Value::Object(members) => members.get_mut(token),
        Value::Array(items) => index(token).and_then(|at| items.get_mut(at)),
        _ => None,
    })
}

/// The index into an array `token` names (RFC 6901): `0`, or ASCII digits with no leading zero, never with a
/// sign; none for any other token, `-`, the place after the last item, among them. A number's own reading takes
/// a sign and leading zeros, which name no item.
pub(crate) fn index(token: &str) -> Option<usize> {
    let digits = !token.is_empty() && token.bytes().all(|byte| byte.is_ascii_digit()) && (token == "0" || !token.starts_with('0'));
    if digits { token.parse().ok() } else { None }
}

/// `key` as a token of a pointer writes it: the tilde escaped first, so the slash's escape is not escaped again.
pub(crate) fn token(key: &str) -> String {
    key.replace('~', "~0").replace('/', "~1")
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    /// RFC 6901 §5's own document and pointers, each naming what the RFC says it names, through the one parser and
    /// the one resolver; the same examples stand in `from-answer.toml`, which every runner makes.
    #[test]
    fn the_examples_of_rfc_6901_name_what_it_says() {
        let document = json!({"foo": ["bar", "baz"], "": 0, "a/b": 1, "c%d": 2, "e^f": 3, "g|h": 4, "i\\j": 5, "k\"l": 6, " ": 7, "m~n": 8});
        let named = |pointer: &str| {
            let mut copy = document.clone();
            parse(pointer).map(|tokens| resolve(&mut copy, &tokens).cloned())
        };
        assert_eq!(named(""), Ok(Some(document.clone())));
        let examples = [
            ("/foo", json!(["bar", "baz"])),
            ("/foo/0", json!("bar")),
            ("/", json!(0)),
            ("/a~1b", json!(1)),
            ("/c%d", json!(2)),
            ("/e^f", json!(3)),
            ("/g|h", json!(4)),
            ("/i\\j", json!(5)),
            ("/k\"l", json!(6)),
            ("/ ", json!(7)),
            ("/m~0n", json!(8)),
        ];
        for (pointer, value) in examples {
            assert_eq!(named(pointer), Ok(Some(value)), "{pointer}");
        }
        assert_eq!(parse("/~01"), Ok(vec!["~1".to_string()]), "~1 is read before ~0");
    }

    /// A text RFC 6901 does not allow is refused, in the words every runner refuses it with: a `~` before any
    /// character but `0` and `1`, or before none, and a text that is not empty and does not start with a slash.
    #[test]
    fn a_malformed_pointer_is_refused_and_never_read_as_a_key() {
        let escape = "a ~ in it is followed by neither 0 nor 1";
        assert_eq!(parse("/a~2"), Err(format!("\"/a~2\" is no RFC 6901 pointer: {escape}")));
        assert_eq!(parse("/a~"), Err(format!("\"/a~\" is no RFC 6901 pointer: {escape}")));
        assert_eq!(parse("/ok/~x"), Err(format!("\"/ok/~x\" is no RFC 6901 pointer: {escape}")));
        assert_eq!(parse("a/b"), Err("\"a/b\" is no RFC 6901 pointer: it neither is empty nor starts with a slash".to_string()));
    }

    #[test]
    fn an_index_is_rfc_6901_s_and_a_key_is_written_back_as_a_token() {
        assert_eq!(["0", "10", "01", "00", "+1", "-0", "-", "", "\u{ff11}"].map(index), [Some(0), Some(10), None, None, None, None, None, None, None]);
        assert_eq!(token("a/b~c"), "a~1b~0c");
        assert_eq!(parse(&format!("/{}", token("~1/"))), Ok(vec!["~1/".to_string()]));
    }
}
