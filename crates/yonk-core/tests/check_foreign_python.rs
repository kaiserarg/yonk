//! One side deletes a top-level Python definition, the other adds an
//! identifier with its name: an attribute, a keyword argument or a name the
//! file binds itself is no use of it, everything that may be is (bead
//! yonk-1lp83.37). Every case runs in both side orders.
use std::path::Path;
use yonk_core::checks::{check_merge, FileVersions, Finding, FindingKind, MergeSide};
use yonk_core::{parse::parse_entities, Language};

const DEF: &str = "def slug():\n    return 1\n\n\ndef other():\n    return 2\n";
const BARE_DEF: &str = "def other():\n    return 2\n";
const KEEP: &str = "KEEP = 1\n";

/// A file of the merge: its path, and its text in base, on the side that
/// deletes, and on the side that adds.
type File<'a> = (&'a str, &'a str, &'a str, &'a str);

/// The findings of a merge in which every file was changed by one side only.
fn findings(files: &[File], remover: MergeSide) -> Vec<Finding> {
    let versions: Vec<FileVersions> = files
        .iter()
        .map(|&(path, base, removing, adding)| {
            let (ours, theirs) = match remover {
                MergeSide::Ours => (removing, adding),
                MergeSide::Theirs => (adding, removing),
            };
            let merged = if removing == base { adding } else { removing };
            assert!(removing == base || adding == base, "{path}");
            let lang = Language::from_path(Path::new(path)).unwrap();
            for text in [base, removing, adding] {
                let parsed = parse_entities(lang, text);
                assert!(parsed.is_ok(), "{path}: {parsed:?}\n{text}");
            }
            FileVersions {
                path,
                base,
                ours,
                theirs,
                merged,
            }
        })
        .collect();
    let mut found = check_merge(&versions);
    found.retain(|f| f.kind != FindingKind::BothEdited);
    found
}

/// The merge has a broken reference to `symbol` in each of `paths`, blamed on
/// the deleting side, and nothing else.
#[track_caller]
fn assert_broken(files: &[File], symbol: &str, paths: &[&str]) {
    for side in [MergeSide::Ours, MergeSide::Theirs] {
        let found = findings(files, side);
        let got: Vec<_> = found
            .iter()
            .map(|f| (f.kind, f.path.as_deref(), f.symbol.as_str(), f.side))
            .collect();
        let want: Vec<_> = paths
            .iter()
            .map(|p| (FindingKind::BrokenReference, Some(*p), symbol, Some(side)))
            .collect();
        assert_eq!(got, want, "deleted by {side:?}\n{files:#?}\n{found:#?}");
    }
}

/// `code` added to `use.py`, while `slug` is deleted from `defs.py`.
#[track_caller]
fn assert_added(def: &str, bare_def: &str, code: &str, reported: bool) {
    let adding = format!("{KEEP}{code}\n");
    let files = [
        ("defs.py", def, bare_def, def),
        ("use.py", KEEP, KEEP, adding.as_str()),
    ];
    let paths: &[&str] = if reported { &["use.py"] } else { &[] };
    assert_broken(&files, "slug", paths);
}

#[track_caller]
fn assert_foreign(code: &str) {
    assert_added(DEF, BARE_DEF, code, false);
}

#[track_caller]
fn assert_use(code: &str) {
    assert_added(DEF, BARE_DEF, code, true);
}

#[test]
fn the_false_alarms_of_the_bead_are_gone() {
    let cases = [
        "def g(x):\n    return x(slug=1)",
        "D = {\"a\": 1}\n\ndef h(a):\n    return a.slug",
        "def p(slug):\n    return slug + 1",
    ];
    for code in cases {
        assert_foreign(code);
    }
    assert_foreign(&cases.join("\n\n"));
}

#[test]
fn attributes_and_keywords_are_no_use() {
    for code in [
        "def f(a):\n    a.slug = 1",
        "def f(a):\n    return a.b[0].slug.c",
        "def f(a):\n    return (a or a.b).slug",
        "def f(g):\n    return g().slug",
        "class C:\n    def f(self):\n        return self.slug",
        "from models import Post\n\ndef f(a):\n    return Post.objects.get(id=a).slug",
        "from models import Post\n\ndef f():\n    p = Post(slug=1)\n    return p.slug",
        "from errors import E\n\ndef f(g):\n    try:\n        g()\n    except E as e:\n        return e.slug",
        "def f(a):\n    x = a.b + 1\n    return x.slug",
        "class C(dict, slug=1):\n    pass",
    ] {
        assert_foreign(code);
    }
}

#[test]
fn names_the_file_binds_are_no_use() {
    for code in [
        "def f(slug=1):\n    return slug",
        "def f(slug: int):\n    return slug",
        "def f(slug: int = 1):\n    return slug",
        "def f(*slug):\n    return slug",
        "def f(**slug):\n    return slug",
        "def f(*slug: int, **k: int):\n    return slug",
        "def f(slug):  # why\n    # more\n    return slug",
        "async def f(slug): return slug",
        "F = lambda slug: slug",
        "F = lambda a, *slug: slug",
        "def f(a):\n    slug = a\n    return slug",
        "def f(a):\n    b = slug = a\n    return slug",
        "def f(a):\n    slug: int = a\n    return slug",
        "def f(a):\n    b, (slug, *c) = a\n    return slug",
        "def f(a):\n    [b, *slug] = a\n    return slug",
        "def f(a):\n    for b, slug in a:\n        a(slug)",
        "def f(a):\n    with a() as slug:\n        a(slug)",
        "def f(a):\n    with a() as (b, slug):\n        a(slug)",
        "def f(a):\n    try:\n        a()\n    except ValueError as slug:\n        a(slug)",
        "def f(a):\n    if (slug := a()):\n        return slug",
        "def f(a):\n    return [slug := b for b in a] + [slug]",
        "def f():\n    def slug():\n        return slug\n    return slug",
        "def f():\n    class slug:\n        pass\n    return slug",
        "def f(slug):\n    def g():\n        return [slug for _ in slug]\n    return g",
        "def f(slug):\n    class C:\n        def g(self):\n            return slug\n    return C",
        "def f(slug):\n    slug += 1\n    del slug",
        "def f(slug):\n    return f\"{slug}\"",
        "def f(a):\n    return [slug for slug in a if slug]",
        "def f(a):\n    return {slug: 1 for slug in a}",
        "def f(a):\n    return {slug for slug in a}",
        "def f(a):\n    return a(slug for b, slug in a)",
        "from m import x as slug\n\nK = [slug()]",
        "import m as slug\n\nK = [slug]",
        "def f():\n    from m import x as slug\n    return slug",
    ] {
        assert_foreign(code);
    }
}

#[test]
fn uses_of_the_definition_are_reported() {
    for code in [
        "from defs import slug",
        "from defs import slug as s",
        "from defs import slug as slug",
        "def f():\n    from defs import slug\n    return slug()",
        "def f(slug):\n    from defs import slug\n    return slug()",
        "K = [slug()]",
        "def f():\n    return slug()",
        "def f(x):\n    return x(slug=slug)",
        "def f(a=slug):\n    return a",
        "def f(slug=slug):\n    return slug",
        "def f(a: slug):\n    return a",
        "def f(a) -> slug:\n    return a",
        "F = lambda a=slug: a",
        "@slug\ndef f():\n    pass",
        "class C(slug):\n    pass",
        "def f(slug):\n    return slug\n\nK = [slug()]",
        "def f(slug):\n    return slug\n\ndef g():\n    return slug()",
        "def f():\n    global slug\n    return slug()",
        "from defs import *\n\ndef f():\n    return slug()",
        "from defs import *\n\nfor slug in [slug()]:\n    pass",
        "def f():\n    class C:\n        slug = slug\n    return C",
        "def f():\n    class C:\n        slug = 1\n        def g(self):\n            return slug()\n    return C",
        "def f(a):\n    return [slug for b in a]",
        "def f():\n    return [slug for slug in slug()]",
        "def f(a):\n    slug.b = a",
        "def f(a):\n    a[slug] = 1",
        "def f(a):\n    match a:\n        case slug():\n            pass",
        "def f(a):\n    [slug for slug in a]\n    return slug()",
    ] {
        assert_use(code);
    }
}

#[test]
fn attributes_of_a_module_are_reported() {
    for code in [
        "import defs\n\nK = [defs.slug()]",
        "import defs\n\ndef f():\n    return defs.slug()",
        "import defs as d\n\nK = [d.slug()]",
        "import pkg.defs\n\nK = [pkg.defs.slug()]",
        "from pkg import defs\n\nK = [defs.slug()]",
        "from pkg import *\n\nK = [defs.slug()]",
        "from pkg import *\n\nd = defs\nK = [d.slug()]",
        "def f():\n    import defs\n    return defs.slug()",
        "import defs\n\nd = defs\nK = [d.slug()]",
        "import defs\n\ne = (d := defs)\nK = [e.slug()]",
        "import defs\n\ndef f(d=defs):\n    return d.slug()",
        "import defs\n\ndef f():\n    for d in (defs, None):\n        d.slug()",
        "import defs\n\ndef f():\n    return [d.slug() for d in [defs]]",
        "import defs\n\nM = {\"a\": defs}\nK = [M[\"a\"].slug()]",
        "import defs\n\nM = {}\nM[\"a\"] = defs\nK = [d.slug() for k, d in M.items()]",
        "import defs\n\nclass C:\n    def __init__(self):\n        self.m = defs\n\n    def f(self):\n        return self.m.slug()",
        "import defs\n\ndef f(a):\n    return (defs if a else None).slug()",
        "import defs\n\ndef f(reload):\n    return reload(defs).slug()",
        "import importlib\n\nK = [importlib.import_module(\"defs\").slug()]",
        "from importlib import import_module\n\nd = import_module(\"defs\")\nK = [d.slug()]",
        "K = [__import__(\"defs\").slug()]",
        "import sys\n\nK = [sys.modules[\"defs\"].slug()]",
        "import defs\nfrom unittest.mock import patch\n\ndef f():\n    with patch.multiple(defs, slug=1):\n        pass",
    ] {
        assert_use(code);
    }
}

#[test]
fn a_parameter_may_ask_for_a_deleted_fixture() {
    let def = "import pytest\n\n\n@pytest.fixture\ndef slug():\n    return 1\n\n\ndef other():\n    return 2\n";
    let bare = "import pytest\n\n\ndef other():\n    return 2\n";
    assert_added(def, bare, "def test_x(slug):\n    assert slug", true);
    assert_added(def, bare, "def test_x(slug):\n    pass", true);
    assert_added(def, bare, "F = lambda slug: slug", false);
    assert_added(def, bare, "def f(a):\n    return a.slug", false);
}

#[test]
fn a_name_that_was_also_a_member_is_not_filtered() {
    let class = "class C:\n    def slug(self):\n        pass\n\n    def other(self):\n        pass\n";
    let bare_class = "class C:\n    def other(self):\n        pass\n";
    let adding = format!("{KEEP}def f(c):\n    return c.slug()\n");
    let files = [
        ("defs.py", DEF, BARE_DEF, DEF),
        ("c.py", class, bare_class, class),
        ("use.py", KEEP, KEEP, adding.as_str()),
    ];
    assert_broken(&files, "slug", &["use.py"]);
}

#[test]
fn only_the_real_uses_are_counted() {
    let adding = format!("{KEEP}def f(x):\n    return x(slug=slug)\n");
    let files = [
        ("defs.py", DEF, BARE_DEF, DEF),
        ("use.py", KEEP, KEEP, adding.as_str()),
    ];
    for side in [MergeSide::Ours, MergeSide::Theirs] {
        let found = findings(&files, side);
        assert_eq!(found.len(), 1, "{found:?}");
        assert!(found[0].message.contains("added 1 use of it"), "{found:?}");
    }
}

/// A foreign use only the deleting side has must not make up for a real one.
#[test]
fn a_foreign_use_of_the_deleting_side_hides_nothing() {
    let base = "def a(x):\n    return 1\n\n\ndef b():\n    return 2\n\n\ndef c():\n    return 3\n";
    let removing = base.replace("return 1", "return x.slug");
    let adding = base.replace("return 3", "return slug()");
    let merged = removing.replace("return 3", "return slug()");
    for side in [MergeSide::Ours, MergeSide::Theirs] {
        let version = |path, base, removing, adding, merged| {
            let (ours, theirs) = match side {
                MergeSide::Ours => (removing, adding),
                MergeSide::Theirs => (adding, removing),
            };
            FileVersions {
                path,
                base,
                ours,
                theirs,
                merged,
            }
        };
        let found = check_merge(&[
            version("defs.py", DEF, BARE_DEF, DEF, BARE_DEF),
            version("use.py", base, &removing, &adding, &merged),
        ]);
        assert_eq!(found.len(), 1, "{found:?}");
        assert_eq!(found[0].path.as_deref(), Some("use.py"));
        assert_eq!((found[0].symbol.as_str(), found[0].side), ("slug", Some(side)));
    }
}

/// Merges whose texts may not even parse: nothing here may panic, or take long.
#[test]
fn hostile_texts_do_not_panic() {
    let n = 3000;
    for code in [
        format!("k = {}slug{}", "(".repeat(n), ")".repeat(n)),
        format!("k = {}slug{}", "[".repeat(n), "]".repeat(n)),
        format!("{}slug{} = a", "(".repeat(n), ",)".repeat(n)),
        format!("k = {}slug", "lambda slug: ".repeat(n)),
        format!("k = {}slug{}", "[".repeat(n), " for slug in slug]".repeat(n)),
        format!("k = a{}", ".slug".repeat(n)),
        format!("k = a{}", ".slug(slug=1)".repeat(n)),
        format!("k = {}1{}", "f(slug=".repeat(n), ")".repeat(n)),
        "def f(slug".to_string(),
        "def (slug): slug = ; class slug".to_string(),
        "import slug as; from import slug; from . import (slug as".to_string(),
        "é = f(slug='ü')  # 日本 slug\nf(é.slug, 日本.slug)\n".to_string(),
        "slug".to_string(),
    ] {
        check_merge(&[
            FileVersions {
                path: "defs.py",
                base: DEF,
                ours: BARE_DEF,
                theirs: DEF,
                merged: BARE_DEF,
            },
            FileVersions {
                path: "use.py",
                base: "",
                ours: "",
                theirs: &code,
                merged: &code,
            },
        ]);
    }
}
