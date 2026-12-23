//! The engine's pin as the constant the plugin's `info` reports beside the engine's version.
//!
//! The pin comes from the caller, which reads it with Cargo's own readers from the manifest and lock it is
//! written in. The version is no constant of this file: `info` reads it from the engine it links, the one
//! the surface records too, since a copy written here would name the previous engine until a regeneration
//! put its files in place, and a run of the corpus inside that regeneration would read it so. This module
//! only checks that the pin is safe to spell as a string literal and renders the file, so a regeneration
//! is byte for byte the file that was committed.

use crate::surface::check_pin;

/// The subcommand that writes the constant: the one name `run` answers to and the file's notice gives.
pub(crate) const COMMAND: &str = "version";

/// The file the constant is written to.
pub(crate) const FILE: &str = "version.rs";

/// The file's text for `pin`, the commit the workspace pin names.
pub(crate) fn build(pin: &str) -> Result<String, String> {
    check_pin(pin)?;
    let notice = crate::generated_notice(COMMAND);
    Ok(format!(
        "{notice}\
         // Change the generator, which takes the commit rust/Cargo.toml pins.\n\
         \n\
         /// The commit of EffectCraft this plugin is built from, in full, so the same pin reads the same however `rust/Cargo.toml` spells it.\n\
         pub(crate) const ENGINE_PIN: &str = \"{pin}\";\n"
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::surface::TEST_PIN;

    #[test]
    fn the_file_holds_the_pin_under_the_generated_marker() {
        let text = build(TEST_PIN).unwrap();
        assert!(text.starts_with("// @generated "), "{text}");
        assert!(text.contains(&format!("pub(crate) const ENGINE_PIN: &str = \"{TEST_PIN}\";\n")), "{text}");
        assert!(!text.contains("VERSION"), "the file holds a copy of the engine's version: {text}");
        assert!(text.ends_with(";\n") && !text.ends_with("\n\n"), "{text}");
    }

    #[test]
    fn a_pin_that_would_not_be_a_plain_literal_writes_nothing() {
        for pin in ["", "main", "0123ABCD", "0123abcd\"", &"a".repeat(41)] {
            assert!(build(pin).is_err(), "{pin:?}");
        }
    }
}
