//! A regeneration leaves the system's temporary folder as it found it: the probe runs EffectCraft's
//! commands, some of which write there past the confinement, in a child whose temporary folder is a
//! scratch folder the run removes.

use std::process::Command;

#[test]
fn the_surface_leaves_the_temporary_folder_as_it_found_it() -> std::io::Result<()> {
    let base = std::env::temp_dir().join(format!("craftbridge-codegen-temporary-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&base);
    let (watched, out) = (base.join("watched"), base.join("out"));
    std::fs::create_dir_all(&watched)?;
    let run =
        Command::new(env!("CARGO_BIN_EXE_craftbridge-effects-codegen")).args(["surface", "--pin", "0123abcd"]).arg(&out).env("TMPDIR", &watched).output()?;
    let said = String::from_utf8_lossy(&run.stdout);
    assert!(run.status.success() && said.contains("\nthe probe read "), "{said}{}", String::from_utf8_lossy(&run.stderr));
    let left: Vec<_> = std::fs::read_dir(&watched)?.map(|entry| entry.map(|entry| entry.file_name())).collect::<Result<_, _>>()?;
    assert!(left.is_empty(), "the run left {left:?} in its temporary folder");
    std::fs::remove_dir_all(&base)
}
