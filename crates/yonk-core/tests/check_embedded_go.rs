//! A Go struct loses its embedded `sync.Mutex` on one side while the other
//! side adds a call of `Lock` on it (bead yonk-z9wn5.17). Git merges these
//! clean, and the result does not compile.
use std::path::Path;
use std::process::Command;
use std::sync::atomic::{AtomicUsize, Ordering};
use yonk_core::checks::{check, check_merge, FileVersions, Finding, FindingKind, MergeSide};
use yonk_core::{parse::parse_entities, Language};

/// Git's line merge of the three texts, which must be clean.
fn git_merge(name: &str, base: &str, ours: &str, theirs: &str) -> String {
    static NEXT: AtomicUsize = AtomicUsize::new(0);
    let id = NEXT.fetch_add(1, Ordering::Relaxed);
    let dir = std::env::temp_dir().join(format!("yonk-embedded-go-{}-{id}", std::process::id()));
    std::fs::create_dir(&dir).unwrap();
    let write = |file: &str, text: &str| std::fs::write(Path::new(&dir).join(file), text).unwrap();
    write("base", base);
    write("ours", ours);
    write("theirs", theirs);
    let output = Command::new("git")
        .current_dir(&dir)
        .args(["merge-file", "-p", "ours", "base", "theirs"])
        .output()
        .unwrap();
    std::fs::remove_dir_all(dir).unwrap();
    assert!(output.status.success(), "{name}: git conflicts: {output:?}");
    String::from_utf8(output.stdout).unwrap()
}

const TYPES: &str = "pkg/samplingpolicy/types.go";
/// The use, in the struct's package.
const RATE: &str = "pkg/samplingpolicy/rate.go";
/// The use, in another package.
const FAR: &str = "processor/sampling/rate.go";

const BASE: usize = 0;
/// The side that removes the embedded lock.
const X: usize = 1;
/// The side that adds the use.
const Y: usize = 2;
const ALL: &[usize] = &[BASE, X, Y];

const TYPES_BASE: &str = r#"package samplingpolicy

import (
	"sync"
	"time"
)

// TraceData stores the sampling related trace data.
type TraceData struct {
	sync.Mutex
	ArrivalTime time.Time
	SpanCount   int
}

type Decision int

func count(trace *TraceData) int {
	trace.Lock()
	defer trace.Unlock()
	return trace.SpanCount
}

func (d Decision) String() string {
	return "decision"
}
"#;

const RATE_ADDED: &str = r#"package samplingpolicy

import "context"

type rate struct{ limit int }

func (r *rate) Evaluate(_ context.Context, id string, trace *TraceData) (Decision, error) {
	trace.Lock()
	defer trace.Unlock()
	return Decision(trace.SpanCount), nil
}
"#;

const FAR_ADDED: &str = r#"package sampling

import (
	"context"

	"github.com/open-telemetry/contrib/pkg/samplingpolicy"
)

type rate struct{ limit int }

func (r *rate) Evaluate(_ context.Context, trace *samplingpolicy.TraceData) (int, error) {
	trace.Lock()
	defer trace.Unlock()
	return trace.SpanCount, nil
}
"#;

/// A merge, as base, X and Y of each file.
#[derive(Clone)]
struct Merge {
    files: Vec<(String, [String; 3])>,
    /// Edits of the merged text of a file.
    resolved: Vec<(&'static str, &'static str, &'static str)>,
    /// Whether every version is valid Go.
    valid: bool,
}

impl Merge {
    /// X removes the embedded mutex and its uses.
    fn new() -> Self {
        let merge = Merge {
            files: Vec::new(),
            resolved: Vec::new(),
            valid: true,
        };
        merge
            .add(TYPES, [TYPES_BASE; 3])
            .edit(TYPES, &[X], "\tsync.Mutex\n", "")
            .edit(TYPES, &[X], "\t\"sync\"\n", "")
            .edit(TYPES, &[X], "\ttrace.Lock()\n\tdefer trace.Unlock()\n", "")
    }

    /// The real case: Y adds a file that locks the struct.
    fn near() -> Self {
        Self::new().add(RATE, ["", "", RATE_ADDED])
    }

    /// The same, from another package.
    fn far() -> Self {
        Self::new().add(FAR, ["", "", FAR_ADDED])
    }

    fn add(mut self, path: &str, versions: [&str; 3]) -> Self {
        self.files
            .push((path.to_string(), versions.map(str::to_string)));
        self
    }

    fn file(&mut self, path: &str) -> &mut (String, [String; 3]) {
        self.files.iter_mut().find(|f| f.0 == path).unwrap()
    }

    /// Replace `from`, which must be there, in some versions of a file.
    fn edit(mut self, path: &str, versions: &[usize], from: &str, to: &str) -> Self {
        for &v in versions {
            let text = &mut self.file(path).1[v];
            assert!(text.contains(from), "no {from:?} in version {v} of {path}");
            *text = text.replace(from, to);
        }
        self
    }

    fn rename(mut self, path: &str, to: &str) -> Self {
        self.file(path).0 = to.to_string();
        self
    }

    fn append(mut self, path: &str, versions: &[usize], text: &str) -> Self {
        for &v in versions {
            self.file(path).1[v].push_str(text);
        }
        self
    }

    fn resolve(mut self, path: &'static str, from: &'static str, to: &'static str) -> Self {
        self.resolved.push((path, from, to));
        self
    }

    fn invalid(mut self) -> Self {
        self.valid = false;
        self
    }

    /// The findings, with X as `side`.
    fn findings(&self, name: &str, side: MergeSide) -> Vec<Finding> {
        let files: Vec<(&str, [&str; 3], String)> = self
            .files
            .iter()
            .map(|(path, [base, x, y])| {
                let (ours, theirs) = match side {
                    MergeSide::Ours => (x, y),
                    MergeSide::Theirs => (y, x),
                };
                let mut merged = git_merge(name, base, ours, theirs);
                for (_, from, to) in self.resolved.iter().filter(|r| r.0 == path) {
                    assert!(merged.contains(from), "{name}: no {from:?}");
                    merged = merged.replace(from, to);
                }
                for text in [base, ours, theirs, &merged] {
                    let parsed = parse_entities(Language::Go, text);
                    assert!(!self.valid || parsed.is_ok(), "{name}: {parsed:?}\n{text}");
                }
                (path.as_str(), [base, ours, theirs].map(|s| &**s), merged)
            })
            .collect();
        let versions: Vec<FileVersions> = files
            .iter()
            .map(|(path, [base, ours, theirs], merged)| FileVersions {
                path,
                base,
                ours,
                theirs,
                merged,
            })
            .collect();
        check_merge(&versions)
            .into_iter()
            .filter(|f| f.message.contains("removed the embedded"))
            .collect()
    }

    /// Check both side orders for exactly these (path, symbol) findings.
    fn assert_finds(&self, name: &str, want: &[(&str, &str)]) {
        for side in [MergeSide::Ours, MergeSide::Theirs] {
            let found = self.findings(name, side);
            let got: Vec<_> = found
                .iter()
                .map(|f| {
                    (
                        f.path.as_deref().unwrap(),
                        f.symbol.as_str(),
                        f.side,
                        f.kind,
                    )
                })
                .collect();
            let want: Vec<_> = want
                .iter()
                .map(|&(path, symbol)| (path, symbol, Some(side), FindingKind::BrokenReference))
                .collect();
            assert_eq!(got, want, "{name}, removed by {side:?}");
        }
    }
}

/// Expected findings, as (path, symbol).
type Found = &'static [(&'static str, &'static str)];

const EVALUATE: &str = "(_ context.Context, id string, trace *TraceData)";
const BODY: &str = "\ttrace.Lock()\n\tdefer trace.Unlock()\n";

#[test]
fn reports_the_real_case() {
    let near = Merge::near();
    near.assert_finds("same package", &[(RATE, "TraceData.Lock")]);
    let messages = [MergeSide::Ours, MergeSide::Theirs]
        .map(|side| near.findings("message", side)[0].message.clone());
    assert_eq!(
        messages,
        [
            "ours removed the embedded `sync.Mutex` of `TraceData`, but theirs uses `Lock`, \
             `Unlock` on it, which the merge kept",
            "theirs removed the embedded `sync.Mutex` of `TraceData`, but ours uses `Lock`, \
             `Unlock` on it, which the merge kept",
        ]
    );
    Merge::far().assert_finds("other package", &[(FAR, "TraceData.Lock")]);
}

#[test]
fn reports_other_shapes() {
    let near = Merge::near;
    let far = Merge::far;
    let lock: Found = &[(RATE, "TraceData.Lock")];
    let cases: Vec<(&str, Merge, Found)> = vec![
        (
            "RWMutex",
            near()
                .edit(TYPES, &[BASE, Y], "sync.Mutex", "sync.RWMutex")
                .edit(RATE, &[Y], "trace.Lock()", "trace.RLock()")
                .edit(RATE, &[Y], "trace.Unlock()", "trace.RUnlock()"),
            &[(RATE, "TraceData.RLock")],
        ),
        (
            "embedded pointer",
            near().edit(TYPES, &[BASE, Y], "\tsync.Mutex", "\t*sync.Mutex"),
            lock,
        ),
        (
            "receiver",
            near().edit(
                RATE,
                &[Y],
                "(r *rate) Evaluate(_ context.Context, id string, trace *TraceData)",
                "(trace *TraceData) Evaluate(_ context.Context, id string)",
            ),
            lock,
        ),
        (
            "value parameter",
            near().edit(RATE, &[Y], "trace *TraceData", "trace TraceData"),
            lock,
        ),
        (
            "several names in one parameter",
            near().edit(RATE, &[Y], "trace *TraceData", "other, trace *TraceData"),
            lock,
        ),
        (
            "use in a closure",
            near().edit(RATE, &[Y], BODY, "\tfunc() { trace.Lock() }()\n"),
            lock,
        ),
        (
            "method value",
            near().edit(RATE, &[Y], BODY, "\tdefer locked(trace.Unlock)\n"),
            &[(RATE, "TraceData.Unlock")],
        ),
        (
            "now a named field",
            near()
                .edit(TYPES, &[X], "struct {\n", "struct {\n\tmu sync.Mutex\n")
                .edit(TYPES, &[X], "\t\"time\"\n", "\t\"sync\"\n\t\"time\"\n"),
            lock,
        ),
        (
            "struct and use in one file",
            Merge::new().append(TYPES, &[Y], "\nfunc hold(t *TraceData) {\n\tt.Lock()\n}\n"),
            &[(TYPES, "TraceData.Lock")],
        ),
        (
            "aliased package",
            far()
                .edit(FAR, &[Y], "\t\"github.com", "\tsp \"github.com")
                .edit(FAR, &[Y], "*samplingpolicy.", "*sp."),
            &[(FAR, "TraceData.Lock")],
        ),
        (
            "use in a test file",
            near().rename(RATE, "pkg/samplingpolicy/rate_test.go"),
            &[("pkg/samplingpolicy/rate_test.go", "TraceData.Lock")],
        ),
        (
            "one finding per file",
            near().add(FAR, ["", "", FAR_ADDED]),
            &[(RATE, "TraceData.Lock"), (FAR, "TraceData.Lock")],
        ),
    ];
    for (name, merge, want) in cases {
        merge.assert_finds(name, want);
    }
}

fn assert_silent(cases: Vec<(&str, Merge)>) {
    for (name, merge) in cases {
        merge.assert_finds(name, &[]);
    }
}

/// The struct may still have the method, or its declaration is unclear.
#[test]
fn silent_when_the_struct_may_have_the_method() {
    let near = Merge::near;
    let own = |method: &str| format!("\nfunc (t *TraceData) {method}() {{}}\n");
    let embed = |v: &[usize], ty: &str| {
        near().edit(
            TYPES,
            v,
            "\tSpanCount   int\n",
            &format!("\tSpanCount   int\n\t{ty}\n"),
        )
    };
    let with_file = |path: &str, v: &[usize], body: &str| {
        let text = format!("package samplingpolicy\n{body}");
        let mut texts = [""; 3];
        for &v in v {
            texts[v] = &text;
        }
        near().add(path, texts)
    };
    const OTHER: &str = "pkg/samplingpolicy/other.go";
    assert_silent(vec![
        ("embeds another type", embed(ALL, "Decision")),
        ("embeds a pointer", embed(ALL, "*Decision")),
        ("embeds a qualified type", embed(ALL, "time.Location")),
        ("another embed instead", embed(&[X], "Decision")),
        ("Y embeds another type", embed(&[Y], "Decision")),
        ("field Lock", embed(ALL, "Lock func()")),
        ("field RLock", embed(ALL, "RLock func()")),
        ("own Lock", near().append(TYPES, ALL, &own("Lock"))),
        ("own Unlock only", near().append(TYPES, ALL, &own("Unlock"))),
        ("X adds Lock", near().append(TYPES, &[X], &own("Lock"))),
        ("own Lock elsewhere", with_file(OTHER, ALL, &own("Lock"))),
        ("X adds it elsewhere", with_file(OTHER, &[X], &own("Lock"))),
        (
            "declared twice",
            with_file(OTHER, ALL, "\ntype TraceData struct{}\n"),
        ),
        (
            "generic struct",
            near().edit(
                TYPES,
                ALL,
                "type TraceData struct",
                "type TraceData[T any] struct",
            ),
        ),
        (
            "alias",
            near().edit(
                TYPES,
                ALL,
                "type TraceData struct",
                "type TraceData = struct",
            ),
        ),
        (
            "sync aliased",
            near()
                .edit(TYPES, &[BASE, Y], "\t\"sync\"", "\tlocks \"sync\"")
                .edit(TYPES, &[BASE, Y], "sync.Mutex", "locks.Mutex"),
        ),
        (
            "another sync package",
            near().edit(TYPES, &[BASE, Y], "\"sync\"", "\"example.com/sync\""),
        ),
        (
            "another type of sync",
            near().edit(TYPES, &[BASE, Y], "sync.Mutex", "sync.WaitGroup"),
        ),
    ]);
}

/// The merge did not lose the lock, or does not use it.
#[test]
fn silent_when_the_merge_is_sound() {
    let near = Merge::near;
    let with_types = |x: &str, y: &str| {
        Merge::new()
            .rename(TYPES, "unused.go")
            .add(TYPES, [TYPES_BASE, x, y])
            .add(RATE, ["", "", RATE_ADDED])
            .without("unused.go")
    };
    let moved = TYPES_BASE
        .replace("\tsync.Mutex\n", "")
        .replace("\tSpanCount   int\n", "\tSpanCount   int\n\tsync.Mutex\n");
    let removed = &Merge::new().file(TYPES).1[X].clone();
    let swapped = TYPES_BASE.replace("sync.Mutex", "sync.RWMutex");
    assert_silent(vec![
        ("kept", with_types(TYPES_BASE, TYPES_BASE)),
        ("moved", with_types(&moved, TYPES_BASE)),
        ("removed by both", with_types(removed, removed)),
        ("now an RWMutex", with_types(&swapped, TYPES_BASE)),
        (
            "X still locks it",
            near().append(TYPES, &[X], "\nfunc hold(t *TraceData) {\n\tt.Lock()\n}\n"),
        ),
        (
            "the merge kept the lock",
            near()
                .resolve(TYPES, "struct {\n", "struct {\n\tsync.Mutex\n")
                .resolve(TYPES, "import (\n", "import (\n\t\"sync\"\n"),
        ),
        ("the merge dropped the use", near().resolve(RATE, BODY, "")),
        ("no use", near().edit(RATE, &[Y], BODY, "")),
        (
            "not a method of a Mutex",
            near()
                .edit(RATE, &[Y], "trace.Lock()", "trace.RLock()")
                .edit(RATE, &[Y], "trace.Unlock()", "trace.RUnlock()"),
        ),
        ("deleted by X", {
            let mut merge = near();
            merge.file(TYPES).1 = [TYPES_BASE, "", TYPES_BASE].map(str::to_string);
            merge
        }),
        ("empty", Merge::new().without(TYPES).add(RATE, [""; 3])),
    ]);
}

impl Merge {
    fn without(mut self, path: &str) -> Self {
        self.files.retain(|f| f.0 != path);
        self
    }
}

/// The variable may not be the struct.
#[test]
fn silent_when_the_variable_is_unclear() {
    let near = Merge::near;
    let before = |code: &str| near().edit(RATE, &[Y], BODY, &format!("{code}{BODY}"));
    let params = |to: &str| near().edit(RATE, &[Y], EVALUATE, to);
    assert_silent(vec![
        ("short variable", before("\ttrace := other()\n")),
        ("var", before("\tvar trace other\n")),
        ("const", before("\tconst trace = 1\n")),
        (
            "range",
            before("\tfor _, trace := range all() {\n\t\ttrace.Lock()\n\t}\n"),
        ),
        (
            "closure parameter",
            before("\teach(func(trace *other) { trace.Lock() })\n"),
        ),
        (
            "variadic closure parameter",
            before("\teach(func(trace ...other) { trace.Lock() })\n"),
        ),
        (
            "type switch",
            before("\tswitch trace := any(id).(type) {\n\tcase other:\n\t\ttrace.Lock()\n\t}\n"),
        ),
        (
            "select",
            before("\tselect {\n\tcase trace := <-ch:\n\t\ttrace.Lock()\n\t}\n"),
        ),
        ("local type", before("\ttype trace struct{ sync.Mutex }\n")),
        ("package variable", params("(id string)")),
        ("variadic", params("(trace ...TraceData)")),
        ("double pointer", params("(trace **TraceData)")),
        ("slice", params("(trace []TraceData)")),
        ("another type", params("(trace *Decision)")),
        (
            "result",
            near().edit(
                RATE,
                &[Y],
                &format!("{EVALUATE} (Decision, error)"),
                "(id string) (trace *TraceData, err error)",
            ),
        ),
        (
            "a field of the variable",
            near().edit(RATE, &[Y], "trace.Lock", "trace.mu.Lock").edit(
                RATE,
                &[Y],
                "trace.Unlock",
                "trace.mu.Unlock",
            ),
        ),
        (
            "generic function",
            near().edit(
                RATE,
                &[Y],
                "(r *rate) Evaluate(",
                "Evaluate[TraceData locker](",
            ),
        ),
        (
            "generic receiver",
            near().edit(RATE, &[Y], "(r *rate)", "(r *rate[TraceData])"),
        ),
        (
            "dot import",
            near().edit(RATE, &[Y], "import \"context\"", "import . \"context\""),
        ),
    ]);
}

/// The struct may be another one.
#[test]
fn silent_when_the_package_is_unclear() {
    let far = Merge::far;
    let path = |to: &str| {
        far().edit(
            FAR,
            &[Y],
            "github.com/open-telemetry/contrib/pkg/samplingpolicy",
            to,
        )
    };
    let other = "package samplingpolicy\n\ntype Other int\n";
    assert_silent(vec![
        (
            "same name in another package",
            Merge::new().add("processor/sampling/rate.go", ["", "", RATE_ADDED]),
        ),
        ("another path", path("example.com/other/samplingpolicy")),
        (
            "only part of an element",
            path("example.com/xpkg/samplingpolicy"),
        ),
        (
            "another alias",
            far().edit(FAR, &[Y], "\t\"github.com", "\tsp \"github.com"),
        ),
        (
            "two directories match",
            path("example.com/a/pkg/samplingpolicy").add("a/pkg/samplingpolicy/x.go", [other; 3]),
        ),
        (
            "a directory of one element",
            far().rename(TYPES, "samplingpolicy/types.go"),
        ),
        (
            "the external test package",
            far().edit(
                TYPES,
                ALL,
                "package samplingpolicy",
                "package samplingpolicy_test",
            ),
        ),
    ]);
}

#[test]
fn silent_when_a_file_is_unclear() {
    let near = Merge::near;
    let head = "package samplingpolicy\n";
    let tagged = |path, v: &[usize], tag: &str| near().edit(path, v, head, &format!("{tag}{head}"));
    assert_silent(vec![
        ("tagged struct", tagged(TYPES, ALL, "//go:build linux\n\n")),
        ("tagged use", tagged(RATE, &[Y], "//go:build linux\n\n")),
        ("old tag", tagged(RATE, &[Y], "// +build linux\n\n")),
        (
            "struct for one system",
            near().rename(TYPES, "pkg/samplingpolicy/types_linux.go"),
        ),
        (
            "use for one system",
            near().rename(RATE, "pkg/samplingpolicy/rate_windows_test.go"),
        ),
        (
            "ignored file",
            near().rename(RATE, "pkg/samplingpolicy/_rate.go"),
        ),
        (
            "syntax error beside the struct",
            near().append(TYPES, ALL, "\nfunc {{{\n").invalid(),
        ),
        (
            "syntax error beside the use",
            near().append(RATE, &[Y], "\nfunc {{{\n").invalid(),
        ),
    ]);
}

/// `check` has no path, so it can't tell the packages apart.
#[test]
fn silent_without_a_path() {
    let merge = Merge::new().append(TYPES, &[Y], "\nfunc hold(t *TraceData) {\n\tt.Lock()\n}\n");
    let [base, x, y] = &merge.files[0].1;
    for (ours, theirs) in [(x, y), (y, x)] {
        let merged = git_merge("no path", base, ours, theirs);
        let found = check(Language::Go, base, ours, theirs, &merged);
        assert!(!found.iter().any(|f| f.message.contains("embedded")));
    }
}

#[test]
fn deep_nesting_does_not_overflow() {
    let depth = 5_000;
    let deep = format!("\t_ = {}1{}\n{BODY}", "(".repeat(depth), ")".repeat(depth));
    Merge::near()
        .edit(RATE, &[Y], BODY, &deep)
        .assert_finds("deep", &[(RATE, "TraceData.Lock")]);
}
