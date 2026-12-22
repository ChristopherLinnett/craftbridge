//! `--replies` as `cargo xtask generate` runs it: the whole corpus, each step a process of its own, written into a
//! folder of the test's, holds the descriptions the repository holds byte for byte, bound by the largest enum the
//! repository's file was written with. Run as a process, because a step that loads a plug-in leaves it registered
//! in the process that ran it.

use serde_json::Value;
use std::path::Path;
use std::process::Command;

#[test]
#[cfg_attr(target_os = "linux", ignore = "a hosted Linux runner has no GPU adapter, which a step of the corpus asks for")]
fn the_runner_describes_the_replies_as_the_repository_holds_them() {
    let committed = std::fs::read_to_string(Path::new(env!("CARGO_MANIFEST_DIR")).join("generated/read-replies.json")).expect("the repository's file");
    let file: Value = serde_json::from_str(&committed).expect("JSON");
    let most = file["largestEnum"].as_u64().expect("the bound it was written with").to_string();
    let scratch = tempfile::tempdir().expect("scratch");
    let ran = Command::new(env!("CARGO_BIN_EXE_craftbridge-effects-conformance"))
        .args(["--largest-enum", &most, "--replies"])
        .arg(scratch.path())
        .output()
        .expect("start the runner");
    assert!(ran.status.success(), "{}: {}", ran.status, String::from_utf8_lossy(&ran.stderr));
    let written = std::fs::read_to_string(scratch.path().join("read-replies.json")).expect("the file it wrote");
    assert!(written == committed, "the runner describes the replies apart from the repository's file");
}
