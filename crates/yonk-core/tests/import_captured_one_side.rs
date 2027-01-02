//! One side adds an import, and the other side's new code reads that name as a
//! builtin or a global. The import block merges clean by itself, and Git
//! conflicts elsewhere in the file. Blocks that both sides rewrote are in
//! `import_rebind.rs`.

use std::path::Path;
use yonk_core::{merge_files, MergeOptions, MergeOutcome};

fn merge(path: &str, base: &str, ours: &str, theirs: &str) -> MergeOutcome {
    let opts = MergeOptions::default();
    merge_files(Path::new(path), base, ours, theirs, &opts).unwrap()
}

/// Both sides add a function at the end, where Git conflicts: `code` is that of
/// the side `reader`, whose import block is not the one with the new name.
struct Case {
    name: &'static str,
    path: &'static str,
    /// The import block in base, the side with `code`, and the other side.
    imports: [&'static str; 3],
    code: &'static str,
    /// The block in the merge, where that side is ours. Empty: a clean merge,
    /// with the import block of the last version in it.
    want: &'static str,
}

const PY: &str = "import json\n";
const PY_OPEN: &str = "import json\nfrom mo import open\n";
const READS_OPEN: &str = "def top():\n    return open(\"f\")\n";

const CASES: &[Case] = &[
    Case {
        name: "python, added",
        path: "a.py",
        imports: [PY, PY, PY_OPEN],
        code: READS_OPEN,
        want: "import json\n<<<<<<< ours\n=======\nfrom mo import open\n>>>>>>> theirs\n",
    },
    Case {
        name: "python, a longer list",
        path: "a.py",
        imports: [
            "from mo import x\nimport json\n",
            "from mo import x\nimport json\n",
            "from mo import x, open\nimport json\n",
        ],
        code: READS_OPEN,
        want: "<<<<<<< ours\nfrom mo import x\n=======\nfrom mo import x, open\n>>>>>>> theirs\nimport json\n",
    },
    Case {
        name: "python, both change the block, apart",
        path: "a.py",
        imports: [
            "import a\nimport b1\nimport b2\nimport b3\nimport c\n",
            "import a\nimport b1\nimport b2\nimport b3\nimport c\nimport d\n",
            "from mo import open\nimport a\nimport b1\nimport b2\nimport b3\nimport c\n",
        ],
        code: READS_OPEN,
        want: "<<<<<<< ours\n=======\nfrom mo import open\n>>>>>>> theirs\nimport a\n",
    },
    Case {
        name: "ts, a global",
        path: "a.ts",
        imports: [
            "import { a } from './a';\n",
            "import { a } from './a';\n",
            "import { a } from './a';\nimport { fetch } from './f';\n",
        ],
        code: "function top() {\n  return fetch(1);\n}\n",
        want: "<<<<<<< ours\n=======\nimport { fetch } from './f';\n>>>>>>> theirs\n",
    },
    Case {
        name: "go, a builtin",
        path: "a.go",
        imports: [
            "package p\n\nimport (\n\t\"x/c\"\n)\n",
            "package p\n\nimport (\n\t\"x/c\"\n)\n",
            "package p\n\nimport (\n\t\"x/c\"\n\t\"x/max\"\n)\n",
        ],
        code: "func top() int {\n\treturn max(1, 2)\n}\n",
        want: "\t\"x/c\"\n<<<<<<< ours\n=======\n\t\"x/max\"\n>>>>>>> theirs\n)\n",
    },
    Case {
        name: "a parameter",
        path: "a.py",
        imports: [PY, PY, PY_OPEN],
        code: "def top(open):\n    return open(\"f\")\n",
        want: "",
    },
    Case {
        name: "a member and text",
        path: "a.py",
        imports: [PY, PY, PY_OPEN],
        code: "def top():\n    return json.open(\"open\")\n",
        want: "",
    },
];

/// The file around an import block and the function that a side adds.
fn file(path: &str, imports: &str, added: &str) -> String {
    let old = match path {
        "a.py" => "def old():\n    return [1]\n",
        "a.go" => "func old() []int {\n\treturn []int{1}\n}\n",
        _ => "function old() {\n  return [1];\n}\n",
    };
    let gap = if added.is_empty() { "" } else { "\n" };
    format!("{imports}\n{old}{gap}{added}")
}

fn other(path: &str) -> &'static str {
    match path {
        "a.py" => "def both():\n    a = 1\n    return a\n",
        "a.go" => "func both() int {\n\ta := 1\n\treturn a\n}\n",
        _ => "function both() {\n  const a = 1;\n  return a;\n}\n",
    }
}

#[test]
fn an_import_only_one_side_adds_above_new_code_that_reads_the_name() {
    for c in CASES {
        let [base, code, import] = c.imports;
        let base = file(c.path, base, "");
        let code = file(c.path, code, c.code);
        let import = file(c.path, import, other(c.path));
        let merged = merge(c.path, &base, &code, &import);
        let swapped = merge(c.path, &base, &import, &code);
        for m in [&merged, &swapped] {
            assert_eq!(m.conflicts(), usize::from(!c.want.is_empty()), "{}: {m:?}", c.name);
            // Both functions are there, outside the conflict.
            let after = m.text().rsplit(">>>>>>>").next().unwrap();
            assert!(after.contains(c.code), "{}: {m:?}", c.name);
            assert!(after.contains(other(c.path)), "{}: {m:?}", c.name);
        }
        let want = if c.want.is_empty() { c.imports[2] } else { c.want };
        assert!(merged.text().contains(want), "{}: {merged:?}", c.name);
    }
}

/// Ours deletes an import that theirs moved and gave one more name.
#[test]
fn an_import_one_side_deletes_and_the_other_moves_and_extends() {
    let base = file("a.py", "from mo import x\nimport json\nimport os\n", "");
    let ours = file("a.py", "import json\nimport os\n", READS_OPEN);
    let moved = "import json\nimport os\nfrom mo import x, open\n";
    let theirs = file("a.py", moved, other("a.py"));
    for (o, t) in [(&ours, &theirs), (&theirs, &ours)] {
        let m = merge("a.py", &base, o, t);
        assert!(m.conflicts() > 0, "{m:?}");
    }
}

/// Base imports the name too, under the block: the other side only moves that
/// import up, and the new code means it.
#[test]
fn an_import_that_moves_up_into_the_block_is_still_the_same() {
    let old = "try:\n    from mo import open\nexcept ImportError:\n    pass\n\n";
    let base = file("a.py", &format!("{PY}\n{old}"), "");
    let ours = file("a.py", &format!("{PY}\n{old}"), READS_OPEN);
    let theirs = file("a.py", PY_OPEN, other("a.py"));
    for (o, t) in [(&ours, &theirs), (&theirs, &ours)] {
        let m = merge("a.py", &base, o, t);
        assert_eq!(m.conflicts(), 0, "{m:?}");
        assert!(m.text().contains(READS_OPEN), "{m:?}");
    }
}

/// Where Git merges the whole file clean, its text stands.
#[test]
fn a_file_git_merges_clean_is_left_to_git() {
    let far = "def a():\n    return 1\n\n\ndef b():\n    return 2\n";
    let base = file("a.py", PY, far);
    let ours = format!("{base}\n{READS_OPEN}");
    let theirs = file("a.py", PY_OPEN, far);
    for (o, t) in [(&ours, &theirs), (&theirs, &ours)] {
        let m = merge("a.py", &base, o, t);
        assert_eq!(m.conflicts(), 0, "{m:?}");
        assert!(m.text().contains("from mo import open\n"), "{m:?}");
    }
}
