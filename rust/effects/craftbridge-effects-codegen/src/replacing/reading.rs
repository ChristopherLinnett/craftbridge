//! One reading of one function, for one argument the caller's session lands on: what the body does
//! with that session, and where every value it hands on came from.
//!
//! Names are scoped as Rust scopes them (a block, a `let`, a `for`, an `if let`, a match arm and a
//! closure's parameters each bind their own), so a name is the session only where it holds that very
//! value. The session is read only in the positions this understands: the receiver of a method, an
//! argument of a call, the value a name is bound or assigned, the base of a field read. Anywhere else
//! it goes (a tuple, a struct, a return, a callee outside the crate, the tokens of a macro, which this
//! does not expand) is a refusal naming the shape, never a silent answer.
//!
//! A closure is read where it is written, with the names it captures in scope: once as written, and
//! once for each of its arguments with the session landing there, so whichever call hands it the
//! session finds what it does in its writer's own terms. What it does belongs to the closure value,
//! wherever that value goes (a name, a block, a branch, a match arm): it counts only where the value
//! is called, or handed to a call that calls it — a function of the crate whose body calls that
//! argument, or a library adaptor [`CALLS_ITS_CLOSURE`] names. A closure that acts on the session and
//! goes anywhere else (another call, a return, a struct, a pattern that takes it apart) is refused. A
//! call of a value that may be a closure or any other value runs the closure and is refused for the
//! rest. A `return` in a closure hands back the closure's result. Its parameters hold the
//! items of what the library adaptor [`HANDS_ITS_ITEMS`] names is called on, and nothing this can name
//! anywhere else.
//!
//! Code Rust may run more than once is read until the names bound outside it stop changing: a loop's
//! condition and body, and a closure handed to a call, which may call it any number of times. A loop
//! whose run may end in `break` or `return` is refused where a later run, read with what that way out
//! assigned as well, does more than its first. Code that may run later or never — a closure no call is
//! handed where it is written, an async block — changes no name outside it: such an assignment is
//! refused, as is one in a `move` closure, which assigns its own copy.
//!
//! A value carries only what it can yield as a command's id: an id written, an argument of the
//! function read, an entry the runner of the tutorial lists takes from them by data, or what a shape
//! this does not read made, named so that a dispatch of it is refused. A call of the crate's functions
//! hands back what [`Session::returns`] says each returns, its arguments standing in for the callee's;
//! a call outside the crate, a struct, a tuple, an array and `json!` may hand back what they are given.
//! A method of any value but the session is read as one outside the crate, unless a method of the
//! crate of that name may make an id of its own: then what it makes is unresolved.
//!
//! A function value the session holds, in its own fields or kept through the methods
//! [`KEEPS_THE_VALUE`] names and the engine's task-result wrapper, runs work handed in before: a script
//! hook the embedding app installs runs the script its caller handed in, and a task's stored work is
//! what an earlier command left for the session to apply. Neither is this command's own run, so
//! neither marks it, by the rule that leaves a runner of the caller's ids unmarked, and neither is
//! followed. A field the function itself assigns holds what it put there, which is no such work. A
//! spec's own handler, the `run` field of the spec the engine's lookup hands out for a
//! written id, runs that command; for an id from data, it is a runner. A function a struct's field
//! holds is no hand where the field's written type cannot take the session mutably. Any other function
//! value called with the session is refused, naming it.

use super::HANDLER_FIELD;
use super::index::{Crate, Function, Gate, Landing, Stored, expr_attrs, gate_of, text_of, written_type};
use proc_macro2::{TokenStream, TokenTree};
use std::collections::{BTreeMap, BTreeSet};
use syn::punctuated::Punctuated;
use syn::visit::Visit;
use syn::{Expr, Pat, Token};

/// The selections an entry of the tutorial lists keeps its origin through: the exact ones `learn.step`
/// makes at the pin, named there with the pin's code, and nothing else, so any other selection is refused
/// by name where it is met rather than read as any entry of the lists. At the pin, `home/learn.rs:306`
/// takes the tutorial the caller names, `tutorials().into_iter().find(|t| t.id == id)`; `home/learn.rs:423`
/// takes the step the session is at and runs what that step shows, `t.steps.get(i).ok_or_else(|| ..)?`
/// above the `for (c, params) in &st.show` that follows, a `for` loop over the entries, which keeps what
/// it is given. Each keeps the entry because it may take *any* of them: the lists iterated; one taken by a
/// predicate over them; one taken by an index the session hands back — at the pin `i` is the step the
/// session is at, which `learn_current` (`home/learn.rs:348-350`) hands back from the session's own
/// progress and the caller moves, while an index the code writes or works out, from that one too, picks
/// one entry, and which command that one runs is the question this is being asked; and the error of what
/// such a selection did not find.
fn keeps_the_entry(method: &str, args: &[Val]) -> bool {
    match method {
        "into_iter" => args.is_empty(),
        "find" | "ok_or_else" => args.len() == 1,
        "get" => args.len() == 1 && args.first().is_some_and(|index| index.held),
        _ => false,
    }
}

/// The methods what the session holds, and a spec, keep their kind through: the ones the pin calls on
/// them, each of which hands back the value it is called on or an element of it, never one from
/// elsewhere — `.ok_or_else(..)` (`cmd/file_more.rs:630`, `scriptui.rs:749`, `cmd/nav_more.rs:95`,
/// `cmd/query.rs:173`), `.take()` (`background/jobs.rs:162`) and `.remove(..)` (`background/jobs.rs:158`).
/// Any other method may hand back another function or spec (`.unwrap_or(other)`), so what it makes is
/// plain data, and a call of that with the session is refused where it is made.
const KEEPS_THE_VALUE: [&str; 3] = ["ok_or_else", "take", "remove"];

/// The library adaptor through whose closure the pin carries the items of what it is called on into an
/// id: `.map(|l| ..)` over a script's lines (`cmd/file_more.rs:552`), which calls its closure with each
/// item. Any other call hands a closure what it chooses (`.fold(init, ..)` hands it `init`), so a
/// command run by an id from that closure's argument is refused.
const HANDS_ITS_ITEMS: [&str; 1] = ["map"];

/// The library adaptors the pin hands a closure that acts on the session, each of which calls it before
/// it returns: `.fold(..)` over the jobs a cancel stops (`background/jobs.rs:295`) and `.and_then(..)` on
/// a script window's result (`cmd/scripts.rs:407`). A closure that acts handed to any other call outside
/// the crate is refused: whether that call ever runs it is the call's own.
const CALLS_ITS_CLOSURE: [&str; 2] = ["and_then", "fold"];

/// Where a value came from, as an id a command may be run by: the arguments of the function read it
/// may be, the ids written in the code it may be, whether it may be an entry the runner of the
/// tutorial lists takes from them, and each shape this does not read that may have made it.
#[derive(Clone, Default, PartialEq)]
pub(super) struct Origin {
    pub(super) params: BTreeSet<usize>,
    pub(super) written: BTreeSet<String>,
    pub(super) listed: bool,
    pub(super) unresolved: BTreeSet<String>,
}

impl Origin {
    pub(super) fn join(&mut self, other: &Origin) {
        self.params.extend(other.params.iter().copied());
        self.written.extend(other.written.iter().cloned());
        self.listed |= other.listed;
        self.unresolved.extend(other.unresolved.iter().cloned());
    }

    /// Made by `shape`, which this does not read.
    fn made(shape: String) -> Origin {
        Origin { unresolved: [shape].into(), ..Origin::default() }
    }
}

/// A function the session is handed to: one of the crate's, or a closure this reading met.
#[derive(Clone, Copy)]
pub(super) enum Callee {
    Item(usize),
    Closure(usize),
    /// One of the crate's whose signature takes the session shared, among others of the same name: a
    /// definition that may be the one called and cannot replace the session, so it answers unread.
    Inert,
}

/// What an argument handed beside the session is, for a callee that calls it or dispatches it.
#[derive(Clone)]
pub(super) enum ArgValue {
    Closures(BTreeSet<usize>),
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
    /// Where what the function returns came from, a written id it returns among the ids written.
    pub(super) returned: Origin,
}

impl Reading {
    /// Whether what this reads acts on the session at all.
    fn acts(&self) -> bool {
        !(self.runs.is_empty() && self.dispatches.is_empty() && self.hands.is_empty() && self.param_calls.is_empty() && self.refusals.is_empty())
    }

    /// Whether this reading, read on from `before`, runs, dispatches, calls back, hands on or returns
    /// anything `before` did not.
    fn adds_to(&self, before: &Reading) -> bool {
        let handed = |reading: &Reading| -> Vec<(Option<String>, Origin)> {
            reading.hands.iter().flat_map(|hand| &hand.args).map(|arg| (arg.literal.clone(), arg.origin.clone())).collect()
        };
        let earlier = handed(before);
        !self.runs.is_subset(&before.runs)
            || !self.param_calls.is_subset(&before.param_calls)
            || self.returned != before.returned
            || self.dispatches.iter().any(|origin| !before.dispatches.contains(origin))
            || handed(self).iter().any(|arg| !earlier.contains(arg))
    }
}

/// The session's own type and every name the crate's `use`s give it, the methods that run a command on
/// it, the engine's lookup of a command's spec by its id, its reader of the tutorial lists and its
/// task-result wrapper, every registered command's id, whether the replacement and those methods all
/// take `&mut self`, so that a shared reference to the session reaches none of them, and what each
/// function of the crate returns, by its number.
pub(super) struct Session {
    pub(super) owner: String,
    pub(super) names: BTreeSet<String>,
    pub(super) dispatch: BTreeSet<usize>,
    pub(super) lookup: Option<usize>,
    pub(super) reader: Option<usize>,
    pub(super) wrapper: Option<usize>,
    pub(super) registered: BTreeSet<String>,
    pub(super) shared_inert: bool,
    pub(super) returns: Vec<Origin>,
}

/// What a value is, where that matters to the question about the session.
#[derive(Clone, Default, PartialEq)]
enum Kind {
    #[default]
    Data,
    /// The value of an expression that never finishes (a `return`, a `break`), which no branch yields.
    Never,
    /// The caller's own session.
    Session,
    /// One of the closures this reading met, by their numbers, as branches leave it.
    Closures(BTreeSet<usize>),
    /// Those closures and, maybe, a callable this cannot name: a value that may be one of these closures
    /// and may be any other value a branch yields. A call of it runs one or the other, and what the one
    /// this cannot name runs is no proof, so such a call is refused where it is made rather than answered
    /// with the closures alone.
    ClosuresOrFn(BTreeSet<usize>),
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

/// One expression's value as this reads it, and what a name is bound to, with whether it is one the
/// session hands back: what a call handed the session returns, as the pin's runner takes the step the
/// session is at (`home/learn.rs:414`, `s.learn_current().ok_or_else(..)?`), kept only through the forms
/// that hand back that very value — a name, a pattern, `?`, a borrow, a branch and the methods
/// [`KEEPS_THE_VALUE`] names. Any other form (a method, an operator, a cast, a call) works out another
/// value, maybe a fixed one, so what it makes is not.
#[derive(Clone, Default)]
struct Val {
    kind: Kind,
    origin: Origin,
    held: bool,
    literal: Option<String>,
    path: Option<syn::Path>,
}

/// Two values are the same where a name may hold them: a name never keeps the path it was read through
/// (`bind`, `assign` and `either` drop it), so the path weighs nothing in comparing what names hold.
impl PartialEq for Val {
    fn eq(&self, other: &Val) -> bool {
        (&self.kind, &self.origin, self.held, &self.literal) == (&other.kind, &other.origin, other.held, &other.literal)
    }
}

impl Val {
    fn of(origin: Origin) -> Val {
        Val { origin, ..Val::default() }
    }

    fn session(&self) -> bool {
        self.kind == Kind::Session
    }

    /// Where a value made of this one came from: the id it spells is among the ids written, since what
    /// is made of it may be that id.
    fn carried(&self) -> Origin {
        let mut origin = self.origin.clone();
        origin.written.extend(self.literal.clone());
        origin
    }

    /// One of two values, as a branch leaves it: whether either may be the session, the closures either
    /// may be, whether either is one the session hands back, and what both came from. An id written on
    /// one branch stays among the ids it may be; a branch that never finishes yields nothing.
    fn either(left: Val, right: &Val) -> Val {
        match (&left.kind, &right.kind) {
            (Kind::Never, _) => return right.clone(),
            (_, Kind::Never) => return left,
            _ => {}
        }
        let mut origin = left.origin;
        origin.join(&right.origin);
        let kind = match (left.kind, &right.kind) {
            (Kind::Session, _) | (_, Kind::Session) => Kind::Session,
            (mine, theirs) => Kind::joined(&mine, theirs),
        };
        let literal = if left.literal == right.literal {
            left.literal
        } else {
            origin.written.extend(left.literal.into_iter().chain(right.literal.clone()));
            None
        };
        Val { kind, held: left.held || right.held, literal, ..Val::of(origin) }
    }
}

impl Kind {
    /// What the join of two values may be called as: the closures either may be, and, unless both are
    /// only closures, a callable this cannot name besides them, since any other value — a function a
    /// path names, a call's result, an argument, plain data — may be a function. A join with no closure
    /// is plain data, whose call with the session is refused, so either order of the same values gives
    /// the same answer.
    fn joined(left: &Kind, right: &Kind) -> Kind {
        let closures: BTreeSet<usize> = left.closures().into_iter().chain(right.closures()).flatten().copied().collect();
        if closures.is_empty() {
            Kind::Data
        } else if matches!((left, right), (Kind::Closures(_), Kind::Closures(_))) {
            Kind::Closures(closures)
        } else {
            Kind::ClosuresOrFn(closures)
        }
    }

    /// The closures this value may be, however it may be called.
    fn closures(&self) -> Option<&BTreeSet<usize>> {
        match self {
            Kind::Closures(closures) | Kind::ClosuresOrFn(closures) => Some(closures),
            _ => None,
        }
    }
}

/// What a call calls.
enum Target {
    Items(Vec<usize>),
    /// A path naming a function of the crate this cannot place, and why.
    Unplaced(String),
    Closures(BTreeSet<usize>),
    /// One of these closures, or a callable this cannot name: a call of it is refused.
    ClosuresOrFn(BTreeSet<usize>),
    Param(usize),
    Hook,
    Handler(Option<String>),
    Value,
}

impl Target {
    fn of(kind: &Kind) -> Target {
        match kind {
            Kind::Closures(closures) => Target::Closures(closures.clone()),
            Kind::ClosuresOrFn(closures) => Target::ClosuresOrFn(closures.clone()),
            Kind::Param(param) => Target::Param(*param),
            Kind::Held => Target::Hook,
            Kind::Handler(id) => Target::Handler(id.clone()),
            Kind::Data | Kind::Never | Kind::Session | Kind::Spec(_) => Target::Value,
        }
    }
}

/// Read `function` with the caller's session on its argument `slot`. Code under a gate this cannot
/// evaluate is refused and left unread: what it does would be no proof.
pub(super) fn read(krate: &Crate, session: &Session, function: &Function, slot: usize) -> Reading {
    let mut eval = Eval {
        krate,
        session,
        function,
        scopes: vec![BTreeMap::new()],
        assigned: assigned_fields(&function.body),
        reading: Reading::default(),
        closures: Vec::new(),
        captured: Vec::new(),
        frames: Vec::new(),
        closure_returns: None,
    };
    if let Some(gate) = &function.gate {
        eval.refuse(&format!("code under `{gate}`, which this cannot evaluate"));
        return eval.reading;
    }
    for (at, name) in function.args.iter().enumerate().filter(|(_, name)| !name.is_empty()) {
        // The session's own data is no caller's: an id read off it is the session's, not handed in.
        let binding = if at == slot {
            Val { kind: Kind::Session, ..Val::default() }
        } else {
            Val { kind: Kind::Param(at), ..Val::of(Origin { params: [at].into(), ..Origin::default() }) }
        };
        eval.bind_name(name, binding);
    }
    let value = match &function.body {
        Stored::Block(block) => eval.block(block),
        Stored::Expr(expr) => eval.expr(expr),
    };
    eval.returns(value);
    eval.reading.closures = eval.closures;
    eval.reading
}

struct Eval<'a> {
    krate: &'a Crate,
    session: &'a Session,
    function: &'a Function,
    scopes: Vec<BTreeMap<String, Val>>,
    /// The fields the function assigns, by name: what it reads back from one is what it put there.
    assigned: BTreeSet<String>,
    reading: Reading,
    /// Every closure met, nested ones included, numbered as hands name them.
    closures: Vec<Vec<Reading>>,
    /// What each closure met does as written, merged where it is called.
    captured: Vec<Reading>,
    /// The code read sits in these, innermost last, each with the number of scopes outside it.
    frames: Vec<(usize, Frame)>,
    /// Inside a closure or an async block, where a `return` there hands back what it is given.
    closure_returns: Option<Origin>,
}

/// How code nested in a function runs, or what it captures, for an assignment from it to a name bound
/// outside it.
#[derive(Clone, Copy, PartialEq)]
enum Frame {
    /// A loop's condition and body, or a closure handed to a call: run there, any number of times.
    Repeated,
    /// A closure no call is handed where it is written, or an async block: run later, or never.
    Deferred,
    /// A `move` closure, which assigns to its own copy of a name it captures, never to the name.
    Moved,
}

/// The runs code that may run again is read for before the names bound outside it must have settled. A
/// run that changes them only joins more into them, so they settle; a longer chain of names each
/// taking the next one's value is refused rather than read on.
const RUNS: usize = 16;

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

/// Whether a loop's body may end a run part-way: a `return`, a `break` of this loop, a `break` with a
/// label, which may leave it wherever the label stands, or a `continue` of another loop's label, outside
/// the closures, async blocks and items the body holds, which run apart. A `break` with no label in a
/// loop nested in the body ends that loop's run, not this one's.
fn ends_part_way(body: &syn::Block, label: Option<&syn::Label>) -> bool {
    struct Exits<'l> {
        label: Option<&'l syn::Lifetime>,
        nested: usize,
        found: bool,
    }
    impl Exits<'_> {
        fn nested(&mut self, walk: impl FnOnce(&mut Self)) {
            self.nested += 1;
            walk(self);
            self.nested -= 1;
        }
    }
    impl<'ast> Visit<'ast> for Exits<'_> {
        fn visit_expr_return(&mut self, _: &'ast syn::ExprReturn) {
            self.found = true;
        }

        fn visit_expr_break(&mut self, node: &'ast syn::ExprBreak) {
            self.found |= node.label.is_some() || self.nested == 0;
            syn::visit::visit_expr_break(self, node);
        }

        fn visit_expr_continue(&mut self, node: &'ast syn::ExprContinue) {
            self.found |= node.label.as_ref().is_some_and(|label| Some(label) != self.label);
        }

        fn visit_expr_for_loop(&mut self, node: &'ast syn::ExprForLoop) {
            self.nested(|exits| syn::visit::visit_expr_for_loop(exits, node));
        }

        fn visit_expr_while(&mut self, node: &'ast syn::ExprWhile) {
            self.nested(|exits| syn::visit::visit_expr_while(exits, node));
        }

        fn visit_expr_loop(&mut self, node: &'ast syn::ExprLoop) {
            self.nested(|exits| syn::visit::visit_expr_loop(exits, node));
        }

        fn visit_expr_closure(&mut self, _: &'ast syn::ExprClosure) {}

        fn visit_expr_async(&mut self, _: &'ast syn::ExprAsync) {}

        fn visit_item(&mut self, _: &'ast syn::Item) {}
    }
    let mut exits = Exits { label: label.map(|label| &label.name), nested: 0, found: false };
    exits.visit_block(body);
    exits.found
}

/// The fields a body assigns, each by the member its assignment's place names (`s.hook = ..`,
/// `s.hooks[0] = ..`, `*s.hook.get_mut() = ..`), its closures' assignments among them but not those of
/// the items it holds, which are functions of their own.
fn assigned_fields(body: &Stored) -> BTreeSet<String> {
    struct Assigned(BTreeSet<String>);
    impl<'ast> Visit<'ast> for Assigned {
        fn visit_expr_assign(&mut self, node: &'ast syn::ExprAssign) {
            let mut place = &*node.left;
            while let Expr::Index(syn::ExprIndex { expr: inner, .. })
            | Expr::Unary(syn::ExprUnary { expr: inner, .. })
            | Expr::Paren(syn::ExprParen { expr: inner, .. })
            | Expr::MethodCall(syn::ExprMethodCall { receiver: inner, .. }) = place
            {
                place = inner;
            }
            if let Expr::Field(field) = place {
                self.0.insert(text_of(&field.member));
            }
            syn::visit::visit_expr_assign(self, node);
        }

        fn visit_item(&mut self, _: &'ast syn::Item) {}
    }
    let mut found = Assigned(BTreeSet::new());
    body.visit(&mut found);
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

/// What a closure's argument holds where the call that runs it decides what to hand it: nothing this
/// can name, so a command run by an id from it is refused.
fn unnamed() -> Origin {
    Origin::made("a closure's argument, which the call that runs it hands over".to_string())
}

/// An expression through its parentheses and borrows: a closure borrowed for a call (`&mut |x| ..`) is
/// still the closure that call is handed.
fn peel(expr: &Expr) -> &Expr {
    match expr {
        Expr::Paren(inner) => peel(&inner.expr),
        Expr::Group(inner) => peel(&inner.expr),
        Expr::Reference(inner) => peel(&inner.expr),
        other => other,
    }
}

/// The text a format string writes outside its braces, piece by piece: every string it makes holds
/// each piece.
fn format_text(format: &str) -> Vec<String> {
    let mut found = vec![String::new()];
    let mut chars = format.chars().peekable();
    while let Some(next) = chars.next() {
        let text = match next {
            '{' if chars.next_if_eq(&'{').is_none() => {
                while chars.next_if(|inside| *inside != '}').is_some() {}
                chars.next();
                found.push(String::new());
                continue;
            }
            '}' => chars.next_if_eq(&'}').unwrap_or(next),
            other => other,
        };
        found.last_mut().into_iter().for_each(|last| last.push(text));
    }
    found
}

impl Eval<'_> {
    /// Whether the session landing so can do nothing that replaces it or runs a command on it.
    fn inert(&self, landing: Landing) -> bool {
        landing == Landing::Never || (landing == Landing::Shared && self.session.shared_inert)
    }

    /// How the session lands on argument `place` of `function`, by the type its signature writes.
    fn landing_on(&self, function: &Function, place: usize) -> Option<Landing> {
        let written = function.types.get(place).cloned().flatten()?;
        Some(self.krate.landing(&written, (&function.generics, function.owner.as_deref()), &self.session.names))
    }

    fn refuse(&mut self, shape: &str) {
        let place = if self.closure_returns.is_some() { format!("a closure in {}", self.function.named()) } else { self.function.named() };
        self.reading.refusals.push(format!("{shape}, in {place}"));
    }

    fn lookup(&self, name: &str) -> Option<&Val> {
        self.scopes.iter().rev().find_map(|scope| scope.get(name))
    }

    fn is_session(&self, name: &str) -> bool {
        self.lookup(name).is_some_and(|binding| binding.kind == Kind::Session)
    }

    fn bind_name(&mut self, name: &str, binding: Val) {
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

    /// Read `walk`, code nested in `frame`, as often as it may run: until the names bound outside it
    /// hold whatever any run may leave them. An assignment from inside joins what it assigns with what
    /// the name held, so they only grow, and a run that changes none ends the reading; deferred code
    /// changes none, so it is read once.
    fn repeated<T>(&mut self, frame: Frame, mut walk: impl FnMut(&mut Self) -> T) -> T {
        self.frames.push((self.scopes.len(), frame));
        let mut before = self.scopes.clone();
        let mut out = walk(self);
        for run in 1.. {
            if self.scopes == before {
                break;
            }
            if run == RUNS {
                self.refuse(&format!("a loop or a closure a call runs, whose names still change after {RUNS} runs"));
                break;
            }
            before = self.scopes.clone();
            out = walk(self);
        }
        self.frames.pop();
        out
    }

    /// A loop, read through every run it may make. A run may end part-way, by a `break` or a `return`,
    /// and what it assigned on that way out reaches no next run, while each run after the first read here
    /// takes in whatever the one before left on every way; this cannot keep the two apart, so a loop whose
    /// body may end part-way is refused where a later run leaves, runs, hands on or returns anything the
    /// first did not. What those later runs read is then no proof of anything, so only the first run's
    /// reading stands beside the refusal, and the code after the loop reads the names as it left them.
    fn looped(&mut self, (body, label): (&syn::Block, Option<&syn::Label>), mut walk: impl FnMut(&mut Self) -> Val) -> Val {
        let part_way = ends_part_way(body, label);
        let mut first = None;
        self.repeated(Frame::Repeated, |eval| {
            walk(eval);
            if part_way && first.is_none() {
                first = Some((eval.scopes.clone(), eval.closure_returns.clone(), eval.reading.clone()));
            }
        });
        if let Some((scopes, returns, reading)) = first
            && (self.scopes != scopes || self.closure_returns != returns || self.reading.adds_to(&reading))
        {
            (self.scopes, self.closure_returns, self.reading) = (scopes, returns, reading);
            self.refuse("a loop whose later run, fed what a run that ended in `break` or `return` assigned, does what its first did not");
        }
        Val::default()
    }

    /// Read `walk` as a body of its own, a closure's or an async block's: what it does goes to a reading
    /// of its own, and a `return` in it hands back the body's result, not its writer's.
    fn apart(&mut self, walk: impl FnOnce(&mut Self) -> Val) -> (Val, Reading) {
        let writer = std::mem::take(&mut self.reading);
        let returns = self.closure_returns.replace(Origin::default());
        let mut value = walk(self);
        if let Some(returned) = std::mem::replace(&mut self.closure_returns, returns) {
            value.origin.join(&returned);
        }
        (value, std::mem::replace(&mut self.reading, writer))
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

    /// A value that may not be the session, nor a closure that acts on it, where it stands.
    fn plain(&mut self, value: Val, shape: &str) -> Val {
        if value.session() {
            self.refuse(&format!("the session in {shape}"));
        }
        self.escapes(&value.kind, shape);
        Val::of(value.carried())
    }

    /// A closure that acts on the session, gone where this does not follow it.
    fn escapes(&mut self, kind: &Kind, shape: &str) {
        if kind.closures().is_some_and(|closures| closures.iter().any(|at| self.captured.get(*at).is_some_and(Reading::acts))) {
            self.refuse(&format!("a closure that acts on the session, in {shape}"));
        }
    }

    /// A value the function returns, or inside a closure the closure: kept with where it came from, as a
    /// branch keeps a written id.
    fn returns(&mut self, value: Val) {
        self.closure_returns.as_mut().unwrap_or(&mut self.reading.returned).join(&value.carried());
        self.plain(value, "a return");
    }

    /// What each closure a value may be does as written, where it may run.
    fn ran(&mut self, kind: &Kind) {
        let Some(closures) = kind.closures() else { return };
        for captured in closures.iter().filter_map(|at| self.captured.get(*at).cloned()) {
            self.reading.runs.extend(captured.runs);
            self.reading.dispatches.extend(captured.dispatches);
            self.reading.hands.extend(captured.hands);
            self.reading.param_calls.extend(captured.param_calls);
            self.reading.refusals.extend(captured.refusals);
        }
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

    /// Bind a pattern to a value: a single name takes it whole, `_` drops it; a pattern that takes it
    /// apart binds each name to what it came from, and may not take the session or a closure apart.
    fn bind(&mut self, pat: &Pat, value: Val) {
        match pat {
            Pat::Ident(ident) if ident.subpat.is_none() => self.bind_name(&ident.ident.to_string(), Val { path: None, ..value }),
            Pat::Type(typed) => self.bind(&typed.pat, value),
            Pat::Paren(inner) => self.bind(&inner.pat, value),
            Pat::Wild(_) => {}
            _ => {
                let bound = names(pat);
                if value.session() && !bound.is_empty() {
                    self.refuse(&format!("the session taken apart by `{}`", text_of(pat)));
                }
                self.escapes(&value.kind, &format!("the pattern `{}`", text_of(pat)));
                // What the session holds stays held when a pattern takes it apart (`if let Some(f) = ..`).
                let kind = if value.kind == Kind::Held { Kind::Held } else { Kind::Data };
                for name in bound {
                    self.bind_name(&name, Val { kind: kind.clone(), held: value.held, ..Val::of(value.origin.clone()) });
                }
            }
        }
    }

    /// An assignment to a name: in the scope that bound it, the name now holds the value; from an
    /// inner scope (a branch, a loop) it may hold either, so the old value is kept beside the new. From
    /// code that may run later or never, it is refused and changes nothing; from code that runs again, a
    /// closure is refused, since read again it is another closure and the name would never settle.
    fn assign(&mut self, left: &Expr, value: Val) {
        if let Expr::Path(path) = left
            && let Some(ident) = path.path.get_ident()
        {
            let name = ident.to_string();
            let innermost = self.scopes.len().saturating_sub(1);
            let Some(depth) = self.scopes.iter().rposition(|scope| scope.contains_key(&name)) else { return };
            let crossed: Vec<Frame> = self.frames.iter().filter(|(floor, _)| depth < *floor).map(|(_, frame)| *frame).collect();
            if crossed.contains(&Frame::Deferred) {
                return self.refuse(&format!("`{name}` assigned in a closure no call is handed, or an async block, which may run later or never"));
            }
            if crossed.contains(&Frame::Moved) {
                return self.refuse(&format!("`{name}` assigned in a `move` closure, which assigns its own copy of it"));
            }
            if !crossed.is_empty() && value.kind.closures().is_some() {
                return self.refuse(&format!("a closure assigned to `{name}`, which a later run of the code around it may call"));
            }
            if let Some(binding) = self.scopes.get_mut(depth).and_then(|scope| scope.get_mut(&name)) {
                *binding = if depth == innermost { Val { path: None, ..value } } else { Val::either(std::mem::take(binding), &value) };
            }
            return;
        }
        self.expr(left);
        if value.session() {
            self.refuse(&format!("the session stored in `{}`", text_of(left)));
        }
        self.escapes(&value.kind, &format!("`{}`", text_of(left)));
    }

    /// An operator: only `+` makes a string, one this cannot name; any other makes a number or a truth
    /// value, which is no id. Its left side is read first, as Rust runs it, which is where a `let` chain
    /// binds what its right side reads; an assignment that operates gives its name what it makes.
    fn operator(&mut self, node: &syn::ExprBinary) -> Val {
        use syn::BinOp::{Add, AddAssign, Eq, Ge, Le, Ne};
        let op = text_of(&node.op);
        let made = if matches!(node.op, Add(_) | AddAssign(_)) { Val::of(Origin::made(format!("the operator `{op}`"))) } else { Val::default() };
        let assigns = op.ends_with('=') && !matches!(node.op, Eq(_) | Ne(_) | Le(_) | Ge(_));
        if !assigns {
            let left = self.expr(&node.left);
            self.plain(left, "an operator");
        }
        let right = self.expr(&node.right);
        self.plain(right, "an operator");
        if assigns {
            self.assign(&node.left, made);
            return Val::default();
        }
        made
    }

    fn expr(&mut self, expr: &Expr) -> Val {
        if !self.kept(expr_attrs(expr)) {
            return Val::default();
        }
        let never = Val { kind: Kind::Never, ..Val::default() };
        match expr {
            Expr::Path(path) => self.path(&path.path),
            Expr::Paren(inner) => self.expr(&inner.expr),
            Expr::Group(inner) => self.expr(&inner.expr),
            Expr::Reference(inner) => self.expr(&inner.expr),
            Expr::Try(inner) => self.expr(&inner.expr),
            Expr::Await(inner) => self.expr(&inner.base),
            Expr::Cast(inner) => Val { held: false, ..self.expr(&inner.expr) },
            Expr::Unary(unary) => {
                let value = self.expr(&unary.expr);
                if matches!(unary.op, syn::UnOp::Deref(_)) {
                    return value;
                }
                self.plain(value, "an operator");
                Val::default()
            }
            Expr::Field(field) => {
                let base = self.expr(&field.base);
                let handler = matches!(&field.member, syn::Member::Named(name) if name == HANDLER_FIELD);
                let kind = match base.kind {
                    // A field the function assigns holds what it put there, which is no work handed in
                    // before, so a call of it with the session is refused as any other value's.
                    Kind::Session | Kind::Held if !self.assigned.contains(&text_of(&field.member)) => Kind::Held,
                    Kind::Spec(id) if handler => Kind::Handler(id),
                    _ => Kind::Data,
                };
                Val { kind, ..Val::of(base.origin) }
            }
            Expr::MethodCall(call) => self.method_call(call),
            Expr::Call(call) => self.call(call),
            Expr::Macro(mac) => self.mac(&mac.mac),
            Expr::Closure(closure) => self.repeated(Frame::Deferred, |eval| eval.closure(closure, &unnamed())),
            Expr::Block(block) => self.block(&block.block),
            Expr::Unsafe(block) => self.block(&block.block),
            Expr::Const(block) => self.block(&block.block),
            Expr::TryBlock(block) => self.block(&block.block),
            // A future runs where it is polled, which this does not follow: one that acts on the session
            // is refused, and what it hands back is no id this can name.
            Expr::Async(node) => {
                let (_, inner) = self.repeated(Frame::Deferred, |eval| eval.apart(|eval| eval.block(&node.block)));
                if inner.acts() {
                    self.refuse("an async block that acts on the session, which runs only where it is polled");
                }
                Val::of(Origin::made("an async block".to_string()))
            }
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
                self.looped((&node.body, node.label.as_ref()), |eval| {
                    eval.scoped(|eval| {
                        eval.bind(&node.pat, items.clone());
                        eval.block(&node.body)
                    })
                })
            }
            Expr::While(node) => self.looped((&node.body, node.label.as_ref()), |eval| {
                eval.scoped(|eval| {
                    eval.expr(&node.cond);
                    eval.block(&node.body)
                })
            }),
            Expr::Loop(node) => self.looped((&node.body, node.label.as_ref()), |eval| eval.block(&node.body)),
            Expr::Assign(node) => {
                let value = self.expr(&node.right);
                self.assign(&node.left, value);
                Val::default()
            }
            Expr::Binary(node) => self.operator(node),
            Expr::Index(node) => {
                // An element of what is indexed, never the index; a fixed entry of the lists is no
                // selection their runner makes.
                let base = self.expr(&node.expr);
                let index = self.expr(&node.index);
                self.plain(index, "an index");
                let mut origin = self.plain(base, "an index").origin;
                if std::mem::take(&mut origin.listed) {
                    origin.join(&Origin::made(format!("an entry of the tutorial lists taken by `[{}]`", text_of(&node.index))));
                }
                Val::of(origin)
            }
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
            Expr::Return(node) => {
                if let Some(value) = &node.expr {
                    let value = self.expr(value);
                    self.returns(value);
                }
                never
            }
            // What a `break` hands its loop or labelled block is not carried there, so it is refused.
            Expr::Break(node) => {
                if let Some(value) = &node.expr {
                    self.expr(value);
                    self.refuse(&format!("a `break` with a value, `{}`", text_of(node)));
                }
                never
            }
            Expr::Continue(_) => never,
            Expr::Yield(node) => self.all(node.expr.as_deref(), "a yield"),
            Expr::RawAddr(node) => self.all([&*node.expr], "a raw pointer"),
            Expr::Lit(syn::ExprLit { lit: syn::Lit::Str(text), .. }) => Val { literal: Some(text.value()), ..Val::default() },
            Expr::Lit(_) | Expr::Infer(_) => Val::default(),
            Expr::Verbatim(tokens) => {
                self.tokens(tokens.clone());
                Val::of(Origin::made("tokens this cannot read".to_string()))
            }
            other => {
                self.refuse(&format!("an expression this does not read, `{}`", text_of(other)));
                Val::default()
            }
        }
    }

    /// A path: a name bound here, or something of the crate (a constant's string, a function).
    fn path(&mut self, path: &syn::Path) -> Val {
        if let Some(binding) = path.get_ident().and_then(|ident| self.lookup(&ident.to_string())) {
            return binding.clone();
        }
        let literal = self.krate.const_text(&self.function.module, self.function.owner.as_deref(), path).unwrap_or_else(|why| {
            self.refuse(&why);
            None
        });
        Val { literal, path: Some(path.clone()), ..Val::default() }
    }

    fn matched(&mut self, node: &syn::ExprMatch) -> Val {
        let scrutinee = self.expr(&node.expr);
        let mut out = Val { kind: Kind::Never, ..Val::default() };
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

    /// A closure, read where it is written, its arguments holding what `fed` came from: as written,
    /// kept for wherever its value is called, and once with the session on each argument, kept for
    /// whichever call hands it the session.
    fn closure(&mut self, node: &syn::ExprClosure, fed: &Origin) -> Val {
        if node.asyncness.is_some() {
            self.refuse("an async closure, whose body runs only where what it hands back is polled");
        }
        let frames = self.frames.len();
        if node.capture.is_some() {
            self.frames.push((self.scopes.len(), Frame::Moved));
        }
        let at = self.closures.len();
        self.closures.push(Vec::new());
        self.captured.push(Reading::default());
        let slots: Vec<Reading> = (0..node.inputs.len())
            .map(|slot| {
                let written = node.inputs.iter().nth(slot).and_then(written_type);
                let place = (&self.function.generics, self.function.owner.as_deref());
                if written.is_some_and(|ty| self.inert(self.krate.landing(&ty, place, &self.session.names))) {
                    return Reading::default();
                }
                self.apart(|eval| {
                    let value = eval.closure_body(node, fed, Some(slot));
                    if value.session() {
                        eval.refuse("the session handed back by a closure");
                    }
                    value
                })
                .1
            })
            .collect();
        if let Some(closure) = self.closures.get_mut(at) {
            *closure = slots;
        }
        let (value, captured) = self.apart(|eval| {
            let value = eval.closure_body(node, fed, None);
            eval.plain(value, "a closure's result")
        });
        if let Some(kept) = self.captured.get_mut(at) {
            *kept = captured;
        }
        self.frames.truncate(frames);
        Val { kind: Kind::Closures([at].into()), ..value }
    }

    /// A closure's body, with the session on its argument `session` and what `fed` came from on the
    /// others.
    fn closure_body(&mut self, node: &syn::ExprClosure, fed: &Origin, session: Option<usize>) -> Val {
        self.scoped(|eval| {
            for (at, input) in node.inputs.iter().enumerate() {
                let value = if session == Some(at) { Val { kind: Kind::Session, ..Val::default() } } else { Val::of(fed.clone()) };
                eval.bind(input, value);
            }
            eval.expr(&node.body)
        })
    }

    /// The arguments of a call of `callee`, each closure among them fed what `fed` came from and read as
    /// often as the callee may call it. What a closure does counts only at a place `calls` says the callee
    /// calls: any other may run later or never, which is the callee's to decide, so one that acts on the
    /// session is refused where it is handed.
    fn arguments(&mut self, args: &Punctuated<Expr, Token![,]>, fed: &Origin, callee: &str, calls: impl Fn(usize) -> bool) -> Vec<Val> {
        let values: Vec<Val> = args
            .iter()
            .map(|arg| match peel(arg) {
                Expr::Closure(closure) => self.repeated(Frame::Repeated, |eval| eval.closure(closure, fed)),
                _ => self.expr(arg),
            })
            .collect();
        for (at, value) in values.iter().enumerate() {
            if calls(at) {
                self.ran(&value.kind);
            } else {
                self.escapes(&value.kind, &format!("a call of `{callee}`, which this does not see call it"));
            }
        }
        values
    }

    fn arg(&self, value: &Val) -> Arg {
        let shape = match (&value.kind, &value.path) {
            (Kind::Closures(closures), _) => ArgValue::Closures(closures.clone()),
            (Kind::Param(param), _) => ArgValue::Param(*param),
            (_, Some(path)) => match self.krate.call_targets(&self.function.module, self.function.owner.as_deref(), path) {
                Ok(found) if !found.is_empty() => ArgValue::Functions(found),
                _ => ArgValue::Other,
            },
            _ => ArgValue::Other,
        };
        Arg { literal: value.literal.clone(), origin: value.origin.clone(), value: shape }
    }

    /// The session handed to `to` at argument `place`. A callee whose signature cannot take it there is
    /// no call the build compiles; one that takes it where it can do nothing answers unread, beside the
    /// others it may be.
    fn hand(&mut self, to: Vec<Callee>, place: usize, args: &[Val]) {
        let to: Vec<Callee> = to
            .into_iter()
            .filter_map(|callee| match callee {
                Callee::Item(at) => match self.krate.functions.get(at).and_then(|function| self.landing_on(function, place)) {
                    Some(Landing::Never) => None,
                    Some(landing) if self.inert(landing) => Some(Callee::Inert),
                    _ => Some(callee),
                },
                other => Some(other),
            })
            .collect();
        if to.iter().all(|callee| matches!(callee, Callee::Inert)) {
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
            Some(value) => self.reading.dispatches.push(value.origin.clone()),
            None => self.refuse("a command run with no id"),
        }
    }

    /// What a call of `items` hands back, the call's `args` standing in for each callee's own: what a
    /// callee makes of the session it is handed is a value the session hands back.
    fn returned(&self, items: &[usize], args: &[Val]) -> Val {
        let mut out = Val::default();
        for returns in items.iter().filter_map(|item| self.session.returns.get(*item)) {
            out.origin.join(&Origin { params: BTreeSet::new(), ..returns.clone() });
            for arg in returns.params.iter().filter_map(|param| args.get(*param)) {
                out.origin.join(&arg.carried());
                out.held |= arg.session();
            }
        }
        out
    }

    /// Whether a function of the crate may hand back an id of its own making: a registered command's
    /// id it writes, an entry of the tutorial lists, or one made by a shape this does not read.
    fn makes_id(&self, at: usize) -> bool {
        self.session
            .returns
            .get(at)
            .is_some_and(|returns| returns.listed || !returns.unresolved.is_empty() || returns.written.iter().any(|id| self.session.registered.contains(id)))
    }

    fn method_call(&mut self, node: &syn::ExprMethodCall) -> Val {
        let receiver = self.expr(&node.receiver);
        let method = node.method.to_string();
        self.escapes(&receiver.kind, &format!("the receiver of `.{method}(..)`"));
        // A method of no type of the crate's, on a value other than the session, is a library's.
        let outside = !receiver.session() && self.krate.methods_named(&method).is_empty();
        let fed = if outside && HANDS_ITS_ITEMS.contains(&method.as_str()) { receiver.carried() } else { unnamed() };
        // A closure handed to a method runs there when every definition the call may reach calls it: on
        // the session, each of its methods of that name; on any other value, each of the crate's methods
        // of that name with an argument at that place, or, where none has one, an adaptor the pin shows
        // calling it.
        let krate = self.krate;
        let candidates = if receiver.session() { krate.methods_of(&self.session.owner, &method) } else { krate.methods_named(&method) };
        let adaptor = !receiver.session() && CALLS_ITS_CLOSURE.contains(&method.as_str());
        let args = self.arguments(&node.args, &fed, &format!(".{method}(..)"), |at| {
            let placed: Vec<&Function> =
                candidates.iter().filter_map(|candidate| krate.functions.get(*candidate)).filter(|function| function.args.len() > at + 1).collect();
            if placed.is_empty() { adaptor } else { placed.iter().all(|function| function.calls_argument(at + 1)) }
        });
        let all: Vec<Val> = [receiver.clone()].into_iter().chain(args.iter().cloned()).collect();
        // An entry of the tutorial lists keeps that origin only through the selections the pin's runner
        // makes, which `keeps_the_entry` names one by one; every other selection is refused by name. The
        // rule weighs the receiver's part alone, so what an argument came from is never taken with it.
        let mut origin = receiver.carried();
        if origin.listed && !keeps_the_entry(&method, &args) {
            origin.listed = false;
            origin.join(&Origin::made(format!("an entry of the tutorial lists taken by `.{method}({})`", text_of(&node.args))));
        }
        // A method outside the crate is read as making its result of what it is handed.
        args.iter().for_each(|arg| origin.join(&arg.carried()));
        let mut held = receiver.held && KEEPS_THE_VALUE.contains(&method.as_str());
        if receiver.session() {
            let targets = self.krate.methods_of(&self.session.owner, &method);
            if targets.is_empty() {
                self.refuse(&format!("`.{method}(..)` called on the session, a method this crate does not define"));
            } else {
                Val { origin, held, .. } = self.returned(&targets, &all);
            }
            if targets.iter().any(|target| self.session.dispatch.contains(target)) {
                self.dispatch(args.first());
            } else if !targets.is_empty() {
                self.hand(targets.into_iter().map(Callee::Item).collect(), 0, &all);
            }
        } else if self.krate.methods_named(&method).into_iter().any(|at| self.makes_id(at)) {
            // The session is the one receiver whose type this knows: on any other, every method of the
            // crate of that name may be the one called, and one makes an id of its own.
            origin.join(&Origin::made(format!("`.{method}(..)` on a value whose type this cannot tell")));
        }
        for (at, _) in args.iter().enumerate().filter(|(_, arg)| arg.session()) {
            let targets = self.krate.methods_named(&method);
            if targets.is_empty() {
                self.refuse(&format!("the session handed to `.{method}(..)`, a method this crate does not define"));
            } else {
                self.hand(targets.into_iter().map(Callee::Item).collect(), at + 1, &all);
            }
        }
        let kind = match receiver.kind {
            kept @ (Kind::Held | Kind::Spec(_)) if KEEPS_THE_VALUE.contains(&method.as_str()) => kept,
            _ => Kind::Data,
        };
        Val { kind, held, ..Val::of(origin) }
    }

    fn call(&mut self, node: &syn::ExprCall) -> Val {
        let mut called = Origin::default();
        let target = match peel(&node.func) {
            Expr::Path(path) => match path.path.get_ident().and_then(|ident| self.lookup(&ident.to_string())).cloned() {
                Some(binding) => {
                    called = binding.origin.clone();
                    Target::of(&binding.kind)
                }
                None => match self.krate.call_targets(&self.function.module, self.function.owner.as_deref(), &path.path) {
                    Ok(items) => Target::Items(items),
                    Err(why) => Target::Unplaced(why),
                },
            },
            other => {
                let value = self.expr(other);
                called = value.origin.clone();
                Target::of(&value.kind)
            }
        };
        // Rust reads the called value before the arguments, as this does.
        let (krate, items) = (self.krate, if let Target::Items(items) = &target { items.clone() } else { Vec::new() });
        let args = self.arguments(&node.args, &unnamed(), &text_of(&node.func), |at| {
            !items.is_empty() && items.iter().all(|item| krate.functions.get(*item).is_some_and(|function| function.calls_argument(at)))
        });
        match &target {
            Target::Closures(closures) | Target::ClosuresOrFn(closures) => self.ran(&Kind::Closures(closures.clone())),
            _ => {}
        }
        // A call of a value that may be a function besides these closures runs what this cannot name as
        // well as what it can, and what it cannot name is no proof: refused where it is called, never
        // answered with the closures alone, which would leave a replacement of the other side unwitnessed.
        if matches!(target, Target::ClosuresOrFn(_)) {
            self.refuse(&format!("a call of `{}`, which may be a function this cannot name besides these closures", text_of(&node.func)));
            return Val::default();
        }
        let Val { mut origin, held, .. } = match &target {
            // The engine's reader of its lists hands back the lists, whatever they hold.
            Target::Items(items) if items.iter().any(|item| Some(*item) == self.session.reader) => Val::of(Origin { listed: true, ..Origin::default() }),
            Target::Items(items) if !items.is_empty() => self.returned(items, &args),
            Target::Unplaced(why) => Val::of(Origin::made(why.clone())),
            // A function outside the crate is read as making its result of what it is handed.
            _ => Val::of(args.iter().fold(Origin::default(), |mut origin, arg| {
                origin.join(&arg.carried());
                origin
            })),
        };
        origin.join(&called);
        let mut kind = Kind::Data;
        if let Target::Items(items) = &target {
            // The engine's lookup hands out the spec of the id it is given: its dispatch runs a command so.
            if items.iter().any(|item| Some(*item) == self.session.lookup) {
                kind = Kind::Spec(args.first().and_then(|arg| arg.literal.clone()));
            }
            // The engine's task-result wrapper hands back a guard over the value it is given
            // (`analysis/tracking.rs:159`, `lock(&t.result)` at `background/jobs.rs:162`), so what the session
            // held it still holds. Any other function may make another value of it.
            if items.iter().any(|item| Some(*item) == self.session.wrapper) && args.iter().any(|arg| arg.kind == Kind::Held) {
                kind = Kind::Held;
            }
        }
        let carried: Vec<usize> = args.iter().enumerate().filter(|(_, arg)| arg.session()).map(|(at, _)| at).collect();
        if carried.is_empty() {
            return Val { kind, held, ..Val::of(origin) };
        }
        match target {
            Target::Items(items) if items.iter().any(|item| self.session.dispatch.contains(item)) => self.dispatch(args.get(1)),
            Target::Items(items) if !items.is_empty() => {
                for at in carried {
                    self.hand(items.iter().copied().map(Callee::Item).collect(), at, &args);
                }
            }
            Target::Closures(closures) | Target::ClosuresOrFn(closures) => {
                for at in carried {
                    self.hand(closures.iter().copied().map(Callee::Closure).collect(), at, &args);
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
                        let landings = self.krate.field_landings(&field, *slot, &self.session.names);
                        !landings.is_empty() && landings.iter().all(|landing| self.inert(*landing))
                    })
                });
                if !inert {
                    self.refuse(&format!("the session handed to `{}`, a function value this cannot name", text_of(&node.func)));
                }
            }
            Target::Unplaced(why) => self.refuse(&format!("the session handed to {why}")),
            Target::Items(_) => self.refuse(&format!("the session handed to `{}`, which this crate does not define", text_of(&node.func))),
        }
        Val { kind, held, ..Val::of(origin) }
    }

    /// A macro's tokens, read as the expressions they spell where they spell some, else piece by
    /// piece, for what they do. What the macro makes of them is not expanded: what `json!` builds holds
    /// what it is given, as a struct does; what `format!` makes holds its format string's own text, so
    /// it is no id unless a registered id holds that text; what any other macro makes is unresolved.
    fn mac(&mut self, mac: &syn::Macro) -> Val {
        if mac.path.is_ident("cfg") {
            return Val::default();
        }
        let parts = mac.parse_body_with(Punctuated::<Expr, Token![,]>::parse_terminated).ok();
        let mut origin = Origin::default();
        for part in parts.iter().flatten() {
            let value = self.expr(part);
            origin.join(&self.plain(value, &format!("the tokens of `{}!`", text_of(&mac.path))).origin);
        }
        if parts.is_none() {
            origin = self.tokens(mac.tokens.clone());
        }
        let name = mac.path.segments.last().map(|last| last.ident.to_string()).filter(|name| !self.krate.defines_macro(name));
        let format = match parts.as_ref().and_then(|parts| parts.first()) {
            Some(Expr::Lit(syn::ExprLit { lit: syn::Lit::Str(format), .. })) => Some(format_text(&format.value())),
            _ => None,
        };
        match (name.as_deref(), format) {
            (Some("json"), _) => Val::of(origin),
            (Some("format"), Some(text)) if !self.session.registered.iter().any(|id| text.iter().all(|piece| id.contains(piece.as_str()))) => Val::default(),
            _ => Val::of(Origin::made(format!("`{}!`, which this does not expand", text_of(&mac.path)))),
        }
    }

    /// Tokens that are no list of expressions: each comma- or semicolon-separated piece read as an
    /// expression where it is one (after a `"key":` as JSON-shaped macros write), and otherwise
    /// scanned.
    fn tokens(&mut self, tokens: TokenStream) -> Origin {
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
        origin
    }

    /// Tokens no expression reading takes: each group read on its own, the session refused wherever it
    /// stands, anything else unread.
    fn scan(&mut self, trees: &[TokenTree]) -> Origin {
        let mut origin = Origin::default();
        for tree in trees {
            match tree {
                TokenTree::Group(group) => origin.join(&self.tokens(group.stream())),
                TokenTree::Ident(name) if self.is_session(&name.to_string()) => self.refuse(&format!("the session in tokens this cannot read: `{name}`")),
                _ => origin.join(&Origin::made("tokens this cannot read".to_string())),
            }
        }
        origin
    }
}
