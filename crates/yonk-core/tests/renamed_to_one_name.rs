//! The two sides rename two different definitions of one scope to the same
//! name: a conflict, unless the language lets the two stand together.
use std::path::Path;
use yonk_core::{merge::MergeOptions, merge_files, MergeOutcome};

/// The merge in both side orders: the clean text, or `None` for a conflict.
fn merge(path: &str, base: &str, a: &str, b: &str) -> [Option<String>; 2] {
    [[a, b], [b, a]].map(|[ours, theirs]| {
        let opts = MergeOptions::default();
        match merge_files(Path::new(path), base, ours, theirs, &opts).unwrap() {
            MergeOutcome::Clean(text) => Some(text),
            MergeOutcome::Conflict { .. } => None,
        }
    })
}

/// `template` with a body of three calls for each `{a}`, `{m}` and `{b}`.
fn fill(path: &str, template: &str) -> String {
    ["a", "m", "b"].iter().fold(template.to_owned(), |text, x| {
        let calls: Vec<String> = (1..4).map(|i| format!("{x}{i}()")).collect();
        let body = match path.rsplit_once('.').unwrap().1 {
            // At the depth of the placeholder.
            "py" | "go" => {
                let at = text.find(&format!("{{{x}}}")).unwrap_or(0);
                let line = text[..at].rfind('\n').map_or(0, |n| n + 1);
                calls.join(&format!("\n{}", &text[line..at]))
            }
            _ => calls.join(";\n") + ";",
        };
        text.replace(&format!("{{{x}}}"), &body)
    })
}

/// One side renames `AA` to `Ren`, the other `BB`.
fn both(path: &str, template: &str) -> (String, [Option<String>; 2]) {
    let base = fill(path, template);
    assert!(base.contains("AA") && base.contains("BB"), "{base}");
    let [a, b] = ["AA", "BB"].map(|old| base.replace(old, "Ren"));
    let want = a.replace("BB", "Ren");
    (want, merge(path, &base, &a, &b))
}

const MID_TS: &str = "function mid() {\n{m}\n}\n";
const MID_PY: &str = "\n\ndef mid():\n    {m}\n\n\n";

#[test]
fn two_definitions_renamed_to_one_name_conflict() {
    let cases = [
        ("a.py", format!("def AA():\n    {{a}}\n{MID_PY}def BB():\n    {{b}}\n")),
        ("a.py", format!("async def AA():\n    {{a}}\n{MID_PY}def BB():\n    {{b}}\n")),
        ("a.py", format!("class AA:\n    def f(self):\n        {{a}}\n{MID_PY}class BB:\n    def g(self):\n        {{b}}\n")),
        ("a.py", format!("class AA:\n    \"\"\"The AA.\"\"\"\n\n    def f(self):\n        {{a}}\n{MID_PY}class BB:\n    \"\"\"The BB.\"\"\"\n\n    def g(self):\n        {{b}}\n")),
        ("a.py", format!("class AA:\n    def f(self):\n        {{a}}\n{MID_PY}def BB():\n    {{b}}\n")),
        ("a.py", "class K:\n    def AA(self):\n        {a}\n\n    def mid(self):\n        {m}\n\n    def BB(self):\n        {b}\n".into()),
        ("a.ts", format!("function AA() {{\n{{a}}\n}}\n\n{MID_TS}\nexport function BB() {{\n{{b}}\n}}\n")),
        ("a.js", format!("class AA {{\n  f() {{\n{{a}}\n  }}\n}}\n\n{MID_TS}\nclass BB {{\n  g() {{\n{{b}}\n  }}\n}}\n")),
        ("a.ts", format!("/** AA. */\nclass AA {{\n  f() {{\n{{a}}\n  }}\n}}\n\n{MID_TS}\n/** BB. */\nclass BB {{\n  g() {{\n{{b}}\n  }}\n}}\n")),
        ("a.ts", "class K {\n  AA() {\n{a}\n  }\n\n  mid() {\n{m}\n  }\n\n  BB() {\n{b}\n  }\n}\n".into()),
        ("a.go", "package p\n\nfunc AA() {\n\t{a}\n}\n\nfunc mid() {\n\t{m}\n}\n\nfunc BB() {\n\t{b}\n}\n".into()),
        ("a.go", "package p\n\nfunc (k K) AA() {\n\t{a}\n}\n\nfunc mid() {\n\t{m}\n}\n\nfunc (k K) BB() {\n\t{b}\n}\n".into()),
        ("A.java", "class AA {\n  void f() {\n{a}\n  }\n}\n\nclass Mid {\n  void m() {\n{m}\n  }\n}\n\nclass BB {\n  void g() {\n{b}\n  }\n}\n".into()),
        ("A.java", "class K {\n  void AA(int x) {\n{a}\n  }\n\n  void mid() {\n{m}\n  }\n\n  void BB(int y) {\n{b}\n  }\n}\n".into()),
        ("A.cs", "class AA\n{\n  void f() {\n{a}\n  }\n}\n\nclass Mid\n{\n  void m() {\n{m}\n  }\n}\n\nclass BB\n{\n  void g() {\n{b}\n  }\n}\n".into()),
        ("a.rs", "fn AA() {\n{a}\n}\n\nfn mid() {\n{m}\n}\n\nfn BB() {\n{b}\n}\n".into()),
    ];
    for (path, template) in cases {
        let (want, got) = both(path, &template);
        assert_eq!(got, [None, None], "{path}\n{want}");
    }
}

#[test]
fn what_the_language_lets_repeat_stays_clean() {
    let cases = [
        ("a.py", "class K:\n    @property\n    def AA(self):\n        {a}\n\n    def mid(self):\n        {m}\n\n    @BB.setter\n    def BB(self, v):\n        {b}\n"),
        ("a.py", "class K:\n    @overload\n    def AA(self, x):\n        {a}\n\n    def mid(self):\n        {m}\n\n    @overload\n    def BB(self, y):\n        {b}\n"),
        ("a.ts", "function AA(x: string): string;\nfunction mid(x: string): string;\nfunction BB(x: number): number;\n"),
        ("a.ts", "class K {\n  static AA() {\n{a}\n  }\n\n  mid() {\n{m}\n  }\n\n  BB() {\n{b}\n  }\n}\n"),
        ("a.ts", "class K {\n  get AA() {\n{a}\n  }\n\n  mid() {\n{m}\n  }\n\n  set BB(v) {\n{b}\n  }\n}\n"),
        ("a.ts", "class AA {\n  f() {\n{a}\n  }\n}\n\nfunction mid() {\n{m}\n}\n\ninterface BB {\n  c: string;\n  d: string;\n  e: string;\n}\n"),
        ("a.ts", "it('AA', () => {\n{a}\n});\n\nit('mid', () => {\n{m}\n});\n\nit('BB', () => {\n{b}\n});\n"),
        ("A.java", "class K {\n  void AA(int x) {\n{a}\n  }\n\n  void mid() {\n{m}\n  }\n\n  void BB(String x) {\n{b}\n  }\n}\n"),
        ("A.cs", "class K\n{\n  void AA(int x) {\n{a}\n  }\n\n  void mid() {\n{m}\n  }\n\n  void BB(string x) {\n{b}\n  }\n}\n"),
        ("a.rs", "#[cfg(unix)]\nfn AA() {\n{a}\n}\n\nfn mid() {\n{m}\n}\n\n#[cfg(windows)]\nfn BB() {\n{b}\n}\n"),
        ("a.rs", "impl AA {\n  fn f() {\n{a}\n  }\n}\n\nfn mid() {\n{m}\n}\n\nimpl BB {\n  fn g() {\n{b}\n  }\n}\n"),
        // Other scopes.
        ("a.py", "class K:\n    def AA(self):\n        {a}\n\n\nclass L:\n    def mid(self):\n        {m}\n\n\nclass M:\n    def BB(self):\n        {b}\n"),
        ("a.ts", "class K {\n  AA() {\n{a}\n  }\n}\n\nclass L {\n  mid() {\n{m}\n  }\n}\n\nclass M {\n  BB() {\n{b}\n  }\n}\n"),
        ("a.go", "package p\n\nfunc (k K) AA() {\n\t{a}\n}\n\nfunc mid() {\n\t{m}\n}\n\nfunc (j J) BB() {\n\t{b}\n}\n"),
    ];
    for (path, template) in cases {
        let (want, got) = both(path, template);
        for got in got {
            assert_eq!(got.as_deref(), Some(want.as_str()), "{path}");
        }
    }
}

/// A class one side renamed is still one scope.
#[test]
fn methods_of_a_class_that_one_side_renamed_too() {
    let path = "a.py";
    let base = fill(path, "class K:\n    def AA(self):\n        {a}\n\n    def mid(self):\n        {m}\n\n    def BB(self):\n        {b}\n");
    let a = base.replace("class K", "class New").replace("AA", "Ren");
    let b = base.replace("BB", "Ren");
    assert_eq!(merge(path, &base, &a, &b), [None, None]);
}

#[test]
fn one_definition_that_both_sides_rename_alike_stays_clean() {
    for (path, template) in [
        ("a.py", format!("def AA():\n    {{a}}\n{MID_PY}def BB():\n    {{b}}\n")),
        ("a.ts", format!("/** AA. */\nclass AA {{\n  f() {{\n{{a}}\n  }}\n}}\n\n{MID_TS}")),
    ] {
        let base = fill(path, &template);
        let a = base.replace("AA", "Ren");
        let b = a.replace("m2()", "m2(1)");
        for got in merge(path, &base, &a, &b) {
            assert_eq!(got.as_deref(), Some(b.as_str()), "{path}");
        }
    }
}
