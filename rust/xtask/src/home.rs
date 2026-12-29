//! No tracked file, and no file a release ships, names a machine's user through an absolute home-folder path
//! (AGENTS.md §1).
//!
//! The repository is public, and a path such as `/Users/<name>/…` or `/home/<name>/…`, which build logs,
//! simulator and emulator captures and a kit's state files print as a matter of course, names the user of
//! the machine that wrote it. Such a path is written `$HOME/…` instead.
//!
//! Git answers which files the rule reads: `git grep` searches the work tree's copy of every file git
//! tracks, so a plant in a tracked file fails before it is even staged, while a file git does not track,
//! or ignores, is no part of what the repository publishes and is not read. It searches every tracked file
//! as text (`-a`) and byte by byte (the `C` locale, whatever the machine's is): git takes a file holding a
//! NUL byte for a binary one, and in a UTF-8 locale the regular-expression engines git uses miss a path
//! behind a byte that is not UTF-8, which a binary's lines hold. macOS's reads a line only up to its first
//! such byte, and glibc's, on Linux, misses a path right behind one. A device log with one stray NUL, or a
//! binary built with its build folder inside it, would otherwise publish the name unread.
//!
//! A home-folder path is `/Users/` or `/home/` followed by an account name, which starts with a letter, a
//! digit or `_` as every account name does; in any case, because the Mac's disk folds case, so
//! `/users/<name>` opens the same folder. The folder must begin a path: what comes before it cannot
//! continue one, so `file:///Users/<name>` and `"/home/<name>"` are home folders while `src/home/<name>/`,
//! `~/home/<name>` and `${HOME}/home/<name>` are folders inside another path. A path the tools that write
//! captures print in another spelling is one too: through macOS's firmlink
//! (`/System/Volumes/Data/Users/<name>`), under `/var/home` or `/usr/home`, where Fedora's atomic desktops
//! and FreeBSD keep home folders, glued to a compiler's option in front of any of those (`-L/home/<name>`,
//! `-I/var/home/<name>`, `-isystem`), and with JSON's escaped slashes (`\/Users\/<name>`), which Apple's
//! JSON writers use, escaped again or not (`\\/Users\\/<name>`, as JSON inside JSON or a debug print of
//! it writes them). `/Users/Shared` is no one's home folder but the folder macOS gives every user, so it
//! passes. A placeholder names nobody and passes too: `/Users/<name>/`, `/Users/…`, `/home/.cargo`.
//! Neither this file nor its tests may hold a real one, so the tests build theirs.
//!
//! A release's files are tracked by nothing, and nobody can take them back from the apps that hold them, so
//! `tools/release.sh` asks `cargo xtask home-paths` about them before it tags. That is the same search, of the
//! files git is pointed at rather than those it tracks, and of what an archive packs, since a packed file's
//! bytes say nothing of what it holds. A compiled library adds one thing the pattern cannot see: a program's
//! strings may stand end to end, so a path right behind another string does not begin where the pattern can
//! tell. What it can hold is a path of the machine that built it, which is the one that stages it, so that
//! machine's home folder is searched for by its name as well, wherever it stands.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::process::{Command, ExitCode};

/// The slash after a folder's name, plain or escaped as JSON writes it (`\/`), however often the escape is
/// escaped again, as JSON inside JSON or a debug print of it writes it (`\\/`), as an extended expression.
macro_rules! slash {
    () => {
        "\\\\*/"
    };
}

/// The pattern `git grep` matches, case-insensitively, as one POSIX extended expression: its groups in
/// order, each optional one apart, since an option glues to whichever path it takes.
const HOME_FOLDER: &str = concat!(
    // Where a path begins: the start of a line, or a character that cannot continue a path. A letter, a
    // digit, `.`, `_` and `-` continue a relative one, `~` the home folder, and `)` or `}` an expansion
    // such as `$(HOME)` or `${HOME}`, so what follows any of them lies inside another folder.
    "(^|[^a-z0-9._~)}-])",
    // A compiler's option glued to the path, optional: `-L`, `-I`, `-isystem`.
    "(-[a-z]+)?",
    // A folder above the home folders, optional: macOS's firmlink, and `/var` and `/usr`.
    "(/system/volumes/data|/var|/usr)?",
    // The home folders, the slash after each, then the first character of an account name. Under `home` any
    // name. Under `Users` any name but `Shared`, spelt out letter by letter, since an extended expression has
    // no look-ahead.
    "/(home",
    slash!(),
    "[a-z0-9_]|users",
    slash!(),
    "([a-rt-z0-9_]|s($|[^h])|sh($|[^a])|sha($|[^r])|shar($|[^e])|share($|[^d])|shared[a-z0-9._-]))",
);

/// What every line the pattern matches holds, in any case. `git grep` finds a fixed string without the
/// regular-expression engine and runs the pattern only on the lines holding one, which reads the whole
/// tree many times faster than the pattern alone; a spelling of the pattern that held neither would fail
/// the tracked-file test, which expects each of its lines named.
const FOLDERS: [&str; 2] = ["/home", "/users"];

/// What a line holding a home-folder path is told, after its file and line number. The path itself is not
/// repeated: the gate's output would publish it again.
const MESSAGE: &str =
    "an absolute home-folder path names the user of the machine that wrote it, and the repository is public: write the home folder as `$HOME`";

/// The `git grep` the check runs, as its arguments: the fixed strings first, then the pattern.
fn grep_args() -> [&'static str; 17] {
    let [first, second] = FOLDERS;
    ["grep", "-z", "-n", "-a", "-i", "-E", "--no-color", "--no-column", "(", "-e", first, "-e", second, ")", "--and", "-e", HOME_FOLDER]
}

/// The git the check runs over the checkout at `root`, which its tests run in the same way. `LC_ALL`
/// outranks every other locale variable the machine sets, and with `C` gettext prints git's own words in an
/// error the same on every machine too.
fn grep_command(root: &Path) -> std::process::Command {
    let mut git = crate::git::command(root);
    git.env("LC_ALL", "C");
    git
}

/// Run the check over the tracked files of the checkout at `root`. Outside a git checkout nothing is
/// tracked, so there is nothing to report; inside one, a git that cannot answer is an error, never an
/// empty answer, or the check would pass files nobody read.
pub(crate) fn check(root: &Path) -> Result<Vec<String>, String> {
    if !crate::git::is_checkout(root) {
        return Ok(Vec::new());
    }
    grepped(root, &grep_args(), &grep_args().join(" ")).map(|printed| found(&printed))
}

/// What the `git grep` of `args`, which a failure names as `shown`, prints in `root`. It exits 0 when a line
/// matches and 1 when none does. A file it could not read is named on its error output, whichever of the two it
/// exits with, and then the answer leaves that file unread.
fn grepped(root: &Path, args: &[&str], shown: &str) -> Result<Vec<u8>, String> {
    let answered = |output: &std::process::Output| matches!(output.status.code(), Some(0 | 1)) && output.stderr.is_empty();
    crate::git::run_judged(grep_command(root), args, shown, answered)
}

/// One error per matching line of what `git grep -z -n` printed.
fn found(printed: &[u8]) -> Vec<String> {
    records(printed).iter().map(|(path, line, _)| format!("{path}:{line}: {MESSAGE}")).collect()
}

/// What `git grep -z -n` printed: each record is the path, a NUL, the line number, a NUL and the line, or with
/// `-o` one match on it, up to its newline. The path holds no NUL and the number no newline, so each is read up
/// to its own separator, and the line, which `-a` may hand over holding NUL bytes, up to the newline that ends
/// the record.
fn records(printed: &[u8]) -> Vec<(String, String, &[u8])> {
    let mut records = Vec::new();
    let mut rest = printed;
    while let Some((path, after_path)) = split_at_byte(rest, 0)
        && let Some((line, after_line)) = split_at_byte(after_path, 0)
    {
        let (text, next) = split_at_byte(after_line, b'\n').unwrap_or((after_line, &[]));
        records.push((String::from_utf8_lossy(path).into_owned(), String::from_utf8_lossy(line).into_owned(), text));
        rest = next;
    }
    records
}

/// The bytes before the first `separator` and those after it, or nothing when it does not occur.
fn split_at_byte(bytes: &[u8], separator: u8) -> Option<(&[u8], &[u8])> {
    let at = bytes.iter().position(|byte| *byte == separator)?;
    Some((bytes.get(..at)?, bytes.get(at.checked_add(1)?..)?))
}

/// How every archive a release ships begins: an AAR, the jar inside it and the XCFramework's zip.
const ZIP: [u8; 4] = *b"PK\x03\x04";

/// `cargo xtask home-paths <jar> <folder> <name>…`: what [`shipped`] finds in the files a release staged in
/// `folder`, on the machine that built them.
pub(crate) fn run_shipped(jar: &str, folder: &str, names: &[&str]) -> ExitCode {
    const COMMAND: &str = "home-paths";
    let found = std::env::home_dir().ok_or("this machine names no home folder".to_string()).and_then(|home| shipped(jar, Path::new(folder), names, &home));
    match found {
        Ok((read, found)) if found.is_empty() => {
            crate::report::print_lines(Ok(vec![format!("{COMMAND}: none in the {read} files read, those inside archives among them")]), COMMAND)
        }
        Ok((_, found)) => {
            for line in found {
                println!("{COMMAND}: {line}");
            }
            ExitCode::from(1)
        }
        Err(failure) => crate::report::failed(COMMAND, failure),
    }
}

/// How many files were read, and a line for each that holds an absolute home-folder path, naming the file and
/// how many paths it holds and never one of them: of each of `names`, a file or a folder inside `folder`, and
/// of everything the archives among them pack, archives inside those too, which `jar`, the JDK's own, unpacks.
/// Nor does a failure name one: a release is staged inside the home folder, so what fails there is named from
/// `$HOME`.
fn shipped(jar: &str, folder: &Path, names: &[&str], home: &Path) -> Result<(usize, Vec<String>), String> {
    let home = spellings(home)?;
    let read = || {
        let folder = std::fs::canonicalize(folder).map_err(|error| format!("{}: {error}", folder.display()))?;
        let unpacked = crate::scratch::create("home-paths")?;
        let read = read_through(Path::new(jar), folder, names, &home, &unpacked);
        let _ = std::fs::remove_dir_all(&unpacked);
        read
    };
    read().map_err(|failure| home.iter().fold(failure, |said, spelling| said.replace(spelling, "$HOME")))
}

fn read_through(jar: &Path, folder: PathBuf, names: &[&str], home: &[String], unpacked: &Path) -> Result<(usize, Vec<String>), String> {
    let (mut read, mut found) = (0_usize, Vec::new());
    let mut pending = vec![(folder, names, String::new())];
    while let Some((folder, names, inside)) = pending.pop() {
        for (file, paths) in counted(&folder, names, home)? {
            found.push(format!("{paths} absolute home-folder path{} in {file}{inside}", if paths == 1 { "" } else { "s" }));
        }
        for file in files_of(&folder, names)? {
            read = read.saturating_add(1);
            let path = folder.join(&file);
            if begins_as_a_zip(&path).map_err(|error| format!("{}{inside}: {error}", file.display()))? {
                let contents = unpacked.join(read.to_string());
                std::fs::create_dir(&contents).map_err(|error| format!("{}: {error}", contents.display()))?;
                crate::aar_native_libraries::printed_by(Command::new(jar).args(["--extract", "--file"]).arg(&path).current_dir(&contents))?;
                pending.push((contents, &[], format!(" in {}{inside}", file.display())));
            }
        }
    }
    found.sort();
    Ok((read, found))
}

/// The files each of `names` is or holds, as paths inside `folder`, or, as for an archive's contents, every file
/// of `folder` when none is named. A name that holds no file is refused, so the search never passes having read
/// nothing of it.
fn files_of(folder: &Path, names: &[&str]) -> Result<Vec<PathBuf>, String> {
    if names.is_empty() {
        return crate::bindings::files_under(folder);
    }
    let mut files = Vec::new();
    for name in names {
        let path = folder.join(name);
        if path.is_file() {
            files.push(PathBuf::from(name));
            continue;
        }
        let held = crate::bindings::files_under(&path)?;
        if held.is_empty() {
            return Err(format!("{name} holds no file to read"));
        }
        files.extend(held.iter().map(|file| Path::new(name).join(file)));
    }
    Ok(files)
}

fn begins_as_a_zip(file: &Path) -> std::io::Result<bool> {
    use std::io::Read;
    let mut start = Vec::new();
    std::fs::File::open(file)?.take(ZIP.len() as u64).read_to_end(&mut start)?;
    Ok(start == ZIP)
}

/// How many paths each file of `folder` holds, of those `names` name or of all, by what `git grep` finds of the
/// pattern and of the `home` folder's spellings, in files it need not track. `-o` has it print each match and not
/// the line, of which a library may hold one a megabyte long; on a line that holds a path it prints the lone
/// [`FOLDERS`] there too, as the source `src/home/x.rs` has one, which are no path of their own.
fn counted(folder: &Path, names: &[&str], home: &[String]) -> Result<BTreeMap<String, usize>, String> {
    let home: Vec<String> = home.iter().map(|spelling| expression(spelling)).collect();
    let mut args = vec!["grep", "--no-index", "-o"];
    args.extend(grep_args().iter().skip(1));
    args.extend(home.iter().flat_map(|spelling| ["--or", "-e", spelling]));
    args.push("--");
    args.extend(names);
    let mut counted = BTreeMap::new();
    for (file, _, matched) in records(&grepped(folder, &args, "grep --no-index")?) {
        if !FOLDERS.iter().any(|folder| matched.eq_ignore_ascii_case(folder.as_bytes())) {
            let paths: &mut usize = counted.entry(file).or_default();
            *paths = paths.saturating_add(1);
        }
    }
    Ok(counted)
}

/// `home` as it is given and as the system resolves it, since a build may write either, the longer first: one may
/// stand inside the other.
fn spellings(home: &Path) -> Result<Vec<String>, String> {
    let mut spellings = vec![home.to_path_buf()];
    spellings.extend(std::fs::canonicalize(home).ok().filter(|resolved| resolved != home));
    let named = |spelling: &PathBuf| spelling.to_str().filter(|_| spelling.file_name().is_some()).map(str::to_string);
    let mut spellings: Vec<String> =
        spellings.iter().map(named).collect::<Option<_>>().ok_or("this machine's home folder has no name to search for".to_string())?;
    spellings.sort_by_key(|spelling| std::cmp::Reverse(spelling.len()));
    Ok(spellings)
}

/// The extended expression that matches the path `name`, with each slash as [`slash`] has it, and no other path.
fn expression(name: &str) -> String {
    let matched = |character: char| match character {
        '/' => slash!().to_string(),
        special if r".[\()*+?{|^$".contains(special) => format!("\\{special}"),
        plain => plain.to_string(),
    };
    name.chars().map(matched).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::scratch::Scratch;

    /// A home-folder path, built here so that this file, which git tracks, holds none itself.
    fn home(folder: &str, rest: &str) -> String {
        format!("/{folder}/{rest}")
    }

    /// A scratch checkout holding `tracked`, each file added to git's index, and `.gitignore`.
    fn checkout(tag: &str, tracked: &[(&str, &[u8])], ignore: &str) -> Scratch {
        let scratch = Scratch::new(tag);
        crate::git::output(&scratch.0, &["init", "-q"]).unwrap();
        scratch.write(".gitignore", ignore);
        crate::git::output(&scratch.0, &["add", ".gitignore"]).unwrap();
        for (path, bytes) in tracked {
            scratch.write(path, bytes);
            crate::git::output(&scratch.0, &["add", "--", path]).unwrap();
        }
        scratch
    }

    fn error(path: &str, line: usize) -> String {
        format!("{path}:{line}: {MESSAGE}")
    }

    /// Every `Users` account name a prefix of `Shared` leaves: each prefix ending the line or followed by
    /// another letter, and the whole word followed by one, so each step of the spelt-out exemption is held.
    fn names_beside_shared() -> Vec<String> {
        let word = "Shared";
        let prefixes = (1..word.len()).map(|end| word.chars().take(end).collect::<String>());
        let mut names: Vec<String> = prefixes.flat_map(|prefix| [format!("{prefix}x/"), prefix]).collect();
        names.push(format!("{word}x/"));
        names.push("SHARED_old".to_string());
        names
    }

    /// Every spelling a capture or a person writes is named by its file and line: at a line's start, after
    /// a space, an `=`, a quote, a backtick, an opening bracket or brace or a URL's `file://`, the folder
    /// alone and with a path below it, in every case, an account name starting with a digit or `_`, glued
    /// to a compiler's option, through macOS's firmlink, under `/var` and `/usr`, each of those three behind
    /// a glued option, with JSON's escaped slashes, escaped again or not, every account name beside
    /// `Shared`, and in a file git takes for binary, whatever its attributes say, behind a byte that is not
    /// UTF-8 too: right before the path, where a binary plist writes a long string's length, and earlier on
    /// its line; and whatever the checkout's configuration sets for how `git grep` matches and prints.
    #[test]
    fn a_home_folder_path_in_a_tracked_file_is_named_by_its_file_and_line() {
        let mut lines = vec![
            home("Users", "x/notes.md"),
            format!("HOME = {}", home("home", "x")),
            format!("git = \"file://{}\"", home("Users", "x/dev/effectcraft")),
            format!("`{}` and '{}'", home("users", "x/"), home("HOME", "X/a")),
            format!("SIMULATOR_HOST_HOME = {}", home("USERS", "Alice")),
            format!("({})", home("home", "_build/x")),
            format!("{{{}}}", home("home", "x/")),
            format!("cd {}", home("Home", "1x/")),
            format!("cc -L{} -I{}", home("home", "x/lib"), home("home", "x/include")),
            format!("-isystem{}", home("Users", "x/include")),
            format!("/System/Volumes/Data{}", home("Users", "x/dev")),
            format!("/var{}", home("home", "x")),
            format!("/usr{}", home("HOME", "x")),
            format!("-F/System/Volumes/Data{}", home("Users", "x/Frameworks")),
            format!("cc -L/var{}", home("home", "x/lib")),
            format!("-I/usr{}", home("home", "x/include")),
            format!("\"dataPath\" : \"\\/{}\\/x\\/Library\"", "Users"),
            format!("\"\\/{}\\/x\"", "home"),
            format!(r#"left: "{{\"path\":\"\\/{}\\/x\"}}""#, "Users"),
            format!(r"\\\/{}\\\/x", "home"),
            format!("{} and {}", home("Users", "Shared/"), home("Users", "Sharedx/")),
            home("home", "Shared/"),
            home("Users", "_x/"),
            home("users", "9x/"),
        ];
        lines.extend(names_beside_shared().iter().map(|name| home("Users", name)));
        let text = lines.join("\n") + "\n";
        let mut binary = b"\x89PNG\0".to_vec();
        binary.extend_from_slice(format!("\n{}\0\n", home("Users", "x/build")).as_bytes());
        binary.extend_from_slice(b"\x96");
        binary.extend_from_slice(format!("{}\0\n", home("Users", "x/build/x.o")).as_bytes());
        binary.extend_from_slice(b"\xff\xfe\0abc ");
        binary.extend_from_slice(format!("{}\n", home("home", "x/lib")).as_bytes());
        let scratch = checkout(
            "home-tracked",
            &[("plan/evidence/v1/capture/report.txt", text.as_bytes()), ("android/build.bin", &binary), ("docs/plain.md", b"nothing here\n")],
            "",
        );
        scratch.write(".gitattributes", "*.bin binary\n");
        // Configuration that would change what `git grep` prints, as a machine's own may set it.
        for (key, value) in [("grep.column", "true"), ("color.grep", "always"), ("grep.patternType", "fixed")] {
            crate::git::output(&scratch.0, &["config", key, value]).unwrap();
        }
        let errors = check(&scratch.0).unwrap();
        let binary_lines = (2..=4).map(|line| error("android/build.bin", line));
        let expected: Vec<String> = binary_lines.chain((1..=lines.len()).map(|line| error("plan/evidence/v1/capture/report.txt", line))).collect();
        assert_eq!(errors, expected);
    }

    /// The machine's locale changes nothing the check finds: the test above runs again in a child under a
    /// UTF-8 locale, set the way that outranks every other locale variable, where a regular-expression
    /// engine reading the machine's locale stops at the binary file's bytes that are not UTF-8.
    #[test]
    fn the_locale_changes_nothing_the_check_finds() {
        craftbridge_process::rerun(
            "home::tests::child_names_every_home_folder_path_under_a_utf8_locale",
            &[("LC_ALL", std::ffi::OsStr::new("C.UTF-8"))],
            "under a UTF-8 locale, the check did not name every home-folder path",
        )
        .unwrap();
    }

    #[test]
    #[ignore = "run by `the_locale_changes_nothing_the_check_finds`, under a UTF-8 locale"]
    fn child_names_every_home_folder_path_under_a_utf8_locale() {
        a_home_folder_path_in_a_tracked_file_is_named_by_its_file_and_line();
    }

    /// What names nobody passes: the home folder written `$HOME` or `~`, a folder inside it or inside an
    /// expansion (`~/home/x`, `${HOME}/home/x`, `$(HOME)/Users/x`, `{root}/home/x`), a placeholder for the
    /// name, a dot-named folder, macOS's `Shared` folder in any case and spelling, a `home` folder inside a
    /// relative path or a URL, an option-like folder inside one, and the folder's name alone. So do a file
    /// git does not track and one it ignores, and a tracked file whose plant left the work tree.
    #[test]
    fn a_path_that_names_nobody_and_a_file_git_does_not_track_pass() {
        let legal = [
            "$HOME/Library/Developer/CoreSimulator".to_string(),
            "~/dev/artcraft-dev".to_string(),
            format!("~{} and ~{}", home("home", "x/"), home("Users", "x/")),
            format!("${{HOME}}{}", home("home", "x/")),
            format!("$(HOME){}", home("Users", "x/")),
            format!("{{root}}{}", home("home", "x/")),
            home("Users", "<name>/"),
            format!("-L{}", home("home", "<name>/lib")),
            home("Users", "…"),
            home("home", ".cargo/git/checkouts"),
            home("Users", "Shared/Caches"),
            home("Users", "Shared"),
            home("USERS", "SHARED/x"),
            format!("{}\r", home("users", "shared")),
            format!("\\/{}\\/Shared\\/", "Users"),
            format!(r"\\/{}\\/Shared\\/", "Users"),
            format!("/System/Volumes/Data{}", home("Users", "Shared/")),
            format!("-F/System/Volumes/Data{}", home("Users", "Shared/Frameworks")),
            "crates/engine/src/home/templates.rs".to_string(),
            format!("src{}", home("home", "x/y.rs")),
            format!("craftbridge-core{}", home("home", "x/")),
            format!("x-I{}", home("Users", "y/")),
            format!("https://github.com{}", home("users", "x/projects/9")),
            format!("SRC{}", home("HOME", "X/")),
            home("Users", ""),
            format!("{} x", home("home", "")),
        ];
        let scratch = checkout(
            "home-legal",
            &[("docs/legal.md", (legal.join("\n") + "\n").as_bytes()), ("docs/removed.md", home("Users", "x/\n").as_bytes())],
            "ignored/\n",
        );
        scratch.write("docs/removed.md", "gone\n");
        scratch.write("docs/untracked.md", home("Users", "x/notes\n"));
        scratch.write("ignored/kept.md", home("home", "x/notes\n"));
        assert_eq!(check(&scratch.0).unwrap(), Vec::<String>::new());
    }

    /// Outside a checkout no file is tracked, so nothing is read; a checkout git cannot read is an error in
    /// git's own words, never a pass.
    #[test]
    fn a_tree_git_does_not_hold_passes_and_a_checkout_git_cannot_read_fails() {
        let plain = Scratch::new("home-plain");
        plain.write("notes.md", home("Users", "x/\n"));
        assert_eq!(check(&plain.0).unwrap(), Vec::<String>::new());
        let broken = Scratch::new("home-broken");
        broken.write(".git", "gitdir: does-not-exist\n");
        let failure = check(&broken.0).unwrap_err();
        assert_eq!(failure, crate::git::said(grep_command(&broken.0), &grep_args()));
    }

    /// A tracked file git cannot open is an error in git's words, never a pass: `git grep` names it on its
    /// error output and exits 1 when nothing else matches, as it does when nothing matches at all, and 0
    /// when another file does. A user the file system lets read every file, as root is, reads it and has
    /// the line named instead.
    #[test]
    fn a_tracked_file_git_cannot_open_fails() {
        use std::os::unix::fs::PermissionsExt;
        let (locked_text, open_text) = (home("Users", "x/\n"), home("home", "x/\n"));
        for (tag, others) in [("home-unreadable", &[][..]), ("home-unreadable-beside", &[("docs/open.md", open_text.as_str())][..])] {
            let mut tracked: Vec<(&str, &[u8])> = vec![("docs/locked.md", locked_text.as_bytes())];
            tracked.extend(others.iter().map(|(path, text)| (*path, text.as_bytes())));
            let scratch = checkout(tag, &tracked, "");
            let locked = scratch.0.join("docs/locked.md");
            std::fs::set_permissions(&locked, std::fs::Permissions::from_mode(0o000)).unwrap();
            let outcome = check(&scratch.0);
            let said = outcome.is_err().then(|| crate::git::said(grep_command(&scratch.0), &grep_args()));
            std::fs::set_permissions(&locked, std::fs::Permissions::from_mode(0o644)).unwrap();
            match outcome {
                Err(failure) => assert_eq!(Some(failure), said, "{tag}"),
                Ok(errors) => {
                    let mut expected = vec![error("docs/locked.md", 1)];
                    expected.extend(others.iter().map(|(path, _)| error(path, 1)));
                    assert_eq!(errors, expected, "{tag}");
                }
            }
        }
    }

    /// A folder a release's files stand in, which `packs` fills, and a stand-in for the JDK's `jar`, which unpacks an
    /// archive [`packed`] names into the folder it is started in: a machine that runs these tests may hold no JDK.
    fn staged(tag: &str) -> (Scratch, String) {
        let scratch = Scratch::new(tag);
        let packs = scratch.0.join("packs");
        let jar = scratch.program("jar", format!("#!/bin/sh\n[ \"$1 $2\" = '--extract --file' ] && cp -R {packs:?}/\"$(tail -c +5 \"$3\")\"/. .\n"));
        (scratch, jar.to_str().unwrap().to_string())
    }

    /// The bytes of an archive that packs the folder `packs/<name>`.
    fn packed(name: &str) -> Vec<u8> {
        [&ZIP[..], name.as_bytes()].concat()
    }

    /// Every file a release stages is read and counted, and each that holds a home-folder path is named with how many
    /// it holds, as it stands or inside an archive, one inside another too: what follows a path on its line, a NUL
    /// between two of them or one behind a glued option hides none, and a source under `src/home/` on the same line is
    /// none. The words hold no path. Nothing but the files named is read.
    #[test]
    fn a_home_folder_path_in_a_staged_file_is_counted_by_its_file_inside_archives_too() {
        let (scratch, jar) = staged("home-staged");
        let library = format!("\0src{}\0{}\0-L{} ", home("home", "learn.rs"), home("Users", "x/.cargo/a.rs"), home("home", "x/lib"));
        scratch.write("release/assets/tool", library.repeat(2));
        scratch.write("release/assets/plain", "/cargo/registry/src/index/bytes-1.12.2/src/bytes.rs\0/rustup/toolchains\0");
        scratch.write("release/assets/library.aar", packed("aar"));
        scratch.write("packs/aar/jni/library.so", home("USERS", "x/.rustup/b.rs"));
        scratch.write("packs/aar/classes.jar", packed("jar"));
        scratch.write("packs/jar/some/Kept.class", home("Users", "x/c.kt"));
        scratch.write("packs/jar/some/Plain.class", "nothing");
        scratch.write("release/notes.md", "none");
        scratch.write("release/tmp/left", home("Users", "x/left"));
        let elsewhere = Path::new("/srv/homes/me");
        let (read, found) = shipped(&jar, &scratch.0.join("release"), &["assets", "notes.md"], elsewhere).unwrap();
        assert_eq!(read, 8);
        assert_eq!(
            found,
            [
                "1 absolute home-folder path in jni/library.so in assets/library.aar",
                "1 absolute home-folder path in some/Kept.class in classes.jar in assets/library.aar",
                "4 absolute home-folder paths in assets/tool",
            ]
        );
        assert_eq!(shipped(&jar, &scratch.0.join("release"), &["assets/plain", "notes.md"], elsewhere).unwrap(), (2, Vec::new()));
    }

    /// The home folder of the machine that builds is found wherever it stands, outside the usual places and right
    /// behind another string, where a path has no beginning the pattern knows; by both names of one reached through a
    /// link; with JSON's escaped slashes, escaped again or not; and by its own characters alone.
    #[test]
    fn the_home_folder_of_the_machine_is_found_by_its_name_wherever_it_stands() {
        let (scratch, jar) = staged("home-elsewhere");
        let real = scratch.0.canonicalize().unwrap().join("kept");
        std::fs::create_dir(&real).unwrap();
        let link = real.with_file_name("me");
        std::os::unix::fs::symlink(&real, &link).unwrap();
        // One that stands nowhere, since the temporary folder may stand where the pattern finds every path.
        let elsewhere = Path::new("/srv/my homes/a.b+c");
        let others = ["aXb+c", "a.bbc"].map(|name| elsewhere.with_file_name(name));
        for (home, written, holds) in [(elsewhere, elsewhere, 1), (elsewhere, &others[0], 0), (elsewhere, &others[1], 0), (&link, &link, 1), (&link, &real, 1)]
        {
            for slash in ["/", r"\/", r"\\/"] {
                let written = format!("a string{}/x.rs", written.display()).replace('/', slash);
                scratch.write("release/tool", &written);
                let (_, found) = shipped(&jar, &scratch.0.join("release"), &["tool"], home).unwrap();
                let expected: Vec<String> = (0..holds).map(|_| "1 absolute home-folder path in tool".to_string()).collect();
                assert_eq!(found, expected, "{written}");
            }
        }
    }

    /// A failure repeats the home folder's path no more than a finding does, though a release is staged inside it: a
    /// file git cannot open, a name that is not there and an archive the JDK's tool cannot unpack are each named without
    /// it, whichever of its names a home folder reached through a link is given by, one of which may hold the other, as
    /// macOS's `/private/var` holds `/var`. A user the file system lets read every file, as root is, reads the first.
    #[test]
    fn a_failed_search_names_no_home_folder() {
        use std::os::unix::fs::PermissionsExt;
        let (scratch, _) = staged("home-failed");
        let real = scratch.0.canonicalize().unwrap();
        let link = real.join("me");
        std::os::unix::fs::symlink(&real, &link).unwrap();
        scratch.write("release/locked", "nothing");
        scratch.write("release/broken.aar", packed("not-there"));
        let locked = real.join("release/locked");
        std::fs::set_permissions(&locked, std::fs::Permissions::from_mode(0o000)).unwrap();
        let readable = std::fs::read(&locked).is_ok();
        for home in [&real, &link, &scratch.0] {
            for (name, says) in [("locked", "`git grep --no-index` failed: "), ("gone", "$HOME/release/gone: "), ("broken.aar", "$HOME/jar exited with ")] {
                match shipped(home.join("jar").to_str().unwrap(), &home.join("release"), &[name], home) {
                    Err(failure) => assert!(failure.starts_with(says) && !failure.contains(real.to_str().unwrap()), "{failure}"),
                    Ok(_) => assert!(name == "locked" && readable, "{name} was read"),
                }
            }
        }
        std::fs::set_permissions(&locked, std::fs::Permissions::from_mode(0o644)).unwrap();
    }

    /// The check passes nothing it did not read: a name that is not there or holds no file, an archive that cannot be
    /// unpacked, and a machine whose home folder is none are each refused.
    #[test]
    fn a_release_that_cannot_be_read_whole_is_refused() {
        let (scratch, jar) = staged("home-unread");
        scratch.mkdir("release/empty");
        scratch.write("release/broken.aar", packed("not-there"));
        let me = Path::new("/srv/homes/me");
        let refused = |names: &[&str], home: &Path| shipped(&jar, &scratch.0.join("release"), names, home).unwrap_err();
        assert_eq!(refused(&["empty"], me), "empty holds no file to read");
        assert!(refused(&["gone"], me).contains("release/gone: "), "{}", refused(&["gone"], me));
        assert!(refused(&["broken.aar"], me).starts_with(&format!("{jar} exited with ")), "{}", refused(&["broken.aar"], me));
        assert_eq!(refused(&["broken.aar"], Path::new("/")), "this machine's home folder has no name to search for");
    }

    /// The parser reads each record to its own separators, so a path with a newline in it and a line with
    /// NUL bytes in it are named as git printed them.
    #[test]
    fn each_record_is_read_to_its_own_separators() {
        assert_eq!(found(b"a\nb.txt\x003\x00x\x00y\nc.md\x0012\x00z\n"), [error("a\nb.txt", 3), error("c.md", 12)]);
        assert_eq!(found(b""), Vec::<String>::new());
        assert_eq!(found(b"d.md\x001\x00no newline at the end"), [error("d.md", 1)]);
        assert_eq!(
            error("e.md", 7),
            "e.md:7: an absolute home-folder path names the user of the machine that wrote it, and the repository is public: write the home folder as `$HOME`",
            "the words a contributor reads"
        );
    }

    #[test]
    fn the_check_reads_the_repository_and_finds_nothing() {
        let errors = check(&crate::repo_root()).unwrap();
        assert!(errors.is_empty(), "{errors:?}");
    }
}
