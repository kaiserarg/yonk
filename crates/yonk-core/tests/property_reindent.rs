//! Property test for the re-indent merge (`merge/reindent.rs`), through the
//! public file merger: one side wraps `f` in a block, unwraps it or changes
//! the block's opener, the other edits `f` or adds a statement next to it.
//! A clean merge must hold both changes, leave every statement in the block
//! it was written in, and keep multi-line strings byte for byte.
use proptest::{
    prelude::*,
    strategy::ValueTree,
    test_runner::{Config, RngSeed, TestRunner},
};
use std::path::Path;
use yonk_core::{line, merge_files, MergeOptions, MergeOutcome};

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

#[derive(Clone, Copy, Debug, PartialEq)]
enum Lang {
    Py,
    Ts,
    Js,
}
use Lang::*;

impl Lang {
    fn path(self) -> &'static Path {
        Path::new(["m.py", "m.ts", "m.js"][self as usize])
    }
    fn unit(self) -> &'static str {
        if self == Py {
            "    "
        } else {
            "  "
        }
    }
    fn quote(self) -> &'static str {
        if self == Py {
            "\"\"\""
        } else {
            "`"
        }
    }
    fn end(self) -> &'static str {
        if self == Py {
            ""
        } else {
            ";"
        }
    }
    fn comment(self) -> &'static str {
        if self == Py {
            "#"
        } else {
            "//"
        }
    }
    fn opener(self, w: usize) -> String {
        if self == Py {
            format!("if not {}:", ["TYPE_CHECKING", "DEBUG", "LOCAL"][w])
        } else {
            format!("if ({}) {{", ["DEBUG", "TESTING", "LOCAL"][w])
        }
    }
    /// A statement to put next to `f`: plain, or starting like a comment.
    fn neighbour(self, tricky: bool) -> &'static str {
        match (self, tricky) {
            (Py, false) => "setup()",
            (Py, true) => "*rest, last = items()",
            (_, false) => "setup();",
            (_, true) => "/* init */ setup();",
        }
    }
}

/// One item of `f`'s body.
#[derive(Clone, Debug, PartialEq)]
enum Item {
    Code(String),
    Comment(String),
    Blank,
    /// A multi-line string: per content line its indentation level and text
    /// (level `None`: an empty line). `added` by the editing side. Without
    /// a name it stands alone, like a docstring.
    Str {
        name: String,
        lines: Vec<(Option<usize>, String)>,
        added: bool,
    },
}

/// A statement next to `f`.
#[derive(Clone, Copy, Debug)]
struct Neighbour {
    tricky: bool,
    after: bool,
    gap: bool,
    /// Inside the block, when there is one.
    inside: bool,
}

/// One version of the file.
#[derive(Clone, Debug)]
struct File {
    lang: Lang,
    /// An import on top; without it (and `g0`) the block's opener is the
    /// first line, a unit of its own.
    import: bool,
    g0: bool,
    export: bool,
    decorator: bool,
    comment: bool,
    /// A blank line after the block's opener.
    airy: bool,
    wrapper: Option<usize>,
    /// Contents of base's strings follow the block's indentation.
    strings_follow: bool,
    body: Vec<Item>,
    neighbour: Option<Neighbour>,
}

impl File {
    fn pad(&self) -> &'static str {
        self.wrapper.map_or("", |_| self.lang.unit())
    }

    /// A string statement, from its name to its closing delimiter.
    fn string(&self, name: &str, lines: &[(Option<usize>, String)], added: bool) -> String {
        let q = self.lang.quote();
        let shift = if self.strings_follow && !added {
            self.pad()
        } else {
            ""
        };
        let mut s = if name.is_empty() {
            format!("{q}open")
        } else {
            format!("{name} = {q}open")
        };
        for (level, text) in lines {
            s.push('\n');
            if let Some(n) = level {
                s.push_str(shift);
                s.push_str(&self.lang.unit().repeat(*n));
                s.push_str(text);
            }
        }
        s + q
    }

    /// `f` with its comment and decorator.
    fn definition(&self) -> String {
        let (l, pad, unit) = (self.lang, self.pad(), self.lang.unit());
        let mut s = String::new();
        if self.comment {
            s += &format!("{pad}{} about f\n", l.comment());
        }
        if self.decorator && l == Py {
            s += &format!("{pad}@deco\n");
        }
        s += &match l {
            Py => format!("{pad}def f(a):\n"),
            _ if self.export && self.wrapper.is_none() => {
                format!("{pad}export function f(a) {{\n")
            }
            _ => format!("{pad}function f(a) {{\n"),
        };
        for item in &self.body {
            s += &match item {
                Item::Code(c) => format!("{pad}{unit}{c}{}\n", l.end()),
                Item::Comment(c) => format!("{pad}{unit}{} {c}\n", l.comment()),
                Item::Blank => "\n".into(),
                Item::Str { name, lines, added } => {
                    format!(
                        "{pad}{unit}{}{}\n",
                        self.string(name, lines, *added),
                        l.end()
                    )
                }
            };
        }
        s += &format!("{pad}{unit}return a{}\n", l.end());
        if l != Py {
            s += &format!("{pad}}}\n");
        }
        s
    }

    fn render(&self) -> String {
        let l = self.lang;
        let function = |name: &str| match l {
            Py => format!("def {name}(a):\n    return a * 2\n"),
            _ => format!("export function {name}(a) {{\n  return a * 2;\n}}\n"),
        };
        let mut inner = self.definition();
        let mut outer = (String::new(), String::new());
        if let Some(n) = self.neighbour {
            let inside = n.inside && self.wrapper.is_some();
            let pad = if inside { self.pad() } else { "" };
            let stmt = format!("{pad}{}\n", l.neighbour(n.tricky));
            let gap = if n.gap { "\n" } else { "" };
            match (inside, n.after) {
                (true, false) => inner = format!("{stmt}{gap}{inner}"),
                (true, true) => inner = format!("{inner}{gap}{stmt}"),
                (false, false) => outer.0 = stmt + gap,
                (false, true) => outer.1 = format!("{gap}{stmt}"),
            }
        }
        if let Some(w) = self.wrapper {
            let airy = if self.airy { "\n" } else { "" };
            let close = if l == Py { "" } else { "}\n" };
            inner = format!("{}\n{airy}{inner}{close}", l.opener(w));
        }
        let import = match l {
            _ if !self.import => "",
            Py => "import os\n\n\n",
            _ => "import { x } from \"./x\";\n\n\n",
        };
        let g0 = if self.g0 {
            function("g0") + "\n\n"
        } else {
            String::new()
        };
        format!(
            "{import}{g0}{}{inner}{}\n\n{}",
            outer.0,
            outer.1,
            function("g")
        )
    }
}

#[derive(Clone, Debug)]
struct Case {
    base: File,
    /// Only re-indented `f` or changed its wrapper.
    moved: File,
    /// Edited `f`'s body or added a statement next to `f`.
    edited: File,
}

impl Case {
    fn files(&self) -> [String; 3] {
        [&self.base, &self.moved, &self.edited].map(File::render)
    }
}

fn string_lines() -> impl Strategy<Value = Vec<(Option<usize>, String)>> {
    let level = prop_oneof![1 => Just(None), 8 => (0usize..4).prop_map(Some)];
    (prop::collection::vec(level, 0..3), 0usize..4).prop_map(|(mut levels, last)| {
        // The closing delimiter ends the last content line.
        levels.push(Some(last));
        let text = |(i, l)| (l, format!("text {i}"));
        levels.into_iter().enumerate().map(text).collect()
    })
}

fn base() -> impl Strategy<Value = File> {
    (
        prop_oneof![Just(Py), Just(Ts), Just(Js)],
        any::<[bool; 7]>(),
        prop::option::weighted(0.45, 0usize..3),
        3usize..7,
        prop::option::weighted(0.4, (0usize..6, string_lines(), any::<bool>())),
        prop::option::weighted(0.3, 0usize..6),
        prop::option::weighted(0.3, 1usize..6),
    )
        .prop_map(|(lang, flags, wrapper, n, string, comment, blank)| {
            let [import, g0, export, decorator, above, airy, strings_follow] = flags;
            let mut body: Vec<Item> = (0..n)
                .map(|i| Item::Code(format!("v{i} = a + {i}")))
                .collect();
            if let Some(at) = blank {
                body.insert(at.min(n - 1), Item::Blank);
            }
            if let Some(at) = comment {
                body.insert(at.min(n), Item::Comment("note".into()));
            }
            if let Some((at, lines, bare)) = string {
                let name = if bare { "" } else { "s0" }.into();
                let added = false;
                body.insert(at.min(n), Item::Str { name, lines, added });
            }
            File {
                lang,
                import,
                g0,
                export,
                decorator,
                comment: above,
                airy,
                wrapper,
                strings_follow,
                body,
                neighbour: None,
            }
        })
}

type Edit = (u8, usize, Vec<(Option<usize>, String)>);

fn an_edit() -> impl Strategy<Value = Edit> {
    (0u8..6, any::<usize>(), string_lines())
}

/// Apply `edits` to `f`'s body.
fn edit_all(f: &mut File, edits: Vec<Edit>) {
    let old = f.body.clone();
    for (op, at, lines) in edits {
        edit(f, op, at, lines);
    }
    // A new string in the very place of base's, assigned to the same name,
    // can't be told from an edit of base's: give it another name.
    let place = |body: &[Item], added: bool| {
        let i = body
            .iter()
            .position(|i| matches!(i, Item::Str { added: a, .. } if *a == added))?;
        Some((body[..i].to_vec(), body[i + 1..].to_vec()))
    };
    if let (Some(was), Some(is)) = (place(&old, false), place(&f.body, true)) {
        if was.0 == is.0 || was.1 == is.1 {
            for item in &mut f.body {
                if let Item::Str {
                    name, added: true, ..
                } = item
                {
                    *name = "s1".into();
                }
            }
        }
    }
}

/// Apply one edit to `f`'s body.
fn edit(f: &mut File, op: u8, at: usize, lines: Vec<(Option<usize>, String)>) {
    let is_code = |i: &usize| matches!(f.body[*i], Item::Code(_));
    let code: Vec<usize> = (0..f.body.len()).filter(is_code).collect();
    let i = code[at % code.len()];
    let slot = at % (f.body.len() + 1);
    match op {
        0 => f.body[i] = Item::Code(format!("v{i} = a - 9{i}")),
        1 => f.body.insert(slot, Item::Code("extra = a * 7".into())),
        2 => drop(f.body.remove(i)),
        3 => {
            let name = "s1".into();
            let added = true;
            f.body.insert(slot, Item::Str { name, lines, added });
        }
        4 => {
            // Base's string out, an unrelated one in, anywhere.
            f.body.retain(|i| !matches!(i, Item::Str { .. }));
            let mut lines = lines;
            for (_, text) in &mut lines {
                *text = text.replace("text", "fresh");
            }
            let name = ["", "s0", "s1"][at / 7 % 3].into();
            let added = true;
            let slot = at % (f.body.len() + 1);
            f.body.insert(slot, Item::Str { name, lines, added });
        }
        _ => {
            for item in &mut f.body {
                if let Item::Str { lines, .. } = item {
                    let n = at % lines.len();
                    if lines[n].0.is_none() {
                        lines[n].0 = Some(1);
                    }
                    lines[n].1 = "changed".into();
                    return;
                }
            }
            f.body[i] = Item::Code(format!("v{i} = a - 9{i}"));
        }
    }
}

fn neighbours() -> impl Strategy<Value = Neighbour> {
    any::<[bool; 4]>().prop_map(|[tricky, after, gap, inside]| Neighbour {
        tricky,
        after,
        gap,
        inside,
    })
}

fn cases() -> impl Strategy<Value = Case> {
    (
        base(),
        1usize..3,
        prop::bool::weighted(0.75),
        prop_oneof![
            1 => Just(vec![]),
            4 => prop::collection::vec(an_edit(), 1),
            1 => prop::collection::vec(an_edit(), 2),
        ],
        prop::option::weighted(0.35, neighbours()),
    )
        .prop_map(|(base, w, unwrap, body, neighbour)| {
            let mut moved = base.clone();
            moved.wrapper = match base.wrapper {
                None => Some(w),
                Some(_) if unwrap => None,
                Some(old) => Some((old + w) % 3),
            };
            let mut edited = base.clone();
            edit_all(&mut edited, body);
            edited.neighbour = neighbour;
            Case {
                base,
                moved,
                edited,
            }
        })
}

fn run(lang: Lang, b: &str, o: &str, t: &str) -> Result<Option<String>, TestCaseError> {
    match merge_files(lang.path(), b, o, t, &MergeOptions::default()) {
        Ok(MergeOutcome::Clean(s)) => Ok(Some(s)),
        Ok(MergeOutcome::Conflict { .. }) => Ok(None),
        Err(e) => Err(TestCaseError::fail(format!("error {e}"))),
    }
}

/// A line of a file and what encloses it.
#[derive(Debug)]
struct Row<'a> {
    text: &'a str,
    /// Starts inside a multi-line string.
    in_string: bool,
    /// The enclosing blocks' first lines, trimmed, outermost first.
    scope: Vec<&'a str>,
}

fn rows(lang: Lang, text: &str) -> Vec<Row<'_>> {
    let q = lang.quote();
    let mut out = Vec::new();
    let mut in_string = false;
    let mut open: Vec<(usize, &str)> = Vec::new();
    for l in text.lines() {
        let code = l.trim();
        let indent = l.len() - l.trim_start().len();
        if lang == Py && !in_string && !code.is_empty() {
            open.retain(|(i, _)| *i < indent);
        }
        out.push(Row {
            text: l,
            in_string,
            scope: open.iter().map(|o| o.1).collect(),
        });
        // Quotes in the generated files are only ever multi-line string
        // delimiters (or an import's path), braces only code or a string's.
        let started = in_string;
        for (n, part) in l.split(q).enumerate() {
            if n > 0 {
                in_string = !in_string;
            }
            if lang != Py && !in_string {
                for c in part.split("//").next().unwrap_or("").chars() {
                    match c {
                        '{' => open.push((0, code)),
                        '}' => drop(open.pop()),
                        _ => {}
                    }
                }
            }
        }
        if lang == Py && !started && !code.is_empty() {
            open.push((indent, code));
        }
    }
    out
}

/// `text` without indentation outside strings (inside them too with
/// `strings`) and without `f`'s `export`.
fn flat(lang: Lang, text: &str, strings: bool) -> String {
    let mut out = String::from("\n");
    for r in rows(lang, text) {
        let l = if r.in_string && !strings {
            r.text
        } else {
            r.text.trim_start()
        };
        out += l
            .strip_prefix("export ")
            .filter(|l| l.starts_with("function f("))
            .unwrap_or(l);
        out.push('\n');
    }
    out
}

/// The enclosing blocks of each line that is `stmt`; wrappers are all alike.
fn scopes(lang: Lang, text: &str, stmt: &str) -> Vec<Vec<String>> {
    let openers = [0, 1, 2].map(|w| lang.opener(w));
    let name = |s: &&str| {
        if openers.iter().any(|o| o == s) {
            "wrapper".to_owned()
        } else {
            (*s).to_owned()
        }
    };
    rows(lang, text)
        .iter()
        .filter(|r| !r.in_string && r.text.trim() == stmt)
        .map(|r| r.scope.iter().map(name).collect())
        .collect()
}

fn sorted_lines(s: &str) -> Vec<&str> {
    let mut v: Vec<&str> = s.lines().filter(|l| !l.trim().is_empty()).collect();
    v.sort_unstable();
    v
}

/// What a clean merge of `c` must look like.
fn check_clean(c: &Case, merged: &str, ctx: &str) -> Result<(), TestCaseError> {
    let lang = c.base.lang;
    // Where the moving side re-indented the strings itself, their contents'
    // indentation is its change; elsewhere it must be kept.
    let follow = c.base.strings_follow;
    let got = flat(lang, merged, follow);
    let f = flat(lang, &c.edited.definition(), follow);
    prop_assert_eq!(got.matches(&f).count(), 1, "edited f, once {}", ctx);
    for w in 0..3 {
        let opener = format!("\n{}\n", lang.opener(w));
        let want = usize::from(c.moved.wrapper == Some(w));
        prop_assert_eq!(got.matches(&opener).count(), want, "wrapper {} {}", w, ctx);
    }
    // Nothing lost, doubled or invented anywhere in the file.
    let mut want = c.moved.clone();
    want.body.clone_from(&c.edited.body);
    want.neighbour = c.edited.neighbour;
    let want = flat(lang, &want.render(), follow);
    prop_assert_eq!(sorted_lines(&got), sorted_lines(&want), "lines {}", ctx);

    if let Some(n) = c.edited.neighbour {
        let stmt = lang.neighbour(n.tricky);
        let (was, is) = (
            scopes(lang, &c.edited.render(), stmt),
            scopes(lang, merged, stmt),
        );
        prop_assert_eq!(was.len(), 1);
        prop_assert_eq!(is, was, "{} changed block {}", stmt, ctx);
    }
    // A string the editing side added is its own, byte for byte.
    for item in &c.edited.body {
        if let Item::Str {
            name,
            lines,
            added: true,
        } = item
        {
            let s = c.edited.string(name, lines, true);
            let want = c.edited.render().matches(&s).count();
            prop_assert_eq!(merged.matches(&s).count(), want, "added string {}", ctx);
        }
    }
    // f itself is in the moving side's block.
    let header = if lang == Py {
        "def f(a):"
    } else {
        "function f(a) {"
    };
    let is = scopes(lang, &flat_export(merged), header);
    let depth = usize::from(c.moved.wrapper.is_some());
    prop_assert!(
        is.len() == 1 && is[0].len() == depth,
        "f's block {:?} {}",
        is,
        ctx
    );
    Ok(())
}

fn flat_export(text: &str) -> String {
    text.replace("export function f(", "function f(")
}

fn context(lang: Lang, b: &str, o: &str, t: &str, r: Option<&str>) -> String {
    let r = r.unwrap_or("(conflict)\n");
    format!("{lang:?}\n--- base\n{b}--- ours\n{o}--- theirs\n{t}--- merged\n{r}")
}

fn check(c: &Case) -> Result<(), TestCaseError> {
    let lang = c.base.lang;
    let [b, m, e] = c.files();
    for x in [&m, &e] {
        for (o, t) in [(x, &b), (&b, x), (x, x)] {
            let r = run(lang, &b, o, t)?;
            prop_assert_eq!(r.as_ref(), Some(x), "trivial merge of\n{}", &b);
        }
    }
    let mut clean = [false; 2];
    for (i, (o, t)) in [(&m, &e), (&e, &m)].into_iter().enumerate() {
        if let Some(r) = run(lang, &b, o, t)? {
            clean[i] = true;
            check_clean(c, &r, &context(lang, &b, o, t, Some(&r)))?;
        }
    }
    let ctx = context(lang, &b, &m, &e, None);
    prop_assert_eq!(clean[0], clean[1], "swapping sides decides {}", ctx);
    Ok(())
}

/// `text` cut short, with garbage inserted, or with a line doubled.
fn damage(text: &str, kind: u8, at: usize, junk: &str) -> String {
    let mut i = at % (text.len() + 1);
    while !text.is_char_boundary(i) {
        i -= 1;
    }
    match kind {
        0 => text[..i].to_owned(),
        1 => format!("{}{junk}{}", &text[..i], &text[i..]),
        _ => {
            let mut lines: Vec<&str> = text.split_inclusive('\n').collect();
            if !lines.is_empty() {
                let n = at % lines.len();
                lines.insert(n, lines[n]);
            }
            lines.concat()
        }
    }
}

proptest! {
    #![proptest_config(config())]

    #[test]
    fn clean_only_when_right(c in cases()) {
        check(&c)?;
    }

    #[test]
    fn different_wrappers_conflict(
        base in base(),
        body in prop::collection::vec(an_edit(), 0..3),
    ) {
        // The two sides' wrappers, each unlike base's.
        let pairs: &[(Option<usize>, Option<usize>)] = match base.wrapper {
            None => &[(Some(0), Some(1)), (Some(2), Some(0))],
            Some(0) => &[(Some(1), Some(2)), (None, Some(1))],
            Some(1) => &[(Some(0), Some(2)), (None, Some(2))],
            Some(_) => &[(Some(0), Some(1)), (None, Some(0))],
        };
        for &(x, y) in pairs {
            let mut one = base.clone();
            one.wrapper = x;
            let mut two = base.clone();
            two.wrapper = y;
            edit_all(&mut two, body.clone());
            let [b, one, two] = [&base, &one, &two].map(File::render);
            for (o, t) in [(&one, &two), (&two, &one)] {
                let r = run(base.lang, &b, o, t)?;
                prop_assert!(r.is_none(), "clean {}", context(base.lang, &b, o, t, r.as_deref()));
            }
        }
    }

    #[test]
    fn damaged_input_never_errors(
        c in cases(),
        kind in 0u8..3,
        at in any::<usize>(),
        junk in prop_oneof!["[{}()\\[\\]\"'`$/*#\\\\:\r\n\t é]{1,12}", "\\PC{0,12}"],
    ) {
        let files = c.files();
        for i in 0..3 {
            let mut v = files.clone();
            v[i] = damage(&v[i], kind, at, &junk);
            let [b, m, e] = v;
            run(c.base.lang, &b, &m, &e)?;
            run(c.base.lang, &b, &e, &m)?;
        }
    }
}

/// Bead yonk-a9k0j: one side wraps `f` in a block, the other adds a
/// statement after `f`. The statement must not end up in the block.
#[test]
fn statement_after_a_wrapped_function_stays_outside() {
    const PLAIN: &str = "setup();";
    const TRICKY: &str = "/* init */ setup();";
    const G: &str = "\nfunction g(x) {\n  return x;\n}\n";
    // (what, body of `f`, text between `f` and the statement, the statement,
    // rest of the file)
    let table = [
        ("blank line in f", "  a(x);\n\n  b(x);\n", "", PLAIN, G),
        ("comment first", "  a(x);\n  b(x);\n", "\n", TRICKY, G),
        ("both", "  a(x);\n\n  b(x);\n", "\n", TRICKY, G),
        ("blank line ends f", "  a(x);\n  b(x);\n\n", "", PLAIN, G),
        ("string", "  a(`x\n  y\nz`);\n  b(x);\n", "", PLAIN, G),
        ("f is last", "  a(x);\n\n  b(x);\n", "", PLAIN, ""),
        ("f is last, comment", "  a(x);\n  b(x);\n", "\n", TRICKY, ""),
    ];
    for (what, body, gap, stmt, rest) in table {
        let f = format!("function f(x) {{\n{body}}}\n");
        // Re-indented, but for blank lines and the string's contents.
        let mut wrapped = String::new();
        for r in rows(Ts, &f) {
            let pad = if r.in_string || r.text.is_empty() {
                ""
            } else {
                "  "
            };
            wrapped += &format!("{pad}{}\n", r.text);
        }
        let opener = Ts.opener(0);
        let base = format!("{f}{rest}");
        let wraps = format!("{opener}\n{wrapped}}}\n{rest}");
        let adds = format!("{f}{gap}{stmt}\n{rest}");
        for lang in [Ts, Js] {
            for (o, t) in [(&wraps, &adds), (&adds, &wraps)] {
                let Some(m) = run(lang, &base, o, t).unwrap() else {
                    continue;
                };
                let ctx = format!("{what} {}", context(lang, &base, o, t, Some(&m)));
                let outside = [Vec::<String>::new()];
                assert_eq!(scopes(lang, &m, stmt), outside, "{ctx}");
                assert_eq!(m.matches("setup();").count(), 1, "{ctx}");
                assert_eq!(m.matches(&opener).count(), 1, "{ctx}");
            }
        }
    }
}

#[test]
fn generator_reaches_the_merger() {
    // Keep the coverage sample stable even when fuzzing with another seed.
    let mut runner = TestRunner::new(Config {
        rng_seed: RngSeed::Fixed(0x594f_4e4b),
        ..config()
    });
    let strategy = cases();
    // Clean merges git's line merge conflicts on, by language, for wraps
    // and unwraps. Changed wrappers keep the indentation, so they never
    // reach the re-indent merge and don't count.
    let mut reached = [[0; 2]; 3];
    for _ in 0..512 {
        let c = strategy.new_tree(&mut runner).unwrap().current();
        if c.base.wrapper.is_some() && c.moved.wrapper.is_some() {
            continue;
        }
        let [b, m, e] = c.files();
        if line::merge_lines(&b, &m, &e, &Default::default()).conflicts > 0
            && run(c.base.lang, &b, &m, &e).unwrap().is_some()
        {
            reached[c.base.lang as usize][usize::from(c.base.wrapper.is_some())] += 1;
        }
    }
    eprintln!("reached [wrap, unwrap] per language {reached:?}");
    assert!(reached.iter().flatten().all(|n| *n >= 10), "{reached:?}");
}

/// Merge both ways round: `None` for a conflict. Both must agree on that.
fn both_orders(b: &str, moved: &str, edited: &str) -> [Option<String>; 2] {
    let r = [(moved, edited), (edited, moved)].map(|(o, t)| run(Py, b, o, t).expect("no error"));
    assert_eq!(r[0].is_some(), r[1].is_some(), "{r:?}");
    r
}

/// The statement added after `f` runs at the top level, once, or conflicts.
fn assert_top_level_or_conflict(b: &str, moved: &str, edited: &str) {
    for text in both_orders(b, moved, edited).into_iter().flatten() {
        let at: Vec<&str> = text.lines().filter(|l| l.contains("y = f()")).collect();
        assert_eq!(at, ["y = f()"], "--- theirs\n{edited}--- merged\n{text}");
    }
}

const G: &str = "\n\ndef g():\n    return 2\n";

#[test]
fn statement_in_an_unwrapped_block_is_not_dead_code() {
    let f = "    def f():\n        a = 1\n        return a\n";
    let out = "def f():\n    a = 1\n    return a\n";
    let blocks = [
        ("if X:\n", ""),
        ("while X:\n", ""),
        ("with X:\n", ""),
        ("try:\n", "finally:\n    pass\n"),
        ("try:\n    pass\nfinally:\n", ""),
    ];
    for top in ["", "import os\n\n\n"] {
        for (open, close) in blocks {
            for gap in ["", "\n"] {
                let base = format!("{top}{open}{f}{close}{G}");
                let moved = format!("{top}{out}{G}");
                let edited = format!("{top}{open}{f}{gap}    y = f()\n{close}{G}");
                assert_top_level_or_conflict(&base, &moved, &edited);
            }
        }
    }
}

#[test]
fn statement_after_a_final_string_or_another_statement_is_not_dead_code() {
    // The string's last line, `f`'s last, is the same in all versions.
    let string = (
        "    def f():\n        return \"\"\"a\n    b\"\"\"\n",
        "def f():\n    return \"\"\"a\n    b\"\"\"\n",
    );
    let statement = (
        "    def f():\n        return 1\n\n    x = 1\n",
        "def f():\n    return 1\n\nx = 1\n",
    );
    for top in ["", "import os\n\n\n"] {
        for (inner, out) in [string, statement] {
            let base = format!("{top}if X:\n{inner}{G}");
            let moved = format!("{top}{out}{G}");
            let edited = format!("{top}if X:\n{inner}\n    y = f()\n{G}");
            assert_top_level_or_conflict(&base, &moved, &edited);
        }
    }
}

#[test]
fn statement_stays_guarded_when_only_the_function_leaves_the_block() {
    let f = "    def f():\n        return 1\n";
    let h = "\n    def h():\n        return 3\n";
    for top in ["", "import os\n\n\n"] {
        let base = format!("{top}if X:\n{f}{h}{G}");
        let moved = format!("{top}def f():\n    return 1\n\n\nif X:{h}{G}");
        let edited = format!("{top}if X:\n{f}\n    y = f()\n{h}{G}");
        for text in both_orders(&base, &moved, &edited).into_iter().flatten() {
            let rows = rows(Py, &text);
            let y: Vec<_> = rows.iter().filter(|r| r.text.contains("y = f()")).collect();
            assert!(y.len() == 1 && y[0].scope == ["if X:"], "{text}");
        }
    }
}

#[test]
fn statement_after_the_unwrapped_block_merges_clean() {
    let base = format!("if X:\n    def f():\n        return 1\n{G}");
    let moved = format!("def f():\n    return 1\n{G}");
    let edited = format!("if X:\n    def f():\n        return 1\n\n\ny = f()\n{G}");
    let want = format!("def f():\n    return 1\n\n\ny = f()\n{G}");
    for text in both_orders(&base, &moved, &edited) {
        assert_eq!(text.as_deref(), Some(want.as_str()));
    }
}
