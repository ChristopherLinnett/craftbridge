//! A regeneration leaves the system's temporary folder as it found it: the probe runs EffectCraft's
//! commands, some of which write there past the confinement, in a worker whose temporary folder lies in
//! the probe's scratch folder, beside the codegen, which every run clears as it starts and removes as it
//! ends. The worker runs nowhere else.

use std::ffi::OsStr;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

/// The codegen run with `args` and its temporary folder `temp`.
fn codegen(args: &[&OsStr], temp: &Path) -> std::io::Result<Output> {
    Command::new(env!("CARGO_BIN_EXE_craftbridge-effects-codegen")).args(args).env("TMPDIR", temp).output()
}

/// The names in `folder`.
fn left_in(folder: &Path) -> std::io::Result<Vec<std::ffi::OsString>> {
    std::fs::read_dir(folder)?.map(|entry| entry.map(|entry| entry.file_name())).collect()
}

/// A fresh, empty folder of this test's, named `name`, in the system's temporary folder.
fn watched(name: &str) -> std::io::Result<PathBuf> {
    let folder = std::env::temp_dir().join(format!("craftbridge-codegen-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&folder);
    std::fs::create_dir_all(folder.join("temp"))?;
    Ok(folder)
}

/// A run leaves its temporary folder as it found it, and takes back the scratch folder a stopped run
/// left, files and all, beside the codegen (`craftbridge-effects-codegen-probe` in the build's folder).
#[test]
fn the_surface_leaves_the_temporary_folder_as_it_found_it_and_takes_back_left_scratch() -> std::io::Result<()> {
    let base = watched("temporary")?;
    let scratch = Path::new(env!("CARGO_BIN_EXE_craftbridge-effects-codegen")).with_file_name("craftbridge-effects-codegen-probe");
    std::fs::create_dir_all(scratch.join("temp/Logs"))?;
    std::fs::write(scratch.join("temp/Logs/left.txt"), "left by a stopped run\n")?;
    let run = codegen(&[OsStr::new("surface"), OsStr::new("--pin"), OsStr::new("0123abcd"), base.join("out").as_os_str()], &base.join("temp"))?;
    let said = String::from_utf8_lossy(&run.stdout);
    assert!(run.status.success() && said.contains("\nthe probe read "), "{said}{}", String::from_utf8_lossy(&run.stderr));
    let left = left_in(&base.join("temp"))?;
    assert!(left.is_empty(), "the run left {left:?} in its temporary folder");
    assert!(!scratch.exists(), "the run left its scratch folder, or what a stopped run left there");
    std::fs::remove_dir_all(&base)
}

/// The worker, run by anything but `surface`, refuses, says what it needs, and writes nothing.
#[test]
fn the_worker_refuses_to_run_outside_its_parents_scratch_folder() -> std::io::Result<()> {
    let base = watched("worker")?;
    for args in [vec![OsStr::new("probe-worker")], vec![OsStr::new("probe-worker"), base.as_os_str()]] {
        let run = codegen(&args, &base.join("temp"))?;
        let said = String::from_utf8_lossy(&run.stderr);
        assert_eq!(run.status.code(), Some(1), "{args:?}: {said}");
        assert!(said.contains("is the probe's worker, which only `surface` starts: it runs given the scratch folder its parent made"), "{args:?}: {said}");
        let left = left_in(&base.join("temp"))?;
        assert!(left.is_empty(), "{args:?} left {left:?} in its temporary folder");
    }
    let left = left_in(&base)?;
    assert_eq!(left, ["temp"], "the worker wrote into the folder it was given");
    std::fs::remove_dir_all(&base)
}
