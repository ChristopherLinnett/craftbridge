//! The conformance corpus's fixtures, for the test binaries that open one and for the crate's own tests, which take them
//! from here too (`src/lib.rs`). Their bytes are in the binary, since a phone that runs it holds none of the
//! repository's files: a test writes the one it needs into a folder of its own.

/// What `cargo xtask generate` writes from the fixtures' folder.
mod generated {
    pub mod fixtures;
}

use generated::fixtures::FIXTURES;

/// The bytes of the corpus's fixture `name`, which every platform's runner reads as a file.
pub fn fixture(name: &str) -> Result<&'static [u8], String> {
    let held = FIXTURES.iter().find(|(held, _)| *held == name).map(|(_, bytes)| *bytes);
    held.ok_or_else(|| format!("`{name}` is no fixture of the conformance corpus: {:?}", FIXTURES.iter().map(|(held, _)| held).collect::<Vec<_>>()))
}

#[test]
fn a_name_that_is_no_fixture_is_refused_by_that_name() {
    assert!(fixture("photo.png").is_ok_and(|bytes| bytes.starts_with(b"\x89PNG")), "the photo is a fixture, a PNG");
    let refused = fixture("phtoo.png").expect_err("no fixture has the name");
    assert!(refused.starts_with("`phtoo.png` is no fixture of the conformance corpus: [") && refused.contains("\"photo.png\""), "{refused}");
}
