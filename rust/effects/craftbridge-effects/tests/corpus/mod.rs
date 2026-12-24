//! The conformance corpus's fixtures, for the test binaries that open one.

use std::path::{Path, PathBuf};

/// A file of the corpus's fixtures, which every platform's runner reads.
pub fn fixture(name: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../conformance/effects/fixtures").join(name)
}
