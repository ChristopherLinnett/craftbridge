//! What the tests of this crate share: the table every runner's tests hold theirs to, images to compare and programs
//! to run.

use crate::corpus::{Corpus, Figures};

/// The corpus whose text is `text`, which names no figure.
pub(crate) fn corpus_of(text: &str) -> Result<Corpus, String> {
    Corpus::parse(text, &Figures::new())
}

/// The repository's corpus, with the figures the repository holds.
pub(crate) fn repository_corpus() -> Corpus {
    crate::read_corpus(&crate::default_corpus(), &crate::default_figures()).expect("the corpus reads")
}

/// The cases of the table `name` of `conformance/effects/runner-rules.toml`, which says what each of its tables holds.
pub(crate) fn runner_rules<T: serde::de::DeserializeOwned>(name: &str) -> Vec<T> {
    let file = crate::default_corpus().with_file_name("runner-rules.toml");
    let mut tables: toml::Table = toml::from_str(&std::fs::read_to_string(file).expect("the file reads")).expect("TOML");
    let cases: Vec<T> = tables.remove(name).expect("the table is there").try_into().expect("the table reads");
    assert!(!cases.is_empty(), "the table `{name}` holds no case");
    cases
}

/// A PNG of `width` x `height`, each pixel's colour given by `shade`, fully opaque.
pub(crate) fn png_bytes(width: u32, height: u32, shade: impl Fn(u32, u32) -> [u8; 3]) -> Vec<u8> {
    let mut pixels = Vec::new();
    for y in 0..height {
        for x in 0..width {
            let [r, g, b] = shade(x, y);
            pixels.extend([r, g, b, 255]);
        }
    }
    let mut bytes = Vec::new();
    image::write_buffer_with_format(&mut std::io::Cursor::new(&mut bytes), &pixels, width, height, image::ExtendedColorType::Rgba8, image::ImageFormat::Png)
        .expect("encode");
    bytes
}

/// An executable script that runs `body`, written in `folder`: a stand-in for a side, started the way a
/// side is.
#[cfg(unix)]
pub(crate) fn executable(folder: &std::path::Path, name: &str, body: &str) -> std::path::PathBuf {
    let binary = folder.join(name);
    craftbridge_process::write_program(&binary, format!("#!/bin/sh\n{body}\n")).expect("write the script");
    binary
}

/// Holds that the environment a side printed (`env`'s output) is its configuration folder, `dir`'s own, and
/// nothing of the runner's: whatever this process holds (HOME, and here cargo's own variables) stays
/// behind. Only the names the shell running the script exports for itself are left out of the comparison.
#[cfg(unix)]
pub(crate) fn assert_only_the_configuration_folder(printed: &str, dir: &std::path::Path) {
    let shells_own = ["PWD", "OLDPWD", "SHLVL", "_"];
    let given: Vec<&str> = printed.lines().filter(|line| !shells_own.iter().any(|name| line.starts_with(&format!("{name}=")))).collect();
    let wanted = format!("{}={}", crate::oracle::CONFIG_VARIABLE, crate::oracle::config_folder(dir).display());
    assert_eq!(given, [wanted], "{printed}");
    assert!(std::env::var_os("HOME").is_some(), "the runner's own environment holds what must not reach a side");
}
