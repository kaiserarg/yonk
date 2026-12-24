//! Check signature-versus-body merges (`merge/header.rs`) through the public
//! file merger, against an independent model of the merged function.
use proptest::{
    prelude::*,
    sample::Index,
    strategy::ValueTree,
    test_runner::{Config, RngSeed, TestRunner},
};
use std::path::Path;
use yonk_core::checks::{self, FindingKind};
use yonk_core::{line, merge_files, Language, MergeOptions, MergeOutcome};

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

fn merge(path: &str, b: &str, o: &str, t: &str) -> Option<String> {
    match merge_files(Path::new(path), b, o, t, &MergeOptions::default()).unwrap() {
        MergeOutcome::Clean(s) => Some(s),
        MergeOutcome::Conflict { .. } => None,
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Lang {
    Ts,
    Py,
    Go,
    /// Go with one parameter per line.
    GoMultiline,
}
use Lang::*;

#[derive(Clone, Copy, Debug)]
struct Layout {
    lang: Lang,
    method: bool,
}

const fn layout(lang: Lang, method: bool) -> Layout {
    Layout { lang, method }
}

const LAYOUTS: [Layout; 8] = [
    layout(Ts, false),
    layout(Ts, true),
    layout(Py, false),
    layout(Py, true),
    layout(Go, false),
    layout(Go, true),
    layout(GoMultiline, false),
    layout(GoMultiline, true),
];

/// One body statement. `k` is unique per statement, so no two generated
/// lines are alike unless one is a deliberate copy.
#[derive(Clone, Debug, PartialEq)]
struct Stmt {
    kind: u8,
    arg: Option<String>,
    k: usize,
    callee: String,
}

#[derive(Clone, Debug)]
struct Func {
    name: String,
    params: Vec<String>,
    /// The result type (Go only).
    result: &'static str,
    /// Statements inserted before slot 0.
    top: Vec<Stmt>,
    /// The base's statements as this side has them; `None` is deleted.
    slots: Vec<Option<Stmt>>,
}

impl Layout {
    fn path(self) -> &'static str {
        match self.lang {
            Ts => "x.ts",
            Py => "x.py",
            Go | GoMultiline => "x.go",
        }
    }

    fn signature(self, f: &Func) -> String {
        let name = &f.name;
        let typed =
            |ty: &str| -> Vec<String> { f.params.iter().map(|p| format!("{p}{ty}")).collect() };
        match (self.lang, self.method) {
            (Ts, false) => format!(
                "function {name}({}): number {{",
                typed(": number").join(", ")
            ),
            (Ts, true) => format!("  {name}({}): number {{", typed(": number").join(", ")),
            (Py, false) => format!("def {name}({}):", f.params.join(", ")),
            (Py, true) => {
                let mut params = vec!["self".to_owned()];
                params.extend(f.params.iter().cloned());
                format!("    def {name}({}):", params.join(", "))
            }
            (go, method) => {
                let receiver = if method { "(r *Box) " } else { "" };
                let params = typed(" int");
                let params = if go == GoMultiline && !params.is_empty() {
                    format!("\n\t{},\n", params.join(",\n\t"))
                } else {
                    params.join(", ")
                };
                format!("func {receiver}{name}({params}) {} {{", f.result)
            }
        }
    }

    fn stmt(self, s: &Stmt) -> String {
        let (arg, k) = (s.arg.as_deref().unwrap_or("0"), s.k);
        let (indent, end, this) = match (self.lang, self.method) {
            (Ts, false) => ("  ", ";", ""),
            (Ts, true) => ("    ", ";", "this."),
            (Py, false) => ("    ", "", ""),
            (Py, true) => ("        ", "", "self."),
            (_, false) => ("\t", "", ""),
            (_, true) => ("\t", "", "r."),
        };
        let code = match (s.kind, self.lang) {
            (0, Ts) => format!("const v{k} = {arg} + {k}"),
            (0, Py) => format!("v{k} = {arg} + {k}"),
            (0, _) => format!("v{k} := {arg} + {k}"),
            (1, _) => format!("emit({arg}, {k})"),
            _ => format!("{this}{}({arg}, {k})", s.callee),
        };
        format!("{indent}{code}{end}\n")
    }

    /// The file: `f`, then a neighbour that never changes.
    fn file(self, f: &Func) -> String {
        let mut s = String::from(match (self.lang, self.method) {
            (Ts | Py, false) => "",
            (Ts, true) => "class Box {\n",
            (Py, true) => "class Box:\n",
            (_, false) => "package p\n\n",
            (_, true) => "package p\n\ntype Box struct{}\n\n",
        });
        s.push_str(&self.signature(f));
        s.push('\n');
        for l in f.top.iter().chain(f.slots.iter().flatten()) {
            s.push_str(&self.stmt(l));
        }
        s.push_str(match (self.lang, self.method) {
            (Ts, false) => {
                "  return 7;\n}\n\nfunction other(n: number): number {\n  return n;\n}\n"
            }
            (Ts, true) => {
                "    return 7;\n  }\n\n  other(n: number): number {\n    return n;\n  }\n}\n"
            }
            (Py, false) => "    return 7\n\n\ndef other(n):\n    return n\n",
            (Py, true) => "        return 7\n\n    def other(self, n):\n        return n\n",
            (_, false) => "\treturn 7\n}\n\nfunc other(n int) int {\n\treturn n\n}\n",
            (_, true) => "\treturn 7\n}\n\nfunc (r *Box) other(n int) int {\n\treturn n\n}\n",
        });
        s
    }
}

/// Whether `text` holds `word` as a whole word.
fn has_word(text: &str, word: &str) -> bool {
    text.split(|c: char| !(c.is_alphanumeric() || c == '_'))
        .any(|w| w == word)
}

fn stmt(kind: u8, arg: Option<Index>, k: usize, params: &[String]) -> Stmt {
    Stmt {
        kind,
        arg: arg
            .filter(|_| !params.is_empty())
            .map(|i| i.get(params).clone()),
        k,
        callee: "alpha".into(),
    }
}

fn base() -> impl Strategy<Value = Func> {
    (
        0usize..5,
        prop::collection::vec((0u8..3, prop::option::of(any::<Index>())), 3..7),
        // Mostly keep slot 0 out of the signature change's way: only then can
        // both sides' edits merge.
        prop::bool::weighted(0.7),
    )
        .prop_map(|(n, body, free)| {
            let params: Vec<String> = (0..n).map(|i| format!("p{i}")).collect();
            let slots = body
                .into_iter()
                .enumerate()
                .map(|(i, (kind, arg))| {
                    let (kind, arg) = if free && i == 0 {
                        (kind % 2, None)
                    } else {
                        (kind, arg)
                    };
                    Some(stmt(kind, arg, 10 + i, &params))
                })
                .collect();
            Func {
                name: "alpha".into(),
                params,
                result: "int",
                top: vec![],
                slots,
            }
        })
}

#[derive(Clone, Debug)]
enum SigEdit {
    Add(Index),
    /// Drop a parameter; delete the lines using it, or put `0` there.
    Drop(Index, bool),
    Rename(Index),
    RenameFunction,
}

fn sig_edit() -> impl Strategy<Value = SigEdit> {
    prop_oneof![
        any::<Index>().prop_map(SigEdit::Add),
        (any::<Index>(), any::<bool>()).prop_map(|(i, d)| SigEdit::Drop(i, d)),
        any::<Index>().prop_map(SigEdit::Rename),
        Just(SigEdit::RenameFunction),
    ]
}

/// A signature edit, and whether it changes the result type too. The latter
/// edits the last line of a multi-line Go signature, which is what brings the
/// change next to the body.
type SigChange = (SigEdit, bool);

fn sig_change() -> impl Strategy<Value = SigChange> {
    (sig_edit(), any::<bool>())
}

fn signature_side(base: &Func, (edit, result): &SigChange) -> (Func, Option<String>) {
    let new = match edit {
        SigEdit::RenameFunction => "omega",
        _ => "q0",
    };
    let (mut f, removed) = change_signature(base, edit, new);
    if *result {
        f.result = "int64";
    }
    (f, removed)
}

/// Apply `edit` consistently (every use follows); `new` names what it adds.
/// Returns the edited function and the name the edit removed, if any.
fn change_signature(base: &Func, edit: &SigEdit, new: &str) -> (Func, Option<String>) {
    let mut f = base.clone();
    match edit {
        SigEdit::RenameFunction => {
            for s in f.slots.iter_mut().flatten() {
                s.callee = new.into();
            }
            f.name = new.into();
            (f, Some(base.name.clone()))
        }
        SigEdit::Drop(i, delete) if !f.params.is_empty() => {
            let gone = f.params.remove(i.index(f.params.len()));
            for slot in &mut f.slots {
                if let Some(s) = slot.as_mut().filter(|s| s.arg.as_ref() == Some(&gone)) {
                    s.arg = None;
                    if *delete {
                        *slot = None;
                    }
                }
            }
            (f, Some(gone))
        }
        SigEdit::Rename(i) if !f.params.is_empty() => {
            let at = i.index(f.params.len());
            let gone = std::mem::replace(&mut f.params[at], new.into());
            for s in f.slots.iter_mut().flatten() {
                if s.arg.as_ref() == Some(&gone) {
                    s.arg = Some(new.into());
                }
            }
            (f, Some(gone))
        }
        SigEdit::Add(i) | SigEdit::Drop(i, _) | SigEdit::Rename(i) => {
            f.params.insert(i.index(f.params.len() + 1), new.into());
            (f, None)
        }
    }
}

type NewStmt = (u8, Option<Index>);

#[derive(Clone, Debug)]
enum TopEdit {
    Insert(Vec<NewStmt>),
    Replace(NewStmt),
    Delete,
    /// Insert a second copy of a base line.
    Copy(Index),
    /// Move a base line up.
    Move(Index),
}

#[derive(Clone, Debug)]
struct BodyEdit {
    top: TopEdit,
    /// Replace slot 1 too (unless it moved).
    second: Option<NewStmt>,
}

fn body_edit() -> impl Strategy<Value = BodyEdit> {
    let new = || (0u8..3, prop::option::of(any::<Index>()));
    let top = prop_oneof![
        4 => prop::collection::vec(new(), 1..3).prop_map(TopEdit::Insert),
        3 => new().prop_map(TopEdit::Replace),
        1 => Just(TopEdit::Delete),
        1 => any::<Index>().prop_map(TopEdit::Copy),
        1 => any::<Index>().prop_map(TopEdit::Move),
    ];
    (top, prop::option::weighted(0.3, new())).prop_map(|(top, second)| BodyEdit { top, second })
}

/// Apply `edit`; also returns every statement it added.
fn change_body(base: &Func, edit: &BodyEdit) -> (Func, Vec<Stmt>) {
    let mut f = base.clone();
    let make = |&(kind, arg): &NewStmt, k| stmt(kind, arg, k, &base.params);
    match &edit.top {
        TopEdit::Insert(new) => {
            f.top = new.iter().zip(50..).map(|(n, k)| make(n, k)).collect();
        }
        TopEdit::Replace(new) => f.slots[0] = Some(make(new, 60)),
        TopEdit::Delete => f.slots[0] = None,
        TopEdit::Copy(i) => f.top.extend(i.get(&base.slots).clone()),
        TopEdit::Move(i) => {
            // Moving slot 0 to the top would change nothing.
            let i = 1 + i.index(f.slots.len() - 1);
            f.top.extend(f.slots[i].take());
        }
    }
    if let (Some(new), Some(slot)) = (&edit.second, &mut f.slots[1]) {
        *slot = make(new, 70);
    }
    let changed = f.slots.iter().zip(&base.slots).filter(|(a, b)| a != b);
    let mut added = f.top.clone();
    added.extend(changed.filter_map(|(a, _)| a.clone()));
    (f, added)
}

/// The changed signature over the three-way merge of the statements; `None`
/// if both sides changed one statement differently.
fn expected(base: &Func, sig: &Func, body: &Func) -> Option<Func> {
    let mut f = sig.clone();
    f.top = body.top.clone();
    for ((b, s), slot) in base.slots.iter().zip(&body.slots).zip(&mut f.slots) {
        if slot == b {
            *slot = s.clone();
        } else if s != b && s != slot {
            return None;
        }
    }
    Some(f)
}

/// The lines naming `gone` that git's line merge takes outside any conflict.
///
/// By design, not a bug: a use of the removed name added away from the
/// signature change (further down the body, or below the unchanged `) int {`
/// line of a multi-line Go signature) is no conflict for git, and the merge
/// stays git's. `yonk check` reports it instead (see [`assert_reported`] and
/// `check_lost_parameter.rs`). Only these lines are tolerated; a use next to
/// the signature change never is.
fn stale_lines_git_takes(b: &str, s: &str, e: &str, gone: &str) -> Vec<String> {
    let git = line::merge_lines(b, s, e, &Default::default()).text;
    let mut conflict = false;
    let mut taken = Vec::new();
    for line in git.lines() {
        if line.starts_with("<<<<<<<") {
            conflict = true;
        } else if line.starts_with(">>>>>>>") {
            conflict = false;
        } else if !conflict && has_word(line, gone) {
            taken.push(line.to_owned());
        }
    }
    taken
}

/// A merged use of the lost name `gone` is one `yonk check` reports, in both
/// side orders.
fn assert_reported(l: Layout, [b, s, e, text]: [&str; 4], gone: &str, context: &str) {
    let lang = Language::from_path(Path::new(l.path())).unwrap();
    for (o, t) in [(s, e), (e, s)] {
        let found = checks::check(lang, b, o, t, text);
        let reported = found
            .iter()
            .any(|f| f.kind == FindingKind::BrokenReference && f.symbol == gone);
        assert!(reported, "{gone} is not reported: {found:?}\n{context}");
    }
}

/// Returns whether the clean merge uses a name the signature side removed.
fn check(l: Layout, base: &Func, change: &SigChange, (body, added): (Func, Vec<Stmt>)) -> bool {
    let (sig, removed) = signature_side(base, change);
    let path = l.path();
    let [b, s, e] = [base, &sig, &body].map(|f| l.file(f));
    for x in [&s, &e] {
        for (o, t) in [(x, &b), (&b, x), (x, x)] {
            assert_eq!(merge(path, &b, o, t).as_ref(), Some(x));
        }
    }
    let left = merge(path, &b, &s, &e);
    let right = merge(path, &b, &e, &s);
    assert_eq!(left, right, "swapped sides differ\n{b}\n{s}\n{e}");
    let Some(text) = left else { return false };
    let context = format!("BASE\n{b}\nSIGNATURE\n{s}\nBODY\n{e}\nMERGED\n{text}");
    let signature = l.signature(&sig) + "\n";
    assert_eq!(text.matches(&signature).count(), 1, "{context}");
    let mut stale = false;
    if let Some(gone) = &removed {
        let known = stale_lines_git_takes(&b, &s, &e, gone);
        for line in text.lines().filter(|line| has_word(line, gone)) {
            assert!(known.iter().any(|k| k == line), "uses {gone}\n{context}");
            stale = true;
        }
        if stale {
            assert_reported(l, [&b, &s, &e, &text], gone, &context);
        }
    }
    match expected(base, &sig, &body) {
        Some(want) => assert_eq!(text, l.file(&want), "{context}"),
        // Both sides edited one statement: other mergers may combine its
        // tokens, but what the body side added must survive.
        None => {
            for line in added.iter().map(|s| l.stmt(s)) {
                if !removed.as_ref().is_some_and(|gone| has_word(&line, gone)) {
                    assert!(text.contains(&line), "lost {line}\n{context}");
                }
            }
        }
    }
    stale
}

/// Add a use of a parameter as the last statement, away from any signature.
fn use_late(base: &Func, kind: u8, at: Index) -> (Func, Vec<Stmt>) {
    let mut f = base.clone();
    let new = stmt(kind, Some(at), 80, &base.params);
    // The sides' slots line up with the base's, so replace the last one.
    *f.slots.last_mut().unwrap() = Some(new.clone());
    (f, vec![new])
}

/// Edits to different parts of a signature (rename the function against add
/// a parameter) are left out: merging those token by token is correct, so
/// only changes that compete for one part must conflict.
fn competing(base: &Func, kind: u8, at: Index) -> [Func; 2] {
    let edit = |e: SigEdit, new| change_signature(base, &e, new).0;
    match kind {
        0 => ["q0", "q1"].map(|n| edit(SigEdit::Rename(at), n)),
        1 if !base.params.is_empty() => [
            edit(SigEdit::Drop(at, false), ""),
            edit(SigEdit::Rename(at), "q0"),
        ],
        1 | 2 => ["q0", "q1"].map(|n| edit(SigEdit::Add(at), n)),
        _ => ["omega", "sigma"].map(|n| edit(SigEdit::RenameFunction, n)),
    }
}

const GARBAGE: [&str; 11] = [
    "\"", "'", "`", "/*", "\"\"\"", "\\", "é", "\r", "{", ")", "\r\n",
];

/// Truncate, corrupt or repeat a line of each version in turn: merging must
/// not panic or fail.
fn damage(l: Layout, base: &Func, sig: &SigChange, body: &BodyEdit, at: Index, garbage: &str) {
    let sides = [
        base,
        &signature_side(base, sig).0,
        &change_body(base, body).0,
    ];
    let files = sides.map(|f| l.file(f));
    for i in 0..3 {
        let text = &files[i];
        // The generated files are ASCII, so any offset is a boundary.
        let (head, tail) = text.split_at(at.index(text.len() + 1));
        let mut lines: Vec<&str> = text.split_inclusive('\n').collect();
        let n = at.index(lines.len());
        lines.insert(n, lines[n]);
        for bad in [
            head.to_owned(),
            format!("{head}{garbage}{tail}"),
            lines.concat(),
        ] {
            let mut damaged = files.each_ref().map(String::as_str);
            damaged[i] = &bad;
            let [b, o, t] = damaged;
            merge(l.path(), b, o, t);
        }
    }
}

proptest! {
    #![proptest_config(config())]

    #[test]
    fn competing_signatures_conflict(base in base(), kind in 0u8..4, at in any::<Index>()) {
        let sides = competing(&base, kind, at);
        for l in LAYOUTS {
            let b = l.file(&base);
            let [x, y] = sides.each_ref().map(|f| l.file(f));
            for (o, t) in [(&x, &y), (&y, &x)] {
                let got = merge(l.path(), &b, o, t);
                prop_assert_eq!(got, None, "{:?}\n{}\n{}\n{}", l, b, o, t);
            }
        }
    }
}

/// One test per language and signature style, so they run in parallel.
macro_rules! per_language {
    ($($exact:ident, $damaged:ident: $lang:expr;)*) => {
        proptest! {
            #![proptest_config(config())]
            $(#[test]
            fn $exact(base in base(), sig in sig_change(), body in body_edit()) {
                for method in [false, true] {
                    check(layout($lang, method), &base, &sig, change_body(&base, &body));
                }
            }

            #[test]
            fn $damaged(
                base in base(),
                sig in sig_change(),
                body in body_edit(),
                at in any::<Index>(),
                garbage in prop::collection::vec(prop::sample::select(&GARBAGE[..]), 1..6),
            ) {
                for method in [false, true] {
                    damage(layout($lang, method), &base, &sig, &body, at, &garbage.concat());
                }
            })*
        }
    };
}

per_language! {
    clean_is_exact_ts, damaged_inputs_ts: Ts;
    clean_is_exact_python, damaged_inputs_python: Py;
    clean_is_exact_go, damaged_inputs_go: Go;
    clean_is_exact_go_multiline, damaged_inputs_go_multiline: GoMultiline;
}

/// The body side adds a use of a parameter far from the signature: a lost one
/// merges clean, in every layout, and [`check`] asserts that it is reported.
#[test]
fn a_late_use_of_a_lost_parameter_is_reported() {
    let config = config();
    let cases = config.cases;
    let mut runner = TestRunner::new(config);
    let strategy = (base(), sig_change(), 0u8..3, any::<Index>());
    let mut counts = [0; LAYOUTS.len()];
    for _ in 0..cases {
        let (base, sig, kind, at) = strategy.new_tree(&mut runner).unwrap().current();
        for (l, count) in LAYOUTS.into_iter().zip(&mut counts) {
            *count += u32::from(check(l, &base, &sig, use_late(&base, kind, at)));
        }
    }
    assert!(counts.iter().all(|n| *n >= 10), "{counts:?}");
}

/// Clean merges that git's line merge conflicts on, per layout: without
/// some, the properties above would hold vacuously.
#[test]
fn generator_reaches_the_merger() {
    let mut runner = TestRunner::new(config());
    let strategy = (base(), sig_change(), body_edit());
    let mut counts = [0; LAYOUTS.len()];
    for _ in 0..256 {
        let (base, sig, body) = strategy.new_tree(&mut runner).unwrap().current();
        let sides = [
            &base,
            &signature_side(&base, &sig).0,
            &change_body(&base, &body).0,
        ];
        for (l, count) in LAYOUTS.into_iter().zip(&mut counts) {
            // Go signatures on one line have a layout of their own.
            if l.lang == GoMultiline && base.params.is_empty() {
                continue;
            }
            let [b, o, t] = sides.map(|f| l.file(f));
            if line::merge_lines(&b, &o, &t, &Default::default()).conflicts > 0
                && merge(l.path(), &b, &o, &t).is_some()
            {
                *count += 1;
            }
        }
    }
    assert!(counts.iter().all(|n| *n >= 10), "{counts:?}");
}
