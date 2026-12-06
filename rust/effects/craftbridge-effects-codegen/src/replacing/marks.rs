//! Which commands replace the caller's project: the readings of every function the session reaches
//! from a command's handler, each keyed by the argument the session lands on, summed up until nothing
//! more changes.

use super::index::{Crate, Landing};
use super::reading::{Arg, ArgValue, Callee, Origin, Reading, Session, read};
use super::{DISPATCH, LIST_READER, LOOKUP, REPLACER, TASK_RESULT};
use std::collections::{BTreeMap, BTreeSet};

/// The passes what the crate's functions return is read for before it must have settled: each pass
/// carries a return one call further, so this is the deepest chain of calls a returned id may come
/// through.
const PASSES: usize = 64;

/// A function a reading can be of: one of the crate's, or a closure the function read at `.0` wrote.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Callable {
    Item(usize),
    Closure(usize, usize),
}

/// One reading's subject: a function, and the argument the caller's session lands on.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
struct Key {
    callable: Callable,
    slot: usize,
}

/// What a reading comes to, its callees' readings counted: whether the session it was handed ends
/// replaced, which of its arguments it runs as a command's id or calls with the session, the shapes it
/// refused, the readings it leads to, and the calls whose definitions answer differently.
#[derive(Clone, Default, PartialEq)]
struct Summary {
    replaces: bool,
    param_dispatch: BTreeSet<usize>,
    param_calls: BTreeSet<(usize, usize)>,
    refusals: BTreeSet<String>,
    follows: BTreeSet<usize>,
    /// Unlike the rest, as the latest pass found them, not joined from pass to pass: definitions whose
    /// own answers are still growing may differ on the way to answers that agree.
    split: BTreeSet<String>,
}

impl Summary {
    /// Join `fresh` into this summary, answering whether it grew.
    fn grow(&mut self, fresh: Summary) -> bool {
        let before = self.clone();
        self.replaces |= fresh.replaces;
        self.param_dispatch.extend(fresh.param_dispatch);
        self.param_calls.extend(fresh.param_calls);
        self.refusals.extend(fresh.refusals);
        self.follows.extend(fresh.follows);
        let grew = *self != before;
        self.split = fresh.split;
        grew
    }
}

struct Table<'a> {
    krate: &'a Crate,
    session: Session,
    replacer: BTreeSet<usize>,
    shown: &'a [String],
    ids: BTreeMap<Key, usize>,
    keys: Vec<Key>,
    readings: Vec<Reading>,
    summaries: Vec<Summary>,
}

/// The ids of every registered command whose run ends in replacing the caller's project, given the
/// ids the tutorial lists hold. An unmarked command whose readings met a shape this cannot settle
/// fails, naming the command and the shape: unread must never publish as unmarked.
pub(super) fn marks(krate: &Crate, shown: &[String]) -> Result<BTreeSet<String>, String> {
    let replacers = krate.methods_named(REPLACER);
    let owners: BTreeSet<String> = replacers.iter().filter_map(|at| krate.functions.get(*at)).filter_map(|function| function.owner.clone()).collect();
    let owner = match owners.into_iter().collect::<Vec<_>>().as_slice() {
        [owner] if krate.types_named(owner) < 2 => owner.clone(),
        [owner] => return Err(format!("the engine defines `{owner}` {} times, so this cannot tell which is the session", krate.types_named(owner))),
        found => return Err(format!("the engine defines `{REPLACER}` on {} types, so this cannot tell which is the session", found.len())),
    };
    let names = krate.names_of(&owner);
    let dispatchers: Vec<usize> = DISPATCH.iter().flat_map(|name| krate.methods_of(&owner, name)).collect();
    let none = BTreeSet::new();
    let shared_inert = replacers.iter().chain(&dispatchers).all(|at| {
        krate
            .functions
            .get(*at)
            .and_then(|function| function.types.first().cloned().flatten())
            .is_some_and(|ty| krate.landing(&ty, (&none, Some(&owner)), &names) == Landing::Mut)
    });
    // Only what every build compiles is proof: a replacement or a dispatch under a gate this cannot
    // evaluate is read as any other function, and refused through its gate.
    let compiled = |found: Vec<usize>| -> BTreeSet<usize> {
        found.into_iter().filter(|at| krate.functions.get(*at).is_some_and(|function| function.gate.is_none())).collect()
    };
    let mut session = Session {
        owner,
        names,
        dispatch: compiled(dispatchers),
        lookup: krate.function_at(&LOOKUP)?,
        reader: krate.function_at(&LIST_READER)?,
        wrapper: krate.function_at(&TASK_RESULT)?,
        registered: krate.specs.iter().map(|spec| spec.id.clone()).collect(),
        shared_inert,
        returns: vec![Origin::default(); krate.functions.len()],
    };
    // What each function returns, read again with what the last pass found its callees return and joined
    // with what it was found to return before, so each only grows, until a pass changes nothing. A
    // function read with a refusal may return what the refused code made, so it returns that refusal.
    for pass in 0.. {
        let returns: Vec<Origin> = krate
            .functions
            .iter()
            .zip(&session.returns)
            .map(|(function, known)| {
                let reading = read(krate, &session, function, usize::MAX);
                let mut returns = known.clone();
                returns.join(&reading.returned);
                returns.unresolved.extend(reading.refusals);
                returns
            })
            .collect();
        if returns == session.returns {
            break;
        }
        if pass == PASSES {
            return Err(format!(
                "what the engine's functions return still grows after {PASSES} passes: a returned id comes through deeper calls than this follows"
            ));
        }
        session.returns = returns;
    }
    let mut table =
        Table { krate, session, replacer: compiled(replacers), shown, ids: BTreeMap::new(), keys: Vec::new(), readings: Vec::new(), summaries: Vec::new() };
    let roots: Vec<(String, Vec<usize>)> = krate
        .specs
        .iter()
        .map(|spec| (spec.id.clone(), spec.handlers.iter().map(|handler| table.key(Key { callable: Callable::Item(*handler), slot: 0 })).collect()))
        .collect();
    let marked = loop {
        table.read_new();
        let known = table.keys.len();
        let marked = table.settle(&roots);
        if table.keys.len() == known {
            break marked;
        }
    };
    let refused: Vec<String> = roots
        .iter()
        .filter(|(id, _)| !marked.contains(id))
        .filter_map(|(id, handlers)| {
            let refusals = table.refusals_from(handlers);
            let first = refusals.first()?;
            let more = refusals.len().saturating_sub(1);
            Some(if more == 0 { format!("`{id}`: {first}") } else { format!("`{id}`: {first} (and {more} more)") })
        })
        .collect();
    if refused.is_empty() { Ok(marked) } else { Err(format!("cannot tell whether these commands replace the project:\n{}", refused.join("\n"))) }
}

impl Table<'_> {
    fn key(&mut self, key: Key) -> usize {
        if let Some(id) = self.ids.get(&key) {
            return *id;
        }
        let id = self.keys.len();
        self.keys.push(key);
        self.ids.insert(key, id);
        id
    }

    /// Read every key not read yet, adding the keys its hands lead to. A closure was read where its
    /// writer is, so its key takes that reading.
    fn read_new(&mut self) {
        let krate = self.krate;
        while let Some(key) = self.keys.get(self.readings.len()).copied() {
            let id = self.readings.len();
            let reading = match key.callable {
                Callable::Item(at) if self.replacer.contains(&at) => Reading::default(),
                Callable::Item(at) => krate.functions.get(at).map(|function| read(krate, &self.session, function, key.slot)).unwrap_or_default(),
                Callable::Closure(writer, at) => {
                    self.readings.get(writer).and_then(|reading| reading.closures.get(at)).and_then(|slots| slots.get(key.slot)).cloned().unwrap_or_default()
                }
            };
            let writer = self.writer(id);
            for hand in &reading.hands {
                for callee in hand.to.iter().filter_map(|callee| callable(writer, *callee)) {
                    self.key(Key { callable: callee, slot: hand.place });
                }
            }
            self.readings.push(reading);
            self.summaries.push(Summary::default());
        }
    }

    /// The reading of the function whose closures a reading's hands name: its own, or for a closure's
    /// reading, its writer's.
    fn writer(&self, id: usize) -> usize {
        match self.keys.get(id).map(|key| key.callable) {
            Some(Callable::Closure(writer, _)) => writer,
            _ => id,
        }
    }

    /// Sum every reading up again and again, the marks with them, until a whole pass changes nothing:
    /// each summary is joined with what it was, so every part only grows, and the passes end.
    fn settle(&mut self, roots: &[(String, Vec<usize>)]) -> BTreeSet<String> {
        let mut marked = BTreeSet::new();
        loop {
            let mut changed = false;
            let mut wanted = Vec::new();
            for id in 0..self.readings.len() {
                let fresh = self.summary(id, &marked, &mut wanted);
                if let Some(summary) = self.summaries.get_mut(id) {
                    changed |= summary.grow(fresh);
                }
            }
            for key in wanted {
                self.key(key);
            }
            let now: BTreeSet<String> = roots
                .iter()
                .filter(|(_, handlers)| handlers.iter().any(|handler| self.summaries.get(*handler).is_some_and(|summary| summary.replaces)))
                .map(|(id, _)| id.clone())
                .collect();
            if now != marked {
                marked = now;
                changed = true;
            }
            if !changed {
                return marked;
            }
        }
    }

    fn summary(&self, id: usize, marked: &BTreeSet<String>, wanted: &mut Vec<Key>) -> Summary {
        let mut out = Summary::default();
        if let Some(Key { callable: Callable::Item(at), slot: 0 }) = self.keys.get(id)
            && self.replacer.contains(at)
        {
            out.replaces = true;
            return out;
        }
        let Some(reading) = self.readings.get(id) else { return out };
        out.replaces = reading.runs.iter().any(|run| marked.contains(run));
        out.param_calls.extend(reading.param_calls.iter().copied());
        out.refusals.extend(reading.refusals.iter().cloned());
        for origin in &reading.dispatches {
            self.data_dispatch(&mut out, (id, origin), marked);
        }
        let writer = self.writer(id);
        for hand in &reading.hands {
            let mut each: Vec<Summary> = Vec::new();
            for callee in &hand.to {
                // A definition that takes the session where it can do nothing answers that it does not replace.
                let Some(read) = callable(writer, *callee) else {
                    each.push(Summary::default());
                    continue;
                };
                let Some(&callee_id) = self.ids.get(&Key { callable: read, slot: hand.place }) else { continue };
                let Some(called) = self.summaries.get(callee_id) else { continue };
                let mut got = Summary { replaces: called.replaces, follows: [callee_id].into(), ..Summary::default() };
                if let Callee::Closure(_) = callee {
                    // A closure's reading speaks of its writer's own arguments, as this one does.
                    got.param_dispatch.extend(called.param_dispatch.iter().copied());
                    got.param_calls.extend(called.param_calls.iter().copied());
                }
                for param in called.param_dispatch.iter().filter(|_| matches!(callee, Callee::Item(_))) {
                    match hand.args.get(*param) {
                        Some(Arg { literal: Some(run), .. }) => got.replaces |= marked.contains(run),
                        Some(arg) => self.data_dispatch(&mut got, (id, &arg.origin), marked),
                        None => {}
                    }
                }
                for (param, slot) in called.param_calls.iter().filter(|_| matches!(callee, Callee::Item(_))) {
                    self.called_back(&mut got, (id, hand.args.get(*param)), *slot, wanted);
                }
                each.push(got);
            }
            // Definitions this cannot choose between answer only where they agree, on the whole of what
            // each comes to once this call's arguments stand in for its own: whether it replaces, and
            // which of this function's arguments it runs or calls back.
            let disagree = hand.to.iter().all(|callee| !matches!(callee, Callee::Closure(_)))
                && each.windows(2).any(|pair| {
                    matches!(pair, [one, other] if (one.replaces, &one.param_dispatch, &one.param_calls) != (other.replaces, &other.param_dispatch, &other.param_calls))
                });
            if disagree {
                let name = hand.to.iter().find_map(|callee| if let Callee::Item(at) = callee { self.krate.functions.get(*at) } else { None });
                let (name, caller) = (name.map(|function| function.name.as_str()).unwrap_or_default(), self.function_named(id));
                out.split.insert(format!("the session handed to `{name}`, whose definitions this cannot choose between answer differently, in {caller}"));
            }
            for got in each {
                if !disagree {
                    out.replaces |= got.replaces;
                    out.param_dispatch.extend(got.param_dispatch);
                    out.param_calls.extend(got.param_calls);
                }
                out.refusals.extend(got.refusals);
                out.follows.extend(got.follows);
            }
        }
        out
    }

    /// A callee that calls its argument with the session: the closure or function the caller handed
    /// there takes the session, or the caller's own argument passes the question up.
    fn called_back(&self, out: &mut Summary, (id, arg): (usize, Option<&Arg>), slot: usize, wanted: &mut Vec<Key>) {
        let callables: Vec<Callable> = match arg.map(|arg| &arg.value) {
            Some(ArgValue::Closures(closures)) => closures.iter().map(|closure| Callable::Closure(self.writer(id), *closure)).collect(),
            Some(ArgValue::Functions(functions)) => functions.iter().copied().map(Callable::Item).collect(),
            Some(ArgValue::Param(param)) => {
                out.param_calls.insert((*param, slot));
                return;
            }
            Some(ArgValue::Other) | None => {
                let caller = self.function_named(id);
                out.refusals.insert(format!("the session handed to a function value this cannot name, in {caller}"));
                return;
            }
        };
        for callable in callables {
            let key = Key { callable, slot };
            let Some(&found) = self.ids.get(&key) else {
                wanted.push(key);
                continue;
            };
            out.follows.insert(found);
            let Some(called) = self.summaries.get(found) else { continue };
            out.replaces |= called.replaces;
            match callable {
                Callable::Closure(..) => {
                    out.param_dispatch.extend(called.param_dispatch.iter().copied());
                    out.param_calls.extend(called.param_calls.iter().copied());
                }
                Callable::Item(_) if !called.param_dispatch.is_empty() || !called.param_calls.is_empty() => {
                    let caller = self.function_named(id);
                    out.refusals.insert(format!("a function called back with the session, which runs or calls what its caller hands it, in {caller}"));
                }
                Callable::Item(_) => {}
            }
        }
    }

    /// A command run, in the reading `id`, by an id from data: a run of each written id it may be, and,
    /// for an entry the runner of the tutorial lists takes by data, of each id the lists hold, since
    /// any entry may be the one taken; a question for the caller when it came from an argument. An id
    /// made by a shape this does not read, or from none of these, is no answer.
    fn data_dispatch(&self, out: &mut Summary, (id, origin): (usize, &Origin), marked: &BTreeSet<String>) {
        let listed: &[String] = if origin.listed { self.shown } else { &[] };
        out.replaces |= origin.written.iter().chain(listed).any(|run| marked.contains(run));
        out.param_dispatch.extend(origin.params.iter().copied());
        let caller = self.function_named(id);
        for shape in &origin.unresolved {
            out.refusals.insert(format!("a command run by an id made by {shape}, in {caller}"));
        }
        if !origin.listed && origin.params.is_empty() && origin.unresolved.is_empty() {
            out.refusals.insert(format!("a command run by an id that comes neither from the caller nor from the tutorial lists, in {caller}"));
        }
    }

    fn function_named(&self, id: usize) -> String {
        match self.keys.get(id).map(|key| key.callable) {
            Some(Callable::Item(at)) => self.krate.functions.get(at).map(|function| function.named()).unwrap_or_default(),
            Some(Callable::Closure(writer, _)) => format!("a closure in {}", self.function_named(writer)),
            None => String::new(),
        }
    }

    /// Every refusal met on the readings a command's handlers lead to.
    fn refusals_from(&self, handlers: &[usize]) -> Vec<String> {
        let mut seen: BTreeSet<usize> = BTreeSet::new();
        let mut stack: Vec<usize> = handlers.to_vec();
        let mut refusals = BTreeSet::new();
        while let Some(id) = stack.pop() {
            if !seen.insert(id) {
                continue;
            }
            if let Some(summary) = self.summaries.get(id) {
                refusals.extend(summary.refusals.iter().chain(&summary.split).cloned());
                stack.extend(summary.follows.iter().copied());
            }
        }
        refusals.into_iter().collect()
    }
}

/// The reading a callee of a hand in `reading` takes, but for one that is never read.
fn callable(reading: usize, callee: Callee) -> Option<Callable> {
    match callee {
        Callee::Item(at) => Some(Callable::Item(at)),
        Callee::Closure(at) => Some(Callable::Closure(reading, at)),
        Callee::Inert => None,
    }
}
