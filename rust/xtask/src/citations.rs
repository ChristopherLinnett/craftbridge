//! EffectCraft, FilmCraft and the Craft libraries are cited by file and item, never by line (AGENTS.md §7).
//!
//! Every update of the pin moves the lines of their files, so a line written in a comment, a guide or the
//! plan soon names other code than it says, with nothing to show it. `tools/adaptations.toml` alone gives
//! lines, since the update reads them there and says where each lies now, and every other place names the file
//! and the item, which stay true until the item itself goes. Two kinds of file keep the lines they hold, each
//! true of the revision it names: the record the update writes from that list, and the plan's evidence.
//!
//! The rule reads every text file the repository holds as prose, whatever its language, since a citation is
//! prose in all of them. The lines of a paragraph are read as one, without the marks a comment starts its
//! lines with, so a citation wrapped over two lines is read whole. A citation is a file's path with a line
//! number beside it, however it is written: `<path>:12`, `<path>#L12`, `<path>, lines 12-14`,
//! `lines 12-14 of <path>`, or a `:12` on its own that goes on from the path before it.
//!
//! Which files are upstream's is read from the checkouts Cargo builds the pin from. A path is one of theirs
//! when it is the whole path or the end of the path of a file they hold, as `batch.rs` and `cmd/batch.rs` are,
//! or when it lies under `crates/` or `apps/`, where the Craft repositories keep their code and CraftBridge
//! keeps none, so a file upstream has since moved is found too. A path that leads to a CraftBridge file, from
//! the repository's root or from a folder above the file that names it, is CraftBridge's own and passes,
//! unless the words before it name the Craft repository it is read in.

use crate::layers::{CRAFT_APPS, CRAFT_LIBRARY_REPOSITORY};
use std::collections::{BTreeSet, HashSet};
use std::path::{Path, PathBuf};

/// The files that give upstream lines: the list the update reads them in, and the record it writes.
const GIVE_LINES: [&str; 2] = [crate::adaptations::LIST, crate::update::RECORD];

/// The folders at the root of a Craft repository that hold its code. CraftBridge has neither.
const CODE_FOLDERS: [&str; 2] = ["crates", "apps"];

/// What may stand between a path and the line number beside it, a colon aside.
const BETWEEN: [char; 11] = [' ', ',', ';', '`', '*', '\'', '"', '(', ')', '[', ']'];

/// What the line of a citation is told, after its file, its line and the path it cites.
const MESSAGE: &str = "is a file of the pinned upstream cited by line, and an update of the pin moves its lines: name the file and the item in it (a function, type, constant or command). Only `tools/adaptations.toml` gives lines, where the update checks them; a file of CraftBridge's own is named by its path from the repository's root";

/// Run the check over every text file the repository at `root` holds.
pub(crate) fn check(root: &Path) -> Result<Vec<String>, String> {
    errors_in(root, &upstream_files(&root.join("rust"))?)
}

/// The Craft repositories whose files the pin builds, as the layer table names them.
fn repositories() -> impl Iterator<Item = &'static str> {
    CRAFT_APPS.iter().map(|app| app.repository).chain([CRAFT_LIBRARY_REPOSITORY])
}

/// Every file of the pinned Craft repositories, as each lists it. A repository none of the packages comes
/// from is an error, or the check would pass the citations of files nobody listed.
fn upstream_files(rust_dir: &Path) -> Result<Vec<String>, String> {
    let packages = crate::meta::read(rust_dir, crate::meta::Graph::Resolved)?;
    let mut checkouts: BTreeSet<PathBuf> = BTreeSet::new();
    for repository in repositories() {
        let from_it = packages.iter().filter(|package| package.source.as_deref().is_some_and(|source| crate::layers::from_repository(source, repository)));
        let found: Vec<PathBuf> = from_it
            .filter_map(|package| Path::new(&package.manifest_path).ancestors().find(|folder| crate::git::is_checkout(folder)))
            .map(Path::to_path_buf)
            .collect();
        if found.is_empty() {
            return Err(format!("cargo metadata names no checkout of {repository}, so which files are its own cannot be read"));
        }
        checkouts.extend(found);
    }
    let mut files = Vec::new();
    for checkout in checkouts {
        files.extend(crate::git::listed(&checkout, &["ls-files", "-z"])?);
    }
    Ok(files)
}

/// One error per citation by line in the text files the repository at `root` holds, `upstream` being the
/// files of the pinned Craft repositories.
fn errors_in(root: &Path, upstream: &[String]) -> Result<Vec<String>, String> {
    let own = crate::hygiene::repository_files(root)?;
    let files = Files::new(&own, upstream);
    let mut errors = Vec::new();
    for file in own.iter().filter(|file| !GIVE_LINES.contains(&file.as_str()) && !file.starts_with(crate::hygiene::EVIDENCE)) {
        let bytes = std::fs::read(root.join(file)).map_err(|error| format!("{file}: {error}"))?;
        // Every text file here is UTF-8 (the `hygiene` check), so what is not holds no prose.
        if let Ok(text) = std::str::from_utf8(&bytes) {
            errors.extend(files.errors(file, text));
        }
    }
    Ok(errors)
}

/// The files a path may name: CraftBridge's own, and upstream's by every end of their paths.
struct Files {
    own: HashSet<String>,
    upstream: HashSet<String>,
}

impl Files {
    fn new(own: &[String], upstream: &[String]) -> Files {
        let ends = upstream.iter().flat_map(|path| {
            let after_a_folder = path.match_indices('/').filter_map(|(at, slash)| path.get(at + slash.len()..));
            std::iter::once(path.as_str()).chain(after_a_folder).map(str::to_string)
        });
        Files { own: own.iter().cloned().collect(), upstream: ends.collect() }
    }

    /// One error per citation of an upstream file by line in the text of `file`.
    fn errors(&self, file: &str, text: &str) -> Vec<String> {
        let mut errors = Vec::new();
        for paragraph in paragraphs(text) {
            for (at, path) in self.citations(&paragraph.text, file) {
                errors.push(format!("{file}:{}: `{path}` {MESSAGE}", paragraph.line_at(at)));
            }
        }
        errors
    }

    /// Every upstream path cited by line in a paragraph of `file`, once however many lines follow it, and
    /// where in the paragraph: at the path, or at the line number that goes on from it.
    fn citations<'text>(&self, text: &'text str, file: &str) -> Vec<(usize, &'text str)> {
        let mut found = Vec::new();
        // The upstream path before, while no line of it has been read: a `:12` on its own goes on from it.
        let mut open: Option<&str> = None;
        let mut at = 0;
        for piece in text.split_inclusive(|character| !in_a_path(character)) {
            let word = piece.trim_end_matches(|character| !in_a_path(character)).trim_end_matches(['.', '/', '-']);
            let before = text.get(..at).unwrap_or_default();
            if starts_with_digit(word) && (before.ends_with("`:") || before.ends_with("(:")) {
                found.extend(open.take().map(|path| (at, path)));
            } else if let Some(owner) = self.owner(word, before, file) {
                open = None;
                if owner == Owner::Upstream {
                    if lines_follow(text.get(at + word.len()..).unwrap_or_default()) || lines_precede(before) {
                        found.push((at, word));
                    } else {
                        open = Some(word);
                    }
                }
            }
            at += piece.len();
        }
        found
    }

    /// Whose file the word names in `file`, after the text `before` it, or `None` when it names neither
    /// upstream's nor CraftBridge's.
    fn owner(&self, word: &str, before: &str, file: &str) -> Option<Owner> {
        if !names_a_file(word) {
            return None;
        }
        if repositories().any(|repository| word.contains(repository)) {
            return Some(Owner::Upstream);
        }
        let upstream = self.upstream.contains(word) || lies_in_code_folder(word);
        if upstream && before_the_repository(before).is_some() {
            return Some(Owner::Upstream);
        }
        if self.leads_to_own(word, file) {
            return Some(Owner::CraftBridge);
        }
        upstream.then_some(Owner::Upstream)
    }

    /// Does `path` lead to a CraftBridge file, from the repository's root or from a folder above `file`?
    fn leads_to_own(&self, path: &str, file: &str) -> bool {
        Path::new(file).ancestors().skip(1).any(|folder| resolved(folder, path).is_some_and(|found| self.own.contains(&found)))
    }
}

/// Whose a file is.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Owner {
    CraftBridge,
    Upstream,
}

/// Does `path` pass through one of the folders the Craft repositories keep their code in?
fn lies_in_code_folder(path: &str) -> bool {
    path.rsplit('/').skip(1).any(|folder| CODE_FOLDERS.contains(&folder))
}

/// `path` as read from `folder`, its `.` and `..` followed, or `None` when it leaves the repository.
fn resolved(folder: &Path, path: &str) -> Option<String> {
    let mut parts: Vec<&str> = folder.to_str()?.split('/').filter(|part| !part.is_empty()).collect();
    for part in path.split('/') {
        match part {
            "." => {}
            ".." => {
                parts.pop()?;
            }
            part => parts.push(part),
        }
    }
    Some(parts.join("/"))
}

/// Lines that follow one another with no blank one between them, joined by a space.
#[derive(Default)]
struct Paragraph {
    text: String,
    /// Where each line starts in the text, with its number in the file.
    starts: Vec<(usize, usize)>,
}

impl Paragraph {
    /// The number of the line that holds the text's byte `at`.
    fn line_at(&self, at: usize) -> usize {
        self.starts.iter().rev().find(|(start, _)| *start <= at).map_or(1, |(_, line)| *line)
    }
}

/// The paragraphs of a file's text, each line without its indent and the mark a comment starts it with.
fn paragraphs(text: &str) -> Vec<Paragraph> {
    let mut all = Vec::new();
    let mut paragraph = Paragraph::default();
    for (index, line) in text.lines().enumerate() {
        let said = without_comment_mark(line);
        if said.is_empty() {
            all.push(std::mem::take(&mut paragraph));
            continue;
        }
        if !paragraph.text.is_empty() {
            paragraph.text.push(' ');
        }
        paragraph.starts.push((paragraph.text.len(), index + 1));
        paragraph.text.push_str(said);
    }
    all.push(paragraph);
    all
}

/// A line without its indent and without the mark of a comment, or of a quote in Markdown, that starts it.
fn without_comment_mark(line: &str) -> &str {
    let line = line.trim();
    let marks = ["///", "//!", "//", "/**", "/*", "*/", "*", "#", ">", "<!--"];
    marks.iter().find_map(|mark| line.strip_prefix(mark)).unwrap_or(line).trim_start()
}

/// May this character stand in a path as the repositories spell theirs?
fn in_a_path(character: char) -> bool {
    character.is_ascii_alphanumeric() || matches!(character, '_' | '-' | '.' | '/')
}

/// Is this word a file's path: does its last part end in an extension, which starts with a letter?
fn names_a_file(word: &str) -> bool {
    let name = word.rsplit('/').next().unwrap_or_default();
    name.rsplit_once('.').is_some_and(|(_, extension)| extension.starts_with(|first: char| first.is_ascii_alphabetic()))
}

fn starts_with_digit(text: &str) -> bool {
    text.starts_with(|first: char| first.is_ascii_digit())
}

/// Does the text after a path give a line of it: `:12`, `#L12`, `, line 12`, ` (lines 12-14)`, `: lines 12`?
fn lines_follow(after: &str) -> bool {
    // Code that lists a path and a number as two strings, as a test does, says nothing of the one by the other.
    if after.starts_with("\", \"") {
        return false;
    }
    let after = after.trim_start_matches(BETWEEN);
    if after.strip_prefix([':', '#']).is_some_and(|number| starts_with_digit(number.strip_prefix('L').unwrap_or(number))) {
        return true;
    }
    let after = after.trim_start_matches(':').trim_start_matches(BETWEEN);
    let after = ["at ", "on ", "from ", "see "].iter().find_map(|word| after.strip_prefix(word)).unwrap_or(after);
    ["lines ", "line ", "Lines ", "Line ", "L"].iter().any(|word| after.strip_prefix(word).is_some_and(starts_with_digit))
}

/// Does the text before a path give a line of it: `line 12 of `, `lines 12-14 and 20 in EffectCraft's `?
fn lines_precede(before: &str) -> bool {
    let before = before_the_repository(before).unwrap_or(before).trim_end_matches(BETWEEN);
    let Some(numbers) = [" of", " in", " from"].iter().find_map(|word| before.strip_suffix(word)) else { return false };
    let mut before = numbers;
    loop {
        let shorter = before.trim_end_matches(|character: char| character.is_ascii_digit() || matches!(character, ' ' | ',' | '-' | '–'));
        let shorter = shorter.strip_suffix(" and").unwrap_or(shorter);
        if shorter.len() == before.len() {
            break;
        }
        before = shorter;
    }
    let word = before.rsplit(|character: char| !character.is_ascii_alphabetic()).next().unwrap_or_default();
    before.len() < numbers.len() && (word.eq_ignore_ascii_case("line") || word.eq_ignore_ascii_case("lines"))
}

/// The text before the Craft repository a path is said to be in, as `EffectCraft's ` or `effectcraft: ` says
/// it right before the path, or `None` when nothing there names one.
fn before_the_repository(before: &str) -> Option<&str> {
    let before = before.trim_end_matches(BETWEEN).trim_end_matches(':');
    let before = before.strip_suffix("'s").or_else(|| before.strip_suffix("’s")).unwrap_or(before);
    repositories().filter_map(|repository| repository.rsplit('/').next()).find_map(|name| {
        let (rest, last) = before.split_at_checked(before.len().checked_sub(name.len())?)?;
        last.eq_ignore_ascii_case(name).then_some(rest)
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::scratch::Scratch;

    const OWN: [&str; 5] = ["AGENTS.md", "docs/guide.md", "rust/Cargo.toml", "rust/effects/plugin/src/app.rs", "rust/effects/plugin/src/main.rs"];

    const UPSTREAM: [&str; 6] =
        ["AGENTS.md", "Cargo.toml", "apps/cli/src/main.rs", "crates/engine/src/cmd/batch.rs", "docs/brand/LICENSE-brand.txt", "xtask/src/tasks.rs"];

    fn names(paths: &[&str]) -> Vec<String> {
        paths.iter().map(|path| path.to_string()).collect()
    }

    fn files() -> Files {
        Files::new(&names(&OWN), &names(&UPSTREAM))
    }

    fn error(file: &str, line: usize, path: &str) -> String {
        format!("{file}:{line}: `{path}` {MESSAGE}")
    }

    /// The spellings of a citation by line, with `{}` where the path goes, so that this file, which the check
    /// reads, holds none itself.
    const SPELLINGS: [&str; 22] = [
        "{}:12",
        "{}:12-14, :20",
        "`{}:12`",
        "(`{}`:12)",
        "`{}` (`:12-14`)",
        "`{}`, `:12`",
        "**{}**:12",
        "{}:L12",
        "{}#L12-L14",
        "[the batch]({}#L12)",
        "{} L12",
        "{}, line 12",
        "`{}` (lines 12-14)",
        "`{}` at line 12",
        "{}: lines 12–14",
        "\"{}\", Lines 12 and 13",
        "line 12 of {}",
        "Lines 12-14 and 20 of `{}`",
        "lines 12, 13 in EffectCraft's `{}`",
        "line 12 from craft-libs: {}",
        "effectcraft: {}:12",
        "https://github.com/storytold/effectcraft/blob/main/{}#L12",
    ];

    /// Every spelling is refused, in a comment and in prose, for a path given whole, by its end or by its name
    /// alone, for one upstream no longer holds, and for one read from a checkout.
    #[test]
    fn a_line_of_an_upstream_file_is_named_in_every_spelling() {
        let paths = [
            "crates/engine/src/cmd/batch.rs",
            "cmd/batch.rs",
            "batch.rs",
            "LICENSE-brand.txt",
            "crates/gone/src/lib.rs",
            "../effectcraft/apps/cli/src/main.rs",
        ];
        for path in paths {
            for spelling in SPELLINGS {
                let text = format!("a line\n\n    /// As upstream does ({}).\n", spelling.replace("{}", path));
                let errors = files().errors("docs/guide.md", &text);
                let [one] = errors.as_slice() else { panic!("{spelling} of {path}: {errors:?}") };
                assert!(one.starts_with("docs/guide.md:3: `") && one.contains(&format!("{path}` is a file of the pinned upstream")), "{spelling}: {one}");
            }
        }
    }

    /// A citation wrapped over two lines is one, whichever mark starts the second, named at the path's line;
    /// a line number that goes on from a path further back is named at its own line, whatever stands between,
    /// and once.
    #[test]
    fn a_wrapped_citation_and_one_that_goes_on_from_a_path_are_named() {
        let batch = "crates/engine/src/cmd/batch.rs";
        for mark in ["", "/// ", "// ", "//! ", "    # ", " * ", "> "] {
            let after = format!("{mark}see `{batch}`,\n{mark}lines 12-14\n");
            assert_eq!(files().errors("docs/guide.md", &after), [error("docs/guide.md", 1, batch)], "{mark}");
            let before = format!("{mark}lines 12-14 of\n{mark}`{batch}`\n");
            assert_eq!(files().errors("docs/guide.md", &before), [error("docs/guide.md", 2, batch)], "{mark}");
        }
        let further = format!("`{batch}` reads `Session.path` first\nand its steps (`{}`, `{}`) after\n", ":12", ":20");
        assert_eq!(files().errors("docs/guide.md", &further), [error("docs/guide.md", 2, batch)]);
    }

    /// A bare name that a file beside the citing one bears is CraftBridge's own, unless the words before it
    /// name the Craft repository; from a folder that holds no such file it is upstream's.
    #[test]
    fn a_name_both_repositories_bear_is_read_from_where_it_is_cited() {
        let beside = "rust/effects/plugin/src/app.rs";
        for (path, own, elsewhere) in [("main.rs", beside, "docs/guide.md"), ("Cargo.toml", beside, "docs/guide.md")] {
            let cited = format!("(`{path}{}`)", ":12");
            assert_eq!(files().errors(own, &cited), Vec::<String>::new(), "{path}");
            assert_eq!(files().errors(elsewhere, &cited), [error(elsewhere, 1, path)], "{path}");
            for repository in ["EffectCraft's ", "effectcraft: ", "FilmCraft’s "] {
                assert_eq!(files().errors(own, &format!("{repository}{cited}")), [error(own, 1, path)], "{repository}{path}");
            }
        }
    }

    /// What passes: CraftBridge's own files by line, from the root, from beside and through `..`, right after
    /// a Craft repository's name too; a file of neither, such as a dependency's; an upstream file by its item,
    /// alone, with a count or a place's lines as the list writes them; and a line number that no path precedes,
    /// or only CraftBridge's own does, in its paragraph.
    #[test]
    fn an_own_file_by_line_and_an_upstream_one_by_item_pass() {
        let batch = "crates/engine/src/cmd/batch.rs";
        let legal = [
            format!("AGENTS.md{} and rust/Cargo.toml{}", ":12", ":12"),
            format!("EffectCraft (`rust/effects/plugin/src/app.rs{}`)", ":12"),
            format!("app.rs{} and ../../plugin/src/main.rs{}", ":12", ":12"),
            format!("device/queue.rs{} in wgpu-core, `user/src/lib.rs{}`", ":12", ":12"),
            format!("`batch` in EffectCraft's `{batch}`: 12 steps"),
            format!("`{batch}` has 12 lines; {batch}::batch"),
            format!("{{ file = \"{batch}\", lines = [\"12-14\"] }} and (\"{batch}\", \"lines 12-14\")"),
            format!("the 12 lines of `{batch}`"),
            format!("`{batch}`\n\nthe port `{}`", ":3080"),
            format!("`{batch}` and `app.rs`, `{}`", ":12"),
            format!("`{}` alone", ":12"),
        ];
        for text in legal {
            assert_eq!(files().errors("rust/effects/plugin/src/app.rs", &text), Vec::<String>::new(), "{text}");
        }
    }

    /// The list that gives the lines, the record the update writes and the plan's evidence keep theirs, and a
    /// file that is no text is not read; every other file is, whatever its name.
    #[test]
    fn only_the_list_the_record_and_the_evidence_give_lines() {
        let scratch = Scratch::new("citations-files");
        let cited = format!("crates/engine/src/cmd/batch.rs{}\n", ":12");
        let evidence = format!("{}v1/notes.md", crate::hygiene::EVIDENCE);
        for file in GIVE_LINES.into_iter().chain([evidence.as_str(), "docs/guide.md", "rust/Cargo.toml", "tools/run", "tools/adaptations.md"]) {
            scratch.write(file, &cited);
        }
        scratch.write("docs/capture.bin", [b"\xff\n", cited.as_bytes()].concat());
        let expected = ["docs/guide.md", "rust/Cargo.toml", "tools/adaptations.md", "tools/run"].map(|file| error(file, 1, "crates/engine/src/cmd/batch.rs"));
        assert_eq!(errors_in(&scratch.0, &names(&UPSTREAM)).unwrap(), expected);
    }

    /// The pin's own files are read from the checkouts Cargo builds, one of each repository at the least, and
    /// the repository cites none of them by line.
    #[test]
    fn the_check_reads_the_pinned_files_and_finds_no_line_of_them_cited() {
        let root = crate::repo_root();
        let upstream = upstream_files(&root.join("rust")).unwrap();
        for file in ["crates/engine/src/session/dispatch.rs", "crates/codecs/src/hw.rs", "crates/video/src/lib.rs"] {
            assert!(upstream.iter().any(|path| path == file), "{file}");
        }
        assert_eq!(errors_in(&root, &upstream).unwrap(), Vec::<String>::new());
    }
}
