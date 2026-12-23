//! The XCFramework the Swift package's binary target links (plan §22): `cargo xtask xcframework`, which
//! `tools/build-xcframework.sh` runs, and the gate's Swift stages through it. Nobody commits it.
//!
//! It holds the distribution library the SDK ships, built with `--release` for each Apple slice
//! `rust/rust-toolchain.toml` lists, for the iOS version the package's manifest names, each static library
//! with the headers and module map of the crates' low-level modules (`crate::swift_bindings`), joined by
//! `xcodebuild -create-xcframework` into the folder the manifest gives its binary target. Each of those
//! facts is read from what owns it — the library from the layer table (`crate::layers::sdk_library`), the
//! slices from the toolchain file (`crate::pins`), the version and the folder from SwiftPM's reading of the
//! manifest (`crate::direction`), each library's file from Cargo's report of the build, and the system
//! frameworks and libraries each library needs, which its module map links, from rustc's own answer for that
//! library (`--print native-static-libs`) — so none is written a second time, and a framework new platform
//! code calls into is linked with no other edit.
//!
//! The framework is joined again only when what it would hold changed. A join is written in a folder of its
//! own and replaces the framework whole, through the one swap of `crate::swap`, which says what a stopped
//! run leaves; every Swift build that links it then rebuilds all that imports it, so a run that changed
//! nothing must leave it as it is. Cargo rewrites a library only when it rebuilds it, and `xcodebuild` copies each library with
//! its time, so the framework holds the library a build reports when its copy there has that file's length
//! and time; the headers, written anew by every run, are compared byte for byte.

use crate::compiled::Artifact;
use crate::swap::{Times, Turn};
use crate::swift_bindings::Linked;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, ExitCode};

/// What rustc prints, when asked, for a static library it builds: the native frameworks and libraries an
/// app must link beside it (`--print native-static-libs`), in a note that starts with these words.
const NATIVE_STATIC_LIBS: &str = "native-static-libs";

/// One slice's release build: its target, the static library Cargo reports writing, and what rustc says
/// that library needs linked beside it.
struct Slice {
    target: String,
    library: PathBuf,
    linked: Vec<Linked>,
}

/// The release build of the package `library` for one slice, for `version`. `cargo rustc` hands what
/// follows `--` to the library's own compilation alone, the one that writes the static library and so the
/// one rustc can say what it needs for; `--crate-type staticlib` builds the one kind the framework holds.
/// Cargo keeps a unit's notes and repeats them when the unit is up to date, so a run that rebuilds nothing
/// has the answer too.
fn build_library(rust_dir: &Path, library: &str, target: &str, version: &str) -> Result<Slice, String> {
    let reported = crate::compiled::compile(
        rust_dir,
        "rustc",
        &["--message-format=json", "--release", "--target", target, "--package", library, "--crate-type", "staticlib", "--", "--print", NATIVE_STATIC_LIBS],
        &[("IPHONEOS_DEPLOYMENT_TARGET", version)],
    )?;
    Ok(Slice {
        target: target.to_string(),
        library: static_library_of(&reported.artifacts, library, target)?,
        linked: linked_of(&reported.diagnostics, library, target)?,
    })
}

/// What rustc's note among `diagnostics` says the static library of the package `library` built for
/// `target` needs linked beside it: each framework and library once, in the order it first names them,
/// which a module map's links do not depend on. Anything else in the note is refused, as no module map
/// declaration could link it.
fn linked_of(diagnostics: &[String], library: &str, target: &str) -> Result<Vec<Linked>, String> {
    let prefix = format!("{NATIVE_STATIC_LIBS}: ");
    let answer = diagnostics
        .iter()
        .find_map(|text| text.strip_prefix(&prefix))
        .ok_or_else(|| format!("cargo built {library} for {target} but passed on no `{NATIVE_STATIC_LIBS}` note from rustc"))?;
    let refused = |word: &str| format!("rustc's `{NATIVE_STATIC_LIBS}` for {target} names `{word}`, which is no framework or library a module map can link");
    let mut words = answer.split_whitespace();
    let mut linked = Vec::new();
    while let Some(word) = words.next() {
        let link = if word == "-framework" {
            let name = words.next().unwrap_or_default();
            if !plain(name) {
                return Err(refused(format!("{word} {name}").trim_end()));
            }
            Linked::Framework(name.to_string())
        } else {
            match word.strip_prefix("-l") {
                Some(name) if plain(name) => Linked::Library(name.to_string()),
                _ => return Err(refused(word)),
            }
        };
        if !linked.contains(&link) {
            linked.push(link);
        }
    }
    Ok(linked)
}

/// Whether a framework's or library's name can stand in a module map's quoted name as it is.
fn plain(name: &str) -> bool {
    !name.is_empty() && name.chars().all(|character| character.is_ascii_alphanumeric() || "_-.+".contains(character))
}

/// The static library of the package `library` among the units cargo reported building for `target`: the
/// `.a` of its unit that cargo reports as a `staticlib`, the kind of the distribution library the
/// XCFramework is joined from. Cargo builds every kind a dependency's library declares, so a combined
/// distribution crate's build reports each plugin's own static library too.
fn static_library_of(artifacts: &[Artifact], library: &str, target: &str) -> Result<PathBuf, String> {
    let name = crate::layers::library_name(library);
    artifacts
        .iter()
        .filter(|artifact| artifact.target_name == name && artifact.target_kinds.iter().any(|kind| kind == "staticlib"))
        .flat_map(|artifact| artifact.filenames.iter())
        .map(PathBuf::from)
        .find(|file| file.extension().is_some_and(|extension| extension == "a"))
        .ok_or_else(|| format!("cargo built {library} for {target} but reported no static library"))
}

/// What a framework holds, as its `Info.plist` lists it, read through `plutil`, Apple's own reader of the
/// format: each library's file and the headers folder beside it. `None` for no framework, or one this
/// cannot read, which is then joined again.
fn held(framework: &Path) -> Option<Vec<(PathBuf, PathBuf)>> {
    let info = crate::plist::read_as_json(&framework.join("Info.plist")).ok()?;
    info.get("AvailableLibraries")?
        .as_array()?
        .iter()
        .map(|library| {
            let folder = framework.join(library.get("LibraryIdentifier")?.as_str()?);
            Some((folder.join(library.get("LibraryPath")?.as_str()?), folder.join(library.get("HeadersPath")?.as_str()?)))
        })
        .collect()
}

/// Whether one file is a copy of another made with its time: the same length and the same modification time.
fn same_stamp(file: &Path, copy: &Path) -> bool {
    match (fs::metadata(file), fs::metadata(copy)) {
        (Ok(file), Ok(copy)) => file.len() == copy.len() && file.modified().ok().is_some_and(|time| copy.modified().ok() == Some(time)),
        _ => false,
    }
}

/// Whether two folders hold the same files, by name and by bytes.
fn same_files(folder: &Path, other: &Path) -> bool {
    let (Ok(names), Ok(other_names)) = (crate::bindings::files_under(folder), crate::bindings::files_under(other)) else { return false };
    names == other_names
        && names.iter().all(|name| matches!((fs::read(folder.join(name)), fs::read(other.join(name))), (Ok(bytes), Ok(other_bytes)) if bytes == other_bytes))
}

/// Whether `framework` already holds exactly `libraries`, each a library and its headers folder: as many
/// libraries as it lists, each a copy of a different one of them beside a headers folder holding that
/// library's headers.
fn holds_already(framework: &Path, libraries: &[(PathBuf, PathBuf)]) -> bool {
    let Some(mut held) = held(framework) else { return false };
    if held.len() != libraries.len() {
        return false;
    }
    for (library, headers) in libraries {
        let Some(at) = held.iter().position(|(copy, _)| same_stamp(library, copy)) else { return false };
        let (_, folder) = held.swap_remove(at);
        if !same_files(headers, &folder) {
            return false;
        }
    }
    true
}

/// Join `libraries`, each a library and its headers folder, with `xcodebuild`, into a new framework staged
/// for `framework`, a path from the root, which `xcodebuild` writes nowhere else, and put it in place.
fn join(xcodebuild: &Path, turn: &Turn, framework: &Path, libraries: &[(PathBuf, PathBuf)]) -> Result<(), String> {
    let staged = turn.stage(framework)?;
    let mut command = Command::new(xcodebuild);
    command.arg("-create-xcframework");
    for (library, headers) in libraries {
        command.arg("-library").arg(library).arg("-headers").arg(headers);
    }
    let output = craftbridge_process::guarded_output_of(command.arg("-output").arg(staged.tree()))?;
    if !output.status.success() {
        return Err(format!(
            "xcodebuild -create-xcframework exited with {}: {}{}",
            output.status,
            String::from_utf8_lossy(&output.stdout).trim(),
            String::from_utf8_lossy(&output.stderr).trim()
        ));
    }
    // The copies keep the times `xcodebuild` gave them, their libraries' own, which is how the next run's
    // check knows a library it holds already ([`holds_already`]).
    turn.publish(vec![staged], Times::Kept)
}

/// Build the libraries and their headers, and join them unless the framework holds them already. Returns
/// the framework and whether it was joined. Each slice has a headers folder of its own, since its module map
/// links what rustc says that slice's library needs.
fn build(root: &Path) -> Result<(PathBuf, bool), String> {
    let manifest = Path::new(crate::direction::FILE);
    let package_dir = root.join(manifest.parent().unwrap_or(manifest));
    let package = crate::direction::dump_package(&package_dir, crate::direction::FILE)?
        .ok_or_else(|| format!("{}: no package to build the native library for", crate::direction::FILE))?;
    let version = crate::direction::ios_version(&package)?;
    let framework_path = manifest.parent().unwrap_or(manifest).join(crate::direction::binary_target_path(&package)?);
    let framework = root.join(&framework_path);
    let rust_dir = root.join("rust");
    let library = crate::layers::sdk_library()?;
    let slices =
        crate::pins::apple_slices(root)?.iter().map(|slice| build_library(&rust_dir, library, slice.target, &version)).collect::<Result<Vec<_>, _>>()?;
    let headers = crate::scratch::create("xcframework-headers")?;
    let libraries: Vec<(PathBuf, PathBuf)> = slices.iter().map(|slice| (slice.library.clone(), headers.join(&slice.target))).collect();
    let folders: Vec<(&Path, &[Linked])> = libraries.iter().zip(&slices).map(|((_, folder), slice)| (folder.as_path(), slice.linked.as_slice())).collect();
    // The turn is taken before the framework is read, so a join a stopped run left half swapped is put back
    // before it is compared.
    let joined = crate::swift_bindings::write_headers(&folders).and_then(|()| {
        let turn = Turn::take(root, &|line| crate::say("xcframework", line))?;
        if holds_already(&framework, &libraries) { Ok(false) } else { join(Path::new("xcodebuild"), &turn, &framework_path, &libraries).map(|()| true) }
    });
    let _ = fs::remove_dir_all(&headers);
    joined.map(|joined| (framework, joined))
}

/// What a run says it did with the framework, `shown` as the repository names it.
fn outcome(shown: &str, joined: bool) -> String {
    format!("xcframework: {shown}: {}", if joined { "joined" } else { "unchanged: it holds these libraries and headers already" })
}

/// `cargo xtask xcframework`: build the native library's XCFramework, or leave it as it is when it already
/// holds what the build made, and say which.
pub(crate) fn run(root: &Path) -> ExitCode {
    match build(root) {
        Ok((framework, joined)) => {
            println!("{}", outcome(&crate::report::shown(root, &framework), joined));
            ExitCode::SUCCESS
        }
        Err(failure) => crate::report::failed("xcframework", failure),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::scratch::Scratch;
    use std::time::{Duration, SystemTime};

    #[test]
    fn the_build_script_misused_exits_64_with_its_usage() {
        crate::assert_script_refuses(
            "build-xcframework.sh",
            &[&["--bogus"], &["--keep-bindings", "again"], &["--keep-bindings "]],
            "usage: tools/build-xcframework.sh [--keep-bindings]",
        );
    }

    #[test]
    fn the_library_is_the_static_one_cargo_reports() {
        let messages = [
            r#"{"reason":"compiler-artifact","target":{"name":"serde","kind":["lib"]},"filenames":["/t/release/deps/libserde-1.rlib"]}"#,
            r#"{"reason":"compiler-artifact","target":{"name":"craftbridge_effects_ffi","kind":["staticlib"]},"filenames":["/t/aarch64-apple-ios/release/libcraftbridge_effects_ffi.a"]}"#,
        ]
        .join("\n");
        let artifacts = crate::compiled::read_messages(messages.as_bytes()).unwrap();
        assert_eq!(
            static_library_of(&artifacts, "craftbridge-effects-ffi", "aarch64-apple-ios"),
            Ok(PathBuf::from("/t/aarch64-apple-ios/release/libcraftbridge_effects_ffi.a"))
        );
        let none = crate::compiled::read_messages(messages.lines().next().unwrap().as_bytes()).unwrap();
        assert_eq!(
            static_library_of(&none, "craftbridge-effects-ffi", "aarch64-apple-ios"),
            Err("cargo built craftbridge-effects-ffi for aarch64-apple-ios but reported no static library".to_string())
        );
    }

    /// A combined distribution crate's build reports each plugin's static library before its own, since
    /// Cargo builds every kind a dependency declares: the framework holds the library asked for.
    #[test]
    fn the_library_is_the_package_s_own_among_its_plugins_static_libraries() {
        let messages = [
            r#"{"reason":"compiler-artifact","target":{"name":"craftbridge_effects_ffi","kind":["staticlib","cdylib","lib"]},"filenames":["/t/aarch64-apple-ios/release/deps/libcraftbridge_effects_ffi.a","/t/aarch64-apple-ios/release/deps/libcraftbridge_effects_ffi.rlib"]}"#,
            r#"{"reason":"compiler-artifact","target":{"name":"craftbridge_all_ffi","kind":["staticlib"]},"filenames":["/t/aarch64-apple-ios/release/libcraftbridge_all_ffi.a"]}"#,
        ]
        .join("\n");
        let artifacts = crate::compiled::read_messages(messages.as_bytes()).unwrap();
        assert_eq!(
            static_library_of(&artifacts, "craftbridge-all-ffi", "aarch64-apple-ios"),
            Ok(PathBuf::from("/t/aarch64-apple-ios/release/libcraftbridge_all_ffi.a"))
        );
    }

    #[test]
    fn what_the_library_needs_linked_is_each_framework_and_library_rustc_names_once() {
        // rustc's two notes for the distribution library, as cargo passes them on.
        let notes = [
            "link against the following native artifacts when linking against this static library. The order and any duplication can be significant on some platforms".to_string(),
            "native-static-libs: -framework VideoToolbox -framework CoreVideo -framework CoreMedia -framework AudioToolbox -lSystem -framework QuartzCore -framework CoreGraphics -framework Metal -framework Foundation -framework CoreText -framework CoreFoundation -lobjc -framework Foundation -liconv -lSystem -lc -lm".to_string(),
        ];
        let framework = |name: &str| Linked::Framework(name.to_string());
        let library = |name: &str| Linked::Library(name.to_string());
        assert_eq!(
            linked_of(&notes, "craftbridge-effects-ffi", "aarch64-apple-ios"),
            Ok(vec![
                framework("VideoToolbox"),
                framework("CoreVideo"),
                framework("CoreMedia"),
                framework("AudioToolbox"),
                library("System"),
                framework("QuartzCore"),
                framework("CoreGraphics"),
                framework("Metal"),
                framework("Foundation"),
                framework("CoreText"),
                framework("CoreFoundation"),
                library("objc"),
                library("iconv"),
                library("c"),
                library("m"),
            ])
        );
        assert_eq!(
            linked_of(&notes[..1], "craftbridge-effects-ffi", "aarch64-apple-ios"),
            Err("cargo built craftbridge-effects-ffi for aarch64-apple-ios but passed on no `native-static-libs` note from rustc".to_string())
        );
        for (word, refused) in [
            ("-framework", "-framework"),
            ("-framework Core\"Text", "-framework Core\"Text"),
            ("-l", "-l"),
            ("-l:libz.a", "-l:libz.a"),
            ("-Wl,-needed_framework", "-Wl,-needed_framework"),
            ("/usr/lib/libz.a", "/usr/lib/libz.a"),
        ] {
            assert_eq!(
                linked_of(&[format!("native-static-libs: -lc {word}")], "craftbridge-effects-ffi", "aarch64-apple-ios-sim"),
                Err(format!(
                    "rustc's `native-static-libs` for aarch64-apple-ios-sim names `{refused}`, which is no framework or library a module map can link"
                )),
                "{word}"
            );
        }
    }

    #[test]
    fn a_tree_with_no_package_has_no_native_library_to_build() {
        let scratch = Scratch::new("xcframework-no-package");
        assert_eq!(build(&scratch.0).unwrap_err(), "ios/sdk/Package.swift: no package to build the native library for");
    }

    #[test]
    fn a_run_says_whether_it_joined_the_framework() {
        let shown = "ios/sdk/Frameworks/CraftBridgeEffectsFFI.xcframework";
        assert_eq!(outcome(shown, true), "xcframework: ios/sdk/Frameworks/CraftBridgeEffectsFFI.xcframework: joined");
        assert_eq!(
            outcome(shown, false),
            "xcframework: ios/sdk/Frameworks/CraftBridgeEffectsFFI.xcframework: unchanged: it holds these libraries and headers already"
        );
    }

    /// A stand-in `xcodebuild` at `root`, running `script`, for the joins a test makes there.
    fn stand_in(root: &Scratch, script: &str) -> PathBuf {
        use std::os::unix::fs::PermissionsExt;
        root.write("xcodebuild", script);
        fs::set_permissions(root.0.join("xcodebuild"), fs::Permissions::from_mode(0o755)).unwrap();
        root.0.join("xcodebuild")
    }

    /// The stand-in `xcodebuild -create-xcframework` that lays a framework out as the real one does, as its
    /// `Info.plist` names it: a copy, made with its time, of each library it is given, beside a copy of that
    /// library's headers.
    const LAYOUT_XCODEBUILD: &str = r#"#!/bin/sh
for out; do :; done
mkdir "$out" || exit 1
entries="" index=0
while [ "$#" -gt 2 ]; do
  case "$1" in
    -library) library="$2"; shift ;;
    -headers)
      slice="$out/slice-$index"
      mkdir "$slice" && cp -p "$library" "$slice/lib.a" && cp -R "$2" "$slice/Headers" || exit 1
      entries="$entries<dict><key>LibraryIdentifier</key><string>slice-$index</string><key>LibraryPath</key><string>lib.a</string><key>HeadersPath</key><string>Headers</string></dict>"
      index=$((index + 1))
      shift ;;
  esac
  shift
done
printf '<?xml version="1.0" encoding="UTF-8"?>\n<plist version="1.0"><dict><key>AvailableLibraries</key><array>%s</array></dict></plist>\n' "$entries" > "$out/Info.plist"
"#;

    /// The framework `join` puts in place at `root` from `libraries`, each a library and its headers folder,
    /// with the stand-in [`LAYOUT_XCODEBUILD`]: what the next run's reuse check reads is what a publish left.
    fn framework_of(root: &Scratch, libraries: &[(PathBuf, PathBuf)]) -> PathBuf {
        let framework = Path::new("F.xcframework");
        let turn = Turn::take(&root.0, &|_| Ok(())).unwrap();
        join(&stand_in(root, LAYOUT_XCODEBUILD), &turn, framework, libraries).unwrap();
        root.0.join(framework)
    }

    /// The framework a join published holds its libraries as the next run reads them, so it is joined again
    /// only when a library or its headers changed.
    #[test]
    #[cfg_attr(not(target_os = "macos"), ignore = "reads the framework with plutil, which only macOS has")]
    fn a_framework_is_joined_again_only_when_a_library_or_its_headers_changed() {
        let scratch = Scratch::new("xcframework-held");
        let map = |links: &str| format!("module a_ffiFFI {{}}\nmodule a_ffiFFI.NativeStaticLibs {{\n    link \"{links}\"\n}}\n");
        for slice in ["device", "simulator"] {
            scratch.write(&format!("{slice}/lib.a"), format!("{slice} library"));
            scratch.write(&format!("{slice}-headers/a_ffiFFI.h"), "// a\n");
            scratch.write(&format!("{slice}-headers/module.modulemap"), map(slice));
        }
        let device = (scratch.0.join("device/lib.a"), scratch.0.join("device-headers"));
        let simulator = (scratch.0.join("simulator/lib.a"), scratch.0.join("simulator-headers"));
        let both = [device.clone(), simulator.clone()];
        let joined = || framework_of(&scratch, &both);
        let framework = joined();
        assert!(holds_already(&framework, &both), "the framework holds both libraries, each beside its headers");
        assert!(holds_already(&framework, &[simulator.clone(), device.clone()]), "in whichever order");
        let swapped = [(device.0.clone(), simulator.1.clone()), (simulator.0.clone(), device.1.clone())];
        assert!(!holds_already(&framework, &swapped), "each library beside its own headers, not another slice's");

        // A library Cargo rebuilt has a time of its own, though it may hold the same bytes.
        let rebuilt = SystemTime::now() + Duration::from_secs(5);
        fs::File::options().write(true).open(&simulator.0).unwrap().set_modified(rebuilt).unwrap();
        assert!(!holds_already(&framework, &both), "a rebuilt library");
        let framework = joined();
        assert!(holds_already(&framework, &both));

        scratch.write("device-headers/a_ffiFFI.h", "// b\n");
        assert!(!holds_already(&framework, &both), "a header with other bytes");
        scratch.write("device-headers/a_ffiFFI.h", "// a\n");
        scratch.write("simulator-headers/module.modulemap", map("other"));
        assert!(!holds_already(&framework, &both), "a library that needs another link");
        scratch.write("simulator-headers/module.modulemap", map("simulator"));
        scratch.write("simulator-headers/b_ffiFFI.h", "// b\n");
        assert!(!holds_already(&framework, &both), "a header more");
        fs::remove_file(simulator.1.join("b_ffiFFI.h")).unwrap();
        assert!(holds_already(&framework, &both));

        assert!(!holds_already(&framework, &both[..1]), "a slice the toolchain no longer lists");
        scratch.write("intel/lib.a", "intel library");
        assert!(!holds_already(&framework, &[device.clone(), simulator.clone(), (scratch.0.join("intel/lib.a"), device.1.clone())]), "a slice more");
        assert!(!holds_already(&framework, &[device.clone(), device.clone()]), "one library twice is not two");
        assert!(!holds_already(&scratch.0.join("Missing.xcframework"), &both), "no framework");
        fs::write(framework.join("Info.plist"), "not a property list").unwrap();
        assert!(!holds_already(&framework, &both), "a framework this cannot read");
    }

    /// The stand-in `xcodebuild`: it adds the folder it is told to write to the `outputs` file beside the
    /// first library it is given, then writes there a framework holding that library's bytes, unless the
    /// library reads `stop`, which stands for a run stopped in the middle of its join: that one writes
    /// nothing and fails.
    const STANDIN_XCODEBUILD: &str = r#"#!/bin/sh
out="" library=""
while [ "$#" -gt 0 ]; do
  case "$1" in
    -output) out="$2"; shift ;;
    -library) [ -n "$library" ] || library="$2"; shift ;;
  esac
  shift
done
printf '%s\n' "$out" >> "$(dirname "$library")/outputs"
[ "$(cat "$library")" != stop ] || exit 1
mkdir "$out" && cp "$library" "$out/library"
"#;

    /// A writer a stopped join left behind cannot change what the next join publishes: what it was told to
    /// write is a folder of its own run, never the framework and never the next run's folder, so its late
    /// writes land there, and the framework holds the next join's library and nothing else.
    #[test]
    fn a_writer_a_stopped_join_left_cannot_change_what_the_next_join_publishes() {
        let root = Scratch::new("xcframework-left-writer");
        let xcodebuild = stand_in(&root, STANDIN_XCODEBUILD);
        root.write("stopped/lib.a", "stop");
        root.write("next/lib.a", "next");
        let framework = Path::new("ios/sdk/Frameworks/Lib.xcframework");
        let joined = |library: &str| {
            let turn = Turn::take(&root.0, &|_| Ok(())).unwrap();
            join(&xcodebuild, &turn, framework, &[(root.0.join(library), root.0.join("headers"))])
        };
        assert!(joined("stopped/lib.a").is_err(), "the stopped run's join fails");
        joined("next/lib.a").unwrap();
        let left = PathBuf::from(fs::read_to_string(root.0.join("stopped/outputs")).unwrap().trim());
        let next = PathBuf::from(fs::read_to_string(root.0.join("next/outputs")).unwrap().trim());
        assert_ne!(left, next, "two runs were told to write at one path");
        fs::create_dir_all(&left).unwrap();
        fs::write(left.join("library"), "late").unwrap();
        assert_eq!(crate::bindings::files_under(&root.0.join(framework)).unwrap(), [PathBuf::from("library")]);
        assert_eq!(fs::read_to_string(root.0.join(framework).join("library")).unwrap(), "next");
    }
}
