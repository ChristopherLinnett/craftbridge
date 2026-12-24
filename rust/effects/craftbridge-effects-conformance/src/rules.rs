//! What the corpus's three runners hold alike, `conformance/effects/runner-rules.toml`, read one way wherever this
//! runner or a test of it reads a table of that file.

use serde::de::DeserializeOwned;

/// The rows of the table `name` of the file, which says what each of its tables holds. A table that is not there, that
/// holds nothing or that `T` cannot read is refused, naming the file.
pub(crate) fn runner_rules<T: DeserializeOwned>(name: &str) -> Result<Vec<T>, String> {
    let file = crate::default_corpus().with_file_name("runner-rules.toml");
    let refused = |why: &dyn std::fmt::Display| format!("{}: {why}", file.display());
    let text = std::fs::read_to_string(&file).map_err(|error| refused(&error))?;
    let mut tables: toml::Table = toml::from_str(&text).map_err(|error| refused(&error))?;
    let rows: Vec<T> = tables.remove(name).ok_or_else(|| refused(&format!("no table `{name}`")))?.try_into().map_err(|error| refused(&error))?;
    if rows.is_empty() { Err(refused(&format!("the table `{name}` holds nothing"))) } else { Ok(rows) }
}
