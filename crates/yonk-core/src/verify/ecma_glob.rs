//! The picomatch/micromatch glob dialect that Vitest `include` and Jest
//! `testMatch` use, compiled to a small NFA: `*`, `?`, `**` (whole
//! segments), `[a-z]` / `[!x]` classes, `{a,b}` braces and the `?(…)`,
//! `*(…)`, `+(…)`, `@(…)` extglobs. Matching simulates the NFA state set,
//! so no pattern can blow up. Anything else (`!(…)`, `{1..3}`, regex
//! groups, POSIX classes, an unclosed bracket) is unsupported:
//! [`Glob::new`] returns `None` and the caller falls back to its
//! conservative answer.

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
        let (nodes, end) = parse_seq(&chars, &mut i, Ctx::Top)?;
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
fn parse_seq(chars: &[char], i: &mut usize, ctx: Ctx) -> Option<(Vec<Node>, Option<char>)> {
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
                let branches = parse_branches(chars, i, Ctx::Ext)?;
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
                // wider reading (`**` matches a superset of `*`).
                let at_start = *i == 2 || matches!(chars[*i - 3], '/' | '{' | ',' | '(' | '|');
                match chars.get(*i) {
                    _ if !at_start => out.push(Node::Star),
                    None | Some('}' | ',' | ')' | '|') => out.push(Node::Rest),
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
                let branches = parse_branches(chars, i, Ctx::Brace)?;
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

fn parse_branches(chars: &[char], i: &mut usize, ctx: Ctx) -> Option<Vec<Vec<Node>>> {
    let close = if ctx == Ctx::Brace { '}' } else { ')' };
    let mut branches = Vec::new();
    loop {
        let (seq, end) = parse_seq(chars, i, ctx)?;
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
            let tail = if *many {
                // Zero or more: a loop that may exit to `next`.
                let lp = push(states, State::Split(Vec::new()));
                let body = alt(lp, states);
                states[lp] = State::Split(vec![body, next]);
                lp
            } else {
                next
            };
            if *min == 0 && !*many {
                let one = alt(next, states);
                push(states, State::Split(vec![one, next]))
            } else if *min == 0 {
                tail
            } else {
                alt(tail, states)
            }
        }
    }
}
