//! Exercise the whitespace-insensitive merge (`merge/whitespace.rs`) through
//! the public file merger: one side re-spaces lines, the other edits tokens.
use proptest::{strategy::ValueTree, test_runner::TestRunner};
use std::path::Path;
use yonk_core::{line, merge_files, MergeOptions, MergeOutcome};

use proptest::{
    prelude::*,
    test_runner::{Config, RngSeed},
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

const PATHS: [&str; 3] = ["x.js", "x.ts", "x.go"];

fn merge(path: &str, b: &str, o: &str, t: &str) -> Option<String> {
    match merge_files(Path::new(path), b, o, t, &MergeOptions::default()).unwrap() {
        MergeOutcome::Clean(s) => Some(s),
        MergeOutcome::Conflict { .. } => None,
    }
}

// ---- model: a statement is tokens plus the gaps between them ----

/// What sits between two tokens.
#[derive(Clone, Debug)]
enum Gap {
    Tight,
    Space(&'static str),
    Break(&'static str),
}

#[derive(Clone, Debug)]
struct Stmt {
    tokens: Vec<String>,
    gaps: Vec<Gap>,
    blank_before: usize,
    indent: &'static str,
    trail: &'static str,
}

const INDENT: &str = "    ";
const KINDS: u8 = 11;

fn is_word(c: char) -> bool {
    c.is_alphanumeric() || c == '_' || c == '$'
}

fn is_op(c: char) -> bool {
    "+-*/%<>=&|^!~?:.".contains(c)
}

fn binary(t: &str) -> bool {
    matches!(t, "=" | "+" | "*")
}

fn comment(t: &str) -> bool {
    t.starts_with("//") || t.starts_with("/*")
}

/// The gap a formatter would put between `p` and `n`.
fn canonical(p: &str, n: &str) -> Gap {
    let spaced = binary(p)
        || binary(n)
        || matches!(p, "," | "if" | "{" | "return")
        || matches!(n, "{" | "}")
        || comment(p)
        || comment(n)
        || (p.chars().last().is_some_and(is_word) && n.chars().next().is_some_and(is_word));
    if spaced {
        Gap::Space(" ")
    } else {
        Gap::Tight
    }
}

fn stmt(tokens: Vec<String>) -> Stmt {
    let gaps = tokens.windows(2).map(|w| canonical(&w[0], &w[1])).collect();
    Stmt {
        tokens,
        gaps,
        blank_before: 0,
        indent: INDENT,
        trail: "",
    }
}

fn words(s: &str) -> Vec<String> {
    s.split(' ').map(str::to_owned).collect()
}

/// Whether a line break between tokens `i` and `i + 1` leaves the program
/// unchanged (and parsing).
fn may_break(tokens: &[String], i: usize, go: bool) -> bool {
    let (p, n) = (tokens[i].as_str(), tokens[i + 1].as_str());
    if comment(p) || comment(n) || p == "return" {
        return false;
    }
    let header = p == ")" && tokens[0] == "if" && n != "{";
    matches!(p, "(" | "," | "." | "{")
        || binary(p)
        || n == "}"
        || (!go && (n == "." || p == ";" || header))
}

/// Statement kind `kind`, with names made unique by `n`.
fn statement(kind: u8, n: usize, go: bool) -> Stmt {
    let semi = if go { "" } else { " ;" };
    let lit = |parts: &[&str], tail: &str| {
        let mut t: Vec<String> = parts.iter().map(|p| p.to_string()).collect();
        if !tail.is_empty() {
            t.extend(words(tail.trim()));
        }
        t
    };
    let a = format!("a{n}");
    let b = format!("b{n}");
    let call = format!("call{n}");
    let v = format!("v{n}");
    let string = if go { "\"x  y\"" } else { "'x  y'" };
    let tokens = match kind {
        0 => lit(&[&call, "(", string, ",", &a, ")"], semi),
        1 => words(&format!("{v} = {a} + {b} * 2{semi}")),
        2 => {
            let mut t = words(&format!("{call} ( {a} ){semi}"));
            t.push("// note  é✓".into());
            t
        }
        3 => lit(&["/* c  d */", &call, "(", &b, ")"], semi),
        4 => lit(&[&call, "(", "`t  u`", ",", &a, ")"], semi),
        5 => lit(&[&call, "(", "`t  u\n  v  w`", ",", &a, ")"], semi),
        6 if !go => words(&format!("{v} = s{n} . replace ( /a  b/g , {a} ){semi}"))
            .into_iter()
            // `words` splits the regex at its spaces: join it back.
            .fold(Vec::new(), |mut out: Vec<String>, t| {
                match out.last_mut() {
                    Some(last) if last.starts_with('/') && !last.ends_with("/g") => {
                        last.push(' ');
                        last.push_str(&t);
                    }
                    _ => out.push(t),
                }
                out
            }),
        6 => words(&format!("{v} = {a} + - {b}")),
        7 => words(&format!("q{n} . map ( f{n} ) . then ( g{n} ){semi}")),
        8 if go => words(&format!("if {a} {{ g{n} ( {b} ) }}")),
        8 => words(&format!("if ( {a} ) {{ g{n} ( {b} ) ; }}")),
        9 if !go => words(&format!("if ( {a} ) g{n} ( {b} ) ;")),
        9 => words(&format!("{call} ( {a} , {b} )")),
        _ => words(&format!("{call} ( {a} , {b} , c{n} ){semi}")),
    };
    let mut s = stmt(tokens);
    // Block `if`s are over three lines; a braceless one has its body below.
    for i in 0..s.gaps.len() {
        let (p, next) = (s.tokens[i].as_str(), s.tokens[i + 1].as_str());
        match kind {
            8 if p == "{" => s.gaps[i] = Gap::Break("        "),
            8 if next == "}" => s.gaps[i] = Gap::Break(INDENT),
            9 if !go && p == ")" && next != ";" => s.gaps[i] = Gap::Break("        "),
            _ => {}
        }
    }
    s
}

/// One statement's lines, without the final newline.
fn render_stmt(s: &Stmt) -> String {
    let mut out = String::from(s.indent);
    for (i, t) in s.tokens.iter().enumerate() {
        out.push_str(t);
        let Some(next) = s.tokens.get(i + 1) else {
            break;
        };
        match s.gaps[i] {
            Gap::Break(indent) => {
                out.push('\n');
                out.push_str(indent);
            }
            Gap::Space(sp) => out.push_str(sp),
            Gap::Tight => {
                let (x, y) = (t.chars().last().unwrap(), next.chars().next().unwrap());
                if is_word(x) && is_word(y) || is_op(x) && is_op(y) {
                    out.push(' ');
                }
            }
        }
    }
    out.push_str(s.trail);
    out
}

fn render(path: &str, stmts: &[Stmt]) -> String {
    let go = path.ends_with(".go");
    let mut out = String::from(if go {
        "package p\n\nfunc f() {\n"
    } else {
        "function f() {\n"
    });
    for s in stmts {
        out.push_str(&"\n".repeat(s.blank_before));
        out.push_str(&render_stmt(s));
        out.push('\n');
    }
    out.push_str(if go {
        "}\n\nfunc g() int {\n    return 0\n}\n"
    } else {
        "}\n\nfunction g() {\n    return 0;\n}\n"
    });
    out
}

// ---- generator ----

/// Statement index (modulo), gap choices, indent, trailing blanks, blanks.
type Respace = (usize, Vec<u8>, u8, u8, usize);
/// Which re-spaced statement, offset from it (0..3 is -1..=1), op, pick.
type Edit = (usize, usize, u8, usize);

#[derive(Clone, Debug)]
struct Seed {
    kinds: Vec<u8>,
    /// Copy statement `.0` over statement `.1`.
    dup: Option<(usize, usize)>,
    /// Statements base breaks at the `.1`th allowed place (so a side can
    /// join them).
    splits: Vec<(usize, usize)>,
    respace: Vec<Respace>,
    edits: Vec<Edit>,
}

fn seed() -> impl Strategy<Value = Seed> {
    let respace = (
        0usize..8,
        prop::collection::vec(0u8..16, 24),
        0u8..6,
        0u8..4,
        0usize..3,
    );
    let edit = (0usize..3, 0usize..3, 0u8..5, 0usize..16);
    (
        prop::collection::vec(0u8..KINDS, 3..7),
        prop::option::of((0usize..8, 0usize..8)),
        prop::collection::vec((0usize..8, 0usize..12), 0..3),
        prop::collection::vec(respace, 1..4),
        prop::collection::vec(edit, 1..3),
    )
        .prop_map(|(kinds, dup, splits, respace, edits)| Seed {
            kinds,
            dup,
            splits,
            respace,
            edits,
        })
}

fn base(seed: &Seed, go: bool) -> Vec<Stmt> {
    let mut v: Vec<Stmt> = seed
        .kinds
        .iter()
        .enumerate()
        .map(|(n, &k)| statement(k, n, go))
        .collect();
    let len = v.len();
    if let Some((from, to)) = seed.dup {
        v[to % len] = v[from % len].clone();
    }
    for &(i, at) in &seed.splits {
        let s = &mut v[i % len];
        let places: Vec<usize> = (0..s.gaps.len())
            .filter(|&g| may_break(&s.tokens, g, go))
            .collect();
        if !places.is_empty() {
            s.gaps[places[at % places.len()]] = Gap::Break("        ");
        }
    }
    v
}

/// The whitespace side: the same tokens, laid out differently.
fn respaced(base: &[Stmt], seed: &Seed, go: bool) -> Vec<Stmt> {
    let mut v = base.to_vec();
    for (i, gaps, indent, trail, blank) in &seed.respace {
        let i = i % base.len();
        let s = &mut v[i];
        for g in 0..s.gaps.len() {
            s.gaps[g] = match gaps[g % gaps.len()] {
                0 => Gap::Tight,
                1 => Gap::Space(" "),
                2 => Gap::Space("  "),
                3 => Gap::Space("\t"),
                4 if may_break(&s.tokens, g, go) => Gap::Break("      "),
                // Join a line base had split.
                5 | 6 if matches!(s.gaps[g], Gap::Break(_)) => {
                    canonical(&s.tokens[g], &s.tokens[g + 1])
                }
                _ => s.gaps[g].clone(),
            };
        }
        s.indent = match indent {
            0 => "  ",
            1 => "      ",
            2 => "\t",
            _ => INDENT,
        };
        s.trail = ["", "", " ", "\t "][usize::from(*trail)];
        s.blank_before = *blank;
    }
    v
}

fn identifier(t: &str) -> bool {
    t.chars().next().is_some_and(|c| c.is_alphabetic())
        && t.chars().all(is_word)
        && !matches!(t, "if" | "return")
}

/// Replace token `i`, keeping base's gaps.
fn set_token(s: &mut Stmt, i: usize, new: String) {
    s.tokens[i] = new;
}

/// Insert `, name` before the `)` at `at`.
fn add_argument(s: &mut Stmt, at: usize, name: String) {
    s.tokens.splice(at..at, [",".to_owned(), name]);
    s.gaps
        .splice(at - 1..at, [Gap::Tight, Gap::Space(" "), Gap::Tight]);
}

/// The token side: base's layout with one or two edits next to a re-spaced
/// statement.
fn edited(base: &[Stmt], seed: &Seed, go: bool) -> Vec<Stmt> {
    let mut v = base.to_vec();
    for (n, &(which, offset, op, pick)) in seed.edits.iter().enumerate() {
        let target = seed.respace[which % seed.respace.len()].0 % base.len();
        let i = (target + offset).saturating_sub(1).min(v.len() - 1);
        match op {
            1 => {
                let at = v[i].tokens.iter().rposition(|t| t == ")");
                match at {
                    Some(at) if v[i].tokens[0] != "if" && v[i].tokens[at - 1] != "(" => {
                        add_argument(&mut v[i], at, format!("new{n}"));
                    }
                    _ => v.insert(i, statement(10, 90 + n, go)),
                }
            }
            2 if v.len() > 1 => {
                v.remove(i);
            }
            3 => v.insert(i + pick % 2, statement((pick % 4) as u8, 80 + n, go)),
            // Spaces inside a literal or comment.
            4 if v[i].tokens.iter().any(|t| t.contains("  ")) => {
                let j = v[i].tokens.iter().position(|t| t.contains("  ")).unwrap();
                let new = v[i].tokens[j].replacen("  ", if n == 0 { " " } else { "   " }, 1);
                set_token(&mut v[i], j, new);
            }
            _ => {
                let names: Vec<usize> = (0..v[i].tokens.len())
                    .filter(|&j| identifier(&v[i].tokens[j]))
                    .collect();
                if !names.is_empty() {
                    let j = names[pick % names.len()];
                    let new = if pick % 3 == 0 {
                        format!("{}", 700 + n)
                    } else {
                        format!("new{n}")
                    };
                    // A number can't name a function, a target or a method.
                    let num = new.starts_with('7')
                        && (j == 0
                            || v[i].tokens[j - 1] == "."
                            || v[i]
                                .tokens
                                .get(j + 1)
                                .is_some_and(|t| matches!(t.as_str(), "(" | "." | "=")));
                    set_token(&mut v[i], j, if num { format!("new{n}") } else { new });
                }
            }
        }
    }
    v
}

/// Base, the whitespace side and the token side of `seed` as `path`.
fn case(path: &str, seed: &Seed) -> [String; 3] {
    let go = path.ends_with(".go");
    let b = base(seed, go);
    [
        render(path, &b),
        render(path, &respaced(&b, seed, go)),
        render(path, &edited(&b, seed, go)),
    ]
}

// ---- oracle ----

/// `text` with layout whitespace dropped: literals and comments verbatim, one
/// space kept between two words or two operators, and (Go) a `;` where a
/// newline ends a statement. Written apart from the merger's own lexer.
fn norm(text: &str, go: bool) -> String {
    let c: Vec<char> = text.chars().collect();
    let mut out = String::new();
    // The last character of code (not of a comment) since the last `;`.
    let mut last: Option<char> = None;
    let mut ws = false;
    let mut i = 0;
    while i < c.len() {
        let ch = c[i];
        let next = c.get(i + 1).copied();
        if ch.is_whitespace() {
            let ends = |l: char| is_word(l) || "'\"`)]}".contains(l);
            if go && ch == '\n' && last.is_some_and(ends) {
                out.push(';');
                last = None;
            }
            ws = true;
            i += 1;
            continue;
        }
        if ws {
            let prev = out.chars().last();
            if prev.is_some_and(|p| is_word(p) && is_word(ch) || is_op(p) && is_op(ch)) {
                out.push(' ');
            }
            ws = false;
        }
        if ch == '/' && next == Some('/') {
            let start = i;
            while i < c.len() && c[i] != '\n' {
                i += 1;
            }
            let body: String = c[start..i].iter().collect();
            out.push_str(body.trim_end());
            out.push('\n');
            continue;
        }
        if ch == '/' && next == Some('*') {
            let start = i;
            i += 2;
            while i < c.len() && !(c[i - 1] == '*' && c[i] == '/' && i > start + 2) {
                i += 1;
            }
            i = (i + 1).min(c.len());
            out.extend(&c[start..i]);
            continue;
        }
        let regex = !go && ch == '/' && matches!(last, None | Some('(' | ',' | '='));
        if regex || "'\"`".contains(ch) {
            let start = i;
            let mut class = false;
            i += 1;
            while i < c.len() {
                if c[i] == '\\' && !(go && ch == '`') {
                    i += 2;
                    continue;
                }
                if regex && c[i] == '[' {
                    class = true;
                } else if regex && c[i] == ']' {
                    class = false;
                } else if c[i] == ch && !class {
                    break;
                }
                i += 1;
            }
            i = (i + 1).min(c.len());
            out.extend(&c[start..i]);
            last = Some(if regex { 'x' } else { ch });
            continue;
        }
        // Go lets `;` be left out before a closer.
        if go && matches!(ch, '}' | ')') && out.ends_with(';') {
            out.pop();
        }
        out.push(ch);
        last = Some(ch).filter(|&l| l != ';');
        i += 1;
    }
    out
}

#[test]
fn norm_drops_only_layout() {
    let js = |s: &str| norm(s, false);
    let go = |s: &str| norm(s, true);
    assert_eq!(js("f( a,\n\t'x  y' ) ;  "), "f(a,'x  y');");
    assert_ne!(js("return x;"), js("returnx;"));
    assert_ne!(js("a + +b;"), js("a ++b;"));
    assert_ne!(js("f('a  b');"), js("f('a b');"));
    assert_ne!(js("f(`a\n  b`);"), js("f(`a\nb`);"));
    assert_ne!(js("s.replace(/a  b/g, c);"), js("s.replace(/a b/g, c);"));
    assert_ne!(js("f(/* a  b */);"), js("f(/* a b */);"));
    assert_eq!(js("f(); // a  b  "), js("f();// a  b"));
    assert_ne!(js("f(); // a\ng();"), js("f(); // a g();"));
    assert_eq!(go("if a {\n\tg()\n}\n"), go("if a { g() }\n"));
    assert_ne!(go("a()\nb()"), go("a() b()"));
    assert_ne!(go("return\nx"), go("return x"));
    assert_eq!(go("f(a, // c\n\tb)"), go("f(a,  // c\nb)"));
}

// ---- Python: indentation is syntax ----

/// A Python body as (block depth, line).
type Body = Vec<(usize, String)>;

/// `def f():`, a statement, an `if` with a two-line body, two statements.
fn python_base() -> Body {
    [
        (1, "a(1)"),
        (1, "if c:"),
        (2, "b(2)"),
        (2, "d(3)"),
        (1, "e(4)"),
        (1, "h(5)"),
    ]
    .map(|(d, l)| (d, l.to_owned()))
    .into()
}

/// `width` is the indent of the `if` body below the `if`.
fn python(body: &Body, width: usize) -> String {
    let mut out = String::from("def f():\n");
    for (depth, line) in body {
        out.push_str(&" ".repeat(4 + (depth - 1) * width));
        out.push_str(line);
        out.push('\n');
    }
    out.push_str("\ndef g():\n    return 0\n");
    out
}

/// The body of `def f` in `text` by an indent stack; `None` when the
/// indentation is not valid Python.
fn python_body(text: &str) -> Option<Body> {
    let mut stack = vec![0];
    let mut opened = true;
    let mut out = Vec::new();
    for line in text.strip_prefix("def f():\n")?.lines() {
        if line.starts_with("def g") {
            return Some(out);
        }
        if line.trim().is_empty() {
            continue;
        }
        let width = line.len() - line.trim_start().len();
        if opened {
            if width <= *stack.last()? {
                return None;
            }
            stack.push(width);
        } else {
            while width < *stack.last()? {
                stack.pop();
            }
            if width != *stack.last()? {
                return None;
            }
        }
        opened = line.trim_end().ends_with(':');
        out.push((stack.len() - 1, line.trim().to_owned()));
    }
    None
}

/// [`python_base`] with `before[i]` blank lines above line `i`; the same with
/// `after[i]`; and the first with `count` lines from `at` edited (`op` 0),
/// replaced by one (1) or deleted (2). Last, the edit without blank lines.
fn python_blanks(
    before: &[usize],
    after: &[usize],
    at: usize,
    count: usize,
    op: u8,
) -> [String; 4] {
    let body = python_base();
    let end = (at + count).min(body.len());
    let lay = |blanks: &[usize], edit: bool| {
        let mut out = Body::new();
        for (i, (depth, line)) in body.iter().enumerate() {
            let hit = edit && (at..end).contains(&i);
            // The `if` and its body stay valid: a header is only edited, and
            // a body never loses its last line.
            let fixed = line.ends_with(':') || i == 3;
            if hit && op == 2 && !fixed {
                continue;
            }
            if hit && op == 1 && !fixed && i > at {
                continue;
            }
            out.extend((0..blanks[i]).map(|_| (1, String::new())));
            let line = match hit {
                true if line.ends_with(':') => "if z:".to_owned(),
                true => format!("new{i}(9)"),
                false => line.clone(),
            };
            out.push((*depth, line));
        }
        // `python` indents blank lines too: make them empty.
        python(&out, 4).replace("    \n", "\n")
    };
    [
        lay(before, false),
        lay(after, false),
        lay(before, true),
        lay(&[0; 6], true),
    ]
}

// ---- properties ----

/// Both sides changing one run of spaces in a literal or comment, `render`ed
/// with that run `n` wide, and the other tokens of the statement.
fn literal(kind: u8, n: usize, go: bool) -> Stmt {
    let mut s = statement(kind, 1, go);
    for t in &mut s.tokens {
        *t = t.replacen("  ", &" ".repeat(n), 1);
    }
    s
}

/// Kinds of [`statement`] that hold a literal or comment with a run of spaces.
fn literal_kinds(go: bool) -> &'static [u8] {
    if go {
        &[0, 2, 3, 4, 5]
    } else {
        &[0, 2, 3, 4, 5, 6]
    }
}

fn damage(text: &str, cut: usize, garbage: &str, how: u8) -> String {
    let at = text
        .char_indices()
        .map(|(i, _)| i)
        .nth(cut % text.chars().count())
        .unwrap();
    match how {
        0 => text[..at].to_owned(),
        1 => format!("{}{garbage}{}", &text[..at], &text[at..]),
        2 => text.trim_end_matches('\n').to_owned(),
        // Inside a comment, so the file still parses and reaches the merger.
        _ => {
            let mut lines: Vec<String> = text.split('\n').map(str::to_owned).collect();
            let i = 1 + cut % (lines.len() - 1);
            let safe = garbage.replace(['\r', '\n'], " ").replace("*/", "* /");
            lines.insert(i, format!("    /* {safe} */"));
            lines.join("\n")
        }
    }
}

proptest! {
    #![proptest_config(config())]

    #[test]
    fn clean_result_is_the_token_side(seed in seed()) {
        for path in PATHS {
            let go = path.ends_with(".go");
            let [b, ws, tok] = case(path, &seed);
            prop_assert_eq!(norm(&ws, go), norm(&b, go), "not layout only: {} {:?}", b, ws);
            for x in [&ws, &tok] {
                for (l, r) in [(x, &b), (&b, x), (x, x)] {
                    let got = merge(path, &b, l, r);
                    prop_assert_eq!(got.as_ref(), Some(x), "{} {:?} {:?} {:?}", path, b, l, r);
                }
            }
            let left = merge(path, &b, &ws, &tok);
            let right = merge(path, &b, &tok, &ws);
            prop_assert_eq!(left.is_some(), right.is_some(), "{} {:?} {:?} {:?}", path, b, ws, tok);
            for result in [left, right].into_iter().flatten() {
                prop_assert_eq!(
                    norm(&result, go),
                    norm(&tok, go),
                    "{} base {:?} ws {:?} tok {:?} result {:?}",
                    path, b, ws, tok, result
                );
            }
        }
    }

    #[test]
    fn divergent_literal_whitespace_conflicts(
        seed in seed(),
        kind in 0usize..6,
        at in 0usize..8,
        widths in prop::sample::subsequence(vec![1usize, 3, 4, 5], 2),
        respace_ours in any::<bool>(),
    ) {
        for path in PATHS {
            let go = path.ends_with(".go");
            let kinds = literal_kinds(go);
            let kind = kinds[kind % kinds.len()];
            let mut b = base(&seed, go);
            let at = at % b.len();
            b[at] = literal(kind, 2, go);
            let mut sides = [b.clone(), b.clone()];
            for (side, &w) in sides.iter_mut().zip(&widths) {
                side[at] = literal(kind, w, go);
            }
            // One side also re-spaces the literal's line, outside it.
            let side = &mut sides[usize::from(!respace_ours)][at];
            side.indent = "  ";
            side.trail = "  ";
            for gap in &mut side.gaps {
                if matches!(gap, Gap::Space(_)) {
                    *gap = Gap::Space("  ");
                }
            }
            let [o, t] = sides.map(|s| render(path, &s));
            let b = render(path, &b);
            for (l, r) in [(&o, &t), (&t, &o)] {
                let got = merge(path, &b, l, r);
                prop_assert_eq!(got, None, "{} {:?} {:?} {:?}", path, b, l, r);
            }
        }
    }

    #[test]
    fn python_reindent_is_never_layout(
        shape in 0u8..3,
        width in prop::sample::select(vec![2usize, 3, 6, 8]),
        line in 0usize..6,
        swap_token in any::<bool>(),
    ) {
        let b = python_base();
        let mut moved = b.clone();
        let mut new_width = 4;
        let target = match shape {
            // `e(4)` moves into the body, `d(3)` out of it.
            0 => { moved[4].0 = 2; 4 }
            1 => { moved[3].0 = 1; 3 }
            // The body is re-indented.
            _ => { new_width = width; 2 }
        };
        // The edit is on the moved line or a neighbour.
        let i = (target + line % 3).saturating_sub(1);
        let text = if swap_token {
            if b[i].1.ends_with(':') { "if z:".to_owned() } else { "z(9)".to_owned() }
        } else {
            b[i].1.replace('c', "c and z").replace(char::is_numeric, "9")
        };
        let mut edit = b.clone();
        edit[i].1 = text.clone();
        let mut want = moved.clone();
        want[i].1 = text;
        let (bt, mt, et) = (python(&b, 4), python(&moved, new_width), python(&edit, 4));
        for (l, r) in [(&mt, &et), (&et, &mt)] {
            if let Some(got) = merge("x.py", &bt, l, r) {
                prop_assert_eq!(
                    python_body(&got),
                    Some(want.clone()),
                    "{:?} {:?} {:?} {:?}", bt, l, r, got
                );
            }
        }
    }

    /// Bead yonk-8v4xz: one side only adds or removes blank lines, the other
    /// edits, replaces or deletes lines.
    #[test]
    fn python_blank_lines_never_decide_the_code(
        before in prop::collection::vec(0usize..3, 6),
        after in prop::collection::vec(0usize..3, 6),
        at in 0usize..6,
        count in 1usize..4,
        op in 0u8..3,
    ) {
        let [bt, lt, et, want] = python_blanks(&before, &after, at, count, op);
        let want = python_body(&want);
        prop_assert!(want.is_some());
        let left = merge("x.py", &bt, &lt, &et);
        let right = merge("x.py", &bt, &et, &lt);
        prop_assert_eq!(left.is_some(), right.is_some(), "{:?} {:?} {:?}", bt, lt, et);
        // Git's own line merge can take a blank line swapped with `e(4)` for
        // `e(4)` moved, and keep the line the edit deletes. That merge is
        // clean before `whitespace::merge` is asked: not judged here.
        if line::merge_lines(&bt, &lt, &et, &Default::default()).conflicts == 0 {
            return Ok(());
        }
        for got in [left, right].into_iter().flatten() {
            prop_assert_eq!(
                python_body(&got),
                want.clone(),
                "{:?} {:?} {:?} {:?}", bt, lt, et, got
            );
        }
    }

    #[test]
    fn damaged_python_never_panics(
        before in prop::collection::vec(0usize..3, 6),
        after in prop::collection::vec(0usize..3, 6),
        cut in 0usize..200,
        how in 0u8..3,
        garbage in prop::collection::vec(
            prop::sample::select(vec![
                "\"\"\"", "'''", "\"", "'", "#", "\\", "f\"{", "f'''{", "{", "}", "é✓",
                "\r", "\r\n", "\n", " ",
            ]),
            1..10,
        ),
    ) {
        let [b, l, e, _] = python_blanks(&before, &after, 2, 3, 1);
        let files = [b, l, e];
        for i in 0..3 {
            let bad = damage(&files[i], cut, &garbage.concat(), how);
            let mut texts = files.each_ref().map(String::as_str);
            texts[i] = &bad;
            let [b, o, t] = texts;
            merge("x.py", b, o, t);
            merge("x.py", b, t, o);
        }
    }

    #[test]
    fn damaged_inputs_never_panic(
        seed in seed(),
        cut in 0usize..600,
        how in 0u8..4,
        garbage in prop::collection::vec(
            prop::sample::select(vec!["\"", "'", "`", "/", "/*", "*/", "\\", "${", "é✓", "\r", "\r\n", " "]),
            1..10,
        ),
    ) {
        for path in PATHS {
            let files = case(path, &seed);
            for i in 0..3 {
                let bad = damage(&files[i], cut, &garbage.concat(), how);
                let mut texts = files.each_ref().map(String::as_str);
                texts[i] = &bad;
                let [b, o, t] = texts;
                // `merge` unwraps: an error fails as a panic does.
                merge(path, b, o, t);
                merge(path, b, t, o);
            }
        }
    }
}

/// Count the clean results git's line merge would conflict on: the property
/// above is vacuous without them. Other mergers take some of these cases too,
/// so the floors are set above what they reach with `whitespace::merge`
/// switched off (JS and TS 71, Go 6; joined or split: about 27 and 1).
#[test]
fn generator_reaches_the_merger() {
    let mut runner = TestRunner::new(Config {
        rng_seed: RngSeed::Fixed(0x594f_4e4b),
        ..config()
    });
    let strategy = seed();
    let mut clean = [0; 3];
    let mut relaid = [0; 3];
    for _ in 0..256 {
        let seed = strategy.new_tree(&mut runner).unwrap().current();
        for (i, path) in PATHS.into_iter().enumerate() {
            let [b, ws, tok] = case(path, &seed);
            if line::merge_lines(&b, &ws, &tok, &Default::default()).conflicts > 0
                && merge(path, &b, &ws, &tok).is_some()
            {
                clean[i] += 1;
                // A join or split: the whitespace side has other lines.
                let lines = |s: &str| s.lines().filter(|l| !l.trim().is_empty()).count();
                relaid[i] += usize::from(lines(&b) != lines(&ws));
            }
        }
    }
    let above = |n: [usize; 3], floor: [usize; 3]| n.iter().zip(floor).all(|(&n, f)| n >= f);
    assert!(above(clean, [100, 100, 40]), "{clean:?}");
    assert!(above(relaid, [40, 40, 10]), "{relaid:?}");
}

/// The Python property is vacuous unless `whitespace::merge` takes some of
/// its cases: count the clean results git's line merge would conflict on.
/// 30 of 132 as written, and none with `whitespace::merge` off for Python.
#[test]
fn python_generator_reaches_the_merger() {
    let (mut clean, mut conflicts) = (0, 0);
    for at in 0..6 {
        for count in 1..4 {
            for op in 0..3 {
                for gap in 0..6 {
                    let mut after = [1; 6];
                    after[gap] = 0;
                    let [b, l, e, _] = python_blanks(&[1; 6], &after, at, count, op);
                    if line::merge_lines(&b, &l, &e, &Default::default()).conflicts > 0 {
                        conflicts += 1;
                        clean += usize::from(merge("x.py", &b, &l, &e).is_some());
                    }
                }
            }
        }
    }
    assert!(clean >= 20, "{clean} of {conflicts}");
}
