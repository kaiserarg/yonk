//! A Python read of a key that the other side removed from a module-level dict,
//! through a module imported with `from p import m` (bead yonk-1lp83.127). Git
//! merges these clean. The helpers are those of `check_dict_keys_python.rs`.
use yonk_core::checks::{check_merge, FileVersions, Finding, FindingKind, MergeSide, MAX_FILE_BYTES};
use yonk_core::line::{merge_lines, Labels};

/// One file: its path, and its text in base, on the side that removes the key,
/// and on the side that adds the read.
type File<'a> = (&'a str, &'a str, &'a str, &'a str);

const CFG: &str = "CFG = {\n    \"host\": 1,\n    \"port\": 2,\n}\n";
const REMOVED: &str = "CFG = {\n    \"host\": 1,\n}\n";
const READ: &str = "from p import m\n\nU = m.CFG[\"port\"]\n";
const HOME: File = ("p/m.py", CFG, REMOVED, CFG);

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

/// Every text, as the file `u.py` that the reading side adds, gives no finding.
fn silent_readers(texts: &[&str]) {
    for text in texts {
        assert_silent(text, &[HOME, new("u.py", text)]);
    }
}

// Any kind of finding but `BothEdited` makes `yonk check` exit 2, and
// `assert_finds` wants a `BrokenReference`.
#[test]
fn reports_the_beads_case() {
    let base = "CFG = {\n    \"host\": \"h\",\n    \"port\": 1,\n}\n";
    let removed = "CFG = {\n    \"host\": \"h\",\n}\n";
    let home = ("p/m.py", base, removed, base);
    let reader = ("u.py", "U = 0\n", "U = 0\n", READ);
    assert_finds("bead", &[same("p/__init__.py", ""), home, reader], "u.py");
    assert_finds("no __init__.py", &[home, reader], "u.py");
}

#[test]
fn reports_other_forms_of_the_import() {
    for text in [
        "from p import m as n\n\nU = n.CFG[\"port\"]\n",
        "from p import (m, x)\n\nU = m.CFG[\"port\"]\n",
        "from p import x, m\n\nU = m.CFG[\"port\"]\n",
        "from p import m\nfrom m import x\n\nU = m.CFG[\"port\"]\n",
        "from p import m\n\nV = p.m\nU = m.CFG[\"port\"]\n",
        "from p import m\n\nm.x = 1\nU = m.CFG[\"port\"]\n",
        "from p import m\n\n\ndef f():\n    return m.CFG[\"port\"]\n",
    ] {
        assert_finds(text, &[HOME, new("u.py", text)], "u.py");
    }

    for (home, reader, text) in [
        ("p/m.py", "p/u.py", "from . import m\n\nU = m.CFG[\"port\"]\n"),
        ("p/m.py", "p/q/u.py", "from .. import m\n\nU = m.CFG[\"port\"]\n"),
        ("p/q/m.py", "p/u.py", "from .q import m\n\nU = m.CFG[\"port\"]\n"),
        ("p/q/m.py", "u.py", "from p.q import m\n\nU = m.CFG[\"port\"]\n"),
        ("p/m/__init__.py", "u.py", READ),
        ("src/p/m.py", "tests/u.py", READ),
    ] {
        let files = [(home, CFG, REMOVED, CFG), new(reader, text)];
        assert_finds(&format!("{home}: {text}"), &files, reader);
    }
}

#[test]
fn reports_with_a_package_that_does_not_name_the_module() {
    for init in [
        "\"\"\"The package.\"\"\"\n\n__version__ = \"1\"\n",
        "from .c import x\n\n\ndef f():\n    return x\n",
    ] {
        let files = [same("p/__init__.py", init), HOME, new("u.py", READ)];
        assert_finds(init, &files, "u.py");
    }
    // Only the innermost package gives out `m`.
    let read = "from p.q import m\n\nU = m.CFG[\"port\"]\n";
    let home = ("p/q/m.py", CFG, REMOVED, CFG);
    let files = [same("p/__init__.py", "m = 1\n"), home, new("u.py", read)];
    assert_finds("outer package", &files, "u.py");
}

/// Package files after which `p.m` may not be `p/m.py`.
const BINDS: &[&str] = &[
    "m = x\n",
    "from .c import m\n",
    "from .c import x as m\n",
    "from .c import *\n",
    "def m():\n    pass\n",
    "def __getattr__(name):\n    return x\n",
    "globals()[k] = x\n",
    "__path__ = x\n",
    "import sys\n\nsys.modules[k] = x\n",
    "x = (\n",
];

#[test]
fn silent_when_the_package_may_bind_the_module_name() {
    for init in BINDS {
        for (who, file) in [
            ("no side", same("p/__init__.py", init)),
            ("the remover", ("p/__init__.py", "", init, "")),
            ("the reader", ("p/__init__.py", "", "", init)),
        ] {
            let files = [file, HOME, new("u.py", READ)];
            assert_silent(&format!("{who} added {init}"), &files);
        }
    }

    let relative = "from . import m\n\nU = m.CFG[\"port\"]\n";
    let files = [same("p/__init__.py", "m = x\n"), HOME, new("p/u.py", relative)];
    assert_silent("relative import", &files);
}

#[test]
fn silent_when_the_package_can_not_be_read() {
    let home = ("p/m.py", [CFG, REMOVED, CFG, REMOVED]);
    let reader = ("u.py", ["", "", READ, READ]);
    assert_eq!(check_texts(&[home, reader]).len(), 1);

    let conflict = "<<<<<<< ours\nx = 1\n=======\nx = 2\n>>>>>>> theirs\n";
    let init = ("p/__init__.py", ["", "x = 1\n", "x = 2\n", conflict]);
    assert_eq!(check_texts(&[init, home, reader]), [], "conflict");

    let pad = "y = 1\n".repeat(MAX_FILE_BYTES / 6 + 1);
    for bind in ["m = x\n", "from .c import *\n", "def __getattr__(k):\n    return x\n"] {
        let large = format!("{pad}{bind}");
        let files = [same("p/__init__.py", &large), HOME, new("u.py", READ)];
        assert_silent(&format!("too large: {bind}"), &files);
    }
}

#[test]
fn reports_beside_a_file_that_is_surely_not_python() {
    for (path, text) in [
        ("pyproject.toml", "[project]\nname = \"x\"\n"),
        ("setup.cfg", "[metadata]\nname = x\n"),
        ("x.json", "{\n  \"a\": 1\n}\n"),
        ("run.sh", "#!/bin/sh\nexec x\n"),
        ("ci.yml", "name: x\non: push\n"),
    ] {
        let files = [HOME, same(path, text), new("u.py", READ)];
        assert_finds(path, &files, "u.py");
    }
}

#[test]
fn silent_when_the_module_may_be_another_file() {
    for other in ["p.py", "src/p/m.py", "p/m/__init__.py"] {
        let files = [HOME, same(other, "x = 1\n"), new("u.py", READ)];
        assert_silent(other, &files);
    }
    let files = [("m.py", CFG, REMOVED, CFG), new("u.py", READ)];
    assert_silent("a module beside the package", &files);
    silent_readers(&[
        "from q import m\n\nU = m.CFG[\"port\"]\n",
        "from p import x as m\n\nU = m.CFG[\"port\"]\n",
        "from .p.q import m\n\nU = m.CFG[\"port\"]\n",
    ]);
}

#[test]
fn a_dotted_import_with_an_alias_asks_every_package() {
    let read = "import p.q.m as n\n\nU = n.CFG[\"port\"]\n";
    let home = ("p/q/m.py", CFG, REMOVED, CFG);
    let files = |init, text| [same(init, text), home, new("u.py", read)];
    assert_finds("unrelated", &files("p/__init__.py", "x = 1\n"), "u.py");
    assert_silent("outer", &files("p/__init__.py", "from .c import q\n"));
    assert_silent("inner", &files("p/q/__init__.py", "from .c import m\n"));
}

#[test]
fn silent_when_the_dict_may_change() {
    for (code, through) in [
        ("CFG[\"n\"] = 1\n", "m.CFG[\"n\"] = 1\n"),
        ("CFG.update(x)\n", "m.CFG.update(x)\n"),
        ("f(CFG)\n", "f(m.CFG)\n"),
        ("del CFG[\"n\"]\n", "del m.CFG[\"n\"]\n"),
    ] {
        let [base, removed] = [CFG, REMOVED].map(|t| format!("{t}\n{code}"));
        let home = ("p/m.py", base.as_str(), removed.as_str(), base.as_str());
        assert_silent(&format!("home: {code}"), &[home, new("u.py", READ)]);

        let third = format!("from p import m\n\n{through}");
        let files = [HOME, new("u.py", READ), same("c.py", &third)];
        assert_silent(&format!("third file: {through}"), &files);

        let reader = format!("{READ}{through}");
        assert_silent(&format!("reader: {through}"), &[HOME, new("u.py", &reader)]);
    }
}

#[test]
fn silent_on_a_read_that_expects_no_key() {
    silent_readers(&[
        "from p import m\n\nU = m.CFG.get(\"port\")\n",
        "from p import m\n\nU = m.CFG.get(\"port\", 1)\n",
        "from p import m\n\nU = \"port\" in m.CFG\n",
        "from p import m\n\nif \"port\" in m.CFG:\n    U = m.CFG[\"port\"]\n",
        "from p import m\n\ntry:\n    U = m.CFG[\"port\"]\nexcept KeyError:\n    U = 1\n",
    ]);
}

#[test]
fn silent_when_the_name_is_unsure() {
    silent_readers(&[
        "from p import m\n\nm = x\nU = m.CFG[\"port\"]\n",
        "from p import m\nfrom c import m\n\nU = m.CFG[\"port\"]\n",
        "from p import m\nimport m\n\nU = m.CFG[\"port\"]\n",
        "from p import m\nfrom c import *\n\nU = m.CFG[\"port\"]\n",
        "from p import m\n\n\ndef f(m):\n    return m.CFG[\"port\"]\n",
        "from p import m\n\nf(m)\nU = m.CFG[\"port\"]\n",
        "def f():\n    from p import m\n    return m.CFG[\"port\"]\n",
        "if x:\n    from p import m\n\nU = m.CFG[\"port\"]\n",
        "try:\n    from p import m\nexcept ImportError:\n    pass\n\nU = m.CFG[\"port\"]\n",
        "import p\n\np.m = x\nfrom p import m\n\nU = m.CFG[\"port\"]\n",
        "import p\n\np.m = x\nfrom p import m as n\n\nU = n.CFG[\"port\"]\n",
        "import p\n\ndel p.m\nfrom p import m\n\nU = m.CFG[\"port\"]\n",
    ]);
}

/// Not reported yet, see the module's limits.
#[test]
fn silent_on_a_plain_import_of_a_dotted_module() {
    silent_readers(&["import p.m\n\nU = p.m.CFG[\"port\"]\n"]);
}

#[test]
fn silent_when_the_merge_did_not_break_it() {
    let one_side = [HOME, ("u.py", "", READ, "")];
    assert_silent("the removal and the read on one side", &one_side);

    let both = [HOME, ("u.py", "", READ, READ)];
    assert_silent("both sides added the read", &both);

    let more = format!("{READ}Y = 1\n");
    let had = [HOME, ("u.py", READ, READ, more.as_str())];
    assert_silent("a read in base", &had);

    let broken = [same("p/m.py", REMOVED), new("u.py", READ)];
    assert_silent("no key in base", &broken);

    let elsewhere = [HOME, new("u.py", READ), ("c.py", "", READ, "")];
    assert_silent("the removing side reads it in another file", &elsewhere);

    // The package hides whether it is the dict, but it may be.
    let init = same("p/__init__.py", "from . import m\n");
    let direct = "from p.m import CFG\n\nU = CFG[\"port\"]\n";
    let unsure = [init, HOME, new("u.py", direct), ("c.py", "", READ, "")];
    assert_silent("the removing side may read it", &unsure);
    assert_finds("no other read", &unsure[..3], "u.py");
}
