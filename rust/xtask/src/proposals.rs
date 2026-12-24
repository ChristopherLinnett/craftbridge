//! Where the lines a person listed lie once a revision change touched them (plan §24, step 3): lines to propose,
//! for a person to confirm, never lines to write.
//!
//! Lines proposed wrongly are worse than none, since a recheck that reads a hundred of them confirms whatever
//! looks right. So each end of a span is proposed only where two readings leave no doubt: the hunks, which carry a
//! line the change left alone to where it now stands, and the file's syntax, which knows an item's own edges
//! whatever git paired them with. Git alone pairs the `}` that ends one function with the `}` that ends another
//! whenever that makes the shorter difference, and syntax alone knows nothing of a line inside a body. Where they
//! disagree, or neither has an answer, there is the reason in place of the lines. A file that is no Rust has its
//! hunks alone, and a line of it is carried only where the change added none that reads the same.
//!
//! An item its file no longer holds may live in another one now, so the files the same change added are asked for
//! it by what it is, wherever it stands ([`own`]), and the ones that declare it, or else the ones that name it, are
//! told. Where it stood, its file and its modules, only chooses between two that declare it.

use crate::adaptations::{Hunk, Repository, Revisions, Span};
use crate::rust_syntax::{self, Declared};
use crate::update::spoken;
use std::collections::BTreeSet;
use std::fmt;

/// A file before and after the change, as its lines are proposed from.
pub(crate) struct Versions {
    file: String,
    /// The lines the old revision holds.
    lines: Vec<String>,
    old: Items,
    new: Items,
    /// The words the new revision holds.
    held: BTreeSet<String>,
    /// Why nothing of the file is left, where nothing is.
    emptied: Option<&'static str>,
}

/// The items one version of a file declares, in its order: none where it is not read as Rust.
struct Items(Vec<Declared>);

/// Where one touched span may lie at the new revision.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Proposal {
    /// The span, as the list writes it.
    pub(crate) from: String,
    /// The lines to confirm, as the list would write them, or why there are none to propose.
    pub(crate) to: Result<String, String>,
    /// The items the change added between the two ends, which the listed item may or may not reach over.
    pub(crate) added: Vec<String>,
}

impl fmt::Display for Proposal {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match &self.to {
            Ok(to) if self.added.is_empty() => write!(formatter, "lines {}: now {to}, to confirm", self.from),
            Ok(to) => write!(formatter, "lines {}: now {to}, to confirm, with {} new among them", self.from, several(&self.added)),
            Err(why) => write!(formatter, "lines {}: none to propose: {why}", self.from),
        }
    }
}

/// How many names a message gives before it counts the rest.
const NAMED: usize = 5;

/// `names` as a message lists them, the first [`NAMED`] and how many more.
fn several(names: &[String]) -> String {
    let rest = names.len().saturating_sub(NAMED);
    let more = (rest > 0).then(|| format!("{rest} more"));
    spoken(&names.iter().take(NAMED).cloned().chain(more).collect::<Vec<_>>())
}

/// Which end of a span a line is.
#[derive(Clone, Copy)]
enum End {
    First,
    Last,
}

/// An edge of an item: the first line of its documentation and attributes, the line its own code starts on, or
/// its last line.
#[derive(Clone, Copy)]
enum Edge {
    Top,
    Head,
    Bottom,
}

impl Edge {
    fn line(self, item: &Declared) -> u64 {
        match self {
            Self::Top => item.first,
            Self::Head => item.head,
            Self::Bottom => item.last,
        }
    }

    /// The edge of `item` a span with `line` as its `end` stands on, if any: an item written on one line is
    /// entered at its top and left at its bottom.
    fn at(item: &Declared, line: u64, end: End) -> Option<Self> {
        let edges = match end {
            End::First => [Self::Top, Self::Head, Self::Bottom],
            End::Last => [Self::Bottom, Self::Head, Self::Top],
        };
        edges.into_iter().find(|edge| edge.line(item) == line)
    }
}

/// An item as a message names it: after the items it stands in.
fn named(item: &Declared) -> String {
    format!("`{}`", item.path.join(" / "))
}

/// Whether an item is a field or a variant, which moves with its type and never alone.
fn is_part(item: &Declared) -> bool {
    item.path.last().is_some_and(|name| name.starts_with("field ") || name.starts_with("variant "))
}

/// Whether a part of an item's path says where the item stands and not what it is: a module, an `extern` block, or
/// a macro call, whose name is the macro's and not that of anything it makes.
fn is_place(part: &str) -> bool {
    part.starts_with("mod ") || part.starts_with("extern ") || part.ends_with('!')
}

/// What `item` is wherever it stands: its path without the places in it. A method keeps its type or its trait, since
/// many types have one of its name. Nothing for a place.
fn own(item: &Declared) -> Vec<&str> {
    match item.path.last() {
        Some(last) if !is_place(last) => item.path.iter().map(String::as_str).filter(|part| !is_place(part)).collect(),
        _ => Vec::new(),
    }
}

/// `items` once each, without any that stands inside another of them. A place gives way to the items inside it: it
/// may stay when they leave, as `mod codec` does as `mod codec;`.
fn outermost<'a>(items: impl Iterator<Item = &'a Declared>) -> Vec<&'a Declared> {
    let items: Vec<&Declared> = items.collect();
    let inside = |item: &Declared, outer: &Declared| outer.path.len() < item.path.len() && item.path.starts_with(&outer.path);
    let mut found: Vec<&Declared> = Vec::new();
    for item in &items {
        let place = |item: &Declared| own(item).is_empty();
        let hides = |other: &&Declared| inside(item, other) && !place(other) || place(item) && inside(other, item);
        if !found.contains(item) && !items.iter().any(hides) {
            found.push(item);
        }
    }
    found
}

impl Items {
    /// The smallest item `line` lies in, the outer one where two lie on the same lines.
    fn holding(&self, line: u64) -> Option<&Declared> {
        self.0.iter().filter(|item| item.first <= line && line <= item.last).min_by_key(|item| item.last.saturating_sub(item.first))
    }

    /// Every item of `path`: a file may write one twice, as under two `cfg`s, or have two `impl` blocks of one type.
    fn called(&self, path: &[String]) -> Vec<&Declared> {
        self.0.iter().filter(|item| item.path == path).collect()
    }

    fn has(&self, item: &Declared) -> bool {
        self.0.iter().any(|known| known.path == item.path)
    }

    /// The items lines `first` to `last` reach into, but for one that holds them all inside it. An item they
    /// cover from its own code on is reached into, though its documentation starts above them.
    fn reached(&self, first: u64, last: u64) -> impl Iterator<Item = &Declared> {
        self.0.iter().filter(move |item| {
            let covered = first <= item.head && item.last <= last;
            item.first <= last && first <= item.last && (covered || first < item.first || item.last < last)
        })
    }
}

/// The words of `text` a lookup by name can use.
fn words(text: &str) -> impl Iterator<Item = &str> {
    text.split(|character: char| !(character.is_alphanumeric() || character == '_')).filter(|word| !word.is_empty())
}

/// The names in parts of an item's path, each of which writes the kind of the item, if it has one, before its name.
fn names_in<'a>(parts: impl IntoIterator<Item = &'a str>) -> impl Iterator<Item = &'a str> {
    parts.into_iter().flat_map(|part| words(part.split_once(' ').map_or(part, |(_, name)| name)))
}

/// The words of where an item of path `path` stands: its file's and those of the places in it.
fn stands<'a>(file: &'a str, path: &'a [String]) -> BTreeSet<&'a str> {
    words(file).chain(names_in(path.iter().map(String::as_str).filter(|part| is_place(part)))).collect()
}

/// Whether a word of prose can only be a name in code: one with an underscore or a capital inside it.
fn is_name(word: &str) -> bool {
    word.contains('_') || word.chars().skip(1).any(char::is_uppercase) && word.chars().any(char::is_lowercase)
}

impl Versions {
    /// `file` as it read before the change and after it, `new` none where the new revision does not hold it.
    pub(crate) fn of(file: &str, old: &str, new: Option<&str>) -> Self {
        let emptied = match new {
            None => Some("the new revision has no such file"),
            Some(new) if new.trim().is_empty() && !old.trim().is_empty() => Some("the new revision leaves the file empty"),
            Some(_) => None,
        };
        let read = |text: &str| if file.ends_with(".rs") { rust_syntax::declared(text, file).ok() } else { None };
        // One version read as Rust beside one that cannot be would find every item gone.
        let (before, after) = read(old).zip(read(new.unwrap_or_default())).unwrap_or_default();
        let held = words(new.unwrap_or_default()).map(str::to_string).collect();
        Self { file: file.to_string(), lines: old.lines().map(str::to_string).collect(), old: Items(before), new: Items(after), held, emptied }
    }

    /// Where `span`, which `changes`, the hunks of its file, touched, may lie now.
    pub(crate) fn propose(&self, span: &Span, changes: &[Hunk]) -> Proposal {
        let (to, added) = match self.lines_now(span, changes) {
            Ok((first, last, added)) => (Ok(Span::written(first, last)), added),
            Err(why) => (Err(why), Vec::new()),
        };
        Proposal { from: span.text.clone(), to, added }
    }

    /// The first and last line of `span` now, and each item the change added between them.
    fn lines_now(&self, span: &Span, changes: &[Hunk]) -> Result<(u64, u64, Vec<String>), String> {
        if let Some(why) = self.emptied {
            return Err(why.to_string());
        }
        let (first, last) = span.ends();
        let (at, to) = (self.end_now(first, End::First, span, changes)?, self.end_now(last, End::Last, span, changes)?);
        if to < at {
            return Err(format!("line {first} is now line {at}, below line {last}, now line {to}"));
        }
        let before = outermost(self.old.reached(first, last));
        let was_there = |item: &&Declared| before.iter().any(|known| known.path == item.path);
        let (kept, added): (Vec<&Declared>, Vec<&Declared>) = outermost(self.new.reached(at, to)).into_iter().partition(was_there);
        if !before.iter().map(|item| &item.path).eq(kept.iter().map(|item| &item.path)) {
            return Err(format!("lines {} do not hold the same items in the same order", Span::written(at, to)));
        }
        Ok((at, to, added.into_iter().map(named).collect()))
    }

    /// Where `line`, the `end` of `span`, stands now.
    fn end_now(&self, line: u64, end: End, span: &Span, changes: &[Hunk]) -> Result<u64, String> {
        let alone = Span::line(line);
        let rewrote: Vec<&Hunk> = changes.iter().filter(|hunk| hunk.touches(&alone)).collect();
        let carried = if rewrote.is_empty() { Some(crate::adaptations::moved_span(&alone, changes)?.0) } else { None };
        let holding = self.old.holding(line);
        if let Some((item, edge)) = holding.and_then(|item| Edge::at(item, line, end).map(|edge| (item, edge))) {
            let now = edge.line(self.counterpart(item)?);
            return match carried {
                Some(carried) if carried != now => {
                    Err(format!("line {line} is an edge of {}, now at line {now}, and git pairs it with line {carried}", named(item)))
                }
                Some(_) => Ok(now),
                // Syntax alone answers for a line the change rewrote, and cannot tell whether the item now has part
                // of itself in a new one written beside it.
                None => match self.written_by(&rewrote) {
                    Some(new) => Err(format!("the change that rewrote line {line} also wrote {}, which may hold part of {}", named(new), named(item))),
                    None => Ok(now),
                },
            };
        }
        let carried = carried.ok_or_else(|| format!("the change rewrote line {line}"))?;
        let (was, is) = (holding.map(|item| self.counterpart(item)).transpose()?, self.new.holding(carried));
        if was != is {
            let within = |item: Option<&Declared>| item.map_or_else(|| "no item".to_string(), named);
            return Err(format!("git pairs line {line}, in {}, with line {carried}, in {}", within(holding), within(is)));
        }
        // Git may have paired a line with either of two that read the same.
        let text = usize::try_from(line).ok().and_then(|line| self.lines.get(line.checked_sub(1)?)).map(|line| line.trim());
        let reads_so = |hunk: &Hunk| hunk.text.lines().filter_map(|changed| changed.strip_prefix('+')).any(|added| Some(added.trim()) == text);
        if changes.iter().filter(|hunk| hunk.touches(span)).any(reads_so) {
            return Err(format!("the change added a line that reads as line {line} does, so git may pair either with it"));
        }
        Ok(carried)
    }

    /// The item of the new revision that is the old one's `item`. One the file writes twice, as under two `cfg`s, is
    /// told from its twin by nothing here: not by their order, which a change that drops the one and adds a third
    /// keeps, nor by git, which may pair the lines of either with the other's.
    fn counterpart(&self, item: &Declared) -> Result<&Declared, String> {
        let (before, now) = (self.old.called(&item.path), self.new.called(&item.path));
        match (before.as_slice(), now.as_slice()) {
            (_, []) => Err(format!("{} is no longer in the file", named(item))),
            ([_], [now]) => Ok(*now),
            _ => Err(format!("the file writes {} {} times, and wrote it {}, so nothing tells which is which", named(item), now.len(), before.len())),
        }
    }

    /// The first item that `hunks` wrote and the old revision has none of.
    fn written_by(&self, hunks: &[&Hunk]) -> Option<&Declared> {
        let wrote = |line: u64| hunks.iter().filter_map(|hunk| hunk.wrote()).any(|(first, last)| first <= line && line <= last);
        self.new.0.iter().find(|item| wrote(item.head) && !self.old.has(item))
    }

    /// The items lines `first` to `last` reach into, or the one they lie in: never a place, and the type of a field or
    /// a variant for the part.
    fn told(&self, first: u64, last: u64) -> Vec<&Declared> {
        let mut told: Vec<&Declared> = self.old.reached(first, last).collect();
        if told.is_empty() {
            told.extend(self.old.holding(first));
        }
        let whole = told.into_iter().filter_map(|item| match item.path.split_last() {
            Some((_, owner)) if is_part(item) => self.old.called(owner).first().copied(),
            _ => Some(item),
        });
        whole.filter(|item| !own(item).is_empty()).collect()
    }

    /// What to say of the place of the listed `item` at `spans`, none for the whole file, whose file no longer holds
    /// what it did there: where each thing that is gone may live now.
    pub(crate) fn elsewhere(&self, item: &str, spans: &[&Span], revisions: &dyn Revisions) -> Result<Vec<String>, String> {
        let ranges: Vec<(u64, u64)> = if spans.is_empty() { vec![(1, u64::MAX)] } else { spans.iter().map(|span| span.ends()).collect() };
        let told: Vec<&Declared> = ranges.iter().flat_map(|(first, last)| self.told(*first, *last)).collect();
        let mut asked: Vec<Asked> = Vec::new();
        let gone = |item: &&Declared| !self.new.0.iter().any(|known| own(known) == own(item));
        for item in outermost(told.iter().copied().filter(gone)) {
            asked.push(Asked { shown: named(item), own: own(item), stood: stands(&self.file, &item.path) });
        }
        if told.is_empty() {
            // The syntax tells nothing, so what the list calls the item is asked for, as far as the lines wrote it and
            // the file holds it no more.
            let here = |line: u64| ranges.iter().any(|(first, last)| *first <= line && line <= *last);
            let wrote: BTreeSet<&str> = (1..).zip(&self.lines).filter(|(line, _)| here(*line)).flat_map(|(_, text)| words(text)).collect();
            let names: BTreeSet<&str> = words(item).filter(|word| is_name(word) && wrote.contains(word) && !self.held.contains(*word)).collect();
            asked.extend(names.into_iter().map(|name| Asked { shown: format!("`{name}`"), own: vec![name], stood: stands(&self.file, &[]) }));
        }
        if let (Some(why), true) = (self.emptied, asked.is_empty()) {
            return Ok(vec![format!("{why}, and the item may now live in another: the list calls it by no name to look for")]);
        }
        let files = added_files(&asked, revisions)?;
        // A file listed whole loses items its adaptation may never have relied on, so only a find is worth a line.
        let silent = spans.is_empty() && self.emptied.is_none();
        let said = asked.iter().filter_map(|asked| {
            let (does, found) = asked.found_in(&files);
            let found = match found.as_slice() {
                [] if silent => return None,
                [] => format!("no file the change added {does}s it"),
                [file] => format!("{file}, which the change added, {does}s it"),
                files => format!("{}, which the change added, {does} it", several(files)),
            };
            Some(format!("{} is no longer in the file, and the item may now live in another: {found}", asked.shown))
        });
        Ok(said.collect())
    }
}

/// What the files the change added are asked for, since its own file no longer holds it.
struct Asked<'a> {
    /// As a message names it.
    shown: String,
    /// What it is wherever it stands, as [`own`] tells it, or its name alone where the list gives no more.
    own: Vec<&'a str>,
    /// The words of where it stood.
    stood: BTreeSet<&'a str>,
}

/// A file the change added: as a message names it, its path, its words, and the items it declares.
struct Added {
    shown: String,
    file: String,
    text: String,
    items: Vec<Declared>,
}

impl Asked<'_> {
    /// The files that declare it, of several those that share the most words of where it stood, or, where none does,
    /// those that hold its names; and which of the two, `declare` or `name`, was asked last. That a file holds a plain
    /// word, as `now` is, tells nothing, so such a name is only looked for as declared.
    fn found_in(&self, files: &[Added]) -> (&'static str, Vec<String>) {
        let is = |known: &&Declared| {
            let known = own(known);
            known == self.own || known.last().is_some_and(|part| names_in([*part]).eq(self.own.iter().copied()))
        };
        let near = |added: &Added| added.items.iter().filter(is).map(|known| stands(&added.file, &known.path).intersection(&self.stood).count()).max();
        let nearest = files.iter().filter_map(near).max();
        let plain = names_in(self.own.last().copied()).all(|name| name.chars().all(char::is_lowercase));
        let holds = |added: &Added| names_in(self.own.iter().copied()).all(|name| words(&added.text).any(|word| word == name));
        let shown = |found: &dyn Fn(&Added) -> bool| files.iter().filter(|added| found(added)).map(|added| added.shown.clone()).collect();
        match nearest {
            Some(_) => ("declare", shown(&|added| near(added) == nearest)),
            None if plain => ("declare", Vec::new()),
            None => ("name", shown(&holds)),
        }
    }
}

/// The files the change added that hold, of anything in `asked`, the longest of its names, which is the likeliest to
/// be its alone.
fn added_files(asked: &[Asked], revisions: &dyn Revisions) -> Result<Vec<Added>, String> {
    let names: Vec<&str> = asked.iter().filter_map(|asked| names_in(asked.own.iter().copied()).max_by_key(|name| name.len())).collect();
    if names.is_empty() {
        return Ok(Vec::new());
    }
    let read = |(repository, file, text): (Repository, String, String)| {
        let items = if file.ends_with(".rs") { rust_syntax::declared(&text, &file).unwrap_or_default() } else { Vec::new() };
        Added { shown: repository.shown(&file), file, text, items }
    };
    Ok(revisions.added(&names)?.into_iter().map(read).collect())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::adaptations::Touched;

    /// What a repository's two revisions hold.
    type Change<'a> = (Repository, &'a [(&'a str, &'a str)], &'a [(&'a str, &'a str)]);

    /// The one place `lines` of `file`, listed under `item`, compared by git between the revisions of `changes`; no
    /// lines for the whole file.
    fn touched(item: &str, file: &str, lines: &[&str], changes: &[Change<'_>]) -> Touched {
        let lines = if lines.is_empty() { String::new() } else { format!(", lines = {lines:?}") };
        let list = format!("[[adaptation]]\nid = \"AD1\"\ncrate = \"c\"\ndepends = [{{ item = \"{item}\", at = [{{ file = \"{file}\"{lines} }}] }}]\n");
        let (_caches, revisions) = crate::update::between(changes);
        let found = crate::adaptations::compare(&crate::adaptations::parse(&list).unwrap(), &revisions).unwrap();
        found.recheck.into_iter().flat_map(|recheck| recheck.touched).next().expect("the change touches the place")
    }

    /// What the report says of where lines `lines` of a file that read `old` and now reads `new` may lie.
    fn proposed(file: &str, lines: &str, old: &str, new: &str) -> String {
        let touched = touched("the item", file, &[lines], &[(Repository::Effectcraft, &[(file, old)], &[(file, new)])]);
        touched.proposed.iter().map(ToString::to_string).collect::<Vec<_>>().join("\n")
    }

    const QUEUE: &str = "\
/// Starts the render.
pub fn start(queue: &Queue) {
    let first = queue.first();
    check(first);
    if first.ready() {
        run(first);
        note(first);
    }
    done();
}

fn done() {}
";

    /// `QUEUE` with each `(from, to)` of `edits` made in it.
    fn edited(edits: &[(&str, &str)]) -> String {
        edits.iter().fold(QUEUE.to_string(), |text, (from, to)| {
            assert_eq!(text.matches(from).count(), 1, "{from}");
            text.replace(from, to)
        })
    }

    /// A span whose ends the change left where they were in the code is proposed where they now stand, as one to
    /// confirm: an item from its documentation or its own code on, and lines inside one.
    #[test]
    fn a_span_whose_ends_the_change_kept_is_proposed_where_they_now_stand() {
        let grown =
            edited(&[("/// Starts", "use a::Queue;\n\n/// Starts"), ("    check(first);\n", "    check(first);\n    log(first);\n    count(first);\n")]);
        for (lines, now) in [("1-10", "3-14"), ("2-10", "4-14"), ("3-9", "5-13"), ("4-5", "6-9")] {
            assert_eq!(proposed("q.rs", lines, QUEUE, &grown), format!("lines {lines}: now {now}, to confirm"));
        }
    }

    /// Lines 1 to 10 begin at a comment the change rewrote and line 2 is a signature it rewrote, which git carries
    /// nowhere: the file's syntax says where that edge of the function is now.
    #[test]
    fn an_edge_of_an_item_the_change_rewrote_is_proposed_from_the_syntax() {
        let new = edited(&[("/// Starts the render.\npub fn start(queue: &Queue) {", "/// Starts it,\n/// once.\npub fn start(queue: &mut Queue) -> bool {")]);
        assert_eq!(proposed("q.rs", "1-10", QUEUE, &new), "lines 1-10: now 1-11, to confirm");
        assert_eq!(proposed("q.rs", "2", QUEUE, &new), "lines 2: now 3, to confirm");
        // In a file `syn` cannot read, nothing says it.
        let unread = |text: &str| format!("{text}\nfn (\n");
        assert_eq!(proposed("q.rs", "2", &unread(QUEUE), &unread(&new)), "lines 2: none to propose: the change rewrote line 2");
        assert_eq!(proposed("q.rs", "2", QUEUE, &unread(&new)), "lines 2: none to propose: the change rewrote line 2");
    }

    /// The change moved the body of `start` into a new function, so git pairs the brace that ended `start` with the
    /// one that ends the other: the two readings disagree, and neither is proposed.
    #[test]
    fn a_brace_git_pairs_with_another_item_s_is_not_proposed() {
        let new = edited(&[("    let first", "    begin(queue)\n}\n\nfn begin(queue: &Queue) {\n    let first")]);
        assert_eq!(
            proposed("q.rs", "1-10", QUEUE, &new),
            "lines 1-10: none to propose: line 10 is an edge of `fn start`, now at line 4, and git pairs it with line 14"
        );
        assert_eq!(proposed("q.rs", "2-4", QUEUE, &new), "lines 2-4: none to propose: git pairs line 4, in `fn start`, with line 8, in `fn begin`");
    }

    /// A line inside an item that the change rewrote is nowhere to be carried to, whether the change straddles the
    /// span's end or stands on it.
    #[test]
    fn a_rewritten_end_inside_an_item_is_not_proposed() {
        let new = edited(&[("        note(first);\n    }\n", "        tell(first);\n    } else {\n        wait();\n    }\n")]);
        assert_eq!(proposed("q.rs", "3-7", QUEUE, &new), "lines 3-7: none to propose: the change rewrote line 7");
        let merged = edited(&[("    check(first);\n    if first.ready() {\n", "    if check(first) && first.ready() {\n")]);
        assert_eq!(proposed("q.rs", "5-8", QUEUE, &merged), "lines 5-8: none to propose: the change rewrote line 5");
    }

    /// The change ends another block inside the span with a brace that reads as the span's last line, and git may
    /// have paired either with it.
    #[test]
    fn an_end_the_change_wrote_a_second_time_is_not_proposed() {
        let new = edited(&[("        run(first);\n", "        run(first);\n    }\n    if first.loud() {\n")]);
        let said = "lines 5-8: none to propose: the change added a line that reads as line 8 does, so git may pair either with it";
        assert_eq!(proposed("q.rs", "5-8", QUEUE, &new), said);
        assert_eq!(proposed("q.txt", "5-8", QUEUE, &new), said, "a file that is no Rust has this alone to tell");
    }

    /// A change that rewrites an item's first line and writes a new item there may have moved part of the first into
    /// the second.
    #[test]
    fn a_rewritten_edge_beside_a_new_item_is_not_proposed() {
        let new = edited(&[
            ("/// Starts the render.\n", "/// The first item.\nfn first(queue: &Queue) -> &Item {\n    queue.first()\n}\n\n/// Starts the queue.\n"),
            ("queue.first();", "first(queue);"),
        ]);
        assert_eq!(
            proposed("q.rs", "1-10", QUEUE, &new),
            "lines 1-10: none to propose: the change that rewrote line 1 also wrote `fn first`, which may hold part of `fn start`"
        );
    }

    const ITEMS: &str = "struct A;\n\nstruct B {\n    x: u8,\n}\n\nstruct C;\n";

    /// Items the change wrote between the ends are named beside the proposal, the first few by name; an item that
    /// left them, or that stands in another order, leaves no proposal.
    #[test]
    fn the_items_between_the_ends_are_held_to_the_ones_that_were_there() {
        let new = ITEMS.replace("struct C;", "struct N;\n\nimpl N {\n    fn n() {}\n}\n\nstruct C;");
        assert_eq!(proposed("i.rs", "1-7", ITEMS, &new), "lines 1-7: now 1-13, to confirm, with `struct N` and `impl N` new among them");
        let many = ITEMS.replace("struct C;", "struct D;\nstruct E;\nstruct F;\nstruct G;\nstruct H;\nstruct I;\nstruct J;\nstruct C;");
        assert_eq!(
            proposed("i.rs", "1-7", ITEMS, &many),
            "lines 1-7: now 1-14, to confirm, with `struct D`, `struct E`, `struct F`, `struct G`, `struct H` and 2 more new among them"
        );
        let field = ITEMS.replace("    x: u8,\n", "    x: u8,\n    y: u8,\n");
        assert_eq!(proposed("i.rs", "1-7", ITEMS, &field), "lines 1-7: now 1-8, to confirm", "a new field is part of the struct the span covers");
        let left = ITEMS.replace("struct B {\n    x: u8,\n}\n\n", "");
        assert_eq!(proposed("i.rs", "1-7", ITEMS, &left), "lines 1-7: none to propose: lines 1-3 do not hold the same items in the same order");
        let five = "struct A;\nstruct B;\nstruct C;\nstruct D;\nstruct E;\n";
        let swapped = "struct A;\nstruct C;\nstruct D;\nstruct B;\nstruct E;\n";
        assert_eq!(proposed("i.rs", "1-5", five, swapped), "lines 1-5: none to propose: lines 1-5 do not hold the same items in the same order");
        let ends = "struct B;\nstruct C;\nstruct D;\nstruct E;\nstruct A;\n";
        assert_eq!(proposed("i.rs", "1-2", five, ends), "lines 1-2: none to propose: line 1 is now line 5, below line 2, now line 1");
    }

    /// A file may write one item twice, as under two `cfg`s, and nothing tells which of them is the listed one: not
    /// git, which may pair the lines of the one with the other's, nor their order, once one was dropped for a third.
    #[test]
    fn an_item_the_file_writes_twice_is_not_told_from_its_twin() {
        let said = |lines: &str, now: usize| {
            format!("lines {lines}: none to propose: the file writes `fn f` {now} times, and wrote it 2, so nothing tells which is which")
        };
        let of = |one: &str, first: &str, two: &str, second: &str| format!("#[cfg({one})]\nfn f() {{\n{first}}}\n\n#[cfg({two})]\nfn f() {{\n{second}}}\n");
        let steps = |calls: &[&str]| calls.iter().map(|call| format!("    {call}();\n")).collect::<String>();
        let (long, changed) = (steps(&["a", "b", "c", "d", "e", "g", "h", "i"]), steps(&["a", "b", "c", "changed", "e", "g", "h", "i"]));
        let old = of("a", &long, "b", "    other();\n");
        assert_eq!(proposed("f.rs", "3-10", &old, &of("a", "    new();\n", "b", &changed)), said("3-10", 2), "the body went to the other");
        assert_eq!(proposed("f.rs", "3-10", &old, &of("b", &changed, "c", "    other();\n")), said("3-10", 2), "the second is the first now");
        assert_eq!(proposed("f.rs", "1-11", &old, &of("a", &changed, "b", "    other();\n")), said("1-11", 2));
        let third = format!("{}\n#[cfg(c)]\nfn f() {{}}\n", of("a", &changed, "b", "    other();\n"));
        assert_eq!(proposed("f.rs", "3-10", &old, &third), said("3-10", 3));
        // The other side is as silent as this one: the one write may have become two, and two may have
        // become one, and either way nothing tells which is which.
        let once = |body: &str| format!("#[cfg(a)]\nfn f() {{\n{body}}}\n");
        let twin = |now: usize, wrote: usize| {
            format!(
                "lines 3-10: none to propose: the file writes `fn f` {now} times, \
                 and wrote it {wrote}, so nothing tells which is which"
            )
        };
        assert_eq!(
            proposed("f.rs", "3-10", &once(&long), &of("a", &changed, "b", "    other();\n")),
            twin(2, 1),
            "the one became two, and nothing says which of the two wrote the lines"
        );
        assert_eq!(proposed("f.rs", "3-10", &old, &once(&changed)), twin(1, 2), "one of the two is gone, and nothing says which of them wrote the lines");
    }

    /// A file that is no Rust is carried by its hunks alone.
    #[test]
    fn a_file_that_is_no_rust_is_proposed_from_its_hunks() {
        let old = "[a]\nx = 1\ny = 2\nz = 3\n";
        assert_eq!(proposed("a.toml", "2-4", old, "[b]\n[a]\nx = 1\ny = 5\nw = 6\nz = 3\n"), "lines 2-4: now 3-6, to confirm");
        assert_eq!(proposed("a.toml", "4", old, "[a]\nx = 1\ny = 2\nz = 4\n"), "lines 4: none to propose: the change rewrote line 4");
    }

    const CODEC: &str = "pub struct Avc {\n    pub level: u8,\n}\n\nimpl Avc {\n    pub fn to_bytes(&self) -> Vec<u8> {\n        vec![self.level]\n    }\n}\n\npub fn read() {}\n";

    /// Where the change split a file, removed it or left it empty, each item of the place that is gone is named, with
    /// the files the same change added that declare it, one of another repository the update compares among them, or,
    /// where none does, those that name it. A field leaves with its type, so its type is what is looked for.
    #[test]
    fn an_item_its_file_no_longer_holds_is_looked_for_in_the_files_the_change_added() {
        let uses = "fn uses(avc: &Avc) {\n    avc.to_bytes();\n}\n";
        let elsewhere = |lines: &[&str], left: Option<&str>, added: &[(&str, &str)], libraries: &[(&str, &str)]| {
            let old = [("codec.rs", CODEC), ("held.rs", CODEC)];
            let new: Vec<(&str, &str)> = left.map(|left| ("codec.rs", left)).into_iter().chain([("held.rs", CODEC)]).chain(added.iter().copied()).collect();
            let touched = touched(
                "Avc",
                "codec.rs",
                lines,
                &[
                    (Repository::Effectcraft, &old, &new),
                    (Repository::EffectcraftLibraries, &[("README.md", "Avc")], &[&[("README.md", "Avc")], libraries].concat()),
                ],
            );
            (touched.proposed.iter().map(ToString::to_string).collect::<Vec<_>>(), touched.elsewhere)
        };
        let gone = |item: &str, found: &str| format!("`{item}` is no longer in the file, and the item may now live in another: {found}");
        let video = [("codec/video.rs", CODEC), ("tests/uses.rs", uses)];
        let split = Some("pub fn read() {}\n");
        let declared = "codec/video.rs, which the change added, declares it";
        let (proposed, said) = elsewhere(&["6-8", "2"], split, &video, &[]);
        assert_eq!(
            proposed,
            [
                "lines 6-8: none to propose: `impl Avc / fn to_bytes` is no longer in the file",
                "lines 2: none to propose: `struct Avc / field level` is no longer in the file"
            ]
        );
        assert_eq!(said, [gone("impl Avc / fn to_bytes", declared), gone("struct Avc", declared)]);
        let (proposed, said) = elsewhere(&["1-3"], None, &[], &video);
        assert_eq!(proposed, ["lines 1-3: none to propose: the new revision has no such file"]);
        assert_eq!(said, [gone("struct Avc", "storytold/craft-libs:codec/video.rs, which the change added, declares it")]);
        let (proposed, said) =
            elsewhere(&["1-3"], Some("\n"), &[("a.rs", uses), ("b.md", "the `Avc` box, of AvcConfig"), ("c.rs", "struct AvcConfig;\n")], &[]);
        assert_eq!(proposed, ["lines 1-3: none to propose: the new revision leaves the file empty"]);
        assert_eq!(said, [gone("struct Avc", "a.rs and b.md, which the change added, name it")], "a longer name is another's");
        let none = "no file the change added names it";
        assert_eq!(elsewhere(&["1-3"], split, &[("a.rs", "fn a() {}\n")], &[]).1, [gone("struct Avc", none)]);
        let of_another = [("a.rs", "fn a(avc: &AvcConfig) {\n    avc.to_bytes();\n}\n")];
        assert_eq!(elsewhere(&["6-8"], split, &of_another, &[]).1, [gone("impl Avc / fn to_bytes", none)], "a file has to hold each of its names");
        // A file listed whole says only what of it was found elsewhere, unless nothing of the file is left.
        let whole = elsewhere(&[], split, &[("codec/video.rs", "pub struct Avc;\n")], &[]).1;
        assert_eq!(whole, [gone("struct Avc", declared), gone("impl Avc", "codec/video.rs, which the change added, names it")]);
        assert_eq!(elsewhere(&[], split, &[("a.rs", "fn a() {}\n")], &[]).1, Vec::<String>::new());
        assert_eq!(elsewhere(&[], None, &[], &[]).1.len(), 3);
        assert_eq!(
            elsewhere(&["11"], Some("pub fn read() {\n    go()\n}\n"), &video, &[]).1,
            Vec::<String>::new(),
            "an item the file still holds is not looked for"
        );
    }

    /// The proposals and the lines on what is gone, for `item` at `lines` of `file` between two revisions.
    fn split(item: &str, file: &str, lines: &str, old: &[(&str, &str)], new: &[(&str, &str)]) -> (String, Vec<String>) {
        let touched = touched(item, file, &[lines], &[(Repository::Effectcraft, old, new)]);
        (touched.proposed.iter().map(ToString::to_string).collect(), touched.elsewhere)
    }

    /// The line on `gone`, looked for with the answer `found`.
    fn now_in(gone: &str, found: &str) -> String {
        format!("`{gone}` is no longer in the file, and the item may now live in another: {found}")
    }

    /// An item is looked for by what it is, wherever it stood: a module that became a file is no part of it, and
    /// only chooses between two files that declare the same. The type of a method is part of it, and a macro's call
    /// is a place, whose name says nothing of what it made.
    #[test]
    fn where_an_item_stood_only_chooses_between_the_files_that_declare_it() {
        let module = [("lib.rs", "mod codec {\n    pub struct Avc;\n}\n")];
        let new = [("audio.rs", "pub struct Avc;\n"), ("codec.rs", "pub struct Avc;\n"), ("lib.rs", "mod audio;\nmod codec;\n")];
        let codec = [now_in("mod codec / struct Avc", "codec.rs, which the change added, declares it")];
        assert_eq!(split("Avc", "lib.rs", "2", &module, &new).1, codec);
        let hollow = "lines 1-3: none to propose: lines 1 do not hold the same items in the same order";
        assert_eq!(
            split("Avc", "lib.rs", "1-3", &module, &[new[1], ("lib.rs", "mod codec;\n")]),
            (hollow.to_string(), codec.to_vec()),
            "`mod codec;` holds nothing of it"
        );
        let [audio, _, lib] = new;
        assert_eq!(split("Avc", "lib.rs", "2", &module, &[audio, lib]).1, [codec[0].replace("codec.rs", "audio.rs")], "a module chooses, and never rules out");
        assert_eq!(split("Avc", "lib.rs", "2", &module, &[("lib.rs", "pub struct Avc;\n"), audio]).1, Vec::<String>::new(), "the file still holds it");

        let of = |name: &str| format!("impl {name} {{\n    fn open() {{}}\n}}\n");
        let (avc, hevc) = (of("Avc"), of("Hevc"));
        let both = [avc.as_str(), hevc.as_str()].concat();
        let new = [("a.rs", "struct Z;\n"), ("avc.rs", &avc), ("hevc.rs", &hevc)];
        assert_eq!(split("Hevc", "a.rs", "5", &[("a.rs", &both)], &new).1, [now_in("impl Hevc / fn open", "hevc.rs, which the change added, declares it")]);
        let new = [("a.rs", "struct Z;\n"), ("avc.rs", &avc)];
        assert_eq!(split("Hevc", "a.rs", "5", &[("a.rs", &both)], &new).1, [now_in("impl Hevc / fn open", "no file the change added declares it")]);

        let cell = |name: &str| format!("thread_local! {{\n    static {name}: u8 = 1;\n}}\n");
        let (held, other) = (cell("HELD_ONCE"), cell("OTHER"));
        let new = [("a.rs", "struct Z;\n"), ("b.rs", other.as_str()), ("c.rs", held.as_str())];
        let found = split("the cell HELD_ONCE", "a.rs", "1-3", &[("a.rs", &[held.as_str(), "struct Z;\n"].concat())], &new).1;
        assert_eq!(found, [now_in("HELD_ONCE", "c.rs, which the change added, names it")]);
    }

    /// That an added file holds a plain word is no sign of an item of that name, and an item renamed as it moved is
    /// found nowhere: the search that was made is the one the line tells.
    #[test]
    fn an_item_no_added_file_declares_is_not_placed_by_a_plain_word() {
        let new = [("a.rs", "struct Z;\n"), ("b.rs", "// It runs now, as start_all did.\nstruct AvcBox;\n")];
        let said = |old: &str| split("the item", "a.rs", "1", &[("a.rs", &format!("{old}\nstruct Z;\n"))], &new).1;
        assert_eq!(said("fn now() {}"), [now_in("fn now", "no file the change added declares it")]);
        assert_eq!(said("fn start_all() {}"), [now_in("fn start_all", "b.rs, which the change added, names it")]);
        assert_eq!(said("struct Avc;"), [now_in("struct Avc", "no file the change added names it")]);
    }

    /// Where the syntax tells nothing, as of a file that is no Rust, what the list calls the item is looked for, as
    /// far as it is a name in code that the listed lines wrote and the file holds no more, whatever else it keeps.
    #[test]
    fn a_file_that_is_no_rust_is_asked_for_the_names_the_list_gives() {
        let old = [("prelude.js", "function run_script(path) {\n}\nfunction stay_here() {}\n")];
        let run = ("lib/run.js", "function run_script(path) {}\n");
        let said = |item: &str, new: &[(&str, &str)]| split(item, "prelude.js", "1-2", &old, new).1;
        let (named, unnamed) = ("run_script, which AppRuns calls beside stay_here", "the function a script runs through");
        let found = [now_in("run_script", "lib/run.js, which the change added, names it")];
        let keeps = ("prelude.js", "function stay_here() {}\n");
        assert_eq!(said(named, &[run]), found, "the file is gone");
        assert_eq!(said(named, &[run, ("prelude.js", "")]), found, "the file is empty");
        assert_eq!(said(named, &[run, keeps]), found, "the file keeps other code");
        assert_eq!(
            said(named, &[("lib/run.rs", "pub fn run_script() {}\n"), keeps]),
            [now_in("run_script", "lib/run.rs, which the change added, declares it")]
        );
        assert_eq!(said(named, &[keeps]), [now_in("run_script", "no file the change added names it")]);
        let still = ("prelude.js", "function run_script(path, args) {\n}\nfunction stay_here() {}\n");
        assert_eq!(said(named, &[run, still]), Vec::<String>::new(), "the file still holds the name");
        assert_eq!(said(unnamed, &[run, keeps]), Vec::<String>::new());
        let nameless = "the new revision has no such file, and the item may now live in another: the list calls it by no name to look for";
        assert_eq!(said(unnamed, &[run]), [nameless]);
    }
}
