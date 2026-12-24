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
//! it by name, and the ones that declare it, or else the ones that name it, are named.

use crate::adaptations::{Hunk, Repository, Revisions, Span};
use crate::rust_syntax::{self, Declared};
use crate::update::spoken;
use std::fmt;

/// A file before and after the change, as its lines are proposed from.
pub(crate) struct Versions {
    /// The lines the old revision holds.
    lines: Vec<String>,
    old: Items,
    new: Items,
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

/// `items` once each, without any that stands inside another of them.
fn outermost<'a>(items: impl Iterator<Item = &'a Declared>) -> Vec<&'a Declared> {
    let items: Vec<&Declared> = items.collect();
    let inside = |item: &Declared, outer: &Declared| outer.path.len() < item.path.len() && item.path.starts_with(&outer.path);
    let mut found: Vec<&Declared> = Vec::new();
    for item in &items {
        if !found.contains(item) && !items.iter().any(|outer| inside(item, outer)) {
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

/// The names in an item's path: each kind of item is written before its name, and a type parameter's one letter
/// names nothing a file could be told by.
fn names_of(item: &Declared) -> Vec<String> {
    let names = item.path.iter().filter_map(|part| part.split_once(' ')).flat_map(|(_, name)| words(name));
    names.filter(|word| word.len() > 1 && *word != "for").map(str::to_string).collect()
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
        Self { lines: old.lines().map(str::to_string).collect(), old: Items(before), new: Items(after), emptied }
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
                // Syntax alone answers for a line the change rewrote. It cannot tell one of two items of one path
                // from the other, nor whether the item now has part of itself in a new one written beside it.
                None if self.old.called(&item.path).len() > 1 => {
                    Err(format!("the change rewrote line {line}, an edge of {}, which the file writes more than once", named(item)))
                }
                None => match self.written_by(&rewrote) {
                    Some(new) => Err(format!("the change that rewrote line {line} also wrote {}, which may hold part of {}", named(new), named(item))),
                    None => Ok(now),
                },
            };
        }
        let carried = carried.ok_or_else(|| format!("the change rewrote line {line}"))?;
        let within = |items: &Items, line: u64| items.holding(line).map_or_else(|| "no item".to_string(), named);
        let (was, is) = (within(&self.old, line), within(&self.new, carried));
        if was != is {
            return Err(format!("git pairs line {line}, in {was}, with line {carried}, in {is}"));
        }
        // Git may have paired a line with either of two that read the same.
        let text = usize::try_from(line).ok().and_then(|line| self.lines.get(line.checked_sub(1)?)).map(|line| line.trim());
        let reads_so = |hunk: &Hunk| hunk.text.lines().filter_map(|changed| changed.strip_prefix('+')).any(|added| Some(added.trim()) == text);
        if changes.iter().filter(|hunk| hunk.touches(span)).any(reads_so) {
            return Err(format!("the change added a line that reads as line {line} does, so git may pair either with it"));
        }
        Ok(carried)
    }

    /// The item of the new revision that is the old one's `item`: the only one of its path, or the one in its
    /// place among as many.
    fn counterpart(&self, item: &Declared) -> Result<&Declared, String> {
        let (before, now) = (self.old.called(&item.path), self.new.called(&item.path));
        if now.is_empty() {
            return Err(format!("{} is no longer in the file", named(item)));
        }
        let place = before.iter().position(|known| *known == item).filter(|_| before.len() == now.len());
        place
            .and_then(|place| now.get(place).copied())
            .ok_or_else(|| format!("the file writes {} {} times, and wrote it {}", named(item), now.len(), before.len()))
    }

    /// The first item that `hunks` wrote and the old revision has none of.
    fn written_by(&self, hunks: &[&Hunk]) -> Option<&Declared> {
        let wrote = |line: u64| hunks.iter().filter_map(|hunk| hunk.wrote()).any(|(first, last)| first <= line && line <= last);
        self.new.0.iter().find(|item| wrote(item.head) && !self.old.has(item))
    }

    /// The items the new revision no longer has of those lines `first` to `last` reach into, or of the one they lie
    /// in.
    fn gone(&self, first: u64, last: u64) -> Vec<&Declared> {
        let mut asked: Vec<&Declared> = self.old.reached(first, last).collect();
        if asked.is_empty() {
            asked.extend(self.old.holding(first));
        }
        let moves = asked.into_iter().filter_map(|item| match item.path.split_last() {
            Some((_, owner)) if is_part(item) => self.old.called(owner).first().copied(),
            _ => Some(item),
        });
        outermost(moves.filter(|item| !self.new.has(item)))
    }

    /// What to say of the place of the listed `item` at `spans`, none for the whole file, whose file no longer holds
    /// what it did there: where each thing that is gone may live now.
    pub(crate) fn elsewhere(&self, item: &str, spans: &[&Span], revisions: &dyn Revisions) -> Result<Vec<String>, String> {
        let ranges: Vec<(u64, u64)> = if spans.is_empty() { vec![(1, u64::MAX)] } else { spans.iter().map(|span| span.ends()).collect() };
        let mut asked: Vec<(String, Asked)> = Vec::new();
        for item in outermost(ranges.iter().flat_map(|(first, last)| self.gone(*first, *last))) {
            asked.push((format!("{} is no longer in the file", named(item)), Asked { names: names_of(item), item: Some(item) }));
        }
        if let (Some(why), true) = (self.emptied, asked.is_empty()) {
            // Nothing says what the file declared, so what the list calls the item is asked for, as far as its lines
            // wrote it.
            let here = |line: u64| ranges.iter().any(|(first, last)| *first <= line && line <= *last);
            let wrote: Vec<&str> = (1..).zip(&self.lines).filter(|(line, _)| here(*line)).flat_map(|(_, text)| words(text)).collect();
            let names = words(item).filter(|word| is_name(word) && wrote.contains(word)).map(str::to_string).collect();
            asked.push((why.to_string(), Asked { names, item: None }));
        }
        let files = added_files(asked.iter().map(|(_, asked)| asked), revisions)?;
        // A file listed whole loses items its adaptation may never have relied on, so only a find is worth a line.
        let silent = spans.is_empty() && self.emptied.is_none();
        let said = asked.iter().filter_map(|(why, asked)| {
            let none = || if asked.names.is_empty() { "the list calls it by no name to look for" } else { "no file the change added names it" }.to_string();
            let found = asked.found_in(&files).or_else(|| (!silent).then(none))?;
            Some(format!("{why}, and the item may now live in another: {found}"))
        });
        Ok(said.collect())
    }
}

/// A thing whose file no longer holds it, as the files the change added are asked for it.
struct Asked<'a> {
    /// The words a file that has it holds, every one of them.
    names: Vec<String>,
    /// The item itself, where the syntax says what it is.
    item: Option<&'a Declared>,
}

/// A file the change added: as a message names it, its words, and the items it declares.
struct Added {
    shown: String,
    text: String,
    items: Vec<Declared>,
}

impl Asked<'_> {
    /// The name git is asked for: the longest, which is the likeliest to be this thing's alone.
    fn rarest(&self) -> Option<&str> {
        self.names.iter().max_by_key(|name| name.len()).map(String::as_str)
    }

    /// The files that declare it, or, where none does, those that hold its names; none for neither.
    fn found_in(&self, files: &[Added]) -> Option<String> {
        let shown = |found: Vec<&Added>| found.into_iter().map(|file| file.shown.clone()).collect::<Vec<_>>();
        let said = |files: Vec<String>, does: &str| {
            let one = if files.len() == 1 { "s" } else { "" };
            (!files.is_empty()).then(|| format!("{}, which the change added, {does}{one} it", several(&files)))
        };
        let declares = |file: &&Added| self.item.is_some_and(|item| file.items.iter().any(|known| known.path.ends_with(&item.path)));
        let holds = |file: &&Added| !self.names.is_empty() && self.names.iter().all(|name| words(&file.text).any(|word| word == name));
        said(shown(files.iter().filter(declares).collect()), "declare").or_else(|| said(shown(files.iter().filter(holds).collect()), "name"))
    }
}

/// The files the change added that hold the rarest name of anything in `asked`.
fn added_files<'a>(asked: impl Iterator<Item = &'a Asked<'a>>, revisions: &dyn Revisions) -> Result<Vec<Added>, String> {
    let names: Vec<&str> = asked.filter_map(Asked::rarest).collect();
    if names.is_empty() {
        return Ok(Vec::new());
    }
    let read = |(repository, file, text): (Repository, String, String)| {
        let items = if file.ends_with(".rs") { rust_syntax::declared(&text, &file).unwrap_or_default() } else { Vec::new() };
        Added { shown: repository.shown(&file), text, items }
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

    /// A file may write one item twice, as under two `cfg`s: git tells one from the other where it kept the line,
    /// and nothing does where the change rewrote it, or where there are more or fewer of them now.
    #[test]
    fn an_item_written_twice_is_told_apart_by_git_alone() {
        let old = "#[cfg(a)]\nfn f() {\n    one();\n}\n\n#[cfg(b)]\nfn f() {\n    two();\n}\n";
        assert_eq!(proposed("f.rs", "6-9", old, &old.replace("two();", "two();\n    more();")), "lines 6-9: now 6-10, to confirm");
        assert_eq!(
            proposed("f.rs", "6-9", old, &old.replace("cfg(b)", "cfg(c)")),
            "lines 6-9: none to propose: the change rewrote line 6, an edge of `fn f`, which the file writes more than once"
        );
        let third = old.replace("two();\n}\n", "three();\n}\n\n#[cfg(c)]\nfn f() {}\n");
        assert_eq!(proposed("f.rs", "6-9", old, &third), "lines 6-9: none to propose: the file writes `fn f` 3 times, and wrote it 2");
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

    /// Where the file is no Rust, what the list calls the item is looked for, as far as it is a name in code that the
    /// listed lines wrote.
    #[test]
    fn a_file_that_is_no_rust_is_asked_for_the_names_the_list_gives() {
        let old = [("prelude.js", "function run_script(path) {\n}\n")];
        let new = [("lib/run.js", "function run_script(path) {}\n")];
        let said = |item: &str| touched(item, "prelude.js", &["1-2"], &[(Repository::Effectcraft, &old, &new)]).elsewhere;
        let gone = "the new revision has no such file, and the item may now live in another";
        assert_eq!(said("run_script, which AppRuns calls"), [format!("{gone}: lib/run.js, which the change added, names it")]);
        assert_eq!(said("the function a script runs through"), [format!("{gone}: the list calls it by no name to look for")]);
    }
}
