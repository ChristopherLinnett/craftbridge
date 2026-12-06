//! The engine's crate as its build compiles it: the files its module tree declares from `lib.rs`, the
//! code its `cfg` gates keep, every function with the module and the type it belongs to, the names
//! each module brings in with `use`, and every command registration bound to the function it runs.

use super::expand::Def;
use quote::ToTokens;
use std::collections::{BTreeMap, BTreeSet};
use syn::punctuated::Punctuated;
use syn::visit::Visit;
use syn::{Attribute, Expr, ImplItem, Item, Meta, Pat, Token, TraitItem};

/// The registration macros the engine writes commands with; read as registrations, never expanded.
const REGISTERS: [&str; 2] = ["cmd", "query"];
/// How deep one expansion may sit in another before the walk stops: a macro that expands into
/// itself would otherwise never end.
const DEEPEST: usize = 24;
/// How many `use` hops one name may take before the walk stops: a cycle of re-exports would
/// otherwise never end.
const FARTHEST: usize = 16;

/// One function of the engine: its name, the module and the type (`impl` or trait) it belongs to, its
/// arguments as a call hands them (`self` first where it takes one; a pattern that binds no single
/// name is the empty name) with the types its signature writes for them and the generic names those
/// may use, its body, and the `cfg` gate this cannot evaluate that it stands under.
#[derive(Clone)]
pub(super) struct Function {
    pub(super) name: String,
    pub(super) module: Vec<String>,
    pub(super) owner: Option<String>,
    pub(super) args: Vec<String>,
    pub(super) types: Vec<Option<syn::Type>>,
    pub(super) generics: BTreeSet<String>,
    pub(super) body: Stored,
    pub(super) file: String,
    pub(super) gate: Option<String>,
}

/// A body as found: a `fn`'s block, or a closure's expression.
#[derive(Clone)]
pub(super) enum Stored {
    Block(syn::Block),
    Expr(syn::Expr),
}

impl Stored {
    /// Walk `visitor` over the body.
    pub(super) fn visit<'ast>(&'ast self, visitor: &mut impl Visit<'ast>) {
        match self {
            Stored::Block(block) => visitor.visit_block(block),
            Stored::Expr(expr) => visitor.visit_expr(expr),
        }
    }
}

impl Function {
    pub(super) fn takes_self(&self) -> bool {
        self.args.first().is_some_and(|arg| arg == "self")
    }

    /// Whether the body calls its argument at `place` by its name, outside the closures, async blocks and
    /// items it holds, which may run after it returns or not at all: what a callee handed a closure there
    /// does with it before it returns.
    pub(super) fn calls_argument(&self, place: usize) -> bool {
        struct Calls<'n> {
            name: &'n str,
            found: bool,
        }
        impl<'ast> Visit<'ast> for Calls<'_> {
            fn visit_expr_call(&mut self, node: &'ast syn::ExprCall) {
                let mut called = &*node.func;
                while let Expr::Paren(syn::ExprParen { expr: inner, .. }) | Expr::Unary(syn::ExprUnary { expr: inner, .. }) = called {
                    called = inner;
                }
                self.found |= matches!(called, Expr::Path(path) if path.path.is_ident(self.name));
                syn::visit::visit_expr_call(self, node);
            }

            fn visit_expr_closure(&mut self, _: &'ast syn::ExprClosure) {}

            fn visit_expr_async(&mut self, _: &'ast syn::ExprAsync) {}

            fn visit_item(&mut self, _: &'ast Item) {}
        }
        let Some(name) = self.args.get(place).filter(|name| !name.is_empty()) else { return false };
        let mut calls = Calls { name, found: false };
        self.body.visit(&mut calls);
        calls.found
    }

    /// The function as a reader finds it: its path in the crate and its file.
    pub(super) fn named(&self) -> String {
        let path: Vec<&str> = self.module.iter().map(String::as_str).chain(self.owner.as_deref()).chain([self.name.as_str()]).collect();
        format!("`{}` ({})", path.join("::"), self.file)
    }
}

/// One registered command: its id and the functions its spec names as its handler.
pub(super) struct Spec {
    pub(super) id: String,
    pub(super) handlers: Vec<usize>,
}

/// Where a piece of code stands: the module and type its names resolve in, its file, and the gate
/// this cannot evaluate that it stands under.
#[derive(Clone, Default)]
struct Place {
    module: Vec<String>,
    owner: Option<String>,
    generics: BTreeSet<String>,
    file: String,
    gate: Option<String>,
}

/// A registration as written, bound once the whole crate is read: a handler or a helper may be
/// defined after, or in a later file than, the registration that names it.
struct Registration {
    id: Expr,
    id_at: Place,
    run: Option<Expr>,
    run_at: Place,
}

/// A call of a function that returns a command spec: a registration when the function builds the
/// spec out of its arguments.
struct HelperCall {
    path: syn::Path,
    args: Vec<Expr>,
    at: Place,
}

/// A function that builds a command spec out of its arguments (`journal`'s `spec(id, .., run)`):
/// which argument is the id, and which the handler, or the handler it always writes.
struct Template {
    id_at: usize,
    run: TemplateRun,
}

enum TemplateRun {
    Argument(usize),
    Fixed(Box<Expr>),
}

/// What one module brings into scope: names by `use`, and the paths it takes whole with `*`.
#[derive(Default)]
struct Scope {
    uses: BTreeMap<String, Vec<String>>,
    globs: Vec<Vec<String>>,
}

/// What a path names: a name in a module, an associated function of a type, or nothing of this crate.
pub(super) enum Resolved {
    At(Vec<String>, String),
    Owned(String, String),
    Outside,
}

/// The crate read whole.
#[derive(Default)]
pub(super) struct Crate {
    pub(super) functions: Vec<Function>,
    pub(super) specs: Vec<Spec>,
    by_name: BTreeMap<String, Vec<usize>>,
    scopes: BTreeMap<Vec<String>, Scope>,
    /// Each constant outside a type, with the gate this cannot evaluate that it stands under.
    consts: BTreeMap<(Vec<String>, String), (Expr, Option<String>)>,
    registrations: Vec<Registration>,
    helper_calls: Vec<HelperCall>,
    templates: BTreeMap<usize, Template>,
    helpers: BTreeSet<String>,
    defs: BTreeMap<String, Def>,
    /// The crate's type aliases and traits, and the types its structs and enum variants give each field
    /// name, for what a signature's type may stand for. A type is named here by its last name alone, so
    /// an alias defined twice, with two types, stands for neither: it may be anything.
    aliases: BTreeMap<String, Option<syn::Type>>,
    traits: BTreeSet<String>,
    /// How many types each name stands for: every struct, enum, union and trait of that name, and each
    /// type an alias or a renaming `use` gives that name. A type is known here by its last name alone,
    /// so methods of a name that stands for two types are no one type's.
    types: BTreeMap<String, usize>,
    /// Each other name an alias or a renaming `use` gives a name, with the last name of what it names.
    renames: BTreeSet<(String, String)>,
    fields: BTreeMap<String, Vec<syn::Type>>,
    errors: Vec<String>,
}

/// How the caller's session can land on an argument of a given type: as `&mut`, which may replace it;
/// as a shared reference, which cannot reach a `&mut self` method; or not at all, since the type
/// cannot hold a reference to it.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Landing {
    Mut,
    Shared,
    Never,
}

/// Whether a build compiles what a gate stands on: on, off, or depending on what this cannot know.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Gate {
    On,
    Off,
    Unsure,
}

fn known(holds: bool) -> Gate {
    if holds { Gate::On } else { Gate::Off }
}

fn both(left: Gate, right: Gate) -> Gate {
    match (left, right) {
        (Gate::Off, _) | (_, Gate::Off) => Gate::Off,
        (Gate::On, Gate::On) => Gate::On,
        _ => Gate::Unsure,
    }
}

fn either(left: Gate, right: Gate) -> Gate {
    match (left, right) {
        (Gate::On, _) | (_, Gate::On) => Gate::On,
        (Gate::Off, Gate::Off) => Gate::Off,
        _ => Gate::Unsure,
    }
}

/// A `cfg` predicate as the build the generator links reads it: that build is not a test build, and
/// its target is the one this binary was compiled for. Anything else is unsure.
fn eval(meta: &Meta) -> Gate {
    let name = meta.path().get_ident().map(ToString::to_string).unwrap_or_default();
    match meta {
        Meta::Path(_) => match name.as_str() {
            "test" | "doc" | "doctest" | "miri" => Gate::Off,
            "unix" => known(cfg!(unix)),
            "windows" => known(cfg!(windows)),
            _ => Gate::Unsure,
        },
        Meta::NameValue(pair) => {
            let Expr::Lit(syn::ExprLit { lit: syn::Lit::Str(value), .. }) = &pair.value else { return Gate::Unsure };
            let value = value.value();
            match name.as_str() {
                "target_os" => known(value == std::env::consts::OS),
                "target_arch" => known(value == std::env::consts::ARCH),
                "target_family" => known(value == std::env::consts::FAMILY),
                "target_pointer_width" => known(value == usize::BITS.to_string()),
                "target_endian" => known(value == if cfg!(target_endian = "little") { "little" } else { "big" }),
                _ => Gate::Unsure,
            }
        }
        Meta::List(list) => {
            let Ok(inner) = list.parse_args_with(Punctuated::<Meta, Token![,]>::parse_terminated) else { return Gate::Unsure };
            match (name.as_str(), inner.len()) {
                ("all", _) => inner.iter().map(eval).fold(Gate::On, both),
                ("any", _) => inner.iter().map(eval).fold(Gate::Off, either),
                ("not", 1) => match inner.first().map(eval) {
                    Some(Gate::On) => Gate::Off,
                    Some(Gate::Off) => Gate::On,
                    _ => Gate::Unsure,
                },
                _ => Gate::Unsure,
            }
        }
    }
}

/// The gate a list of attributes puts on what it stands on, with the text of the gate when this
/// cannot evaluate it. A `cfg_attr` that can add a `cfg` is unsure.
pub(super) fn gate_of(attrs: &[Attribute]) -> (Gate, Option<String>) {
    let mut gate = Gate::On;
    let mut text = None;
    for attr in attrs {
        let this = if attr.path().is_ident("cfg") {
            attr.parse_args::<Meta>().map_or(Gate::Unsure, |meta| eval(&meta))
        } else if attr.path().is_ident("cfg_attr") && attr.meta.to_token_stream().into_iter().skip(1).any(|tree| tree.to_string().contains("cfg")) {
            Gate::Unsure
        } else {
            continue;
        };
        if this == Gate::Unsure && text.is_none() {
            text = Some(attr.meta.to_token_stream().to_string());
        }
        gate = both(gate, this);
    }
    (gate, text.filter(|_| gate == Gate::Unsure))
}

/// The attributes of a node of any of the listed kinds; a kind with none, or a future one, has none.
macro_rules! attrs_of {
    ($node:expr, $kind:ident: $($variant:ident),+) => {
        match $node {
            $($kind::$variant(inner) => inner.attrs.as_slice(),)+
            _ => &[],
        }
    };
}

pub(super) fn expr_attrs(expr: &Expr) -> &[Attribute] {
    attrs_of!(expr, Expr: Array, Assign, Async, Await, Binary, Block, Break, Call, Cast, Closure, Const, Continue, Field, ForLoop, Group, If, Index, Infer,
        Let, Lit, Loop, Macro, Match, MethodCall, Paren, Path, Range, RawAddr, Reference, Repeat, Return, Struct, Try, TryBlock, Tuple, Unary, Unsafe, While,
        Yield)
}

fn item_attrs(item: &syn::Item) -> &[Attribute] {
    attrs_of!(item, Item: Const, Enum, ExternCrate, Fn, ForeignMod, Impl, Macro, Mod, Static, Struct, Trait, TraitAlias, Type, Union, Use)
}

/// The name an argument pattern binds, through a type or a reference; anything else binds none.
pub(super) fn arg_name(pat: &Pat) -> String {
    match pat {
        Pat::Ident(name) => name.ident.to_string(),
        Pat::Type(typed) => arg_name(&typed.pat),
        Pat::Reference(reference) => arg_name(&reference.pat),
        _ => String::new(),
    }
}

fn signature(sig: &syn::Signature) -> Vec<String> {
    sig.inputs
        .iter()
        .map(|input| match input {
            syn::FnArg::Receiver(_) => "self".to_string(),
            syn::FnArg::Typed(typed) => arg_name(&typed.pat),
        })
        .collect()
}

/// The type a signature writes for each argument, `self`'s as `Self`, `&Self` or `&mut Self`.
fn types(sig: &syn::Signature) -> Vec<Option<syn::Type>> {
    sig.inputs
        .iter()
        .map(|input| match input {
            syn::FnArg::Receiver(receiver) => Some((*receiver.ty).clone()),
            syn::FnArg::Typed(typed) => Some((*typed.ty).clone()),
        })
        .collect()
}

/// The type a closure's argument pattern writes, if any.
pub(super) fn written_type(pat: &Pat) -> Option<syn::Type> {
    match pat {
        Pat::Type(typed) => Some((*typed.ty).clone()),
        _ => None,
    }
}

/// The names of the type parameters `generics` declares.
fn generic_names(generics: &syn::Generics) -> impl Iterator<Item = String> + '_ {
    generics.type_params().map(|param| param.ident.to_string())
}

fn segments(path: &syn::Path) -> Vec<String> {
    let head = path.leading_colon.map(|_| "::".to_string());
    head.into_iter().chain(path.segments.iter().map(|segment| segment.ident.to_string())).collect()
}

fn child(module: &[String], name: &str) -> Vec<String> {
    module.iter().cloned().chain([name.to_string()]).collect()
}

/// The source text of a node, for a message that names it.
pub(super) fn text_of(node: &impl ToTokens) -> String {
    node.to_token_stream().to_string()
}

/// A file of the crate's module tree: the module it is, the gate it stands under, and its tree.
struct Unit {
    module: Vec<String>,
    file: String,
    gate: Option<String>,
    tree: syn::File,
}

/// Every file the module tree declares, from `lib.rs` down through each `mod` its build compiles. A
/// file no declaration reaches is no part of the crate and is not read.
fn units(files: &BTreeMap<String, String>) -> Result<Vec<Unit>, String> {
    let mut units = Vec::new();
    let mut queue = vec![(Vec::new(), String::new(), "lib.rs".to_string(), None)];
    while let Some((module, dir, file, gate)) = queue.pop() {
        let text = files.get(&file).ok_or_else(|| format!("`{file}` is not among the engine's sources"))?;
        let tree = syn::parse_file(text).map_err(|error| format!("{file}: the engine's source does not parse: {error}"))?;
        declared(&tree.items, (&module, &dir, &gate), files, &mut queue)?;
        units.push(Unit { module, file, gate, tree });
    }
    units.sort_by(|left, right| left.file.cmp(&right.file));
    Ok(units)
}

type Queued = Vec<(Vec<String>, String, String, Option<String>)>;

/// Queue the files the `mod` declarations among `items` name, as the compiler finds them: beside the
/// module's own folder as `name.rs` or `name/mod.rs`, an inline module opening a folder of its name.
fn declared(
    items: &[syn::Item],
    (module, dir, gate): (&[String], &str, &Option<String>),
    files: &BTreeMap<String, String>,
    queue: &mut Queued,
) -> Result<(), String> {
    for item in items {
        let syn::Item::Mod(declaration) = item else { continue };
        let (this, unsure) = gate_of(&declaration.attrs);
        if this == Gate::Off {
            continue;
        }
        let name = declaration.ident.to_string();
        if declaration.attrs.iter().any(|attr| attr.path().is_ident("path")) {
            return Err(format!("`mod {name}` under `{dir}` carries `#[path]`, which places a module where this reader does not look"));
        }
        let gate = gate.clone().or(unsure);
        let (inner, inner_dir) = (child(module, &name), if dir.is_empty() { name.clone() } else { format!("{dir}/{name}") });
        match &declaration.content {
            Some((_, items)) => declared(items, (&inner, &inner_dir, &gate), files, queue)?,
            None => {
                let (flat, nested) = (format!("{inner_dir}.rs"), format!("{inner_dir}/mod.rs"));
                let file = match (files.contains_key(&flat), files.contains_key(&nested)) {
                    (true, false) => flat,
                    (false, true) => nested,
                    (true, true) => return Err(format!("`mod {name}` is both `{flat}` and `{nested}`")),
                    (false, false) => return Err(format!("`mod {name}` is neither `{flat}` nor `{nested}`")),
                };
                queue.push((inner, inner_dir, file, gate));
            }
        }
    }
    Ok(())
}

impl Crate {
    /// Read the crate out of its files, bind every registration, and check that every command the
    /// registry holds was bound to a handler, before any mark is worked out.
    pub(super) fn read(files: &BTreeMap<String, String>, registered: &[String]) -> Result<Crate, String> {
        let units = units(files)?;
        let mut krate = Crate::default();
        for unit in &units {
            let mut index = Index::at(&mut krate, unit);
            index.prepass = true;
            index.visit_file(&unit.tree);
        }
        for unit in &units {
            krate.scopes.entry(unit.module.clone()).or_default();
            Index::at(&mut krate, unit).visit_file(&unit.tree);
        }
        let uses = krate.scopes.values().flat_map(|scope| &scope.uses).filter_map(|(name, target)| Some((name.clone(), target.last()?.clone())));
        krate.renames.extend(uses);
        // A name given to one of the crate's own types is one more type that name stands for; one given
        // to a type outside the crate names none of the crate's.
        let defined = krate.types.clone();
        for (name, target) in &krate.renames {
            if name != target && defined.contains_key(target) {
                *krate.types.entry(name.clone()).or_default() += 1;
            }
        }
        krate.bind_all();
        if !krate.errors.is_empty() {
            return Err(krate.errors.join("\n"));
        }
        let bound: BTreeSet<&str> = krate.specs.iter().map(|spec| spec.id.as_str()).collect();
        let unbound: Vec<&str> = registered.iter().map(String::as_str).filter(|id| !bound.contains(id)).collect();
        if !unbound.is_empty() {
            return Err(format!("no registration in the engine's sources binds a handler to {}", unbound.join(", ")));
        }
        Ok(krate)
    }

    /// The functions of a name defined in a module (outside any type), or as a method of a type.
    fn defined(&self, name: &str, keep: impl Fn(&Function) -> bool) -> Vec<usize> {
        self.by_name.get(name).into_iter().flatten().copied().filter(|at| self.functions.get(*at).is_some_and(&keep)).collect()
    }

    pub(super) fn methods_of(&self, owner: &str, name: &str) -> Vec<usize> {
        self.defined(name, |function| function.owner.as_deref() == Some(owner))
    }

    /// The functions of a name taking `self`, whatever type defines them.
    pub(super) fn methods_named(&self, name: &str) -> Vec<usize> {
        self.defined(name, |function| function.owner.is_some() && function.takes_self())
    }

    /// The functions of a name outside any type, in any module.
    pub(super) fn functions_named(&self, name: &str) -> Vec<usize> {
        self.defined(name, |function| function.owner.is_none())
    }

    /// How many types of this name the crate defines.
    pub(super) fn types_named(&self, name: &str) -> usize {
        self.types.get(name).copied().unwrap_or_default()
    }

    /// Whether the crate defines a `macro_rules!` of this name.
    pub(super) fn defines_macro(&self, name: &str) -> bool {
        self.defs.contains_key(name)
    }

    /// Every name the crate's `use`s give the type `owner`, its own among them, a rename of a rename too.
    pub(super) fn names_of(&self, owner: &str) -> BTreeSet<String> {
        let mut names = BTreeSet::from([owner.to_string()]);
        loop {
            let uses = self.scopes.values().flat_map(|scope| &scope.uses);
            let more: Vec<String> = uses
                .filter(|(name, target)| !names.contains(*name) && target.last().is_some_and(|last| names.contains(last)))
                .map(|(name, _)| name.clone())
                .collect();
            if more.is_empty() {
                return names;
            }
            names.extend(more);
        }
    }

    fn free_in(&self, module: &[String], name: &str) -> Vec<usize> {
        self.defined(name, |function| function.owner.is_none() && function.module == module)
    }

    fn holds(&self, module: &[String], name: &str) -> bool {
        !self.free_in(module, name).is_empty() || self.consts.contains_key(&(module.to_vec(), name.to_string()))
    }

    /// What `segments` names, read from `module` (inside `owner`, where `Self` names it): through
    /// `crate`, `self` and `super`, child modules, `use` and `*` imports. A first name that is none of
    /// those followed by one more is an associated function of a type of that name; anything else is
    /// outside the crate.
    pub(super) fn resolve(&self, module: &[String], owner: Option<&str>, segments: &[String], hops: usize) -> Resolved {
        let Some((first, rest)) = segments.split_first() else { return Resolved::Outside };
        if hops > FARTHEST {
            return Resolved::Outside;
        }
        let mut at = match first.as_str() {
            "crate" => Vec::new(),
            "self" => module.to_vec(),
            "super" => module.split_last().map(|(_, parent)| parent.to_vec()).unwrap_or_default(),
            "Self" => {
                return match (owner, rest) {
                    (Some(owner), [name]) => Resolved::Owned(owner.to_string(), name.clone()),
                    _ => Resolved::Outside,
                };
            }
            "::" => return Resolved::Outside,
            name if rest.is_empty() => return self.single(module, name, hops),
            name if self.scopes.contains_key(&child(module, name)) => child(module, name),
            name => return self.imported(module, owner, name, rest, hops),
        };
        let mut rest = rest;
        while let [next, tail @ ..] = rest {
            if tail.is_empty() {
                return Resolved::At(at, next.clone());
            }
            if next == "super" {
                at.pop();
            } else if self.scopes.contains_key(&child(&at, next)) {
                at = child(&at, next);
            } else {
                return self.imported(&at, owner, next, tail, hops);
            }
            rest = tail;
        }
        Resolved::Outside
    }

    /// A path whose first name `module` does not define: what its `use` makes of it, or a child of a
    /// module it takes whole with `*`, else a type of that name.
    fn imported(&self, module: &[String], owner: Option<&str>, name: &str, rest: &[String], hops: usize) -> Resolved {
        if let Some(target) = self.scopes.get(module).and_then(|scope| scope.uses.get(name)) {
            return self.resolve(module, owner, &[target.as_slice(), rest].concat(), hops + 1);
        }
        let through = self.globbed(module).into_iter().map(|glob| child(&glob, name)).find(|found| self.scopes.contains_key(found));
        match (through, rest) {
            (Some(found), _) => self.resolve(&found, owner, &[&["self".to_string()], rest].concat(), hops + 1),
            (None, [function]) => Resolved::Owned(name.to_string(), function.clone()),
            (None, _) => Resolved::Outside,
        }
    }

    /// One bare name: the module's own, then what its `use` brings, then what a module it takes whole
    /// with `*` holds.
    fn single(&self, module: &[String], name: &str, hops: usize) -> Resolved {
        if self.holds(module, name) {
            return Resolved::At(module.to_vec(), name.to_string());
        }
        if let Some(target) = self.scopes.get(module).and_then(|scope| scope.uses.get(name)) {
            return self.resolve(module, None, target, hops + 1);
        }
        for glob in self.globbed(module) {
            if self.holds(&glob, name) {
                return Resolved::At(glob, name.to_string());
            }
            if let Some(target) = self.scopes.get(&glob).and_then(|scope| scope.uses.get(name)) {
                return self.resolve(&glob, None, target, hops + 1);
            }
        }
        Resolved::At(module.to_vec(), name.to_string())
    }

    /// The crate's modules `module` takes whole with `*`; a glob of another crate's names none.
    fn globbed(&self, module: &[String]) -> Vec<Vec<String>> {
        let globs = self.scopes.get(module).map(|scope| scope.globs.as_slice()).unwrap_or_default();
        globs.iter().filter_map(|glob| self.module_of(module, glob, 0)).collect()
    }

    /// The crate module a path names from `module`, through `crate`, `self`, `super`, child modules and
    /// `use`, never through a `*`: a glob's own path cannot lean on another glob without the search
    /// branching at every step.
    fn module_of(&self, module: &[String], segments: &[String], hops: usize) -> Option<Vec<String>> {
        let (first, rest) = segments.split_first()?;
        if hops > FARTHEST {
            return None;
        }
        let mut at = match first.as_str() {
            "crate" => Vec::new(),
            "self" => module.to_vec(),
            "super" => module.split_last().map(|(_, parent)| parent.to_vec())?,
            name if self.scopes.contains_key(&child(module, name)) => child(module, name),
            name => {
                let target = self.scopes.get(module)?.uses.get(name)?;
                return self.module_of(module, &[target.as_slice(), rest].concat(), hops + 1);
            }
        };
        for (step, next) in rest.iter().enumerate() {
            if next == "super" {
                at.pop();
            } else if self.scopes.contains_key(&child(&at, next)) {
                at = child(&at, next);
            } else {
                let target = self.scopes.get(&at)?.uses.get(next)?;
                let after = rest.get(step + 1..).unwrap_or_default();
                return self.module_of(&at, &[target.as_slice(), after].concat(), hops + 1);
            }
        }
        Some(at)
    }

    /// The functions a resolved path names, through a module's re-exports.
    fn functions_at(&self, resolved: &Resolved, hops: usize) -> Vec<usize> {
        match resolved {
            Resolved::At(module, name) => {
                let found = self.free_in(module, name);
                match self.scopes.get(module).and_then(|scope| scope.uses.get(name)) {
                    Some(target) if found.is_empty() && hops < FARTHEST => self.functions_at(&self.resolve(module, None, target, hops + 1), hops + 1),
                    _ => found,
                }
            }
            Resolved::Owned(owner, name) if self.types_named(owner) < 2 => self.methods_of(owner, name),
            Resolved::Owned(..) | Resolved::Outside => Vec::new(),
        }
    }

    /// The functions a call's path names from `module`: the definitions its resolution leads to, none
    /// for a path outside the crate, or why it names no one definition of the crate's. A type name that
    /// stands for two types, a type of the crate without that function, and a name of a crate function
    /// the module's own names and imports do not reach are each no answer: some other definition of the
    /// crate may be the one called.
    pub(super) fn call_targets(&self, module: &[String], owner: Option<&str>, path: &syn::Path) -> Result<Vec<usize>, String> {
        let resolved = self.resolve(module, owner, &segments(path), 0);
        let found = self.functions_at(&resolved, 0);
        let text = text_of(path);
        match resolved {
            _ if !found.is_empty() => Ok(found),
            Resolved::Owned(ty, _) if self.types_named(&ty) > 1 => {
                Err(format!("`{text}`, through the name `{ty}`, which stands for {} types", self.types_named(&ty)))
            }
            // A variant of the crate's enum, a name that starts with a capital, is no function.
            Resolved::Owned(ty, name) if self.types_named(&ty) == 1 && !name.starts_with(char::is_uppercase) => {
                Err(format!("`{text}`, which the crate's type `{ty}` does not define"))
            }
            Resolved::At(_, name) if !self.functions_named(&name).is_empty() => Err(format!("`{text}`, a name of the crate's functions this cannot place")),
            _ => Ok(Vec::new()),
        }
    }

    /// The one compiled function at `path` from the crate's root, if the crate defines one there.
    pub(super) fn function_at(&self, path: &[&str]) -> Result<Option<usize>, String> {
        let segments: Vec<String> = path.iter().map(ToString::to_string).collect();
        let found = self.functions_at(&self.resolve(&[], None, &segments, 0), 0);
        match found.iter().filter(|at| self.functions.get(**at).is_some_and(|function| function.gate.is_none())).collect::<Vec<_>>().as_slice() {
            [] => Ok(None),
            [one] => Ok(Some(**one)),
            many => Err(format!("the engine defines `{}` {} times, so this cannot tell which it calls", path.join("::"), many.len())),
        }
    }

    /// The string a registration's id spells: a literal, or a constant that holds one. A constant under
    /// a gate this cannot evaluate is refused, naming the gate: another may stand in its place.
    fn id_of(&self, id: &Expr, (module, owner): (&[String], Option<&str>), hops: usize) -> Result<Option<String>, String> {
        match id {
            Expr::Lit(syn::ExprLit { lit: syn::Lit::Str(text), .. }) => Ok(Some(text.value())),
            Expr::Group(group) => self.id_of(&group.expr, (module, owner), hops),
            Expr::Paren(paren) => self.id_of(&paren.expr, (module, owner), hops),
            Expr::Path(path) if hops < FARTHEST => self.const_text_at(module, owner, &path.path, hops),
            _ => Ok(None),
        }
    }

    fn const_text_at(&self, module: &[String], owner: Option<&str>, path: &syn::Path, hops: usize) -> Result<Option<String>, String> {
        let Resolved::At(found, name) = self.resolve(module, owner, &segments(path), 0) else { return Ok(None) };
        match self.consts.get(&(found.clone(), name.clone())) {
            Some((_, Some(gate))) => Err(format!("`{name}`, a constant under `{gate}`, which this cannot evaluate")),
            Some((value, None)) => self.id_of(value, (&found, None), hops + 1),
            None => Ok(None),
        }
    }

    /// The string a path names when it names a constant of the crate that holds one.
    pub(super) fn const_text(&self, module: &[String], owner: Option<&str>, path: &syn::Path) -> Result<Option<String>, String> {
        self.const_text_at(module, owner, path, 0)
    }

    /// How the session can land on an argument of type `ty`, written where `generics` are declared and
    /// `Self` is `owner`, when `session` holds every name of the session's type.
    pub(super) fn landing(&self, ty: &syn::Type, (generics, owner): (&BTreeSet<String>, Option<&str>), session: &BTreeSet<String>) -> Landing {
        self.landing_at(ty, (generics, owner), session, 0)
    }

    fn landing_at(&self, ty: &syn::Type, place: (&BTreeSet<String>, Option<&str>), session: &BTreeSet<String>, hops: usize) -> Landing {
        let (generics, owner) = place;
        let pointed = |elem: &syn::Type, mutable: bool| match (self.may_be(elem, place, session, hops), mutable) {
            (false, _) => Landing::Never,
            (true, true) => Landing::Mut,
            (true, false) => Landing::Shared,
        };
        match ty {
            syn::Type::Paren(inner) => self.landing_at(&inner.elem, place, session, hops),
            syn::Type::Group(inner) => self.landing_at(&inner.elem, place, session, hops),
            syn::Type::Reference(reference) => pointed(&reference.elem, reference.mutability.is_some()),
            syn::Type::Ptr(pointer) => pointed(&pointer.elem, pointer.mutability.is_some()),
            syn::Type::Path(path) if path.qself.is_none() => match path.path.segments.last().map(|last| last.ident.to_string()) {
                Some(name) if generics.contains(&name) => Landing::Mut,
                // `Self` by value in a trait may be a reference to the session, as a generic may.
                Some(name) if name == "Self" && owner.is_none_or(|owner| self.traits.contains(owner)) => Landing::Mut,
                Some(name) => match self.aliases.get(&name) {
                    Some(Some(alias)) if hops < FARTHEST => self.landing_at(alias, place, session, hops + 1),
                    Some(_) => Landing::Mut,
                    // A type by value that is no reference cannot be handed one.
                    None => Landing::Never,
                },
                None => Landing::Never,
            },
            other if never_the_session(other) => Landing::Never,
            // A trait's type, a projection, an inferred or a macro's type may be anything.
            _ => Landing::Mut,
        }
    }

    /// Whether what a reference of type `ty` points at may be the session.
    fn may_be(&self, ty: &syn::Type, place: (&BTreeSet<String>, Option<&str>), session: &BTreeSet<String>, hops: usize) -> bool {
        let (generics, owner) = place;
        match ty {
            syn::Type::Paren(inner) => self.may_be(&inner.elem, place, session, hops),
            syn::Type::Group(inner) => self.may_be(&inner.elem, place, session, hops),
            // Through a reference to a reference, the inner one's target is reached.
            syn::Type::Reference(reference) => self.may_be(&reference.elem, place, session, hops),
            syn::Type::Ptr(pointer) => self.may_be(&pointer.elem, place, session, hops),
            syn::Type::Path(path) if path.qself.is_none() => match path.path.segments.last().map(|last| last.ident.to_string()) {
                Some(name) if session.contains(&name) || generics.contains(&name) => true,
                // `Self` in a trait may be any type that implements it.
                Some(name) if name == "Self" => owner.is_none_or(|owner| session.contains(owner) || self.traits.contains(owner)),
                Some(name) => match self.aliases.get(&name) {
                    Some(Some(alias)) if hops < FARTHEST => self.may_be(alias, place, session, hops + 1),
                    Some(_) => true,
                    None => false,
                },
                None => false,
            },
            other => !never_the_session(other),
        }
    }

    /// How the session lands on argument `slot` of the function a field named `field` holds, over every
    /// field of that name the crate's structs and enum variants write that a call can be made of: none
    /// when no such field has a type that can be called. A function pointer's type says it; any other
    /// type that may be callable (a closure behind a generic name or a `dyn Fn`) may take it mutably.
    pub(super) fn field_landings(&self, field: &str, slot: usize, session: &BTreeSet<String>) -> Vec<Landing> {
        let none = BTreeSet::new();
        self.fields
            .get(field)
            .into_iter()
            .flatten()
            .filter(|ty| !uncallable(ty))
            .map(|ty| match self.function_type(ty, 0) {
                Some(function) => function.inputs.iter().nth(slot).map_or(Landing::Never, |input| self.landing(&input.ty, (&none, None), session)),
                None => Landing::Mut,
            })
            .collect()
    }

    fn defines(&mut self, name: &syn::Ident) {
        *self.types.entry(name.to_string()).or_default() += 1;
    }

    /// Record the type each named field the build keeps is written with.
    fn record_fields(&mut self, fields: &syn::Fields) {
        for field in fields.iter().filter(|field| gate_of(&field.attrs).0 != Gate::Off) {
            if let Some(name) = &field.ident {
                self.fields.entry(name.to_string()).or_default().push(field.ty.clone());
            }
        }
    }

    /// The function pointer type `ty` is, through the crate's aliases.
    fn function_type<'t>(&'t self, ty: &'t syn::Type, hops: usize) -> Option<&'t syn::TypeBareFn> {
        match ty {
            syn::Type::BareFn(function) => Some(function),
            syn::Type::Paren(inner) => self.function_type(&inner.elem, hops),
            syn::Type::Group(inner) => self.function_type(&inner.elem, hops),
            syn::Type::Path(path) if hops < FARTHEST => {
                let name = path.path.segments.last()?.ident.to_string();
                self.function_type(self.aliases.get(&name)?.as_ref()?, hops + 1)
            }
            _ => None,
        }
    }

    /// Bind every registration the walk met, now that every function and constant is known.
    fn bind_all(&mut self) {
        for call in std::mem::take(&mut self.helper_calls) {
            for function in self.call_targets(&call.at.module, call.at.owner.as_deref(), &call.path).unwrap_or_default() {
                let (Some(template), Some(defined)) = (self.templates.get(&function), self.functions.get(function)) else { continue };
                let run_at = Place {
                    module: defined.module.clone(),
                    owner: defined.owner.clone(),
                    generics: defined.generics.clone(),
                    file: defined.file.clone(),
                    gate: defined.gate.clone(),
                };
                let (run, run_at) = match &template.run {
                    TemplateRun::Argument(at) => (call.args.get(*at).cloned(), call.at.clone()),
                    TemplateRun::Fixed(run) => (Some((**run).clone()), run_at),
                };
                match call.args.get(template.id_at).cloned() {
                    Some(id) => self.registrations.push(Registration { id, id_at: call.at.clone(), run, run_at }),
                    None => self.errors.push(format!("{}: a call of `{}` with no id", call.at.file, text_of(&call.path))),
                }
            }
        }
        for registration in std::mem::take(&mut self.registrations) {
            match self.bind(&registration) {
                Ok(spec) => match self.specs.iter_mut().find(|known| known.id == spec.id) {
                    Some(known) => known.handlers.extend(spec.handlers),
                    None => self.specs.push(spec),
                },
                Err(error) => self.errors.push(error),
            }
        }
    }

    /// Bind one registration to the functions its handler names: a path naming definitions this crate
    /// holds, or a closure, which becomes a function of its own. Anything else fails naming the command.
    fn bind(&mut self, registration: &Registration) -> Result<Spec, String> {
        let file = &registration.id_at.file;
        let id = match self.id_of(&registration.id, (&registration.id_at.module, registration.id_at.owner.as_deref()), 0) {
            Ok(Some(id)) => id,
            Ok(None) => return Err(format!("{file}: a registration whose id this cannot read: `{}`", text_of(&registration.id))),
            Err(why) => return Err(format!("{file}: a registration whose id is {why}")),
        };
        if let Some(gate) = registration.id_at.gate.as_ref().or(registration.run_at.gate.as_ref()) {
            return Err(format!("`{id}` is registered under `{gate}`, which this cannot evaluate"));
        }
        let run = registration.run.as_ref().ok_or_else(|| format!("`{id}` is registered with no handler this can read"))?;
        let mut run = run;
        while let Expr::Group(syn::ExprGroup { expr, .. }) | Expr::Paren(syn::ExprParen { expr, .. }) = run {
            run = expr;
        }
        let at = &registration.run_at;
        let handlers = match run {
            Expr::Path(path) => self.call_targets(&at.module, at.owner.as_deref(), &path.path).unwrap_or_default(),
            Expr::Closure(closure) => {
                self.functions.push(Function {
                    name: id.clone(),
                    module: at.module.clone(),
                    owner: at.owner.clone(),
                    args: closure.inputs.iter().map(arg_name).collect(),
                    types: closure.inputs.iter().map(written_type).collect(),
                    generics: at.generics.clone(),
                    body: Stored::Expr((*closure.body).clone()),
                    file: at.file.clone(),
                    gate: None,
                });
                vec![self.functions.len().saturating_sub(1)]
            }
            other => return Err(format!("`{id}` has a handler this cannot name: `{}`", text_of(other))),
        };
        if handlers.is_empty() {
            return Err(format!("`{id}` names the handler `{}`, which is no one definition this crate holds", text_of(run)));
        }
        Ok(Spec { id, handlers })
    }
}

/// The walk over one file: in its pre-pass it learns the engine's own macros and the functions that
/// return a command spec, both needed wherever the main pass meets a call of one; in its main pass it
/// indexes functions, constants and `use`s, and collects every registration.
struct Index<'a> {
    krate: &'a mut Crate,
    prepass: bool,
    at: Place,
    current: Option<usize>,
    depth: usize,
}

impl<'a> Index<'a> {
    fn at(krate: &'a mut Crate, unit: &Unit) -> Index<'a> {
        let at = Place { module: unit.module.clone(), owner: None, generics: BTreeSet::new(), file: unit.file.clone(), gate: unit.gate.clone() };
        Index { krate, prepass: false, at, current: None, depth: 0 }
    }

    /// Walk what `attrs` gate as the build compiles it: not at all when it is off, under the first
    /// gate met that this cannot evaluate otherwise.
    fn gated(&mut self, attrs: &[Attribute], walk: impl FnOnce(&mut Self)) {
        let (gate, unsure) = gate_of(attrs);
        if gate == Gate::Off {
            return;
        }
        let outer = self.at.gate.clone();
        self.at.gate = outer.clone().or(unsure);
        walk(self);
        self.at.gate = outer;
    }

    fn function(&mut self, sig: &syn::Signature, body: Stored, walk: impl FnOnce(&mut Self)) {
        let name = sig.ident.to_string();
        if self.prepass {
            let returns_spec = matches!(&sig.output, syn::ReturnType::Type(_, ty) if matches!(ty.as_ref(), syn::Type::Path(path) if path.path.segments.last().is_some_and(|last| last.ident == super::SPEC_TYPE)));
            if returns_spec {
                self.krate.helpers.insert(name);
            }
            return;
        }
        let at = self.krate.functions.len();
        let place = self.at.clone();
        let mut generics = place.generics;
        generics.extend(generic_names(&sig.generics));
        self.krate.functions.push(Function {
            name: name.clone(),
            module: place.module,
            owner: place.owner,
            args: signature(sig),
            types: types(sig),
            generics,
            body,
            file: place.file,
            gate: place.gate,
        });
        self.krate.by_name.entry(name).or_default().push(at);
        let outer = self.current.replace(at);
        walk(self);
        self.current = outer;
    }

    /// Expand a call of one of the engine's own macros and walk what it expands to, as items or as an
    /// expression.
    fn expand(&mut self, mac: &syn::Macro, items: bool) {
        let name = mac.path.segments.last().map(|last| last.ident.to_string()).unwrap_or_default();
        let Some(def) = self.krate.defs.get(&name).cloned() else { return };
        if self.depth >= DEEPEST {
            self.krate.errors.push(format!("{}: `{name}!` expands deeper than {DEEPEST} macros", self.at.file));
            return;
        }
        self.depth += 1;
        let walked = def.expand(&name, &mac.tokens).and_then(|tokens| {
            if items {
                let file = syn::parse2::<syn::File>(tokens).map_err(|error| format!("`{name}!` expands to no items: {error}"))?;
                file.items.iter().for_each(|item| self.visit_item(item));
            } else {
                let expr = syn::parse2::<Expr>(tokens).map_err(|error| format!("`{name}!` expands to no expression: {error}"))?;
                self.visit_expr(&expr);
            }
            Ok(())
        });
        if let Err(error) = walked {
            self.krate.errors.push(format!("{}: {error}", self.at.file));
        }
        self.depth -= 1;
    }

    /// A macro call met where expressions are: a registration, one of the engine's own macros, or
    /// tokens read as the expressions they spell (a `vec![..]` of specs).
    fn mac(&mut self, mac: &syn::Macro) {
        if self.prepass {
            return;
        }
        let name = mac.path.segments.last().map(|last| last.ident.to_string()).unwrap_or_default();
        if REGISTERS.contains(&name.as_str()) {
            match mac.parse_body_with(Punctuated::<Expr, Token![,]>::parse_terminated) {
                Ok(parts) => {
                    let (id, run) = (parts.first().cloned(), parts.last().cloned());
                    let place = self.at.clone();
                    match id {
                        Some(id) => self.krate.registrations.push(Registration { id, id_at: place.clone(), run, run_at: place }),
                        None => self.krate.errors.push(format!("{}: an empty `{name}!`", self.at.file)),
                    }
                }
                Err(error) => self.krate.errors.push(format!("{}: a `{name}!` this cannot read: {error}", self.at.file)),
            }
        } else if self.krate.defs.contains_key(&name) {
            self.expand(mac, false);
        } else if let Ok(parts) = mac.parse_body_with(Punctuated::<Expr, Token![,]>::parse_terminated) {
            parts.iter().for_each(|part| self.visit_expr(part));
        }
    }

    /// A `CommandSpec { .. }` literal: a registration, or, inside a function that returns a spec and
    /// takes its id as an argument, the template every call of that function registers through.
    fn spec_literal(&mut self, node: &syn::ExprStruct) {
        // The first field of a name the build keeps; one under a gate this cannot evaluate may not be it.
        let field = |name: &str| {
            let named = node.fields.iter().filter(|field| matches!(&field.member, syn::Member::Named(member) if member == name));
            named
                .filter_map(|field| match gate_of(&field.attrs) {
                    (Gate::Off, _) => None,
                    (_, Some(gate)) => Some(Err(gate)),
                    _ => Some(Ok(field.expr.clone())),
                })
                .next()
                .transpose()
        };
        let (id, run) = match (field("id"), field(super::HANDLER_FIELD)) {
            (Ok(Some(id)), Ok(run)) => (id, run),
            (Err(gate), _) | (_, Err(gate)) => {
                let shape = format!("a field under `{gate}`, which this cannot evaluate");
                self.krate.errors.push(format!("{}: a `{}` with {shape}: `{}`", self.at.file, super::SPEC_TYPE, text_of(node)));
                return;
            }
            (Ok(None), _) => {
                self.krate.errors.push(format!("{}: a `{}` with no `id` this can read: `{}`", self.at.file, super::SPEC_TYPE, text_of(node)));
                return;
            }
        };
        let current = self.current.and_then(|at| self.krate.functions.get(at).map(|function| (at, function.args.clone(), function.name.clone())));
        let argument = |expr: &Expr, args: &[String]| match expr {
            Expr::Path(path) => path.path.get_ident().and_then(|ident| args.iter().position(|arg| ident == arg)),
            _ => None,
        };
        if let Some((at, args, name)) = current
            && let Some(id_at) = argument(&id, &args)
        {
            if !self.krate.helpers.contains(&name) {
                self.krate.errors.push(format!("{}: `{name}` writes a spec's id from its argument but does not return the spec", self.at.file));
                return;
            }
            let run = match run.as_ref().and_then(|run| argument(run, &args)) {
                Some(run_at) => TemplateRun::Argument(run_at),
                None => TemplateRun::Fixed(Box::new(run.unwrap_or(Expr::Verbatim(proc_macro2::TokenStream::new())))),
            };
            self.krate.templates.insert(at, Template { id_at, run });
            return;
        }
        let place = self.at.clone();
        self.krate.registrations.push(Registration { id, id_at: place.clone(), run, run_at: place });
    }
}

impl<'ast> Visit<'ast> for Index<'_> {
    fn visit_item(&mut self, node: &'ast syn::Item) {
        self.gated(item_attrs(node), |index| syn::visit::visit_item(index, node));
    }

    fn visit_item_mod(&mut self, node: &'ast syn::ItemMod) {
        let Some((_, items)) = &node.content else { return };
        let inner = child(&self.at.module, &node.ident.to_string());
        let outer = std::mem::replace(&mut self.at.module, inner);
        self.krate.scopes.entry(self.at.module.clone()).or_default();
        items.iter().for_each(|item| self.visit_item(item));
        self.at.module = outer;
    }

    fn visit_item_impl(&mut self, node: &'ast syn::ItemImpl) {
        let owner = match node.self_ty.as_ref() {
            syn::Type::Path(path) => path.path.segments.last().map(|last| last.ident.to_string()),
            _ => None,
        };
        let outer = std::mem::replace(&mut self.at.owner, owner);
        let outer_generics = self.at.generics.clone();
        self.at.generics.extend(generic_names(&node.generics));
        syn::visit::visit_item_impl(self, node);
        self.at.owner = outer;
        self.at.generics = outer_generics;
    }

    fn visit_item_trait(&mut self, node: &'ast syn::ItemTrait) {
        if !self.prepass {
            self.krate.traits.insert(node.ident.to_string());
            self.krate.defines(&node.ident);
        }
        let outer = self.at.owner.replace(node.ident.to_string());
        let outer_generics = self.at.generics.clone();
        self.at.generics.extend(generic_names(&node.generics));
        syn::visit::visit_item_trait(self, node);
        self.at.owner = outer;
        self.at.generics = outer_generics;
    }

    fn visit_item_type(&mut self, node: &'ast syn::ItemType) {
        if !self.prepass {
            let ty = (*node.ty).clone();
            if let syn::Type::Path(target) = &ty
                && let Some(last) = target.path.segments.last()
            {
                self.krate.renames.insert((node.ident.to_string(), last.ident.to_string()));
            }
            self.krate
                .aliases
                .entry(node.ident.to_string())
                .and_modify(|known| {
                    if known.as_ref().is_none_or(|known| text_of(known) != text_of(&ty)) {
                        *known = None;
                    }
                })
                .or_insert_with(|| Some(ty.clone()));
        }
    }

    fn visit_item_struct(&mut self, node: &'ast syn::ItemStruct) {
        if !self.prepass {
            self.krate.defines(&node.ident);
            self.krate.record_fields(&node.fields);
        }
    }

    fn visit_item_enum(&mut self, node: &'ast syn::ItemEnum) {
        if !self.prepass {
            self.krate.defines(&node.ident);
            node.variants.iter().filter(|variant| gate_of(&variant.attrs).0 != Gate::Off).for_each(|variant| self.krate.record_fields(&variant.fields));
        }
    }

    fn visit_item_union(&mut self, node: &'ast syn::ItemUnion) {
        if !self.prepass {
            self.krate.defines(&node.ident);
        }
    }

    fn visit_impl_item(&mut self, node: &'ast syn::ImplItem) {
        let attrs = attrs_of!(node, ImplItem: Const, Fn, Type, Macro);
        self.gated(attrs, |index| syn::visit::visit_impl_item(index, node));
    }

    fn visit_trait_item(&mut self, node: &'ast syn::TraitItem) {
        let attrs = attrs_of!(node, TraitItem: Const, Fn, Type, Macro);
        self.gated(attrs, |index| syn::visit::visit_trait_item(index, node));
    }

    fn visit_item_fn(&mut self, node: &'ast syn::ItemFn) {
        self.function(&node.sig, Stored::Block((*node.block).clone()), |index| syn::visit::visit_item_fn(index, node));
    }

    fn visit_impl_item_fn(&mut self, node: &'ast syn::ImplItemFn) {
        self.function(&node.sig, Stored::Block(node.block.clone()), |index| syn::visit::visit_impl_item_fn(index, node));
    }

    fn visit_trait_item_fn(&mut self, node: &'ast syn::TraitItemFn) {
        if let Some(block) = &node.default {
            self.function(&node.sig, Stored::Block(block.clone()), |index| syn::visit::visit_trait_item_fn(index, node));
        }
    }

    fn visit_item_use(&mut self, node: &'ast syn::ItemUse) {
        if self.prepass {
            return;
        }
        let head: Vec<String> = node.leading_colon.map(|_| "::".to_string()).into_iter().collect();
        let scope = self.krate.scopes.entry(self.at.module.clone()).or_default();
        record_use(scope, &head, &node.tree);
    }

    fn visit_item_const(&mut self, node: &'ast syn::ItemConst) {
        if !self.prepass && self.at.owner.is_none() {
            self.krate.consts.insert((self.at.module.clone(), node.ident.to_string()), ((*node.expr).clone(), self.at.gate.clone()));
        }
        syn::visit::visit_item_const(self, node);
    }

    /// A `macro_rules!` is learnt in the pre-pass; a call of one of the engine's own macros at item
    /// level (`style_cmd!(drop_shadow, "dropShadow");`) defines what it expands to where it stands.
    fn visit_item_macro(&mut self, node: &'ast syn::ItemMacro) {
        match (&node.ident, self.prepass) {
            (Some(name), true) if node.mac.path.is_ident("macro_rules") && !REGISTERS.contains(&name.to_string().as_str()) => {
                if let Some(def) = Def::of(&node.mac.tokens)
                    && self.krate.defs.insert(name.to_string(), def).is_some()
                {
                    self.krate.errors.push(format!("{}: `{name}!` is defined twice, and this cannot tell which a call reaches", self.at.file));
                }
            }
            (None, false) => self.expand(&node.mac, true),
            _ => {}
        }
    }

    fn visit_stmt(&mut self, node: &'ast syn::Stmt) {
        let attrs = match node {
            syn::Stmt::Local(local) => local.attrs.as_slice(),
            syn::Stmt::Macro(mac) => mac.attrs.as_slice(),
            syn::Stmt::Item(_) | syn::Stmt::Expr(..) => &[],
        };
        // An item written inside a body belongs to no type, whatever `impl` the body sits in.
        let outer = if matches!(node, syn::Stmt::Item(_)) { self.at.owner.take() } else { self.at.owner.clone() };
        self.gated(attrs, |index| syn::visit::visit_stmt(index, node));
        self.at.owner = outer;
    }

    fn visit_stmt_macro(&mut self, node: &'ast syn::StmtMacro) {
        self.mac(&node.mac);
    }

    fn visit_expr(&mut self, node: &'ast Expr) {
        self.gated(expr_attrs(node), |index| syn::visit::visit_expr(index, node));
    }

    fn visit_arm(&mut self, node: &'ast syn::Arm) {
        self.gated(&node.attrs, |index| syn::visit::visit_arm(index, node));
    }

    fn visit_field_value(&mut self, node: &'ast syn::FieldValue) {
        self.gated(&node.attrs, |index| syn::visit::visit_field_value(index, node));
    }

    fn visit_expr_macro(&mut self, node: &'ast syn::ExprMacro) {
        self.mac(&node.mac);
    }

    fn visit_expr_struct(&mut self, node: &'ast syn::ExprStruct) {
        if !self.prepass && node.path.segments.last().is_some_and(|last| last.ident == super::SPEC_TYPE) {
            self.spec_literal(node);
        }
        syn::visit::visit_expr_struct(self, node);
    }

    fn visit_expr_call(&mut self, node: &'ast syn::ExprCall) {
        if !self.prepass
            && let Expr::Path(path) = node.func.as_ref()
            && path.path.segments.last().is_some_and(|last| self.krate.helpers.contains(&last.ident.to_string()))
        {
            self.krate.helper_calls.push(HelperCall { path: path.path.clone(), args: node.args.iter().cloned().collect(), at: self.at.clone() });
        }
        syn::visit::visit_expr_call(self, node);
    }
}

/// Whether a value of type `ty` is never the session itself: an array, a slice or a tuple (the reading
/// refuses the session put in one), a function pointer, or `!`.
fn never_the_session(ty: &syn::Type) -> bool {
    matches!(ty, syn::Type::Array(_) | syn::Type::Slice(_) | syn::Type::Tuple(_) | syn::Type::BareFn(_) | syn::Type::Never(_))
}

/// Whether no value of type `ty` can be called: a scalar, a string, an array, a slice or a tuple.
/// Anything else may hold a function, or stand for one.
fn uncallable(ty: &syn::Type) -> bool {
    const PLAIN: [&str; 18] =
        ["bool", "char", "str", "String", "u8", "u16", "u32", "u64", "u128", "usize", "i8", "i16", "i32", "i64", "i128", "isize", "f32", "f64"];
    match ty {
        syn::Type::Paren(inner) => uncallable(&inner.elem),
        syn::Type::Group(inner) => uncallable(&inner.elem),
        syn::Type::Array(_) | syn::Type::Slice(_) | syn::Type::Tuple(_) | syn::Type::Never(_) => true,
        syn::Type::Path(path) => path.qself.is_none() && path.path.get_ident().is_some_and(|name| PLAIN.iter().any(|plain| name == plain)),
        _ => false,
    }
}

/// Record what one `use` brings into a module: each name it binds, as the path it names, and each
/// path it takes whole.
fn record_use(scope: &mut Scope, prefix: &[String], tree: &syn::UseTree) {
    match tree {
        syn::UseTree::Path(path) => record_use(scope, &child(prefix, &path.ident.to_string()), &path.tree),
        syn::UseTree::Name(name) if name.ident == "self" => {
            if let Some(last) = prefix.last() {
                scope.uses.insert(last.clone(), prefix.to_vec());
            }
        }
        syn::UseTree::Name(name) => {
            scope.uses.insert(name.ident.to_string(), child(prefix, &name.ident.to_string()));
        }
        syn::UseTree::Rename(rename) if rename.rename != "_" => {
            let target = if rename.ident == "self" { prefix.to_vec() } else { child(prefix, &rename.ident.to_string()) };
            scope.uses.insert(rename.rename.to_string(), target);
        }
        syn::UseTree::Rename(_) => {}
        syn::UseTree::Glob(_) => scope.globs.push(prefix.to_vec()),
        syn::UseTree::Group(group) => group.items.iter().for_each(|item| record_use(scope, prefix, item)),
    }
}
