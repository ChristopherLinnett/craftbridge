//! The generator of the conformance corpus's fixtures as the plugin's tests carry them: a module that holds the
//! bytes of each, so a test binary has them on a phone, which holds none of the repository's files.
//!
//! `include_bytes!` would put a fixture in the binary, but a crate's compilation reads that crate's own `.rs` files
//! and nothing else (AGENTS.md §3, `crate::compiled`), so the bytes are written as Rust, from the fixtures' folder.
//! The folder stays the one place a fixture is changed: `generate --check` fails while the module and it differ.

use std::path::Path;

use proc_macro2::Literal;

/// The corpus's fixtures, which every platform's runner reads.
const FIXTURES: &str = "conformance/effects/fixtures";

/// The one file of [`FIXTURES`] that is no fixture: it says where the others come from.
const SOURCES: &str = "SOURCES.md";

/// Where the module lives: a generated folder beside the module of the plugin's tests that reads it.
pub(crate) const OUTPUT_DIR: &str = "rust/effects/craftbridge-effects/tests/corpus/generated";

/// The generator, as the registry and the module's own header name it.
pub(crate) const GENERATOR: &str = "effects-corpus-fixtures";

/// The module's file inside [`OUTPUT_DIR`].
const FILE_NAME: &str = "fixtures.rs";

/// Write the module into `out_dir`.
pub(crate) fn generate(out_dir: &Path, _written: &crate::generate::Written) -> Result<(), String> {
    let file = out_dir.join(FILE_NAME);
    std::fs::write(&file, module(&fixtures(&crate::repository_root()?)?)).map_err(|error| format!("could not write {}: {error}", file.display()))
}

/// Each fixture of the tree at `root`, its path inside the folder and its bytes, in the paths' order: what the
/// repository holds there, so a file git ignores is none.
fn fixtures(root: &Path) -> Result<Vec<(String, Vec<u8>)>, String> {
    let mut fixtures = Vec::new();
    for file in crate::scan::walk(&root.join(FIXTURES), "")?.into_iter().filter(|file| file.relative != SOURCES) {
        let bytes = std::fs::read(&file.path).map_err(|error| format!("{}: {error}", file.path.display()))?;
        fixtures.push((file.relative, bytes));
    }
    if fixtures.is_empty() {
        return Err(format!("{FIXTURES} holds no fixture"));
    }
    Ok(fixtures)
}

/// The text of the module that holds `fixtures`.
fn module(fixtures: &[(String, Vec<u8>)]) -> String {
    let rows: String = fixtures.iter().map(|(name, bytes)| format!("    ({}, {}),\n", Literal::string(name), Literal::byte_string(bytes))).collect();
    format!(
        "{}\
         // Change the file in {FIXTURES}, which this is written from.\n\
         \n\
         /// Each of the corpus's fixtures, its path inside their folder and its bytes, in the paths' order.\n\
         pub const FIXTURES: &[(&str, &[u8])] = &[\n{rows}];\n",
        crate::generated::notice(GENERATOR)
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::scratch::Scratch;

    /// The literal an expression is.
    fn literal(written: &syn::Expr) -> &syn::Lit {
        let syn::Expr::Lit(literal) = written else { panic!("a row holds something other than a literal") };
        &literal.lit
    }

    /// The rows of a module's `FIXTURES`, as the language reads them.
    fn rows(module: &str) -> Vec<(String, Vec<u8>)> {
        let file = syn::parse_file(module).unwrap();
        let Some(syn::Item::Const(table)) = file.items.first() else { panic!("the module's first item is no constant") };
        let syn::Expr::Reference(reference) = &*table.expr else { panic!("the table is no reference") };
        let syn::Expr::Array(array) = &*reference.expr else { panic!("the table is no array") };
        array
            .elems
            .iter()
            .map(|row| {
                let syn::Expr::Tuple(pair) = row else { panic!("a row is no pair") };
                match (literal(&pair.elems[0]), literal(&pair.elems[1])) {
                    (syn::Lit::Str(name), syn::Lit::ByteStr(bytes)) => (name.value(), bytes.value()),
                    _ => panic!("a row is no name and its bytes"),
                }
            })
            .collect()
    }

    /// The bytes the compiler takes from the module are the files', whatever a byte or a name is: one that ends a
    /// literal, one that starts an escape and one past ASCII among them.
    #[test]
    fn the_module_holds_each_file_byte_for_byte() {
        let every_byte: Vec<u8> = (0..=u8::MAX).chain((0..=u8::MAX).rev()).collect();
        let held = [("a \"quoted\" \\ name.bin".to_string(), every_byte), ("empty".to_string(), Vec::new())];
        assert_eq!(rows(&module(&held)), held);
    }

    /// Every file of the folder is a fixture but the one that says where they come from, a file git ignores is not,
    /// and a folder that holds none is refused rather than written as a module that holds none.
    #[test]
    fn the_fixtures_are_the_files_the_repository_holds_there_but_their_sources() {
        let scratch = Scratch::new("corpus-fixtures");
        scratch.write(".gitignore", "*.swp\n");
        scratch.write(&format!("{FIXTURES}/{SOURCES}"), "# Sources\n");
        assert_eq!(fixtures(&scratch.0), Err(format!("{FIXTURES} holds no fixture")));
        scratch.write(&format!("{FIXTURES}/tone.wav"), [0u8, 255]);
        scratch.write(&format!("{FIXTURES}/pass.jsonl"), "{}\n");
        scratch.write(&format!("{FIXTURES}/.tone.wav.swp"), "an editor's");
        crate::git::committed(&scratch.0);
        assert_eq!(fixtures(&scratch.0), Ok(vec![("pass.jsonl".to_string(), b"{}\n".to_vec()), ("tone.wav".to_string(), vec![0, 255])]));
    }
}
