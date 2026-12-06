//! Fixes into the generator the engine commit Cargo builds it with: the one `rust/Cargo.lock` locks the
//! engine package at. Read when the generator runs instead, a lock moved since the build would name a
//! commit whose sources then answer for a registry this binary does not link.

/// The package whose commit is fixed.
const ENGINE_PACKAGE: &str = "effectcraft-engine";
/// The workspace's lock, beside the workspace's manifest.
const LOCK: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/../../Cargo.lock");

fn main() -> Result<(), String> {
    println!("cargo::rerun-if-changed={LOCK}");
    let text = std::fs::read_to_string(LOCK).map_err(|error| format!("cannot read the workspace's Cargo.lock: {error}"))?;
    let lock: toml::Table = text.parse().map_err(|error| format!("the workspace's Cargo.lock does not parse: {error}"))?;
    let field = |package: &toml::Value, key: &str| package.get(key).and_then(toml::Value::as_str).map(str::to_string);
    let mut commits = lock
        .get("package")
        .and_then(toml::Value::as_array)
        .into_iter()
        .flatten()
        .filter(|package| field(package, "name").as_deref() == Some(ENGINE_PACKAGE))
        .map(|package| field(package, "source").and_then(|source| source.rsplit_once('#').map(|(_, commit)| commit.to_string())).unwrap_or_default());
    match (commits.next(), commits.next()) {
        (Some(commit), None) if commit.len() == 40 && commit.chars().all(|digit| matches!(digit, '0'..='9' | 'a'..='f')) => {
            println!("cargo::rustc-env=CRAFTBRIDGE_LINKED_ENGINE={commit}");
            Ok(())
        }
        (Some(_), None) => Err(format!("the workspace's Cargo.lock builds `{ENGINE_PACKAGE}` from no git commit")),
        (None, _) => Err(format!("the workspace's Cargo.lock holds no `{ENGINE_PACKAGE}`")),
        (Some(_), Some(_)) => Err(format!("the workspace's Cargo.lock holds `{ENGINE_PACKAGE}` twice")),
    }
}
