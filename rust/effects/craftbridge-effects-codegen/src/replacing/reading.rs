//! One reading of one function, for one argument the caller's session lands on: what the body does
//! with that session, and where every value it hands on came from.
//!
//! Names are scoped as Rust scopes them (a block, a `let`, a `for`, an `if let`, a match arm and a
//! closure's parameters each bind their own), so a name is the session only where it holds that very
//! value. The session is read only in the positions this understands: the receiver of a method, an
//! argument of a call, the value a name is bound or assigned, the base of a field read. Anywhere else
//! it goes (a tuple, a struct, a return, a callee outside the crate, tokens of a macro this cannot
//! parse) is a refusal naming the shape, never a silent answer.
//!
//! A closure is read where it is written, with the names it captures in scope: once as written, and
//! once for each of its arguments with the session landing there, so whichever call hands it the
//! session finds what it does in its writer's own terms.
//!
//! A function value the session holds, in its own fields or in what a call makes of them, runs work
//! handed in before: a script hook the embedding app installs runs the script its caller handed in, and
//! a task's stored work is what an earlier command left for the session to apply. Neither is this
//! command's own run, so neither marks it, by the rule that leaves a runner of the caller's ids
//! unmarked, and neither is followed. A spec's own handler, the `run` field of a spec looked up by a
//! written id, runs that command; looked up by an id from data, it is a runner. A function a struct's
//! field holds is no hand where the field's written type cannot take the session mutably. Any other
//! function value called with the session is refused, naming it.

use super::HANDLER_FIELD;
use super::index::{Crate, Function, Gate, Landing, Stored, expr_attrs, gate_of, text_of, written_type};
use proc_macro2::{Delimiter, TokenStream, TokenTree};
use std::collections::{BTreeMap, BTreeSet};
use syn::punctuated::Punctuated;
use syn::visit::Visit;
use syn::{Expr, Pat, Token};

/// Where a value came from: the crate's functions whose calls made it, the arguments of the function
/// read that it was made of, and whether part of it lies in tokens this could not read.
#[derive(Clone, Default, PartialEq)]
pub(super) struct Origin {
    pub(super) calls: BTreeSet<usize>,
    pub(super) params: BTreeSet<usize>,
    pub(super) unread: bool,
}

impl Origin {
    fn join(&mut self, other: &Origin) {
        self.calls.extend(other.calls.iter().copied());
        self.params.extend(other.params.iter().copied());
        self.unread |= other.unread;
    }
}

/// A function the session is handed to: one of the crate's, or a closure this reading met.
#[derive(Clone, Copy)]
pub(super) enum Callee {
    Item(usize),
    Closure(usize),
}

/// What an argument handed beside the session is, for a callee that calls it or dispatches it.
#[derive(Clone)]
pub(super) enum ArgValue {
    Closure(usize),
    Functions(Vec<usize>),
    Param(usize),
    Other,
}

#[derive(Clone)]
pub(super) struct Arg {
    pub(super) literal: Option<String>,
    pub(super) origin: Origin,
    pub(super) value: ArgValue,
}

/// The session handed to a callee, landing on its argument `place`, beside the arguments of the call
/// as the callee numbers them.
#[derive(Clone)]
pub(super) struct Hand {
    pub(super) to: Vec<Callee>,
    pub(super) place: usize,
    pub(super) args: Vec<Arg>,
}

/// What one reading learns.
#[derive(Clone, Default)]
pub(super) struct Reading {
    /// Commands run by a written id on the session.
    pub(super) runs: BTreeSet<String>,
    /// Commands run on the session by an id that came from data, by where the id came from.
    pub(super) dispatches: Vec<Origin>,
    pub(super) hands: Vec<Hand>,
    /// An argument of this function called with the session landing on the given argument of it.
    pub(super) param_calls: BTreeSet<(usize, usize)>,
    pub(super) refusals: Vec<String>,
    /// Per closure the function writes, numbered as hands name them, and per argument of it: what the
    /// closure does with the session landing there. Kept on the function's own reading, empty on the
    /// readings of its closures.
    pub(super) closures: Vec<Vec<Reading>>,
}

/// The session's own type, the methods that run a command on it, and whether the replacement and
/// those methods all take `&mut self`, so that a shared reference to the session reaches none of them.
pub(super) struct Session {
    pub(super) owner: String,
    pub(super) dispatch: BTreeSet<usize>,
    pub(super) shared_inert: bool,
}

/// What a value is, where that matters to the question about the session.
#[derive(Clone, Default, PartialEq)]
enum Kind {
    #[default]
    Data,
    /// The caller's own session.
    Session,
    /// A closure this reading met, by its number.
    Closure(usize),
    /// The function's own argument at that place, which may hold a function the caller handed in.
    Param(usize),
    /// What the session holds, in its own fields or in what a call makes of them: a function there
    /// is work handed in before.
    Held,
    /// A registered command's spec, with the id it was looked up by where that is written.
    Spec(Option<String>),
    /// The function a spec runs its command with.
    Handler(Option<String>),
}

#[derive(Clone, Default)]
struct Binding {
    kind: Kind,
    origin: Origin,
    literal: Option<String>,
}

/// One expression's value as this reads it.
#[derive(Clone, Default)]
struct Val {
    kind: Kind,
    origin: Origin,
    literal: Option<String>,
    path: Option<syn::Path>,
}

impl Val {
    fn of(origin: Origin) -> Val {
        Val { origin, ..Val::default() }
    }

    fn session(&self) -> bool {
        self.kind == Kind::Session
    }

    /// One of two values, as a branch leaves it: whether either may be the session, and what both
    /// came from.
    fn either(left: Val, right: &Val) -> Val {
        let mut origin = left.origin;
        origin.join(&right.origin);
        let kind = if left.kind == Kind::Session || right.kind == Kind::Session { Kind::Session } else { Kind::Data };
        Val { kind, ..Val::of(origin) }
    }
}

/// What a call calls.
enum Target {
    Items(Vec<usize>),
    Closure(usize),
    Param(usize),
    Hook,
    Handler(Option<String>),
    Value,
}

impl Target {
    fn of(kind: &Kind) -> Target {
        match kind {
            Kind::Closure(closure) => Target::Closure(*closure),
            Kind::Param(param) => Target::Param(*param),
            Kind::Held => Target::Hook,
            Kind::Handler(id) => Target::Handler(id.clone()),
            Kind::Data | Kind::Session | Kind::Spec(_) => Target::Value,
        }
    }
}

/// Read `function` with the caller's session on its argument `slot`. Code under a gate this cannot
/// evaluate is refused and left unread: what it does would be no proof.
pub(super) fn read(krate: &Crate, session: &Session, function: &Function, slot: usize) -> Reading {
    let mut eval = Eval { krate, session, function, scopes: vec![BTreeMap::new()], reading: Reading::default(), closures: Vec::new(), loops: 0, inside: 0 };
    if let Some(gate) = &function.gate {
        eval.refuse(&format!("code under `{gate}`, which this cannot evaluate"));
        return eval.reading;
    }
    for (at, name) in function.args.iter().enumerate().filter(|(_, name)| !name.is_empty()) {
        // The session's own data is no caller's: an id read off it is the session's, not handed in.
        let binding = if at == slot {
            Binding { kind: Kind::Session, ..Binding::default() }
        } else {
            Binding { kind: Kind::Param(at), origin: Origin { params: [at].into(), ..Origin::default() }, literal: None }
        };
        eval.bind_name(name, binding);
    }
    let value = match &function.body {
        Stored::Block(block) => eval.block(block),
        Stored::Expr(expr) => eval.expr(expr),
    };
    if value.session() {
        eval.refuse("the session handed back to the caller");
    }
    eval.reading.closures = eval.closures;
    eval.reading
}

struct Eval<'a> {
    krate: &'a Crate,
    session: &'a Session,
    function: &'a Function,
    scopes: Vec<BTreeMap<String, Binding>>,
    reading: Reading,
    /// Every closure met, nested ones included, numbered as hands name them.
    closures: Vec<Vec<Reading>>,
    loops: usize,
    /// How many closures deep the code read sits, for a refusal to say where it is.
    inside: usize,
}

/// Every name a pattern binds, an or-pattern's arms among them.
fn names(pat: &Pat) -> BTreeSet<String> {
    struct Names(BTreeSet<String>);
    impl<'ast> Visit<'ast> for Names {
        fn visit_pat_ident(&mut self, node: &'ast syn::PatIdent) {
            self.0.insert(node.ident.to_string());
            syn::visit::visit_pat_ident(self, node);
        }
    }
    let mut found = Names(BTreeSet::new());
    found.visit_pat(pat);
    found.0
}

/// Split a token list at its commas and semicolons, the pieces a macro's arguments are, each without
/// the `"key":` a JSON-shaped macro writes before a value.
fn pieces(trees: &[TokenTree]) -> impl Iterator<Item = &[TokenTree]> {
    trees.split(|tree| matches!(tree, TokenTree::Punct(punct) if matches!(punct.as_char(), ',' | ';'))).filter(|piece| !piece.is_empty()).map(|piece| {
        match piece {
            [TokenTree::Literal(_), TokenTree::Punct(colon), rest @ ..] if colon.as_char() == ':' && colon.spacing() == proc_macro2::Spacing::Alone => rest,
            whole => whole,
        }
    })
}

fn peel(expr: &Expr) -> &Expr {
    match expr {
        Expr::Paren(inner) => peel(&inner.expr),
        Expr::Group(inner) => peel(&inner.expr),
        other => other,
    }
}

/// The names a format string writes inside its braces (`"{id}: {e:?}"`), which the macro reads.
fn captures(format: &str) -> Vec<String> {
    let mut found = Vec::new();
    let mut chars = format.chars().peekable();
    while let Some(next) = chars.next() {
        if next != '{' || chars.next_if_eq(&'{').is_some() {
            continue;
        }
        let mut name = String::new();
        while let Some(letter) = chars.next_if(|letter| letter.is_alphanumeric() || *letter == '_') {
            name.push(letter);
        }
        if name.chars().next().is_some_and(|first| !first.is_ascii_digit()) {
            found.push(name);
        }
    }
    found
}

impl Eval<'_> {
    /// Whether the session landing so can do nothing that replaces it or runs a command on it.
    fn inert(&self, landing: Landing) -> bool {
        landing == Landing::Never || (landing == Landing::Shared && self.session.shared_inert)
    }

    /// How the session lands on argument `place` of `function`, by the type its signature writes.
    fn lands_inert(&self, function: &Function, place: usize) -> bool {
        let written = function.types.get(place).cloned().flatten();
        written.is_some_and(|ty| self.inert(self.krate.landing(&ty, (&function.generics, function.owner.as_deref()), &self.session.owner)))
    }

    fn refuse(&mut self, shape: &str) {
        let place = if self.inside > 0 { format!("a closure in {}", self.function.named()) } else { self.function.named() };
        self.reading.refusals.push(format!("{shape}, in {place}"));
    }

    fn lookup(&self, name: &str) -> Option<&Binding> {
        self.scopes.iter().rev().find_map(|scope| scope.get(name))
    }

    fn is_session(&self, name: &str) -> bool {
        self.lookup(name).is_some_and(|binding| binding.kind == Kind::Session)
    }

    fn bind_name(&mut self, name: &str, binding: Binding) {
        if let Some(scope) = self.scopes.last_mut() {
            scope.insert(name.to_string(), binding);
        }
    }

    fn scoped<T>(&mut self, walk: impl FnOnce(&mut Self) -> T) -> T {
        self.scopes.push(BTreeMap::new());
        let out = walk(self);
        self.scopes.pop();
        out
    }

    fn looped<T>(&mut self, walk: impl FnOnce(&mut Self) -> T) -> T {
        self.loops += 1;
        let out = walk(self);
        self.loops -= 1;
        out
    }

    /// Code a gate keeps: off is skipped; unsure is refused and skipped, since what it does is no
    /// proof of what the build does.
    fn kept(&mut self, attrs: &[syn::Attribute]) -> bool {
        match gate_of(attrs) {
            (Gate::Off, _) => false,
            (_, Some(text)) => {
                self.refuse(&format!("code under `{text}`, which this cannot evaluate"));
                false
            }
            _ => true,
        }
    }

    /// A value that may not be the session where it stands.
    fn plain(&mut self, value: Val, shape: &str) -> Val {
        if value.session() {
            self.refuse(&format!("the session in {shape}"));
        }
        Val::of(value.origin)
    }

    fn all<'e>(&mut self, exprs: impl IntoIterator<Item = &'e Expr>, shape: &str) -> Val {
        let mut origin = Origin::default();
        for expr in exprs {
            let value = self.expr(expr);
            origin.join(&self.plain(value, shape).origin);
        }
        Val::of(origin)
    }

    fn block(&mut self, block: &syn::Block) -> Val {
        self.scoped(|eval| {
            let mut last = Val::default();
            for (at, stmt) in block.stmts.iter().enumerate() {
                last = eval.stmt(stmt, at + 1 == block.stmts.len());
            }
            last
        })
    }

    fn stmt(&mut self, stmt: &syn::Stmt, tail: bool) -> Val {
        match stmt {
            syn::Stmt::Local(local) => {
                if self.kept(&local.attrs) {
                    let value = match &local.init {
                        Some(init) => {
                            let value = self.expr(&init.expr);
                            // A `let … else` runs its `else` before the names exist.
                            if let Some((_, otherwise)) = &init.diverge {
                                self.expr(otherwise);
                            }
                            value
                        }
                        None => Val::default(),
                    };
                    self.bind(&local.pat, value);
                }
                Val::default()
            }
            syn::Stmt::Item(_) => Val::default(),
            syn::Stmt::Expr(expr, semi) => {
                let value = self.expr(expr);
                if tail && semi.is_none() { value } else { Val::default() }
            }
            syn::Stmt::Macro(mac) => {
                let value = if self.kept(&mac.attrs) { self.mac(&mac.mac) } else { Val::default() };
                if tail && mac.semi_token.is_none() { value } else { Val::default() }
            }
        }
    }

    /// Bind a pattern to a value: a single name takes it whole; a pattern that takes it apart binds
    /// each name to what it came from, and may not take the session apart.
    fn bind(&mut self, pat: &Pat, value: Val) {
        match pat {
            Pat::Ident(ident) if ident.subpat.is_none() => {
                self.bind_name(&ident.ident.to_string(), Binding { kind: value.kind, origin: value.origin, literal: value.literal });
            }
            Pat::Type(typed) => self.bind(&typed.pat, value),
            _ => {
                let bound = names(pat);
                if value.session() && !bound.is_empty() {
                    self.refuse(&format!("the session taken apart by `{}`", text_of(pat)));
                }
                // What the session holds stays held when a pattern takes it apart (`if let Some(f) = ..`).
                let kind = if value.kind == Kind::Held { Kind::Held } else { Kind::Data };
                for name in bound {
                    self.bind_name(&name, Binding { kind: kind.clone(), origin: value.origin.clone(), literal: None });
                }
            }
        }
    }

    /// An assignment to a name: in the scope that bound it, the name now holds the value; from an
    /// inner scope (a branch, a loop) it may hold either, so the old value is kept beside the new.
    fn assign(&mut self, left: &Expr, value: Val) {
        if let Expr::Path(path) = left
            && let Some(ident) = path.path.get_ident()
        {
            let name = ident.to_string();
            if value.session() && self.loops > 0 {
                self.refuse(&format!("the session assigned to `{name}` inside a loop"));
            }
            let innermost = self.scopes.len().saturating_sub(1);
            let Some((depth, binding)) =
                self.scopes.iter_mut().enumerate().rev().find_map(|(depth, scope)| scope.get_mut(&name).map(|binding| (depth, binding)))
            else {
                return;
            };
            if depth == innermost {
                *binding = Binding { kind: value.kind, origin: value.origin, literal: value.literal };
            } else {
                // From an inner scope the name may hold either value: the session if either is.
                if value.session() {
                    binding.kind = Kind::Session;
                } else if binding.kind != Kind::Session {
                    binding.kind = Kind::Data;
                }
                binding.origin.join(&value.origin);
                if binding.literal != value.literal {
                    binding.literal = None;
                }
            }
            return;
        }
        self.expr(left);
        if value.session() {
            self.refuse(&format!("the session stored in `{}`", text_of(left)));
        }
    }

    fn expr(&mut self, expr: &Expr) -> Val {
        if !self.kept(expr_attrs(expr)) {
            return Val::default();
        }
        match expr {
            Expr::Path(path) => self.path(&path.path),
            Expr::Paren(inner) => self.expr(&inner.expr),
            Expr::Group(inner) => self.expr(&inner.expr),
            Expr::Reference(inner) => self.expr(&inner.expr),
            Expr::Try(inner) => self.expr(&inner.expr),
            Expr::Await(inner) => self.expr(&inner.base),
            Expr::Cast(inner) => self.expr(&inner.expr),
            Expr::Unary(unary) => {
                let value = self.expr(&unary.expr);
                if matches!(unary.op, syn::UnOp::Deref(_)) { value } else { self.plain(value, "an operator") }
            }
            Expr::Field(field) => {
                let base = self.expr(&field.base);
                let handler = matches!(&field.member, syn::Member::Named(name) if name == HANDLER_FIELD);
                let kind = match base.kind {
                    Kind::Session | Kind::Held => Kind::Held,
                    Kind::Spec(id) if handler => Kind::Handler(id),
                    // Every such field is read as a spec's: one of another type then runs a command
                    // this cannot name, which is refused, never passed.
                    _ if handler => Kind::Handler(None),
                    _ => Kind::Data,
                };
                Val { kind, ..Val::of(base.origin) }
            }
            Expr::MethodCall(call) => self.method_call(call),
            Expr::Call(call) => self.call(call),
            Expr::Macro(mac) => self.mac(&mac.mac),
            Expr::Closure(closure) => self.closure(closure, &Origin::default()),
            Expr::Block(block) => self.block(&block.block),
            Expr::Unsafe(block) => self.block(&block.block),
            Expr::Const(block) => self.block(&block.block),
            Expr::TryBlock(block) => self.block(&block.block),
            Expr::Async(block) => self.block(&block.block),
            Expr::If(node) => {
                let then = self.scoped(|eval| {
                    eval.expr(&node.cond);
                    eval.block(&node.then_branch)
                });
                let otherwise = node.else_branch.as_ref().map(|(_, otherwise)| self.expr(otherwise)).unwrap_or_default();
                Val::either(then, &otherwise)
            }
            Expr::Let(node) => {
                let value = self.expr(&node.expr);
                self.bind(&node.pat, value);
                Val::default()
            }
            Expr::Match(node) => self.matched(node),
            Expr::ForLoop(node) => {
                let items = self.expr(&node.expr);
                let items = self.plain(items, "a loop's items");
                self.scoped(|eval| {
                    eval.bind(&node.pat, items);
                    eval.looped(|eval| eval.block(&node.body))
                });
                Val::default()
            }
            Expr::While(node) => {
                self.scoped(|eval| {
                    eval.expr(&node.cond);
                    eval.looped(|eval| eval.block(&node.body))
                });
                Val::default()
            }
            Expr::Loop(node) => {
                self.looped(|eval| eval.block(&node.body));
                Val::default()
            }
            Expr::Assign(node) => {
                let value = self.expr(&node.right);
                self.assign(&node.left, value);
                Val::default()
            }
            Expr::Binary(node) => self.all([&*node.left, &*node.right], "an operator"),
            Expr::Index(node) => self.all([&*node.expr, &*node.index], "an index"),
            Expr::Tuple(node) => self.all(&node.elems, "a tuple"),
            Expr::Array(node) => self.all(&node.elems, "an array"),
            Expr::Repeat(node) => self.all([&*node.expr, &*node.len], "an array"),
            Expr::Range(node) => self.all(node.start.iter().chain(node.end.iter()).map(AsRef::as_ref), "a range"),
            Expr::Struct(node) => {
                let mut fields = Vec::new();
                for field in &node.fields {
                    if self.kept(&field.attrs) {
                        fields.push(&field.expr);
                    }
                }
                self.all(fields.into_iter().chain(node.rest.as_deref()), "a struct")
            }
            Expr::Return(node) => self.all(node.expr.as_deref(), "a return"),
            Expr::Break(node) => self.all(node.expr.as_deref(), "a break"),
            Expr::Yield(node) => self.all(node.expr.as_deref(), "a yield"),
            Expr::RawAddr(node) => self.all([&*node.expr], "a raw pointer"),
            Expr::Lit(syn::ExprLit { lit: syn::Lit::Str(text), .. }) => Val { literal: Some(text.value()), ..Val::default() },
            Expr::Lit(_) | Expr::Continue(_) | Expr::Infer(_) => Val::default(),
            Expr::Verbatim(tokens) => self.tokens(tokens.clone()),
            other => {
                self.refuse(&format!("an expression this does not read, `{}`", text_of(other)));
                Val::default()
            }
        }
    }

    /// A path: a name bound here, or something of the crate (a constant's string, a function).
    fn path(&mut self, path: &syn::Path) -> Val {
        if let Some(binding) = path.get_ident().and_then(|ident| self.lookup(&ident.to_string())) {
            return Val { kind: binding.kind.clone(), origin: binding.origin.clone(), literal: binding.literal.clone(), path: None };
        }
        let literal = self.krate.const_text(&self.function.module, self.function.owner.as_deref(), path);
        Val { literal, path: Some(path.clone()), ..Val::default() }
    }

    fn matched(&mut self, node: &syn::ExprMatch) -> Val {
        let scrutinee = self.expr(&node.expr);
        let mut out = Val::default();
        for arm in &node.arms {
            if !self.kept(&arm.attrs) {
                continue;
            }
            let value = self.scoped(|eval| {
                eval.bind(&arm.pat, scrutinee.clone());
                if let Some((_, guard)) = &arm.guard {
                    eval.expr(guard);
                }
                eval.expr(&arm.body)
            });
            out = Val::either(out, &value);
        }
        out
    }

    /// A closure, read where it is written with its arguments bound to what the call it is handed to
    /// feeds it (`context`): as written, into this reading, and once with the session on each
    /// argument, kept for whichever call hands it the session.
    fn closure(&mut self, node: &syn::ExprClosure, context: &Origin) -> Val {
        let at = self.closures.len();
        self.closures.push(Vec::new());
        let slots: Vec<Reading> = (0..node.inputs.len())
            .map(|slot| {
                let written = node.inputs.iter().nth(slot).and_then(written_type);
                let place = (&self.function.generics, self.function.owner.as_deref());
                if written.is_some_and(|ty| self.inert(self.krate.landing(&ty, place, &self.session.owner))) {
                    return Reading::default();
                }
                let outer = std::mem::take(&mut self.reading);
                let value = self.closure_body(node, context, Some(slot));
                if value.session() {
                    self.refuse("the session handed back by a closure");
                }
                std::mem::replace(&mut self.reading, outer)
            })
            .collect();
        if let Some(closure) = self.closures.get_mut(at) {
            *closure = slots;
        }
        let value = self.closure_body(node, context, None);
        let value = self.plain(value, "a closure's result");
        Val { kind: Kind::Closure(at), ..value }
    }

    fn closure_body(&mut self, node: &syn::ExprClosure, context: &Origin, session: Option<usize>) -> Val {
        self.inside += 1;
        let value = self.scoped(|eval| {
            for (at, input) in node.inputs.iter().enumerate() {
                let value = if session == Some(at) { Val { kind: Kind::Session, ..Val::default() } } else { Val::of(context.clone()) };
                eval.bind(input, value);
            }
            eval.expr(&node.body)
        });
        self.inside -= 1;
        value
    }

    /// A call's arguments: closures last, each fed what the call's other values came from.
    fn arguments(&mut self, args: &Punctuated<Expr, Token![,]>, mut context: Origin) -> Vec<Val> {
        let values: Vec<Option<Val>> = args.iter().map(|arg| (!matches!(peel(arg), Expr::Closure(_))).then(|| self.expr(arg))).collect();
        values.iter().flatten().for_each(|value| context.join(&value.origin));
        args.iter()
            .zip(values)
            .map(|(arg, value)| match (value, peel(arg)) {
                (Some(value), _) => value,
                (None, Expr::Closure(closure)) => self.closure(closure, &context),
                (None, other) => self.expr(other),
            })
            .collect()
    }

    fn arg(&self, value: &Val) -> Arg {
        let shape = match (&value.kind, &value.path) {
            (Kind::Closure(closure), _) => ArgValue::Closure(*closure),
            (Kind::Param(param), _) => ArgValue::Param(*param),
            (_, Some(path)) => match self.krate.call_targets(&self.function.module, self.function.owner.as_deref(), path) {
                found if found.is_empty() => ArgValue::Other,
                found => ArgValue::Functions(found),
            },
            _ => ArgValue::Other,
        };
        Arg { literal: value.literal.clone(), origin: value.origin.clone(), value: shape }
    }

    /// The session handed to `to` at argument `place`, but for a callee whose signature takes it where
    /// it can do nothing.
    fn hand(&mut self, to: Vec<Callee>, place: usize, args: &[Val]) {
        let to: Vec<Callee> = to
            .into_iter()
            .filter(|callee| match callee {
                Callee::Item(at) => !self.krate.functions.get(*at).is_some_and(|function| self.lands_inert(function, place)),
                Callee::Closure(_) => true,
            })
            .collect();
        if to.is_empty() {
            return;
        }
        let args = args.iter().map(|value| self.arg(value)).collect();
        self.reading.hands.push(Hand { to, place, args });
    }

    /// A command run on the session: by a written id, or by one that came from data.
    fn dispatch(&mut self, id: Option<&Val>) {
        match id {
            Some(Val { literal: Some(id), .. }) => {
                self.reading.runs.insert(id.clone());
            }
            Some(value) if value.origin.unread => self.refuse("a command run by an id read out of tokens this cannot read"),
            Some(value) => self.reading.dispatches.push(value.origin.clone()),
            None => self.refuse("a command run with no id"),
        }
    }

    fn method_call(&mut self, node: &syn::ExprMethodCall) -> Val {
        let receiver = self.expr(&node.receiver);
        let args = self.arguments(&node.args, receiver.origin.clone());
        let method = node.method.to_string();
        let mut origin = receiver.origin.clone();
        args.iter().for_each(|arg| origin.join(&arg.origin));
        let all: Vec<Val> = [receiver.clone()].into_iter().chain(args.iter().cloned()).collect();
        if receiver.session() {
            let targets = self.krate.methods_of(&self.session.owner, &method);
            origin.calls.extend(targets.iter().copied());
            if targets.iter().any(|target| self.session.dispatch.contains(target)) {
                self.dispatch(args.first());
            } else if !targets.is_empty() {
                self.hand(targets.into_iter().map(Callee::Item).collect(), 0, &all);
            }
        }
        for (at, _) in args.iter().enumerate().filter(|(_, arg)| arg.session()) {
            let targets = self.krate.methods_named(&method);
            if targets.is_empty() {
                self.refuse(&format!("the session handed to `.{method}(..)`, a method this crate does not define"));
            } else {
                self.hand(targets.into_iter().map(Callee::Item).collect(), at + 1, &all);
            }
        }
        // What the session holds, and a spec, stay what they are through the methods that unwrap them
        // (`.ok_or_else(..)`, `.take()`).
        let kind = match receiver.kind {
            kept @ (Kind::Held | Kind::Spec(_)) => kept,
            _ => Kind::Data,
        };
        Val { kind, ..Val::of(origin) }
    }

    fn call(&mut self, node: &syn::ExprCall) -> Val {
        let args = self.arguments(&node.args, Origin::default());
        let mut origin = Origin::default();
        args.iter().for_each(|arg| origin.join(&arg.origin));
        let mut called = Origin::default();
        let target = match peel(&node.func) {
            Expr::Path(path) => match path.path.get_ident().and_then(|ident| self.lookup(&ident.to_string())).cloned() {
                Some(binding) => {
                    called = binding.origin.clone();
                    Target::of(&binding.kind)
                }
                None => Target::Items(self.krate.call_targets(&self.function.module, self.function.owner.as_deref(), &path.path)),
            },
            other => {
                let value = self.expr(other);
                called = value.origin.clone();
                Target::of(&value.kind)
            }
        };
        origin.join(&called);
        // What a call makes of what the session holds, the session still holds (`lock(&t.result)`).
        let mut kind = if args.iter().any(|arg| arg.kind == Kind::Held) { Kind::Held } else { Kind::Data };
        if let Target::Items(items) = &target {
            origin.calls.extend(items.iter().copied());
            // A function that hands out a spec looks it up by the id it is given.
            if items.iter().any(|item| self.krate.functions.get(*item).is_some_and(|function| function.returns_spec)) {
                kind = Kind::Spec(args.first().and_then(|arg| arg.literal.clone()));
            }
        }
        let carried: Vec<usize> = args.iter().enumerate().filter(|(_, arg)| arg.session()).map(|(at, _)| at).collect();
        if carried.is_empty() {
            return Val { kind, ..Val::of(origin) };
        }
        match target {
            Target::Items(items) if items.iter().any(|item| self.session.dispatch.contains(item)) => self.dispatch(args.get(1)),
            Target::Items(items) if !items.is_empty() => {
                for at in carried {
                    self.hand(items.iter().copied().map(Callee::Item).collect(), at, &args);
                }
            }
            Target::Closure(closure) => {
                for at in carried {
                    self.hand(vec![Callee::Closure(closure)], at, &args);
                }
            }
            Target::Param(param) => self.reading.param_calls.extend(carried.into_iter().map(|at| (param, at))),
            // Work handed in before: the module's doc says why it leaves the command unmarked.
            Target::Hook => {}
            // A spec's own handler run with the session is a run of its command.
            Target::Handler(id) => self.dispatch(Some(&Val { literal: id, ..Val::of(called) })),
            Target::Value => {
                // A function a struct's field holds takes what its type writes.
                let field = match peel(&node.func) {
                    Expr::Field(syn::ExprField { member: syn::Member::Named(name), .. }) => Some(name.to_string()),
                    _ => None,
                };
                let inert = field.is_some_and(|field| {
                    carried.iter().all(|slot| {
                        let landings = self.krate.field_landings(&field, *slot, &self.session.owner);
                        !landings.is_empty() && landings.iter().all(|landing| self.inert(*landing))
                    })
                });
                if !inert {
                    self.refuse(&format!("the session handed to `{}`, a function value this cannot name", text_of(&node.func)));
                }
            }
            Target::Items(_) => self.refuse(&format!("the session handed to `{}`, which this crate does not define", text_of(&node.func))),
        }
        Val { kind, ..Val::of(origin) }
    }

    /// A macro's tokens: read as the expressions they spell where they spell some (a format string's
    /// own names among them), else piece by piece.
    fn mac(&mut self, mac: &syn::Macro) -> Val {
        if mac.path.is_ident("cfg") {
            return Val::default();
        }
        let Ok(parts) = mac.parse_body_with(Punctuated::<Expr, Token![,]>::parse_terminated) else { return self.tokens(mac.tokens.clone()) };
        let formats = matches!(parts.first(), Some(Expr::Lit(syn::ExprLit { lit: syn::Lit::Str(_), .. })));
        let mut origin = Origin::default();
        for part in &parts {
            let value = self.expr(part);
            // A formatting macro only borrows what it prints; any other keeps what it is handed.
            let value = if formats { Val::of(value.origin) } else { self.plain(value, &format!("the tokens of `{}!`", text_of(&mac.path))) };
            origin.join(&value.origin);
        }
        if let Some(Expr::Lit(syn::ExprLit { lit: syn::Lit::Str(format), .. })) = parts.first() {
            for name in captures(&format.value()) {
                if let Some(binding) = self.lookup(&name) {
                    origin.join(&binding.origin.clone());
                }
            }
        }
        Val::of(origin)
    }

    /// Tokens that are no list of expressions: each comma- or semicolon-separated piece read as an
    /// expression where it is one (after a `"key":` as JSON-shaped macros write), and otherwise
    /// scanned.
    fn tokens(&mut self, tokens: TokenStream) -> Val {
        let trees: Vec<TokenTree> = tokens.into_iter().collect();
        let mut origin = Origin::default();
        for body in pieces(&trees) {
            match syn::parse2::<Expr>(body.iter().cloned().collect()) {
                Ok(expr) => {
                    let value = self.expr(&expr);
                    origin.join(&self.plain(value, "a macro's tokens").origin);
                }
                Err(_) => origin.join(&self.scan(body)),
            }
        }
        Val::of(origin)
    }

    /// Tokens no expression reading takes: each group read on its own, the session met only as the
    /// receiver of a field or a method (read as the expression it is), any other name's origin kept.
    fn scan(&mut self, trees: &[TokenTree]) -> Origin {
        let mut origin = Origin { unread: true, ..Origin::default() };
        let mut rest = trees;
        while let [first, tail @ ..] = rest {
            let here = rest;
            rest = tail;
            match (first, tail) {
                (TokenTree::Group(group), _) => origin.join(&self.tokens(group.stream()).origin),
                (TokenTree::Ident(name), [TokenTree::Punct(dot), TokenTree::Ident(_), after @ ..])
                    if dot.as_char() == '.' && self.is_session(&name.to_string()) =>
                {
                    let taken = if matches!(after.first(), Some(TokenTree::Group(args)) if args.delimiter() == Delimiter::Parenthesis) { 4 } else { 3 };
                    let (read, after) = here.split_at_checked(taken).unwrap_or((here, &[]));
                    match syn::parse2::<Expr>(read.iter().cloned().collect()) {
                        Ok(expr) => origin.join(&self.expr(&expr).origin),
                        Err(_) => self.refuse(&format!("the session in tokens this cannot read: `{}`", read.iter().cloned().collect::<TokenStream>())),
                    }
                    rest = after;
                }
                (TokenTree::Ident(name), _) if self.is_session(&name.to_string()) => self.refuse(&format!("the session in tokens this cannot read: `{name}`")),
                (TokenTree::Ident(name), _) => {
                    if let Some(binding) = self.lookup(&name.to_string()) {
                        origin.join(&binding.origin.clone());
                    }
                }
                _ => {}
            }
        }
        origin
    }
}
