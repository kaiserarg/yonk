//! The picomatch/micromatch glob dialect that Vitest `include` and Jest
//! `testMatch` use, compiled to a small NFA: `*`, `?`, `**` (whole
//! segments), `[a-z]` / `[!x]` classes, `{a,b}` braces and the `?(…)`,
//! `*(…)`, `+(…)`, `@(…)` extglobs. Matching simulates the NFA state set,
//! so no pattern can blow up. Anything else (`!(…)`, `{1..3}`, regex
//! groups, POSIX classes, an unclosed bracket, brackets nested more than
//! 128 deep) is unsupported: [`Glob::new`] returns `None` and the caller
//! falls back to its conservative answer.

/// Deepest nesting of braces and extglobs; parsing and compiling recurse.
const MAX_DEPTH: usize = 128;

/// A compiled glob, matched against a `/`-separated relative path.
#[derive(Debug)]
pub(super) struct Glob {
    states: Vec<State>,
    start: usize,
}

#[derive(Debug)]
enum State {
    Char(char, usize),
    /// Any character but `/`.
    Seg(usize),
    /// Any character.
    Any(usize),
    Class {
        ranges: Vec<(char, char)>,
        negated: bool,
        next: usize,
    },
    Split(Vec<usize>),
    Match,
}

#[derive(Debug)]
enum Node {
    Lit(char),
    /// `?`
    One,
    /// `*`
    Star,
    /// `**/`: zero or more whole directories.
    Dirs,
    /// A trailing `**`: anything.
    Rest,
    Class(Vec<(char, char)>, bool),
    /// Braces and extglobs: `min` 0 or 1 occurrence, `many` repeats.
    Alt {
        branches: Vec<Vec<Node>>,
        min: u8,
        many: bool,
    },
}

#[derive(Clone, Copy, PartialEq)]
enum Ctx {
    Top,
    Brace,
    Ext,
}

impl Glob {
    /// Compile `pattern`, or `None` if it uses syntax this dialect doesn't
    /// model exactly.
    pub(super) fn new(pattern: &str) -> Option<Glob> {
        let chars: Vec<char> = pattern.chars().collect();
        let mut i = 0;
        let (nodes, end) = parse_seq(&chars, &mut i, Ctx::Top, 0)?;
        if end.is_some() || i != chars.len() {
            return None;
        }
        let mut states = vec![State::Match];
        let start = compile(&nodes, 0, &mut states);
        Some(Glob { states, start })
    }

    pub(super) fn matches(&self, path: &str) -> bool {
        let n = self.states.len();
        let mut cur = vec![false; n];
        let mut list = Vec::new();
        self.close(self.start, &mut cur, &mut list);
        for c in path.chars() {
            let mut next = vec![false; n];
            let mut next_list = Vec::new();
            for &s in &list {
                let to = match &self.states[s] {
                    State::Char(x, to) if *x == c => Some(*to),
                    State::Seg(to) if c != '/' => Some(*to),
                    State::Any(to) => Some(*to),
                    State::Class {
                        ranges,
                        negated,
                        next,
                    } if c != '/'
                        && ranges.iter().any(|(lo, hi)| (*lo..=*hi).contains(&c)) != *negated =>
                    {
                        Some(*next)
                    }
                    _ => None,
                };
                if let Some(to) = to {
                    self.close(to, &mut next, &mut next_list);
                }
            }
            if next_list.is_empty() {
                return false;
            }
            list = next_list;
        }
        list.iter().any(|&s| matches!(self.states[s], State::Match))
    }

    /// Add `s` and every state reachable from it without input.
    fn close(&self, s: usize, seen: &mut [bool], out: &mut Vec<usize>) {
        let mut stack = vec![s];
        while let Some(s) = stack.pop() {
            if seen[s] {
                continue;
            }
            seen[s] = true;
            if let State::Split(to) = &self.states[s] {
                stack.extend(to.iter().rev());
            } else {
                out.push(s);
            }
        }
    }
}

/// Parse up to the end of the pattern or, inside braces or an extglob, up
/// to the next separator, which is consumed and returned.
fn parse_seq(
    chars: &[char],
    i: &mut usize,
    ctx: Ctx,
    depth: usize,
) -> Option<(Vec<Node>, Option<char>)> {
    if depth > MAX_DEPTH {
        return None;
    }
    let mut out = Vec::new();
    while *i < chars.len() {
        let c = chars[*i];
        let next = chars.get(*i + 1).copied();
        *i += 1;
        match c {
            ',' | '}' if ctx == Ctx::Brace => return Some((out, Some(c))),
            '|' | ')' if ctx == Ctx::Ext => return Some((out, Some(c))),
            '\\' => {
                out.push(Node::Lit(*chars.get(*i)?));
                *i += 1;
            }
            '?' | '*' | '+' | '@' if next == Some('(') => {
                *i += 1;
                let branches = parse_branches(chars, i, Ctx::Ext, depth + 1)?;
                let (min, many) = match c {
                    '?' => (0, false),
                    '*' => (0, true),
                    '+' => (1, true),
                    _ => (1, false),
                };
                out.push(Node::Alt {
                    branches,
                    min,
                    many,
                });
            }
            '!' if next == Some('(') => return None,
            '(' => return None,
            '*' if next == Some('*') => {
                *i += 1;
                // A whole segment; within braces or an extglob, guess the
                // wider reading (`**` matches a superset of `*`). Judge by the
                // parsed nodes: an escaped or literal `{`, `,`, `(` or `|`
                // doesn't start a segment.
                let at_start = matches!(out.last(), None | Some(Node::Lit('/') | Node::Dirs));
                match chars.get(*i) {
                    _ if !at_start => out.push(Node::Star),
                    None => out.push(Node::Rest),
                    Some(',' | '}') if ctx == Ctx::Brace => out.push(Node::Rest),
                    Some('|' | ')') if ctx == Ctx::Ext => out.push(Node::Rest),
                    Some('/') => {
                        *i += 1;
                        out.push(Node::Dirs);
                    }
                    // `**x` is a plain star within a segment.
                    Some(_) => out.push(Node::Star),
                }
            }
            '*' => out.push(Node::Star),
            '?' => out.push(Node::One),
            '[' => out.push(parse_class(chars, i)?),
            '{' => {
                let branches = parse_branches(chars, i, Ctx::Brace, depth + 1)?;
                // `{a}` and ranges like `{1..3}` aren't alternatives.
                if branches.len() < 2 {
                    return None;
                }
                out.push(Node::Alt {
                    branches,
                    min: 1,
                    many: false,
                });
            }
            _ => out.push(Node::Lit(c)),
        }
    }
    // An unclosed brace or extglob.
    (ctx == Ctx::Top).then_some((out, None))
}

fn parse_branches(chars: &[char], i: &mut usize, ctx: Ctx, depth: usize) -> Option<Vec<Vec<Node>>> {
    let close = if ctx == Ctx::Brace { '}' } else { ')' };
    let mut branches = Vec::new();
    loop {
        let (seq, end) = parse_seq(chars, i, ctx, depth)?;
        branches.push(seq);
        if end? == close {
            return Some(branches);
        }
    }
}

fn parse_class(chars: &[char], i: &mut usize) -> Option<Node> {
    let negated = matches!(chars.get(*i), Some('!' | '^'));
    if negated {
        *i += 1;
    }
    let mut ranges = Vec::new();
    let mut first = true;
    loop {
        let c = *chars.get(*i)?;
        *i += 1;
        match c {
            ']' if !first => return Some(Node::Class(ranges, negated)),
            // POSIX classes and escapes aren't modelled.
            '[' | '\\' => return None,
            _ => {
                if chars.get(*i) == Some(&'-') && chars.get(*i + 1).is_some_and(|&h| h != ']') {
                    let hi = chars[*i + 1];
                    *i += 2;
                    ranges.push((c, hi));
                } else {
                    ranges.push((c, c));
                }
            }
        }
        first = false;
    }
}

/// Compile `nodes` so that they continue to state `next`; returns the
/// entry state.
fn compile(nodes: &[Node], mut next: usize, states: &mut Vec<State>) -> usize {
    for node in nodes.iter().rev() {
        next = compile_one(node, next, states);
    }
    next
}

fn push(states: &mut Vec<State>, s: State) -> usize {
    states.push(s);
    states.len() - 1
}

fn compile_one(node: &Node, next: usize, states: &mut Vec<State>) -> usize {
    match node {
        Node::Lit(c) => push(states, State::Char(*c, next)),
        Node::One => push(states, State::Seg(next)),
        Node::Class(ranges, negated) => push(
            states,
            State::Class {
                ranges: ranges.clone(),
                negated: *negated,
                next,
            },
        ),
        Node::Star | Node::Rest => {
            let lp = push(states, State::Split(Vec::new()));
            let body = if matches!(node, Node::Star) {
                State::Seg(lp)
            } else {
                State::Any(lp)
            };
            let body = push(states, body);
            states[lp] = State::Split(vec![body, next]);
            lp
        }
        Node::Dirs => {
            // lp: (segment chars then `/`) back to lp, or on to next.
            let lp = push(states, State::Split(Vec::new()));
            let slash = push(states, State::Char('/', lp));
            let seg = push(states, State::Split(Vec::new()));
            let ch = push(states, State::Seg(seg));
            states[seg] = State::Split(vec![ch, slash]);
            states[lp] = State::Split(vec![seg, next]);
            lp
        }
        Node::Alt {
            branches,
            min,
            many,
        } => {
            let alt = |to: usize, states: &mut Vec<State>| {
                let entries: Vec<usize> = branches.iter().map(|b| compile(b, to, states)).collect();
                push(states, State::Split(entries))
            };
            // Compile the branches once, or nested repeats grow the NFA
            // exponentially.
            if *many {
                // A loop that may exit to `next`; one or more enters it by
                // the body.
                let lp = push(states, State::Split(Vec::new()));
                let body = alt(lp, states);
                states[lp] = State::Split(vec![body, next]);
                if *min == 0 {
                    lp
                } else {
                    body
                }
            } else {
                let one = alt(next, states);
                if *min == 0 {
                    push(states, State::Split(vec![one, next]))
                } else {
                    one
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    //! Compare the NFA with a slow set-based oracle that works on the
    //! generated tokens, never on the parsed pattern.
    use super::{Ctx, Glob, MAX_DEPTH};
    use proptest::{
        collection::vec,
        prelude::*,
        sample::select,
        test_runner::{Config, RngSeed, TestRunner},
    };
    use std::{
        cell::RefCell,
        collections::{BTreeMap, BTreeSet},
        time::{Duration, Instant},
    };

    fn config() -> Config {
        let env = Config::default();
        Config {
            cases: env.cases.max(256),
            rng_seed: match env.rng_seed {
                RngSeed::Random => RngSeed::Fixed(0x594f_4e4b),
                fixed => fixed,
            },
            failure_persistence: None,
            ..env
        }
    }

    /// Run a property with [`config`]; a plain function, so the caller can
    /// check its counters afterwards.
    fn check<S: Strategy>(strategy: S, test: impl Fn(S::Value) -> Result<(), TestCaseError>) {
        if let Err(e) = TestRunner::new(config()).run(&strategy, test) {
            panic!("{e}");
        }
    }

    #[derive(Clone, Debug, PartialEq)]
    enum Tok {
        Lit(char),
        One,
        Star,
        Globstar,
        Class { neg: bool, items: Vec<(char, char)> },
        Brace(Vec<Vec<Tok>>),
        Ext(char, Vec<Vec<Tok>>),
    }

    const MAX_TOKENS: usize = 12;
    const MAX_PATH: usize = 24;

    fn class() -> impl Strategy<Value = Tok> {
        // `.-0` spans `/`, and `c-a` is reversed, so it matches nothing.
        let item = prop_oneof![
            4 => (b'a'..=b'e').prop_map(|c| (c as char, c as char)),
            3 => (b'a'..=b'c', b'c'..=b'e').prop_map(|(a, b)| (a as char, b as char)),
            1 => Just(('.', '0')),
            1 => Just(('c', 'a')),
        ];
        (
            any::<bool>(),
            prop::bool::weighted(0.2),
            vec(item, 1..4),
            prop::bool::weighted(0.2),
        )
            .prop_map(|(neg, bracket, mut items, dash)| {
                // `]` is literal only first, `-` only last.
                if bracket {
                    items.insert(0, (']', ']'));
                }
                if dash {
                    items.push(('-', '-'));
                }
                Tok::Class { neg, items }
            })
    }

    fn tokens() -> impl Strategy<Value = Vec<Tok>> {
        let leaf = prop_oneof![
            6 => select(vec!['a', 'b', 'c', '.']).prop_map(Tok::Lit),
            8 => Just(Tok::Lit('/')),
            4 => select("*?[]{}()|,!+@\\^-".chars().collect::<Vec<_>>()).prop_map(Tok::Lit),
            2 => Just(Tok::One),
            2 => Just(Tok::Star),
            5 => Just(Tok::Globstar),
            2 => class(),
        ];
        let tok = leaf.prop_recursive(3, 24, 4, |inner| {
            let branch = vec(inner.clone(), 0..4);
            prop_oneof![
                5 => inner,
                1 => vec(branch.clone(), 2..4).prop_map(Tok::Brace),
                2 => (select(vec!['?', '*', '+', '@']), vec(branch, 1..4))
                    .prop_map(|(op, branches)| Tok::Ext(op, branches)),
            ]
        });
        vec(tok, 0..=MAX_TOKENS).prop_map(|toks| normalize(toks, &mut { MAX_TOKENS }))
    }

    /// Keep at most `left` tokens, nested ones included, and no star whose
    /// text would run into the next token's (`*` `*`, or `*` `*(`).
    fn normalize(toks: Vec<Tok>, left: &mut usize) -> Vec<Tok> {
        let mut out = Vec::new();
        for tok in toks {
            if *left == 0 {
                break;
            }
            let after_star = matches!(out.last(), Some(Tok::Star | Tok::Globstar));
            if after_star && matches!(tok, Tok::Star | Tok::Globstar) {
                continue;
            }
            if after_star && matches!(tok, Tok::Ext('*', _)) {
                out.pop();
            }
            *left -= 1;
            let mut inner =
                |bs: Vec<Vec<Tok>>| bs.into_iter().map(|b| normalize(b, left)).collect();
            out.push(match tok {
                Tok::Brace(bs) => Tok::Brace(inner(bs)),
                Tok::Ext(op, bs) => Tok::Ext(op, inner(bs)),
                tok => tok,
            });
        }
        out
    }

    fn render(toks: &[Tok], ctx: Ctx) -> String {
        let join = |bs: &[Vec<Tok>], ctx, sep: &str| {
            let bs: Vec<String> = bs.iter().map(|b| render(b, ctx)).collect();
            bs.join(sep)
        };
        let mut out = String::new();
        for tok in toks {
            match tok {
                Tok::Lit(c) => {
                    let special = match c {
                        ',' | '}' => ctx == Ctx::Brace,
                        '|' | ')' => ctx == Ctx::Ext,
                        c => "*?[{(\\+@!".contains(*c),
                    };
                    if special {
                        out.push('\\');
                    }
                    out.push(*c);
                }
                Tok::One => out.push('?'),
                Tok::Star => out.push('*'),
                Tok::Globstar => out.push_str("**"),
                Tok::Class { neg, items } => {
                    out.push_str(if *neg { "[!" } else { "[" });
                    for (lo, hi) in items {
                        out.push(*lo);
                        if lo != hi {
                            out.extend(['-', *hi]);
                        }
                    }
                    out.push(']');
                }
                Tok::Brace(bs) => out.push_str(&format!("{{{}}}", join(bs, Ctx::Brace, ","))),
                Tok::Ext(op, bs) => out.push_str(&format!("{op}({})", join(bs, Ctx::Ext, "|"))),
            }
        }
        out
    }

    /// What the token at `i` means; `**` depends on its neighbours.
    fn kind(toks: &[Tok], i: usize) -> &'static str {
        let at_start = i == 0 || toks[i - 1] == Tok::Lit('/');
        match &toks[i] {
            Tok::Lit(_) => "literal",
            Tok::One => "?",
            Tok::Star => "*",
            Tok::Globstar if !at_start => "** as star",
            Tok::Globstar => match toks.get(i + 1) {
                None => "** as rest",
                Some(Tok::Lit('/')) => "** as dirs",
                Some(_) => "** as star",
            },
            Tok::Class { neg: false, .. } => "[…]",
            Tok::Class { neg: true, .. } => "[!…]",
            Tok::Brace(_) => "{…}",
            Tok::Ext('?', _) => "?(…)",
            Tok::Ext('*', _) => "*(…)",
            Tok::Ext('+', _) => "+(…)",
            Tok::Ext(..) => "@(…)",
        }
    }

    fn kinds(toks: &[Tok], out: &mut BTreeSet<&'static str>) {
        for (i, tok) in toks.iter().enumerate() {
            out.insert(kind(toks, i));
            if let Tok::Brace(bs) | Tok::Ext(_, bs) = tok {
                bs.iter().for_each(|b| kinds(b, out));
            }
        }
    }

    /// Whether one path character matches a single-character token.
    fn eats(tok: &Tok, c: char) -> bool {
        match tok {
            Tok::Lit(x) => *x == c,
            Tok::Class { neg, items } => {
                c != '/' && items.iter().any(|&(lo, hi)| lo <= c && c <= hi) != *neg
            }
            _ => c != '/',
        }
    }

    /// The oracle: every position where a match of `toks` that began at one
    /// of `starts` can end. Following all of them at once keeps nested
    /// repeats from blowing up.
    fn ends(toks: &[Tok], path: &[char], starts: &BTreeSet<usize>) -> BTreeSet<usize> {
        let any_branch = |bs: &[Vec<Tok>], at: &BTreeSet<usize>| -> BTreeSet<usize> {
            bs.iter().flat_map(|b| ends(b, path, at)).collect()
        };
        let mut at = starts.clone();
        let mut i = 0;
        while i < toks.len() {
            let tok = &toks[i];
            at = match (kind(toks, i), tok) {
                ("*" | "** as star", _) => at
                    .iter()
                    .flat_map(|&s| {
                        let run = path[s..].iter().take_while(|&&c| c != '/').count();
                        s..=s + run
                    })
                    .collect(),
                ("** as rest", _) => at.iter().flat_map(|&s| s..=path.len()).collect(),
                ("** as dirs", _) => {
                    // The `/` belongs to it.
                    i += 1;
                    let after_slash = |&s: &usize| {
                        let slashes = (s..path.len()).filter(|&p| path[p] == '/');
                        std::iter::once(s).chain(slashes.map(|p| p + 1))
                    };
                    at.iter().flat_map(after_slash).collect()
                }
                (_, Tok::Brace(bs) | Tok::Ext('@', bs)) => any_branch(bs, &at),
                (_, Tok::Ext('?', bs)) => &any_branch(bs, &at) | &at,
                (_, Tok::Ext(op, bs)) => {
                    let mut seen = if *op == '*' { at } else { any_branch(bs, &at) };
                    loop {
                        let more = &seen | &any_branch(bs, &seen);
                        if more == seen {
                            break seen;
                        }
                        seen = more;
                    }
                }
                _ => at
                    .iter()
                    .filter(|&&s| path.get(s).is_some_and(|&c| eats(tok, c)))
                    .map(|s| s + 1)
                    .collect(),
            };
            i += 1;
        }
        at
    }

    fn oracle(toks: &[Tok], path: &str) -> bool {
        let path: Vec<char> = path.chars().collect();
        ends(toks, &path, &BTreeSet::from([0])).contains(&path.len())
    }

    /// Append a path that `toks` should match, steered by `picks`.
    fn witness(toks: &[Tok], picks: &mut impl Iterator<Item = u8>, out: &mut String) {
        let mut i = 0;
        while i < toks.len() {
            let pick = picks.next().unwrap_or(0) as usize;
            let tok = &toks[i];
            match (kind(toks, i), tok) {
                // The last one is a near miss: a star must not cross `/`.
                ("*" | "** as star", _) => out.push_str(["", "a", "b.", "", "a/b"][pick % 5]),
                ("** as rest", _) => out.push_str(["", "a", "b/c"][pick % 3]),
                ("** as dirs", _) => {
                    i += 1;
                    out.push_str(["", "a/", "b/c/"][pick % 3]);
                }
                (kind, Tok::Brace(bs) | Tok::Ext(_, bs)) => {
                    let times = match kind {
                        "?(…)" => pick % 2,
                        "*(…)" => pick % 3,
                        "+(…)" => 1 + pick % 2,
                        _ => 1,
                    };
                    for _ in 0..times {
                        let branch = picks.next().unwrap_or(0) as usize % bs.len();
                        witness(&bs[branch], picks, out);
                    }
                }
                (_, Tok::Lit(c)) => out.push(*c),
                _ => {
                    let fits: Vec<char> = "abcde.-]0".chars().filter(|&c| eats(tok, c)).collect();
                    out.push(*fits.get(pick % fits.len().max(1)).unwrap_or(&'a'));
                }
            }
            i += 1;
        }
    }

    /// A supported pattern and a path that matches it or nearly does.
    fn case() -> impl Strategy<Value = (Vec<Tok>, String)> {
        let edit = (
            0u8..5,
            any::<prop::sample::Index>(),
            select(vec!['a', 'b', '.', '/', ',']),
        );
        (tokens(), vec(any::<u8>(), 0..40), edit).prop_map(|(toks, picks, (op, at, c))| {
            let mut path = String::new();
            witness(&toks, &mut picks.into_iter(), &mut path);
            let mut path: Vec<char> = path.chars().collect();
            let at = at.index(path.len() + 1);
            match op {
                0 => path.insert(at, c),
                1 if at < path.len() => path[at] = c,
                2 if at < path.len() => drop(path.remove(at)),
                _ => {}
            }
            path.truncate(MAX_PATH);
            (toks, path.into_iter().collect())
        })
    }

    fn states_bound(pattern: &str) -> usize {
        2 * pattern.chars().count() + 2
    }

    type Counts = RefCell<BTreeMap<&'static str, u32>>;

    fn count(counts: &Counts, label: &'static str) {
        *counts.borrow_mut().entry(label).or_default() += 1;
    }

    /// Assert that each label was seen in at least `percent` of the cases.
    fn assert_reached(counts: &Counts, minimums: &[(&'static str, u32)]) {
        let counts = counts.borrow();
        let cases = config().cases;
        println!("{cases} cases: {counts:?}");
        for (label, percent) in minimums {
            let seen = counts.get(label).copied().unwrap_or(0);
            assert!(
                seen * 100 >= cases * percent,
                "{label}: only {seen} of {cases} cases, want {percent}%"
            );
        }
    }

    #[test]
    fn matches_agrees_with_oracle() {
        let counts = Counts::default();
        check(case(), |(toks, path)| {
            let pattern = render(&toks, Ctx::Top);
            let glob = Glob::new(&pattern);
            prop_assert!(glob.is_some(), "{pattern:?} should compile");
            let glob = glob.unwrap();
            prop_assert!(
                glob.states.len() <= states_bound(&pattern),
                "{pattern:?} has {} states",
                glob.states.len()
            );
            let want = oracle(&toks, &path);
            prop_assert_eq!(glob.matches(&path), want, "{:?} on {:?}", pattern, path);
            count(&counts, if want { "match" } else { "no match" });
            let mut seen = BTreeSet::new();
            kinds(&toks, &mut seen);
            seen.into_iter().for_each(|k| count(&counts, k));
            Ok(())
        });
        // About half of what the generator yields, so the test can't pass
        // without reaching every construct.
        assert_reached(
            &counts,
            &[
                ("match", 20),
                ("no match", 20),
                ("literal", 44),
                ("?", 18),
                ("*", 16),
                ("** as dirs", 5),
                ("** as rest", 13),
                ("** as star", 23),
                ("[…]", 9),
                ("[!…]", 9),
                ("{…}", 25),
                ("?(…)", 15),
                ("*(…)", 15),
                ("+(…)", 14),
                ("@(…)", 14),
            ],
        );
    }

    #[test]
    fn never_panics_on_garbage() {
        let garbage = |max| {
            let alphabet: Vec<char> = "ab/.*?[]{}()|,!+@\\^-:é".chars().collect();
            vec(select(alphabet), 0..=max).prop_map(|cs| cs.into_iter().collect::<String>())
        };
        let broken = (
            tokens(),
            any::<prop::sample::Index>(),
            prop::option::of(select("*?[]{}()|,!+@\\".chars().collect::<Vec<_>>())),
        )
            .prop_map(|(toks, at, splice)| {
                let mut p: Vec<char> = render(&toks, Ctx::Top).chars().collect();
                let at = at.index(p.len() + 1);
                match splice {
                    Some(c) => p.insert(at, c),
                    None => p.truncate(at),
                }
                p.into_iter().collect()
            });
        let counts = Counts::default();
        check(
            (prop_oneof![garbage(40), broken], garbage(24)),
            |(pattern, path)| {
                match Glob::new(&pattern) {
                    Some(glob) => {
                        prop_assert!(glob.states.len() <= states_bound(&pattern));
                        glob.matches(&path);
                        glob.matches(&pattern);
                        count(&counts, "compiled");
                    }
                    None => count(&counts, "refused"),
                }
                Ok(())
            },
        );
        assert_reached(&counts, &[("compiled", 19), ("refused", 30)]);

        let nested = |n: usize| format!("{}a{}", "@(".repeat(n), ")".repeat(n));
        assert!(Glob::new(&nested(MAX_DEPTH)).is_some_and(|g| g.matches("a")));
        assert!(Glob::new(&nested(MAX_DEPTH + 1)).is_none());
        // Nesting too deep for the parser's stack is refused, not a crash.
        for open in ["@(", "{", "{a,@("] {
            assert!(Glob::new(&open.repeat(10_000)).is_none(), "{open}");
        }
    }

    #[test]
    fn unsupported_forms_are_none() {
        const CLOSED: [&str; 6] = ["!(a)", "{1..3}", "{a}", "(a|b)", "[[:alpha:]]", "[\\d]"];
        const UNCLOSED: [&str; 4] = ["[a", "{a,b", "@(a", "\\"];
        for form in CLOSED.iter().chain(&UNCLOSED) {
            assert!(Glob::new(form).is_none(), "{form}");
        }
        check((tokens(), tokens()), |(prefix, suffix)| {
            let top = render(&prefix, Ctx::Top);
            let ext = render(&prefix, Ctx::Ext);
            // The `/` keeps a last `*` from joining `(a|b)` as an extglob.
            let ok = format!("{top}/a{}", render(&suffix, Ctx::Top));
            prop_assert!(Glob::new(&ok).is_some(), "{ok:?} should compile");
            for form in CLOSED {
                for p in [
                    format!("{top}/{form}{}", render(&suffix, Ctx::Top)),
                    format!("@({ext}/{form}{}|b)", render(&suffix, Ctx::Ext)),
                ] {
                    prop_assert!(Glob::new(&p).is_none(), "{p:?}");
                }
            }
            // A suffix could close these.
            for form in UNCLOSED {
                let p = format!("{top}/{form}");
                prop_assert!(Glob::new(&p).is_none(), "{p:?}");
            }
            Ok(())
        });
    }

    #[test]
    fn nested_60_tokens_is_fast() {
        let yes = "a".repeat(200);
        let no = format!("{}b", "a".repeat(199));
        for ops in ["+", "*+?@"] {
            let mut pattern: String = ops
                .chars()
                .cycle()
                .take(59)
                .flat_map(|op| [op, '('])
                .collect();
            pattern.push('a');
            pattern.push_str(&")".repeat(59));
            let started = Instant::now();
            let glob = Glob::new(&pattern).expect("compiles");
            // Each path character visits each state at most once, so this
            // bounds the number of steps.
            assert!(glob.states.len() <= states_bound(&pattern), "{ops}");
            assert!(glob.matches(&yes), "{ops}");
            assert!(!glob.matches(&no), "{ops}");
            assert!(started.elapsed() < Duration::from_secs(5), "{ops}");
        }
    }

    #[test]
    fn regressions() {
        for (pattern, path, want) in [
            // `**` next to a literal `{`, `,`, `(` or `|` isn't a segment.
            (r"a\{**", "a{x/y", false),
            ("a,**", "a,x/y", false),
            ("**,x", "a/b,x", false),
            (r"a\(**", "a(x/y", false),
            ("a|**", "a|x/y", false),
            ("@(a,**|b)", "a,x/y", false),
            ("{**|a,b}", "x/y|a", false),
            // Next to a real separator it still is.
            ("{**/a,b}", "x/y/a", true),
            ("{a/**,b}/c", "a/x/y/c", true),
        ] {
            let glob = Glob::new(pattern).unwrap_or_else(|| panic!("{pattern} compiles"));
            assert_eq!(glob.matches(path), want, "{pattern} on {path}");
        }
    }
}
