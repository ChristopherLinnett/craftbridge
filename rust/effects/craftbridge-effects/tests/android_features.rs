//! What this crate asks of EffectCraft's dependencies for the Android build alone, pinned as Cargo's own answer: each
//! feature of [`ON_ANDROID`] is enabled through a target-specific dependency of this crate, so the Android build
//! resolves that package with the feature added and nothing else, and no other target the workspace builds changes
//! the package at all. `cargo tree --target` is the ground truth: it answers, for one target, exactly the features
//! that build turns on for a package. The targets are the host and every one the toolchain pin
//! lists, and which of them is Android is the compiler's own answer for the target. Helpers of a
//! test answer `Result` and leave the unwrapping to the `#[test]` functions, as everywhere else.

use std::collections::BTreeSet;
use std::path::Path;
use std::process::Command;

/// Each package an Android build takes one more feature of than every other build does, and that feature: boa's layout
/// that tolerates Android's top-byte-tagged heap pointers (D-8, plan/evidence/03-device-feasibility.md Finding 9), and
/// the short reading of the process's memory (AD29).
const ON_ANDROID: [(&str, &str); 2] = [("boa_engine", "jsvalue-enum"), ("memory-stats", "always_use_statm")];

/// What a command printed, or why it did not run to success.
fn printed(command: &mut Command, what: &str) -> Result<String, String> {
    let out = command.output().map_err(|e| format!("{what} runs: {e}"))?;
    if !out.status.success() {
        return Err(format!("{what} failed: {}", String::from_utf8_lossy(&out.stderr)));
    }
    Ok(String::from_utf8_lossy(&out.stdout).into_owned())
}

/// The features `package` builds with for one target (`None`: the host), as Cargo resolves that
/// build's graph from the committed lock, which the run may not rewrite.
fn features(package: &str, target: Option<&str>) -> Result<BTreeSet<String>, String> {
    let mut tree = Command::new(env!("CARGO"));
    tree.args(["tree", "--locked", "-p", "craftbridge-effects", "-i", package, "-e", "normal", "--depth", "0", "--prefix", "none", "--format", "{f}"]);
    if let Some(target) = target {
        tree.args(["--target", target]);
    }
    let features = printed(&mut tree, &format!("`cargo tree` of {package} for {target:?}"))?;
    Ok(features.trim().split(',').filter(|feature| !feature.is_empty()).map(str::to_string).collect())
}

/// The features `package` builds with on the host, which is no Android build, so it never carries
/// `added`, the Android-only one: what every other target is held to.
fn host_features(package: &str, added: &str) -> Result<BTreeSet<String>, String> {
    let host = features(package, None)?;
    if host.contains(added) {
        return Err(format!("the host's {package} must not carry the Android-only feature: {host:?}"));
    }
    Ok(host)
}

/// Each target `rust/rust-toolchain.toml` pins for the phones, read with the TOML parser, with
/// whether the compiler builds it for Android.
fn pinned_targets() -> Result<Vec<(String, bool)>, String> {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let pin: toml::Table = std::fs::read_to_string(root.join("rust-toolchain.toml"))
        .map_err(|e| format!("the toolchain pin reads: {e}"))?
        .parse()
        .map_err(|e| format!("the toolchain pin parses: {e}"))?;
    let listed =
        pin.get("toolchain").and_then(|toolchain| toolchain.get("targets")).and_then(toml::Value::as_array).ok_or("the toolchain pin lists its targets")?;
    // The compiler of the toolchain this test runs under, beside the cargo that runs it.
    let rustc = Path::new(env!("CARGO")).with_file_name("rustc");
    listed
        .iter()
        .map(|target| {
            let target = target.as_str().ok_or("each pinned target is a string")?;
            let cfg = printed(Command::new(&rustc).args(["--print", "cfg", "--target", target]), &format!("`rustc --print cfg --target {target}`"))?;
            Ok((target.to_string(), cfg.lines().any(|line| line == "target_os=\"android\"")))
        })
        .collect()
}

/// The pinned targets that are Android's, or those that are not.
fn targets(android: bool) -> Result<Vec<String>, String> {
    let targets: Vec<String> = pinned_targets()?.into_iter().filter_map(|(target, is)| (is == android).then_some(target)).collect();
    if targets.is_empty() {
        return Err(format!("the toolchain pins no target with Android {android}, so a test of them would prove nothing"));
    }
    Ok(targets)
}

/// Android takes each feature, and only the feature: an Android boa with any other feature the desktop's lacks would
/// run expressions the command line, the conformance oracle, cannot.
#[test]
fn android_builds_each_with_its_feature_and_nothing_more() {
    for (package, added) in ON_ANDROID {
        let mut expected = host_features(package, added).expect("the host graph answers");
        expected.insert(added.to_string());
        for target in targets(true).expect("the toolchain pins an Android target") {
            assert_eq!(
                features(package, Some(&target)).expect("the Android graph answers"),
                expected,
                "`{target}` must build {package} as the host does, plus `{added}`"
            );
        }
    }
}

/// No other target asks for anything: iOS and the simulator build each package exactly as the host does,
/// because this crate requests the features only under `cfg(target_os = "android")`.
#[test]
fn no_other_target_changes_any_of_them() {
    for (package, added) in ON_ANDROID {
        let host = host_features(package, added).expect("the host graph answers");
        for target in targets(false).expect("the toolchain pins a target that is not Android") {
            assert_eq!(features(package, Some(&target)).expect("the graph answers"), host, "`{target}` must build {package} as the host does");
        }
    }
}
