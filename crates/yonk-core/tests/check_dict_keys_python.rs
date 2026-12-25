//! A Python read of a key that the other side removed from a module-level dict
//! (bead yonk-mzdqv). Git merges these clean.
use yonk_core::checks::{check_merge, FileVersions, Finding, FindingKind, MergeSide};
use yonk_core::line::{merge_lines, Labels};

/// One file: its path, and its text in base, on the side that removes the key,
/// and on the side that adds the read.
type File<'a> = (&'a str, &'a str, &'a str, &'a str);

const CFG: &str = "CFG = {\n    \"host\": 1,\n    \"port\": 2,\n}\n";
const REMOVED: &str = "CFG = {\n    \"host\": 1,\n}\n";
const READ: &str = "from a import CFG\n\nX = CFG[\"port\"]\n";
const HOME: File = ("a.py", CFG, REMOVED, CFG);

/// A file that only the reading side has.
fn new<'a>(path: &'a str, text: &'a str) -> File<'a> {
    (path, "", "", text)
}

/// A file neither side changes.
fn same<'a>(path: &'a str, text: &'a str) -> File<'a> {
    (path, text, text, text)
}

/// Every finding but `BothEdited`, a review note that fails nothing, for files
/// each given as base, ours, theirs and merged.
fn check_texts(files: &[(&str, [&str; 4])]) -> Vec<Finding> {
    let versions: Vec<FileVersions> = files
        .iter()
        .map(|&(path, [base, ours, theirs, merged])| FileVersions {
            path,
            base,
            ours,
            theirs,
            merged,
        })
        .collect();
    let mut found = check_merge(&versions);
    found.retain(|f| f.kind != FindingKind::BothEdited);
    found
}

/// The findings on the merge in both side orders, each with the removing side.
fn findings(name: &str, files: &[File]) -> Vec<(MergeSide, Vec<Finding>)> {
    [MergeSide::Ours, MergeSide::Theirs]
        .into_iter()
        .map(|remover| {
            let sides: Vec<_> = files
                .iter()
                .map(|&(path, base, removed, read)| {
                    let (ours, theirs) = match remover {
                        MergeSide::Ours => (removed, read),
                        MergeSide::Theirs => (read, removed),
                    };
                    let merged = merge_lines(base, ours, theirs, &Labels::default());
                    assert!(merged.is_clean(), "{name}: {path}\n{}", merged.text);
                    (path, [base, ours, theirs], merged.text)
                })
                .collect();
            let texts: Vec<(&str, [&str; 4])> = sides
                .iter()
                .map(|(path, [base, ours, theirs], merged)| {
                    (*path, [*base, *ours, *theirs, merged.as_str()])
                })
                .collect();
            (remover, check_texts(&texts))
        })
        .collect()
}

/// One finding, in the file `path`.
fn assert_finds(name: &str, files: &[File], path: &str) {
    for (remover, found) in findings(name, files) {
        let (x, y) = match remover {
            MergeSide::Ours => ("ours", "theirs"),
            MergeSide::Theirs => ("theirs", "ours"),
        };
        let want = Finding {
            path: Some(path.to_string()),
            kind: FindingKind::BrokenReference,
            symbol: "port".to_string(),
            side: Some(remover),
            message: format!(
                "{x} removed `\"port\"` from `CFG`, but {y} added `CFG[\"port\"]`."
            ),
        };
        assert_eq!(found, [want], "{name}, removed by {remover:?}");
    }
}

fn assert_silent(name: &str, files: &[File]) {
    for (remover, found) in findings(name, files) {
        assert_eq!(found, [], "{name}, removed by {remover:?}");
    }
}

/// Run `assert` on the merge with `code` after the dict in the home, in a third
/// file that imports the dict, and after the import in the reader.
fn with_code_anywhere(code: &str, assert: impl Fn(&str, &[File])) {
    let [base, removed] = [CFG, REMOVED].map(|t| format!("{t}\n{code}"));
    let home = ("a.py", base.as_str(), removed.as_str(), base.as_str());
    assert(&format!("home: {code}"), &[home, new("b.py", READ)]);
    let third = format!("from a import CFG\n\n{code}");
    assert(
        &format!("third file: {code}"),
        &[HOME, new("b.py", READ), same("c.py", &third)],
    );
    let reader = format!("from a import CFG\n\n{code}\nX = CFG[\"port\"]\n");
    assert(&format!("reader: {code}"), &[HOME, new("b.py", &reader)]);
}

#[test]
fn reports_beside_code_that_only_reads_the_dict() {
    for code in [
        "Y = CFG[\"host\"]\n",
        "Y = len(CFG)\n",
        "for k, v in CFG.items():\n    print(k, v)\n",
    ] {
        with_code_anywhere(code, |name, files| assert_finds(name, files, "b.py"));
    }
}

#[test]
fn reports_the_beads_case() {
    assert_finds("bead", &[HOME, new("b.py", READ)], "b.py");
}

#[test]
fn reports_other_forms_of_the_read() {
    for text in [
        "from a import CFG\n\nX = CFG['port']\n",
        "from a import CFG\n\n\ndef f():\n    return g(CFG[\"port\"] + 1)\n",
        "from a import CFG\n\nX = f\"{CFG['port']}\"\n",
        "from a import CFG\n\nCFG[\"port\"][\"x\"] = 1\n",
        "from a import CFG\n\nX, Y = CFG[\"port\"], len(CFG)\n",
        "from a import CFG\n\nX = CFG[\"port\"]\nfor k in CFG:\n    print(k, CFG[k])\n",
        "from a import CFG\n\nX = CFG[\"port\"]\nY = [v for v in CFG.values()]\n",
        "from a import CFG\n\nX = CFG[\"port\"]\nY = CFG.get(\"host\")\n",
        "from a import CFG\n\n__all__ = [\"CFG\"]\nX = CFG[\"port\"]\n",
    ] {
        assert_finds(text, &[HOME, new("b.py", text)], "b.py");
    }

    let before = "from a import CFG\n\nX = CFG[\"host\"]\n";
    let after = format!("{before}Y = CFG[\"port\"]\n");
    let files = [HOME, ("b.py", before, before, after.as_str())];
    assert_finds("a file that has the import", &files, "b.py");

    let relative = "from .a import CFG\n\nX = CFG[\"port\"]\n";
    let files = [("p/a.py", CFG, REMOVED, CFG), new("p/b.py", relative)];
    assert_finds("relative import", &files, "p/b.py");

    let dotted = "from p.a import CFG\n\nX = CFG[\"port\"]\n";
    let files = [("p/a.py", CFG, REMOVED, CFG), new("q/b.py", dotted)];
    assert_finds("dotted import", &files, "q/b.py");
}

#[test]
fn reports_other_forms_of_the_dict() {
    for (name, base, removed) in [
        (
            "annotated",
            "CFG: dict[str, int] = {\n    \"host\": 1,\n    \"port\": 2,\n}\n",
            "CFG: dict[str, int] = {\n    \"host\": 1,\n}\n",
        ),
        (
            "an apostrophe in a comment",
            "CFG = {\n    # it's here\n    'host': 1,  # don't\n    'port': 2,\n}\n",
            "CFG = {\n    # it's here\n    'host': 1,  # don't\n}\n",
        ),
        (
            "still a value",
            "CFG = {\n    \"host\": \"port\",\n    \"port\": 2,\n}\n",
            "CFG = {\n    \"host\": \"port\",\n}\n",
        ),
        (
            "commented out",
            CFG,
            "CFG = {\n    \"host\": 1,\n    # \"port\": 2,\n}\n",
        ),
        (
            "other literals as keys",
            "CFG = {\n    1: 1,\n    None: 1,\n    \"port\": 2,\n}\n",
            "CFG = {\n    1: 1,\n    None: 1,\n}\n",
        ),
    ] {
        assert_finds(name, &[("a.py", base, removed, base), new("b.py", READ)], "b.py");
    }
}

#[test]
fn reports_a_read_in_the_same_file() {
    let tail = "\n\ndef pad():\n    one()\n    two()\n";
    let base = format!("{CFG}{tail}");
    let removed = format!("{REMOVED}{tail}");
    let read = format!("{base}\n\ndef f():\n    return CFG[\"port\"]\n");
    assert_finds("home", &[("a.py", &base, &removed, &read)], "a.py");
}

#[test]
fn an_unrelated_name_does_not_hide_the_read() {
    for text in [
        "CFG = {}\nCFG[\"x\"] = 1\n",
        "def f(CFG):\n    return CFG[\"port\"]\n",
        "# CFG is in a.py\n",
    ] {
        let files = [HOME, new("b.py", READ), same("c.py", text)];
        assert_finds(text, &files, "b.py");
    }
}

#[test]
fn silent_on_get() {
    for text in [
        "from a import CFG\n\nX = CFG.get(\"port\")\n",
        "from a import CFG\n\nX = CFG.get(\"port\", 1)\n",
        "from a import CFG\n\nX = CFG.get(\"port\") and CFG[\"port\"]\n",
        "from a import CFG\n\nX = CFG.get(k) and CFG[\"port\"]\n",
    ] {
        assert_silent(text, &[HOME, new("b.py", text)]);
    }
}

#[test]
fn silent_on_a_membership_test() {
    for text in [
        "from a import CFG\n\nX = \"port\" in CFG\n",
        "from a import CFG\n\nif \"port\" in CFG:\n    X = CFG[\"port\"]\n",
        "from a import CFG\n\nX = 1 if \"port\" not in CFG else CFG[\"port\"]\n",
        "from a import CFG\n\nif \"port\" in CFG.keys():\n    X = CFG[\"port\"]\n",
        "import a\nfrom a import CFG\n\nif \"port\" in a.CFG:\n    X = CFG[\"port\"]\n",
    ] {
        assert_silent(text, &[HOME, new("b.py", text)]);
    }
}

#[test]
fn silent_when_the_dict_is_updated() {
    for code in [
        "CFG[\"port\"] = 1\n",
        "CFG[k] = 1\n",
        "CFG[\"n\"], y = 1, 2\n",
        "CFG[\"n\"] += 1\n",
        "for CFG[\"n\"] in x:\n    pass\n",
        "with x as CFG[\"n\"]:\n    pass\n",
        "CFG.update(x)\n",
        "CFG |= x\n",
        "del CFG[\"n\"]\n",
        "CFG.setdefault(\"port\", 1)\n",
    ] {
        with_code_anywhere(code, assert_silent);
    }
    let through_module = "import a\n\na.CFG[\"port\"] = 1\n";
    let files = [HOME, new("b.py", READ), same("c.py", through_module)];
    assert_silent("through the module", &files);
}

#[test]
fn silent_when_the_dict_is_passed_on() {
    for code in [
        "f(CFG)\n",
        "f(x=CFG)\n",
        "Y = CFG\n",
        "Y = [CFG]\n",
        "def f():\n    return CFG\n",
        "f = CFG.update\n",
    ] {
        with_code_anywhere(code, assert_silent);
    }
}

#[test]
fn silent_with_a_splat_entry() {
    let [base, removed] = [CFG, REMOVED].map(|t| t.replace("}\n", "    **x,\n}\n"));
    let files = [("a.py", base.as_str(), removed.as_str(), base.as_str())];
    assert_silent("**", &[files[0], new("b.py", READ)]);
}

#[test]
fn silent_on_a_parameter_or_local_of_the_same_name() {
    for text in [
        "def f(CFG):\n    return CFG[\"port\"]\n",
        "def f():\n    CFG = {\"port\": 1}\n    return CFG[\"port\"]\n",
        "CFG = {\"port\": 1}\nX = CFG[\"port\"]\n",
        "from a import CFG\n\n\ndef f(CFG):\n    return CFG[\"port\"]\n",
        "from a import CFG\n\n\ndef f():\n    CFG = {\"port\": 1}\n    return CFG[\"port\"]\n",
        "from a import CFG\n\nX = [CFG[\"port\"] for CFG in y]\n",
    ] {
        assert_silent(text, &[HOME, new("b.py", text)]);
    }

    let tail = "\n\ndef pad():\n    one()\n    two()\n";
    let base = format!("{CFG}{tail}");
    let removed = format!("{REMOVED}{tail}");
    for add in [
        "def f(CFG):\n    return CFG[\"port\"]\n",
        "def f():\n    CFG = {\"port\": 1}\n    return CFG[\"port\"]\n",
    ] {
        let read = format!("{base}\n\n{add}");
        assert_silent(add, &[("a.py", &base, &removed, &read)]);
    }
}

#[test]
fn silent_when_the_dict_can_not_be_read() {
    for (name, base, removed) in [
        (
            "computed key",
            "CFG = {\n    k: 1,\n    \"port\": 2,\n}\n",
            "CFG = {\n    k: 1,\n}\n",
        ),
        (
            "escaped key",
            "CFG = {\n    \"\\x70\": 1,\n    \"port\": 2,\n}\n",
            "CFG = {\n    \"\\x70\": 1,\n}\n",
        ),
        (
            "bytes key",
            "CFG = {\n    \"host\": 1,\n    b\"port\": 2,\n}\n",
            REMOVED,
        ),
        (
            "a call",
            "CFG = dict({\n    \"host\": 1,\n    \"port\": 2,\n})\n",
            "CFG = dict({\n    \"host\": 1,\n})\n",
        ),
        (
            "conditional",
            "if x:\n    CFG = {\n        \"host\": 1,\n        \"port\": 2,\n    }\n",
            "if x:\n    CFG = {\n        \"host\": 1,\n    }\n",
        ),
    ] {
        assert_silent(name, &[("a.py", base, removed, base), new("b.py", READ)]);
    }
}

#[test]
fn silent_when_the_import_is_unsure() {
    for text in [
        "from a import CFG as C\n\nX = C[\"port\"]  # CFG\n",
        "from a import CFG\nfrom c import *\n\nX = CFG[\"port\"]\n",
        "from a import *\n\nX = CFG[\"port\"]\n",
        "from c import CFG\n\nX = CFG[\"port\"]\n",
        "if x:\n    from a import CFG\n\nX = CFG[\"port\"]\n",
        "from a import CFG\n\nglobals()\nX = CFG[\"port\"]\n",
    ] {
        assert_silent(text, &[HOME, new("b.py", text)]);
    }
    let files = [HOME, same("src/a.py", CFG), new("b.py", READ)];
    assert_silent("a.py and src/a.py", &files);
    assert_silent("another directory", &[HOME, new("p/b.py", READ)]);
}

#[test]
fn silent_when_a_third_file_may_change_the_dict() {
    for text in [
        "patch.dict(\"a.CFG\", {\"port\": 1})\n",
        "import a\n\nf(getattr(a, \"CFG\"))\n",
        "from a import CFG as C\n\nC[\"port\"] = 1\n",
        "from a import CFG as C\n\nCFG = {}\nC[\"port\"] = 1\n",
        "import a\n\nCFG = a.CFG\nCFG[\"port\"] = 1\n",
        "patch.multiple(\"a\", CFG={})\n",
        "from a import CFG\n\nX = (\n",
    ] {
        let files = [HOME, new("b.py", READ), same("c.py", text)];
        assert_silent(text, &files);
    }
}

#[test]
fn silent_when_a_conflicted_file_names_the_dict() {
    let home = ("a.py", [CFG, REMOVED, CFG, REMOVED]);
    let reader = ("b.py", ["", "", READ, READ]);
    assert_eq!(check_texts(&[home, reader]).len(), 1);

    let conflict = "<<<<<<< ours\nx = CFG\n=======\ny = CFG\n>>>>>>> theirs\n";
    for path in ["c.py", "c.rb"] {
        let conflicted = (path, ["", "x = CFG\n", "y = CFG\n", conflict]);
        assert_eq!(check_texts(&[home, reader, conflicted]), [], "{path}");
    }
}

#[test]
fn silent_when_the_read_may_be_there_to_fail() {
    for text in [
        "from a import CFG\n\ntry:\n    X = CFG[\"port\"]\nexcept KeyError:\n    X = 1\n",
        "from a import CFG\n\nwith pytest.raises(KeyError):\n    CFG[\"port\"]\n",
        "from a import CFG\n\nwith suppress(KeyError):\n    CFG[\"port\"]\n",
        "from a import CFG\n\nf = lambda: CFG[\"port\"]\n",
    ] {
        assert_silent(text, &[HOME, new("b.py", text)]);
    }
}

#[test]
fn silent_when_the_merge_did_not_break_it() {
    let one_side = [HOME, ("b.py", "", READ, "")];
    assert_silent("the removal and the read on one side", &one_side);

    let both = [HOME, ("b.py", "", READ, READ)];
    assert_silent("both sides added the read", &both);

    let elsewhere = [HOME, new("b.py", READ), ("c.py", "", READ, "")];
    assert_silent("the removing side reads it in another file", &elsewhere);

    let member = "import a\n\nX = a.CFG[\"port\"]\n";
    let elsewhere = [HOME, new("b.py", READ), ("c.py", "", member, "")];
    assert_silent("the removing side reads it as a member", &elsewhere);

    let more = format!("{READ}Y = 1\n");
    let had = [HOME, ("b.py", READ, READ, more.as_str())];
    assert_silent("a read in base", &had);

    let gone = [("a.py", REMOVED, "CFG = {}\n", REMOVED), new("b.py", READ)];
    assert_silent("no key in base", &gone);
}

#[test]
fn silent_when_the_key_is_still_there() {
    for (name, text) in [
        ("moved", "CFG = {\n    \"port\": 2,\n    \"host\": 1,\n}\n"),
        ("other quotes", "CFG = {\n    \"host\": 1,\n    'port': 2,\n}\n"),
        ("another value", "CFG = {\n    \"host\": 1,\n    \"port\": 3,\n}\n"),
    ] {
        assert_silent(name, &[("a.py", CFG, text, CFG), new("b.py", READ)]);
    }

    let home = ("a.py", [CFG, REMOVED, CFG, CFG]);
    let reader = ("b.py", ["", "", READ, READ]);
    assert_eq!(check_texts(&[home, reader]), [], "kept by the merge");
}

/// A read of the key through the module.
const THROUGH: &str = "import a\n\nX = a.CFG[\"port\"]\n";

#[test]
fn reports_a_read_through_the_module() {
    let base = "CFG = {\n    \"port\": 1,\n    \"host\": \"a\",\n}\n";
    let removed = "CFG = {\n    \"host\": \"a\",\n}\n";
    let read = "import m\n\n\ndef g():\n    return m.CFG[\"port\"]\n";
    let files = [("m.py", base, removed, base), ("u.py", "U = 0\n", "U = 0\n", read)];
    assert_finds("bead", &files, "u.py");

    for text in [
        THROUGH,
        "import a as n\n\nX = n.CFG[\"port\"]\n",
        "import a, os\n\nX = a.CFG[\"port\"]\n",
        "import a\nfrom a import other\n\nX = a.CFG[\"port\"]\n",
        "import a\nfrom a import CFG\n\nX = a.CFG[\"port\"] + CFG[\"host\"]\n",
        "import a\n\nf(a=1)\nX = y.a\nZ = a.CFG[\"port\"]\n",
        "import a\n\nCFG = {}\nX = a.CFG[\"port\"]\n",
        "import a\nfrom c import CFG\n\nX = a.CFG[\"port\"]\n",
    ] {
        assert_finds(text, &[HOME, new("b.py", text)], "b.py");
    }

    let dotted = "import p.a as n\n\nX = n.CFG[\"port\"]\n";
    let files = [("p/a.py", CFG, REMOVED, CFG), new("q/b.py", dotted)];
    assert_finds("dotted import with an alias", &files, "q/b.py");
}

#[test]
fn silent_when_the_module_name_is_bound_again() {
    for text in [
        "import a\n\n\ndef f(a):\n    return a.CFG[\"port\"]\n",
        "import a\n\n\ndef f(a=1):\n    return a.CFG[\"port\"]\n",
        "import a\n\n\ndef f():\n    a = x\n    return a.CFG[\"port\"]\n",
        "import a\n\n\ndef f():\n    global a\n    return a.CFG[\"port\"]\n",
        "import a\n\na += 1\nX = a.CFG[\"port\"]\n",
        "import a\n\ndel a\nX = a.CFG[\"port\"]\n",
        "import a\n\nfor a in y:\n    a.CFG[\"port\"]\n",
        "import a\n\nX = [a.CFG[\"port\"] for a in y]\n",
        "import a\n\nif (a := y):\n    a.CFG[\"port\"]\n",
        "import a\n\nwith f() as (q, a):\n    a.CFG[\"port\"]\n",
        "import a\n\ntry:\n    f()\nexcept E as a:\n    pass\nX = a.CFG[\"port\"]\n",
        "import a\n\nmatch y:\n    case a:\n        a.CFG[\"port\"]\n",
        "import a\n\n\nclass a:\n    pass\n\n\nX = a.CFG[\"port\"]\n",
        "import a\nfrom c import a\n\nX = a.CFG[\"port\"]\n",
        "import a\nfrom c import x as a\n\nX = a.CFG[\"port\"]\n",
        "import a\nimport c as a\n\nX = a.CFG[\"port\"]\n",
        "import a\nimport a.sub\n\nX = a.CFG[\"port\"]\n",
        "import a\nfrom c import *\n\nX = a.CFG[\"port\"]\n",
    ] {
        assert_silent(text, &[HOME, new("b.py", text)]);
    }
}

#[test]
fn silent_when_the_module_is_unsure() {
    for text in [
        "if x:\n    import a\n\nX = a.CFG[\"port\"]\n",
        "try:\n    import a\nexcept ImportError:\n    pass\n\nX = a.CFG[\"port\"]\n",
        "def f():\n    import a\n    return a.CFG[\"port\"]\n",
        "import c\n\nX = c.CFG[\"port\"]\n",
        "import c as a\n\nX = a.CFG[\"port\"]\n",
        "from c import a\n\nX = a.CFG[\"port\"]\n",
        "X = a.CFG[\"port\"]\n",
        "import a\n\nX = a.b.CFG[\"port\"]\n",
        "import a\n\nX = f().CFG[\"port\"]\n",
    ] {
        assert_silent(text, &[HOME, new("b.py", text)]);
    }

    for text in [
        "import p.a\n\nX = p.CFG[\"port\"]\n",
        "import p.a\n\nX = p.a.CFG[\"port\"]\n",
    ] {
        let files = [("p/a.py", CFG, REMOVED, CFG), new("b.py", text)];
        assert_silent(text, &files);
        // `import p.a` makes `p` a package, not this file.
        let files = [("p.py", CFG, REMOVED, CFG), new("b.py", text)];
        assert_silent(text, &files);
    }

    for other in ["src/a.py", "a/__init__.py"] {
        let files = [HOME, same(other, CFG), new("b.py", THROUGH)];
        assert_silent(other, &files);
    }
    assert_silent("another directory", &[HOME, new("p/b.py", THROUGH)]);
}

#[test]
fn silent_on_a_guarded_read_through_the_module() {
    for text in [
        "import a\n\nX = a.CFG.get(\"port\")\n",
        "import a\n\nX = a.CFG.get(\"port\") and a.CFG[\"port\"]\n",
        "import a\n\nX = \"port\" in a.CFG\n",
        "import a\n\nif \"port\" in a.CFG:\n    X = a.CFG[\"port\"]\n",
        "import a\nfrom a import CFG\n\nif \"port\" in CFG:\n    X = a.CFG[\"port\"]\n",
        "import a\n\ntry:\n    X = a.CFG[\"port\"]\nexcept KeyError:\n    X = 1\n",
        "import a\n\nwith pytest.raises(KeyError):\n    a.CFG[\"port\"]\n",
    ] {
        assert_silent(text, &[HOME, new("b.py", text)]);
    }
}

#[test]
fn silent_when_keys_are_added_through_the_module() {
    for text in [
        "import a\n\na.CFG[\"port\"] = 1\n",
        "import a\n\na.CFG.update(x)\n",
        "import a\n\na.CFG = {}\n",
        "from a import CFG\n\nCFG[\"n\"] = 1\n",
    ] {
        let files = [HOME, new("b.py", THROUGH), same("c.py", text)];
        assert_silent(text, &files);
    }

    let [base, removed] = [CFG, REMOVED].map(|t| format!("{t}\nCFG[\"port\"] = 1\n"));
    let home = ("a.py", base.as_str(), removed.as_str(), base.as_str());
    assert_silent("in the home", &[home, new("b.py", THROUGH)]);
}

#[test]
fn silent_when_the_merge_did_not_break_a_read_through_the_module() {
    let one_side = [HOME, ("b.py", "", THROUGH, "")];
    assert_silent("the removal and the read on one side", &one_side);

    let both = [HOME, ("b.py", "", THROUGH, THROUGH)];
    assert_silent("both sides added the read", &both);

    let more = format!("{THROUGH}Y = 1\n");
    let had = [HOME, ("b.py", THROUGH, THROUGH, more.as_str())];
    assert_silent("a read in base", &had);

    let rewritten = [HOME, ("b.py", READ, READ, THROUGH)];
    assert_silent("a read in base by the dict's name", &rewritten);

    let unsure = "import p.a\n\nX = p.a.CFG[\"port\"]\n";
    let elsewhere = [HOME, new("b.py", THROUGH), ("c.py", "", unsure, "")];
    assert_silent("the removing side may read it", &elsewhere);
}
