//! A regeneration leaves the system's temporary folder as it found it: the probe runs EffectCraft's
//! commands, some of which write there past the confinement, in a worker whose temporary folder lies in a
//! run folder of its own, made in the system's temporary folder and removed as the run ends. A run touches
//! nothing else there, and writes nothing beside the codegen, so a codegen installed where it cannot write
//! still runs. The worker runs nowhere else.

use std::ffi::OsStr;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

/// The codegen at `program` run with `args` and its temporary folder `temp`.
fn codegen(program: &Path, args: &[&OsStr], temp: &Path) -> std::io::Result<Output> {
    Command::new(program).args(args).env("TMPDIR", temp).output()
}

/// The codegen this crate builds.
fn built() -> &'static Path {
    Path::new(env!("CARGO_BIN_EXE_craftbridge-effects-codegen"))
}

/// The names in `folder`, in order.
fn names_in(folder: &Path) -> std::io::Result<Vec<String>> {
    let mut names =
        std::fs::read_dir(folder)?.map(|entry| entry.map(|entry| entry.file_name().to_string_lossy().into_owned())).collect::<Result<Vec<_>, _>>()?;
    names.sort();
    Ok(names)
}

/// A fresh, empty folder of this test's, named `name`, in the system's temporary folder, with an empty
/// `temp` folder in it.
fn watched(name: &str) -> std::io::Result<PathBuf> {
    let folder = std::env::temp_dir().join(format!("craftbridge-codegen-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&folder);
    std::fs::create_dir_all(folder.join("temp"))?;
    Ok(folder)
}

/// A folder of another's in `temp`, named `name` as a run folder is, holding a `lock`, a `stamp` and a file
/// in `temp/Logs`.
fn another(temp: &Path, name: &str) -> std::io::Result<PathBuf> {
    let folder = temp.join(name);
    std::fs::create_dir_all(folder.join("temp/Logs"))?;
    std::fs::write(folder.join("temp/Logs/left.txt"), "another's\n")?;
    std::fs::write(folder.join("lock"), "")?;
    std::fs::write(folder.join("stamp"), "another's\n")?;
    Ok(folder)
}

/// The `surface` command run by `program` into `out`, its temporary folder `temp`, with a descriptions file
/// of no reads written beside `out`: what the run does with its folders does not hang on what it describes.
fn surface(program: &Path, out: &Path, temp: &Path) -> std::io::Result<Output> {
    let replies = out.with_extension("replies.json");
    std::fs::write(&replies, r#"{"reads": []}"#)?;
    codegen(program, &[OsStr::new("surface"), OsStr::new("--pin"), OsStr::new("0123abcd"), replies.as_os_str(), out.as_os_str()], temp)
}

/// That `run` of `surface` succeeded, said what the probe read, and wrote the surface into `out`.
fn wrote(run: &Output, out: &Path) {
    let said = String::from_utf8_lossy(&run.stdout);
    assert!(run.status.success() && said.contains("\nthe probe read "), "{said}{}", String::from_utf8_lossy(&run.stderr));
    assert!(out.join("api-surface.json").is_file(), "no surface was written");
}

/// A run leaves its temporary folder as it found it, a folder of another's named as a run folder is
/// included.
#[test]
fn the_surface_leaves_the_temporary_folder_as_it_found_it() -> std::io::Result<()> {
    let base = watched("temporary")?;
    let temp = base.join("temp");
    let folder = another(&temp, "craftbridge-probe-run-1-2-3")?;
    wrote(&surface(built(), &base.join("out"), &temp)?, &base.join("out"));
    assert_eq!(names_in(&temp)?, ["craftbridge-probe-run-1-2-3"], "the run's temporary folder is not as it found it");
    assert_eq!(names_in(&folder)?, ["lock", "stamp", "temp"], "another's folder was touched");
    assert_eq!(std::fs::read_to_string(folder.join("temp/Logs/left.txt"))?, "another's\n", "another's file was touched");
    std::fs::remove_dir_all(&base)
}

/// A codegen installed in a folder it cannot write still writes the surface: the probe writes only into
/// the system's temporary folder and the output folder it is given.
#[test]
fn a_codegen_installed_where_it_cannot_write_still_writes_the_surface() -> std::io::Result<()> {
    let base = watched("read-only")?;
    let installed = base.join("installed");
    std::fs::create_dir(&installed)?;
    let program = installed.join("craftbridge-effects-codegen");
    craftbridge_process::write_program(&program, std::fs::read(built())?).expect("the codegen is installed");
    let read_only = |mode: u32| std::fs::set_permissions(&installed, std::os::unix::fs::PermissionsExt::from_mode(mode));
    read_only(0o555)?;
    let run = surface(&program, &base.join("out"), &base.join("temp"));
    // Writable again before anything is asserted, so a failing run leaves nothing that cannot be removed.
    read_only(0o755)?;
    wrote(&run?, &base.join("out"));
    assert_eq!(names_in(&installed)?, ["craftbridge-effects-codegen"], "the run wrote beside the codegen");
    assert!(names_in(&base.join("temp"))?.is_empty(), "the run left its temporary folder");
    std::fs::remove_dir_all(&base)
}

/// The worker, run by anything but `surface`, refuses, says what it needs, and writes nothing: given no
/// folder, or one not named as a run folder is, while its temporary folder lies in a folder that is,
/// given a plain file bearing a run folder's name while its temporary folder lies where that name's
/// folder's would, and given that folder while its temporary folder lies outside it.
#[test]
fn the_worker_refuses_to_run_outside_a_run_folder_its_parent_made() -> std::io::Result<()> {
    let base = watched("worker")?;
    let named = another(&base.join("temp"), "craftbridge-probe-run-7-8-9")?;
    let named_file = base.join("temp").join("craftbridge-probe-run-5-5-5");
    std::fs::write(&named_file, "another's file\n")?;
    let worker = OsStr::new("probe-worker");
    for (args, temp) in [
        (vec![worker], named.join("temp")),
        (vec![worker, base.as_os_str()], named.join("temp")),
        (vec![worker, named_file.as_os_str()], named_file.join("temp")),
        (vec![worker, named.as_os_str()], base.join("temp")),
    ] {
        let run = codegen(built(), &args, &temp)?;
        let said = String::from_utf8_lossy(&run.stderr);
        assert_eq!(run.status.code(), Some(1), "{args:?}: {said}");
        assert!(said.contains("is the probe's worker, which only `surface` starts: it runs given the run folder its parent made"), "{args:?}: {said}");
        assert_eq!(names_in(&named)?, ["lock", "stamp", "temp"], "{args:?} wrote into the folder it was given");
        assert_eq!(names_in(&named.join("temp"))?, ["Logs"], "{args:?} wrote into its temporary folder");
        assert_eq!(names_in(&base.join("temp"))?, ["craftbridge-probe-run-5-5-5", "craftbridge-probe-run-7-8-9"], "{args:?} wrote into its temporary folder");
    }
    std::fs::remove_dir_all(&base)
}
