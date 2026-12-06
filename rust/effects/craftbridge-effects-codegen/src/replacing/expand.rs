//! The engine's own `macro_rules!` that define handlers or registrations, expanded against their calls
//! the way the compiler does, on token trees: a capture fills only a `$` punct followed by its name,
//! so a `$` inside a string literal stays text, and every literal is copied as it stands.

use proc_macro2::{Delimiter, Group, Ident, TokenStream, TokenTree};
use std::collections::BTreeMap;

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

    /// Expand one call: the first arm whose pattern matches, filled. An arm whose pattern holds a
    /// capture this cannot match stops the expansion rather than being skipped: the compiler takes the
    /// first arm that matches, and a later one would answer for a call the skipped one owns.
    pub(super) fn expand(&self, name: &str, tokens: &TokenStream) -> Result<TokenStream, String> {
        let input: Vec<TokenTree> = tokens.clone().into_iter().collect();
        for arm in &self.arms {
            if let Some(binds) = match_trees(&arm.pattern, &input).map_err(|error| format!("`{name}!`: {error}"))? {
                return fill(&arm.body, &binds).map_err(|error| format!("`{name}!`: {error}"));
            }
        }
        Err(format!("no arm of `{name}!` fits the call `{name}!({tokens})`"))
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
/// this does not read. Read: literal trees, groups matched inside, `$name:kind` for the one-tree kinds
/// and for an expression, type or path (running to the token the pattern names next), and a
/// repetition of one capture, which must close its group.
fn match_trees(pattern: &[TokenTree], input: &[TokenTree]) -> Result<Option<Binds>, String> {
    let mut binds = Binds::new();
    let (mut pattern, mut input) = (pattern, input);
    loop {
        match pattern {
            [] => return Ok(input.is_empty().then_some(binds)),
            [dollar, TokenTree::Group(repeated), rest @ ..] if is_dollar(dollar) && repeated.delimiter() == Delimiter::Parenthesis => {
                let (name, separator) = repetition(repeated, rest)?;
                binds.insert(name, Bound::Many(split(input, separator)));
                return Ok(Some(binds));
            }
            [dollar, TokenTree::Ident(name), TokenTree::Punct(colon), TokenTree::Ident(kind), rest @ ..] if is_dollar(dollar) && colon.as_char() == ':' => {
                let taken = match kind.to_string().as_str() {
                    "literal" | "ident" | "tt" | "lifetime" => input.len().min(1),
                    "expr" | "ty" | "path" => match rest.first() {
                        None => input.len(),
                        Some(next) if !is_dollar(next) => input.iter().position(|tree| tree.to_string() == next.to_string()).unwrap_or(input.len()),
                        Some(_) => return Err(format!("`${name}:{kind}` is followed by a capture, which the compiler refuses")),
                    },
                    other => return Err(format!("`${name}:{other}` is a capture this does not match")),
                };
                let Some((fragment, after)) = input.split_at_checked(taken) else { return Ok(None) };
                if fragment.is_empty() {
                    return Ok(None);
                }
                binds.insert(name.to_string(), Bound::One(fragment.to_vec()));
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

/// The captured name and the separator of a `$($name:kind) sep op` that closes its pattern group.
fn repetition(repeated: &Group, rest: &[TokenTree]) -> Result<(String, Option<char>), String> {
    let inner: Vec<TokenTree> = repeated.stream().into_iter().collect();
    let name = match inner.as_slice() {
        [dollar, TokenTree::Ident(name), TokenTree::Punct(colon), TokenTree::Ident(_)] if is_dollar(dollar) && colon.as_char() == ':' => name.to_string(),
        _ => return Err(format!("a repetition this does not read: $({})", repeated.stream())),
    };
    match rest {
        [op] if is_repeat(op) => Ok((name, None)),
        [TokenTree::Punct(separator), op] if is_repeat(op) => Ok((name, Some(separator.as_char()))),
        _ => Err(format!("a repetition this does not read where it stands: $({})", repeated.stream())),
    }
}

/// The input's trees cut at each separator at this level; a group is one tree, so a separator
/// inside one belongs to it.
fn split(input: &[TokenTree], separator: Option<char>) -> Vec<Vec<TokenTree>> {
    let Some(separator) = separator else { return input.iter().map(|tree| vec![tree.clone()]).collect() };
    let mut pieces: Vec<Vec<TokenTree>> = vec![Vec::new()];
    for tree in input {
        match (tree, pieces.last_mut()) {
            (TokenTree::Punct(punct), _) if punct.as_char() == separator => pieces.push(Vec::new()),
            (_, Some(piece)) => piece.push(tree.clone()),
            (_, None) => pieces.push(vec![tree.clone()]),
        }
    }
    pieces.retain(|piece| !piece.is_empty());
    pieces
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
