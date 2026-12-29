//! A Python keyword argument one side renames while the other side adds a call
//! that passes it as `B.__init__(self, ..)`, or on a parameter annotated with
//! the class (bead yonk-1lp83.128). Git merges these clean. The other ways to
//! call are in `check_kwargs_python.rs`.
use std::process::Command;
use std::sync::atomic::{AtomicUsize, Ordering};
use yonk_core::checks::{check, check_merge, FileVersions, Finding, FindingKind, MergeSide};
use yonk_core::{parse::parse_entities, Language};

/// Git's line merge of the three texts, which must be clean.
fn git_merge(name: &str, base: &str, ours: &str, theirs: &str) -> String {
    static NEXT: AtomicUsize = AtomicUsize::new(0);
    // Most files change on one side only.
    if ours == base {
        return theirs.to_string();
    }
    if theirs == base {
        return ours.to_string();
    }
    let id = NEXT.fetch_add(1, Ordering::Relaxed);
    let dir = std::env::temp_dir().join(format!("yonk-kwargs-base-{}-{id}", std::process::id()));
    std::fs::create_dir(&dir).unwrap();
    for (file, text) in [("base", base), ("ours", ours), ("theirs", theirs)] {
        std::fs::write(dir.join(file), text).unwrap();
    }
    let output = Command::new("git")
        .current_dir(&dir)
        .args(["merge-file", "-p", "ours", "base", "theirs"])
        .output()
        .unwrap();
    std::fs::remove_dir_all(dir).unwrap();
    assert!(output.status.success(), "{name}: git conflicts: {output:?}");
    String::from_utf8(output.stdout).unwrap()
}

/// A finding as (path, kind, symbol, side).
type Found = (Option<String>, FindingKind, String, Option<MergeSide>);

fn found(findings: &[Finding]) -> Vec<Found> {
    findings
        .iter()
        .map(|f| (f.path.clone(), f.kind, f.symbol.clone(), f.side))
        .collect()
}

fn mismatch(path: Option<&str>, symbol: &str, side: MergeSide) -> Found {
    let path = path.map(str::to_string);
    (path, FindingKind::ArityMismatch, symbol.into(), Some(side))
}

/// The findings for files given as (path, [base, changed, called]): the side
/// that changes the parameters is ours, then theirs.
fn merges(name: &str, files: &[(&str, [&str; 3])]) -> [(MergeSide, Vec<Finding>); 2] {
    let merged: Vec<String> = files
        .iter()
        .map(|(path, [base, changed, called])| git_merge(path, base, changed, called))
        .collect();
    for (src, path) in files
        .iter()
        .zip(&merged)
        .flat_map(|((path, v), m)| v.iter().copied().chain([m.as_str()]).map(move |s| (s, path)))
    {
        let parsed = parse_entities(Language::Python, src);
        assert!(parsed.is_ok(), "{name}: {path}: {parsed:?}\n{src}");
    }
    [MergeSide::Ours, MergeSide::Theirs].map(|side| {
        let versions: Vec<FileVersions> = files
            .iter()
            .zip(&merged)
            .map(|(&(path, [base, changed, called]), merged)| {
                let (ours, theirs) = match side {
                    MergeSide::Ours => (changed, called),
                    MergeSide::Theirs => (called, changed),
                };
                FileVersions {
                    path,
                    base,
                    ours,
                    theirs,
                    merged,
                }
            })
            .collect();
        (side, check_merge(&versions))
    })
}

/// The findings when one side changes `a.py` and the other `u.py`, each as
/// [old, new], beside the unchanged `extra` files.
fn files_of(
    name: &str,
    [a, a_new]: [&str; 2],
    [u, u_new]: [&str; 2],
    extra: &[(&str, &str)],
) -> [(MergeSide, Vec<Finding>); 2] {
    let mut files = vec![("a.py", [a, a_new, a]), ("u.py", [u, u, u_new])];
    files.extend(extra.iter().map(|&(path, text)| (path, [text; 3])));
    merges(name, &files)
}

/// Exactly one finding, for `symbol` in `u.py`.
fn reported(name: &str, symbol: &str, a: [&str; 2], u: [&str; 2]) {
    for (side, findings) in files_of(name, a, u, &[]) {
        assert_eq!(
            found(&findings),
            [mismatch(Some("u.py"), symbol, side)],
            "{name}, {side:?}\n{}\n{}",
            a[1],
            u[1]
        );
    }
}

fn quiet_with(name: &str, a: [&str; 2], u: [&str; 2], extra: &[(&str, &str)]) {
    for (side, findings) in files_of(name, a, u, extra) {
        assert_eq!(findings, [], "{name}, {side:?}\n{}\n{}", a[1], u[1]);
    }
}

fn quiet(name: &str, a: [&str; 2], u: [&str; 2]) {
    quiet_with(name, a, u, &[]);
}

/// No finding for files given as (path, [base, changed, called]).
fn quiet_merge(name: &str, files: &[(&str, [&str; 3])]) {
    for (side, findings) in merges(name, files) {
        assert_eq!(findings, [], "{name}, {side:?}");
    }
}

/// `from` in both versions of the class replaced by `to`.
fn both(a: [&str; 2], from: &str, to: &str) -> [String; 2] {
    a.map(|s| {
        assert!(s.contains(from), "{from:?} is not in\n{s}");
        s.replace(from, to)
    })
}

/// `s` with `from`, which it must have, replaced by `to`.
fn swap(s: &str, from: &str, to: &str) -> String {
    assert!(s.contains(from), "{from:?} is not in\n{s}");
    s.replace(from, to)
}

const U: &str = "U = 0\n";

// `B.__init__(self, ..)`.

const B: [&str; 2] = [
    "class B:\n    def __init__(self, size=1):\n        self.size = size\n",
    "class B:\n    def __init__(self, width=1):\n        self.size = width\n",
];
const SUB: &str = "from a import B\n\n\nclass K(B):\n    def __init__(self):\n        B.__init__(self, size=2)\n\n\nU = K()\n";

// `k.run(..)` on a parameter `k: K`.

const K: [&str; 2] = [
    "class K:\n    def run(self, size=1):\n        return size\n",
    "class K:\n    def run(self, width=1):\n        return width\n",
];
const G: &str = "from a import K\n\n\ndef g(k: K):\n    return k.run(size=2)\n\n\nU = g(K())\n";

#[test]
fn messages_of_the_beads_cases_name_both_changes() {
    for (name, shown, a, u) in [
        ("py-kwargs-base-init", "B", B, SUB),
        ("py-kwargs-method-param", "K.run", K, G),
    ] {
        for (side, findings) in files_of(name, a, [U, u], &[]) {
            let (changed, called) = match side {
                MergeSide::Ours => ("ours", "theirs"),
                MergeSide::Theirs => ("theirs", "ours"),
            };
            assert_eq!(findings.len(), 1, "{name}: {findings:?}");
            assert_eq!(findings[0].path.as_deref(), Some("u.py"), "{name}");
            assert_eq!(findings[0].kind, FindingKind::ArityMismatch, "{name}");
            assert_eq!(
                findings[0].message,
                format!(
                    "{changed} changed the parameters of `{shown}`, but {called} added 1 call with \
                     keyword arguments it no longer accepts (`size`), and the merge kept it"
                )
            );
        }
    }
}

#[test]
fn reports_a_keyword_passed_to_the_constructor_of_the_base() {
    let report = |name: &str, new: &str| reported(name, "B", B, [U, new]);
    report("relative import", &swap(SUB, "from a", "from .a"));
    report("typed self", &swap(SUB, "(self)", "(self: \"K\")"));
    report("self by another name", &swap(&swap(SUB, "(self)", "(me)"), "(self,", "(me,"));
    report("a comment first", &swap(SUB, "(self,", "(  # it\n            self,"));
    report(
        "under an if",
        &swap(SUB, "        B.", "        if U:\n            B."),
    );
    // It names the class, so the order of the bases of `E` is no matter.
    report(
        "several bases further down",
        &format!("{SUB}\n\nclass E(K, C):\n    pass\n"),
    );
    reported("a new file", "B", B, ["", SUB]);
    let removed = "class B:\n    def __init__(self):\n        self.size = 1\n";
    reported("removed", "B", [B[0], removed], [U, SUB]);
    let old = swap(SUB, "(self, size=2)", "(self)");
    reported("an old call gains it", "B", B, [&old, SUB]);
}

#[test]
fn reports_a_keyword_passed_to_a_method_of_a_parameter() {
    let report = |name: &str, new: &str| reported(name, "run", K, [U, new]);
    report("relative import", &swap(G, "from a", "from .a"));
    report("default", &swap(G, "k: K", "k: K = None"));
    report("keyword-only parameter", &swap(G, "k: K", "*, k: K"));
    report("async caller", &swap(G, "def g", "async def g"));
    report(
        "in a method",
        "from a import K\n\n\nclass C:\n    def g(self, k: K):\n        return k.run(size=2)\n",
    );
    report(
        "under an if",
        &swap(G, "    return", "    if U:\n        return"),
    );
    report(
        "a subclass that doesn't override it",
        &format!("{G}\n\nclass E(K):\n    pass\n"),
    );
    let removed = "class K:\n    def run(self):\n        return 1\n";
    reported("removed", "run", [K[0], removed], [U, G]);
    let [old, new] = both(K, "def run", "async def run");
    let awaits = swap(&swap(G, "def g", "async def g"), "k.run", "await k.run");
    reported("async method", "run", [&old, &new], [U, &awaits]);
    let old = swap(G, "size=2", "");
    reported("an old call gains it", "run", K, [&old, G]);
}

#[test]
fn reports_both_in_one_file() {
    for (symbol, [old, new], added) in [
        ("B", B, SUB),
        ("run", K, G),
    ] {
        let pad = "\n\ndef pad():\n    one()\n    two()\n    three()\n";
        let call = added.split_once('\n').unwrap().1;
        let base = format!("{old}{pad}");
        let changed = format!("{new}{pad}");
        let called = format!("{base}{call}");
        for (side, ours, theirs) in [
            (MergeSide::Ours, &changed, &called),
            (MergeSide::Theirs, &called, &changed),
        ] {
            let merged = git_merge(symbol, &base, ours, theirs);
            let findings = check(Language::Python, &base, ours, theirs, &merged);
            assert_eq!(
                found(&findings),
                [mismatch(None, symbol, side)],
                "{side:?}\n{merged}"
            );
        }
    }
}

#[test]
fn calls_made_both_ways_are_one_finding() {
    let u = format!("{SUB}V = B(size=3)\n");
    for (side, findings) in files_of("both ways", B, [U, &u], &[]) {
        assert_eq!(found(&findings), [mismatch(Some("u.py"), "B", side)]);
        let message = &findings[0].message;
        assert!(message.contains("added 2 calls with"), "{message}");
    }
}

#[rustfmt::skip]
#[test]
fn quiet_when_the_constructor_is_unsure() {
    for (name, from, to) in [
        ("**kwargs", "=1)", "=1, **kw)"),
        ("decorated constructor", "    def", "    @wrap\n    def"),
        ("decorated class", "class B", "@wrap\nclass B"),
        ("constructor defined twice", "class B:\n", "class B:\n    def __init__(self):\n        pass\n\n"),
        ("base the merge doesn't show", "class B:", "class B(z.C):"),
        ("imported base", "class B:", "from z import C\n\n\nclass B(C):"),
        ("metaclass", "class B:", "class B(metaclass=M):"),
        ("__new__", "class B:\n", "class B:\n    def __new__(cls, **kw):\n        return object.__new__(cls)\n\n"),
        ("__init_subclass__", "class B:\n", "class B:\n    def __init_subclass__(cls):\n        cls.f = None\n\n"),
    ] {
        let [old, new] = both(B, from, to);
        quiet(name, [&old, &new], [U, SUB]);
    }
    let after = |more: &str| B.map(|s| format!("{s}{more}"));
    for (name, more) in [
        ("class defined twice", "\n\nclass B:\n    pass\n"),
        ("rebound at home", "\n\nB = wrap(B)\n"),
        ("replaced at home", "\n\nB.__init__ = f\n"),
    ] {
        let [old, new] = after(more);
        quiet(name, [&old, &new], [U, SUB]);
    }
    let kwargs = swap(B[1], "=1)", "=1, **kw)");
    quiet("**kwargs added", [B[0], &kwargs], [U, SUB]);
    for (name, text) in [
        ("replaced from another file", "import a\n\na.B.__init__ = f\n"),
        ("setattr in another file", "import a\n\nsetattr(a.B, \"__init__\", f)\n"),
    ] {
        quiet_with(name, B, [U, SUB], &[("e.py", text)]);
    }
}

#[rustfmt::skip]
#[test]
fn quiet_when_the_call_of_the_base_is_unsure() {
    let call = "B.__init__(self, size=2)";
    for (name, from, to) in [
        // The calling class.
        ("two bases", "K(B)", "K(B, C)"),
        ("another base", "K(B)", "K(C)"),
        ("no base", "K(B)", "K"),
        ("metaclass", "K(B)", "K(B, metaclass=M)"),
        ("decorated class", "class K", "@wrap\nclass K"),
        ("decorated __init__", "    def", "    @wrap\n    def"),
        ("two __init__", "    def", "    def __init__(self, a):\n        pass\n\n    def"),
        ("__new__", "    def", "    def __new__(cls):\n        return make()\n\n    def"),
        ("wrapped __init__", "\n\n\nU", "\n\n    __init__ = wrap(__init__)\n\n\nU"),
        ("defined twice", "U = K()", "class K:\n    pass"),
        ("another method", "def __init__", "def reset"),
        ("a function", "class K(B):\n    def __init__(self):\n        B.", "def f(self):\n    B."),
        ("conditional class", "class K(B):\n    def __init__(self):\n        B", "if x:\n    class K(B):\n        def __init__(self):\n            B"),
        // The name.
        ("another module", "from a", "from z"),
        ("import alias", "import B", "import C as B"),
        ("star import", "import B", "import *"),
        ("rebound", "import B\n", "import B\n\nB = wrap(B)\n"),
        ("replaced", "import B\n", "import B\n\nB.__init__ = f\n"),
        ("passed on", "import B\n", "import B\n\nf = B.__init__\n"),
        ("setattr", "U = K()", "setattr(K, n, f)"),
        // The instance.
        ("not self", "(self, size", "(other, size"),
        ("an expression", "(self, size", "(self.x, size"),
        ("no instance", "(self, size", "(size"),
        ("self rebound", call, "self = make()\n        B.__init__(self, size=2)"),
        ("self from *args", "(self):", "(*self):"),
        // The call.
        ("*args", "size=2", "*xs, size=2"),
        ("**kwargs", "size=2", "size=2, **kw"),
        ("try", call, "try:\n            B.__init__(self, size=2)\n        except Exception:\n            pass"),
        ("with", call, "with suppress(E):\n            B.__init__(self, size=2)"),
        ("lambda", call, "self.f = lambda: B.__init__(self, size=2)"),
        ("comprehension", call, "[B.__init__(self, size=2) for _ in xs]"),
        ("nested def", call, "def f():\n            B.__init__(self, size=2)"),
        ("nested __init__", call, "def __init__(self):\n            B.__init__(self, size=2)"),
        ("an attribute", call, "x.B.__init__(self, size=2)"),
    ] {
        quiet(name, B, [U, &swap(SUB, from, to)]);
    }
}

#[rustfmt::skip]
#[test]
fn quiet_when_the_method_is_unsure() {
    for (name, from, to) in [
        ("**kwargs", "=1)", "=1, **kw)"),
        ("unknown decorator", "    def", "    @wrap\n    def"),
        ("staticmethod", "    def run(self, ", "    @staticmethod\n    def run("),
        ("classmethod", "    def run(self, ", "    @classmethod\n    def run(cls, "),
        ("decorated class", "class K", "@wrap\nclass K"),
        ("defined twice", "class K:\n", "class K:\n    def run(self):\n        pass\n\n"),
        ("base the merge doesn't show", "class K:", "class K(z.C):"),
        ("imported base", "class K:", "from z import C\n\n\nclass K(C):"),
        ("metaclass", "class K:", "class K(metaclass=M):"),
        ("__getattribute__", "class K:\n", "class K:\n    def __getattribute__(self, n):\n        return f\n\n"),
        ("set on the instance", "class K:\n", "class K:\n    def __init__(self):\n        self.run = f\n\n"),
    ] {
        let [old, new] = both(K, from, to);
        quiet(name, [&old, &new], [U, G]);
    }
    for (name, more) in [
        ("class defined twice", "\n\nclass K:\n    pass\n"),
        ("rebound at home", "\n\nK = wrap(K)\n"),
        ("replaced at home", "\n\nK.run = f\n"),
        ("overridden at home", "\n\nclass E(K):\n    def run(self, size=1):\n        pass\n"),
    ] {
        let [old, new] = K.map(|s| format!("{s}{more}"));
        quiet(name, [&old, &new], [U, G]);
    }
    for (name, text) in [
        ("overridden in another file", "from a import K\n\n\nclass E(K):\n    def run(self, size=1):\n        pass\n"),
        ("replaced from another file", "import a\n\na.K.run = f\n"),
        ("setattr in another file", "import a\n\nsetattr(a.K, 'run', f)\n"),
    ] {
        quiet_with(name, K, [U, G], &[("e.py", text)]);
    }
    let own = format!("{G}\n\nclass E(K):\n    def run(self, size=1):\n        pass\n");
    quiet("overridden beside the call", K, [U, &own]);
}

#[rustfmt::skip]
#[test]
fn quiet_when_the_parameter_is_unsure() {
    let body = "    return k.run(size=2)";
    for (name, from, to) in [
        // The annotation.
        ("none", "k: K", "k"),
        ("a union", "k: K", "k: K | None"),
        ("Optional", "k: K", "k: Optional[K]"),
        ("a list", "k: K", "k: list[K]"),
        ("a string", "k: K", "k: \"K\""),
        ("a module's class", "k: K", "k: z.K"),
        ("another class", "k: K", "k: C"),
        ("*args", "k: K", "*k: K"),
        ("**kwargs", "k: K", "**k: K"),
        ("another parameter", "k: K", "j: K, k"),
        // The name of the class.
        ("another module", "from a", "from z"),
        ("import alias", "import K", "import J as K"),
        ("star import", "import K", "import *"),
        ("rebound class", "import K\n", "import K\n\nK = wrap(K)\n"),
        ("type parameter", "def g(", "def g[K]("),
        ("replaced", "import K\n", "import K\n\nK.run = f\n"),
        ("setattr", "U = g", "setattr(K, n, f)\nU = g"),
        ("patch", "U = g", "patch(K, n)\nU = g"),
        // The parameter is bound again.
        ("assignment", body, "    k = make(k)\n    return k.run(size=2)"),
        ("tuple assignment", body, "    k, j = make()\n    return k.run(size=2)"),
        ("augmented assignment", body, "    k += 1\n    return k.run(size=2)"),
        ("annotated assignment", body, "    k: C = make()\n    return k.run(size=2)"),
        ("for", body, "    for k in ks:\n        k.run(size=2)"),
        ("with", body, "    with make() as k:\n        pass\n    return k.run(size=2)"),
        ("walrus", body, "    if (k := make()):\n        return k.run(size=2)"),
        ("del", body, "    del k\n    return k.run(size=2)"),
        ("except", body, "    try:\n        f()\n    except E as k:\n        pass\n    return k.run(size=2)"),
        ("import", body, "    import k\n    return k.run(size=2)"),
        ("nested def of the name", body, "    def k():\n        pass\n    return k.run(size=2)"),
        ("nonlocal", body, "    def f():\n        nonlocal k\n        k = make()\n    f()\n    return k.run(size=2)"),
        ("case k", body, "    match xs:\n        case k:\n            return k.run(size=2)"),
        ("case [k]", body, "    match xs:\n        case [k, 1]:\n            return k.run(size=2)"),
        ("case [*k]", body, "    match xs:\n        case [1, *k]:\n            return k.run(size=2)"),
        ("case {**k}", body, "    match xs:\n        case {\"a\": 1, **k}:\n            return k.run(size=2)"),
        ("case as k", body, "    match xs:\n        case [1, 2] as k:\n            return k.run(size=2)"),
        ("case C(x=k)", body, "    match xs:\n        case C(x=k):\n            return k.run(size=2)"),
        // The call.
        ("isinstance", body, "    if isinstance(k, E):\n        return k.run(size=2)"),
        ("splat", "size=2", "*xs, size=2"),
        ("double splat", "size=2", "size=2, **kw"),
        ("try", body, "    try:\n        k.run(size=2)\n    except Exception:\n        pass"),
        ("with around it", body, "    with suppress(E):\n        k.run(size=2)"),
        ("nested def", body, "    def f(k):\n        return k.run(size=2)\n    return f"),
        ("lambda", body, "    return lambda k: k.run(size=2)"),
        ("comprehension", body, "    return [k.run(size=2) for k in ks]"),
        ("an attribute of it", "k.run(", "k.x.run("),
        ("another object", "k.run(", "j.run("),
        // The function.
        ("decorated", "def g", "@wrap\ndef g"),
        ("defined twice", "U = g(K())", "def g(k):\n    pass"),
        ("conditional", "def g(k: K):\n    return", "if x:\n    def g(k: K):\n        return"),
        ("in a function", "def g(k: K):\n    return", "def h():\n    def g(k: K):\n        return"),
    ] {
        quiet(name, K, [U, &swap(G, from, to)]);
    }
}

#[test]
fn quiet_when_the_merge_did_not_break_the_call() {
    for (name, [old, new], u) in [("base", B, SUB), ("parameter", K, G)] {
        let third = swap(new, "width", "depth");
        let more = format!("{u}V = 1\n");
        let quiet = |what: &str, a: [&str; 3], callers: [&str; 3]| {
            quiet_merge(&format!("{name}: {what}"), &[("a.py", a), ("u.py", callers)]);
        };
        quiet("one side only", [old, new, old], [U, u, U]);
        quiet("both rename", [old, new, new], [U, U, u]);
        quiet("broken in base", [new, &third, new], [u, u, &more]);
        quiet("the changing side left it", [old, new, old], [u, u, &more]);
        quiet("the calling side renames too", [old, old, new], [U, U, u]);
        let fits = swap(u, "size=2", "");
        quiet("a call that fits", [old, new, old], [U, U, &fits]);
        // Another call in the file was left broken.
        let second = format!("{u}W = z.{}(size=4)\n", if name == "base" { "__init__" } else { "run" });
        let first = swap(&second, "size=2", "");
        quiet("a call left on another object", [old, new, old], [&first, &first, &second]);
    }
}

/// The call was there, and broken by the changing side, in a form that is not
/// read; the other side only makes it readable.
#[test]
fn quiet_when_the_other_side_only_rewrites_the_call() {
    for before in [
        "with lock:\n            super().__init__(size=2)",
        "super().__init__(size=2)",
        "super(K, self).__init__(size=2)",
        "try:\n            B.__init__(self, size=2)\n        finally:\n            pass",
    ] {
        let old = swap(SUB, "B.__init__(self, size=2)", before);
        quiet(before, B, [&old, SUB]);
    }
    for (from, to) in [
        ("k: K", "k"),
        ("k: K", "k: \"K\""),
        ("    return k.run", "    with lock:\n        return k.run"),
        ("k.run(size=2)", "k.run(size=2, **{})"),
    ] {
        quiet(to, K, [&swap(G, from, to), G]);
    }
}
