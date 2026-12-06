//! The engine's own `macro_rules!` that define handlers or registrations, expanded against their calls
//! the way the compiler does, on token trees: a capture fills only a `$` punct followed by its name,
//! so a `$` inside a string literal stays text, and every literal is copied as it stands.

use proc_macro2::{Delimiter, Group, Ident, TokenStream, TokenTree};
use std::collections::BTreeMap;
use syn::parse::{ParseStream, Parser};

/// One local macro worth expanding: its arms, each a pattern to match calls against and the body a
/// match fills.
#[derive(Clone)]
pub(super) struct Def {
    arms: Vec<Arm>,
}

#[derive(Clone)]
struct Arm {
    pattern: Vec<TokenTree>,
    body: TokenStream,
}

/// What one capture of a matched call holds: the trees of one fragment, or one fragment per pass of a
/// `$(..),*` repetition.
#[derive(Clone)]
enum Bound {
    One(Vec<TokenTree>),
    Many(Vec<Vec<TokenTree>>),
}

type Binds = BTreeMap<String, Bound>;

impl Def {
    /// The macro a `macro_rules!` body spells, kept only when an arm defines a function under a name
    /// the call supplies (`fn $name`) or spells a registration (`cmd!`, `query!` or a `CommandSpec`):
    /// a macro that does neither holds no command's door.
    pub(super) fn of(tokens: &TokenStream) -> Option<Def> {
        let trees: Vec<TokenTree> = tokens.clone().into_iter().collect();
        let mut arms = Vec::new();
        let mut rest = trees.as_slice();
        while let [first, tail @ ..] = rest {
            // An arm is a group, the two puncts of `=>` however the source spaces them, and a group.
            if let (TokenTree::Group(pattern), [TokenTree::Punct(eq), TokenTree::Punct(gt), TokenTree::Group(body), after @ ..]) = (first, tail)
                && eq.as_char() == '='
                && gt.as_char() == '>'
            {
                arms.push(Arm { pattern: pattern.stream().into_iter().collect(), body: body.stream() });
                rest = after;
            } else {
                rest = tail;
            }
        }
        let words: Vec<String> = arms.iter().flat_map(|arm| flatten(&arm.body)).collect();
        let pair = |first: &str, second: &str| words.windows(2).any(|window| matches!(window, [a, b] if a == first && b == second));
        let defines = pair("fn", "$") || pair("cmd", "!") || pair("query", "!") || words.iter().any(|word| word == super::SPEC_TYPE);
        defines.then_some(Def { arms })
    }

    /// Expand one call of a macro of one arm, filled. Of several arms the compiler takes the first its
    /// parser matches, which turns on how it reads each fragment and how often a repetition runs: such
    /// a call is refused rather than answered by an arm this might choose otherwise.
    pub(super) fn expand(&self, name: &str, tokens: &TokenStream) -> Result<TokenStream, String> {
        let [arm] = self.arms.as_slice() else { return Err(format!("`{name}!` has {} arms, and this cannot tell which the compiler takes", self.arms.len())) };
        let input: Vec<TokenTree> = tokens.clone().into_iter().collect();
        match match_trees(&arm.pattern, &input).map_err(|error| format!("`{name}!`: {error}"))? {
            Some(binds) => fill(&arm.body, &binds).map_err(|error| format!("`{name}!`: {error}")),
            None => Err(format!("the arm of `{name}!` does not fit the call `{name}!({tokens})`")),
        }
    }
}

/// Every token of a stream as text, groups opened, in order.
fn flatten(stream: &TokenStream) -> Vec<String> {
    let mut words = Vec::new();
    for tree in stream.clone() {
        match &tree {
            TokenTree::Group(group) => words.extend(flatten(&group.stream())),
            other => words.push(other.to_string()),
        }
    }
    words
}

fn is_dollar(tree: &TokenTree) -> bool {
    matches!(tree, TokenTree::Punct(punct) if punct.as_char() == '$')
}

fn is_repeat(tree: &TokenTree) -> bool {
    matches!(tree, TokenTree::Punct(punct) if matches!(punct.as_char(), '*' | '+' | '?'))
}

/// Match a call's trees against a pattern's: `Ok(None)` when they differ, an error for a pattern
/// this does not read. Read: literal trees, groups matched inside, `$name:kind` for the kinds
/// [`fragment`] reads, and a repetition of one capture, which must close its group.
fn match_trees(pattern: &[TokenTree], input: &[TokenTree]) -> Result<Option<Binds>, String> {
    let mut binds = Binds::new();
    let (mut pattern, mut input) = (pattern, input);
    loop {
        match pattern {
            [] => return Ok(input.is_empty().then_some(binds)),
            [dollar, TokenTree::Group(repeated), rest @ ..] if is_dollar(dollar) && repeated.delimiter() == Delimiter::Parenthesis => {
                let (name, kind, separator) = repetition(repeated, rest)?;
                let mut pieces = Vec::new();
                while !input.is_empty() {
                    if let (Some(separator), false) = (separator, pieces.is_empty()) {
                        let [TokenTree::Punct(found), after @ ..] = input else { return Ok(None) };
                        if found.as_char() != separator {
                            return Ok(None);
                        }
                        input = after;
                    }
                    let Some((piece, after)) = fragment(&name, &kind, input)?.and_then(|taken| input.split_at_checked(taken)) else { return Ok(None) };
                    pieces.push(piece.to_vec());
                    input = after;
                }
                binds.insert(name, Bound::Many(pieces));
                return Ok(Some(binds));
            }
            [dollar, TokenTree::Ident(name), TokenTree::Punct(colon), TokenTree::Ident(kind), rest @ ..] if is_dollar(dollar) && colon.as_char() == ':' => {
                let name = name.to_string();
                let Some((piece, after)) = fragment(&name, &kind.to_string(), input)?.and_then(|taken| input.split_at_checked(taken)) else { return Ok(None) };
                binds.insert(name, Bound::One(piece.to_vec()));
                (pattern, input) = (rest, after);
            }
            [dollar, ..] if is_dollar(dollar) => return Err(format!("a pattern this does not read: {}", pattern.iter().cloned().collect::<TokenStream>())),
            [TokenTree::Group(want), rest @ ..] => {
                let [TokenTree::Group(got), after @ ..] = input else { return Ok(None) };
                if got.delimiter() != want.delimiter() {
                    return Ok(None);
                }
                let inner: Vec<TokenTree> = got.stream().into_iter().collect();
                let Some(found) = match_trees(&want.stream().into_iter().collect::<Vec<_>>(), &inner)? else { return Ok(None) };
                binds.extend(found);
                (pattern, input) = (rest, after);
            }
            [want, rest @ ..] => {
                let [got, after @ ..] = input else { return Ok(None) };
                if got.to_string() != want.to_string() {
                    return Ok(None);
                }
                (pattern, input) = (rest, after);
            }
        }
    }
}

/// The captured name, its kind and the separator of a `$($name:kind) sep op` that closes its pattern
/// group.
fn repetition(repeated: &Group, rest: &[TokenTree]) -> Result<(String, String, Option<char>), String> {
    let inner: Vec<TokenTree> = repeated.stream().into_iter().collect();
    let (name, kind) = match inner.as_slice() {
        [dollar, TokenTree::Ident(name), TokenTree::Punct(colon), TokenTree::Ident(kind)] if is_dollar(dollar) && colon.as_char() == ':' => {
            (name.to_string(), kind.to_string())
        }
        _ => return Err(format!("a repetition this does not read: $({})", repeated.stream())),
    };
    match rest {
        [op] if is_repeat(op) => Ok((name, kind, None)),
        [TokenTree::Punct(separator), op] if is_repeat(op) => Ok((name, kind, Some(separator.as_char()))),
        _ => Err(format!("a repetition this does not read where it stands: $({})", repeated.stream())),
    }
}

/// How many of `input`'s leading trees one fragment of `kind` takes, as the compiler's parser takes
/// it, or `None` when they begin none: an expression, a type or a path runs as far as syn's parser of
/// it reads, which a later token of the pattern cannot cut short; a fragment an earlier expansion
/// handed on is one invisible group.
fn fragment(name: &str, kind: &str, input: &[TokenTree]) -> Result<Option<usize>, String> {
    let taken = match (kind, input) {
        (_, []) => None,
        ("tt", _) => Some(1),
        ("ident" | "literal" | "lifetime", [TokenTree::Group(group), ..]) if group.delimiter() == Delimiter::None => {
            let inner: Vec<TokenTree> = group.stream().into_iter().collect();
            (fragment(name, kind, &inner)? == Some(inner.len())).then_some(1)
        }
        ("ident", [TokenTree::Ident(ident), ..]) => (ident != "_").then_some(1),
        ("literal", [TokenTree::Literal(_), ..]) => Some(1),
        ("literal", [TokenTree::Ident(word), ..]) => (word == "true" || word == "false").then_some(1),
        ("literal", [TokenTree::Punct(minus), TokenTree::Literal(_), ..]) => (minus.as_char() == '-').then_some(2),
        ("lifetime", [TokenTree::Punct(quote), TokenTree::Ident(_), ..]) => (quote.as_char() == '\'').then_some(2),
        ("ident" | "literal" | "lifetime", _) => None,
        ("expr", _) => parsed::<syn::Expr>(input),
        ("ty", _) => parsed::<syn::Type>(input),
        ("path", _) => parsed::<syn::Path>(input),
        (other, _) => return Err(format!("`${name}:{other}` is a capture this does not match")),
    };
    Ok(taken)
}

/// The trees one `T` takes off the front of `input`, as syn's parser of it reads them.
fn parsed<T: syn::parse::Parse>(input: &[TokenTree]) -> Option<usize> {
    let rest = (|stream: ParseStream| {
        stream.parse::<T>()?;
        stream.parse::<TokenStream>()
    })
    .parse2(input.iter().cloned().collect())
    .ok()?;
    input.len().checked_sub(rest.into_iter().count())
}

/// Fill an arm's body with a call's captures, tree by tree: `$name` takes its fragment as one
/// invisible group, as the compiler keeps a fragment whole; `$crate` is this crate; `$(..) sep op`
/// repeats once per fragment of the repeated names inside it. Every other tree is copied.
fn fill(body: &TokenStream, binds: &Binds) -> Result<TokenStream, String> {
    let trees: Vec<TokenTree> = body.clone().into_iter().collect();
    let mut out: Vec<TokenTree> = Vec::new();
    let mut rest = trees.as_slice();
    while let [first, tail @ ..] = rest {
        rest = tail;
        match (first, tail) {
            (dollar, [TokenTree::Ident(name), after @ ..]) if is_dollar(dollar) => {
                rest = after;
                if name == "crate" {
                    out.push(TokenTree::Ident(Ident::new("crate", name.span())));
                    continue;
                }
                match binds.get(&name.to_string()) {
                    Some(Bound::One(fragment)) => out.push(TokenTree::Group(Group::new(Delimiter::None, fragment.iter().cloned().collect()))),
                    Some(Bound::Many(_)) => return Err(format!("`${name}` repeats, but stands outside a repetition")),
                    None => return Err(format!("`${name}` binds nothing the pattern captures")),
                }
            }
            (dollar, [TokenTree::Group(repeated), after @ ..]) if is_dollar(dollar) && repeated.delimiter() == Delimiter::Parenthesis => {
                let (separator, after) = match after {
                    [TokenTree::Punct(separator), op, more @ ..] if !is_repeat(&TokenTree::Punct(separator.clone())) && is_repeat(op) => {
                        (Some(separator.clone()), more)
                    }
                    [op, more @ ..] if is_repeat(op) => (None, more),
                    _ => return Err(format!("`$({})` with no repetition after it", repeated.stream())),
                };
                rest = after;
                for (pass, pass_binds) in passes(&repeated.stream(), binds)?.iter().enumerate() {
                    if let (Some(separator), true) = (&separator, pass > 0) {
                        out.push(TokenTree::Punct(separator.clone()));
                    }
                    out.extend(fill(&repeated.stream(), pass_binds)?);
                }
            }
            (dollar, _) if is_dollar(dollar) => return Err("a lone `$` in a body this expands".to_string()),
            (TokenTree::Group(group), _) => {
                let mut filled = Group::new(group.delimiter(), fill(&group.stream(), binds)?);
                filled.set_span(group.span());
                out.push(TokenTree::Group(filled));
            }
            (other, _) => out.push(other.clone()),
        }
    }
    Ok(out.into_iter().collect())
}

/// One set of captures per pass of a repetition: each repeated name the body uses takes its fragment
/// of that pass; the names it repeats over must hold as many fragments each.
fn passes(body: &TokenStream, binds: &Binds) -> Result<Vec<Binds>, String> {
    let words = flatten(body);
    let used: Vec<(&String, &Vec<Vec<TokenTree>>)> = binds
        .iter()
        .filter_map(|(name, bound)| match bound {
            Bound::Many(fragments) if words.windows(2).any(|window| matches!(window, [dollar, word] if dollar == "$" && word == name)) => {
                Some((name, fragments))
            }
            _ => None,
        })
        .collect();
    let Some(count) = used.first().map(|(_, fragments)| fragments.len()) else { return Err(format!("`$({body})` repeats nothing the pattern captures")) };
    if used.iter().any(|(_, fragments)| fragments.len() != count) {
        return Err(format!("`$({body})` repeats names captured a different number of times"));
    }
    Ok((0..count)
        .map(|pass| {
            let mut one = binds.clone();
            for (name, fragments) in &used {
                one.insert((*name).clone(), Bound::One(fragments.get(pass).cloned().unwrap_or_default()));
            }
            one
        })
        .collect())
}
