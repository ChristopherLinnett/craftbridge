//! Which commands replace the session's project, derived from the pinned engine's own sources.
//!
//! A command that ends in `Session::replace_project` — directly, or through a command it runs —
//! leaves the caller holding a different project than before it ran, ids counting again from the
//! first composition. Every command needs that answer, so it cannot be a list kept by hand: a
//! hand-written list outlives its truth the moment the pin moves. This reads the answer off the
//! engine instead, as the rest of the surface is read from the engine, and a regeneration at a new
//! pin answers anew.
//!
//! The registry cannot answer it: a command spec names its handler, and the answer lives in what
//! handlers do. So this reads the pinned crate's sources — the checkout Cargo built the linked
//! engine from, parsed with `syn` as the language holds it — and follows, for every command, the
//! calls that carry *the caller's own session* onward:
//!
//! * `s.replace_project(..)` on the session a handler was given is a replacement;
//! * a call that hands that session to another function carries the question into it — a sibling
//!   handler, a module's helper, a method of the session itself — wherever the argument lands;
//! * `s.execute("id", ..)`, a command name written in the call, reaches what that command reaches;
//! * a runner — the dispatch with a name that came from data — is bound by the data it actually
//!   runs: one whose calls reach the engine's `tutorials`, whose lists this reads through the
//!   engine's own public function, replaces when one of those lists holds a replacing command. A
//!   runner whose data comes from its caller — a batch of steps, a script's text, an exec's
//!   arguments — runs only what it is handed and no replacement of its own account.
//!
//! Whose session a replacement lands on is what makes it the caller's, so a session a function
//! made itself — a thumbnail's throwaway, a worker's own, a watch folder's scratch open — never
//! counts as the caller's: only a binding that flows from the handler's own session argument is
//! live, and a `let` that binds a fresh session retires its name. Edges travel only where the
//! session travels: a name called on an iterator, another `find` among them, carries nothing, and
//! a runner reaches the tutorial lists only through calls that hold the session. A command the
//! confined engine refuses, or the plugin's door withholds, carries no mark in the file: no app
//! can call one, and a mark on an entry no facade gives would name a replacement no caller can
//! ever cause.
//!
//! Calls hidden in a macro's tokens — a `vec![cmd!(..)]`, a handler written as a closure in one,
//! a `vec![CommandSpec { .. }]` — are read by re-parsing the tokens as expressions, which is what
//! the engine's registry itself is built from. A spec whose handler this cannot name fails the
//! build naming the command: unread must never read as unmarked, and a silent miss is the stale
//! mark this module exists to refuse. Test code — whole `tests` folders, `tests.rs` files, and
//! bodies gated to `cfg(test)` or `cfg(bench)` — is no command's run and is read nowhere.

use crate::model::Surface;
use proc_macro2::{Delimiter, TokenStream, TokenTree};
use std::collections::{BTreeMap, BTreeSet, HashSet};
use std::path::{Path, PathBuf};
use syn::parse::Parser;
use syn::visit::Visit;
use syn::{Attribute, Expr, File, Lit, Member, Meta, Pat};

/// The session methods a handler runs another command through, each on the same session it was
/// given: a name written beside them is an edge to that command, and a name coming from data makes
/// the handler a runner over whatever that data holds.
const DISPATCH: [&str; 3] = ["execute", "execute_checked", "execute_for_script"];
/// The one function every replacement of a project goes through.
const REPLACER: &str = "replace_project";
/// The engine's own reader of its tutorial lists: the runner whose calls reach it runs those lists.
const LIST_READER: &str = "tutorials";
/// The shape a registered command answers as, whether the macros build it or a local helper does.
const SPEC_TYPE: &str = "CommandSpec";
/// A hand laid on a callee's `self` slot, as distinct from a hand laid on a numbered argument.
const SELF_SLOT: usize = usize::MAX;

/// Mark the surface's commands with what the engine at `pin` says: `replacesProject` names a
/// command whose run ends in the replacement of the session it ran on, carried only by entries an
/// app can actually call.
pub(crate) fn apply(surface: &mut Surface, pin: &str) -> Result<(), String> {
    let marked = replacing_at(pin)?;
    for command in &mut surface.commands {
        command.replaces_project = marked.contains(command.id.as_str()) && command.callable();
    }
    Ok(())
}

/// Every command id that replaces its session's project at `pin`, before the intersection with
/// what an app can call at all — the engine's own answer, refused entries included.
pub(crate) fn replacing_at(pin: &str) -> Result<BTreeSet<String>, String> {
    replacing_in(&engine_source(pin)?, &shown_commands())
}

/// The ids the engine's tutorial lists name in their steps' show lists, read through the engine's
/// public function rather than read out of its source.
fn shown_commands() -> Vec<String> {
    effectcraft_engine::learn::tutorials()
        .iter()
        .flat_map(|tutorial| tutorial.steps.iter())
        .flat_map(|step| step.show.iter())
        .map(|(id, _)| id.clone())
        .collect()
}

/// The pinned engine's sources, where Cargo keeps the checkout its rev names: under the cargo
/// home's `git/checkouts` sits a folder per remote and, within it, a folder per revision spelled
/// as Cargo shortened it, so a directory matches when the pin starts with its name. Nothing here
/// writes to any of it.
fn engine_source(pin: &str) -> Result<PathBuf, String> {
    let cargo_home = std::env::var_os("CARGO_HOME")
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("HOME").map(|home| PathBuf::from(home).join(".cargo")))
        .ok_or("no cargo home to find the pinned engine's sources in: set CARGO_HOME")?;
    let checkouts = cargo_home.join("git").join("checkouts");
    let wanted = pin.to_lowercase();
    let mut found: Option<PathBuf> = None;
    for remote in entries_of(&checkouts, true)? {
        if !remote.file_name().is_some_and(|name| name.to_string_lossy().starts_with("effectcraft-")) {
            continue;
        }
        for revision in entries_of(&remote, true)? {
            let short = revision.file_name().map(|name| name.to_string_lossy().to_lowercase()).unwrap_or_default();
            if short.len() >= 7 && wanted.starts_with(short.as_str()) {
                let source = revision.join("crates").join("engine").join("src");
                if source.is_dir() {
                    if found.is_some() {
                        return Err(format!("two checkouts claim the pin {pin} under {}", checkouts.display()));
                    }
                    found = Some(source);
                }
            }
        }
    }
    found.ok_or_else(|| format!("the pinned engine's sources are not under {}: fetch the workspace's pin before regenerating", checkouts.display()))
}

/// The paths inside `folder`, sorted, failing with its name: every read of the tree answers a
/// path, so nothing downstream has to guess which listing went wrong. `dirs_only` keeps folders
/// alone: the checkout hunt reads only directories, where a stray file is no revision, while the
/// crate walk takes the listing whole and sorts files from folders itself.
fn entries_of(folder: &Path, dirs_only: bool) -> Result<Vec<PathBuf>, String> {
    let entries = std::fs::read_dir(folder).map_err(|error| format!("cannot read {}: {error}", folder.display()))?;
    let mut paths = Vec::new();
    for entry in entries {
        let path = entry.map_err(|error| format!("cannot read {}: {error}", folder.display()))?.path();
        if !dirs_only || path.is_dir() {
            paths.push(path);
        }
    }
    paths.sort();
    Ok(paths)
}

/// One function of the engine: the file that defines it, the arguments a call hands it (`self`
/// first where it takes one) and its body as the tree holds it. A command's handler written as a closure is a
/// function too, under the command's own id — and a closure is an expression, not a block, so the
/// two kinds of body are kept apart; `by_name` finds every one of a name.
struct Function {
    file: String,
    args: Vec<String>,
    body: Stored,
}

/// A body as found: a `fn`'s block, or a closure's single expression.
#[derive(Clone)]
enum Stored {
    Block(syn::Block),
    Expr(syn::Expr),
}

/// One registered command: its id and the functions it can run — every function of the name its
/// spec spells, since a reading that cannot tell two same-named definitions apart answers for all
/// of them and marks too many rather than too few.
struct Spec {
    id: String,
    handlers: Vec<usize>,
}

/// What the passes over the crate's sources learn; `errors` carries what a registration said that
/// this reading cannot name, out of a syntax-tree walk that has no way to return one.
#[derive(Default)]
struct Pinned {
    functions: Vec<Function>,
    by_name: BTreeMap<String, Vec<usize>>,
    specs: Vec<Spec>,
    /// Registrations the walk met but could not bind yet: a handler names a function the walk may
    /// only see in a later file, so every one of them is bound only once the whole crate is read.
    deferred: Vec<(String, Expr, String)>,
    helpers: HashSet<String>,
    /// The engine's own `macro_rules` that define handlers or registrations, by name: a command
    /// registered through one is only seen once the macro's call is expanded, and a macro of this
    /// crate that is neither is no command's door and is not kept.
    defs: BTreeMap<String, Def>,
    errors: Vec<String>,
}

/// What one reading of one body learns under one set of live arguments.
#[derive(Default, PartialEq)]
struct Reading {
    /// The session it was given ends the body in a replacement.
    replaces: bool,
    /// A command name written beside the dispatch, run on the session it was given.
    runs: BTreeSet<String>,
    /// The dispatch, with a name that came from data.
    runner: bool,
    /// Where the body handed the session on: the callee's name, whether the call was a method
    /// call, and the hand — an argument's place in the call, or [`SELF_SLOT`] for the receiver
    /// itself.
    hands: BTreeSet<(String, bool, usize)>,
    /// The callee's name, from a call by name or a method call on the session itself: the edges
    /// a runner's reach to the tutorial lists travels, and nothing else travels them.
    calls: BTreeSet<String>,
}

/// Mark every command whose sources say it replaces its session's project, given the command ids
/// the tutorial lists hold. The public door reads a real checkout and the engine's own lists
/// together; tests hand these two to it directly.
pub(crate) fn replacing_in(source: &Path, shown: &[String]) -> Result<BTreeSet<String>, String> {
    let pinned = read_crate(source)?;
    Ok(marks(&pinned, shown))
}

/// Parse every file of the crate and read the functions, the registrations and the spec helpers
/// out of them. A file `syn` cannot parse fails the run by name: an engine checkout always parses,
/// so one that does not is a pin this reader has outlived, not a file to skip.
fn read_crate(source: &Path) -> Result<Pinned, String> {
    let mut parsed: Vec<(String, File)> = Vec::new();
    for file in rust_files(source)? {
        let text = std::fs::read_to_string(&file).map_err(|error| format!("cannot read {}: {error}", file.display()))?;
        let tree: File = syn::parse_file(&text).map_err(|error| format!("{}: the pinned engine's source does not parse: {error}", file.display()))?;
        parsed.push((file.display().to_string(), tree));
    }
    let mut pinned = Pinned::default();
    for (_, tree) in &parsed {
        Helpers { pinned: &mut pinned }.visit_file(tree);
    }
    for (name, tree) in &parsed {
        Index { file: name.clone(), pinned: &mut pinned, current: None, nested: 0 }.visit_file(tree);
    }
    for (id, run, file) in std::mem::take(&mut pinned.deferred) {
        match bind(&mut pinned, &file, &id, &run) {
            Ok(spec) => pinned.specs.push(spec),
            Err(error) => pinned.errors.push(error),
        }
    }
    if let Some(error) = pinned.errors.first() {
        return Err(error.clone());
    }
    if pinned.specs.is_empty() {
        return Err(format!("{}: no command registered where commands are registered: the engine's registry moved", source.display()));
    }
    Ok(pinned)
}

/// Every `.rs` of the crate's own compiled code, sorted, so the walk answers the same way twice.
/// Test code is no command's run: a folder or file named `tests` holds the modules a crate
/// declares as `#[cfg(test)] mod tests;` without the gate's attribute to be seen on the file
/// itself, and is left out along with what `cfg_test` hides inside the files that are read.
fn rust_files(folder: &Path) -> Result<Vec<PathBuf>, String> {
    let mut found = Vec::new();
    let mut stack = vec![folder.to_path_buf()];
    while let Some(dir) = stack.pop() {
        for entry in entries_of(&dir, false)? {
            if entry.is_dir() {
                if !entry.file_name().is_some_and(|name| name == "tests") {
                    stack.push(entry);
                }
            } else if entry.extension().is_some_and(|dot| dot == "rs") && !entry.file_name().is_some_and(|name| name == "tests.rs") {
                found.push(entry);
            }
        }
    }
    found.sort();
    Ok(found)
}

/// Does this attribute gate a body to `cargo test` or `cargo bench`? Test code read as engine code
/// would mark replacements no command ever takes.
fn cfg_test(attrs: &[Attribute]) -> bool {
    attrs.iter().any(|attr| {
        let Meta::List(list) = &attr.meta else { return false };
        if !list.path.is_ident("cfg") {
            return false;
        }
        list.tokens.to_string().split(['(', ' ', '!', '&', '|']).any(|word| word == "test" || word == "bench")
    })
}

/// The names a pattern binds, every arm of an or-pattern among them.
fn bound(pat: &Pat) -> Vec<String> {
    struct Bind(BTreeSet<String>);
    impl<'ast> Visit<'ast> for Bind {
        fn visit_pat_ident(&mut self, node: &syn::PatIdent) {
            self.0.insert(node.ident.to_string());
        }
    }
    let mut bind = Bind(BTreeSet::new());
    bind.visit_pat(pat);
    bind.0.into_iter().collect()
}

/// The session a call or a binding spells out of an expression, past the wrappers one puts on it:
/// a bare name, a borrow, a deref or a `?`, every one of them peeled.
fn session_name(expr: &Expr, live: &HashSet<String>) -> Option<String> {
    let mut inner = expr;
    loop {
        match inner {
            Expr::Paren(paren) => inner = &paren.expr,
            Expr::Reference(reference) => inner = &reference.expr,
            Expr::Unary(unary) => inner = &unary.expr,
            Expr::Path(path) => return path.path.get_ident().filter(|ident| live.contains(&ident.to_string())).map(ToString::to_string),
            _ => return None,
        }
    }
}

/// Is any live session named anywhere inside this argument? A hand to a callee does not wait for
/// the session to sit bare at the call site.
fn hands_session(expr: &Expr, live: &HashSet<String>) -> bool {
    struct Hunt<'x> {
        live: &'x HashSet<String>,
        found: bool,
    }
    impl<'ast> Visit<'ast> for Hunt<'_> {
        fn visit_expr_path(&mut self, node: &syn::ExprPath) {
            if node.path.get_ident().is_some_and(|ident| self.live.contains(&ident.to_string())) {
                self.found = true;
            }
            syn::visit::visit_expr_path(self, node);
        }
    }
    let mut hunt = Hunt { live, found: false };
    hunt.visit_expr(expr);
    hunt.found
}

fn literal(expr: &Expr) -> Option<String> {
    match expr {
        Expr::Lit(lit) => match &lit.lit {
            Lit::Str(text) => Some(text.value()),
            _ => None,
        },
        _ => None,
    }
}

/// The names of a signature's arguments: `self` where the function takes one, every name of the
/// rest; a pattern with no name is a hole no call can pour a session into.
fn signature(sig: &syn::Signature) -> Vec<String> {
    sig.inputs.iter().map(arg_name).collect()
}

fn arg_name(arg: &syn::FnArg) -> String {
    match arg {
        syn::FnArg::Receiver(_) => "self".to_string(),
        syn::FnArg::Typed(typed) => match typed.pat.as_ref() {
            Pat::Ident(name) => name.ident.to_string(),
            _ => String::new(),
        },
    }
}

/// The name a closure's parameter spells; a pattern with no name is a hole no call can fill.
/// A closure's argument as a function's would be spelt: a handler written in a macro's tokens is
/// often typed (`|s: &mut Session, _|`), and a name under a type or a reference is still that
/// name; a wildcard or anything else binds no name and stands for the empty one, as elsewhere.
fn closure_arg(pat: &Pat) -> String {
    match pat {
        Pat::Ident(name) => name.ident.to_string(),
        Pat::Type(typed) => closure_arg(&typed.pat),
        Pat::Reference(reference) => closure_arg(&reference.pat),
        _ => String::new(),
    }
}

/// The name a struct literal's field spells: every field of a `CommandSpec` is named, and a field
/// spelled by position spells a name no vocabulary holds.
fn member_name(member: &Member) -> String {
    match member {
        Member::Named(name) => name.to_string(),
        Member::Unnamed(_) => String::new(),
    }
}

/// The comma list of expressions a macro's tokens spell, if they spell one at all: what the
/// registry's own macros and a `vec![..]` of specs are built from.
fn macro_parts(mac: &syn::Macro) -> Vec<Expr> {
    let parts = <syn::punctuated::Punctuated<Expr, syn::token::Comma>>::parse_terminated.parse2(mac.tokens.clone());
    parts.map(|parts| parts.into_iter().collect()).unwrap_or_default()
}

/// The first walk: which names the crate holds as functions, and which of them are local helpers
/// that answer a command spec out of literals — `journal` builds its specs through one, so a call
/// to it is a registration the second walk has to read. Run over every file before that walk, so
/// a helper is known wherever a call to it is met.
struct Helpers<'a> {
    pinned: &'a mut Pinned,
}

impl<'a> Visit<'a> for Helpers<'a> {
    fn visit_item_fn(&mut self, node: &syn::ItemFn) {
        if cfg_test(&node.attrs) {
            return;
        }
        let returns_spec = match &node.sig.output {
            syn::ReturnType::Type(_, ty) => {
                matches!(ty.as_ref(), syn::Type::Path(path) if path.path.segments.last().is_some_and(|segment| segment.ident == SPEC_TYPE))
            }
            syn::ReturnType::Default => false,
        };
        if returns_spec {
            self.pinned.helpers.insert(node.sig.ident.to_string());
        }
    }

    /// A `macro_rules!` definition: `cmd` and `query` are the registration macros this reads
    /// directly, never expansions; every other name is kept only when its bodies define a handler
    /// or a registration, so a call of it can be expanded where the Index walks.
    fn visit_item_macro(&mut self, node: &syn::ItemMacro) {
        if cfg_test(&node.attrs) {
            return;
        }
        let Some(name) = node.ident.as_ref().filter(|_| node.mac.path.is_ident("macro_rules")) else { return };
        let name = name.to_string();
        if name == "cmd" || name == "query" {
            return;
        }
        let arms = read_arms(&node.mac.tokens);
        if defines(&arms) {
            self.pinned.defs.insert(name, Def { arms });
        }
    }
}

/// The second walk: functions with their bodies, every spell of command registration, and the
/// closures that hide in macro tokens. A body's calls are read for liveness later, over the
/// bodies kept here; this pass keeps the shape, not the flow.
struct Index<'a> {
    file: String,
    pinned: &'a mut Pinned,
    current: Option<usize>,
    nested: usize,
}

impl<'a> Index<'a> {
    fn function(&mut self, name: &str, args: Vec<String>, body: Stored) -> usize {
        let at = self.pinned.functions.len();
        self.pinned.functions.push(Function { file: self.file.clone(), args, body });
        self.pinned.by_name.entry(name.to_string()).or_default().push(at);
        at
    }

    /// A registration keeps its id and the expression its handler is spelled by; `bind` gives it a
    /// function once the whole crate — every later file included — has been read.
    fn register(&mut self, id: &str, run: &Expr) {
        self.pinned.deferred.push((id.to_string(), run.clone(), self.file.clone()));
    }

    /// A `cmd!`/`query!` call is a registration when its tokens are a comma list of expressions
    /// opening with the command's name; its handler is the last of them, by the macros' own shape.
    fn spec_macro(&mut self, node: &syn::ExprMacro) -> Result<(), ()> {
        let list = macro_parts(&node.mac);
        let Some(Expr::Lit(first)) = list.first() else { return Err(()) };
        let Lit::Str(id) = &first.lit else { return Err(()) };
        let run = list.last().ok_or(())?;
        self.register(&id.value(), run);
        Ok(())
    }

    /// Expand one of the engine's own macros against one of its calls. The engine registers whole
    /// families of commands through macros that define their handlers (`style_cmd!`, `view_cmd!`)
    /// or their registrations (`fe!`, `stub!`), and a family read as unread would leave its marks
    /// stale in silence — so a call this cannot expand fails the run naming the macro.
    fn expansion(&mut self, name: &str, tokens: &TokenStream) -> Result<String, String> {
        let Some(def) = self.pinned.defs.get(name).cloned() else {
            return Err(format!("`{name}` names a macro the engine never defines"));
        };
        let input: Vec<TokenTree> = tokens.clone().into_iter().collect();
        for arm in &def.arms {
            if let Some(binds) = match_arm(&arm.pattern, &input) {
                return fill(&arm.body, &binds).map_err(|error| format!("`{name}`: {error}"));
            }
        }
        Err(format!("no arm of `{name}` fits this call: {}", tokens.to_string().trim()))
    }

    fn expand_at_item(&mut self, name: &str, tokens: &TokenStream) {
        if self.nested >= 24 {
            return;
        }
        self.nested += 1;
        match self.expansion(name, tokens).and_then(|text| syn::parse_file(&text).map_err(|error| format!("`{name}`: {error}"))) {
            Ok(file) => {
                for item in file.items {
                    self.visit_item(&item);
                }
            }
            Err(error) => self.pinned.errors.push(error),
        }
        self.nested -= 1;
    }

    fn expand_at_expr(&mut self, name: &str, tokens: &TokenStream) {
        if self.nested >= 24 {
            return;
        }
        self.nested += 1;
        match self.expansion(name, tokens).and_then(|text| syn::parse_str::<Expr>(&text).map_err(|error| format!("`{name}`: {error}"))) {
            Ok(expr) => self.visit_expr(&expr),
            Err(error) => self.pinned.errors.push(error),
        }
        self.nested -= 1;
    }
}

impl<'a, 'ast> Visit<'ast> for Index<'a> {
    fn visit_item_mod(&mut self, node: &syn::ItemMod) {
        if cfg_test(&node.attrs) {
            return;
        }
        syn::visit::visit_item_mod(self, node);
    }

    fn visit_item_fn(&mut self, node: &syn::ItemFn) {
        if cfg_test(&node.attrs) {
            return;
        }
        let at = self.function(&node.sig.ident.to_string(), signature(&node.sig), Stored::Block((*node.block).clone()));
        let outer = self.current.replace(at);
        syn::visit::visit_item_fn(self, node);
        self.current = outer;
    }

    fn visit_impl_item_fn(&mut self, node: &syn::ImplItemFn) {
        if cfg_test(&node.attrs) {
            return;
        }
        let at = self.function(&node.sig.ident.to_string(), signature(&node.sig), Stored::Block(node.block.clone()));
        let outer = self.current.replace(at);
        syn::visit::visit_impl_item_fn(self, node);
        self.current = outer;
    }

    /// Read a macro's tokens exactly as the pass reads real code: calls, registrations and whole
    /// `CommandSpec` literals come out of a `vec![..]`'s tokens this way. Every token tree parsed
    /// here is a fresh tree; a depth cap ends even a self-mirroring stream.
    fn visit_expr_macro(&mut self, node: &syn::ExprMacro) {
        if self.nested >= 24 {
            return;
        }
        self.nested += 1;
        let name = node.mac.path.segments.last().map(|segment| segment.ident.to_string()).unwrap_or_default();
        if name == "cmd" || name == "query" {
            let _ = self.spec_macro(node);
        } else if self.pinned.defs.contains_key(&name) {
            self.expand_at_expr(&name, &node.mac.tokens);
        } else {
            for expr in macro_parts(&node.mac) {
                self.visit_expr(&expr);
            }
        }
        self.nested -= 1;
    }

    /// A call of one of the engine's own macros at item level — `style_cmd!(drop_shadow,
    /// "dropShadow");` — defines a function where it stands: expanded, read, indexed.
    fn visit_item_macro(&mut self, node: &syn::ItemMacro) {
        if cfg_test(&node.attrs) || node.ident.is_some() {
            return;
        }
        let name = node.mac.path.segments.last().map(|segment| segment.ident.to_string()).unwrap_or_default();
        if self.pinned.defs.contains_key(&name) {
            self.expand_at_item(&name, &node.mac.tokens);
        }
    }

    fn visit_expr_struct(&mut self, node: &syn::ExprStruct) {
        if node.path.segments.last().is_some_and(|segment| segment.ident == SPEC_TYPE) {
            let id = node.fields.iter().find(|field| member_name(&field.member) == "id").and_then(|field| literal(&field.expr));
            let run = node.fields.iter().find(|field| member_name(&field.member) == "run").map(|field| &field.expr);
            if let (Some(id), Some(run)) = (id, run) {
                self.register(&id, run);
            }
        }
        syn::visit::visit_expr_struct(self, node);
    }

    fn visit_expr_call(&mut self, node: &syn::ExprCall) {
        if let Expr::Path(path) = node.func.as_ref()
            && let Some(name) = path.path.segments.last().map(|segment| segment.ident.to_string())
            && self.pinned.helpers.contains(&name)
            && let Some(id) = node.args.first().and_then(literal)
        {
            let run_at = named(self.pinned, &self.file, &name)
                .into_iter()
                .next()
                .and_then(|at| self.pinned.functions.get(at))
                .and_then(|function| function.args.iter().position(|arg| arg == "run"));
            if let Some(run) = run_at.and_then(|at| node.args.get(at)) {
                self.register(&id, run);
            }
        }
        syn::visit::visit_expr_call(self, node);
    }
}

/// One local macro worth expanding: what its calls define, and its arms as pattern tokens and
/// body text. A macro is worth expanding when some arm's body defines a function under a name the
/// call supplies (`fn $name`), or spells a registration (`cmd!(..)` or a `CommandSpec`); anything
/// else — a macro that builds a settings struct, say — holds no command's door and is no business
/// of this reader.
#[derive(Clone)]
struct Def {
    arms: Vec<Arm>,
}

#[derive(Clone)]
struct Arm {
    pattern: Vec<TokenTree>,
    body: String,
}

/// Read `macro_rules!`'s token stream: arms of `pattern => body`, each pattern kept as tokens to
/// match calls against and each body as the text a call's bindings will be filled into.
fn read_arms(tokens: &proc_macro2::TokenStream) -> Vec<Arm> {
    let tts: Vec<TokenTree> = tokens.clone().into_iter().collect();
    let mut arms = Vec::new();
    let mut at = 0;
    while at < tts.len() {
        let TokenTree::Group(pattern) = &tts[at] else {
            at += 1;
            continue;
        };
        if pattern.delimiter() != Delimiter::Parenthesis {
            at += 1;
            continue;
        }
        // The arrow is two single-token puncts, however the source spells its spacing.
        if tts.get(at + 1).map(token_text) != Some("=".to_string()) || tts.get(at + 2).map(token_text) != Some(">".to_string()) {
            at += 1;
            continue;
        }
        match tts.get(at + 3) {
            Some(TokenTree::Group(body)) => {
                arms.push(Arm { pattern: pattern.stream().into_iter().collect(), body: body.stream().to_string() });
                at += 4;
            }
            _ => at += 3,
        }
    }
    arms
}

fn token_text(tree: &TokenTree) -> String {
    tree.to_string()
}

/// What a macro's bodies build: a function named by the call, a registration, or neither.
fn defines(arms: &[Arm]) -> bool {
    let flat: Vec<Vec<String>> =
        arms.iter().filter_map(|arm| arm.body.parse::<TokenStream>().ok()).map(|stream| flatten(&stream.into_iter().collect::<Vec<_>>())).collect();
    flat.iter().any(|tokens| {
        finds(tokens, &["fn", "$"]) || finds(tokens, &["cmd", "!"]) || finds(tokens, &["query", "!"]) || tokens.iter().any(|text| text == "CommandSpec")
    })
}

fn flatten(trees: &[TokenTree]) -> Vec<String> {
    let mut out = Vec::new();
    for tree in trees {
        out.push(token_text(tree));
        if let TokenTree::Group(group) = tree {
            out.extend(flatten(&group.stream().into_iter().collect::<Vec<_>>()));
        }
    }
    out
}

fn finds(tokens: &[String], pair: &[&str]) -> bool {
    tokens.windows(2).any(|window| window[0] == pair[0] && window[1] == pair[1])
}

/// Match a call's tokens against one arm's pattern and bind its names. Supported captures: a
/// literal, an ident or a single tree taken whole; an expression, which runs to the next comma at
/// the call's own level — everything left, when the pattern puts it last; and the one repetition
/// the engine uses, `[$($name:literal),*]`. A pattern this cannot match says so rather than
/// guessing: an expansion read wrong would answer a mark wrong.
fn match_arm(pattern: &[TokenTree], input: &[TokenTree]) -> Option<BTreeMap<String, Vec<String>>> {
    let mut binds: BTreeMap<String, Vec<String>> = BTreeMap::new();
    let mut p = 0;
    let mut i = 0;
    while p < pattern.len() {
        match &pattern[p] {
            TokenTree::Group(group) if group.delimiter() == Delimiter::Bracket && repetition(group).is_some() => {
                let name = repetition(group)?;
                let TokenTree::Group(list) = input.get(i)? else { return None };
                if list.delimiter() != Delimiter::Bracket {
                    return None;
                }
                binds.insert(name, split_parts(&list.stream().into_iter().collect::<Vec<_>>()));
                p += 1;
                i += 1;
            }
            other if token_text(other) == "$" => {
                let TokenTree::Ident(name) = pattern.get(p + 1)? else { return None };
                let name = name.to_string();
                let kind = match pattern.get(p + 2) {
                    Some(tree) if token_text(tree) == ":" => pattern.get(p + 3).map(token_text).unwrap_or_default(),
                    _ => String::new(),
                };
                p += if kind.is_empty() { 2 } else { 4 };
                match kind.as_str() {
                    "literal" | "ident" | "tt" => {
                        binds.insert(name, vec![token_text(input.get(i)?)]);
                        i += 1;
                    }
                    "expr" | "ty" | "path" | "type" => {
                        match pattern[p..].iter().position(|tree| token_text(tree) == "$") {
                            // Up to the comma that ends this argument: a call writes each of its
                            // groups as one tree, so a comma at this level can only be a separator.
                            Some(_) => {
                                let end = (i..input.len()).find(|at| token_text(&input[*at]) == ",").unwrap_or(input.len());
                                binds.insert(name, vec![join_trees(&input[i..end])]);
                                i = end;
                            }
                            // The pattern has nothing left to match after this capture, so the
                            // call's whole remainder is this one expression, however it is spelt.
                            None => {
                                binds.insert(name, vec![join_trees(&input[i..])]);
                                i = input.len();
                            }
                        }
                    }
                    _ => return None,
                }
            }
            want => {
                if input.get(i).map(token_text)? != token_text(want) {
                    return None;
                }
                p += 1;
                i += 1;
            }
        }
    }
    if i == input.len() { Some(binds) } else { None }
}

/// Render a run of trees back to source: trees stand space apart, except that a joint punct —
/// one half of a `::`, a `<` opening — hugs whatever follows it, as it did in the original text.
fn join_trees(tts: &[TokenTree]) -> String {
    let mut out = String::new();
    let mut joint = false;
    for tree in tts {
        if !out.is_empty() && !joint {
            out.push(' ');
        }
        out.push_str(&token_text(tree));
        joint = matches!(tree, TokenTree::Punct(punct) if punct.spacing() == proc_macro2::Spacing::Joint);
    }
    out
}

/// The repeated name inside a pattern bracket of exactly the shape `$($name:kind),*` — comma or
/// semicolon before the star — and nothing else; `None` says this bracket is a shape unhandled.
fn repetition(group: &proc_macro2::Group) -> Option<String> {
    if group.delimiter() != Delimiter::Bracket {
        return None;
    }
    let tts: Vec<TokenTree> = group.stream().into_iter().collect();
    let [TokenTree::Punct(dollar), TokenTree::Group(inner), TokenTree::Punct(sep), TokenTree::Punct(star)] = tts.as_slice() else { return None };
    if dollar.as_char() != '$' || !matches!(sep.as_char(), ',' | ';') || star.as_char() != '*' || inner.delimiter() != Delimiter::Parenthesis {
        return None;
    }
    match inner.stream().into_iter().collect::<Vec<_>>().as_slice() {
        [TokenTree::Punct(d), TokenTree::Ident(name)] if d.as_char() == '$' => Some(name.to_string()),
        [TokenTree::Punct(d), TokenTree::Ident(name), TokenTree::Punct(colon), TokenTree::Ident(_)] if d.as_char() == '$' && colon.as_char() == ':' => {
            Some(name.to_string())
        }
        _ => None,
    }
}

fn split_parts(tts: &[TokenTree]) -> Vec<String> {
    let mut parts = Vec::new();
    let mut current = String::new();
    for tree in tts {
        if let TokenTree::Punct(punct) = tree
            && punct.as_char() == ','
        {
            parts.push(std::mem::take(&mut current).trim().to_string());
            continue;
        }
        if !current.is_empty() {
            current.push(' ');
        }
        current.push_str(&token_text(tree));
    }
    let last = current.trim().to_string();
    if !last.is_empty() {
        parts.push(last);
    }
    parts
}

/// Bind the call's captures into an arm's body text: `$name` for a single capture, and
/// `$($name),*` for a repeated one, joined by the repetition's own separator. Token text puts
/// spaces wherever the source had none, so the scanner walks past them between a `$` and its name.
fn fill(body: &str, binds: &BTreeMap<String, Vec<String>>) -> Result<String, String> {
    let chars: Vec<char> = body.chars().collect();
    let mut out = String::new();
    let mut i = 0;
    while i < chars.len() {
        if chars[i] != '$' {
            out.push(chars[i]);
            i += 1;
            continue;
        }
        let j = skip_spaces(&chars, i + 1);
        if chars.get(j) == Some(&'(') {
            let k = skip_spaces(&chars, j + 1);
            if chars.get(k) != Some(&'$') {
                return Err(format!("`$(` not followed by a name: {body}"));
            }
            let (name, mut p) = read_name(&chars, skip_spaces(&chars, k + 1));
            p = skip_spaces(&chars, p);
            if chars.get(p) != Some(&')') {
                return Err(format!("`$(` without a closing paren: {body}"));
            }
            let mut p = skip_spaces(&chars, p + 1);
            let mut separator = String::new();
            if chars.get(p) == Some(&',') || chars.get(p) == Some(&';') {
                separator.push(chars[p]);
                p = skip_spaces(&chars, p + 1);
            }
            if chars.get(p) != Some(&'*') && chars.get(p) != Some(&'+') {
                return Err(format!("`$({name})` is no repetition this expands: {body}"));
            }
            let values = binds.get(&name).ok_or_else(|| format!("`$({name})` binds nothing the pattern captures: {body}"))?;
            out.push_str(&values.join(&separator));
            i = p + 1;
            continue;
        }
        let (name, p) = read_name(&chars, j);
        if name.is_empty() {
            return Err(format!("a lone `$` in a body this expands: {body}"));
        }
        let values = binds.get(&name).ok_or_else(|| format!("`${name}` binds nothing the pattern captures: {body}"))?;
        out.push_str(&values.join(", "));
        i = p;
    }
    Ok(out)
}

fn skip_spaces(chars: &[char], mut at: usize) -> usize {
    while chars.get(at).is_some_and(|c| c.is_whitespace()) {
        at += 1;
    }
    at
}

fn read_name(chars: &[char], mut at: usize) -> (String, usize) {
    let mut name = String::new();
    while chars.get(at).is_some_and(|c| c.is_alphanumeric() || *c == '_') {
        name.push(chars[at]);
        at += 1;
    }
    (name, at)
}

/// Only the functions of that name the file itself defines, without fallback: a walk that follows
/// returns (the tutorial lists come back as return values) may step only through calls whose
/// target the caller's own file settles; an imported name is no help when guessing is failing.
fn same_file_named(pinned: &Pinned, file: &str, name: &str) -> Vec<usize> {
    pinned.by_name.get(name).into_iter().flatten().copied().filter(|at| pinned.functions.get(*at).is_some_and(|function| function.file == file)).collect()
}

/// The functions a call in `file` names: those of that name the same file defines, falling back
/// to every one of that name when it defines none, since a call can well name an imported
/// function and the walk keeps no use-import map. The engine repeats names — four modules each
/// define `open` — and mixing them would mark a command its neighbour's behaviour.
fn named(pinned: &Pinned, file: &str, name: &str) -> Vec<usize> {
    let all: Vec<usize> = pinned.by_name.get(name).cloned().unwrap_or_default();
    let same: Vec<usize> = all.into_iter().filter(|at| pinned.functions.get(*at).is_some_and(|function| function.file == file)).collect();
    if same.is_empty() { pinned.by_name.get(name).cloned().unwrap_or_default() } else { same }
}

/// Bind a registration's handler: a path naming a definition the crate read — the engine spells
/// every handler one way or the other — or a closure, which becomes a function under the command's
/// id. Anything else fails naming the command: unread here must never read as unmarked.
fn bind(pinned: &mut Pinned, file: &str, id: &str, run: &Expr) -> Result<Spec, String> {
    match run {
        Expr::Path(path) => {
            let name = path.path.segments.last().map(|segment| segment.ident.to_string()).unwrap_or_default();
            let handlers = named(pinned, file, &name);
            if handlers.is_empty() {
                return Err(format!("`{id}` names a handler `{name}` the engine never defines"));
            }
            Ok(Spec { id: id.to_string(), handlers })
        }
        Expr::Closure(closure) => {
            let at = pinned.functions.len();
            pinned.functions.push(Function {
                file: file.to_string(),
                args: closure.inputs.iter().map(closure_arg).collect(),
                body: Stored::Expr((*closure.body).clone()),
            });
            pinned.by_name.entry(id.to_string()).or_default().push(at);
            Ok(Spec { id: id.to_string(), handlers: vec![at] })
        }
        _ => Err(format!("`{id}` has a handler only a path or a closure could be")),
    }
}

/// Read one body under one set of live arguments: what it replaces, what it runs, whom it hands
/// the session to. A body inside a macro read here never happens — macro tokens hold no liveness —
/// which costs nothing today: every handler the engine registers with a closure has its closure
/// body read as a function of its own, and no other engine macro runs a command on a caller's
/// session at any pin this has been run against; a pin that changes that answers a mark short,
/// and the pin's own test names the id it misses.
fn read_body(function: &Function, live: &BTreeSet<usize>) -> Reading {
    let seeded: HashSet<String> = live.iter().filter_map(|at| function.args.get(*at).cloned()).collect();
    let mut reading = Reading::default();
    let mut body = Body { live: seeded, reading: &mut reading };
    match &function.body {
        Stored::Block(block) => body.visit_block_all(block),
        Stored::Expr(expr) => syn::visit::visit_expr(&mut body, expr),
    }
    reading
}

struct Body<'x> {
    live: HashSet<String>,
    reading: &'x mut Reading,
}

impl Body<'_> {
    /// Visit every statement of a block, then every statement a nested block holds, in order:
    /// statements bind names as they go, and the visit must see the order.
    fn visit_block_all(&mut self, block: &syn::Block) {
        for stmt in &block.stmts {
            self.visit_stmt(stmt);
        }
    }

    fn visit_stmt(&mut self, stmt: &syn::Stmt) {
        match stmt {
            syn::Stmt::Local(local) => self.visit_local(local),
            syn::Stmt::Expr(expr, _) => syn::visit::visit_expr(self, expr),
            syn::Stmt::Item(_) | syn::Stmt::Macro(_) => {}
        }
    }
}

impl<'ast> Visit<'ast> for Body<'_> {
    fn visit_block(&mut self, node: &syn::Block) {
        self.visit_block_all(node);
    }

    fn visit_local(&mut self, node: &syn::Local) {
        let Some(init) = &node.init else { return };
        // The initialiser reads under the names bound before it; the names it binds then replace
        // whatever stood in them, live or not: a `let` that spells a fresh session retires a name.
        syn::visit::visit_expr(self, &init.expr);
        let flows = session_name(&init.expr, &self.live).is_some();
        for name in bound(&node.pat) {
            self.live.remove(&name);
            if flows {
                self.live.insert(name);
            }
        }
    }

    fn visit_expr_call(&mut self, node: &syn::ExprCall) {
        if let Expr::Path(path) = node.func.as_ref()
            && let Some(name) = path.path.segments.last().map(|segment| segment.ident.to_string())
        {
            self.reading.calls.insert(name.clone());
            for (at, arg) in node.args.iter().enumerate() {
                if hands_session(arg, &self.live) {
                    self.reading.hands.insert((name.clone(), false, at));
                }
            }
        }
        syn::visit::visit_expr_call(self, node);
    }

    fn visit_expr_method_call(&mut self, node: &syn::ExprMethodCall) {
        let method = node.method.to_string();
        let on = session_name(&node.receiver, &self.live);
        if on.is_some() {
            self.reading.calls.insert(method.clone());
            self.reading.hands.insert((method.clone(), true, SELF_SLOT));
            if method == REPLACER {
                self.reading.replaces = true;
            } else if DISPATCH.contains(&method.as_str()) {
                match node.args.first().and_then(literal) {
                    Some(id) => {
                        self.reading.runs.insert(id);
                    }
                    None => self.reading.runner = true,
                }
            }
        }
        for (at, arg) in node.args.iter().enumerate() {
            if hands_session(arg, &self.live) {
                self.reading.hands.insert((method.clone(), true, at));
            }
        }
        syn::visit::visit_expr_method_call(self, node);
    }
}

/// Which place of one callee a hand of the session lands on: a method call's receiver is its
/// `self`, and its first argument is whichever place `self` leaves; a plain call's hands fall on
/// the places the callee spells, and land on none of a callee that takes a `self` it was not
/// given one for. A hand past the callee's last argument is no hand.
fn place_of(pinned: &Pinned, callee: usize, from_method: bool, at: usize) -> Option<usize> {
    let function = pinned.functions.get(callee)?;
    let takes_self = function.args.first().is_some_and(|name| name == "self");
    let place = if at == SELF_SLOT {
        if takes_self {
            0
        } else {
            return None;
        }
    } else if from_method {
        if takes_self { at + 1 } else { at }
    } else if takes_self {
        return None;
    } else {
        at
    };
    if place < function.args.len() { Some(place) } else { None }
}

/// Does a replacement land on the caller's session through this function's reading: the body
/// replaces, or hands the session to one that does, the handing walking on down. A cycle of
/// handings finds no replacement at its bottom and ends by the names it has seen.
fn lands(pinned: &Pinned, read_of: &BTreeMap<usize, Reading>, id: usize, seen: &mut BTreeSet<usize>) -> bool {
    if !seen.insert(id) {
        return false;
    }
    let Some(reading) = read_of.get(&id) else { return false };
    if reading.replaces {
        return true;
    }
    let file = pinned.functions.get(id).map(|function| function.file.as_str()).unwrap_or("").to_string();
    for (callee, from_method, at) in &reading.hands {
        for target in named(pinned, &file, callee) {
            if place_of(pinned, target, *from_method, *at).is_some() && lands(pinned, read_of, target, seen) {
                return true;
            }
        }
    }
    false
}

/// The ids of every command that replaces the caller's project, given the ids the tutorial lists
/// hold. Three fixpoints, each growing only, so each ends: which arguments of which functions are
/// live and what those functions do under them; which functions reach the tutorial lists through
/// calls that carry the session; which commands any handler of theirs marks.
fn marks(pinned: &Pinned, shown: &[String]) -> BTreeSet<String> {
    let mut live: BTreeMap<usize, BTreeSet<usize>> = BTreeMap::new();
    for spec in &pinned.specs {
        for handler in &spec.handlers {
            live.entry(*handler).or_default().insert(0);
        }
    }
    let mut read_of: BTreeMap<usize, Reading> = BTreeMap::new();
    loop {
        let mut grew = false;
        for id in 0..pinned.functions.len() {
            let Some(function) = pinned.functions.get(id) else { continue };
            let empty = BTreeSet::new();
            let fresh = read_body(function, live.get(&id).unwrap_or(&empty));
            if read_of.get(&id).is_some_and(|old| *old == fresh) {
                continue;
            }
            grew = true;
            let file = pinned.functions.get(id).map(|function| function.file.as_str()).unwrap_or("").to_string();
            for (callee, from_method, at) in &fresh.hands {
                for target in named(pinned, &file, callee) {
                    if let Some(place) = place_of(pinned, target, *from_method, *at)
                        && !live.entry(target).or_default().contains(&place)
                    {
                        live.entry(target).or_default().insert(place);
                        grew = true;
                    }
                }
            }
            read_of.insert(id, fresh);
        }
        if !grew {
            break;
        }
    }

    // Which readings reach the tutorial lists: from the list readers themselves, along a plain
    // call that names one of the file's own functions (the lists travel back as return values,
    // needing no session to carry them, but only the call's own file settles which function a
    // name is), and along handings of the live session to a function that reaches them.
    let seed: BTreeSet<usize> = pinned.by_name.get(LIST_READER).map(|ids| ids.iter().copied().collect()).unwrap_or_default();
    let ids: Vec<usize> = read_of.keys().copied().collect();
    let reached = grow(&ids, seed, |id, reached| {
        let Some(reading) = read_of.get(id) else { return false };
        let file = pinned.functions.get(*id).map(|function| function.file.as_str()).unwrap_or("").to_string();
        let called = reading.calls.iter().any(|name| same_file_named(pinned, &file, name).into_iter().any(|target| reached.contains(&target)));
        let handed = reading.hands.iter().any(|(callee, from_method, at)| {
            same_file_named(pinned, &file, callee).into_iter().any(|target| place_of(pinned, target, *from_method, *at).is_some() && reached.contains(&target))
        });
        called || handed
    });

    let spec_ids: Vec<String> = pinned.specs.iter().map(|spec| spec.id.clone()).collect();
    grow(&spec_ids, BTreeSet::new(), |id, marked| {
        let shown_hit = shown.iter().any(|seen| marked.contains(seen));
        pinned.specs.iter().filter(|spec| spec.id == *id).any(|spec| {
            spec.handlers.iter().any(|handler| {
                let Some(reading) = read_of.get(handler) else { return false };
                reading.replaces
                    || reading.runs.iter().any(|run| marked.contains(run))
                    || (reading.runner && reached.contains(handler) && shown_hit)
                    || lands(pinned, &read_of, *handler, &mut BTreeSet::new())
            })
        })
    })
}

/// A set that only grows: from the seed it takes, again and again in the given order, every item
/// `holds` takes against the set as it stands, and the set that survives a whole pass that took
/// nothing is the answer. Both walkers below are this: what reaches the lists, and what marks,
/// each only ever gains, so one pass over the items that changes nothing ends the search.
fn grow<T: Clone + Ord, F: FnMut(&T, &BTreeSet<T>) -> bool>(items: &[T], seed: BTreeSet<T>, mut holds: F) -> BTreeSet<T> {
    let mut grown = seed;
    loop {
        let mut grew = false;
        for item in items {
            if grown.contains(item) {
                continue;
            }
            if holds(item, &grown) {
                grown.insert(item.clone());
                grew = true;
            }
        }
        if !grew {
            break;
        }
    }
    grown
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};

    /// A stand-in engine: files written under a scratch source root, marked against the lists
    /// handed in. Every test here weighs what this reading answers, never what the engine at some
    /// pin happens to answer — the pin's own test, beside the surface's, weighs that.
    fn marks_of(files: &[(&str, &str)], shown: &[&str]) -> Result<BTreeSet<String>, String> {
        static SERIAL: AtomicUsize = AtomicUsize::new(0);
        let root = std::env::temp_dir().join(format!("craftbridge-replacing-{}-{}", std::process::id(), SERIAL.fetch_add(1, Ordering::SeqCst)));
        let src = root.join("crates/engine/src");
        std::fs::create_dir_all(&src).unwrap();
        for (name, text) in files {
            let file = src.join(name);
            std::fs::create_dir_all(file.parent().unwrap()).unwrap();
            std::fs::write(file, text).unwrap();
        }
        let shown: Vec<String> = shown.iter().map(|id| id.to_string()).collect();
        let marked = replacing_in(&src, &shown);
        std::fs::remove_dir_all(&root).unwrap();
        marked
    }

    const ENGINE: &str = r#"
pub fn specs() -> Vec<CommandSpec> {
    vec![
        cmd!("x.direct", "Direct", [], direct),
        cmd!("x.helper", "Helper", [], helper),
        cmd!("x.fresh", "Fresh", [], fresh),
        cmd!("x.chain", "Chain", [], chain),
        cmd!("x.nested", "Nested", [], nested),
        cmd!("x.execs", "Execs", [], execs),
        cmd!("x.runner", "Runner", [], runner),
        cmd!("x.hidden", "Hidden", |s: &mut Session, _| { s.replace_project(got()); ok() }),
    ]
}
fn direct(s: &mut Session, _: &Value) -> Result<Value> {
    s.replace_project(got());
    ok()
}
fn setup(_: &str, s: &mut Session) { s.replace_project(got()); }
fn helper(s: &mut Session, p: &Value) -> Result<Value> { setup(text_of(p), s); ok() }
fn fresh(_: &mut Session, _: &Value) -> Result<Value> {
    let mut s = Session::new();
    s.replace_project(got());
    ok()
}
fn chain(s: &mut Session, _: &Value) -> Result<Value> { s.execute("x.direct", json!({}))?; ok() }
fn nested(s: &mut Session, _: &Value) -> Result<Value> {
    let second = &mut *s;
    second.replace_project(got());
    let third = second;
    if true {
        third.execute("x.direct", json!({}))?;
    }
    ok()
}
fn execs(s: &mut Session, p: &Value) -> Result<Value> { s.execute(text_of(p), p)?; ok() }
fn runner(s: &mut Session, _: &Value) -> Result<Value> {
    for (id, params) in current() { s.execute(&id, params)?; }
    ok()
}
fn current() -> Vec<(String, Value)> { find("t") }
fn find(id: &str) -> Vec<(String, Value)> { tutorials(id) }
fn tutorials(_: &str) -> Vec<(String, Value)> { vec![] }
"#;

    /// One registration whose handler the reading cannot name, with everything else sound.
    const BROKEN: &str = r#"
pub fn specs() -> Vec<CommandSpec> {
    vec![cmd!("x.nope", "Nope", [], nowhere)]
}
"#;

    #[test]
    fn a_replacement_the_handler_makes_its_command_replace() {
        let marked = marks_of(&[("lib.rs", ENGINE)], &[]).unwrap();
        assert!(marked.contains("x.direct"));
    }

    #[test]
    fn a_session_handed_to_a_helper_carries_the_replacement_into_the_command() {
        let marked = marks_of(&[("lib.rs", ENGINE)], &[]).unwrap();
        assert!(marked.contains("x.helper"), "the helper takes the session as its second argument and hands it back to a replacement");
    }

    #[test]
    fn a_handler_written_in_a_macros_tokens_is_read_as_a_handler() {
        let marked = marks_of(&[("lib.rs", ENGINE)], &[]).unwrap();
        assert!(marked.contains("x.hidden"), "a closure in a cmd! is a function of its own, under the command's id");
    }

    #[test]
    fn a_session_a_function_makes_itself_is_not_the_callers() {
        let marked = marks_of(&[("lib.rs", ENGINE)], &[]).unwrap();
        assert!(!marked.contains("x.fresh"), "a replacement on a fresh session lands nowhere the caller holds");
    }

    #[test]
    fn names_reborrowed_and_rebound_carry_liveness_and_a_fresh_let_retires_one() {
        let marked = marks_of(&[("lib.rs", ENGINE)], &[]).unwrap();
        assert!(marked.contains("x.nested"), "a reborrow, a move and a name used inside an if all hold the caller's session");
    }

    #[test]
    fn a_command_run_by_name_reaches_what_that_command_reaches() {
        let marked = marks_of(&[("lib.rs", ENGINE)], &[]).unwrap();
        assert!(marked.contains("x.chain"), "running a replacing command by its written name is replacing");
    }

    #[test]
    fn a_runner_of_the_tutorial_lists_replaces_when_a_list_holds_a_replacement() {
        let marked = marks_of(&[("lib.rs", ENGINE)], &["x.direct"]).unwrap();
        assert!(marked.contains("x.runner"), "a runner whose lists hold a replacing command replaces");
    }

    #[test]
    fn a_runner_of_empty_lists_or_of_a_callers_own_data_replaces_nothing() {
        let marked = marks_of(&[("lib.rs", ENGINE)], &[]).unwrap();
        assert!(!marked.contains("x.runner"), "the same runner holds nothing to run");
        assert!(!marked.contains("x.execs"), "a runner of a caller's own data runs no replacement of its own");
    }

    #[test]
    fn a_handler_this_cannot_name_fails_naming_the_command() {
        let error = marks_of(&[("lib.rs", BROKEN)], &[]).unwrap_err();
        assert!(error.contains("x.nope") && error.contains("nowhere"), "{error}");
    }

    /// The engine at the pin, read whole: every command whose run ends in replacing the caller's
    /// session is this set — the runner of the tutorial lists among them, which a caller cannot call
    /// while confined and `apply` therefore leaves unmarked in the file. The surface's own test
    /// weighs the marks the file carries against these.
    #[test]
    fn the_pin_answers_exactly_the_commands_that_reach_the_replacement() {
        let pin = crate::surface::workspace_pin().unwrap();
        let raw = replacing_at(&pin).unwrap();
        let expected: BTreeSet<String> = [
            "file.closeProject",
            "file.newProject",
            "file.open",
            "file.openDemoProject",
            "file.openRecent",
            "file.revert",
            "file.runShutdownScripts",
            "learn.step",
            "templates.create",
        ]
        .iter()
        .map(|id| id.to_string())
        .collect();
        assert_eq!(raw, expected);
    }

    #[test]
    fn test_code_is_read_nowhere() {
        let text = [ENGINE, "#[cfg(test)]\nmod checks {\n    fn in_a_test() { let mut s = Session::new(); s.execute(\"x.direct\", json!({})); }\n}"].join("\n");
        let marked = marks_of(&[("lib.rs", text.as_str()), ("tests/offload.rs", "fn helper(s: &mut Session) { s.replace_project(got()); }\n")], &[]).unwrap();
        assert_eq!(marked.len(), 5, "direct, helper, hidden, chain, nested — and nothing out of test code: {marked:?}");
    }
}
