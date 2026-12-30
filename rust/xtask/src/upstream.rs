//! Rule 7 (upstream) — EffectCraft's crates at the official pin, and what must read exactly as the
//! update script wrote it (AGENTS.md §7, plan §15 "Pins", §24, D-21, PD4, PD17).
//!
//! CraftBridge builds EffectCraft as it is: the workspace's EffectCraft and FilmCraft dependencies
//! point at one official revision each, and the `[patch]` tables, the dev and release profiles and the starting
//! `Cargo.lock` come from that revision's own manifest and lock — through this module, which
//! `tools/update-upstream.sh` runs, so they are never written by hand. This check then asks Cargo's own
//! questions, and nothing else:
//!
//! * the EffectCraft pin is an official revision: a commit, named by its id, that official main
//!   reaches, and the FilmCraft pin is the revision that commit itself names,
//! * `[patch]`, `[profile.dev]` and `[profile.release]` in `rust/Cargo.toml` hold exactly the entries the
//!   generator would write from the pinned upstream,
//! * every EffectCraft, FilmCraft or Craft library package in `rust/Cargo.lock` resolves to a source the
//!   pin sanctions, compared whole, down to the commit Cargo builds — a registry copy, a fork, another
//!   branch or commit, a local path, or a second copy of a library crate upstream's own lock holds
//!   once, is named, because any of them could build a changed EffectCraft the conformance suite never
//!   checked,
//! * no Cargo configuration Cargo reads for a build inside `rust/` carries a `[patch]`, the old `paths`
//!   key or a `[source]` replacement: the repository's own, those in every folder above the checkout,
//!   the cargo home's, whatever those `include`, and the environment the gate runs in — each is
//!   Cargo's word on where the build takes its crates, exactly like the lock is its word on commits, and
//! * the workspace still depends on the pinned crates: a pin nothing imports would let the check
//!   verify nothing, and pins no Craft app's crate the update does not write, which would stay behind
//!   when the pin moves.
//!
//! Everything here reads Cargo's own data — manifests and the lock as TOML, never a scanned line of
//! text — and git's, through [`crate::git`]. The generator keeps the rest of `rust/Cargo.toml` byte for
//! byte, in the form the TOML writer prints, which is what lets `tools/update-upstream.sh` run twice on the
//! same revision and change nothing; a run that does write names each part it wrote ([`Written`]).

use crate::layers;
use crate::layers::{CraftFamily, family};
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::process::Command;
use toml_edit::visit_mut::{self, VisitMut};

/// The EffectCraft crates CraftBridge depends on (plan §15 "Pins"), by the names the pinned EffectCraft's own
/// manifest gives them: each gets a pin in `[workspace.dependencies]` from where that manifest takes it, a git
/// pin of the official repository at the pinned revision for a crate EffectCraft builds itself, or upstream's
/// own pin for a name it takes from the Craft libraries under another package's name (`effectcraft-time`, the
/// libraries' `craft-time`), and the lock must resolve the package each one builds ([`pinned_packages`]), so
/// the workspace builds against the pin rather than around it.
pub(crate) const EFFECTCRAFT_CRATES: &[&str] = &[
    "effectcraft-engine",
    "effectcraft-host",
    "effectcraft-automation",
    "effectcraft-export",
    "effectcraft-gpu",
    "effectcraft-render",
    "effectcraft-time",
    "effectcraft-text",
    "effectcraft-media",
    "effectcraft-expr",
    "effectcraft-script",
    "effectcraft-plugin",
    "effectcraft-raster",
    "effectcraft-model",
];

fn effectcraft_app() -> Result<&'static layers::CraftApp, String> {
    layers::app_by_noun("effects").ok_or_else(|| "the layer table names no effects app to pin against".to_string())
}

fn film_app() -> Result<&'static layers::CraftApp, String> {
    layers::app_by_noun("film").ok_or_else(|| "the layer table names no film app to pin against".to_string())
}

/// The https URL of an app's official repository.
fn app_url(app: &layers::CraftApp) -> String {
    format!("https://{}", app.repository)
}

/// The shared Craft libraries' official repository URL.
pub(crate) fn library_url() -> String {
    format!("https://{}", layers::CRAFT_LIBRARY_REPOSITORY)
}

/// The Cargo source prefix every package of the official Craft library repository carries: one place
/// spells it, the lock check and the duplicate check read the same form.
pub(crate) fn library_source_prefix() -> String {
    format!("git+{}?rev=", library_url())
}

/// The Craft-app crates the layer table lets a core crate use: what CraftBridge's own code names
/// directly, so these are the FilmCraft pins CraftBridge declares for itself rather than inherits.
pub(crate) fn core_named_upstream() -> Vec<&'static str> {
    let mut names: Vec<&'static str> =
        layers::ENTRIES.iter().filter(|entry| matches!(entry.kind, layers::Kind::Core)).flat_map(|entry| entry.upstream).copied().collect();
    names.sort_unstable();
    names.dedup();
    names
}

/// The two revisions the workspace pins.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Pin {
    pub(crate) effectcraft_rev: String,
    pub(crate) filmcraft_rev: String,
}

/// Read the pins from the workspace manifest text: every EffectCraft crate shares one `rev`, and so
/// does every FilmCraft crate, bar a name pinned from the Craft libraries as upstream takes it
/// ([`EFFECTCRAFT_CRATES`]); anything else is not a pin and is reported as such.
pub(crate) fn pins_from_manifest(text: &str) -> Result<Pin, Vec<String>> {
    let document: toml::Value = toml::from_str(text).map_err(|error| vec![format!("rust/Cargo.toml does not parse: {error}")])?;
    let dependencies = document.get("workspace").and_then(|workspace| workspace.get("dependencies")).and_then(toml::Value::as_table);
    let (effects, film) = (effectcraft_app().map_err(|error| vec![error])?, film_app().map_err(|error| vec![error])?);
    let (effects_url, film_url) = (app_url(effects), app_url(film));
    let film_crates = core_named_upstream();
    let library = library_url();
    let mut errors = Vec::new();
    // The update writes only the crates its lists name, so a Craft app's crate pinned beside them and named
    // in neither would keep its revision when the pin moves, and the build would hold two of that app.
    for (name, entry) in dependencies.into_iter().flatten() {
        let git = entry.get("git").and_then(toml::Value::as_str);
        let (pinned, list): (&[&str], &str) = match family(name, git) {
            Some(CraftFamily::App(app)) if std::ptr::eq(app, effects) => (EFFECTCRAFT_CRATES, "EFFECTCRAFT_CRATES in rust/xtask/src/upstream.rs"),
            Some(CraftFamily::App(app)) if std::ptr::eq(app, film) => (&film_crates, "a core row's `upstream` in rust/xtask/src/layers.rs"),
            _ => continue,
        };
        if !pinned.contains(&name.as_str()) {
            errors.push(format!(
                "rust/Cargo.toml: [workspace.dependencies].{name} is a Craft app's crate tools/update-upstream.sh does not pin, so it would keep its revision when the pin moves: name it in {list}"
            ));
        }
    }
    let read = |names: &[&str], url: &str, what: &str, errors: &mut Vec<String>| -> Option<String> {
        let mut rev: Option<String> = None;
        for name in names {
            let entry = dependencies.and_then(|table| table.get(*name)).and_then(toml::Value::as_table);
            match entry {
                None => errors.push(format!("rust/Cargo.toml: [workspace.dependencies] has no {name}: run tools/update-upstream.sh to write the {what} pin")),
                // A listed name pinned from the Craft libraries, as the update pins one the pinned EffectCraft
                // takes from there, is a library pin, which the lock check holds to a source upstream's own
                // lock resolves.
                Some(entry) if entry.get("git").and_then(toml::Value::as_str) == Some(library.as_str()) => {}
                Some(entry) => {
                    if entry.get("git").and_then(toml::Value::as_str) != Some(url) {
                        errors.push(format!("rust/Cargo.toml: [workspace.dependencies].{name} must come from {url} — the official {what} repository, never a fork, a registry copy or a path"));
                    }
                    match entry.get("rev").and_then(toml::Value::as_str) {
                        None => {
                            errors.push(format!("rust/Cargo.toml: [workspace.dependencies].{name} has no rev: a branch or a tag moves, and the pin must not"))
                        }
                        Some(found) => {
                            if rev.as_deref().is_some_and(|taken| taken != found) {
                                errors
                                    .push(format!("rust/Cargo.toml: [workspace.dependencies] pins {what} at two different revisions: one revision is the pin"));
                            } else {
                                rev = Some(found.to_string());
                            }
                        }
                    }
                }
            }
        }
        rev
    };
    let effectcraft_rev = read(EFFECTCRAFT_CRATES, &effects_url, "EffectCraft", &mut errors);
    let filmcraft_rev = read(&film_crates, &film_url, "FilmCraft", &mut errors);
    if !errors.is_empty() {
        return Err(errors);
    }
    match (effectcraft_rev, filmcraft_rev) {
        (Some(effectcraft_rev), Some(filmcraft_rev)) => Ok(Pin { effectcraft_rev, filmcraft_rev }),
        _ => Err(vec!["rust/Cargo.toml: [workspace.dependencies] has no pin: run tools/update-upstream.sh".to_string()]),
    }
}

/// The package each name the update pins builds, read from the workspace manifest text as Cargo reads it:
/// the one its entry's `package` names, else the name's own. The lock must hold each, or nothing builds
/// against the pin ([`lock_pin_errors`]).
fn pinned_packages(text: &str) -> Result<Vec<String>, String> {
    let document: toml::Value = toml::from_str(text).map_err(|error| format!("rust/Cargo.toml does not parse: {error}"))?;
    Ok(package_of_each_pin(&document).into_iter().map(|(_, package)| package).collect())
}

/// Each name the update pins, with the package it builds in the workspace manifest `document`: the one its
/// entry's `package` names, else the name's own.
fn package_of_each_pin(document: &toml::Value) -> Vec<(&'static str, String)> {
    let dependencies = document.get("workspace").and_then(|workspace| workspace.get("dependencies"));
    EFFECTCRAFT_CRATES
        .iter()
        .copied()
        .chain(core_named_upstream())
        .map(|name| {
            let package = dependencies.and_then(|table| table.get(name)).and_then(|entry| entry.get("package")).and_then(toml::Value::as_str);
            (name, package.unwrap_or(name).to_string())
        })
        .collect()
}

/// The revisions of `url` the manifest text pins some dependency or patch at: how the pinned EffectCraft's
/// own manifest names the FilmCraft revision CraftBridge must pin. Which sources a lock package may show
/// is upstream's lock's to say ([`upstream_sources`]), not its manifest's.
pub(crate) fn upstream_git_revs(manifest_text: &str, url: &str) -> BTreeSet<String> {
    let Ok(document) = toml::from_str::<toml::Value>(manifest_text) else { return BTreeSet::new() };
    let mut revs = BTreeSet::new();
    let mut stack = vec![&document];
    while let Some(value) = stack.pop() {
        match value {
            toml::Value::Table(table) => {
                if table.get("git").and_then(toml::Value::as_str) == Some(url)
                    && let Some(rev) = table.get("rev").and_then(toml::Value::as_str)
                {
                    revs.insert(rev.to_string());
                }
                stack.extend(table.values());
            }
            toml::Value::Array(items) => stack.extend(items.iter()),
            _ => {}
        }
    }
    revs
}

/// The one FilmCraft revision the pinned EffectCraft manifest names: CraftBridge pins FilmCraft at
/// EffectCraft's own revision (plan §24), never at one of its own choosing.
pub(crate) fn upstream_filmcraft_rev(manifest_text: &str) -> Result<String, String> {
    let revs = upstream_git_revs(manifest_text, &app_url(film_app()?));
    match revs.len() {
        1 => revs.into_iter().next().ok_or_else(|| "the pinned FilmCraft revision vanished".to_string()),
        0 => Err("the pinned EffectCraft names no FilmCraft revision".to_string()),
        many => Err(format!("the pinned EffectCraft names {many} FilmCraft revisions: one revision is the pin")),
    }
}

/// The revision the pinned EffectCraft's manifest pins each dependency from `url` at, by the name it gives the
/// dependency, with the package that name builds where it names another: how a Craft library package the
/// workspace pins beside the apps is given its own revision when the pin moves, the same way one copy per
/// package (plan §24) is kept, and how a name of EffectCraft's own that upstream takes from the libraries is
/// pinned as upstream pins it.
fn library_revs(upstream: &toml_edit::DocumentMut, url: &str) -> BTreeMap<String, (String, Option<String>)> {
    let mut revs = BTreeMap::new();
    let Some(dependencies) =
        upstream.get("workspace").and_then(toml_edit::Item::as_table).and_then(|workspace| workspace.get("dependencies")).and_then(toml_edit::Item::as_table)
    else {
        return revs;
    };
    for (name, entry) in dependencies {
        if entry.get("git").and_then(toml_edit::Item::as_str) == Some(url)
            && let Some(rev) = entry.get("rev").and_then(toml_edit::Item::as_str)
        {
            let package = entry.get("package").and_then(toml_edit::Item::as_str).map(str::to_string);
            revs.insert(name.to_string(), (rev.to_string(), package));
        }
    }
    revs
}

/// Whether the pinned EffectCraft's manifest names `name` among its workspace dependencies at all,
/// however it pins it: a name it never names is one the update writes no revision for.
fn upstream_has_dep_named(upstream: &toml_edit::DocumentMut, name: &str) -> bool {
    upstream
        .get("workspace")
        .and_then(toml_edit::Item::as_table)
        .and_then(|workspace| workspace.get("dependencies"))
        .and_then(toml_edit::Item::as_table)
        .is_some_and(|dependencies| dependencies.contains_key(name))
}

/// The line naming who wrote a generated table. Identical between runs, so a second run of the
/// generator on the same revision leaves the file byte for byte as it is.
const GENERATED_BY: &str = "# Written by tools/update-upstream.sh from the pinned EffectCraft; never edit by hand (AGENTS.md \u{a7}6, \u{a7}7).\n";

/// Point one `[workspace.dependencies]` entry at `url` at `rev`, building `package`, or with none the package
/// of the entry's own name, leaving any other key (its features, say) in place: those are CraftBridge's
/// choice. The package moves with the source, since a name upstream takes from another repository may build
/// a package of another name there, and Cargo finds none of the name itself. Cargo itself refuses a `path`,
/// a `branch` or a `tag` beside the pin's `git` and `rev`, and whatever source an entry does resolve to, the
/// lock check holds it to the pin. A newly written group of pins starts on a line of its own, so the
/// hand-written entries above it and the generated ones below read apart. An entry already there is edited
/// in place: replacing it through `Table::insert` would reset its key's formatting, and with it the comment
/// or blank line a person wrote above it, so a second run on the same revision would rewrite the file.
fn set_pin(deps: &mut toml_edit::Table, name: &str, url: &str, rev: &str, package: Option<&str>, blank_before: bool) {
    let point = |inline: &mut toml_edit::InlineTable| {
        inline.insert("git", toml_edit::Value::from(url.to_string()));
        inline.insert("rev", toml_edit::Value::from(rev.to_string()));
        match package {
            Some(package) => inline.insert("package", toml_edit::Value::from(package)),
            None => inline.remove("package"),
        };
        inline.set_dotted(false);
    };
    if let Some(existing) = deps.get_mut(name).and_then(toml_edit::Item::as_value_mut).and_then(toml_edit::Value::as_inline_table_mut) {
        point(existing);
        return;
    }
    let mut inline = toml_edit::InlineTable::new();
    point(&mut inline);
    deps.insert(name, toml_edit::Item::Value(toml_edit::Value::InlineTable(inline)));
    if blank_before && let Some(mut key) = deps.key_mut(name) {
        key.leaf_decor_mut().set_prefix("\n");
    }
}

/// Move one top-level table out of the upstream document into ours, replacing whatever was there;
/// when upstream holds none, ours goes too. The first explicit table inside carries the written-by line.
fn transplant(ours: &mut toml_edit::DocumentMut, upstream: &toml_edit::DocumentMut, key: &str) {
    let moved = upstream.get(key).cloned();
    match moved {
        Some(mut item) => {
            if let Some(table) = item.as_table_like_mut() {
                let first = table.iter().next().map(|(child, _)| child.to_string());
                if let Some(name) = first
                    && let Some(child) = table.get_mut(name.as_str()).and_then(toml_edit::Item::as_table_mut)
                {
                    child.decor_mut().set_prefix(format!("\n{GENERATED_BY}"));
                }
            }
            // The gate refuses `[]` on a type with its own `Index`, since it cannot tell the ones that
            // insert a missing key from the ones that panic on it; this is the insert toml_edit's `[]`
            // makes, written as one (AGENTS.md §3).
            *ours.as_table_mut().entry(key).or_insert(toml_edit::Item::None) = item;
        }
        None => {
            ours.as_table_mut().remove(key);
        }
    }
}

/// The profiles of the pinned EffectCraft's manifest that move whole into ours. `release` is what the
/// shipped libraries are built with. `dev` is what every `cargo test` is built with: it optimises
/// EffectCraft's and FilmCraft's pixel and codec crates even in debug, so a test here runs them as
/// EffectCraft's own tests do instead of unoptimised. Each is copied with upstream's own comments, so a
/// setting keeps its reason beside it, but for those [`transplant_profile`] leaves out.
const GENERATED_PROFILES: &[&str] = &["dev", "release"];

/// A part of `rust/Cargo.toml` that [`regenerate`] writes, by the name every message gives it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Part {
    /// The whole file as the TOML writer prints it back before any table is written. It keeps every byte
    /// of a file in the form it prints, but not of every form it reads: a byte-order mark, CRLF line
    /// endings, a value with no newline after it at the end of the file, or a dotted key written apart from
    /// the others of its table, among them, come back in its own form, so reading a file and writing it
    /// can change bytes no table holds.
    Layout,
    /// The EffectCraft and FilmCraft pins in `[workspace.dependencies]`.
    Pins,
    /// The `[patch]` tables.
    Patch,
    /// One of the [`GENERATED_PROFILES`].
    Profile(&'static str),
}

impl Part {
    pub(crate) fn name(self) -> String {
        match self {
            Self::Layout => "the layout".to_string(),
            Self::Pins => "the pins".to_string(),
            Self::Patch => "[patch]".to_string(),
            Self::Profile(profile) => format!("[profile.{profile}]"),
        }
    }
}

/// What [`regenerate`] wrote: the manifest's new text, and each [`Part`] whose writing changed a byte of
/// it, in the order the parts are written. The record is kept as the text is written, starting from the
/// text it was given, so it lists a part whenever the text it ends with differs from that one.
#[derive(Debug)]
pub(crate) struct Regenerated {
    pub(crate) text: String,
    pub(crate) parts: Vec<Part>,
}

impl Regenerated {
    /// `part` has just been written into `document`: record it when that changed the text.
    fn note(&mut self, part: Part, document: &toml_edit::DocumentMut) {
        let now = document.to_string();
        if now != self.text {
            self.text = now;
            self.parts.push(part);
        }
    }
}

/// Where the table that prints first in `table` and its sub-tables is: its position in the file and its
/// keys down from `table`. Upstream writes `[profile.dev.package."*"]` above `[profile.dev]` itself, and a
/// table prints in the order of its position, whatever it holds.
fn first_printed(table: &toml_edit::Table) -> Option<(isize, Vec<String>)> {
    let own = table.position().map(|position| (position, Vec::new()));
    let children = table.iter().filter_map(|(key, item)| {
        let (position, mut path) = first_printed(item.as_table()?)?;
        path.insert(0, key.to_string());
        Some((position, path))
    });
    own.into_iter().chain(children).min_by_key(|(position, _)| *position)
}

/// Put `prefix` before the header of the sub-table of `table` that `path` names.
fn set_prefix_at(table: &mut toml_edit::Table, path: &[String], prefix: &str) {
    match path.split_first() {
        None => table.decor_mut().set_prefix(prefix),
        Some((key, rest)) => {
            if let Some(child) = table.get_mut(key).and_then(toml_edit::Item::as_table_mut) {
                set_prefix_at(child, rest, prefix);
            }
        }
    }
}

/// What a comment's prose writes as a file's name is written and is none: a host, or an abbreviation.
const NO_FILES: [&str; 5] = ["crates.io", "docs.rs", "github.com", "e.g", "i.e"];

/// The files `passage` names, as paths: each word whose last part ends as a file's name does (`.md`,
/// `.toml`), but for a URL's and [`NO_FILES`].
fn files_named(passage: &str) -> impl Iterator<Item = &str> {
    let ends_as_a_file = |path: &str| {
        path.rsplit('/').next().and_then(|name| name.rsplit_once('.')).is_some_and(|(_, extension)| {
            extension.len() <= 5
                && extension.starts_with(|first: char| first.is_ascii_lowercase())
                && extension.chars().all(|character| character.is_ascii_lowercase() || character.is_ascii_digit())
        })
    };
    passage
        .split_whitespace()
        .filter(|word| !word.contains("://"))
        .flat_map(|word| word.split(|character: char| !(character.is_ascii_alphanumeric() || "_-./".contains(character))))
        .map(|word| word.trim_end_matches('.').trim_start_matches("./"))
        .filter(move |word| ends_as_a_file(word) && !NO_FILES.contains(word))
}

/// Whether `passage` names the profile `profile`. A name with a `-` or a `_` is no word of prose, so it counts
/// wherever it stands; one that may be a plain word (`test`) counts only as code between backquotes or beside
/// the word `profile` (`--profile test`, `[profile.test]`, the test profile).
fn names_profile(passage: &str, profile: &str) -> bool {
    let words = |text: &str| -> Vec<String> {
        text.split(|character: char| !(character.is_alphanumeric() || "_-".contains(character))).filter(|word| !word.is_empty()).map(str::to_string).collect()
    };
    let named = |text: &str| words(text).iter().any(|word| word == profile);
    let beside = |one: &str, other: &str| one == profile && other.trim_start_matches('-').eq_ignore_ascii_case("profile");
    let all = words(passage);
    named(passage)
        && (profile.contains(['-', '_'])
            || passage.split('`').skip(1).step_by(2).any(named)
            || all.iter().zip(all.iter().skip(1)).any(|(one, next)| beside(one, next) || beside(next, one)))
}

/// Drops from every comment it visits each passage `absent` answers for. A passage is the comment lines up to
/// one that ends a sentence, a blank line or the comment's end, so a sentence wrapped over several lines goes
/// or stays whole, and one written straight above or below it is judged on its own.
struct Comments<'a> {
    absent: &'a dyn Fn(&str) -> bool,
}

impl Comments<'_> {
    /// `text`, the comments and blank lines around a table, a key or a value, without the passages that go.
    fn kept(&self, text: &str) -> String {
        let (mut kept, mut passage) = (String::new(), String::new());
        for line in text.split_inclusive('\n') {
            let words = line.trim().trim_start_matches('#').trim();
            if words.is_empty() {
                self.settle(&mut passage, &mut kept);
                kept.push_str(line);
                continue;
            }
            passage.push_str(line);
            if words.trim_end_matches(['"', '\'', '`', ')']).ends_with(['.', '!', '?']) {
                self.settle(&mut passage, &mut kept);
            }
        }
        self.settle(&mut passage, &mut kept);
        kept
    }

    /// End `passage`: into `kept` it goes, unless it speaks of what is absent. It is judged as one line, since
    /// what it names may be wrapped over two.
    fn settle(&self, passage: &mut String, kept: &mut String) {
        let ended = std::mem::take(passage);
        if !(self.absent)(&ended.lines().map(|line| line.trim().trim_start_matches('#').trim()).collect::<Vec<_>>().join(" ")) {
            kept.push_str(&ended);
        }
    }

    fn read(&self, decor: &mut toml_edit::Decor) {
        if let Some(prefix) = decor.prefix().and_then(toml_edit::RawString::as_str).map(|prefix| self.kept(prefix)) {
            decor.set_prefix(prefix);
        }
        if let Some(suffix) = decor.suffix().and_then(toml_edit::RawString::as_str).map(|suffix| self.kept(suffix)) {
            decor.set_suffix(suffix);
        }
    }
}

impl VisitMut for Comments<'_> {
    fn visit_table_mut(&mut self, table: &mut toml_edit::Table) {
        self.read(table.decor_mut());
        visit_mut::visit_table_mut(self, table);
    }

    fn visit_table_like_kv_mut(&mut self, mut key: toml_edit::KeyMut<'_>, item: &mut toml_edit::Item) {
        self.read(key.leaf_decor_mut());
        visit_mut::visit_table_like_kv_mut(self, key, item);
    }

    fn visit_value_mut(&mut self, value: &mut toml_edit::Value) {
        self.read(value.decor_mut());
        visit_mut::visit_value_mut(self, value);
    }

    fn visit_array_mut(&mut self, array: &mut toml_edit::Array) {
        if let Some(trailing) = array.trailing().as_str().map(|trailing| self.kept(trailing)) {
            array.set_trailing(trailing);
        }
        visit_mut::visit_array_mut(self, array);
    }
}

/// One profile moves whole, its `package` overrides with it: it lives under `[profile]`, whose other
/// tables (`dev-full`, a debugger's profile, say) stay ours. The `[profile]` parent is created implicit
/// when ours has none, so only the profiles' own headers print, exactly as upstream writes them.
///
/// Upstream's comments move with it, but for each passage ([`Comments`]) that names another profile of
/// upstream's, which the update does not copy, or a file `held`, the repository's files, does not list, by its
/// path from the root or from `rust/`: both send the reader of `rust/Cargo.toml` to what is not here.
fn transplant_profile(ours: &mut toml_edit::DocumentMut, upstream: &toml_edit::DocumentMut, name: &str, held: &[String]) {
    let profiles = upstream.get("profile").and_then(toml_edit::Item::as_table_like);
    let moved = profiles.and_then(|profiles| profiles.get(name)).cloned();
    match moved {
        Some(mut profile) => {
            let left: Vec<&str> =
                profiles.into_iter().flat_map(toml_edit::TableLike::iter).map(|(known, _)| known).filter(|known| !GENERATED_PROFILES.contains(known)).collect();
            let holds = |file: &str| held.iter().any(|known| known == file || known.strip_prefix("rust/") == Some(file));
            let absent = |passage: &str| left.iter().any(|profile| names_profile(passage, profile)) || files_named(passage).any(|file| !holds(file));
            Comments { absent: &absent }.visit_item_mut(&mut profile);
            if let Some(table) = profile.as_table_mut() {
                let path = first_printed(table).map(|(_, path)| path).unwrap_or_default();
                set_prefix_at(table, &path, &format!("\n{GENERATED_BY}"));
            }
            if !ours.get("profile").is_some_and(toml_edit::Item::is_table) {
                let mut parent = toml_edit::Table::new();
                parent.set_implicit(true);
                *ours.as_table_mut().entry("profile").or_insert(toml_edit::Item::None) = toml_edit::Item::Table(parent);
            }
            if let Some(parent) = ours.get_mut("profile").and_then(toml_edit::Item::as_table_mut) {
                *parent.entry(name).or_insert(toml_edit::Item::None) = profile;
            }
        }
        None => {
            if let Some(parent) = ours.get_mut("profile").and_then(toml_edit::Item::as_table_like_mut) {
                parent.remove(name);
                if parent.is_empty() {
                    ours.as_table_mut().remove("profile");
                }
            }
        }
    }
}

/// Write what `tools/update-upstream.sh` writes for one revision into the manifest text: the pins, and
/// the `[patch]` table and the [`GENERATED_PROFILES`] copied from the upstream manifest, recording each
/// part whose writing changed a byte. Everything else in the file is kept byte for byte when it is in the
/// form the TOML writer prints; another form comes back in that one, recorded as [`Part::Layout`]. `held` is
/// the repository's files, which decide only which of upstream's comments the profiles keep
/// ([`transplant_profile`]).
pub(crate) fn regenerate(ours: &str, upstream_manifest: &str, effectcraft_rev: &str, filmcraft_rev: &str, held: &[String]) -> Result<Regenerated, String> {
    let mut document = ours.parse::<toml_edit::DocumentMut>().map_err(|error| format!("rust/Cargo.toml does not parse: {error}"))?;
    let upstream = upstream_manifest.parse::<toml_edit::DocumentMut>().map_err(|error| format!("the upstream Cargo.toml does not parse: {error}"))?;
    let mut written = Regenerated { text: ours.to_string(), parts: Vec::new() };
    written.note(Part::Layout, &document);
    let effects_url = app_url(effectcraft_app()?);
    let film_url = app_url(film_app()?);
    let dependencies = document
        .as_table_mut()
        .get_mut("workspace")
        .and_then(toml_edit::Item::as_table_mut)
        .and_then(|workspace| workspace.get_mut("dependencies"))
        .and_then(toml_edit::Item::as_table_mut)
        .ok_or("rust/Cargo.toml: [workspace.dependencies] is missing or is not a table")?;
    for (at, name) in EFFECTCRAFT_CRATES.iter().enumerate() {
        set_pin(dependencies, name, &effects_url, effectcraft_rev, None, at == 0);
    }
    for (at, name) in core_named_upstream().iter().enumerate() {
        set_pin(dependencies, name, &film_url, filmcraft_rev, None, at == 0);
    }
    // A Craft library package the workspace pins beside the two apps moves to the revision the pinned
    // EffectCraft pins that package at, per package: one name at one revision (§7's one copy), and a
    // leftover revision is what the rules check refuses. A pin upstream names nothing for is a finding;
    // a pin upstream does not name at all is left as it is, since the update writes no revision for it.
    // A name of EffectCraft's own that upstream takes from the libraries is pinned there the same way, with
    // the package upstream names for it.
    let library = library_url();
    let wanted = library_revs(&upstream, &library);
    let unmovable: Vec<String> = dependencies
        .iter()
        .filter(|(_, item)| item.get("git").and_then(toml_edit::Item::as_str) == Some(library.as_str()))
        .filter(|(name, _)| !wanted.contains_key(&**name) && upstream_has_dep_named(&upstream, name))
        .map(|(name, _)| name.to_string())
        .collect();
    if !unmovable.is_empty() {
        return Err(format!(
            "rust/Cargo.toml: a Craft library pin the update cannot move: {}; the pinned EffectCraft names {} in its own dependencies with no Craft library revision to move it to",
            unmovable.join(", "),
            unmovable.first().map(String::as_str).unwrap_or("one")
        ));
    }
    for (name, (rev, package)) in wanted.iter() {
        if dependencies.contains_key(name) {
            set_pin(dependencies, name, &library, rev, package.as_deref(), false);
        }
    }
    written.note(Part::Pins, &document);
    transplant(&mut document, &upstream, "patch");
    written.note(Part::Patch, &document);
    for name in GENERATED_PROFILES {
        transplant_profile(&mut document, &upstream, name, held);
        written.note(Part::Profile(name), &document);
    }
    Ok(written)
}

/// Flatten one generated table into named entries: `[patch]` becomes one entry per source-and-crate
/// (`crates-io.egui`), `[profile.release]` one per key (`lto`), `[profile.dev]` one per key and per
/// package override (`opt-level`, `package.effectcraft-raster`). A whole missing table shows up as its
/// entries all missing, so every finding names the entry a reader can act on.
fn flatten_entries(table: Option<&toml::Value>) -> BTreeMap<String, toml::Value> {
    let mut entries = BTreeMap::new();
    let Some(table) = table.and_then(toml::Value::as_table) else { return entries };
    for (key, child) in table {
        match child.as_table() {
            Some(inner) => {
                for (name, entry) in inner {
                    entries.insert(format!("{key}.{name}"), entry.clone());
                }
            }
            _ => {
                entries.insert(key.clone(), child.clone());
            }
        }
    }
    entries
}

/// Do the generated tables of ours hold exactly what the generator writes, and does each pin build the
/// package the generator writes for it? Compared as data, entry by entry, so the entries themselves are
/// checked and only the entries: an added, dropped or changed patch line, a profile key out of step with
/// upstream, or a pin building another package than the update writes, which the lock check alone would take
/// at its word, is a finding named by entry; whitespace is not.
pub(crate) fn generated_table_errors(ours: &str, regenerated: &str) -> Vec<String> {
    let (Ok(ours), Ok(written)) = (toml::from_str::<toml::Value>(ours), toml::from_str::<toml::Value>(regenerated)) else {
        return vec!["rust/Cargo.toml does not parse".to_string()];
    };
    let read = |value: &toml::Value, table: &str, sub: &str| -> Option<toml::Value> {
        let top = value.get(table)?;
        Some(if sub.is_empty() { top.clone() } else { top.get(sub)?.clone() })
    };
    let list = |names: &[String]| -> String { names.join(", ") };
    let mut errors = Vec::new();
    let tables = std::iter::once(("patch", "", Part::Patch)).chain(GENERATED_PROFILES.iter().map(|profile| ("profile", *profile, Part::Profile(profile))));
    for (table, sub, part) in tables {
        let name = part.name();
        let mine = flatten_entries(read(&ours, table, sub).as_ref());
        let theirs = flatten_entries(read(&written, table, sub).as_ref());
        let extra: Vec<String> = mine.keys().filter(|entry| !theirs.contains_key(entry.as_str())).cloned().collect();
        let missing: Vec<String> = theirs.keys().filter(|entry| !mine.contains_key(entry.as_str())).cloned().collect();
        let changed: Vec<String> = mine
            .iter()
            .filter(|(entry, value)| theirs.get(entry.as_str()).is_some_and(|theirs| theirs != *value))
            .map(|(entry, _)| entry.to_string())
            .collect();
        if extra.is_empty() && missing.is_empty() && changed.is_empty() {
            continue;
        }
        let mut clauses = Vec::new();
        if !extra.is_empty() {
            clauses.push(format!("it adds {} that the script does not write", list(&extra)));
        }
        if !missing.is_empty() {
            clauses.push(format!("it lacks {}", list(&missing)));
        }
        if !changed.is_empty() {
            clauses.push(format!("it spells {} differently from upstream", list(&changed)));
        }
        errors.push(format!(
            "rust/Cargo.toml: {name} is not what tools/update-upstream.sh writes for the pinned upstream: {}; run tools/update-upstream.sh",
            clauses.join("; ")
        ));
    }
    // Both lists name the same pins in the same order, so each pin's two packages stand side by side.
    for ((name, mine), (_, theirs)) in package_of_each_pin(&ours).into_iter().zip(package_of_each_pin(&written)) {
        if mine != theirs {
            errors.push(format!(
                "rust/Cargo.toml: [workspace.dependencies].{name} builds the package {mine}, where tools/update-upstream.sh pins it to build {theirs}: run tools/update-upstream.sh"
            ));
        }
    }
    errors
}

/// One `[[package]]` of `rust/Cargo.lock`: name and, when it has one, source.
struct Locked {
    name: String,
    source: Option<String>,
}

/// The packages of one lock file, `what` naming it in a message.
fn lock_packages(lock: &str, what: &str) -> Result<Vec<Locked>, String> {
    let document: toml::Value = toml::from_str(lock).map_err(|error| format!("{what} does not parse: {error}"))?;
    let packages = document.get("package").and_then(toml::Value::as_array).ok_or_else(|| format!("{what} has no [[package]] entries"))?;
    packages
        .iter()
        .map(|package| {
            let name = package.get("name").and_then(toml::Value::as_str).ok_or_else(|| format!("a {what} package has no name"))?;
            Ok(Locked { name: name.to_string(), source: package.get("source").and_then(toml::Value::as_str).map(str::to_string) })
        })
        .collect()
}

/// The source string a git dependency on `url` at `rev` names before the `#`: exactly this way, Cargo
/// spells it, with the resolved commit as the fragment after.
fn pinned_source(url: &str, rev: &str) -> String {
    format!("git+{url}?rev={rev}")
}

/// The commit Cargo builds for the EffectCraft pin: what `rust/Cargo.lock` records after the `#` of the
/// pinned source. It is the full commit id whatever spelling the manifest gives the pin, in full or
/// abbreviated, so what is read from it follows the commit and not the spelling. One commit or an
/// error: none means nothing builds against the pin, and two are what [`lock_pin_errors`] refuses.
pub(crate) fn locked_effectcraft_commit(lock: &str, pin: &Pin) -> Result<String, String> {
    let source = format!("{}#", pinned_source(&app_url(effectcraft_app()?), &pin.effectcraft_rev));
    let commits: BTreeSet<String> = lock_packages(lock, "rust/Cargo.lock")?
        .into_iter()
        .filter_map(|package| package.source.as_deref().and_then(|locked| locked.strip_prefix(&source)).map(str::to_string))
        .collect();
    let mut commits = commits.into_iter();
    match (commits.next(), commits.next()) {
        (Some(commit), None) => Ok(commit),
        (None, _) => Err(format!("rust/Cargo.lock has no package from {source}<commit>: nothing builds against the EffectCraft pin")),
        (Some(first), Some(second)) => Err(format!("rust/Cargo.lock builds the EffectCraft pin at two commits, {first} and {second}")),
    }
}

/// The sources the pinned upstream's own lock resolves each crate name to, whole: what the lock check
/// holds every FilmCraft and Craft library package to. Upstream's lock is the authority on which
/// revisions of those repositories the pin builds — FilmCraft names a `craft-media` revision of its own,
/// and only the lock says so — and on which commit each revision is.
fn upstream_sources(upstream_lock: &str) -> Result<BTreeMap<String, BTreeSet<String>>, String> {
    let mut sources: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
    for package in lock_packages(upstream_lock, "the pinned EffectCraft's Cargo.lock")? {
        if let Some(source) = package.source {
            sources.entry(package.name).or_default().insert(source);
        }
    }
    Ok(sources)
}

/// What a lock message says a package resolves to.
fn shown_source(source: Option<&str>) -> String {
    source.map_or_else(|| "a local path".to_string(), |source| format!("its source {source}"))
}

/// Check every Craft-family package of `rust/Cargo.lock` against the pin. Sources are compared whole,
/// so the commit after the `#` is checked as well as the revision before it: Cargo builds the commit the
/// lock records, whatever the `rev` says. An EffectCraft crate comes from the pinned official revision
/// at `effectcraft_commit`. A FilmCraft or Craft library crate comes from a source `upstream` (the pinned
/// upstream's own lock, [`upstream_sources`]) resolves that crate to, or — for a crate upstream does not
/// use — once, from a source upstream resolves for the crate's repository: so the only second copy of a
/// library crate the gate passes is one upstream's own lock carries, which is what the duplicate rule's
/// exemption relies on. Every package of `pinned` ([`pinned_packages`]) must be in the lock at all, or nothing
/// builds against the pin.
pub(crate) fn lock_pin_errors(
    lock: &str,
    pin: &Pin,
    effectcraft_commit: &str,
    upstream: &BTreeMap<String, BTreeSet<String>>,
    pinned: &[String],
) -> Result<Vec<String>, String> {
    let packages = lock_packages(lock, "rust/Cargo.lock")?;
    let effects = effectcraft_app()?;
    let film = film_app()?;
    let effectcraft_source = format!("{}#{effectcraft_commit}", pinned_source(&app_url(effects), &pin.effectcraft_rev));
    let mut copies: BTreeMap<&str, usize> = BTreeMap::new();
    for package in &packages {
        *copies.entry(package.name.as_str()).or_default() += 1;
    }
    let mut errors = Vec::new();
    for package in &packages {
        let source = package.source.as_deref();
        let repository = match family(&package.name, source) {
            None => continue,
            Some(CraftFamily::App(app)) if app.noun == effects.noun => {
                if source != Some(effectcraft_source.as_str()) {
                    errors.push(format!(
                        "rust/Cargo.lock: {} must resolve to the pinned official revision {effectcraft_source}; it resolves to {}",
                        package.name,
                        shown_source(source)
                    ));
                }
                continue;
            }
            Some(CraftFamily::App(app)) if app.noun == film.noun => film.repository,
            Some(CraftFamily::Library) => layers::CRAFT_LIBRARY_REPOSITORY,
            Some(CraftFamily::App(app)) => {
                errors.push(format!(
                    "rust/Cargo.lock: {} comes from {}, which nothing has pinned yet: only the official EffectCraft and FilmCraft revisions may be built (AGENTS.md \u{a7}7)",
                    package.name,
                    app_url(app)
                ));
                continue;
            }
        };
        let (allowed, wanted): (BTreeSet<&str>, String) = match upstream.get(&package.name) {
            Some(own) => (own.iter().map(String::as_str).collect(), "a source the pinned EffectCraft's own lock resolves it to".to_string()),
            None if copies.get(package.name.as_str()) == Some(&1) => (
                upstream.values().flatten().map(String::as_str).filter(|candidate| layers::from_repository(candidate, repository)).collect(),
                format!("a https://{repository} source the pinned EffectCraft's own lock resolves"),
            ),
            None => (BTreeSet::new(), "one copy: the pinned EffectCraft's own lock carries no split of it".to_string()),
        };
        if !source.is_some_and(|source| allowed.contains(source)) {
            let listed: Vec<&str> = allowed.into_iter().collect();
            let among = if listed.is_empty() { String::new() } else { format!(" ({})", listed.join(", ")) };
            errors.push(format!("rust/Cargo.lock: {} must resolve to {wanted}{among}; it resolves to {}", package.name, shown_source(source)));
        }
    }
    let names: BTreeSet<String> = packages.iter().map(|package| package.name.clone()).collect();
    for name in pinned {
        if !names.contains(name) {
            errors.push(format!("rust/Cargo.lock has no {name}: nothing in the workspace depends on the pinned upstream (plan \u{a7}15 \"Pins\")"));
        }
    }
    Ok(errors)
}

/// The three carriers a Cargo configuration could use to build a copy of a pinned crate around the
/// pin: a `[patch]` table, the old `paths` key and a `[source]` replacement. None belongs in a
/// configuration: patches enter only through the generated tables of `rust/Cargo.toml`, which
/// `tools/update-upstream.sh` writes, and every configuration Cargo reads is refused the same way,
/// wherever it sits.
fn configuration_carriers(document: &toml::Value, name: &str) -> Vec<String> {
    let mut errors = Vec::new();
    // Cargo reads a `[patch]` table and the old `paths` key from its configuration as well as from a
    // manifest, and either would stand between the build and the pinned EffectCraft.
    if document.get("patch").is_some() {
        errors.push(format!(
            "{name}: [patch] redirects a crate around the pinned upstream: the generated tables of rust/Cargo.toml are the one place patches live"
        ));
    }
    if document.get("paths").is_some() {
        errors.push(format!("{name}: paths overrides a crate with a local folder, which would stand between the build and the pinned upstream"));
    }
    // A `[source]` replacement (what `cargo vendor` asks for) builds a directory's or another
    // registry's copy of every crate of a source while Cargo.lock still names the official one, so
    // neither the lock check nor cargo-deny's sources check could see a changed EffectCraft behind it.
    if document.get("source").is_some() {
        errors.push(format!(
            "{name}: [source] replaces where Cargo takes crates from while the lock still names the official source, so a changed copy of the pinned upstream would build unseen"
        ));
    }
    errors
}

/// The variables of `environment` that Cargo reads as one of the three carriers: `CARGO_SOURCE_…`,
/// `CARGO_PATCH_…` and `CARGO_PATHS` are Cargo's own spelling of `source.…`, `patch.…` and `paths`.
/// The pinned stable Cargo builds a whole table out of the environment once nightly features are
/// unlocked (`RUSTC_BOOTSTRAP=1` with `CARGO_UNSTABLE_ADVANCED_ENV`), and then a `[source]` replacement
/// that sits in no file builds a changed copy behind a lock that still names the official source. The
/// gate hands one environment to every stage, so each such variable is refused, unlocked or not.
fn environment_carriers(environment: impl IntoIterator<Item = (std::ffi::OsString, std::ffi::OsString)>) -> Vec<String> {
    let mut names: Vec<String> = environment.into_iter().filter_map(|(name, _)| name.into_string().ok()).collect();
    names.sort();
    names
        .into_iter()
        .filter_map(|name| {
            let carrier = if name.starts_with("CARGO_SOURCE_") {
                "[source]"
            } else if name.starts_with("CARGO_PATCH_") {
                "[patch]"
            } else if name == "CARGO_PATHS" {
                "paths"
            } else {
                return None;
            };
            Some(format!(
                "the environment's {name}: Cargo reads it as {carrier} configuration, which would build another copy around the pinned upstream: unset it"
            ))
        })
        .collect()
}

/// The one table of the switches the gate refuses, read by this rule and by `tools/env.sh`.
const SWITCH_TABLE: &str = "tools/refused-switches.tsv";

/// One line of [`SWITCH_TABLE`] as this rule reads it: the Cargo configuration key that writes the switch
/// (dotted, `*` standing for any one name at that level; empty for an environment-only switch), the names
/// a committed `rust/.cargo/config.toml` may still set under that key (`-`: none), and the reason the
/// table carries. The line's variables are `tools/env.sh`'s to refuse; this reader only holds them to the
/// form both readers match alike. Every field is filled, dashes and all, because a shell `read` over a
/// tab-separated line collapses empty fields.
struct Switch {
    key: Vec<String>,
    tree_ok: Vec<String>,
    why: String,
}

/// The one table of refused switches, read from the repository. The table is the gate's own data: no
/// official tool reads it, so these few lines are its whole reader, and `tools/env.sh` reads the same file
/// for the environment side. A broken line fails rather than skips,
/// because a skipped line would let through the very switch it was written to refuse; and a variable is
/// written in the one form both readers match alike — capitals, digits and underscores, with at most one
/// `*` — since a shell glob reads `?` and `[` where this reader reads them as letters.
fn refused_switches(root: &Path) -> Result<Vec<Switch>, String> {
    let source = std::fs::read_to_string(root.join(SWITCH_TABLE)).map_err(|error| format!("{SWITCH_TABLE}: cannot be read: {error}"))?;
    let mut table = Vec::new();
    for (number, line) in source.lines().enumerate() {
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let fields: Vec<&str> = line.split('\t').collect();
        let Ok([key, variables, tree_ok, why]) = <[&str; 4]>::try_from(&fields[..]) else {
            return Err(format!(
                "{SWITCH_TABLE}: line {} holds {} tab-separated fields, not four: the switch it refuses cannot be trusted",
                number + 1,
                fields.len()
            ));
        };
        let dashed = |field: &str| -> Vec<String> { if field == "-" { Vec::new() } else { field.split_whitespace().map(str::to_string).collect() } };
        let variables = dashed(variables);
        if (key == "-" && variables.is_empty()) || why.is_empty() {
            return Err(format!(
                "{SWITCH_TABLE}: line {} names neither a key nor a variable, or carries no reason: a dead line would let its switch pass unrefused",
                number + 1
            ));
        }
        if let Some(odd) = variables
            .iter()
            .find(|pattern| pattern.matches('*').count() > 1 || !pattern.chars().all(|c| c.is_ascii_uppercase() || c.is_ascii_digit() || c == '_' || c == '*'))
        {
            return Err(format!(
                "{SWITCH_TABLE}: line {}: `{odd}` is no variable name both readers match alike: capitals, digits, `_` and one `*` at most",
                number + 1
            ));
        }
        table.push(Switch {
            key: if key == "-" { Vec::new() } else { key.split('.').map(str::to_string).collect() },
            tree_ok: dashed(tree_ok),
            why: why.to_string(),
        });
    }
    if table.is_empty() {
        return Err(format!("{SWITCH_TABLE}: holds no switch line, so every refused switch would pass unrefused"));
    }
    Ok(table)
}

/// The keys a table key finds in one parsed configuration, spelled as the file spells them: `*` matches
/// any one name at that level, so dotted keys, inline tables and separate tables all arrive alike —
/// the same key is the same key however it is written, which is what Cargo compiles them to.
fn spelled_keys(value: &toml::Value, segments: &[String], path: &mut Vec<String>, found: &mut Vec<String>) {
    let Some((head, rest)) = segments.split_first() else {
        found.push(path.join("."));
        return;
    };
    let Some(table) = value.as_table() else { return };
    for (name, child) in table {
        if head != "*" && head != name {
            continue;
        }
        path.push(name.clone());
        if rest.is_empty() {
            found.push(path.join("."));
        } else {
            spelled_keys(child, rest, path, found);
        }
        path.pop();
    }
}

/// Does the value of the `xtask` alias still run the xtask package? The committed configuration keeps its
/// alias only while it does: `cargo xtask rules` is how a person runs the rule checks, and an alias
/// standing elsewhere (`xtask = "test --no-run"`, which reads `rules` as a test filter) would let those
/// checks pass having run nothing.
fn runs_xtask(value: &toml::Value) -> bool {
    let words: Vec<&str> = match value {
        toml::Value::String(line) => line.split_whitespace().collect(),
        toml::Value::Array(items) => items.iter().filter_map(toml::Value::as_str).collect(),
        _ => return false,
    };
    words.first() == Some(&"run") && words.windows(2).any(|pair| matches!(pair, ["--package" | "-p", "xtask"]))
}

/// The refused switches written as keys in one parsed configuration, each named by file and key with
/// the reason of the first table line that names it: a catch-all line (`target.*.*`, `env.*`) after the
/// lines for the keys it shares a table with refuses the rest of that table without naming a key twice.
/// `committed` marks the repository's own configuration, which may keep the names its line lists as
/// `tree_ok` — the names it holds today, nothing more — and keeps them nowhere else: an include reaches no
/// further than the file that includes it.
fn switch_errors(document: &toml::Value, name: &str, table: &[Switch], committed: bool) -> Vec<String> {
    let mut errors = Vec::new();
    let mut judged: BTreeSet<String> = BTreeSet::new();
    for switch in table.iter().filter(|switch| !switch.key.is_empty()) {
        let mut found = Vec::new();
        spelled_keys(document, &switch.key, &mut Vec::new(), &mut found);
        for key in found {
            if !judged.insert(key.clone()) {
                continue;
            }
            let leaf = key.rsplit('.').next().unwrap_or(&key);
            if committed && switch.tree_ok.iter().any(|ok| ok == leaf) {
                if key == "alias.xtask" && !document.get("alias").and_then(|aliases| aliases.get("xtask")).is_some_and(runs_xtask) {
                    errors.push(format!("{name}: {key} must run the xtask package, or `cargo xtask rules` checks nothing"));
                }
                continue;
            }
            errors.push(format!("{name}: {key} {}", switch.why));
        }
    }
    errors
}

/// The Cargo configuration of one folder whose `.cargo` Cargo probes: `.cargo/config` when it is
/// there, because Cargo reads it instead of `.cargo/config.toml`, and `.cargo/config.toml` otherwise.
fn configuration_of(folder: &Path) -> Option<PathBuf> {
    let legacy = folder.join(".cargo/config");
    if legacy.is_file() {
        return Some(legacy);
    }
    let modern = folder.join(".cargo/config.toml");
    modern.is_file().then_some(modern)
}

/// The configuration inside a cargo home: `config` when it is there, as beside any other folder
/// the legacy name wins, and `config.toml` otherwise — the two files Cargo reads in the home
/// itself, where its caches live, not under a `.cargo` folder again.
fn configuration_in_home(home: &Path) -> Option<PathBuf> {
    let legacy = home.join("config");
    if legacy.is_file() {
        return Some(legacy);
    }
    let modern = home.join("config.toml");
    modern.is_file().then_some(modern)
}

/// The cargo home Cargo reads for a build it runs in `cwd`: `cargo_home` (the value of `$CARGO_HOME`)
/// when it names one, resolved against `cwd` as Cargo resolves a relative one, and `.cargo` in the
/// `home` folder (`$HOME`) otherwise; nothing names one when neither is set. The gate runs every cargo
/// command in `rust/`, so that is the folder a relative `$CARGO_HOME` lies in, wherever the rules run.
fn cargo_home(cargo_home: Option<std::ffi::OsString>, home: Option<std::ffi::OsString>, cwd: &Path) -> Option<PathBuf> {
    match cargo_home {
        Some(named) if !named.is_empty() => Some(cwd.join(named)),
        _ => home.filter(|home| !home.is_empty()).map(|home| PathBuf::from(home).join(".cargo")),
    }
}

/// One `include` entry of a configuration: the path it names and whether Cargo may miss it. An entry
/// is a path or a `{ path = ..., optional = ... }` table; a table that names no path stops Cargo
/// itself, so it stops here too.
fn include_entry(value: &toml::Value) -> Option<(String, bool)> {
    match value {
        toml::Value::String(path) => Some((path.clone(), false)),
        toml::Value::Table(entry) => entry
            .get("path")
            .and_then(toml::Value::as_str)
            .map(|path| (path.to_string(), entry.get("optional").and_then(toml::Value::as_bool).unwrap_or(false))),
        _ => None,
    }
}

/// The files one configuration pulls in through Cargo's `include` key, resolved the way Cargo
/// resolves them: a relative path lies beside the file that includes it, and only `.toml` files are
/// configurations at all. A missing include that is not optional breaks Cargo's own read of the
/// build, so the finding says the configuration cannot be checked rather than pass it unseen.
fn included_by(file: &Path, document: &toml::Value, errors: &mut Vec<String>) -> Vec<PathBuf> {
    let Some(includes) = document.get("include") else { return Vec::new() };
    let name = file.display();
    let entries: Vec<&toml::Value> = match includes {
        toml::Value::Array(items) => items.iter().collect(),
        other => vec![other],
    };
    let mut files = Vec::new();
    for entry in entries {
        let Some((text, optional)) = include_entry(entry) else {
            errors.push(format!("{name}: an include names no path, and Cargo stops on it before it reads anything else"));
            continue;
        };
        if !text.ends_with(".toml") {
            errors.push(format!("{name}: include of `{text}` is not a .toml file: Cargo reads no configuration that is not one"));
            continue;
        }
        let named = Path::new(&text);
        let path = if named.is_absolute() {
            named.to_path_buf()
        } else {
            match file.parent() {
                Some(parent) => parent.join(named),
                None => named.to_path_buf(),
            }
        };
        if path.is_file() {
            files.push(path);
        } else if !optional {
            errors.push(format!("{name}: include of `{text}` names no file: what Cargo would read for a build in rust/ is missing"));
        }
    }
    files
}

/// The configuration files Cargo reads for a build inside `root/rust`, before any `include`: the one
/// in `rust/` and in every folder above it, and the cargo home's — exactly the files Cargo probes,
/// in Cargo's own terms, so a carrier hidden in any of them is the finding it is in `rust/.cargo`.
fn configuration_files(root: &Path, home: Option<&Path>) -> Vec<PathBuf> {
    let mut files: Vec<PathBuf> = root.join("rust").ancestors().filter_map(configuration_of).collect();
    files.extend(home.and_then(configuration_in_home));
    files
}

/// Every Cargo configuration a build inside `rust/` reads, checked for the carriers and for the refused
/// switches written as keys: the files [`configuration_files`] names and, followed wherever it leads,
/// the files they `include`. A file reads once, so a cycle of includes ends where it begins. The other
/// ways Cargo takes configuration are closed elsewhere: the gate's own cargo commands carry no
/// `--config`; the environment is [`environment_carriers`]' for the carriers and `tools/env.sh`'s for
/// the table of switches; and a git `url.<base>.insteadOf` can redirect Cargo's own fetches only to
/// deliver the commits the lock names — which [`lock_pin_errors`] holds to official ones — because the
/// cache that decides which commits are official never reads the machine's git configuration
/// ([`Cache::command`]).
pub(crate) fn cargo_configuration_errors(root: &Path, home: Option<&Path>) -> Vec<String> {
    let mut errors = Vec::new();
    let table = match refused_switches(root) {
        Ok(table) => table,
        Err(error) => return vec![error],
    };
    // The committed configuration is the file this repository ships in `rust/.cargo`, and the only one
    // allowed the few keys it holds today (see [`switch_errors`]).
    let committed = configuration_of(&root.join("rust"));
    let mut read: BTreeSet<PathBuf> = BTreeSet::new();
    let mut queue = configuration_files(root, home);
    while let Some(file) = queue.pop() {
        if !read.insert(file.canonicalize().unwrap_or_else(|_| file.clone())) {
            continue;
        }
        let name = crate::report::shown(root, &file);
        let source = match std::fs::read_to_string(&file) {
            Ok(source) => source,
            Err(error) => {
                errors.push(format!("{name}: cannot be read: {error}"));
                continue;
            }
        };
        let document: toml::Value = match toml::from_str(&source) {
            Ok(document) => document,
            Err(error) => {
                errors.push(format!("{name}: does not parse as TOML: {error}; Cargo fails the build on it the same way"));
                continue;
            }
        };
        errors.extend(configuration_carriers(&document, &name));
        errors.extend(switch_errors(&document, &name, &table, committed.as_ref().is_some_and(|path| path == &file)));
        queue.extend(included_by(&file, &document, &mut errors));
    }
    errors
}

/// The directory holding the read-only git cache of the official EffectCraft. `tools/env.sh` exports
/// it; a bare `cargo xtask rules` that never set it gets the message naming that fix.
fn cache_dir() -> Result<PathBuf, String> {
    std::env::var_os("CRAFTBRIDGE_UPSTREAM_CACHE").map(PathBuf::from).filter(|path| path.is_absolute()).ok_or_else(|| {
        "CRAFTBRIDGE_UPSTREAM_CACHE is not set to an absolute path: run through tools/env.sh, which points it at the machine's read-only EffectCraft cache"
            .to_string()
    })
}

/// Is `rev` a commit id, in full or abbreviated, as git writes one? A branch, a tag or an expression such
/// as `main~3` resolves too, but to whatever it names on the day, so nothing that must keep naming one
/// commit is written that way.
pub(crate) fn is_commit_id(rev: &str) -> bool {
    !rev.is_empty() && rev.len() <= 40 && rev.bytes().all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
}

/// The pin's commit id, refused unless [`is_commit_id`]: the pin must not move.
pub(crate) fn commit_id(rev: &str) -> Result<(), String> {
    if is_commit_id(rev) {
        return Ok(());
    }
    Err(format!(
        "{rev} is no commit id: the EffectCraft pin names a commit of official main by its id, in full or abbreviated, never a branch, a tag or an expression that moves with one"
    ))
}

/// The machine's read-only git cache of official EffectCraft: a bare clone that fetches from the
/// official repository alone. The rule reads upstream's own manifest and lock from it, so a cache that
/// fetched from a fork would hold the workspace to a fork's tables; and it is where an official revision
/// is told from any other commit.
pub(crate) struct Cache(PathBuf);

impl Cache {
    /// The cache `tools/env.sh` names, as it stands.
    fn open() -> Result<Self, String> {
        Self::at(cache_dir()?)
    }

    /// The cache at `dir`, refused unless it is a bare clone of the official repository: the URL its
    /// fetches really use, after any `url.<base>.insteadOf` rewrite in its own configuration, must be the
    /// official one.
    pub(crate) fn at(dir: PathBuf) -> Result<Self, String> {
        Self::at_repository(dir, app_url(effectcraft_app()?))
    }

    /// The cache at `dir`, held to the same rule for the official repository at `official`.
    fn at_repository(dir: PathBuf, official: String) -> Result<Self, String> {
        if !dir.join("objects").is_dir() {
            return Err(format!("there is no upstream cache at {}", dir.display()));
        }
        let cache = Self(dir);
        let origin = cache.git(&["ls-remote", "--get-url", "origin"]).unwrap_or_default();
        if origin != official {
            return Err(format!(
                "the upstream cache at {} fetches from {}, not {official}: point CRAFTBRIDGE_UPSTREAM_CACHE at a bare clone of the official repository, or move it aside",
                cache.0.display(),
                if origin.is_empty() { "no origin" } else { origin.as_str() }
            ));
        }
        Ok(cache)
    }

    /// The cache `tools/env.sh` names, made first when this machine has none: an empty bare clone
    /// fetching from the official repository. A folder that is there already and is no cache is left
    /// alone and refused.
    pub(crate) fn create() -> Result<Self, String> {
        Self::create_at(cache_dir()?, app_url(effectcraft_app()?))
    }

    /// The cache of FilmCraft beside EffectCraft's, made first when this machine has none: the update
    /// reads FilmCraft's own files at the revisions EffectCraft names.
    pub(crate) fn create_film() -> Result<Self, String> {
        let app = film_app()?;
        let effectcraft = cache_dir()?;
        let dir = effectcraft.with_file_name(app.crates.trim_end_matches('-'));
        Self::create_at(dir, app_url(app))
    }

    /// The cache of the Craft libraries beside EffectCraft's, made first when this machine has none: the
    /// update reads a library's own files at the revisions an app's crates build it at.
    pub(crate) fn create_libraries() -> Result<Self, String> {
        let name = layers::CRAFT_LIBRARY_REPOSITORY.rsplit('/').next().unwrap_or(layers::CRAFT_LIBRARY_REPOSITORY);
        Self::create_at(cache_dir()?.with_file_name(name), library_url())
    }

    fn create_at(dir: PathBuf, official: String) -> Result<Self, String> {
        let empty = std::fs::read_dir(&dir).map(|mut entries| entries.next().is_none()).unwrap_or(true);
        if !dir.join("objects").is_dir() && empty {
            std::fs::create_dir_all(&dir).map_err(|error| format!("cannot create the upstream cache at {}: {error}", dir.display()))?;
            crate::git::run(Self::command(&dir), &["init", "--quiet", "--bare"])?;
            crate::git::run(Self::command(&dir), &["--git-dir=.", "remote", "add", "origin", &official])?;
        }
        Self::at_repository(dir, official)
    }

    /// Git started on the cache with the cache's own configuration the only one it reads. A
    /// `url.<base>.insteadOf` there would rewrite the official URL and fill the cache's main from anywhere,
    /// and that main is what decides which commits are official. The user's file and the system's file are
    /// refused by name; configuration carried by the environment, which outranks every file, is refused by
    /// [`crate::git`] starting git without the variables git lists, among them git's own environment
    /// configuration. The cache's own configuration, which [`Cache::at`] holds to the official URL, is all
    /// its git reads; a proxy still reaches git through the environment.
    fn command(dir: &Path) -> Command {
        let mut git = crate::git::command(dir);
        git.env("GIT_CONFIG_GLOBAL", "/dev/null").env("GIT_CONFIG_NOSYSTEM", "1");
        git
    }

    /// A git command on the cache itself: `--git-dir` names it, so a folder set inside some other
    /// repository is never taken for that repository.
    pub(crate) fn git(&self, args: &[&str]) -> Result<String, String> {
        let mut all = vec!["--git-dir=."];
        all.extend_from_slice(args);
        crate::git::run(Self::command(&self.0), &all).map(|out| String::from_utf8_lossy(&out).trim().to_string())
    }

    /// Bring official main into the cache. Forced, so the cache's main is upstream's as it stands: a
    /// commit upstream's main no longer reaches stops being an official revision here too.
    fn fetch_main(&self) -> Result<(), String> {
        self.git(&["fetch", "--quiet", "origin", "+refs/heads/main:refs/heads/main"]).map(drop)
    }

    /// The full commit of the official revision `rev`. Official means merged: official main reaches
    /// it. Being fetchable from the official URL proves nothing — GitHub serves any commit of the
    /// repository by its id, a pull request's head included, and so does Cargo's fetch — so a commit the
    /// cache holds for any other reason is refused.
    fn official_commit(&self, rev: &str) -> Result<String, String> {
        commit_id(rev)?;
        let full = self.git(&["rev-parse", "--verify", "--quiet", &format!("{rev}^{{commit}}")]).map_err(|_| {
            format!(
                "the upstream cache at {} holds no commit {rev}: tools/update-upstream.sh {rev} fetches official main into it, and a revision it still cannot find there is none of official main's",
                self.0.display()
            )
        })?;
        if !full.starts_with(rev) {
            return Err(format!("{rev} resolves to {full}, which it does not abbreviate: name the commit by its id"));
        }
        if self.git(&["for-each-ref", "--contains", &full, "--format=%(refname)", "refs/heads/main"])?.is_empty() {
            return Err(format!(
                "{rev} ({full}) is not on official main: only a commit storytold/effectcraft has merged is an official revision (AGENTS.md \u{a7}7), never a pull request's or another branch's"
            ));
        }
        Ok(full)
    }

    /// The full commit of the official revision `rev`, after fetching official main into the cache when it
    /// does not reach `rev` yet.
    pub(crate) fn official_commit_fetching(&self, rev: &str) -> Result<String, String> {
        match self.official_commit(rev) {
            Ok(full) => Ok(full),
            Err(_) => {
                self.fetch_main()?;
                self.official_commit(rev)
            }
        }
    }

    /// One file of `commit`, every byte of it: a reading by line numbers must not lose the blank lines a
    /// trimmed answer, as [`Cache::git`] gives, would drop from its start.
    pub(crate) fn text(&self, commit: &str, name: &str) -> Result<String, String> {
        crate::git::run(Self::command(&self.0), &["--git-dir=.", "show", &format!("{commit}:{name}")]).map(|out| String::from_utf8_lossy(&out).into_owned())
    }

    /// One file of `commit`.
    fn file(&self, commit: &str, name: &str) -> Result<String, String> {
        self.git(&["show", &format!("{commit}:{name}")])
            .map_err(|error| format!("cannot read {name} of the pinned EffectCraft from {}: {error}", self.0.display()))
    }
}

/// The revision text to write: the commit's id in full, `full`, whatever spelling the run was given, so
/// every pin a move writes reads the same way; or the tree's own spelling when it already names that commit,
/// in full or abbreviated. A rerun of the same revision, when the manifest names it by an abbreviated id, is
/// the same revision and must write the same bytes; spelling it in full instead would rewrite every pin and
/// churn the lock's source strings for no reason beyond a difference in id length.
fn rev_text(ours: &str, full: &str, cache: &Cache) -> String {
    match pins_from_manifest(ours) {
        Ok(pin) if cache.official_commit(&pin.effectcraft_rev).as_deref() == Ok(full) => pin.effectcraft_rev,
        _ => full.to_string(),
    }
}

/// Steps 1 and 2 of plan \u{a7}24, which `cargo xtask upstream update` takes first: fetch official main
/// into the cache when it does not reach `rev` yet, then write the pins, `[patch]`, `[profile.dev]`, `[profile.release]`
/// and the starting lock for that revision and let Cargo resolve the workspace on top of that lock. When
/// the tree already holds exactly what the revision writes, nothing is written: the lock then stays as
/// Cargo left it, rather than having CraftBridge's own crates resolved again against whatever the
/// registry offers on the day, so a second run on the same revision changes nothing. A tree that holds
/// the revision and its `[patch]` tables but not yet the profiles the script writes gets them, and keeps
/// its lock for the same reason ([`keeps_lock`]). The run's line comes back with the record of what it
/// wrote, which every later message about the run reads.
pub(crate) fn pin(turn: &crate::swap::Turn, rev: &str) -> Result<(String, Written), String> {
    // Before the cache is touched: a name that is no commit id neither makes a cache nor fetches.
    commit_id(rev)?;
    let cache = Cache::create()?;
    let full = cache.official_commit_fetching(rev)?;
    pin_from(turn, &cache, &full)
}

/// The manifest steps 1 and 2 write their tables into, as a path from the root.
pub(crate) const MANIFEST: &str = "rust/Cargo.toml";

/// The lock steps 1 and 2 start again from upstream's and have Cargo resolve, as a path from the root.
pub(crate) const LOCK: &str = "rust/Cargo.lock";

/// Every file steps 1 and 2 may write, the files their [`Written`] record names: among what the update holds
/// to `HEAD` before step 1 and puts back from there (`crate::update`), so a file they wrote that this list
/// left out would not be put back.
pub(crate) const PIN_FILES: [&str; 2] = [MANIFEST, LOCK];

/// What steps 1 and 2 wrote into the tree, as the rewrite recorded it. The pin's own line and the update's
/// closing line are both read from it, so neither can say that nothing changed after a rewrite, which
/// would hide the hand edit the rewrite just undid.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct Written {
    /// Each part of `rust/Cargo.toml` whose writing changed a byte, in the order they are written; none
    /// when no byte of the file changed.
    pub(crate) parts: Vec<Part>,
    /// Whether `rust/Cargo.lock` was started again from upstream's and resolved.
    pub(crate) seeded: bool,
}

impl Written {
    /// What the run wrote, in the words every message about it uses, or `None` when it wrote no byte.
    pub(crate) fn rewrote(&self) -> Option<String> {
        if self.parts.is_empty() {
            return None;
        }
        let parts: Vec<String> = self.parts.iter().map(|part| part.name()).collect();
        let lock = if self.seeded { format!(" and {LOCK}, started from upstream's and resolved") } else { String::new() };
        Some(format!("{MANIFEST} ({}){lock}", parts.join(", ")))
    }
}

/// The line steps 1 and 2 print for `written`, the pin spelt `spelling` and in full `full`.
fn pinned_line(spelling: &str, full: &str, filmcraft_rev: &str, written: &Written) -> String {
    match written.rewrote() {
        None => format!("{MANIFEST} already holds effectcraft {spelling} ({full}), filmcraft {filmcraft_rev} and their tables: nothing written"),
        Some(what) if written.seeded => format!("pinned effectcraft {spelling} ({full}), filmcraft {filmcraft_rev}: rewrote {what}"),
        Some(what) => {
            format!("rewrote {what} for effectcraft {spelling} ({full}); the pins and the [patch] tables name what they named, so {LOCK} is unchanged")
        }
    }
}

/// What [`pin`] writes for the official commit `full`, read from `cache`: apart from the
/// making and fetching of the machine's cache, so a test gives it a scratch one and reaches no network. Each of
/// the two files is replaced whole under `turn`, the update's (`crate::swap::Turn::write`), so a run stopped
/// while it writes leaves the file as it stood or as written, never cut short; Cargo's resolve then rewrites
/// the lock as Cargo writes it, and the update's put-back covers a run stopped there.
fn pin_from(turn: &crate::swap::Turn, cache: &Cache, full: &str) -> Result<(String, Written), String> {
    let root = turn.root();
    let upstream_manifest = cache.file(full, "Cargo.toml")?;
    let upstream_lock = cache.file(full, "Cargo.lock")?;
    let filmcraft_rev = upstream_filmcraft_rev(&upstream_manifest)?;
    let manifest_path = root.join(MANIFEST);
    let ours = std::fs::read_to_string(&manifest_path).map_err(|error| format!("cannot read {MANIFEST}: {error}"))?;
    let spelling = rev_text(&ours, full, cache);
    let regenerated = regenerate(&ours, &upstream_manifest, &spelling, &filmcraft_rev, &crate::hygiene::repository_files(root)?)?;
    let done = |written: Written| (pinned_line(&spelling, full, &filmcraft_rev, &written), written);
    // Decided on the bytes, not on the parts recorded: the file is left as it is only when not one byte
    // of it would change, and then the run says it wrote nothing.
    if regenerated.text == ours {
        return Ok(done(Written::default()));
    }
    turn.write(Path::new(MANIFEST), regenerated.text.as_bytes())?;
    let seeded = !keeps_lock(&ours, &regenerated.text, &spelling, &filmcraft_rev);
    let written = Written { parts: regenerated.parts, seeded };
    if !seeded {
        return Ok(done(written));
    }
    turn.write(Path::new(LOCK), upstream_lock.as_bytes())?;
    // Resolve CraftBridge's own crates on top of the copied lock (D-21): versions upstream locked
    // stay locked; only what CraftBridge adds beyond them resolves fresh.
    let output = crate::pin::cargo_in(&root.join("rust"))?
        .args(["metadata", "--format-version", "1"])
        .output()
        .map_err(|error| format!("cannot run cargo metadata: {error}"))?;
    if !output.status.success() {
        return Err(format!("cargo metadata failed while resolving the pin:\n{}", String::from_utf8_lossy(&output.stderr).trim()));
    }
    Ok(done(written))
}

/// Whether writing `written` over `ours` keeps the lock Cargo resolved on `ours`. While the pins and the
/// `[patch]` tables say what they said, what changed is a profile or the way a table is written, neither of
/// which Cargo's resolution reads, and seeding the lock again would resolve CraftBridge's own crates afresh
/// on the day. A pin or a patch that moved changes what resolves, and so does a pin that builds another
/// package at the same revision, so the lock starts again from upstream's.
fn keeps_lock(ours: &str, written: &str, effectcraft_rev: &str, filmcraft_rev: &str) -> bool {
    let patch = |text: &str| toml::from_str::<toml::Value>(text).ok().and_then(|document| document.get("patch").cloned());
    // Each dependency on a Craft app's or library's crate, by name, with all of it Cargo resolves: where it
    // comes from, its revision, and the package it builds, its own name's where it names none.
    let craft_pins = |text: &str| -> BTreeMap<String, (Option<String>, Option<String>, String)> {
        let document = toml::from_str::<toml::Value>(text).ok();
        let dependencies = document.as_ref().and_then(|document| document.get("workspace")).and_then(|workspace| workspace.get("dependencies"));
        dependencies
            .and_then(toml::Value::as_table)
            .into_iter()
            .flatten()
            .filter_map(|(name, entry)| {
                let value = |key: &str| entry.get(key).and_then(toml::Value::as_str).map(str::to_string);
                let git = value("git");
                family(name, git.as_deref()).map(|_| (name.clone(), (git, value("rev"), value("package").unwrap_or_else(|| name.clone()))))
            })
            .collect()
    };
    pins_from_manifest(ours).is_ok_and(|held| held.effectcraft_rev == effectcraft_rev && held.filmcraft_rev == filmcraft_rev)
        && patch(ours) == patch(written)
        && craft_pins(ours) == craft_pins(written)
}

/// A bare scratch repository fetching from official EffectCraft, holding nothing yet: the cache a test
/// builds an upstream's revisions in.
#[cfg(test)]
pub(crate) fn official_scratch(tag: &str) -> crate::scratch::Scratch {
    crate::git::bare_scratch(tag, &app_url(effectcraft_app().unwrap()))
}

/// Point a scratch cache's main at `commit`, which makes it an official revision there.
#[cfg(test)]
fn point_main_at(cache: &crate::scratch::Scratch, commit: &str) {
    crate::git::output(&cache.0, &["--git-dir=.", "update-ref", "refs/heads/main", commit]).unwrap();
}

/// A scratch cache whose official main holds one commit, `manifest` and a lock, and that commit's id.
#[cfg(test)]
fn pinned_cache(tag: &str, manifest: &str) -> (crate::scratch::Scratch, Cache, String) {
    let scratch = official_scratch(tag);
    let full = crate::git::commit_files(&scratch.0, None, "pinned", &[("Cargo.toml", manifest), ("Cargo.lock", "# upstream's lock\n")]);
    point_main_at(&scratch, &full);
    let cache = Cache::at(scratch.0.clone()).unwrap();
    (scratch, cache, full)
}

/// The `[patch]` entry the acceptance's own case deletes by hand, as upstream writes it: a crate named by
/// its path, beside a member with no dependencies, so Cargo resolves the workspace without the network.
#[cfg(test)]
const PATCHED: &str = "patched = { path = \"patched\" }\n";

/// The acceptance's own case: a tree on the revision a scratch official cache holds, whose `[patch]` table
/// was edited by hand after the script wrote it, with a lock standing for the one Cargo resolved on the edit.
#[cfg(test)]
pub(crate) struct HandEditedPatch {
    /// The cache, whose official main holds the revision.
    pub(crate) cache: crate::scratch::Scratch,
    /// The tree, the repository root of the run.
    pub(crate) tree: crate::scratch::Scratch,
    /// The revision in full; the manifest spells it by its first eight digits.
    pub(crate) full: String,
    /// `rust/Cargo.toml` as the script writes it for the revision.
    pub(crate) script: String,
}

/// A fresh [`HandEditedPatch`], its scratch folders named for `tag`.
#[cfg(test)]
pub(crate) fn hand_edited_patch(tag: &str) -> HandEditedPatch {
    let upstream = format!(
        "[workspace.dependencies]\nfilmcraft-codecs = {{ git = \"https://github.com/storytold/filmcraft\", rev = \"d5ead4ba\" }}\n\n[patch.crates-io]\n{PATCHED}"
    );
    let (cache, _, full) = pinned_cache(tag, &upstream);
    let ours = "[workspace]\nresolver = \"3\"\nmembers = [\"member\"]\n\n[workspace.dependencies]\n";
    let script = regenerate(ours, &upstream, full.get(..8).unwrap(), "d5ead4ba", &[]).unwrap().text;
    let tree = crate::scratch::Scratch::new(&format!("{tag}-tree"));
    let edited = script.replace(PATCHED, "");
    assert_ne!(edited, script, "the hand edit deletes the entry the script wrote");
    tree.write("rust/Cargo.toml", edited);
    tree.write("rust/Cargo.lock", "# the lock as Cargo resolved it on the hand edit\n");
    for package in ["member", "patched"] {
        tree.write(&format!("rust/{package}/Cargo.toml"), format!("[package]\nname = \"{package}\"\nversion = \"0.1.0\"\nedition = \"2024\"\n"));
        tree.write(&format!("rust/{package}/src/lib.rs"), "");
    }
    HandEditedPatch { cache, tree, full, script }
}

/// Each [`Part`] with the exact name every message gives it: the one list the tests pin the names by, and
/// the closing line of a run that wrote that part alone.
#[cfg(test)]
pub(crate) const NAMED_PARTS: [(Part, &str); 5] = [
    (Part::Layout, "the layout"),
    (Part::Pins, "the pins"),
    (Part::Patch, "[patch]"),
    (Part::Profile("dev"), "[profile.dev]"),
    (Part::Profile("release"), "[profile.release]"),
];

/// The cache `tools/env.sh` names, or the failure that names its fix: the update script fetches the pinned
/// revision into it and, on a tree that already holds that revision exactly as the script wrote it, writes
/// nothing.
fn pin_cache(rev: &str) -> Result<Cache, String> {
    Cache::open().map_err(|error| {
        format!("{error}; run tools/update-upstream.sh {rev}, which fetches the pinned revision and, on a tree that already holds it exactly as the script wrote it, writes nothing")
    })
}

/// The full commit of the EffectCraft pin, held to official main: what the rule checks the workspace
/// against and what the oracle is built from, so both resolve the pin the same one way.
fn pinned_commit(cache: &Cache, pin: &Pin) -> Result<String, String> {
    cache.official_commit(&pin.effectcraft_rev).map_err(|error| format!("rust/Cargo.toml pins EffectCraft at {}: {error}", pin.effectcraft_rev))
}

/// Where the pinned EffectCraft is built from, one line for the script that builds the command-line oracle
/// (`tools/oracle.sh`): the official repository's URL and the full commit the pin names, resolved through
/// the cache whose origin [`Cache::at`] holds to the official repository. So the oracle is the commit the
/// workspace builds and the rule passes, the pin is written nowhere a second time, and no abbreviated id
/// is left for Cargo to resolve by itself; a full commit Cargo already fetched for the workspace is found
/// without asking the network.
fn source(cache: &Cache, pin: &Pin) -> Result<String, String> {
    Ok(format!("{} {}", app_url(effectcraft_app()?), pinned_commit(cache, pin)?))
}

/// The pins of the tree at `root`, read from its `rust/Cargo.toml`, or every reason they cannot be read
/// there, one per line.
pub(crate) fn manifest_pin(root: &Path) -> Result<Pin, String> {
    let text = crate::scan::read_text(&root.join("rust/Cargo.toml"))?;
    pins_from_manifest(&text).map_err(|errors| errors.join("\n"))
}

/// The EffectCraft revision the tree pins, spelt as `rust/Cargo.toml` spells it: the revision a machine
/// with no upstream cache yet hands `tools/update-upstream.sh`, which makes the cache, fetches that
/// revision into it and, on a tree that already holds it, writes nothing. So a fresh machine, a hosted CI
/// runner among them, gets the cache the `upstream` rule and the oracle read, and the pin is written
/// nowhere a second time.
fn pin_line(root: &Path) -> Result<String, String> {
    manifest_pin(root).map(|pin| pin.effectcraft_rev)
}

/// One line a script reads from stdout, or the reason there is none on stderr.
fn print_line(line: Result<String, String>) -> std::process::ExitCode {
    match line {
        Ok(line) => {
            println!("{line}");
            std::process::ExitCode::SUCCESS
        }
        Err(error) => {
            eprintln!("upstream: {error}");
            std::process::ExitCode::FAILURE
        }
    }
}

/// `cargo xtask upstream source` as a command.
pub(crate) fn run_source(root: &Path) -> std::process::ExitCode {
    print_line(manifest_pin(root).and_then(|pin| source(&pin_cache(&pin.effectcraft_rev)?, &pin)))
}

/// `cargo xtask upstream pin` as a command.
pub(crate) fn run_pin(root: &Path) -> std::process::ExitCode {
    print_line(pin_line(root))
}

/// The `upstream` rule check. The pinned revision's manifest and lock are read from the read-only cache
/// `tools/update-upstream.sh` maintains; a cache without the pin is a failure with a named fix, not a
/// check that silently checked nothing.
pub(crate) fn check(root: &Path) -> Result<Vec<String>, String> {
    // What Cargo's configuration carries is read whatever state the pin is in, so one run names a
    // carrier beside every other finding rather than after the pin is put right.
    let home = cargo_home(std::env::var_os("CARGO_HOME"), std::env::var_os("HOME"), &root.join("rust"));
    let mut errors = cargo_configuration_errors(root, home.as_deref());
    errors.extend(environment_carriers(std::env::vars_os()));
    let text = crate::scan::read_text(&root.join("rust/Cargo.toml"))?;
    let pin = match pins_from_manifest(&text) {
        Ok(pin) => pin,
        Err(found) => {
            errors.extend(found);
            return Ok(errors);
        }
    };
    let rev = &pin.effectcraft_rev;
    let (cache, full) = match pin_cache(rev).and_then(|cache| pinned_commit(&cache, &pin).map(|full| (cache, full))) {
        Ok(found) => found,
        Err(error) => {
            errors.push(error);
            return Ok(errors);
        }
    };
    let upstream_manifest = cache.file(&full, "Cargo.toml")?;
    match upstream_filmcraft_rev(&upstream_manifest) {
        Ok(film) => {
            if film != pin.filmcraft_rev {
                errors.push(format!(
                    "rust/Cargo.toml pins FilmCraft at {}, but the pinned EffectCraft names {film}: FilmCraft's revision is EffectCraft's own (plan \u{a7}24)",
                    pin.filmcraft_rev
                ));
            }
        }
        Err(error) => errors.push(error),
    }
    // The tables are compared as data, which no comment is part of, so which comments stay is not asked.
    match regenerate(&text, &upstream_manifest, rev, &pin.filmcraft_rev, &[]) {
        Ok(regenerated) => errors.extend(generated_table_errors(&text, &regenerated.text)),
        Err(error) => errors.push(error),
    }
    let lock = crate::scan::read_text(&root.join("rust/Cargo.lock"))?;
    let upstream = upstream_sources(&cache.file(&full, "Cargo.lock")?)?;
    errors.extend(lock_pin_errors(&lock, &pin, &full, &upstream, &pinned_packages(&text)?)?);
    Ok(errors)
}

#[cfg(test)]
mod tests {
    use crate::scratch::Scratch;

    use super::*;

    fn workspace_manifest(effect_rev: &str, film_rev: &str) -> String {
        let mut text = String::from("[workspace]\nresolver = \"3\"\n\n[workspace.dependencies]\ncraftbridge-core = { path = \"core/craftbridge-core\" }\n");
        for name in EFFECTCRAFT_CRATES {
            text.push_str(&format!("{name} = {{ git = \"https://github.com/storytold/effectcraft\", rev = \"{effect_rev}\" }}\n"));
        }
        for name in core_named_upstream() {
            text.push_str(&format!("{name} = {{ git = \"https://github.com/storytold/filmcraft\", rev = \"{film_rev}\" }}\n"));
        }
        text
    }

    fn upstream_manifest(film_rev: &str, library_rev: &str) -> String {
        format!(
            "[workspace.dependencies]\neffectcraft-engine = {{ path = \"crates/engine\" }}\nfilmcraft-codecs = {{ git = \"https://github.com/storytold/filmcraft\", rev = \"{film_rev}\" }}\ncraft-docpath = {{ git = \"https://github.com/storytold/craft-libs\", rev = \"{library_rev}\" }}\n\n[profile.dev.package.\"*\"]\nopt-level = 2\n\n[profile.dev]\nopt-level = 1\n\n[profile.dev.package.effectcraft-raster]\nopt-level = 3\n\n[profile.dev-full]\ninherits = \"dev\"\ndebug = true\n\n[profile.release]\nlto = \"thin\"\ncodegen-units = 1\n\n[patch.crates-io]\nserde = {{ git = \"https://github.com/storytold/example\", rev = \"beef\" }}\n"
        )
    }

    #[test]
    fn the_pins_are_read_from_the_workspace_manifest() {
        let pin = pins_from_manifest(&workspace_manifest("10376058", "d5ead4ba")).expect("the fixture is a pin");
        assert_eq!(pin.effectcraft_rev, "10376058");
        assert_eq!(pin.filmcraft_rev, "d5ead4ba");
    }

    #[test]
    fn a_pin_outside_the_official_repository_or_moving_is_refused() {
        let fork = workspace_manifest("10376058", "d5ead4ba").replace("https://github.com/storytold/effectcraft", "https://github.com/someone/effectcraft");
        assert!(
            pins_from_manifest(&fork)
                .is_err_and(|errors| errors.iter().any(|error| error.contains("effectcraft-engine") && error.contains("official EffectCraft")))
        );
        let moving = workspace_manifest("10376058", "d5ead4ba").replace("rev = \"10376058\"", "branch = \"main\"");
        assert!(pins_from_manifest(&moving).is_err_and(|errors| errors.iter().any(|error| error.contains("rev"))));
        assert!(
            pins_from_manifest("[workspace]\n[workspace.dependencies]\n").is_err_and(|errors| errors.iter().any(|error| error.contains("update-upstream")))
        );
    }

    #[test]
    fn two_revisions_of_one_upstream_are_refused() {
        let mixed = workspace_manifest("10376058", "d5ead4ba").replace(
            "effectcraft-time = { git = \"https://github.com/storytold/effectcraft\", rev = \"10376058\" }",
            "effectcraft-time = { git = \"https://github.com/storytold/effectcraft\", rev = \"another\" }",
        );
        assert!(pins_from_manifest(&mixed).is_err_and(|errors| errors.iter().any(|error| error.contains("two different revisions"))));
    }

    #[test]
    fn a_craft_apps_crate_the_update_does_not_pin_is_refused() {
        let refused = |extra: &str| pins_from_manifest(&format!("{}{extra}\n", workspace_manifest("10376058", "d5ead4ba"))).unwrap_err();
        let unlisted = refused("effectcraft-svg = { git = \"https://github.com/storytold/effectcraft\", rev = \"10376058\" }");
        assert_eq!(
            unlisted,
            [
                "rust/Cargo.toml: [workspace.dependencies].effectcraft-svg is a Craft app's crate tools/update-upstream.sh does not pin, so it would keep its revision when the pin moves: name it in EFFECTCRAFT_CRATES in rust/xtask/src/upstream.rs"
            ]
        );
        // Known by its repository whatever it is called, and FilmCraft's crates by the layer table's list.
        assert!(
            refused("renamed = { git = \"https://github.com/storytold/effectcraft\", rev = \"10376058\", package = \"effectcraft-svg\" }")
                .iter()
                .any(|error| error.contains(".renamed is a Craft app's crate"))
        );
        let film = refused("filmcraft-audio = { git = \"https://github.com/storytold/filmcraft\", rev = \"d5ead4ba\" }");
        assert!(film.iter().any(|error| error.contains(".filmcraft-audio is") && error.ends_with("rust/xtask/src/layers.rs")), "{film:?}");
        // Every other dependency is no pin of either.
        assert!(pins_from_manifest(&format!("{}serde = \"1\"\n", workspace_manifest("10376058", "d5ead4ba"))).is_ok());
    }

    #[test]
    fn upstream_names_its_filmcraft_and_craft_library_revisions() {
        assert_eq!(upstream_filmcraft_rev(&upstream_manifest("d5ead4ba", "e7c3dda")).expect("one revision"), "d5ead4ba");
        let revs = upstream_git_revs(&upstream_manifest("d5ead4ba", "e7c3dda"), "https://github.com/storytold/craft-libs");
        assert_eq!(revs, BTreeSet::from(["e7c3dda".to_string()]));
    }

    #[test]
    fn the_generated_tables_land_and_a_second_run_writes_nothing_new() {
        let ours = workspace_manifest("10376058", "d5ead4ba");
        let once = regenerate(&ours, &upstream_manifest("d5ead4ba", "e7c3dda"), "10376058", "d5ead4ba", &[]).expect("the fixture parses").text;
        assert!(once.contains("lto = \"thin\"") && once.contains("[patch.crates-io]"), "{once}");
        assert!(
            once.contains("[profile.dev]") && once.contains("[profile.dev.package.\"*\"]") && once.contains("[profile.dev.package.effectcraft-raster]"),
            "the dev profile moves with its package overrides: {once}"
        );
        assert!(
            once.contains(&format!("{GENERATED_BY}[profile.dev.package.\"*\"]")),
            "the line saying who writes the profile sits above its first table, as upstream orders them: {once}"
        );
        assert!(!once.contains("dev-full"), "a profile the script does not name is not copied: {once}");
        assert_eq!(
            once,
            regenerate(&once, &upstream_manifest("d5ead4ba", "e7c3dda"), "10376058", "d5ead4ba", &[]).expect("the rerun parses").text,
            "running the generator twice writes the same bytes"
        );
        assert!(generated_table_errors(&once, &once).is_empty(), "the generated tables of a generated file match themselves");
        let missing = generated_table_errors(&ours, &once);
        assert!(
            ["[patch]", "[profile.dev]", "[profile.release]"].iter().all(|table| missing.iter().any(|error| error.contains(table))),
            "tables the script has not written yet are findings: {missing:?}"
        );
        assert!(once.contains("craftbridge-core"), "what the script does not generate is kept: {once}");
        // A comment or a blank line a person writes above a pin is theirs, and a rerun keeps it.
        let annotated = once
            .replace("\neffectcraft-engine = ", "\n# the tool's own dependencies end here\n\neffectcraft-engine = ")
            .replace("\nfilmcraft-codecs = ", "\n\n# FilmCraft, at EffectCraft's own revision\nfilmcraft-codecs = ");
        assert!(annotated.contains("# the tool's own") && annotated.contains("# FilmCraft, at"), "{annotated}");
        assert_eq!(
            annotated,
            regenerate(&annotated, &upstream_manifest("d5ead4ba", "e7c3dda"), "10376058", "d5ead4ba", &[]).expect("the rerun parses").text,
            "a rerun keeps what surrounds a pin byte for byte"
        );
    }

    /// The dry run of E12: taking the revision the tree already holds again, by the abbreviated id the
    /// manifest spells it with or in full, writes nothing, the lock included, and says so; it says so only
    /// while no byte changes. The abbreviated id is the line `cargo xtask upstream pin` prints, which a
    /// machine with no upstream cache hands the update script to fetch the pin. The cache is a scratch
    /// one, so the test needs neither the machine's cache nor the network.
    #[test]
    fn taking_the_revision_the_tree_holds_again_writes_nothing() {
        let upstream = upstream_manifest("d5ead4ba", "e7c3dda");
        let (_scratch, cache, full) = pinned_cache("upstream-dry-run", &upstream);
        let abbreviated = full.get(..8).unwrap();
        let manifest = regenerate(&workspace_manifest(abbreviated, "d5ead4ba"), &upstream, abbreviated, "d5ead4ba", &[]).unwrap().text;
        let lock = "# the lock as Cargo resolved it\n";
        let tree = Scratch::new("upstream-dry-run-tree");
        tree.write("rust/Cargo.toml", &manifest);
        tree.write("rust/Cargo.lock", lock);
        let printed = pin_line(&tree.0).unwrap();
        assert_eq!(printed, abbreviated, "`upstream pin` prints the EffectCraft pin as the manifest spells it");
        for rev in [printed.as_str(), full.as_str()] {
            let (said, written) = pinned_in(&tree.0, &cache, rev).unwrap();
            assert_eq!(said, format!("rust/Cargo.toml already holds effectcraft {abbreviated} ({full}), filmcraft d5ead4ba and their tables: nothing written"));
            assert_eq!(written, Written::default(), "{rev}: the record of a run that wrote nothing holds nothing");
            assert_eq!(std::fs::read_to_string(tree.0.join("rust/Cargo.toml")).unwrap(), manifest, "{rev}");
            assert_eq!(std::fs::read_to_string(tree.0.join("rust/Cargo.lock")).unwrap(), lock, "{rev}");
        }
        // A byte no table holds, and that the TOML writer prints back, is still a byte written: the run
        // names it and never says it wrote nothing.
        tree.write("rust/Cargo.toml", manifest.strip_suffix('\n').unwrap());
        let (said, written) = pinned_in(&tree.0, &cache, abbreviated).unwrap();
        assert_eq!(
            said,
            format!(
                "rewrote rust/Cargo.toml (the layout) for effectcraft {abbreviated} ({full}); the pins and the [patch] tables name what they named, so rust/Cargo.lock is unchanged"
            )
        );
        assert_eq!(written, Written { parts: vec![Part::Layout], seeded: false });
        assert_eq!(std::fs::read_to_string(tree.0.join("rust/Cargo.toml")).unwrap(), manifest, "the newline is back");
    }

    /// A tree that holds its pin and its `[patch]` tables as the revision gives them but not the dev
    /// profile, as one the script wrote before it wrote that profile, gets the profile, and the lock Cargo
    /// resolved on that pin stays as it is. Writing `[profile.release]` then moves it below the dev
    /// profile, where upstream writes it, so the record names it too.
    #[test]
    fn a_table_the_tree_lacks_is_written_without_seeding_the_lock_again() {
        let upstream = upstream_manifest("d5ead4ba", "e7c3dda");
        let (_scratch, cache, full) = pinned_cache("upstream-new-table", &upstream);
        let abbreviated = full.get(..8).unwrap();
        let dev_profile =
            "[profile.dev.package.\"*\"]\nopt-level = 2\n\n[profile.dev]\nopt-level = 1\n\n[profile.dev.package.effectcraft-raster]\nopt-level = 3\n\n";
        assert!(upstream.contains(dev_profile));
        let without_the_profile =
            regenerate(&workspace_manifest(abbreviated, "d5ead4ba"), &upstream.replace(dev_profile, ""), abbreviated, "d5ead4ba", &[]).unwrap().text;
        assert!(without_the_profile.contains("[patch.crates-io]") && !without_the_profile.contains("[profile.dev"), "{without_the_profile}");
        let lock = "# the lock as Cargo resolved it\n";
        let tree = Scratch::new("upstream-new-table-tree");
        tree.write("rust/Cargo.toml", &without_the_profile);
        tree.write("rust/Cargo.lock", lock);
        let (said, written) = pinned_in(&tree.0, &cache, abbreviated).unwrap();
        assert_eq!(
            said,
            format!(
                "rewrote rust/Cargo.toml ([profile.dev], [profile.release]) for effectcraft {abbreviated} ({full}); the pins and the [patch] tables name what they named, so rust/Cargo.lock is unchanged"
            )
        );
        assert_eq!(written, Written { parts: vec![Part::Profile("dev"), Part::Profile("release")], seeded: false });
        let manifest = std::fs::read_to_string(tree.0.join("rust/Cargo.toml")).unwrap();
        assert!(generated_table_errors(&manifest, &manifest).is_empty() && manifest.contains("[profile.dev]"), "{manifest}");
        assert!(manifest.find("[profile.dev]") < manifest.find("[profile.release]"), "the release profile moved below the dev one: {manifest}");
        assert_eq!(std::fs::read_to_string(tree.0.join("rust/Cargo.lock")).unwrap(), lock);
    }

    /// The update asks the tree it writes to which files it holds, for the comments that name one.
    #[test]
    fn the_pin_keeps_a_profile_s_comment_that_names_a_file_of_the_tree() {
        let plain = upstream_manifest("d5ead4ba", "e7c3dda");
        let upstream = plain.replace("[profile.dev]\n", "[profile.dev]\n# As AGENTS.md says.\n# As CONTRIBUTING.md says.\n");
        let (_scratch, cache, full) = pinned_cache("upstream-held-files", &upstream);
        let tree = Scratch::new("upstream-held-files-tree");
        tree.write("AGENTS.md", "");
        tree.write("rust/Cargo.toml", &regenerate(&workspace_manifest(&full, "d5ead4ba"), &plain, &full, "d5ead4ba", &[]).unwrap().text);
        tree.write("rust/Cargo.lock", "");
        let (_, written) = pinned_in(&tree.0, &cache, &full).unwrap();
        assert_eq!(written.parts, [Part::Profile("dev")]);
        let manifest = std::fs::read_to_string(tree.0.join("rust/Cargo.toml")).unwrap();
        assert!(manifest.contains("[profile.dev]\n# As AGENTS.md says.\nopt-level = 1\n"), "{manifest}");
    }

    /// The profiles as EffectCraft writes them at the revision that added the `opt-level = 1` overrides: the
    /// comment on the overrides stands straight under the last lines of the one on `dev-full`.
    const COMMENTED_PROFILES: &str = r#"
[profile.dev]
# Panics and backtraces keep file and line; full debug info only made the many test binaries large.
debug = "line-tables-only"

# Same settings as `dev`, but with full debug info for interactive debugger sessions: local
# variables, parameters and column breakpoints work. Use `--profile dev-full` when debugging;
# everything else stays on the fast default. See CONTRIBUTING.md, "Setup".
# Keep recursion-guarded expression/script crates at opt-level = 1 to prevent stack overflow.
[profile.dev.package.effectcraft-expr]
opt-level = 1

[profile.dev-full]
inherits = "dev"
debug = true

# Pixel hot loops: keep debug builds interactive.
[profile.dev.package.effectcraft-raster]
opt-level = 3

[profile.release]
lto = "thin"
"#;

    /// The profiles `rust/Cargo.toml` gets from an upstream whose profiles are `profiles`, in a tree holding
    /// `held`.
    fn profiles_written(profiles: &str, held: &[&str]) -> String {
        let upstream = "[workspace.dependencies]\nfilmcraft-codecs = { git = \"https://github.com/storytold/filmcraft\", rev = \"d5ead4ba\" }\n";
        let held: Vec<String> = held.iter().map(|file| file.to_string()).collect();
        let ours = workspace_manifest("10376058", "d5ead4ba");
        let once = regenerate(&ours, &format!("{upstream}{profiles}"), "10376058", "d5ead4ba", &held).unwrap().text;
        assert_eq!(regenerate(&once, &format!("{upstream}{profiles}"), "10376058", "d5ead4ba", &held).unwrap().text, once, "a rerun writes the same bytes");
        once.get(once.find("[profile").unwrap()..).unwrap().to_string()
    }

    /// The profiles come with upstream's comments on the keys the update writes, and without the ones that send
    /// a reader to a profile it does not copy or to a file the repository does not hold.
    #[test]
    fn a_profile_comes_without_the_comments_about_what_is_not_here() {
        let written = profiles_written(COMMENTED_PROFILES, &["rust/Cargo.toml", "AGENTS.md"]);
        assert_eq!(
            written,
            [
                "[profile.dev]\n# Panics and backtraces keep file and line; full debug info only made the many test binaries large.\ndebug = \"line-tables-only\"\n\n",
                "# Keep recursion-guarded expression/script crates at opt-level = 1 to prevent stack overflow.\n[profile.dev.package.effectcraft-expr]\nopt-level = 1\n\n",
                "# Pixel hot loops: keep debug builds interactive.\n[profile.dev.package.effectcraft-raster]\nopt-level = 3\n",
                &format!("\n{GENERATED_BY}[profile.release]\nlto = \"thin\"\n"),
            ]
            .concat()
        );
    }

    /// A comment goes for either of the two reasons, wherever it stands and as whole sentences, and any other
    /// stays.
    #[test]
    fn a_comment_goes_only_for_a_profile_not_copied_or_a_file_not_held() {
        // `[profile.dev]` as it is written when upstream has it as `dev`, beside a `dev-full` and a `test`.
        let written = |dev: &str| {
            let profiles = format!("\n[profile.dev]\n{dev}\n[profile.dev-full]\ninherits = \"dev\"\n\n[profile.test]\nopt-level = 1\n");
            profiles_written(&profiles, &["AGENTS.md", "docs/updating.md", "rust/deny.toml"])
        };
        for goes in [
            "# Use `--profile dev-full` to debug.",
            "# The dev-full profile keeps full debug info.",
            "# As in [profile.test].",
            "# The `test` one repeats it.",
            "# The test profile repeats it.",
            "# See CONTRIBUTING.md.",
            "# (Measured in plan/adr/0001-profiles.md.)",
            "# Read `crates/raster/src/lib.rs`, which says why.",
            // A sentence naming both a file the repository holds and one it does not names a file it
            // does not, so the whole sentence goes with it.
            "# As AGENTS.md says, read CONTRIBUTING.md too.",
            // What a sentence names may be wrapped over two lines, and the sentence goes whole.
            "# Sessions in a debugger use the test\n# profile instead,\n# which keeps it!",
        ] {
            assert_eq!(written(&format!("{goes}\nopt-level = 1\n")), "[profile.dev]\nopt-level = 1\n", "above a key: {goes}");
            let one_line = goes.replace("\n#", "");
            assert_eq!(written(&format!("opt-level = 1 {one_line}\n")), "[profile.dev]\nopt-level = 1\n", "after a value: {goes}");
            let array = |comment: &str| format!("rustflags = [\n    {comment}\"-g\",\n    {comment}# Kept.\n]\n");
            assert_eq!(written(&array(&format!("{one_line}\n    "))), format!("[profile.dev]\n{}", array("")), "in an array: {goes}");
            let between = |comment: &str| format!("# Before.\n{comment}# After, over\n# two lines.\n#\n# Last\nopt-level = 1\n");
            assert_eq!(written(&between(&format!("{goes}\n"))), format!("[profile.dev]\n{}", between("")), "between others: {goes}");
        }
        for stays in [
            "# The many test binaries are large; a full dev build is slow.",
            "# Same settings as `dev` and `release`.",
            "# As AGENTS.md, docs/updating.md and deny.toml say.",
            "# Codecs from crates.io, e.g. dav1d 1.5 (https://example.org/CONTRIBUTING.md).",
            "# opt-level = 1, or 0.5x the speed.",
        ] {
            let dev = format!("{stays}\nopt-level = 1 {stays}\n");
            assert_eq!(written(&dev), format!("[profile.dev]\n{dev}"));
        }
    }

    /// The record names each part whose writing changed a byte, in the order the parts are written, and
    /// only those: a file the script wrote gets none, and each part edited by hand is named alone, the
    /// layout the TOML writer prints the file in among them, so a run never says that nothing changed
    /// while its text differs from the file's.
    #[test]
    fn the_rewrite_records_each_part_whose_writing_changed_a_byte() {
        let upstream = upstream_manifest("d5ead4ba", "e7c3dda");
        let script = regenerate(&workspace_manifest("10376058", "d5ead4ba"), &upstream, "10376058", "d5ead4ba", &[]).unwrap().text;
        let parts = |ours: &str, rev: &str| {
            let regenerated = regenerate(ours, &upstream, rev, "d5ead4ba", &[]).unwrap();
            assert_eq!(regenerated.parts.is_empty(), regenerated.text == ours, "parts recorded exactly when a byte changed: {:?}", regenerated.parts);
            regenerated.parts
        };
        assert_eq!(parts(&script, "10376058"), [], "a file the script wrote");
        assert_eq!(parts(&script, "abcdef12"), [Part::Pins], "a pin that moves");
        let commented = script.replace("[patch.crates-io]\n", "[patch.crates-io]\n# A note written by hand.\n");
        assert_eq!(parts(&commented, "10376058"), [Part::Patch], "a comment written into [patch]");
        let repatched = script.replace("rev = \"beef\"", "rev = \"cafe\"");
        assert_eq!(parts(&repatched, "10376058"), [Part::Patch], "a [patch] entry edited");
        let unoptimised = script.replace("opt-level = 1", "opt-level = 0");
        assert_eq!(parts(&unoptimised, "10376058"), [Part::Profile("dev")], "a dev profile key edited");
        let slower = script.replace("lto = \"thin\"", "lto = false");
        assert_eq!(parts(&slower, "10376058"), [Part::Profile("release")], "a release profile key edited");
        let unterminated = script.strip_suffix('\n').unwrap();
        assert_eq!(parts(unterminated, "10376058"), [Part::Layout], "the last newline, which the TOML writer prints back");
        assert_eq!(parts(&script.replace('\n', "\r\n"), "10376058"), [Part::Layout], "CRLF line endings, which it prints as LF");
        let all = slower.replace("[patch.crates-io]\n", "[patch.crates-io]\n# A note written by hand.\n").replace('\n', "\r\n");
        assert_eq!(parts(&all, "abcdef12"), [Part::Layout, Part::Pins, Part::Patch, Part::Profile("release")], "in the order they are written");
    }

    /// The names the record's words are built from, each pinned by its exact text, and the words every
    /// message about a run reads, as the pin's own line puts them.
    #[test]
    fn the_record_names_what_was_written_in_one_set_of_words() {
        for (part, name) in NAMED_PARTS {
            assert_eq!(part.name(), name);
        }
        assert_eq!(Written::default().rewrote(), None, "no byte written, no words");
        let kept = Written { parts: vec![Part::Patch, Part::Profile("dev")], seeded: false };
        assert_eq!(kept.rewrote().as_deref(), Some("rust/Cargo.toml ([patch], [profile.dev])"));
        let seeded = Written { parts: vec![Part::Pins, Part::Patch], seeded: true };
        assert_eq!(seeded.rewrote().as_deref(), Some("rust/Cargo.toml (the pins, [patch]) and rust/Cargo.lock, started from upstream's and resolved"));
        assert_eq!(
            pinned_line("10376058", "1037605800", "d5ead4ba", &kept),
            "rewrote rust/Cargo.toml ([patch], [profile.dev]) for effectcraft 10376058 (1037605800); the pins and the [patch] tables name what they named, so rust/Cargo.lock is unchanged"
        );
        assert_eq!(
            pinned_line("10376058", "1037605800", "d5ead4ba", &seeded),
            "pinned effectcraft 10376058 (1037605800), filmcraft d5ead4ba: rewrote rust/Cargo.toml (the pins, [patch]) and rust/Cargo.lock, started from upstream's and resolved"
        );
    }

    /// [`pin_from`] in `tree` for the revision typed as `rev`, under a turn of its own, as the update holds one.
    fn pinned_in(tree: &Path, cache: &Cache, rev: &str) -> Result<(String, Written), String> {
        pin_from(&crate::swap::Turn::take(tree, &|_| Ok(())).unwrap(), cache, &cache.official_commit(rev).unwrap())
    }

    /// The pin run on `fixture` for its own revision, abbreviated: it writes the `[patch]` table back and starts
    /// the lock again from upstream's, so it writes both files.
    fn pinned_fixture(fixture: &HandEditedPatch) {
        let cache = Cache::at(fixture.cache.0.clone()).unwrap();
        let (_, written) = pinned_in(&fixture.tree.0, &cache, fixture.full.get(..8).unwrap()).unwrap();
        assert_eq!(written, Written { parts: vec![Part::Patch], seeded: true }, "the run wrote the manifest and resolved a new lock");
    }

    /// Each file the pin writes is replaced whole, written beside it and renamed over it: a reader that opened
    /// the manifest or the lock before the pin still reads each old file whole, while each path holds what the
    /// run wrote, so a run stopped at any moment leaves either file as it stood or as written, never cut short.
    #[test]
    fn the_pin_replaces_each_file_it_writes_whole() {
        use std::io::Read;
        let fixture = hand_edited_patch("upstream-whole");
        let opened =
            PIN_FILES.map(|file| (file, std::fs::read_to_string(fixture.tree.0.join(file)).unwrap(), std::fs::File::open(fixture.tree.0.join(file)).unwrap()));
        pinned_fixture(&fixture);
        for (file, before, mut reader) in opened {
            let mut read = String::new();
            reader.read_to_string(&mut read).unwrap();
            assert_eq!(read, before, "{file}: a reader that opened it before the pin reads the old file whole");
            assert_ne!(std::fs::read_to_string(fixture.tree.0.join(file)).unwrap(), before, "{file}: the path holds what the run wrote");
        }
    }

    /// The acceptance's own case, run whole: on the revision the tree already holds, a `[patch]` table
    /// edited by hand, with a lock standing for the one Cargo resolved on the edit, is written back, the lock
    /// is started again from upstream's and resolved, and the run's line names both, from the record the
    /// rewrite kept.
    #[test]
    fn a_run_on_the_revision_held_that_puts_back_a_hand_edited_patch_table_names_it() {
        let fixture = hand_edited_patch("upstream-hand-edited-patch");
        let (full, abbreviated) = (fixture.full.as_str(), fixture.full.get(..8).unwrap());
        let cache = Cache::at(fixture.cache.0.clone()).unwrap();
        let (said, written) = pinned_in(&fixture.tree.0, &cache, abbreviated).unwrap();
        assert_eq!(written, Written { parts: vec![Part::Patch], seeded: true });
        assert_eq!(
            said,
            format!(
                "pinned effectcraft {abbreviated} ({full}), filmcraft d5ead4ba: rewrote rust/Cargo.toml ([patch]) and rust/Cargo.lock, started from upstream's and resolved"
            )
        );
        assert_eq!(std::fs::read_to_string(fixture.tree.0.join("rust/Cargo.toml")).unwrap(), fixture.script, "the table is back as the script writes it");
        let lock = std::fs::read_to_string(fixture.tree.0.join("rust/Cargo.lock")).unwrap();
        assert!(lock.contains("# upstream's lock") && lock.contains("name = \"patched\""), "started from upstream's and resolved by Cargo: {lock}");
    }

    /// Every file steps 1 and 2 write, Cargo's resolve included, is one of [`PIN_FILES`]: after a run that
    /// rewrote the manifest and started the lock again, git finds those two changed and nothing else.
    #[test]
    fn every_file_the_pin_writes_is_one_of_the_pin_files() {
        let fixture = hand_edited_patch("upstream-written");
        crate::git::committed(&fixture.tree.0);
        pinned_fixture(&fixture);
        let changed = crate::git::listed(&fixture.tree.0, &["status", "--porcelain", "-z", "--untracked-files=all", "--ignored"]).unwrap();
        assert_eq!(changed, [format!(" M {LOCK}"), format!(" M {MANIFEST}")]);
    }

    /// The lock stays only while nothing Cargo's resolution reads moves: a profile alone, or the way a
    /// `[patch]` table is written, keeps it, and a `[patch]` entry the script puts back, or a pin that moves,
    /// starts it again from upstream's.
    #[test]
    fn only_a_change_resolution_never_reads_keeps_the_lock() {
        let written =
            regenerate(&workspace_manifest("10376058", "d5ead4ba"), &upstream_manifest("d5ead4ba", "e7c3dda"), "10376058", "d5ead4ba", &[]).unwrap().text;
        let without_a_profile = written.replace("[profile.dev.package.effectcraft-raster]\nopt-level = 3\n", "");
        assert_ne!(without_a_profile, written);
        assert!(keeps_lock(&without_a_profile, &written, "10376058", "d5ead4ba"));
        let annotated = written.replace("[patch.crates-io]\n", "[patch.crates-io]\n# A note written by hand.\n");
        assert_ne!(annotated, written);
        assert!(keeps_lock(&annotated, &written, "10376058", "d5ead4ba"), "a comment in a [patch] table changes nothing that resolves");
        let patched_by_hand = written.replace("rev = \"beef\"", "rev = \"cafe\"");
        assert_ne!(patched_by_hand, written);
        assert!(!keeps_lock(&patched_by_hand, &written, "10376058", "d5ead4ba"), "a [patch] entry the script puts back changes what resolves");
        assert!(!keeps_lock(&written, &written, "abcdef12", "d5ead4ba"), "a pin that moves changes what resolves");
        let library = "https://github.com/storytold/craft-libs";
        let with_library = |rev: &str| {
            written.replace("[workspace.dependencies]\n", &format!("[workspace.dependencies]\ncraft-docpath = {{ git = \"{library}\", rev = \"{rev}\" }}\n"))
        };
        assert!(keeps_lock(&with_library("e7c3dda"), &with_library("e7c3dda"), "10376058", "d5ead4ba"), "a library pin that stays changes nothing");
        assert!(!keeps_lock(&with_library("0ld"), &with_library("e7c3dda"), "10376058", "d5ead4ba"), "a library pin that moves changes what resolves");
    }

    /// The package a pin builds is as much what Cargo resolves as its revision: a library or app pin whose
    /// package is added, replaced or removed at the same revision starts the lock again from upstream's,
    /// while one whose package stays, or that names its own name's package, keeps it.
    #[test]
    fn a_pin_whose_package_changes_at_its_revision_starts_the_lock_again() {
        let ours = workspace_manifest("10376058", "d5ead4ba");
        let library = ours.replace(
            "[workspace.dependencies]\n",
            "[workspace.dependencies]\ncraft-docpath = { git = \"https://github.com/storytold/craft-libs\", rev = \"e7c3dda\" }\n",
        );
        let (media, video) = (pin_building(&library, "craft-docpath", "craft-media"), pin_building(&library, "craft-docpath", "craft-video"));
        let keeps = |from: &str, to: &str| keeps_lock(from, to, "10376058", "d5ead4ba");
        assert!(keeps(&media, &media), "a package that stays changes nothing that resolves");
        assert!(keeps(&library, &pin_building(&library, "craft-docpath", "craft-docpath")), "naming the pin's own package changes nothing either");
        assert!(!keeps(&library, &media), "a package added");
        assert!(!keeps(&media, &video), "a package replaced");
        assert!(!keeps(&media, &library), "a package removed");
        assert!(!keeps(&pin_building(&ours, "effectcraft-time", "effectcraft-engine"), &ours), "an app pin's package removed");
    }

    /// The workspace's own pins of the Craft libraries move with the pin, each package to the revision the
    /// pinned EffectCraft pins that very package at, keeping how the workspace takes it (its features);
    /// a package upstream does not name keeps the pin it had, which the rules then judge against upstream's
    /// lock; and the `[patch]` table, which is upstream's own, keeps upstream's revisions of its entries
    /// even where they are another revision of the same repository.
    #[test]
    fn the_workspaces_craft_library_pins_move_to_the_revisions_upstream_pins_each_package_at() {
        let library = "https://github.com/storytold/craft-libs";
        let ours = format!(
            "{}craft-docpath = {{ git = \"{library}\", rev = \"0ld\", default-features = false, features = [\"bitstream\"] }}\ncraft-elsewhere = {{ git = \"{library}\", rev = \"0ld\" }}\n",
            workspace_manifest("10376058", "d5ead4ba")
        );
        let upstream = upstream_manifest("d5ead4ba", "e7c3dda")
            .replace("[patch.crates-io]\n", &format!("[patch.crates-io]\nhayro-syntax = {{ git = \"{library}\", rev = \"808730f\", version = \"=0.7.2\" }}\n"));
        let written = regenerate(&ours, &upstream, "10376058", "d5ead4ba", &[]).expect("the fixture parses").text;
        let document: toml::Value = toml::from_str(&written).unwrap();
        let pin = |table: &str, name: &str, key: &str| {
            document[table]["dependencies"]
                .get(name)
                .or(document[table].get("crates-io").and_then(|patch| patch.get(name)))
                .and_then(|entry| entry.get(key))
                .cloned()
        };
        assert_eq!(pin("workspace", "craft-docpath", "rev"), Some(toml::Value::from("e7c3dda")), "{written}");
        assert_eq!(pin("workspace", "craft-docpath", "features"), Some(toml::Value::Array(vec![toml::Value::from("bitstream")])), "{written}");
        assert_eq!(pin("workspace", "craft-elsewhere", "rev"), Some(toml::Value::from("0ld")), "a package upstream does not name: {written}");
        assert_eq!(document["patch"]["crates-io"]["hayro-syntax"]["rev"].as_str(), Some("808730f"), "upstream's own patch of the same repository: {written}");
    }

    /// A name of EffectCraft's that the pinned EffectCraft takes from the Craft libraries under another
    /// package's name is pinned as upstream pins it, the package included, so Cargo builds upstream's one
    /// copy: the manifest still reads as a pin, the lock check looks for that package, and a second run writes
    /// nothing new; a revision that builds the name from EffectCraft's own repository again pins it from
    /// there once more, with no package, and a FilmCraft pin is written with none either.
    #[test]
    fn a_name_upstream_takes_from_the_craft_libraries_is_pinned_as_upstream_pins_it() {
        let (library, effects) = ("https://github.com/storytold/craft-libs", "https://github.com/storytold/effectcraft");
        let ours = workspace_manifest("10376058", "d5ead4ba");
        let builds_it = upstream_manifest("d5ead4ba", "e7c3dda");
        let takes_it = upstream_taking_time();
        let regenerated = |from: &str, upstream: &str| regenerate(from, upstream, "10376058", "d5ead4ba", &[]).expect("the fixture parses").text;
        let pin_of = |name: &str, text: &str| {
            let document: toml::Value = toml::from_str(text).unwrap();
            let entry = document["workspace"]["dependencies"][name].clone();
            ["git", "rev", "package"].map(|key| entry.get(key).and_then(toml::Value::as_str).map(str::to_string))
        };
        let written = regenerated(&ours, &takes_it);
        assert_eq!(pin_of("effectcraft-time", &written), [Some(library.to_string()), Some("e7c3dda".to_string()), Some("craft-time".to_string())], "{written}");
        assert_eq!(pins_from_manifest(&written).map(|pin| pin.effectcraft_rev), Ok("10376058".to_string()), "{written}");
        let pinned = pinned_packages(&written).unwrap();
        assert!(pinned.contains(&"craft-time".to_string()) && !pinned.contains(&"effectcraft-time".to_string()), "{pinned:?}");
        assert!(
            pinned_packages("[workspace").is_err_and(|error| error.starts_with("rust/Cargo.toml does not parse: ")),
            "a manifest that does not parse names no package"
        );
        let moved_lock = good_lock().replace(&lock_entry("effectcraft-time", &effectcraft_source()), &lock_entry("craft-time", LIBRARY_SOURCE));
        assert_eq!(lock_errors_pinning(&moved_lock, &written), Vec::<String>::new(), "the lock holds the package the name builds");
        let unbuilt = lock_errors_pinning(&good_lock(), &written);
        assert!(unbuilt.iter().any(|error| error.starts_with("rust/Cargo.lock has no craft-time:")), "{unbuilt:?}");
        assert_eq!(regenerated(&written, &takes_it), written, "a second run writes nothing new");
        let back = regenerated(&written, &builds_it);
        assert_eq!(pin_of("effectcraft-time", &back), [Some(effects.to_string()), Some("10376058".to_string()), None], "{back}");
        assert_eq!(back, regenerated(&ours, &builds_it), "the name built by EffectCraft itself again is its own pin once more");
        let film = core_named_upstream().first().copied().unwrap();
        let film_pin_written = pin_of(film, &regenerated(&pin_building(&ours, film, "craft-elsewhere"), &builds_it));
        assert_eq!(
            film_pin_written,
            [Some("https://github.com/storytold/filmcraft".to_string()), Some("d5ead4ba".to_string()), None],
            "a FilmCraft pin builds the package of its own name"
        );
    }

    /// The upstream manifest of [`upstream_manifest`], taking `effectcraft-time` from the Craft libraries as
    /// the libraries' `craft-time`, as EffectCraft's own manifest does at a9827ab7cd51.
    fn upstream_taking_time() -> String {
        let taken =
            "effectcraft-time = { package = \"craft-time\", version = \"0.1.0\", git = \"https://github.com/storytold/craft-libs\", rev = \"e7c3dda\" }\n\n";
        upstream_manifest("d5ead4ba", "e7c3dda").replace("[profile.dev.package.\"*\"]", &format!("{taken}[profile.dev.package.\"*\"]"))
    }

    /// `manifest` with its pin of `name` building `package`, as a hand edit would leave it.
    fn pin_building(manifest: &str, name: &str, package: &str) -> String {
        let mut document = manifest.parse::<toml_edit::DocumentMut>().unwrap();
        assert!(document["workspace"]["dependencies"].get(name).is_some(), "the fixture pins `{name}`");
        document["workspace"]["dependencies"][name]["package"] = toml_edit::value(package);
        document.to_string()
    }

    /// A pin builds the package the update writes for it, or the rule names it: an alias the update would
    /// take away is a finding, named by the dependency, while the library alias the update writes itself
    /// reads as written.
    #[test]
    fn a_package_the_update_does_not_write_for_a_pin_is_a_finding() {
        let regenerated = |from: &str, upstream: &str| regenerate(from, upstream, "10376058", "d5ead4ba", &[]).expect("the fixture parses").text;
        let builds_it = upstream_manifest("d5ead4ba", "e7c3dda");
        let aliased = pin_building(&regenerated(&workspace_manifest("10376058", "d5ead4ba"), &builds_it), "effectcraft-time", "effectcraft-engine");
        assert_eq!(
            generated_table_errors(&aliased, &regenerated(&aliased, &builds_it)),
            [
                "rust/Cargo.toml: [workspace.dependencies].effectcraft-time builds the package effectcraft-engine, where tools/update-upstream.sh pins it to build effectcraft-time: run tools/update-upstream.sh"
            ]
        );
        let takes_it = upstream_taking_time();
        let moved = regenerated(&workspace_manifest("10376058", "d5ead4ba"), &takes_it);
        assert_eq!(generated_table_errors(&moved, &regenerated(&moved, &takes_it)), Vec::<String>::new(), "the library alias the update writes");
        let swapped = pin_building(&moved, "effectcraft-time", "craft-elsewhere");
        assert_eq!(
            generated_table_errors(&swapped, &regenerated(&swapped, &takes_it)),
            [
                "rust/Cargo.toml: [workspace.dependencies].effectcraft-time builds the package craft-elsewhere, where tools/update-upstream.sh pins it to build craft-time: run tools/update-upstream.sh"
            ]
        );
    }

    /// A Craft library package upstream names among its own dependencies, but by no revision of the
    /// libraries (a path, a registry version, another repository), gives the update nothing to move the
    /// workspace's pin of it to, and stops it by name rather than leave a revision upstream never locked.
    #[test]
    fn a_craft_library_pin_upstream_names_by_no_revision_stops_the_update_by_name() {
        let library = "https://github.com/storytold/craft-libs";
        let ours = format!("{}craft-media = {{ git = \"{library}\", rev = \"0ld\" }}\n", workspace_manifest("10376058", "d5ead4ba"));
        for named in [
            "craft-media = { path = \"crates/media\" }",
            "craft-media = \"0.1\"",
            "craft-media = { git = \"https://github.com/someone/craft-libs\", rev = \"e7c3dda\" }",
        ] {
            let upstream = upstream_manifest("d5ead4ba", "e7c3dda").replace("[profile.dev.package.\"*\"]", &format!("{named}\n\n[profile.dev.package.\"*\"]"));
            let refused = regenerate(&ours, &upstream, "10376058", "d5ead4ba", &[]).err().unwrap_or_default();
            assert_eq!(
                refused,
                "rust/Cargo.toml: a Craft library pin the update cannot move: craft-media; the pinned EffectCraft names craft-media in its own dependencies with no Craft library revision to move it to",
                "{named}"
            );
        }
    }

    #[test]
    fn a_hand_written_patch_entry_or_profile_key_is_a_finding() {
        let ours = workspace_manifest("10376058", "d5ead4ba");
        let written = regenerate(&ours, &upstream_manifest("d5ead4ba", "e7c3dda"), "10376058", "d5ead4ba", &[]).expect("the fixture parses").text;
        let planted = written.replace("[patch.crates-io]", "[patch.crates-io]\nmy-copy = { path = \"../a-changed-effectcraft\" }");
        let errors = generated_table_errors(&planted, &written);
        assert!(errors.iter().any(|error| error.contains("[patch]")), "{errors:?}");
        let slower = written.replace("lto = \"thin\"", "lto = false");
        assert!(generated_table_errors(&slower, &written).iter().any(|error| error.contains("[profile.release]")));
        let unoptimised = written.replace("opt-level = 1", "opt-level = 0");
        assert!(generated_table_errors(&unoptimised, &written).iter().any(|error| error.contains("[profile.dev]") && error.contains("opt-level")));
        let one_crate = written.replace("[profile.dev.package.effectcraft-raster]\nopt-level = 3", "[profile.dev.package.effectcraft-raster]\nopt-level = 0");
        let errors = generated_table_errors(&one_crate, &written);
        assert!(errors.iter().any(|error| error.contains("[profile.dev]") && error.contains("package.effectcraft-raster")), "{errors:?}");
        let dropped = written.replace("[profile.dev.package.effectcraft-raster]\nopt-level = 3\n", "");
        assert!(generated_table_errors(&dropped, &written).iter().any(|error| error.contains("it lacks package.effectcraft-raster")));
    }

    fn lock_entry(name: &str, source: &str) -> String {
        format!("[[package]]\nname = \"{name}\"\nversion = \"0.1.0\"\nsource = \"{source}\"\n")
    }

    const EFFECTCRAFT_COMMIT: &str = "1037605800000000000000000000000000000000";
    const FILMCRAFT_SOURCE: &str = "git+https://github.com/storytold/filmcraft?rev=d5ead4ba#d5ead4ba11111111111111111111111111111111";
    const LIBRARY_SOURCE: &str = "git+https://github.com/storytold/craft-libs?rev=e7c3dda#e7c3dda222222222222222222222222222222222";
    /// The second Craft library revision upstream's own lock resolves, for one crate only: FilmCraft's.
    const FILMCRAFT_LIBRARY_SOURCE: &str = "git+https://github.com/storytold/craft-libs?rev=f0ad6c1e#f0ad6c1e33333333333333333333333333333333";

    /// The source the fixture's lock resolves every EffectCraft crate to: the pinned revision, at its full commit.
    fn effectcraft_source() -> String {
        format!("git+https://github.com/storytold/effectcraft?rev=10376058#{EFFECTCRAFT_COMMIT}")
    }

    fn good_lock() -> String {
        let mut text = lock_entry("craftbridge-core", "path+file:///repo/rust/core/craftbridge-core#0.1.0");
        for name in EFFECTCRAFT_CRATES {
            text.push_str(&lock_entry(name, &effectcraft_source()));
        }
        for name in core_named_upstream() {
            text.push_str(&lock_entry(name, FILMCRAFT_SOURCE));
        }
        text.push_str(&lock_entry("craft-docpath", LIBRARY_SOURCE));
        text.push_str(&lock_entry("craft-media", LIBRARY_SOURCE));
        text.push_str(&lock_entry("craft-media", FILMCRAFT_LIBRARY_SOURCE));
        text
    }

    /// Upstream's own lock for the fixture: EffectCraft's crates are its workspace members, so they carry
    /// no source; FilmCraft and the Craft libraries at the revisions it resolves, `craft-media` at two.
    fn upstream() -> BTreeMap<String, BTreeSet<String>> {
        let mut text = lock_entry("effectcraft-engine", "").replace("source = \"\"\n", "");
        for name in ["filmcraft-codecs", "filmcraft-isobmff", "filmcraft-time"] {
            text.push_str(&lock_entry(name, FILMCRAFT_SOURCE));
        }
        text.push_str(&lock_entry("craft-docpath", LIBRARY_SOURCE));
        text.push_str(&lock_entry("craft-media", LIBRARY_SOURCE));
        text.push_str(&lock_entry("craft-media", FILMCRAFT_LIBRARY_SOURCE));
        text.push_str(&lock_entry("serde", "registry+https://github.com/rust-lang/crates.io-index"));
        upstream_sources(&text).expect("the fixture parses")
    }

    fn fixture_pin() -> Pin {
        Pin { effectcraft_rev: "10376058".to_string(), filmcraft_rev: "d5ead4ba".to_string() }
    }

    fn lock_errors(lock: &str) -> Vec<String> {
        lock_errors_pinning(lock, &workspace_manifest("10376058", "d5ead4ba"))
    }

    /// The lock check's findings for `lock` against the packages the workspace manifest text `manifest` pins.
    fn lock_errors_pinning(lock: &str, manifest: &str) -> Vec<String> {
        let pinned = pinned_packages(manifest).expect("the fixture parses");
        lock_pin_errors(lock, &fixture_pin(), EFFECTCRAFT_COMMIT, &upstream(), &pinned).expect("the fixture parses")
    }

    #[test]
    fn the_locked_commit_is_the_full_one_the_pin_builds_whatever_its_spelling() {
        assert_eq!(locked_effectcraft_commit(&good_lock(), &fixture_pin()), Ok(EFFECTCRAFT_COMMIT.to_string()));
        let abbreviated = good_lock().replace("effectcraft?rev=10376058#", "effectcraft?rev=1037605#");
        let seven = Pin { effectcraft_rev: "1037605".to_string(), ..fixture_pin() };
        assert_eq!(locked_effectcraft_commit(&abbreviated, &seven), Ok(EFFECTCRAFT_COMMIT.to_string()));
        assert!(locked_effectcraft_commit(&abbreviated, &fixture_pin()).is_err_and(|error| error.contains("nothing builds")), "the lock is at another rev");
        let split = good_lock().replacen(EFFECTCRAFT_COMMIT, "1037605899999999999999999999999999999999", 1);
        assert!(locked_effectcraft_commit(&split, &fixture_pin()).is_err_and(|error| error.contains("two commits")));
        assert!(locked_effectcraft_commit("not a lock", &fixture_pin()).is_err());
    }

    #[test]
    fn the_lock_at_the_pin_passes_with_upstream_s_own_split() {
        let errors = lock_errors(&good_lock());
        assert!(errors.is_empty(), "craft-media at the two revisions upstream's own lock resolves is upstream's split: {errors:?}");
    }

    #[test]
    fn a_registry_a_fork_another_revision_or_a_path_copy_is_a_finding() {
        let registry =
            good_lock().replace("git+https://github.com/storytold/effectcraft?rev=10376058#", "registry+https://github.com/rust-lang/crates.io-index#");
        assert!(!lock_errors(&registry).is_empty(), "a registry copy of an EffectCraft crate");
        let fork = good_lock().replace("github.com/storytold/effectcraft", "github.com/someone/effectcraft");
        assert!(!lock_errors(&fork).is_empty(), "a fork is not the official revision");
        let moved = good_lock().replace("?rev=10376058", "?rev=anotherone");
        assert!(!lock_errors(&moved).is_empty(), "another revision is not the pin");
        let path_copy = good_lock().replacen(&format!("source = \"{}\"\n", effectcraft_source()), "", 1);
        let errors = lock_errors(&path_copy);
        assert!(errors.iter().any(|error| error.contains("effectcraft-engine") && error.contains("local path")), "{errors:?}");
        let other_library = good_lock().replace("craft-libs?rev=e7c3dda", "craft-libs?rev=deadbeef");
        assert!(!lock_errors(&other_library).is_empty(), "a Craft library at a revision upstream does not resolve");
    }

    /// The commit after the `#` is what Cargo builds, whatever the revision before it says, so a lock that
    /// keeps the pinned revision and swaps the commit builds code nobody pinned.
    #[test]
    fn a_lock_entry_is_checked_down_to_the_commit_cargo_builds() {
        let effectcraft = effectcraft_source();
        for (source, name) in [(effectcraft.as_str(), "effectcraft-engine"), (FILMCRAFT_SOURCE, "filmcraft-codecs"), (LIBRARY_SOURCE, "craft-docpath")] {
            let (base, _) = source.split_once('#').expect("a fixture source names its commit");
            let other = format!("{base}#{}", "9".repeat(40));
            let errors = lock_errors(&good_lock().replace(source, &other));
            assert!(errors.iter().any(|error| error.contains(name) && error.contains(&other)), "{name} at a commit nobody pinned: {errors:?}");
        }
    }

    /// The duplicate rule lets every Craft library split from the official repository through; this rule
    /// is what holds that split to upstream's own.
    #[test]
    fn a_second_copy_upstream_does_not_carry_is_a_finding() {
        let docpath_twice = format!("{}{}", good_lock(), lock_entry("craft-docpath", FILMCRAFT_LIBRARY_SOURCE));
        let errors = lock_errors(&docpath_twice);
        assert!(
            errors.len() == 1 && errors[0].contains("craft-docpath") && errors[0].contains("f0ad6c1e"),
            "craft-docpath at the revision upstream resolves only craft-media at: {errors:?}"
        );
        let ours_alone = format!("{}{}", good_lock(), lock_entry("craft-quit", LIBRARY_SOURCE));
        assert!(lock_errors(&ours_alone).is_empty(), "a library crate upstream does not use, once, from a revision upstream resolves");
        let ours_twice = format!("{ours_alone}{}", lock_entry("craft-quit", FILMCRAFT_LIBRARY_SOURCE));
        let errors = lock_errors(&ours_twice);
        assert!(errors.len() == 2 && errors.iter().all(|error| error.contains("craft-quit") && error.contains("one copy")), "{errors:?}");
        let film_from_libraries = format!("{}{}", good_lock(), lock_entry("filmcraft-new", LIBRARY_SOURCE));
        assert!(!lock_errors(&film_from_libraries).is_empty(), "a FilmCraft crate upstream does not use still comes from a FilmCraft source");
    }

    #[test]
    fn a_workspace_without_the_pinned_crates_in_lock_is_a_finding() {
        let lock = lock_entry("craftbridge-core", "path+file:///repo/rust/core/craftbridge-core#0.1.0");
        let errors = lock_errors(&lock);
        assert!(errors.iter().any(|error| error.contains("effectcraft-engine") && error.contains("depends on the pinned upstream")), "{errors:?}");
    }

    #[test]
    fn a_pin_is_a_commit_id_never_a_name_that_moves() {
        for rev in ["10376058", "103760584a60074c9aaeef686d2d05d89f08155e", "1037"] {
            assert!(commit_id(rev).is_ok(), "{rev}");
        }
        for rev in ["main", "main~32", "HEAD", "v0.24.1", "10376058^", "1037605G", "1037605A", "", &"1".repeat(41)] {
            assert!(commit_id(rev).is_err_and(|error| error.contains("no commit id")), "{rev}");
        }
    }

    /// A bare scratch cache that fetches from the official URL, with one commit, which main points at.
    fn official_scratch_cache(tag: &str) -> (Scratch, String) {
        let scratch = official_scratch(tag);
        let first = commit(&scratch, None, "one");
        point_main_at(&scratch, &first);
        (scratch, first)
    }

    /// One commit of the empty tree on the scratch repository.
    fn commit(cache: &Scratch, parent: Option<&str>, message: &str) -> String {
        crate::git::commit_files(&cache.0, parent, message, &[])
    }

    /// An official revision is a commit official main reaches, named by its id: an unmerged commit the
    /// cache happens to hold — a pull request's head, say — and a name or expression are refused, and so
    /// is a cache that fetches from anywhere but the official repository.
    #[test]
    fn an_official_revision_is_a_commit_official_main_reaches() {
        let (scratch, first) = official_scratch_cache("upstream-cache");
        let second = commit(&scratch, Some(&first), "two");
        let unmerged = commit(&scratch, Some(&first), "a pull request's head");
        point_main_at(&scratch, &second);
        crate::git::output(&scratch.0, &["--git-dir=.", "update-ref", "refs/pull/1/head", &unmerged]).unwrap();
        let cache = Cache::at(scratch.0.clone()).expect("a bare clone of the official repository");
        let abbreviated = second.get(..8).unwrap();
        assert_eq!(cache.official_commit(abbreviated).as_deref(), Ok(second.as_str()), "an abbreviated id of main's tip");
        assert_eq!(cache.official_commit(&first).as_deref(), Ok(first.as_str()), "a commit main reaches, in full");
        let refused = cache.official_commit(&unmerged).expect_err("a commit main does not reach");
        assert!(refused.contains("not on official main"), "{refused}");
        for name in ["main", "main~1", "HEAD"] {
            assert!(cache.official_commit(name).is_err_and(|error| error.contains("no commit id")), "{name} resolves, and moves");
        }
        crate::git::output(&scratch.0, &["--git-dir=.", "remote", "set-url", "origin", "https://github.com/someone/effectcraft"]).unwrap();
        assert!(Cache::at(scratch.0.clone()).is_err_and(|error| error.contains("someone/effectcraft")), "a fork's clone is no upstream cache");
        let empty = Scratch::new("upstream-cache-none");
        assert!(Cache::at(empty.0.clone()).is_err_and(|error| error.contains("no upstream cache")));
    }

    /// The oracle is built from the official repository at the full commit the pin names on official
    /// main, the commit the rule holds the workspace to: never the abbreviated spelling for Cargo to
    /// resolve by itself, and never a commit main does not reach.
    #[test]
    fn the_oracle_is_built_from_the_official_repository_at_the_pinned_commit() {
        let (scratch, first) = official_scratch_cache("upstream-oracle");
        let unmerged = commit(&scratch, Some(&first), "a pull request's head");
        let cache = Cache::at(scratch.0.clone()).expect("a bare clone of the official repository");
        let pin = |rev: &str| Pin { effectcraft_rev: rev.to_string(), filmcraft_rev: "d5ead4ba".to_string() };
        assert_eq!(source(&cache, &pin(first.get(..8).unwrap())), Ok(format!("https://github.com/storytold/effectcraft {first}")));
        let refused = source(&cache, &pin(unmerged.get(..8).unwrap())).expect_err("a commit main does not reach");
        assert!(refused.contains("not on official main") && refused.contains("pins EffectCraft at"), "{refused}");
    }

    #[test]
    fn a_cargo_configuration_may_not_patch_path_or_replace_around_the_pin() {
        // Cargo reads `[patch]`, the old `paths` key and `[source]` replacements from its configuration;
        // each stands between the build and the pinned upstream, so the gate names the configuration
        // carrying it and points the fix at the one place patches live.
        let carriers = |source: &str| -> Vec<String> {
            let document: toml::Value = toml::from_str(source).expect("the fixture parses");
            configuration_carriers(&document, "c")
        };
        let patch = carriers("[patch.crates-io]\neffectcraft-engine = { path = \"../local/effectcraft\" }\n");
        assert!(patch.iter().any(|error| error.contains("[patch]") && error.contains("rust/Cargo.toml")), "{patch:?}");
        let paths = carriers("paths = [\"../local/effectcraft\"]\n");
        assert_eq!(paths.len(), 1, "{paths:?}");
        assert!(paths[0].contains("paths") && paths[0].contains("local folder"), "{paths:?}");
        let vendored = "[source.effectcraft]\ngit = \"https://github.com/storytold/effectcraft\"\nrev = \"10376058\"\nreplace-with = \"vendored\"\n\n[source.vendored]\ndirectory = \"/elsewhere/vendor\"\n";
        let replaced = carriers(vendored);
        assert!(replaced.len() == 1 && replaced[0].contains("[source]"), "{replaced:?}");
    }

    /// The real table's bytes, so a scratch checkout reads exactly the switches the gate reads and a
    /// test cannot drift from what is actually refused. Read from the repository as it stands, the way
    /// the pins and lints tests read the doctor: a compiled-in copy would be a second copy of the table,
    /// and the `compiled` rule refuses a non-`.rs` file a build reads.
    fn switch_table() -> String {
        std::fs::read_to_string(crate::repo_root().join(SWITCH_TABLE)).unwrap()
    }

    /// A checkout under a scratch root, clean below and ready to be planted above.
    fn scratch_checkout(tag: &str) -> (Scratch, PathBuf) {
        let tree = Scratch::new(tag);
        tree.mkdir("checkout/rust");
        tree.write(&format!("checkout/{SWITCH_TABLE}"), switch_table());
        let checkout = tree.0.join("checkout");
        (tree, checkout)
    }

    #[test]
    fn a_carrier_in_the_repository_or_above_the_checkout_is_named_as_cargo_reads_it() {
        let (tree, checkout) = scratch_checkout("upstream-config-tree");
        tree.write("checkout/rust/.cargo/config.toml", "[alias]\nxtask = \"run --package xtask --\"\n");
        let errors = cargo_configuration_errors(&checkout, None);
        assert!(errors.is_empty(), "the workspace alias is what a configuration is for: {errors:?}");
        tree.write("checkout/rust/.cargo/config.toml", "[patch.crates-io]\nany = { path = \"../elsewhere\" }\n");
        tree.write(".cargo/config.toml", "[source.planted]\ndirectory = \"/elsewhere\"\n");
        let errors = cargo_configuration_errors(&checkout, None);
        assert_eq!(errors.len(), 2, "{errors:?}");
        assert!(errors.iter().any(|e| e.starts_with("rust/.cargo/config.toml: [patch]")), "{errors:?}");
        assert!(errors.iter().any(|e| e.ends_with("[source] replaces where Cargo takes crates from while the lock still names the official source, so a changed copy of the pinned upstream would build unseen") && e.contains(".cargo/config.toml")), "{errors:?}");
    }

    #[test]
    fn a_legacy_configuration_is_the_one_read_and_the_toml_one_beside_it_is_not() {
        // Cargo reads `.cargo/config` instead of `.cargo/config.toml` when both sit in one folder,
        // so the gate reads exactly what Cargo reads: a carrier only the unread file holds is no
        // finding, and once the file Cargo reads carries one itself, it names that file alone.
        let (tree, checkout) = scratch_checkout("upstream-config-legacy");
        tree.write("checkout/.cargo/config", "[net]\ngit-fetch-with-cli = true\n");
        tree.write("checkout/.cargo/config.toml", "paths = [\"/elsewhere\"]\n");
        assert!(cargo_configuration_errors(&checkout, None).is_empty(), "Cargo never reads the file the legacy one hides");
        tree.write("checkout/.cargo/config", "[patch.crates-io]\nany = { path = \"../elsewhere\" }\n");
        let errors = cargo_configuration_errors(&checkout, None);
        assert_eq!(errors.len(), 1, "{errors:?}");
        assert!(errors[0].starts_with(".cargo/config: [patch]"), "{errors:?}");
    }

    #[test]
    fn the_cargo_home_configuration_is_read_once_even_when_a_folder_above_is_cargo_home() {
        let (tree, checkout) = scratch_checkout("upstream-config-home");
        tree.write("cargo-home/config.toml", "paths = [\"/elsewhere\"]\n");
        let errors = cargo_configuration_errors(&checkout, Some(&tree.0.join("cargo-home")));
        assert_eq!(errors.len(), 1, "{errors:?}");
        assert!(errors[0].contains("cargo-home/config.toml") && errors[0].contains("paths"), "{errors:?}");
        // A cargo home that is also the `.cargo` of a folder above the checkout is one file, checked once.
        let (tree, checkout) = scratch_checkout("upstream-config-home-ancestor");
        tree.write("checkout/../.cargo/config.toml", "paths = [\"/elsewhere\"]\n");
        let home = tree.0.join(".cargo");
        let errors = cargo_configuration_errors(&checkout, Some(&home));
        assert_eq!(errors.len(), 1, "the same file is no two findings: {errors:?}");
    }

    #[test]
    fn configurations_pulled_in_by_include_are_read_as_if_written_into_the_file_that_includes_them() {
        let (tree, checkout) = scratch_checkout("upstream-config-include");
        let cargo_dir = "checkout/rust/.cargo";
        tree.write(&format!("{cargo_dir}/config.toml"), "include = [\"carriers.toml\", { path = \"none.toml\", optional = true }]\n");
        tree.write(&format!("{cargo_dir}/carriers.toml"), "[patch.crates-io]\nany = { path = \"../elsewhere\" }\n");
        let errors = cargo_configuration_errors(&checkout, None);
        assert_eq!(errors.len(), 1, "the optional include that is absent is no finding: {errors:?}");
        assert!(errors[0].contains("carriers.toml") && errors[0].contains("[patch]"), "{errors:?}");
        // An include Cargo itself would stop on is a finding naming the file that includes it,
        // whether the name is gone or is no configuration at all; a cycle of includes ends where it begins.
        tree.write(&format!("{cargo_dir}/config.toml"), "include = \"gone.toml\"\n");
        let errors = cargo_configuration_errors(&checkout, None);
        assert_eq!(errors.len(), 1, "{errors:?}");
        assert!(errors[0].contains("gone.toml` names no file"), "{errors:?}");
        tree.write(&format!("{cargo_dir}/config.toml"), "include = [\"loop-a.toml\", \"notes.txt\"]\n");
        tree.write(&format!("{cargo_dir}/loop-a.toml"), "include = [\"loop-b.toml\"]\n");
        tree.write(&format!("{cargo_dir}/loop-b.toml"), "include = [\"loop-a.toml\"]\n");
        tree.write(&format!("{cargo_dir}/notes.txt"), "[patch.crates-io]\nany = { path = \"../elsewhere\" }\n");
        let errors = cargo_configuration_errors(&checkout, None);
        assert_eq!(errors.len(), 1, "the cycle ends where it begins, and a non-`.toml` include is refused unread: {errors:?}");
        assert!(errors[0].contains("notes.txt"), "{errors:?}");
    }

    #[test]
    fn a_refused_switch_written_as_a_key_names_its_file_and_its_key() {
        // The switches tools/env.sh refuses in the environment, written instead as keys in a configuration
        // Cargo reads: every spelling a key has for Cargo is the same key here, because Cargo compiles
        // them to the same value — a dotted one-liner, an inline table, a separate table, a cfg predicate.
        let (tree, checkout) = scratch_checkout("upstream-switches-keys");
        let home = tree.0.join("cargo-home");
        tree.write("cargo-home/config.toml", "build.rustflags = \"--cap-lints=allow\"\n");
        let errors = cargo_configuration_errors(&checkout, Some(&home));
        assert!(errors.len() == 1 && errors[0].contains("cargo-home/config.toml") && errors[0].contains("build.rustflags"), "{errors:?}");
        tree.write("cargo-home/config.toml", "build = { rustc = \"/bin/echo\" }\n[profile]\nrelease.opt-level = 3\n");
        let errors = cargo_configuration_errors(&checkout, Some(&home));
        assert!(errors.len() == 2 && errors.iter().any(|e| e.contains("build.rustc")) && errors.iter().any(|e| e.contains("profile.release")), "{errors:?}");
        tree.write(
            "cargo-home/config.toml",
            "[target.'cfg(unix)']\nrunner = \"true\"\n[target.aarch64-apple-ios-sim]\nrustdocflags = [\"--test-args\", \"--skip\"]\n",
        );
        let errors = cargo_configuration_errors(&checkout, Some(&home));
        assert!(
            errors.len() == 2 && errors.iter().any(|e| e.contains("cfg(unix).runner")) && errors.iter().any(|e| e.contains("ios-sim.rustdocflags")),
            "{errors:?}"
        );
        // An `[env]` table sets a variable for every process the build starts, over the gate's own when
        // forced, so every entry is refused, whichever variable it names: a forced PATH hands rustc another
        // `cc` to link the test binaries with, a forced CLIPPY_ARGS replaces clippy's lint flags, and no
        // list of the variables those processes read is one the gate could keep.
        tree.write(
            "cargo-home/config.toml",
            "[env]\nPATH = { value = \"/elsewhere/bin:/usr/bin:/bin\", force = true }\nCLIPPY_ARGS = { value = \"-Aclippy::unwrap_used__CLIPPY_HACKERY__\", force = true }\nIPHONEOS_DEPLOYMENT_TARGET = \"17.0\"\n",
        );
        let errors = cargo_configuration_errors(&checkout, Some(&home));
        assert!(
            errors.len() == 3 && ["env.PATH", "env.CLIPPY_ARGS", "env.IPHONEOS_DEPLOYMENT_TARGET"].iter().all(|key| errors.iter().any(|e| e.contains(key))),
            "{errors:?}"
        );
        // A target's linker writes the binaries the gate runs, and every other key of a target table —
        // a dependency's build-script override above all — is refused by the catch-all line, each key once.
        tree.write(
            "cargo-home/config.toml",
            "[target.aarch64-apple-darwin]\nlinker = \"/elsewhere/cc\"\nrunner = \"true\"\n[target.aarch64-apple-darwin.rayon-core]\nrustc-cfg = []\n[target.x86_64-linux-android]\nar = \"/elsewhere/ar\"\n",
        );
        let errors = cargo_configuration_errors(&checkout, Some(&home));
        assert!(
            errors.len() == 4
                && ["darwin.linker hands rustc another linker", "darwin.runner runs in place", "darwin.rayon-core overrides", "android.ar overrides"]
                    .iter()
                    .all(|said| errors.iter().any(|e| e.contains(said))),
            "{errors:?}"
        );
        // A build target outside the tree sends the gate's own build of xtask to a <triple>/ folder,
        // where the gate cannot find the binary it built.
        tree.write("cargo-home/config.toml", "build.target = \"aarch64-apple-darwin\"\n");
        let errors = cargo_configuration_errors(&checkout, Some(&home));
        assert!(errors.len() == 1 && errors[0].contains("build.target"), "{errors:?}");
        // An include carries a switch into the build from the file that holds it, and that file is named.
        tree.write("cargo-home/config.toml", "include = [\"shared.toml\"]\n");
        tree.write("cargo-home/shared.toml", "[alias]\nclippy = \"test --no-run\"\n");
        let errors = cargo_configuration_errors(&checkout, Some(&home));
        assert!(errors.len() == 1 && errors[0].contains("shared.toml") && errors[0].contains("alias.clippy"), "{errors:?}");
    }

    /// A lockfile path moves the build onto a Cargo.lock other than the committed rust/Cargo.lock the
    /// rules judge: a copy of that lock at another revision passes --locked while everything builds
    /// from the copy, around the pin. Both of Cargo's spellings of the key are the same key here.
    #[test]
    fn a_lockfile_path_written_as_a_key_names_its_file_and_its_key() {
        let (tree, checkout) = scratch_checkout("upstream-lockfile-path-keys");
        let home = tree.0.join("cargo-home");
        tree.write("cargo-home/config.toml", "resolver.lockfile-path = \"/elsewhere/Cargo.lock\"\n");
        let errors = cargo_configuration_errors(&checkout, Some(&home));
        assert!(errors.len() == 1 && errors[0].contains("cargo-home/config.toml") && errors[0].contains("resolver.lockfile-path"), "{errors:?}");
        tree.write("cargo-home/config.toml", "[resolver]\nlockfile-path = \"/elsewhere/Cargo.lock\"\n");
        let errors = cargo_configuration_errors(&checkout, Some(&home));
        assert!(errors.len() == 1 && errors[0].contains("resolver.lockfile-path"), "{errors:?}");
        // Its variable written into an `[env]` table is refused with every other `[env]` entry.
        tree.write("cargo-home/config.toml", "[env]\nCARGO_RESOLVER_LOCKFILE_PATH = \"/elsewhere/Cargo.lock\"\n");
        let errors = cargo_configuration_errors(&checkout, Some(&home));
        assert!(errors.len() == 1 && errors[0].contains("env.CARGO_RESOLVER_LOCKFILE_PATH"), "{errors:?}");
    }

    #[test]
    fn the_committed_configuration_may_set_only_what_it_holds_today() {
        // The exception for rust/.cargo/config.toml is exactly the names it holds today: the xtask alias,
        // in either form, while it still runs the xtask package — nothing else from the table, in the
        // committed file or anywhere Cargo else reads.
        let (tree, checkout) = scratch_checkout("upstream-switches-committed");
        let config = "checkout/rust/.cargo/config.toml";
        tree.write(config, "[alias]\nxtask = \"run --package xtask --locked --quiet --\"\n");
        assert!(cargo_configuration_errors(&checkout, None).is_empty());
        tree.write(config, "[alias]\nxtask = [\"run\", \"-p\", \"xtask\", \"--\"]\n");
        assert!(cargo_configuration_errors(&checkout, None).is_empty(), "the list form of the gate's alias");
        tree.write(config, "[alias]\nxtask = \"test --no-run\"\n");
        let errors = cargo_configuration_errors(&checkout, None);
        assert!(errors.len() == 1 && errors[0].contains("alias.xtask must run the xtask package"), "{errors:?}");
        tree.write(
            config,
            "[alias]\nxtask = \"run --package xtask --\"\nfmt = [\"version\"]\n[build]\nrustflags = [\"-C\", \"link-arg=-Wl,-z,max-page-size=16384\"]\n",
        );
        let errors = cargo_configuration_errors(&checkout, None);
        assert!(
            errors.len() == 2
                && errors.iter().any(|e| e.starts_with("rust/.cargo/config.toml: alias.fmt"))
                && errors.iter().any(|e| e.contains("build.rustflags")),
            "a rustflags is refused as a key whatever it holds: {errors:?}"
        );
    }

    #[test]
    fn a_broken_switch_table_refuses_to_judge_at_all() {
        // Silence from the table would read as a clean machine: a missing or malformed table fails loudly.
        let tree = Scratch::new("upstream-switches-table");
        tree.mkdir("checkout/rust");
        let checkout = tree.0.join("checkout");
        let errors = cargo_configuration_errors(&checkout, None);
        assert!(errors.len() == 1 && errors[0].contains("tools/refused-switches.tsv"), "{errors:?}");
        tree.write(&format!("checkout/{SWITCH_TABLE}"), "# comment\nbuild.rustflags\tonly-one-field\n");
        let errors = cargo_configuration_errors(&checkout, None);
        assert!(errors.len() == 1 && errors[0].contains("line 2") && errors[0].contains("four"), "{errors:?}");
        // A line that names nothing to refuse, and a variable a shell glob would read otherwise than this
        // reader does, each stop the check rather than judge by a table the two readers disagree on.
        tree.write(&format!("checkout/{SWITCH_TABLE}"), "-\t-\t-\tnothing named\n");
        let errors = cargo_configuration_errors(&checkout, None);
        assert!(errors.len() == 1 && errors[0].contains("names neither a key nor a variable"), "{errors:?}");
        for pattern in ["CARGO_*_TARGET_*", "CARGO_PROFILE_?", "RUST[CF]"] {
            tree.write(&format!("checkout/{SWITCH_TABLE}"), format!("-\t{pattern}\t-\twhy\n"));
            let errors = cargo_configuration_errors(&checkout, None);
            assert!(errors.len() == 1 && errors[0].contains(&format!("`{pattern}`")), "{errors:?}");
        }
    }

    #[test]
    fn a_cargo_configuration_planted_in_a_real_tree_is_caught() {
        // Not a made-up checkout: the copy of the real rust/ reads clean as it stands, tree file
        // included, and one refused switch planted into that real file is named by the same walk.
        let copy = crate::scratch::rust_tree_copy("upstream-config-real");
        std::fs::create_dir_all(copy.0.join("tools")).unwrap();
        std::fs::write(copy.0.join(SWITCH_TABLE), switch_table()).unwrap();
        assert!(cargo_configuration_errors(&copy.0, None).is_empty(), "the tree as it stands reads clean: pins, carriers, and switches alike");
        let config = copy.0.join(crate::machinery::CARGO_CONFIGURATION);
        let original = std::fs::read_to_string(&config).unwrap();
        std::fs::write(&config, format!("{original}\n[build]\nrustflags = [\"-Aclippy::unwrap_used\"]\n")).unwrap();
        let errors = cargo_configuration_errors(&copy.0, None);
        assert!(errors.len() == 1 && errors[0].starts_with("rust/.cargo/config.toml: build.rustflags"), "{errors:?}");
    }

    #[test]
    fn a_rerun_by_the_full_id_keeps_the_spelling_the_tree_already_holds() {
        // The pin is the commit, not the way its id is written: a tree naming it in full, or in
        // eight characters, already holds what the same revision's script writes and says so.
        let (scratch, only) = official_scratch_cache("upstream-rev-text");
        let cache = Cache::at(scratch.0.clone()).expect("a bare clone of the official repository");
        let abbreviated = workspace_manifest(only.get(..8).unwrap(), "d5ead4ba");
        assert_eq!(rev_text(&abbreviated, &only, &cache), only.get(..8).unwrap(), "a rerun takes the tree's own spelling");
        let in_full = workspace_manifest(&only, "d5ead4ba");
        assert_eq!(rev_text(&in_full, &only, &cache), only, "a tree written in full stays in full");
        let next = commit(&scratch, Some(&only), "two");
        point_main_at(&scratch, &next);
        assert_eq!(rev_text(&abbreviated, &next, &cache), next, "another revision is written in full");
    }

    /// The child half of the test below: run only when the parent starts it with a Cargo home of its own and git
    /// configuration that serves the official URL from the scratch cache, so Cargo resolves the pin from it.
    #[test]
    #[ignore = "run by a_move_typed_by_an_abbreviated_id_is_written_in_full, with CARGO_HOME, CARGO_HTTP_PROXY and GIT_CONFIG_COUNT set"]
    fn child_moves_the_pin_by_an_abbreviated_id() {
        let (Some(cache), Some(tree), Some(next)) =
            (std::env::var_os("XTASK_UPSTREAM_MOVE_CACHE"), std::env::var_os("XTASK_UPSTREAM_MOVE_TREE"), std::env::var("XTASK_UPSTREAM_MOVE_TO").ok())
        else {
            return;
        };
        let (cache, tree) = (Cache::at(PathBuf::from(cache)).unwrap(), PathBuf::from(tree));
        let abbreviated = next.get(..8).unwrap();
        let (said, written) = pinned_in(&tree, &cache, abbreviated).unwrap();
        assert!(said.starts_with(&format!("pinned effectcraft {next} ({next}), ")) && written.seeded, "{said}");
        let manifest = std::fs::read_to_string(tree.join(MANIFEST)).unwrap();
        let document: toml::Value = toml::from_str(&manifest).unwrap();
        for name in EFFECTCRAFT_CRATES {
            assert_eq!(document["workspace"]["dependencies"][name]["rev"].as_str(), Some(next.as_str()), "{name}: {manifest}");
        }
        let lock = std::fs::read_to_string(tree.join(LOCK)).unwrap();
        assert!(lock.contains(&format!("source = \"git+https://github.com/storytold/effectcraft?rev={next}#{next}\"")), "{lock}");
        for rerun in [abbreviated, next.as_str()] {
            assert_eq!(pinned_in(&tree, &cache, rerun).unwrap().1, Written::default(), "a rerun by {rerun} writes nothing");
        }
        assert_eq!(std::fs::read_to_string(tree.join(MANIFEST)).unwrap(), manifest);
        assert_eq!(std::fs::read_to_string(tree.join(LOCK)).unwrap(), lock);
    }

    /// A move typed by an abbreviated id, from a tree naming another commit by one, writes the commit's id in
    /// full in every pin, and Cargo carries that spelling into the lock's source strings: a reader of either
    /// file compares one spelling of the pin, whoever moved it. Cargo reads its home and git's configuration
    /// from its environment, which a test cannot set on its own process while other tests run beside it, so a
    /// child makes the move; the proxy leads nowhere, so nothing it starts can reach the network.
    #[test]
    fn a_move_typed_by_an_abbreviated_id_is_written_in_full() {
        let manifest = format!("[workspace]\nmembers = [\"crates/engine\"]\n\n{}", upstream_manifest("d5ead4ba", "e7c3dda"));
        let upstream: &[(&str, &str)] = &[
            ("Cargo.toml", &manifest.replace("[patch.crates-io]\nserde = { git = \"https://github.com/storytold/example\", rev = \"beef\" }\n", "")),
            ("Cargo.lock", "# upstream's lock\n"),
            ("crates/engine/Cargo.toml", "[package]\nname = \"effectcraft-engine\"\nversion = \"0.1.0\"\nedition = \"2024\"\n"),
            ("crates/engine/src/lib.rs", ""),
        ];
        let scratch = official_scratch("upstream-move");
        let held = crate::git::commit_files(&scratch.0, None, "held", upstream);
        let next = crate::git::commit_files(&scratch.0, Some(&held), "next", upstream);
        point_main_at(&scratch, &next);
        let tree = Scratch::new("upstream-move-tree");
        let ours = workspace_manifest(held.get(..8).unwrap(), "d5ead4ba").replace("resolver = \"3\"\n", "resolver = \"3\"\nmembers = [\"member\"]\n");
        tree.write(MANIFEST, ours.replace("craftbridge-core = { path = \"core/craftbridge-core\" }\n", ""));
        tree.write(LOCK, "# the lock as Cargo resolved it on the commit held\n");
        tree.write(
            "rust/member/Cargo.toml",
            "[package]\nname = \"member\"\nversion = \"0.1.0\"\nedition = \"2024\"\n\n[dependencies]\neffectcraft-engine.workspace = true\n",
        );
        tree.write("rust/member/src/lib.rs", "");
        let home = Scratch::new("upstream-move-cargo-home");
        craftbridge_process::rerun(
            "upstream::tests::child_moves_the_pin_by_an_abbreviated_id",
            &[
                ("CARGO_HOME", home.0.as_os_str()),
                ("CARGO_NET_GIT_FETCH_WITH_CLI", std::ffi::OsStr::new("true")),
                ("CARGO_HTTP_PROXY", std::ffi::OsStr::new("http://127.0.0.1:1")),
                ("GIT_CONFIG_COUNT", std::ffi::OsStr::new("1")),
                ("GIT_CONFIG_KEY_0", std::ffi::OsStr::new(&format!("url.file://{}.insteadOf", scratch.0.display()))),
                ("GIT_CONFIG_VALUE_0", std::ffi::OsStr::new("https://github.com/storytold/effectcraft")),
                ("XTASK_UPSTREAM_MOVE_CACHE", scratch.0.as_os_str()),
                ("XTASK_UPSTREAM_MOVE_TREE", tree.0.as_os_str()),
                ("XTASK_UPSTREAM_MOVE_TO", std::ffi::OsStr::new(&next)),
            ],
            "the move was not written in full",
        )
        .unwrap();
    }

    #[test]
    fn a_carrier_in_the_environment_is_named_by_its_variable() {
        let environment = [
            ("CARGO_SOURCE_FILMLIBS_REPLACE_WITH", "PLANTED"),
            ("CARGO_SOURCE_PLANTED_DIRECTORY", "/elsewhere"),
            ("CARGO_PATCH_CRATES_IO_ANY_PATH", "/elsewhere"),
            ("CARGO_PATHS", "/elsewhere"),
            ("CARGO_HOME", "/home/.cargo"),
            ("CARGO_SOURCES", "not a key Cargo reads"),
            ("CARGO_PKG_NAME", "xtask"),
        ]
        .map(|(name, value)| (std::ffi::OsString::from(name), std::ffi::OsString::from(value)));
        let errors = environment_carriers(environment);
        assert_eq!(errors.len(), 4, "the four carriers and none of the rest: {errors:?}");
        for (name, carrier) in [
            ("CARGO_SOURCE_FILMLIBS_REPLACE_WITH", "[source]"),
            ("CARGO_SOURCE_PLANTED_DIRECTORY", "[source]"),
            ("CARGO_PATCH_CRATES_IO_ANY_PATH", "[patch]"),
            ("CARGO_PATHS", "paths"),
        ] {
            assert!(errors.iter().any(|error| error.contains(&format!("environment's {name}:")) && error.contains(carrier)), "{name}: {errors:?}");
        }
    }

    /// The URL the cache fetches from is the one its fetches really use: a rewrite in the cache's own
    /// configuration points them elsewhere, and is refused.
    #[test]
    fn a_cache_whose_own_configuration_rewrites_the_official_url_is_refused() {
        let (scratch, _) = official_scratch_cache("upstream-cache-rewritten");
        assert!(Cache::at(scratch.0.clone()).is_ok());
        crate::git::output(&scratch.0, &["--git-dir=.", "config", "url./elsewhere/effectcraft.git.insteadOf", "https://github.com/storytold/effectcraft"])
            .unwrap();
        assert!(Cache::at(scratch.0.clone()).is_err_and(|error| error.contains("/elsewhere/effectcraft.git")), "the rewritten URL is what it fetches from");
    }

    /// The child half of the test below: run only when the parent starts it with git configuration that
    /// rewrites the official URL — the same rewrite in the user's file, the system's file and the
    /// environment, the route plain git still honors shown first, so the cache's answer can only come from
    /// its own configuration.
    #[test]
    #[ignore = "run by the_machine_s_git_configuration_cannot_redirect_the_cache, with GIT_CONFIG_GLOBAL, GIT_CONFIG_SYSTEM and GIT_CONFIG_COUNT set"]
    fn child_opens_the_cache_past_a_machine_rewrite() {
        let Some(own) = std::env::var_os("XTASK_UPSTREAM_CACHE_OWN") else { return };
        let own = PathBuf::from(own);
        let plain = crate::git::output(&own, &["--git-dir=.", "ls-remote", "--get-url", "origin"]).unwrap();
        assert_eq!(String::from_utf8_lossy(&plain).trim(), "/elsewhere/effectcraft.git", "the machine's configuration does rewrite the URL for plain git");
        let cache = Cache::at(own).unwrap();
        assert_eq!(cache.git(&["ls-remote", "--get-url", "origin"]).unwrap(), "https://github.com/storytold/effectcraft", "the cache's git never reads it");
    }

    /// A `url.<base>.insteadOf` would fill the cache's main, which decides what is official, from wherever
    /// it points. Git takes that setting from the user's file, the system's file and the environment, the
    /// environment above every file, so the cache's git reads none of them: only the cache's own
    /// configuration, which [`Cache::at`] holds to the official URL.
    #[test]
    fn the_machine_s_git_configuration_cannot_redirect_the_cache() {
        let (scratch, _) = official_scratch_cache("upstream-cache-machine");
        let machine = Scratch::new("upstream-cache-machine-config");
        machine.write("gitconfig", "[url \"/elsewhere/effectcraft.git\"]\n\tinsteadOf = https://github.com/storytold/effectcraft\n");
        craftbridge_process::rerun(
            "upstream::tests::child_opens_the_cache_past_a_machine_rewrite",
            &[
                ("GIT_CONFIG_GLOBAL", machine.0.join("gitconfig").as_os_str()),
                ("GIT_CONFIG_SYSTEM", machine.0.join("gitconfig").as_os_str()),
                ("GIT_CONFIG_COUNT", std::ffi::OsStr::new("1")),
                ("GIT_CONFIG_KEY_0", std::ffi::OsStr::new("url./elsewhere/effectcraft.git.insteadOf")),
                ("GIT_CONFIG_VALUE_0", std::ffi::OsStr::new("https://github.com/storytold/effectcraft")),
                ("XTASK_UPSTREAM_CACHE_OWN", scratch.0.as_os_str()),
            ],
            "the cache did not open past the machine's rewrite",
        )
        .unwrap();
    }

    /// The child half of the test below: run only when the parent aims the machine's cache variable at a
    /// folder that is not there.
    #[test]
    #[ignore = "run by a_machine_without_the_cache_is_told_the_run_that_makes_it, with CRAFTBRIDGE_UPSTREAM_CACHE naming a folder that is not there"]
    fn child_meets_no_cache() {
        let Some(missing) = std::env::var_os("XTASK_UPSTREAM_MISSING_CACHE") else { return };
        assert_eq!(
            pin_cache("10376058").err(),
            Some(format!(
                "there is no upstream cache at {}; run tools/update-upstream.sh 10376058, which fetches the pinned revision and, on a tree that already holds it exactly as the script wrote it, writes nothing",
                Path::new(&missing).display()
            ))
        );
    }

    /// A machine whose cache lacks the pin is told the run that fetches it, and that the run writes nothing
    /// on a tree holding the revision as the script wrote it, not on every tree holding it: one whose tables
    /// were edited by hand gets them written back. The variable is the machine's, which a test cannot set on
    /// its own process while other tests run beside it, so a child meets it.
    #[test]
    fn a_machine_without_the_cache_is_told_the_run_that_makes_it() {
        let scratch = Scratch::new("upstream-missing-cache");
        let missing = scratch.0.join("effectcraft");
        craftbridge_process::rerun(
            "upstream::tests::child_meets_no_cache",
            &[("CRAFTBRIDGE_UPSTREAM_CACHE", missing.as_os_str()), ("XTASK_UPSTREAM_MISSING_CACHE", missing.as_os_str())],
            "a machine without the cache was not told the run that makes it",
        )
        .unwrap();
    }

    #[test]
    fn a_relative_cargo_home_lies_in_rust_where_the_gate_runs_cargo() {
        let rust = Path::new("/repo/rust");
        assert_eq!(cargo_home(Some(".home".into()), Some("/u".into()), rust), Some(PathBuf::from("/repo/rust/.home")));
        assert_eq!(cargo_home(Some("/abs/home".into()), Some("/u".into()), rust), Some(PathBuf::from("/abs/home")));
        assert_eq!(cargo_home(None, Some("/u".into()), rust), Some(PathBuf::from("/u/.cargo")));
        assert_eq!(cargo_home(Some("".into()), None, rust), None);
    }
}
