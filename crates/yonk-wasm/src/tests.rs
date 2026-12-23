use super::*;
use std::path::PathBuf;

fn input(path: &str, base: &str, ours: &str, theirs: &str) -> MergeInput {
    MergeInput {
        path: path.into(),
        base: base.into(),
        ours: ours.into(),
        theirs: theirs.into(),
        style: None,
    }
}

#[path = "../../yonk-core/src/test_support.rs"]
mod test_support;

fn fixtures_dir() -> PathBuf {
    test_support::manifest_dir().join("../../tests/fixtures")
}

/// The options `yonk merge` (`crates/yonk/src/merge_cmd.rs`) runs with its
/// defaults: `git merge`'s histogram diff and zealous merge level, spelled
/// out here rather than taken from the crate under test.
fn cli_options() -> MergeOptions {
    MergeOptions {
        line: line::MergeOptions {
            diff_algorithm: line::DiffAlgorithm::Histogram,
            level: line::MergeLevel::Zealous,
            ..Default::default()
        },
        ..MergeOptions::default()
    }
}

/// The fixture cases: each dir with a `base.<ext>`; a dir without one (such
/// as `decorators/`) groups cases in its subdirectories, and `verify_*` dirs
/// are whole repos for the test map, not merge cases.
fn fixture_cases() -> Vec<(String, PathBuf, String)> {
    let base_ext = |dir: &Path| {
        std::fs::read_dir(dir).unwrap().find_map(|e| {
            let f = e.unwrap().file_name().to_string_lossy().into_owned();
            f.strip_prefix("base.").map(str::to_owned)
        })
    };
    let mut cases = Vec::new();
    let mut dirs: Vec<PathBuf> = std::fs::read_dir(fixtures_dir())
        .unwrap()
        .map(|e| e.unwrap().path())
        .filter(|p| p.is_dir())
        // `bumps/` cases need their real file name (package.json, uv.lock, ...);
        // the structured drivers' own tests read them.
        .filter(|p| {
            let n = p.file_name().unwrap().to_string_lossy();
            !n.starts_with("verify_") && n != "bumps"
        })
        .collect();
    dirs.sort();
    for dir in dirs {
        let group = dir.file_name().unwrap().to_string_lossy().into_owned();
        if let Some(ext) = base_ext(&dir) {
            cases.push((group, dir, ext));
            continue;
        }
        let mut subs: Vec<PathBuf> = std::fs::read_dir(&dir)
            .unwrap()
            .map(|e| e.unwrap().path())
            .filter(|p| p.is_dir())
            .collect();
        subs.sort();
        for sub in subs {
            let ext = base_ext(&sub).unwrap_or_else(|| panic!("{}: no base.<ext>", sub.display()));
            let name = format!("{group}/{}", sub.file_name().unwrap().to_string_lossy());
            cases.push((name, sub, ext));
        }
    }
    cases
}

/// Non-blank lines, trimmed, as a sorted multiset, for comparing with git's
/// own clean merge the way `crates/yonk/tests/bench_regressions.rs` does.
fn line_multiset(s: &str) -> Vec<&str> {
    let mut v: Vec<&str> = s.lines().map(str::trim).filter(|l| !l.is_empty()).collect();
    v.sort_unstable();
    v
}

/// Benchmark cases Yonk still loses to git on (`bench_regress_known.txt`,
/// owned by `crates/yonk/tests/bench_regressions.rs`): the playground must
/// still match the CLI there, but not git.
fn known_bench_misses() -> Vec<String> {
    let text =
        std::fs::read_to_string(fixtures_dir().join("bench_regress_known.txt")).unwrap_or_default();
    text.lines()
        .filter_map(|l| l.split('#').next()?.split_whitespace().next())
        .map(str::to_owned)
        .collect()
}

/// Every fixture merges through the playground API exactly as `yonk merge`
/// would (the same text and conflict count as yonk-core's entity merge with
/// the CLI's options), and meets the fixture's own expectation: an
/// `expect_conflict` marker or a README `expect: conflict` or `expect: caught`
/// (the benchmark regressions) must conflict, never merge cleanly.
#[test]
fn fixtures_merge_like_the_cli() {
    let cases = fixture_cases();
    assert!(cases.len() >= 30, "fixture corpus went missing");
    let known = known_bench_misses();
    for (name, dir, ext) in cases {
        let read = |stem: &str| std::fs::read_to_string(dir.join(format!("{stem}.{ext}"))).ok();
        let path = format!("case.{ext}");
        let i = input(
            &path,
            &read("base").unwrap(),
            &read("ours").unwrap(),
            &read("theirs").unwrap(),
        );
        let got = merge(&i);
        let core = merge_one(
            Path::new(&path),
            &i.base,
            &i.ours,
            &i.theirs,
            &cli_options(),
        );
        assert_eq!(got.merged, core.outcome.text(), "{name}");
        assert_eq!(got.conflicts, core.outcome.conflicts(), "{name}");
        // Markers at a line's start: a file may hold the text in a
        // string or comment (bench/e2e/run.py, bead yonk-2py3).
        assert_eq!(
            got.conflicts == 0,
            !got.merged.lines().any(|l| l.starts_with("<<<<<<<")),
            "{name}"
        );

        let readme = std::fs::read_to_string(dir.join("README")).unwrap_or_default();
        let bench_expect = readme
            .lines()
            .find_map(|l| l.strip_prefix("expect:"))
            .map(str::trim);
        if dir.join("expect_conflict").exists()
            || matches!(bench_expect, Some("conflict" | "caught"))
        {
            // `expect: caught`: git merges clean but leaves a real break that
            // Yonk keeps as a conflict (see crates/yonk/tests/bench_regressions.rs).
            assert!(
                got.conflicts > 0,
                "{name}: FALSE CLEAN MERGE, must conflict"
            );
        } else if bench_expect.is_some() {
            if known.contains(&name) {
                continue; // a known miss: the CLI conflicts here too
            }
            // `expect: clean`: expected.<ext> is git's own merge; Yonk may
            // order lines differently but must keep the same lines.
            assert_eq!(got.conflicts, 0, "{name}");
            let expected = read("expected").unwrap();
            assert_eq!(
                line_multiset(&got.merged),
                line_multiset(&expected),
                "{name}"
            );
        } else if let Some(expected) = read("expected") {
            assert_eq!(got.conflicts, 0, "{name}");
            assert_eq!(got.merged, expected, "{name}");
        }
    }
}

#[test]
fn unsupported_language_falls_back_to_line_merge() {
    let r = merge(&input("notes.txt", "a\nb\nc\n", "A\nb\nc\n", "a\nb\nC\n"));
    assert_eq!(r.merged, "A\nb\nC\n");
    assert_eq!(r.conflicts, 0);
    assert_eq!(r.strategy, "line (unsupported language)");
    assert_eq!(r.language, None);
    assert!(r.findings.is_empty());
}

#[test]
fn line_conflict_is_reported_with_markers() {
    let r = merge(&input("notes.txt", "a\n", "b\n", "c\n"));
    assert_eq!(r.conflicts, 1);
    assert_eq!(r.git_conflicts, 1);
    assert!(r.merged.contains("<<<<<<<") && r.merged.contains(">>>>>>>"));
}

#[test]
fn conflict_style_is_honoured() {
    let mut i = input("notes.txt", "a\n", "b\n", "c\n");
    i.style = Some("diff3".into());
    let r = merge(&i);
    assert_eq!(r.conflicts, 1);
    assert!(r.merged.contains("|||||||"), "{}", r.merged);
    i.style = Some("bogus".into());
    assert!(!merge(&i).merged.contains("|||||||"));
}

#[test]
fn entity_merge_resolves_what_git_conflicts_on() {
    let base = "def a():\n    return 1\n\n\ndef b():\n    return 2\n";
    let ours = "def a():\n    return 1\n\n\ndef b():\n    return 2\n\n\ndef c():\n    return 3\n";
    let theirs = "def a():\n    return 1\n\n\ndef b():\n    return 2\n\n\ndef d():\n    return 4\n";
    let r = merge(&input("m.py", base, ours, theirs));
    assert_eq!(r.conflicts, 0, "{}", r.merged);
    assert_eq!(r.git_conflicts, 1, "git's line merge conflicts here");
    assert!(r.merged.contains("def c()") && r.merged.contains("def d()"));
    assert_eq!(r.language.as_deref(), Some("python"));
}

#[test]
fn semantic_findings_are_reported() {
    let base = "def f():\n    return 1\n";
    let ours = "def f():\n    return 2\n";
    let theirs = "def f():\n    x = 1\n    return 1\n";
    let r = merge(&input("m.py", base, ours, theirs));
    assert!(
        r.conflicts > 0 || !r.findings.is_empty(),
        "both sides edited f: expected a conflict or a both-edited finding"
    );

    let base = "def helper():\n    return 1\n\n\ndef main():\n    return 0\n";
    let ours = "def helper2():\n    return 1\n\n\ndef main():\n    return 0\n";
    let theirs = "def helper():\n    return 1\n\n\ndef main():\n    return helper()\n";
    let r = merge(&input("m.py", base, ours, theirs));
    let broken = |fs: &[checks::Finding]| {
        fs.iter()
            .any(|f| f.kind == checks::FindingKind::BrokenReference && f.symbol == "helper")
    };
    // Git merges this cleanly into broken code. Yonk either keeps a conflict
    // (and shows the break in git's result) or keeps git's result flagged.
    assert_eq!(r.git_conflicts, 0);
    if r.conflicts > 0 {
        assert!(broken(&r.git_breaks), "{:?}", r.git_breaks);
    } else {
        assert!(broken(&r.findings), "{:?}", r.findings);
    }
}

#[test]
fn git_breaks_stay_empty_without_a_break() {
    // A real conflict git also has: no clean git result to blame.
    let base = "def add(a, b):\n    return a + b\n";
    let ours = "def add(a, b):\n    return a + b + 1\n";
    let theirs = "def add(a, b):\n    return a + b + 2\n";
    let r = merge(&input("a.py", base, ours, theirs));
    assert!(r.conflicts > 0);
    assert!(r.git_breaks.is_empty(), "{:?}", r.git_breaks);
    // A clean merge.
    let r = merge(&input("a.py", base, ours, base));
    assert!(r.git_breaks.is_empty());
    // A TOML real conflict that is no break.
    let r = merge(&input(
        "Cargo.toml",
        "[a]\nv = 1\n",
        "[a]\nv = 2\n",
        "[a]\nv = 3\n",
    ));
    assert!(r.conflicts > 0);
    assert!(r.git_breaks.is_empty(), "{:?}", r.git_breaks);
}

#[test]
fn toml_break_is_named_in_git_breaks() {
    let base = "[\"a b\"]\nx = 1\ny = 1\nw = 1\n";
    let ours = "[\"a b\"]\nz.\"q r\" = 1\nx = 1\ny = 1\nw = 1\n";
    let theirs = "[\"a b\"]\nx = 1\ny = 1\nw = 1\nz.\"q r\" = 2\n";
    let r = merge(&input("Cargo.toml", base, ours, theirs));
    assert_eq!(r.conflicts, 1);
    assert_eq!(r.git_breaks.len(), 1, "{:?}", r.git_breaks);
    assert_eq!(
        r.git_breaks[0].kind,
        checks::FindingKind::DuplicateDefinition
    );
    assert_eq!(r.git_breaks[0].symbol, "\"a b\".z.\"q r\"");
}

#[test]
fn json_api_round_trips_and_never_panics() {
    let out = merge_json(r#"{"path":"a.txt","base":"a\n","ours":"b\n","theirs":"a\n"}"#);
    let v: serde_json::Value = serde_json::from_str(&out).unwrap();
    assert_eq!(v["merged"], "b\n");
    assert_eq!(v["conflicts"], 0);
    assert_eq!(v["strategy"], "trivial");
    assert!(v["findings"].is_array());

    for bad in ["", "not json", "[1,2]", r#"{"base": 3}"#] {
        let v: serde_json::Value = serde_json::from_str(&merge_json(bad)).unwrap();
        assert!(v["error"].is_string(), "{bad}: {v}");
    }
    // Missing fields default to empty strings.
    let v: serde_json::Value = serde_json::from_str(&merge_json("{}")).unwrap();
    assert_eq!(v["merged"], "");
}

/// `merge_json` on generated input: a valid request merges exactly like
/// `yonk_core::merge_files`, a bad one gives a JSON error, and nothing panics
/// (proptest reports and shrinks a panic like any other failure).
mod merge_property {
    use super::*;
    use proptest::prelude::*;
    use proptest::sample::{select, subsequence, Index};
    use proptest::test_runner::{Config, RngSeed, TestCaseError, TestCaseResult, TestRunner};
    use serde_json::{json, Value};
    use std::cell::RefCell;
    use std::collections::BTreeMap;

    /// 256 cases unless `PROPTEST_CASES` says otherwise, and the same ones on
    /// every run unless `PROPTEST_RNG_SEED` does.
    fn config() -> Config {
        let env = Config::default();
        Config {
            rng_seed: match env.rng_seed {
                RngSeed::Random => RngSeed::Fixed(0x594f_4e4b),
                fixed => fixed,
            },
            failure_persistence: None,
            ..env
        }
    }

    // ---- Files ----

    #[derive(Clone, Copy, Debug, PartialEq)]
    enum Lang {
        Ts,
        Tsx,
        Js,
        Py,
        Go,
        Rust,
        Java,
        Txt,
        Toml,
        Json,
    }
    use Lang::{Go, Java, Js, Json, Py, Rust, Toml, Ts, Tsx, Txt};

    /// The languages the playground merges entity by entity.
    const ENTITY_LANGS: [Lang; 7] = [Ts, Tsx, Js, Py, Go, Rust, Java];

    impl Lang {
        fn path(self) -> &'static str {
            match self {
                Ts => "a.ts",
                Tsx => "a.tsx",
                Js => "a.js",
                Py => "a.py",
                Go => "a.go",
                Rust => "a.rs",
                Java => "A.java",
                Txt => "notes.txt",
                Toml => "Cargo.toml",
                Json => "package.json",
            }
        }
    }

    /// The first `OLD` names are for the base, the rest for what a side adds
    /// or renames to; few, so both sides often pick the same one.
    const NAMES: [&str; 11] = [
        "load", "parse", "emit", "scan", "walk", "fetch", "count", "draw", "fresh", "extra",
        "other",
    ];
    const OLD: usize = 8;

    /// One function, or a class with one method, and its body lines.
    #[derive(Clone, Debug)]
    struct Def {
        name: usize,
        class: bool,
        body: Vec<usize>,
    }

    #[derive(Clone, Debug)]
    struct File {
        imports: Vec<usize>,
        defs: Vec<Def>,
    }

    #[derive(Clone, Debug)]
    enum Edit {
        Line(Index, Index, usize),
        Insert(Index, Index, usize),
        Delete(Index),
        Rename(Index, usize),
        Move(Index, Index),
        Add(Index, Def),
        Import(usize),
    }

    impl File {
        fn apply(&mut self, edit: &Edit) {
            let n = self.defs.len();
            match edit {
                Edit::Import(k) => self.imports.push(*k),
                Edit::Add(at, def) => self.defs.insert(at.index(n + 1), def.clone()),
                _ if n == 0 => {}
                Edit::Line(d, l, v) => {
                    let body = &mut self.defs[d.index(n)].body;
                    let l = l.index(body.len());
                    body[l] = *v;
                }
                Edit::Insert(d, l, v) => {
                    let body = &mut self.defs[d.index(n)].body;
                    body.insert(l.index(body.len() + 1), *v);
                }
                Edit::Delete(d) => drop(self.defs.remove(d.index(n))),
                Edit::Rename(d, name) => self.defs[d.index(n)].name = *name,
                Edit::Move(from, to) => {
                    let def = self.defs.remove(from.index(n));
                    self.defs.insert(to.index(n), def);
                }
            }
        }

        fn render(&self, lang: Lang) -> String {
            let imports = self.imports.iter().map(|i| match lang {
                Ts | Tsx | Js => format!("import {{ i{i} }} from \"./i{i}\";\n"),
                Py | Txt => format!("import i{i}\n"),
                Go => format!("import \"i{i}\"\n"),
                Rust => format!("use i{i}::T{i};\n"),
                Java => format!("import a.I{i};\n"),
                Toml => format!("i{i} = 1\n"),
                Json => format!("  \"i{i}\": 1,\n"),
            });
            let imports: String = imports.collect();
            let defs: Vec<String> = self.defs.iter().map(|d| d.render(lang)).collect();
            let defs = defs.join(if lang == Json { ",\n" } else { "\n" });
            match lang {
                Go => format!("package p\n\n{imports}\n{defs}"),
                Java => format!("{imports}\nclass A {{\n{defs}}}\n"),
                Json => format!("{{\n{imports}{defs}\n}}\n"),
                _ => format!("{imports}\n{defs}"),
            }
        }
    }

    impl Def {
        fn render(&self, lang: Lang) -> String {
            let name = NAMES[self.name];
            let (head, ret, foot) = match (lang, self.class) {
                (Ts, false) => (format!("function {name}(x: number) {{"), "return x;", "}"),
                (Ts, true) => (
                    format!("class C{name} {{\n  {name}(x: number) {{"),
                    "return x;",
                    "  }\n}",
                ),
                (Tsx, false) => (
                    format!("export function {name}(x: number) {{"),
                    "return <b id=\"r\">{x}</b>;",
                    "}",
                ),
                (Tsx, true) => (
                    format!("class C{name} {{\n  {name}(x: number) {{"),
                    "return <b id=\"r\">{x}</b>;",
                    "  }\n}",
                ),
                (Js, false) => (format!("function {name}(x) {{"), "return x;", "}"),
                (Js, true) => (
                    format!("class C{name} {{\n  {name}(x) {{"),
                    "return x;",
                    "  }\n}",
                ),
                (Py, false) => (format!("def {name}(x):"), "return x", ""),
                (Py, true) => (
                    format!("class C{name}:\n  def {name}(self, x):"),
                    "return x",
                    "",
                ),
                (Go, false) => (format!("func {name}(x int) int {{"), "return x", "}"),
                (Go, true) => (
                    format!(
                        "type C{name} struct {{\n    n int\n}}\n\nfunc (c *C{name}) {name}(x int) int {{"
                    ),
                    "return x",
                    "}",
                ),
                (Rust, false) => (format!("fn {name}(mut x: i32) -> i32 {{"), "x", "}"),
                (Rust, true) => (
                    format!("struct C{name};\n\nimpl C{name} {{\n  fn {name}(mut x: i32) -> i32 {{"),
                    "x",
                    "  }\n}",
                ),
                (Java, false) => (format!("  static int {name}(int x) {{"), "return x;", "  }"),
                (Java, true) => (
                    format!("  static class C{name} {{\n  static int {name}(int x) {{"),
                    "return x;",
                    "  }\n  }",
                ),
                (Txt, _) => (format!("{name}:"), "end", ""),
                (Toml, _) => (format!("[{name}]"), "", ""),
                (Json, _) => (format!("  \"{name}\": {{"), "\"end\": 0", "  }"),
            };
            let mut lines = vec![head];
            for (i, &v) in self.body.iter().enumerate() {
                let call = NAMES[v % NAMES.len()];
                lines.push(match lang {
                    Toml => format!("k{i} = {v}"),
                    Json => format!("    \"k{i}\": {v},"),
                    Py | Go | Txt if v < 5 => format!("    x += {v}"),
                    Py | Go | Txt => format!("    x = {call}(x)"),
                    _ if v < 5 => format!("    x += {v};"),
                    _ => format!("    x = {call}(x);"),
                });
            }
            if !ret.is_empty() {
                lines.push(format!("    {ret}"));
            }
            if !foot.is_empty() {
                lines.push(foot.to_owned());
            }
            lines.join("\n") + "\n"
        }
    }

    /// A change to the raw text of one version, or of all three.
    #[derive(Clone, Debug)]
    enum Twist {
        None,
        Cut(usize, Index),
        Empty(usize),
        NoFinalNewline(usize),
        Crlf(usize),
        /// A line put into the version, not always in valid code.
        Line(usize, Index, &'static str),
    }

    /// `Twist`'s version number for all three.
    const ALL: usize = 3;

    const ODD_LINES: [&str; 8] = [
        "// h\u{e9}llo \u{4e16}\u{754c} \u{1f980}",
        "# h\u{e9}llo \u{4e16}\u{754c} \u{1f980}",
        "\u{feff}\u{2028}",
        "\0",
        "s = \"a\\\"b\\\\\"",
        "<<<<<<< ours",
        "=======",
        "<<<<<<< ours\na\n=======\nb\n>>>>>>> theirs",
    ];

    /// The byte offset of a character boundary of `s`, before its end if `s`
    /// is not empty.
    fn boundary(s: &str, at: &Index) -> usize {
        let n = s.chars().count().max(1);
        s.char_indices().nth(at.index(n)).map_or(0, |(i, _)| i)
    }

    impl Twist {
        fn apply(&self, texts: &mut [String; 3]) {
            let (Twist::Cut(v, _)
            | Twist::Empty(v)
            | Twist::NoFinalNewline(v)
            | Twist::Crlf(v)
            | Twist::Line(v, ..)) = self
            else {
                return;
            };
            for (_, s) in texts
                .iter_mut()
                .enumerate()
                .filter(|(i, _)| *v == ALL || i == v)
            {
                match self {
                    Twist::None => {}
                    Twist::Cut(_, at) => s.truncate(boundary(s, at)),
                    Twist::Empty(_) => s.clear(),
                    Twist::NoFinalNewline(_) => drop(s.pop()),
                    Twist::Crlf(_) => *s = s.replace('\n', "\r\n"),
                    Twist::Line(_, at, line) => {
                        let mut lines: Vec<&str> = s.split('\n').collect();
                        lines.insert(at.index(lines.len()), line);
                        *s = lines.join("\n");
                    }
                }
            }
        }
    }

    // ---- Requests ----

    /// The request's fields, in the order of `Req::field`.
    const FIELDS: [&str; 5] = ["path", "base", "ours", "theirs", "style"];

    #[derive(Clone, Debug)]
    struct Req {
        path: &'static str,
        /// Base, ours, theirs.
        texts: [String; 3],
        /// `None`: no `style` field. `Some(None)`: a null one.
        style: Option<Option<&'static str>>,
    }

    impl Req {
        fn json(&self) -> Value {
            let [base, ours, theirs] = &self.texts;
            let mut v = json!({ "path": self.path, "base": base, "ours": ours, "theirs": theirs });
            if let Some(style) = self.style {
                v["style"] = json!(style);
            }
            v
        }
    }

    fn def(names: std::ops::Range<usize>) -> impl Strategy<Value = Def> {
        let body = prop::collection::vec(0..10usize, 2..6);
        (names, prop::bool::weighted(0.2), body).prop_map(|(name, class, body)| Def {
            name,
            class,
            body,
        })
    }

    fn edit() -> impl Strategy<Value = Edit> {
        let at = any::<Index>;
        let new = OLD..NAMES.len();
        prop_oneof![
            4 => (at(), at(), 0..10usize).prop_map(|(d, l, v)| Edit::Line(d, l, v)),
            2 => (at(), at(), 0..10usize).prop_map(|(d, l, v)| Edit::Insert(d, l, v)),
            1 => at().prop_map(Edit::Delete),
            1 => (at(), new.clone()).prop_map(|(d, n)| Edit::Rename(d, n)),
            1 => (at(), at()).prop_map(|(a, b)| Edit::Move(a, b)),
            2 => (at(), def(new)).prop_map(|(i, d)| Edit::Add(i, d)),
            1 => (0..4usize).prop_map(Edit::Import),
        ]
    }

    fn twist() -> impl Strategy<Value = Twist> {
        let at = any::<Index>;
        let v = 0..=ALL;
        prop_oneof![
            10 => Just(Twist::None),
            1 => (0..ALL, at()).prop_map(|(v, i)| Twist::Cut(v, i)),
            1 => (0..ALL).prop_map(Twist::Empty),
            1 => v.clone().prop_map(Twist::NoFinalNewline),
            1 => v.clone().prop_map(Twist::Crlf),
            2 => (v, at(), select(&ODD_LINES[..])).prop_map(|(v, i, l)| Twist::Line(v, i, l)),
        ]
    }

    fn request() -> impl Strategy<Value = Req> {
        let lang = prop_oneof![
            8 => select(&ENTITY_LANGS[..]),
            1 => select(&[Txt, Toml, Json][..]),
        ];
        let names: Vec<usize> = (0..OLD).collect();
        let defs = subsequence(names, 2..=5).prop_flat_map(|names| {
            let defs: Vec<_> = names.into_iter().map(|n| def(n..n + 1)).collect();
            defs
        });
        let base = (prop::collection::vec(0..4usize, 0..2), defs)
            .prop_map(|(imports, defs)| File { imports, defs });
        let side = || prop_oneof![1 => Just(Vec::new()), 9 => prop::collection::vec(edit(), 1..5)];
        let style = select(vec![
            None,
            Some(None),
            Some(Some("merge")),
            Some(Some("diff3")),
            Some(Some("zdiff3")),
            Some(Some(" diff3 ")),
            Some(Some("bogus")),
        ]);
        (lang, base, side(), side(), twist(), style).prop_map(
            |(lang, base, ours, theirs, twist, style)| {
                let edited = |edits: &[Edit]| {
                    let mut file = base.clone();
                    edits.iter().for_each(|e| file.apply(e));
                    file.render(lang)
                };
                let mut texts = [base.render(lang), edited(&ours), edited(&theirs)];
                twist.apply(&mut texts);
                Req {
                    path: lang.path(),
                    texts,
                    style,
                }
            },
        )
    }

    /// A request and which of its [`FIELDS`] to leave out: none, usually.
    fn request_with_gaps() -> impl Strategy<Value = (Req, Vec<usize>)> {
        let gaps = prop_oneof![
            4 => Just(Vec::new()),
            1 => subsequence((0..FIELDS.len()).collect::<Vec<_>>(), 1..=FIELDS.len()),
        ];
        (request(), gaps)
    }

    /// One way to spoil a valid request.
    #[derive(Clone, Debug)]
    enum Spoil {
        Cut(Index),
        WrongType(usize, Value),
        Trailing(&'static str),
        Duplicate(usize),
        LoneSurrogate(usize),
        Scalar(&'static str),
    }

    fn spoil() -> impl Strategy<Value = Spoil> {
        let field = 0..FIELDS.len();
        let wrong = vec![
            json!(3),
            json!(-0.5),
            json!(true),
            json!(null),
            json!(["a"]),
            json!({ "a": "b" }),
        ];
        prop_oneof![
            any::<Index>().prop_map(Spoil::Cut),
            (field.clone(), select(wrong))
                // A null style is a valid one.
                .prop_filter("null style", |(f, v)| FIELDS[*f] != "style" || !v.is_null())
                .prop_map(|(f, v)| Spoil::WrongType(f, v)),
            select(&["x", "{}", "}", ",", "\0", "\"\""][..]).prop_map(Spoil::Trailing),
            field.clone().prop_map(Spoil::Duplicate),
            field.prop_map(Spoil::LoneSurrogate),
            select(&["3", "null", "true", "\"a\"", "", " "][..]).prop_map(Spoil::Scalar),
        ]
    }

    impl Spoil {
        fn kind(&self) -> &'static str {
            match self {
                Spoil::Cut(_) => "bad: cut",
                Spoil::WrongType(..) => "bad: wrong type",
                Spoil::Trailing(_) => "bad: trailing text",
                Spoil::Duplicate(_) => "bad: duplicate field",
                Spoil::LoneSurrogate(_) => "bad: lone surrogate",
                Spoil::Scalar(_) => "bad: no object",
            }
        }

        fn apply(&self, req: &Req) -> String {
            let mut v = req.json();
            match self {
                Spoil::Cut(at) => {
                    let mut s = v.to_string();
                    s.truncate(boundary(&s, at));
                    s
                }
                Spoil::WrongType(f, wrong) => {
                    v[FIELDS[*f]] = wrong.clone();
                    v.to_string()
                }
                Spoil::Trailing(t) => format!("{v}{t}"),
                Spoil::Duplicate(f) => {
                    v[FIELDS[*f]] = json!("a");
                    format!("{{\"{}\":\"b\",{}", FIELDS[*f], &v.to_string()[1..])
                }
                Spoil::LoneSurrogate(f) => {
                    v[FIELDS[*f]] = json!("@surrogate@");
                    v.to_string().replace("@surrogate@", "\\ud800")
                }
                Spoil::Scalar(s) => (*s).to_owned(),
            }
        }
    }

    /// Text that may or may not be a request: random characters, random JSON
    /// tokens, or a request with a few characters replaced, dropped or added.
    fn garbage() -> impl Strategy<Value = String> {
        const TOKENS: [&str; 20] = [
            "{",
            "}",
            "[",
            "]",
            ":",
            ",",
            "\"",
            "\\",
            "\\u",
            "\\ud83e",
            "\"path\"",
            "\"a.py\"",
            "\"base\"",
            "\"ours\"",
            "\"theirs\"",
            "\"style\"",
            "null",
            "1e999",
            "-",
            "\u{e9}",
        ];
        let change = (any::<Index>(), 0..3u8, select(&TOKENS[..]));
        prop_oneof![
            1 => prop::collection::vec(any::<char>(), 0..60)
                .prop_map(|c| c.into_iter().collect::<String>()),
            2 => prop::collection::vec(select(&TOKENS[..]), 0..24).prop_map(|t| t.concat()),
            3 => (request(), prop::collection::vec(change, 1..4)).prop_map(|(req, changes)| {
                let mut s = req.json().to_string();
                for (at, how, token) in changes {
                    let at = boundary(&s, &at);
                    let len = s[at..].chars().next().map_or(0, char::len_utf8);
                    match how {
                        0 => s.replace_range(at..at + len, token),
                        1 => s.replace_range(at..at + len, ""),
                        _ => s.insert_str(at, token),
                    }
                }
                s
            }),
        ]
    }

    // ---- Checks ----

    /// `merge_json`'s answer, which must be a JSON object.
    fn answer(request: &str) -> Result<Value, TestCaseError> {
        let out = merge_json(request);
        let v: Value = serde_json::from_str(&out)
            .map_err(|e| TestCaseError::fail(format!("not JSON: {e}: {out}")))?;
        prop_assert!(v.is_object(), "not an object: {}", out);
        Ok(v)
    }

    /// The request without the fields in `gaps` merges as `yonk_core` merges
    /// the same three texts, where a missing field is an empty one. The
    /// expected options and verdict are spelled out here, not taken from the
    /// crate under test, and the verdict never from the text: an input may
    /// hold conflict markers itself.
    fn check_valid(req: &Req, gaps: &[usize]) -> Result<Value, TestCaseError> {
        let mut json = req.json();
        // Unknown fields are ignored.
        json["unknown"] = json!([1]);
        for &f in gaps {
            json.as_object_mut().unwrap().remove(FIELDS[f]);
        }
        let got = answer(&json.to_string())?;

        let field = |f: usize, value| if gaps.contains(&f) { "" } else { value };
        let mut opts = cli_options();
        opts.line.style = match req.style.flatten().filter(|_| !gaps.contains(&4)) {
            Some("diff3" | " diff3 ") => ConflictStyle::Diff3,
            Some("zdiff3") => ConflictStyle::Zdiff3,
            _ => ConflictStyle::Merge,
        };
        let want = yonk_core::merge_files(
            Path::new(field(0, req.path)),
            field(1, &req.texts[0]),
            field(2, &req.texts[1]),
            field(3, &req.texts[2]),
            &opts,
        )
        .map_err(|e| TestCaseError::fail(e.to_string()))?;

        prop_assert!(got.get("error").is_none(), "{}", got);
        prop_assert_eq!(got["merged"].as_str(), Some(want.text()));
        let conflicts = match &want {
            MergeOutcome::Clean(_) => 0,
            MergeOutcome::Conflict { conflicts, .. } => (*conflicts).max(1),
        };
        prop_assert_eq!(got["conflicts"].as_u64(), Some(conflicts as u64));
        Ok(got)
    }

    fn check_bad(request: &str) -> TestCaseResult {
        let got = answer(request)?;
        prop_assert!(
            got["error"].as_str().is_some_and(|e| !e.is_empty()),
            "no error for {:?}: {}",
            request,
            got
        );
        prop_assert!(got.get("merged").is_none(), "{}", got);
        Ok(())
    }

    /// Either an error with a message or a full answer.
    fn check_garbage(request: &str) -> Result<Value, TestCaseError> {
        let got = answer(request)?;
        let error = got["error"].as_str().is_some_and(|e| !e.is_empty());
        let merged = got["merged"].is_string() && got["conflicts"].is_u64();
        prop_assert!(error != merged, "{}", got);
        Ok(got)
    }

    proptest! {
        #![proptest_config(config())]

        #[test]
        fn valid_requests_merge_like_yonk_core((req, gaps) in request_with_gaps()) {
            check_valid(&req, &gaps)?;
        }

        #[test]
        fn bad_requests_give_a_json_error(req in request(), spoil in spoil()) {
            check_bad(&spoil.apply(&req))?;
        }

        #[test]
        fn garbage_never_panics(text in garbage()) {
            check_garbage(&text)?;
        }
    }

    /// The generators reach what the properties are about: entity merges,
    /// clean and conflicted, in every language, the other merge paths, and
    /// each kind of bad request. Seed and case count are fixed, whatever
    /// `PROPTEST_CASES` says; each minimum is about half of what they give.
    #[test]
    fn generator_reaches_the_merge() {
        let seen = RefCell::new(BTreeMap::<String, usize>::new());
        let count = |what: String| *seen.borrow_mut().entry(what).or_default() += 1;
        let mut runner = TestRunner::new(Config {
            cases: 600,
            rng_seed: RngSeed::Fixed(0x594f_4e4b),
            failure_persistence: None,
            ..Config::default()
        });
        let cases = (request_with_gaps(), spoil(), garbage());
        let run = runner.run(&cases, |((req, gaps), spoil, text)| {
            let got = check_valid(&req, &gaps)?;
            let strategy = got["strategy"].as_str().unwrap();
            count(strategy.to_owned());
            if strategy == "entity" {
                let clean = got["conflicts"] == 0;
                let verdict = if clean { "clean" } else { "conflict" };
                count(format!("{} {verdict}", req.path));
            }
            if !gaps.is_empty() {
                count("missing fields".into());
            }
            check_bad(&spoil.apply(&req))?;
            count(spoil.kind().into());
            let valid = check_garbage(&text)?.get("error").is_none();
            count(format!(
                "garbage: {}",
                if valid { "valid" } else { "error" }
            ));
            Ok(())
        });
        let seen = seen.into_inner();
        run.unwrap_or_else(|e| panic!("{e}\n{seen:#?}"));

        let mut want: Vec<(String, usize)> = Vec::new();
        for lang in ENTITY_LANGS {
            want.push((format!("{} clean", lang.path()), 7));
            want.push((format!("{} conflict", lang.path()), 6));
        }
        for (what, min) in [
            ("trivial", 75),
            ("entity", 135),
            ("git-identical", 7),
            ("line (parse error)", 25),
            ("line (unsupported language)", 30),
            ("missing fields", 60),
            ("bad: cut", 40),
            ("bad: wrong type", 50),
            ("bad: trailing text", 50),
            ("bad: duplicate field", 50),
            ("bad: lone surrogate", 45),
            ("bad: no object", 50),
            ("garbage: valid", 55),
            ("garbage: error", 240),
        ] {
            want.push((what.into(), min));
        }
        for (what, min) in want {
            let n = seen.get(&what).copied().unwrap_or(0);
            assert!(n >= min, "{what}: {n} < {min}\n{seen:#?}");
        }
    }
}
