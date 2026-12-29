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
//! lines with. A citation is a file's path with a line number beside it. Between the two may stand white space
//! of any kind, the end of a line too, and the marks that close the one and open the other ([`between`]). The
//! number is written `:12`, `#L12`, `L12` or `line 12`, after the path, or before it as in `lines 12-14 of
//! <path>`, and a `:12` on its own goes on from the path before it. White space may follow the colon as well,
//! and there alone a number can be something else: a count, as in `<path>: 12 steps`, or the start of a
//! numbered list's item ([`stands_alone`]).
//!
//! A link names its repository, whichever host it leads to, and is judged by that name alone ([`Link`]), so one
//! into a dependency's repository may give lines. Which other files are upstream's is read from the checkouts
//! Cargo builds the pin from. A path is one of theirs when it is the whole path or the end of the path of a file
//! they hold, as `batch.rs` and `cmd/batch.rs` are, or when it lies under `crates/` or `apps/`, where the Craft
//! repositories keep their code and CraftBridge keeps none, so a file upstream has since moved is found too. A
//! path that leads to a CraftBridge file, from the repository's root or from a folder above the file that names
//! it, is CraftBridge's own and passes, unless the words before it name the Craft repository it is read in.

use crate::layers::{CRAFT_APPS, CRAFT_LIBRARY_REPOSITORY};
use std::collections::{BTreeSet, HashSet};
use std::path::{Path, PathBuf};

/// The files that give upstream lines: the list the update reads them in, and the record it writes.
const GIVE_LINES: [&str; 2] = [crate::adaptations::LIST, crate::update::RECORD];

/// The folders at the root of a Craft repository that hold its code. CraftBridge has neither.
const CODE_FOLDERS: [&str; 2] = ["crates", "apps"];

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

/// The name of each Craft repository, without its host and its owner.
fn repository_names() -> impl Iterator<Item = &'static str> {
    repositories().filter_map(|repository| repository.rsplit('/').next())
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
        for (at, word) in words(text) {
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
        }
        found
    }

    /// Whose file the word names in `file`, after the text `before` it, or `None` when nothing tells.
    fn owner(&self, word: &str, before: &str, file: &str) -> Option<Owner> {
        if !names_a_file(word) {
            return None;
        }
        if let Some(link) = Link::at(before, word).filter(Link::leads_below_its_host) {
            return Some(if link.leads_to_a_craft_repository() { Owner::Upstream } else { Owner::Another });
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
    /// Another repository, which a link names.
    Another,
}

/// A link, `https://github.com/owner/name/…` as a browser shows it or without its scheme: the path after the
/// scheme, which starts with a host and then names the repository.
struct Link<'text>(&'text str);

impl<'text> Link<'text> {
    /// The link that starts `text`, which follows the text `before`, if one does. Without a scheme only the host
    /// the Craft repositories are on tells one from a path that starts with a folder.
    fn at(before: &str, text: &'text str) -> Option<Link<'text>> {
        let hosts = || repositories().filter_map(|repository| repository.split_once('/'));
        let on_a_host = || hosts().any(|(host, _)| text.strip_prefix(host).is_some_and(|rest| rest.starts_with('/')));
        let after_a_scheme = text.strip_prefix("//").filter(|_| before.ends_with(':'));
        after_a_scheme.or_else(|| on_a_host().then_some(text)).map(Link)
    }

    /// Does it name anything beside a host, whose own name ends as a file's does?
    fn leads_below_its_host(&self) -> bool {
        self.0.contains('/')
    }

    /// Does the repository it names bear a Craft repository's name, on whichever host and as a copy of any
    /// owner's, since a copy's files are upstream's too?
    fn leads_to_a_craft_repository(&self) -> bool {
        let named = self.0.split('/').nth(2).and_then(|name| name.split('@').next());
        named.is_some_and(|name| repository_names().any(|craft| name.eq_ignore_ascii_case(craft)))
            || repositories().any(|repository| crate::layers::from_repository(self.0, repository))
    }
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

/// Lines that follow one another with no blank one between them, each ending in a line feed but the last.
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
            paragraph.text.push('\n');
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

/// The words of a text a path may be, each with where it starts, without the full stop that ends a sentence. A
/// link is one word up to its query or its fragment, whatever characters its branch or its version holds.
fn words(text: &str) -> impl Iterator<Item = (usize, &str)> {
    let mut at = 0;
    std::iter::from_fn(move || {
        at += text.get(at..)?.find(in_a_path)?;
        let (before, rest) = text.split_at_checked(at)?;
        let end = if Link::at(before, rest).is_some() { rest.find(ends_a_link) } else { rest.find(|character| !in_a_path(character)) };
        let word = rest.get(..end.unwrap_or(rest.len()))?;
        let start = at;
        at += word.len();
        Some((start, word.trim_end_matches(['.', '/', '-'])))
    })
}

/// Does this character end a link in prose, or the part of one that names a file?
fn ends_a_link(character: char) -> bool {
    between(character) || matches!(character, ':' | '?' | '#' | '<' | '>' | '|')
}

fn starts_with_digit(text: &str) -> bool {
    text.starts_with(|first: char| first.is_ascii_digit())
}

/// May this character stand between a path and the line number beside it? A table's `|` may not, since what the
/// next cell holds is said of the row.
fn between(character: char) -> bool {
    character.is_whitespace() || matches!(character, ',' | ';' | '`' | '*' | '\'' | '"' | '‘' | '’' | '“' | '”' | '(' | ')' | '[' | ']' | '–' | '—' | '\\')
}

/// Does the text after a path give a line of it: `:12`, `: 12`, `#L12`, `, line 12`, ` (lines 12-14)`, `: lines 12`?
fn lines_follow(after: &str) -> bool {
    // Code that lists a path and a number as two strings, as a test does, says nothing of the one by the other.
    if after.starts_with("\", \"") {
        return false;
    }
    // Nor does a table in code that gives a number for each path, `"<path>": 12`.
    let in_code = after.starts_with(['"', '\'']);
    let after = after_the_query(after).trim_start_matches(between);
    if let Some(number) = after.strip_prefix(':')
        && (starts_with_digit(number.strip_prefix('L').unwrap_or(number)) || !in_code && stands_alone(number))
    {
        return true;
    }
    let after = after.trim_start_matches([':', '#']).trim_start_matches(between);
    let after = ["at", "on", "from", "see"].iter().find_map(|word| after_word(after, word)).unwrap_or(after);
    ["lines", "line"].iter().find_map(|word| after_word(after, word)).or_else(|| after.strip_prefix('L')).is_some_and(starts_with_digit)
}

/// The text after a path from its fragment on where a query stands before that, as in `?plain=1#L12`, or all of it.
fn after_the_query(after: &str) -> &str {
    let fragment = after.strip_prefix('?').and_then(|query| query.find('#').map(|end| query.split_at(end)));
    fragment.filter(|(query, _)| !query.contains(between)).map_or(after, |(_, fragment)| fragment)
}

/// What follows `word` and the white space after it, in small letters or large, or `None` when the text does not
/// start with them.
fn after_word<'text>(text: &'text str, word: &str) -> Option<&'text str> {
    let (first, rest) = text.split_at_checked(word.len())?;
    let after = rest.trim_start();
    (first.eq_ignore_ascii_case(word) && after.len() < rest.len()).then_some(after)
}

/// Is there a line number in `after`, the text from a path's colon and white space on? It is one when nothing says
/// what it counts, as `: 12 steps` and `: 12%` do, so only a mark, the end or another number may follow it, and when
/// it starts no item of a numbered list, as `2. ` does at the start of a line.
fn stands_alone(after: &str) -> bool {
    let number = after.trim_start_matches(between);
    if !starts_with_digit(number) {
        return false;
    }
    let starts_its_line = after.strip_suffix(number).is_some_and(|space| space.contains('\n'));
    let rest = number.trim_start_matches(|character: char| character.is_ascii_digit() || matches!(character, '-' | '–'));
    if let Some(rest) = rest.strip_prefix(['.', ')']) {
        return !(starts_with_digit(rest) || starts_its_line && rest.starts_with(char::is_whitespace));
    }
    let next = rest.trim_start();
    next.is_empty()
        || next.starts_with(|mark: char| between(mark) || matches!(mark, ':' | '|' | '!' | '?'))
        || ["and", "or", "to"].iter().any(|word| after_word(next, word).is_some_and(starts_with_digit))
}

/// Does the text before a path give a line of it: `line 12 of `, `lines 12-14 and 20 in EffectCraft's `?
fn lines_precede(before: &str) -> bool {
    let before = before_the_repository(before).unwrap_or(before);
    let Some(numbers) = ["of", "in", "from"].iter().find_map(|word| before_word(before, word)) else { return false };
    let mut before = numbers;
    loop {
        let shorter = before.trim_end_matches(|character: char| character.is_ascii_digit() || between(character) || character == '-');
        let shorter = ["and", "to"].iter().find_map(|word| before_word(shorter, word)).unwrap_or(shorter);
        if shorter.len() == before.len() {
            break;
        }
        before = shorter;
    }
    let word = before.rsplit(|character: char| !character.is_ascii_alphabetic()).next().unwrap_or_default();
    numbers.get(before.len()..).is_some_and(|numbers| numbers.contains(|digit: char| digit.is_ascii_digit()))
        && ["line", "lines"].iter().any(|line| word.eq_ignore_ascii_case(line))
}

/// What stands before `word`, which ends the text but for what may stand between a path and a line, or `None` when
/// it does not, or is the end of a longer word.
fn before_word<'text>(text: &'text str, word: &str) -> Option<&'text str> {
    let text = text.trim_end_matches(between).strip_suffix(word)?;
    text.ends_with(between).then_some(text)
}

/// The text before the Craft repository a path is said to be in, as `EffectCraft's ` or `effectcraft: ` says
/// it right before the path, or `None` when nothing there names one.
fn before_the_repository(before: &str) -> Option<&str> {
    let before = before.trim_end_matches(between).trim_end_matches(':');
    let before = before.strip_suffix("'s").or_else(|| before.strip_suffix("’s")).unwrap_or(before);
    repository_names().find_map(|name| {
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
    const SPELLINGS: [&str; 42] = [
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
        "{}: 12",
        "{}: 12-14, 20",
        "`{}`: `12`",
        "{}: 12 and 20",
        "{}: 12. Then",
        "{}:\t12",
        "{}:\u{a0}12",
        "{}:\n    /// 12",
        "{}:\r\n    /// 12-14, where",
        "{}\n    /// :12",
        "{} — line 12",
        "“{}”, line\u{a0}12",
        "{}, lines\n    /// 12-14",
        "lines 12-14\n    /// of {}",
        "https://github.com/storytold/effectcraft/blob/main/{}#L12",
        "https://github.com/storytold/effectcraft/blob/main/{}?plain=1#L12-L14",
        "github.com/storytold/effectcraft/blob/main/{}, line 12",
        "https://raw.githubusercontent.com/storytold/effectcraft/main/{}:12",
        "https://sourcegraph.com/github.com/storytold/effectcraft/-/blob/{}#L12",
        "https://cdn.example.org/storytold/effectcraft@main/{}#L12",
        "[a copy](https://example.org/someone/EffectCraft/blob/fix+2@1/{}#L12)",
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
                let line = text.lines().position(|line| line.contains(path)).unwrap() + 1;
                assert!(
                    one.starts_with(&format!("docs/guide.md:{line}: `")) && one.contains(&format!("{path}` is a file of the pinned upstream")),
                    "{spelling}: {one}"
                );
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

    /// A number after a path's colon and white space is no line of it where something else says what it is: what it
    /// counts, the item of a numbered list it starts, or a table in code; nor is an issue's number a line.
    #[test]
    fn a_number_that_is_no_line_of_the_path_before_it_passes() {
        let numbers = ["{}: 12 steps", "`{}`:\n12 steps", "{}: 12%", "{}: 12.5 ms", "{}: 12 + 4", "in `{}`:\n1. first\n2. then", "{}:\n    1) first"];
        let in_code = ["{ \"{}\": 12, \"other\": 14 }", "{'{}': 12}"];
        for text in numbers.iter().chain(&in_code).chain(&["`{}` (#12)", "| `{}` | 12 |", "is it {}? The other link's `#L12` says"]) {
            assert_eq!(files().errors("docs/guide.md", &text.replace("{}", "crates/engine/src/cmd/batch.rs")), Vec::<String>::new(), "{text}");
        }
    }

    /// A link names its repository, so one into another repository than a Craft one gives lines whatever its folders
    /// are called and upstream holds, and a line number after it goes on from its file; a link to a host alone does
    /// not come between a path and its line.
    #[test]
    fn a_link_into_another_repository_may_give_lines() {
        let file = "crates/engine/src/cmd/batch.rs";
        for start in [
            "https://github.com/rust-lang/cargo/blob/master/",
            "github.com/rust-lang/cargo/blob/master/",
            "https://raw.githubusercontent.com/rust-lang/cargo/master/",
            "https://example.org/someone/tool/tree/tool@1.2+3/effectcraft/",
            "https://github.com/someone/effectcraft-tools/blob/main/",
        ] {
            for line in ["#L12", ":12", ", line 12", "?plain=1#L12", ": 12"] {
                assert_eq!(files().errors("docs/guide.md", &format!("see [it]({start}{file}{line})")), Vec::<String>::new(), "{start}{file}{line}");
            }
            let after = format!("`{file}` does as {start}{file} (`{}`)", ":12");
            assert_eq!(files().errors("docs/guide.md", &after), Vec::<String>::new(), "{after}");
        }
        let host = format!("`{file}` as https://example.org shows (`{}`)", ":12");
        assert_eq!(files().errors("docs/guide.md", &host), [error("docs/guide.md", 1, file)]);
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
