//! The helpers that read Swift with the compiler's own syntax library: each is a script of ours run in the
//! `xcrun` toolchain's script mode against the swift-syntax that toolchain carries for code built against
//! it, which is what AGENTS.md §10 asks for when a check must know what a Swift file holds — SwiftSyntax
//! answers with the parser the compiler itself uses, never a text scan of the gate's own. One launcher
//! here runs every such helper (§5): the guide check's line counts (`crate::samples`, through
//! `tools/guide-swift-lines.swift`) and the whole-process test list (`crate::whole_process`, through
//! `tools/whole-process-tests.swift`), each with its own script and the flags it asks for.

use std::path::{Path, PathBuf};
use std::process::Command;

/// Ask the helper `script` about `files`, handing each pair of `arguments` as the flag and its value. One
/// run answers a whole project, since compiling the helper is the slow part. A toolchain without the
/// swift-syntax copy, or a helper it cannot compile, fails in the compiler's own words, every line of
/// them, naming the Xcode the gate pins, since only its toolchain carries that swift-syntax.
pub(crate) fn answer(script: &Path, arguments: &[(&str, &str)], files: &[PathBuf]) -> Result<String, String> {
    let located = Command::new("xcrun").args(["-f", "swiftc"]).output().map_err(|failure| format!("`xcrun -f swiftc` could not run: {failure}"))?;
    if !located.status.success() {
        return Err("`xcrun -f swiftc` named no Swift compiler".to_string());
    }
    let swiftc = PathBuf::from(String::from_utf8_lossy(&located.stdout).trim());
    let host = swiftc
        .parent()
        .and_then(Path::parent)
        .map(|toolchain| toolchain.join("lib").join("swift").join("host"))
        .ok_or_else(|| format!("{} sits where no toolchain library folder can be read", swiftc.display()))?;
    let mut command = Command::new("xcrun");
    command.args(["swift", "-I"]).arg(&host).arg("-L").arg(&host).args(["-Xlinker", "-rpath", "-Xlinker"]).arg(&host).arg(script);
    for (flag, value) in arguments {
        command.arg(flag).arg(value);
    }
    let answer = command.args(files).output().map_err(|failure| format!("{} could not run: {failure}", script.display()))?;
    if !answer.status.success() {
        let words = [String::from_utf8_lossy(&answer.stdout), String::from_utf8_lossy(&answer.stderr)].concat();
        // A toolchain without these modules is almost always an Xcode other than the pinned one, so the
        // failure names the Xcode the gate expects: `tools/env.sh` exports its pin, and a run outside it
        // is sent to where it is pinned.
        let expected = match std::env::var_os("CRAFTBRIDGE_XCODE").filter(|pin| !pin.is_empty()) {
            Some(pin) => format!("Xcode {}, pinned by `tools/env.sh` and checked by `tools/doctor.sh`", pin.to_string_lossy()),
            None => "the Xcode `tools/env.sh` pins and `tools/doctor.sh` checks".to_string(),
        };
        return Err(format!(
            "{} failed under the toolchain's swift-syntax at {}, which must be the swift-syntax of {expected}: {}",
            script.display(),
            host.display(),
            words.trim()
        ));
    }
    Ok(String::from_utf8_lossy(&answer.stdout).into_owned())
}
