//! `cargo xtask android-library <llvm-readelf> <library>…`: every native library an Android build ships was
//! linked as the SDK ships it, read back from the file itself.
//!
//! The NDK's own `llvm-readelf` reads the library, once, as JSON, and this judges what it printed:
//!
//! - **Aligned to 16 KB pages** (plan V6): every `PT_LOAD` segment has an alignment that is a multiple of
//!   16384, since a device with 16 KB pages, which Android 15 brought, cannot map a segment aligned to 4 KB.
//!   The NDK aligns to that by default from r28 (`tools/env.sh` pins the major), so a library that is not was
//!   linked by another toolchain or told to.
//! - **Relative relocations packed**, in a section of Android's own type for them. The ELF standard's type is
//!   no substitute: the loader reads it from API 30, and the SDK's oldest phone runs API 29, where such a
//!   library loads, its pointers still unrelocated, and crashes at the first one it follows. `tools/env.sh`
//!   gives the linker both flags.
//! - **Optimised at the link**, with the standard library: the thin link-time optimisation the release
//!   profile asks for. Cargo leaves it out, saying nothing, for a crate it builds as a `lib` beside the
//!   library, so `tools/build-android.sh` builds the `cdylib` alone. When that optimisation lets one codegen
//!   unit use a private name of another, LLVM exports the name with `.llvm.` and a number after it. Such a
//!   name alone proves nothing: a crate split into several units exports them between its own, and
//!   `compiler_builtins` arrives compiled that way. `std` arrives compiled too, out of reach of the profile
//!   and of the crate types, and as a single unit, with no other of its own to export to. So a private name
//!   of `std` that is exported went to another crate, which only the optimisation of the whole graph does.

use serde::Deserialize;
use serde_json::Value;
use std::borrow::Cow;
use std::path::Path;
use std::process::{Command, ExitCode};

/// Android's page size on the devices that map libraries at 16 KB.
const PAGE: u64 = 16384;

/// One library, as `llvm-readelf --elf-output-style=JSON` prints it: the three parts read here, under the
/// tool's own names. A library holds hundreds of thousands of symbols, so each is read into the two words
/// needed of it and no tree of values is built for them.
#[derive(Deserialize)]
#[serde(rename_all = "PascalCase")]
struct Library<'printed> {
    program_headers: Vec<Value>,
    sections: Vec<Value>,
    #[serde(borrow)]
    symbols: Vec<SymbolEntry<'printed>>,
}

#[derive(Deserialize)]
#[serde(rename_all = "PascalCase")]
struct SymbolEntry<'printed> {
    #[serde(borrow)]
    symbol: Symbol<'printed>,
}

#[derive(Deserialize)]
#[serde(rename_all = "PascalCase")]
struct Symbol<'printed> {
    #[serde(borrow)]
    name: Word<'printed>,
    #[serde(borrow)]
    r#type: Word<'printed>,
}

/// A word the tool prints as its name beside its number.
#[derive(Deserialize)]
#[serde(rename_all = "PascalCase")]
struct Word<'printed> {
    #[serde(borrow)]
    name: Cow<'printed, str>,
}

/// Judge what `llvm-readelf` printed of one library: what each of the three shows, or every one that fails,
/// so one run names all there is to put right.
fn judge(printed: &[u8]) -> Result<String, String> {
    let libraries: Vec<Library<'_>> = serde_json::from_slice(printed).map_err(|error| format!("llvm-readelf printed no JSON of a library: {error}"))?;
    let [library] = libraries.as_slice() else {
        return Err(format!("llvm-readelf printed {} libraries, not the one it was asked for", libraries.len()));
    };
    let judged = [aligned(&library.program_headers), packed(&library.sections), optimised(&library.symbols)];
    let faults: Vec<&str> = judged.iter().filter_map(|part| part.as_ref().err()).map(String::as_str).collect();
    if faults.is_empty() { Ok(judged.into_iter().flatten().collect::<Vec<_>>().join(", ")) } else { Err(faults.join("; ")) }
}

/// The word `entry` gives as its type: a segment's `PT_LOAD`, a section's `SHT_PROGBITS`.
fn type_of(entry: &Value) -> Option<&str> {
    entry.pointer("/Type/Name").and_then(Value::as_str)
}

/// How many loadable segments a library has, or the first that is not aligned to [`PAGE`].
fn aligned(program_headers: &[Value]) -> Result<String, String> {
    let mut loads = 0;
    for header in program_headers.iter().filter_map(|entry| entry.get("ProgramHeader")) {
        if type_of(header) != Some("PT_LOAD") {
            continue;
        }
        loads += 1;
        let alignment = header.get("Alignment").and_then(Value::as_u64).ok_or_else(|| format!("PT_LOAD segment {loads} has no alignment"))?;
        if alignment == 0 || alignment % PAGE != 0 {
            return Err(format!("PT_LOAD segment {loads} is aligned to {alignment} bytes, not to a multiple of the {PAGE} bytes of Android's 16 KB pages"));
        }
    }
    if loads == 0 {
        return Err("it holds no PT_LOAD segment, so it is no library".to_string());
    }
    Ok(format!("{loads} loadable segments, each aligned to a multiple of {PAGE} bytes"))
}

/// The bytes a library's relative relocations take packed as every Android the SDK runs on reads them.
fn packed(sections: &[Value]) -> Result<String, String> {
    let bytes_of = |kind: &str| -> u64 {
        let of_kind = sections.iter().filter_map(|entry| entry.get("Section")).filter(|section| type_of(section) == Some(kind));
        of_kind.filter_map(|section| section.get("Size").and_then(Value::as_u64)).sum()
    };
    match (bytes_of("SHT_ANDROID_RELR"), bytes_of("SHT_RELR")) {
        (0, 0) => Err("its relative relocations are not packed: it was linked without `--pack-dyn-relocs=relr`".to_string()),
        (_, 1..) => Err("its relative relocations are packed under the ELF standard's type, which API 29 does not read: \
             it was linked without `--use-android-relr-tags`"
            .to_string()),
        (bytes, 0) => Ok(format!("relative relocations packed in {bytes} bytes")),
    }
}

/// How many private names of `std` the link-time optimisation exported to other crates. The linker keeps
/// each codegen unit's name as a file symbol, `<crate>.<hash>-cgu.<number>` as rustc wrote it, ahead of the
/// symbols that came from it.
fn optimised(symbols: &[SymbolEntry<'_>]) -> Result<String, String> {
    let (mut units, mut exported, mut in_std) = (0, 0, false);
    for SymbolEntry { symbol } in symbols {
        if symbol.r#type.name == "File" {
            in_std = symbol.name.name.starts_with("std.");
            units += usize::from(in_std);
        } else if in_std && symbol.name.name.contains(".llvm.") {
            exported += 1;
        }
    }
    match (units, exported) {
        (1, 0) => Err("the release profile's link-time optimisation did not run: no private name of `std` is exported to another crate, \
             as when the build asks for another crate type beside `cdylib`"
            .to_string()),
        (1, _) => Ok(format!("optimised at the link with {exported} private names of `std` exported")),
        (0, _) => Err("it names no codegen unit of `std`, as a stripped library does not, so nothing shows whether it was optimised at the link".to_string()),
        _ => Err(format!("its `std` came in {units} codegen units, which export names to each other, so nothing shows whether it was optimised at the link")),
    }
}

/// Ask `readelf` for what the three read of `library`, in one run, and judge it.
fn check(readelf: &Path, library: &Path) -> Result<String, String> {
    let asked = ["--program-headers", "--sections", "--symbols", "--elf-output-style=JSON"];
    let output = craftbridge_process::guarded_output_of(Command::new(readelf).args(asked).arg(library))?;
    if !output.status.success() {
        return Err(format!("{} exited with {}: {}", readelf.display(), output.status, String::from_utf8_lossy(&output.stderr).trim()));
    }
    judge(&output.stdout)
}

/// `cargo xtask android-library`: every library named is checked even after one fails, so one run names each
/// library that is not linked as it ships. No library named is a failure: a check that read nothing must not
/// pass.
pub(crate) fn run(readelf: &str, libraries: &[&str]) -> ExitCode {
    if libraries.is_empty() {
        println!("android-library: no library to check");
        return ExitCode::from(1);
    }
    let mut failed = false;
    for library in libraries {
        let said = check(Path::new(readelf), Path::new(library)).unwrap_or_else(|reason| {
            failed = true;
            reason
        });
        println!("android-library: {library}: {said}");
    }
    if failed { ExitCode::from(1) } else { ExitCode::SUCCESS }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use std::time::Duration;

    /// The stand-in `readelf`: it holds open the witness `CRAFTBRIDGE_STANDIN_HELD` names, so the witness ends
    /// only once the stand-in and the sleep it starts are gone, and says `x` on it once that sleep has
    /// started, so the test kills `xtask` while no fork is under way, which on macOS a kill can miss; and it
    /// writes `CRAFTBRIDGE_STANDIN_LATE` only if it outlasts its stand.
    const STANDING_READELF: &str =
        "#!/bin/sh\nexec 3>\"$CRAFTBRIDGE_STANDIN_HELD\"\nsleep 30 &\nprintf x >&3\nwait\nprintf late > \"$CRAFTBRIDGE_STANDIN_LATE\"\n";

    /// A process the step starts ends once the `xtask` that started it is killed, with nothing of its own
    /// to answer the kill: the stand-in's witness ends well inside its stand, and it never writes its late
    /// mark. Its group's guard kills it once `xtask` has gone, so this shows that it ends, not that it ends
    /// before anything else can begin; what a later run is given to write is `crate::swap`'s to keep apart.
    #[test]
    fn a_process_the_step_starts_ends_once_the_xtask_that_started_it_is_killed() {
        use std::os::unix::fs::PermissionsExt;
        let scratch = crate::scratch::Scratch::new("android-library-standing-child");
        let (late, readelf) = (scratch.0.join("late"), scratch.0.join("readelf"));
        let mut witness = craftbridge_process::Witness::at(scratch.0.join("held")).unwrap();
        scratch.write("readelf", STANDING_READELF);
        std::fs::set_permissions(&readelf, std::fs::Permissions::from_mode(0o755)).unwrap();
        scratch.write("lib.so", "");
        let mut xtask = Command::new(crate::scratch::xtask_binary())
            .arg("android-library")
            .arg(&readelf)
            .arg(scratch.0.join("lib.so"))
            .env("CRAFTBRIDGE_STANDIN_HELD", witness.path())
            .env("CRAFTBRIDGE_STANDIN_LATE", &late)
            .stdout(std::process::Stdio::null())
            .spawn()
            .unwrap();
        assert_eq!(witness.said(Duration::from_secs(120)), Ok(Some(b'x')), "the stand-in readelf never started");
        xtask.kill().unwrap();
        xtask.wait().unwrap();
        assert_eq!(witness.ended(Duration::from_secs(20)), Ok(true), "the readelf the step started stood on after its xtask was killed");
        assert!(!late.exists(), "the readelf the step started wrote after its xtask was killed");
    }

    /// What `llvm-readelf` prints for one library: its segments, its sections and its symbols, each by its
    /// type and by the one value read of it, among others every library has.
    fn printed(alignments: &[u64], sections: &[(&str, u64)], symbols: &[(&str, &str)]) -> Vec<u8> {
        let segment = |kind: &str, alignment: u64| json!({"ProgramHeader": {"Type": {"Name": kind, "Value": 1}, "Alignment": alignment}});
        let segments: Vec<Value> = std::iter::once(segment("PT_NOTE", 4)).chain(alignments.iter().map(|alignment| segment("PT_LOAD", *alignment))).collect();
        let sections: Vec<Value> = [("SHT_RELA", 168)]
            .iter()
            .chain(sections)
            .map(|(kind, size)| json!({"Section": {"Name": {"Name": ".relr.dyn", "Value": 85}, "Type": {"Name": kind, "Value": 1}, "Size": size}}))
            .collect();
        let symbols: Vec<Value> = [("File", "crtbegin_so.c")]
            .iter()
            .chain(symbols)
            .map(|(kind, name)| json!({"Symbol": {"Name": {"Name": name, "Value": 1}, "Type": {"Name": kind, "Value": 0}, "Section": {"Name": ".text", "Value": 14}}}))
            .collect();
        json!([{"FileSummary": {"File": "lib.so"}, "ProgramHeaders": segments, "Sections": sections, "Symbols": symbols}]).to_string().into_bytes()
    }

    /// The segments, the sections and the symbols of a library linked as it ships.
    const LOADS: &[u64] = &[16384, 16384, 16384];
    const PACKED: &[(&str, u64)] = &[("SHT_ANDROID_RELR", 27408)];
    const OPTIMISED: &[(&str, &str)] =
        &[("File", "serde.5f0a-cgu.0"), ("Function", "_R5serde"), ("File", "std.46ae-cgu.0"), ("Function", "_R3std"), ("Function", "_R3std.llvm.14068734")];

    /// What a library is refused for, and nothing else.
    fn refused(printed: &[u8], reason: &str) {
        assert_eq!(judge(printed), Err(reason.to_string()));
    }

    #[test]
    fn a_library_linked_as_it_ships_passes_saying_what_shows_it() {
        let said = "3 loadable segments, each aligned to a multiple of 16384 bytes, relative relocations packed in 27408 bytes, \
                    optimised at the link with 1 private names of `std` exported";
        assert_eq!(judge(&printed(LOADS, PACKED, OPTIMISED)), Ok(said.to_string()));
        assert!(judge(&printed(&[65536], PACKED, OPTIMISED)).is_ok(), "a larger multiple maps at 16 KB too");
    }

    #[test]
    fn a_segment_aligned_to_less_is_named_by_its_place() {
        let reason =
            |alignment: u64| format!("PT_LOAD segment 2 is aligned to {alignment} bytes, not to a multiple of the 16384 bytes of Android's 16 KB pages");
        // No alignment is no 16 KB alignment, and a multiple of the page is what maps, not any larger number.
        for alignment in [4096, 0, 20000] {
            refused(&printed(&[16384, alignment], PACKED, OPTIMISED), &reason(alignment));
        }
        refused(&printed(&[], PACKED, OPTIMISED), "it holds no PT_LOAD segment, so it is no library");
    }

    #[test]
    fn relative_relocations_left_unpacked_or_packed_as_api_29_does_not_read_them_are_refused() {
        let unpacked = "its relative relocations are not packed: it was linked without `--pack-dyn-relocs=relr`";
        refused(&printed(LOADS, &[], OPTIMISED), unpacked);
        refused(&printed(LOADS, &[("SHT_ANDROID_RELR", 0)], OPTIMISED), unpacked);
        let standard = "its relative relocations are packed under the ELF standard's type, which API 29 does not read: \
                        it was linked without `--use-android-relr-tags`";
        refused(&printed(LOADS, &[("SHT_RELR", 27408)], OPTIMISED), standard);
        refused(&printed(LOADS, &[("SHT_ANDROID_RELR", 8), ("SHT_RELR", 27408)], OPTIMISED), standard);
    }

    /// The names a library exports between its own codegen units, or that arrive exported, prove nothing: only
    /// a private name of `std`, whose one unit is compiled beforehand, does.
    #[test]
    fn a_library_whose_std_exports_no_private_name_was_not_optimised_at_the_link() {
        let not_run = "the release profile's link-time optimisation did not run: no private name of `std` is exported to another crate, \
                       as when the build asks for another crate type beside `cdylib`";
        let std = [("File", "std.46ae-cgu.0"), ("Function", "_R3std")];
        refused(&printed(LOADS, PACKED, &std), not_run);
        let elsewhere = [
            ("File", "compiler_builtins.983a-cgu.006"),
            ("Object", "_R4fma4FUNC.llvm.73128118"),
            ("File", "std.46ae-cgu.0"),
            ("Function", "_R3std"),
            ("File", "std_detect.77-cgu.0"),
            ("Function", "_R10std_detect.llvm.1"),
            ("File", "serde.5f0a-cgu.03"),
            ("Function", "_R5serde.llvm.2"),
        ];
        refused(&printed(LOADS, PACKED, &elsewhere), not_run);
    }

    #[test]
    fn a_library_that_cannot_show_whether_it_was_optimised_is_refused() {
        let stripped = "it names no codegen unit of `std`, as a stripped library does not, so nothing shows whether it was optimised at the link";
        refused(&printed(LOADS, PACKED, &[("Function", "_R3std.llvm.1")]), stripped);
        let split = [("File", "std.46ae-cgu.0"), ("Function", "_R3std.llvm.1"), ("File", "std.46ae-cgu.1")];
        let units = "its `std` came in 2 codegen units, which export names to each other, so nothing shows whether it was optimised at the link";
        refused(&printed(LOADS, PACKED, &split), units);
    }

    #[test]
    fn every_fault_of_one_library_is_named_in_one_run() {
        let said = judge(&printed(&[4096], &[], &[("File", "std.46ae-cgu.0")])).unwrap_err();
        let parts: Vec<&str> = said.split("; ").map(|part| part.split(' ').next().unwrap()).collect();
        assert_eq!(parts, ["PT_LOAD", "its", "the"], "{said}");
    }

    #[test]
    fn output_that_is_not_one_library_fails_instead_of_passing_unread() {
        for unread in ["not json", r#"[{"ProgramHeaders":[]}]"#] {
            assert!(judge(unread.as_bytes()).is_err_and(|error| error.starts_with("llvm-readelf printed no JSON of a library: ")), "{unread}");
        }
        refused(b"[]", "llvm-readelf printed 0 libraries, not the one it was asked for");
        let unaligned = json!([{"ProgramHeaders": [{"ProgramHeader": {"Type": {"Name": "PT_LOAD"}}}], "Sections": [], "Symbols": []}]).to_string();
        assert!(judge(unaligned.as_bytes()).is_err_and(|error| error.starts_with("PT_LOAD segment 1 has no alignment; ")));
    }

    #[test]
    fn a_tool_that_cannot_run_and_no_library_at_all_are_failures() {
        assert!(
            check(Path::new("/nonexistent/llvm-readelf"), Path::new("lib.so")).is_err_and(|error| error.contains("could not run /nonexistent/llvm-readelf"))
        );
        assert_eq!(run("/nonexistent/llvm-readelf", &[]), ExitCode::from(1));
        assert_eq!(run("/nonexistent/llvm-readelf", &["lib.so"]), ExitCode::from(1));
    }
}
