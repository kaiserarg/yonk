//! Metamorphic property test: how a file's lines end never changes what a
//! merge decides. Three random versions of a source file are merged as they
//! are (LF), then again with CRLF line ends, with a byte order mark, and
//! without the final newline, all three versions changed the same way. Every
//! variant must give the LF merge's answer, changed that way too. No model of
//! the right merge is needed, so this also finds bugs no model foresaw.
use proptest::{
    prelude::*,
    strategy::ValueTree,
    test_runner::{Config, RngSeed, TestRunner},
};
use std::path::Path;
use yonk_core::{
    merge::{merge_files_report, MergeReport, MergeStrategy},
    MergeOptions, MergeOutcome,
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

const BOM: &str = "\u{feff}";

#[derive(Clone, Copy, Debug, PartialEq)]
enum Lang {
    Ts,
    Py,
    Go,
    Rust,
    Java,
}
use Lang::*;
const LANGS: [Lang; 5] = [Ts, Py, Go, Rust, Java];

#[derive(Clone, Copy, Debug, PartialEq)]
enum Kind {
    Function,
    /// A class (Go: a type with one method; Rust: an `impl`).
    Class,
    Const,
}

/// One top-level definition (in Java, a member of the file's class).
#[derive(Clone, Debug)]
struct Def {
    id: usize,
    kind: Kind,
    comment: Option<u8>,
    /// One value per statement; the last digit picks the statement's shape.
    body: Vec<u16>,
}

#[derive(Clone, Debug)]
enum Edit {
    /// Rewrite, insert or delete (`op` 0 to 2) a statement.
    Body {
        op: u8,
        at: usize,
        line: usize,
        value: u16,
    },
    Add {
        at: usize,
        def: Def,
    },
    Delete(usize),
    Move(usize, usize),
    /// Set or drop the comment above a definition.
    Comment(usize, Option<u8>),
    Import(u8),
}

#[derive(Clone, Debug)]
struct File {
    /// A comment, then a blank line, before everything else (Go: always its
    /// `package` line).
    license: bool,
    imports: Vec<u8>,
    defs: Vec<Def>,
    /// A last definition no edit moves, deletes or adds after.
    tail: Option<Def>,
}

impl File {
    fn edited(&self, edits: &[Edit]) -> File {
        let mut f = self.clone();
        for edit in edits {
            let n = f.defs.len();
            match edit {
                Edit::Add { at, def } => f.defs.insert(at % (n + 1), def.clone()),
                Edit::Import(i) if !f.imports.contains(i) => f.imports.push(*i),
                Edit::Import(_) => {}
                _ if n == 0 => {}
                Edit::Delete(at) => drop(f.defs.remove(at % n)),
                Edit::Move(from, to) => {
                    let def = f.defs.remove(from % n);
                    f.defs.insert(to % n, def);
                }
                Edit::Comment(at, comment) => f.defs[at % n].comment = *comment,
                Edit::Body {
                    op,
                    at,
                    line,
                    value,
                } => {
                    let body = &mut f.defs[at % n].body;
                    let line = line % body.len();
                    match op {
                        0 => body[line] = *value,
                        1 => body.insert(line, *value),
                        _ if body.len() > 1 => drop(body.remove(line)),
                        _ => {}
                    }
                }
            }
        }
        f
    }

    /// The file with LF line ends and a final newline.
    fn render(&self, lang: Lang) -> String {
        let mut s = String::new();
        if lang == Go {
            s.push_str("package app\n\n");
        }
        if self.license && lang != Go {
            s.push_str(if lang == Py {
                "# License.\n\n"
            } else {
                "// License.\n\n"
            });
        }
        for i in &self.imports {
            s.push_str(&match lang {
                Ts => format!("import {{ m{i} }} from './m{i}';\n"),
                Py => format!("from lib import m{i}\n"),
                Go => format!("import \"lib/m{i}\"\n"),
                Rust => format!("use lib::m{i};\n"),
                Java => format!("import lib.M{i};\n"),
            });
        }
        if lang == Java {
            s.push_str("\nclass App {\n");
        }
        for (n, def) in self.defs.iter().chain(&self.tail).enumerate() {
            if n > 0 || (!self.imports.is_empty() && lang != Java) {
                s.push('\n');
            }
            let text = def.render(lang);
            if lang == Java {
                s.push_str(&indent(&text, "    "));
            } else {
                s.push_str(&text);
            }
        }
        if lang == Java {
            s.push_str("}\n");
        }
        s
    }
}

fn indent(text: &str, pad: &str) -> String {
    text.split_inclusive('\n')
        .map(|l| {
            if l == "\n" {
                l.into()
            } else {
                format!("{pad}{l}")
            }
        })
        .collect()
}

impl Def {
    fn render(&self, lang: Lang) -> String {
        let id = self.id;
        let mut s = String::new();
        if let Some(c) = self.comment {
            let mark = if lang == Py { "#" } else { "//" };
            s.push_str(&format!("{mark} Note {c}.\n"));
        }
        let body: String = self.body.iter().map(|v| statement(lang, *v)).collect();
        let v = self.body[0];
        let pad = if lang == Ts { "  " } else { "    " };
        let (func, method) = match lang {
            Ts => (format!("export function f{id}(x) {{\n"), "run(x) {\n"),
            Py => (format!("def f{id}(x):\n"), "def run(self, x):\n"),
            Go => (format!("func f{id}(x int) {{\n"), ""),
            Rust => (
                format!("fn f{id}(x: u32) {{\n"),
                "fn run(&self, x: u32) {\n",
            ),
            Java => (format!("void f{id}(int x) {{\n"), "void run(int x) {\n"),
        };
        let close = if lang == Py { "" } else { "}\n" };
        let method = format!("{method}{}{close}", indent(&body, pad));
        let method = indent(&method, pad);
        s.push_str(&match (self.kind, lang) {
            (Kind::Function, Go) => format!("{func}{}{close}", indent(&body, "\t")),
            (Kind::Function, _) => format!("{func}{}{close}", indent(&body, pad)),
            (Kind::Class, Go) => format!(
                "type K{id} struct {{\n\tsize{v} int\n}}\n\nfunc (k *K{id}) run(x int) {{\n{}}}\n",
                indent(&body, "\t")
            ),
            (Kind::Class, Rust) => format!("impl K{id} {{\n{method}}}\n"),
            (Kind::Class, Py) => format!("class K{id}:\n    size = {v}\n\n{method}"),
            (Kind::Class, Java) => format!("class K{id} {{\n    int size = {v};\n\n{method}}}\n"),
            (Kind::Class, Ts) => format!("class K{id} {{\n  size = {v};\n\n{method}}}\n"),
            (Kind::Const, Ts) => format!("const C{id} = {v};\n"),
            (Kind::Const, Py) => format!("C{id} = {v}\n"),
            (Kind::Const, Go) => format!("const C{id} = {v}\n"),
            (Kind::Const, Rust) => format!("const C{id}: u32 = {v};\n"),
            (Kind::Const, Java) => format!("static final int C{id} = {v};\n"),
        });
        s
    }
}

/// One statement: a call, a commented call, a branch, a multi-line string (its
/// line ends are part of the value) or a call after a blank line.
fn statement(lang: Lang, v: u16) -> String {
    let end = if matches!(lang, Py | Go) { "" } else { ";" };
    let mark = if lang == Py { "#" } else { "//" };
    match v % 8 {
        0 => format!("step({v}){end} {mark} why {v}\n"),
        1 => format!("{mark} About {v}.\nstep({v}){end}\n"),
        2 => match lang {
            Py => format!("if x > {v}:\n    step({v})\n"),
            Go | Rust => format!("if x > {v} {{\n    step({v}){end}\n}}\n"),
            _ => format!("if (x > {v}) {{\n    step({v}){end}\n}}\n"),
        },
        3 => {
            let (open, close) = match lang {
                Ts | Go => ("`", "`"),
                Py | Java => ("\"\"\"", "\"\"\""),
                Rust => ("r\"", "\""),
            };
            format!("text({open}\nline {v}\n\nlast\n{close}){end}\n")
        }
        4 => format!("\nstep({v}){end}\n"),
        _ => format!("step({v}){end}\n"),
    }
}

fn def(ids: std::ops::Range<usize>) -> impl Strategy<Value = Def> {
    (
        ids,
        prop_oneof![3 => Just(Kind::Function), 1 => Just(Kind::Class), 1 => Just(Kind::Const)],
        prop::option::weighted(0.3, 0u8..4),
        prop::collection::vec(0u16..40, 1..5),
    )
        .prop_map(|(id, kind, comment, body)| Def {
            id,
            kind,
            comment,
            body,
        })
}

fn edits() -> impl Strategy<Value = Vec<Edit>> {
    let at = 0usize..8;
    prop::collection::vec(
        prop_oneof![
            5 => (0u8..3, at.clone(), 0usize..5, 0u16..40)
                .prop_map(|(op, at, line, value)| Edit::Body { op, at, line, value }),
            // Few names, so that both sides sometimes add the same one.
            2 => (at.clone(), def(10..14)).prop_map(|(at, def)| Edit::Add { at, def }),
            1 => at.clone().prop_map(Edit::Delete),
            1 => (at.clone(), at.clone()).prop_map(|(a, b)| Edit::Move(a, b)),
            1 => (at, prop::option::of(0u8..4)).prop_map(|(at, c)| Edit::Comment(at, c)),
            1 => (0u8..5).prop_map(Edit::Import),
        ],
        1..=3,
    )
}

/// What the generated files must have, for the shapes with a known bug outside
/// this test (each listed as a follow-up of bead yonk-pp2jq).
#[derive(Clone, Copy, Debug, Default)]
struct Keep {
    /// A first line no side touches. A BOM right before a definition or an
    /// import counts as a unit sharing its line, and most such merges fall
    /// back to the line merge as ambiguous.
    license: bool,
    /// Two definitions in base, so there is a blank line to copy. Without
    /// one, the merge separates definitions with a bare LF, CRLF file or not.
    separator: bool,
    /// The same last line in every version. A line that becomes or stops
    /// being the last one gains or loses its newline, which counts as an edit.
    /// Java files need no help: they all end with the class's `}`.
    last_line: bool,
}

/// A language and its base, ours and theirs: LF, with a final newline.
fn case(keep: Keep) -> impl Strategy<Value = (Lang, [String; 3])> {
    let min = if keep.separator { 2 } else { 1 };
    // Never the last line's own text (a multi-line string's closing line has
    // no number), or that line's copy could be the one taken for the last.
    let head = (40u16..80).prop_filter("a string", |v| v % 8 != 3);
    let head = prop::option::weighted(0.3, head);
    (
        prop::sample::select(LANGS.to_vec()),
        any::<bool>(),
        prop::sample::subsequence(vec![0u8, 1, 2], 0..=3),
        prop::collection::vec(def(0..1), min..6),
        (edits(), edits()),
        (def(20..21), head.clone(), head),
    )
        .prop_map(move |(lang, license, imports, mut defs, edits, tail)| {
            for (id, def) in defs.iter_mut().enumerate() {
                def.id = id;
            }
            let (mut last, ours_head, theirs_head) = tail;
            if last.kind == Kind::Const {
                last.kind = Kind::Function;
            }
            let base = File {
                license: license || keep.license,
                imports,
                defs,
                tail: (keep.last_line && lang != Java).then_some(last),
            };
            let mut ours = base.edited(&edits.0);
            let mut theirs = base.edited(&edits.1);
            // The last definition is edited too, but never its last line.
            for (file, head) in [(&mut ours, ours_head), (&mut theirs, theirs_head)] {
                if let (Some(tail), Some(v)) = (&mut file.tail, head) {
                    tail.body.insert(0, v);
                }
            }
            (lang, [base, ours, theirs].map(|f| f.render(lang)))
        })
}

fn report(lang: Lang, [base, ours, theirs]: &[String; 3]) -> MergeReport {
    let path = Path::new(["m.ts", "m.py", "m.go", "m.rs", "App.java"][lang as usize]);
    merge_files_report(path, base, ours, theirs, &MergeOptions::default()).unwrap()
}

fn crlf(text: &str) -> String {
    text.replace('\n', "\r\n")
}

fn bom(text: &str) -> String {
    format!("{BOM}{text}")
}

fn chop(text: &str) -> String {
    text.strip_suffix('\n').unwrap_or(text).to_owned()
}

fn all(files: &[String; 3], change: impl Fn(&str) -> String) -> [String; 3] {
    files.each_ref().map(|s| change(s))
}

fn has_bare_lf(text: &str) -> bool {
    text.replace("\r\n", "").contains('\n')
}

/// Merge `files` as they are and with `change` applied to each: the second
/// outcome must be the first with `change` applied, conflicts included.
/// `same` compares the two texts. In a conflict, CRLF counts as LF: markers
/// around a unit at the end of a CRLF file are written with a bare LF (a
/// follow-up of bead yonk-pp2jq).
fn check(
    lang: Lang,
    files: &[String; 3],
    change: impl Fn(&str) -> String,
    same: impl Fn(&str, &str) -> bool,
) -> Result<MergeOutcome, TestCaseError> {
    let lf = report(lang, files).outcome;
    let got = report(lang, &all(files, &change)).outcome;
    let want = change(lf.text());
    let equal = match (&lf, &got) {
        (MergeOutcome::Clean(_), MergeOutcome::Clean(text)) => same(text, &want),
        (MergeOutcome::Conflict { .. }, MergeOutcome::Conflict { merged, .. }) => {
            let plain = |s: &str| s.replace("\r\n", "\n");
            lf.conflicts() == got.conflicts() && same(&plain(merged), &plain(&want))
        }
        _ => false,
    };
    let [b, o, t] = files;
    prop_assert!(
        equal,
        "{lang:?}\n-- base\n{b}-- ours\n{o}-- theirs\n{t}-- LF merge\n{}-- changed merge\n{}\n{got:?}",
        lf.text(),
        got.text()
    );
    Ok(got)
}

fn exact(a: &str, b: &str) -> bool {
    a == b
}

/// Equal but for one final newline.
fn up_to_last_newline(a: &str, b: &str) -> bool {
    chop(a) == chop(b)
}

const CRLF_CASES: Keep = Keep {
    license: false,
    separator: true,
    last_line: false,
};
const BOM_CASES: Keep = Keep {
    license: true,
    separator: true,
    last_line: false,
};
const CHOPPED_CASES: Keep = Keep {
    license: true,
    separator: true,
    last_line: true,
};

proptest! {
    #![proptest_config(config())]

    #[test]
    fn crlf_never_changes_the_merge((lang, files) in case(CRLF_CASES)) {
        let got = check(lang, &files, crlf, exact)?;
        if let MergeOutcome::Clean(text) = got {
            prop_assert!(!has_bare_lf(&text), "{:?}", text);
        }
    }

    #[test]
    fn a_bom_never_changes_the_merge((lang, files) in case(BOM_CASES)) {
        for got in [
            check(lang, &files, bom, exact)?,
            check(lang, &files, |s| bom(&crlf(s)), exact)?,
        ] {
            prop_assert!(got.text().starts_with(BOM));
            prop_assert_eq!(got.text().matches(BOM).count(), 1);
        }
    }

    /// CRLF without a final newline is left out: bead yonk-gv1i.
    #[test]
    fn a_missing_final_newline_never_changes_the_merge((lang, files) in case(CHOPPED_CASES)) {
        check(lang, &files, chop, up_to_last_newline)?;
        check(lang, &files, |s| bom(&chop(s)), up_to_last_newline)?;
    }

    /// Whatever the shape, known bugs included, a clean merge keeps the BOM,
    /// once, at the start.
    #[test]
    fn a_clean_merge_keeps_one_bom((lang, files) in case(Keep::default())) {
        for files in [all(&files, bom), all(&files, |s| bom(&crlf(s)))] {
            if let MergeOutcome::Clean(text) = report(lang, &files).outcome {
                prop_assert!(text.starts_with(BOM), "{:?}\n{:?}", files, text);
                prop_assert_eq!(text.matches(BOM).count(), 1, "{:?}\n{:?}", files, text);
            }
        }
    }

    #[test]
    fn damaged_inputs_never_panic(
        (lang, files) in case(Keep::default()),
        which in 0usize..3,
        at in any::<prop::sample::Index>(),
        garbage in "[(){}\"'`\r\n\t #/\\\\;:é✓\u{feff}]{1,30}",
        cut in any::<bool>(),
    ) {
        let mut files = files;
        let text = &mut files[which];
        let at = at.index(text.len() + 1); // The generated text is ASCII.
        if cut {
            text.truncate(at);
        }
        text.insert_str(at, &garbage);
        for change in [str::to_owned, crlf, bom, chop, |s: &str| bom(&crlf(&chop(s)))] {
            report(lang, &all(&files, change));
            // The damage alone, against intact line ends on the other sides.
            let mut mixed = files.clone();
            mixed[which] = change(&mixed[which]);
            report(lang, &mixed);
        }
    }
}

/// The properties mean something only if the generated merges go entity by
/// entity, clean and conflicted, in every language and changed variant.
#[test]
fn generator_reaches_the_entity_merge() {
    type Variant = (&'static str, Keep, fn(&str) -> String);
    let variants: [Variant; 3] = [
        ("CRLF", CRLF_CASES, crlf),
        ("BOM", BOM_CASES, bom),
        ("no final newline", CHOPPED_CASES, chop),
    ];
    for (name, keep, change) in variants {
        let mut runner = TestRunner::new(config());
        let mut clean = [0; LANGS.len()];
        let mut conflicted = 0;
        for _ in 0..256 {
            let (lang, files) = case(keep).new_tree(&mut runner).unwrap().current();
            let r = report(lang, &all(&files, change));
            if r.strategy == MergeStrategy::Entity {
                match r.outcome {
                    MergeOutcome::Clean(_) => clean[lang as usize] += 1,
                    MergeOutcome::Conflict { .. } => conflicted += 1,
                }
            }
        }
        println!("{name}: clean {clean:?} for {LANGS:?}, conflicted {conflicted}");
        assert!(clean.iter().all(|&n| n >= 8), "{name}: {clean:?}");
        assert!(conflicted >= 12, "{name}: {conflicted}");
    }
}
