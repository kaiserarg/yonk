//! Base imports one name twice and each side removes a different one of the
//! two. Both sides still bind the name, so a clean merge without it is wrong.
//! Whole files, both ways round.

use std::path::Path;
use yonk_core::{merge_files, MergeOptions, MergeOutcome};

struct Case {
    name: &'static str,
    path: &'static str,
    /// The import lines; each side leaves out the lines it names.
    imports: &'static [&'static str],
    ours_drops: &'static [usize],
    theirs_drops: &'static [usize],
    /// The code of base, ours and theirs.
    code: [&'static str; 3],
    /// The merged file when it is clean.
    merged: Option<&'static str>,
}

const PY: &str = "\n\ndef g():\n    return d(1)\n";
const TS: &str = "\nexport function g() {\n  return d(1);\n}\n";

const CASES: &[Case] = &[
    Case {
        name: "the same name of one module",
        path: "a.py",
        imports: &[
            "import json",
            "from me import d",
            "from me import c, d",
            "import os",
        ],
        ours_drops: &[1],
        theirs_drops: &[2],
        code: [PY; 3],
        merged: None,
    },
    Case {
        name: "the first import of the block",
        path: "a.py",
        imports: &["from me import d", "from me import c, d", "import os"],
        ours_drops: &[0],
        theirs_drops: &[1],
        code: [PY; 3],
        merged: None,
    },
    Case {
        name: "nothing but the two",
        path: "a.py",
        imports: &["from me import d", "from me import c, d"],
        ours_drops: &[0],
        theirs_drops: &[1],
        code: [PY; 3],
        merged: None,
    },
    Case {
        name: "one name of two modules",
        path: "a.py",
        imports: &["import json", "from a import d", "from b import d", "import os"],
        ours_drops: &[1],
        theirs_drops: &[2],
        code: [PY; 3],
        merged: None,
    },
    Case {
        name: "an alias",
        path: "a.py",
        imports: &["import json", "import x as d", "from b import d", "import os"],
        ours_drops: &[1],
        theirs_drops: &[2],
        code: [PY; 3],
        merged: None,
    },
    Case {
        name: "no code here uses it: another file may import it from this one",
        path: "a.py",
        imports: &["import json", "from a import d", "from b import d", "import os"],
        ours_drops: &[1],
        theirs_drops: &[2],
        code: ["\n\ndef g():\n    return 1\n"; 3],
        merged: None,
    },
    Case {
        name: "a package and its submodule",
        path: "a.py",
        imports: &["import json", "import os", "import os.path", "import sys"],
        ours_drops: &[1],
        theirs_drops: &[2],
        code: ["\n\ndef g():\n    return os.getcwd()\n"; 3],
        merged: None,
    },
    Case {
        name: "typescript, a type and a value",
        path: "a.ts",
        imports: &[
            "import { a } from './a';",
            "import type { d } from './d';",
            "import { d } from './e';",
            "import { z } from './z';",
        ],
        ours_drops: &[1],
        theirs_drops: &[2],
        code: [TS; 3],
        merged: None,
    },
    // Each side removed a submodule with the code that used it.
    Case {
        name: "two submodules, each gone with its use",
        path: "a.py",
        imports: &["import json", "import p.b", "import p.c", "import sys"],
        ours_drops: &[1],
        theirs_drops: &[2],
        code: [
            "\n\ndef f():\n    return p.b.x()\n\n\ndef g():\n    return 1\n\n\ndef h():\n    return p.c.x()\n",
            "\n\ndef g():\n    return 1\n\n\ndef h():\n    return p.c.x()\n",
            "\n\ndef f():\n    return p.b.x()\n\n\ndef g():\n    return 1\n",
        ],
        merged: Some("import json\nimport sys\n\n\ndef g():\n    return 1\n"),
    },
    // Two different names: each side removed one it no longer used.
    Case {
        name: "two names",
        path: "a.py",
        imports: &["import json", "from a import d", "from b import e", "import os"],
        ours_drops: &[1],
        theirs_drops: &[2],
        code: ["\n\ndef g():\n    return 1\n"; 3],
        merged: Some("import json\nimport os\n\n\ndef g():\n    return 1\n"),
    },
    // Both paths end in `/v2`, which is the name of neither.
    Case {
        name: "go paths that only look alike",
        path: "a.go",
        imports: &[
            "package p\n\nimport (",
            "\t\"fmt\"",
            "\t\"x.io/a/v2\"",
            "\t\"x.io/b/v2\"",
            "\t\"os\"",
            ")",
        ],
        ours_drops: &[2],
        theirs_drops: &[3],
        code: ["\nfunc g() { fmt.Println(os.Args) }\n"; 3],
        merged: Some(
            "package p\n\nimport (\n\t\"fmt\"\n\t\"os\"\n)\n\nfunc g() { fmt.Println(os.Args) }\n",
        ),
    },
];

fn file(imports: &[&str], drops: &[usize], code: &str) -> String {
    let kept = imports
        .iter()
        .enumerate()
        .filter(|(i, _)| !drops.contains(i));
    kept.flat_map(|(_, line)| [*line, "\n"]).collect::<String>() + code
}

#[test]
fn a_name_both_sides_keep_is_not_lost() {
    let mut bad: Vec<String> = Vec::new();
    for c in CASES {
        let base = file(c.imports, &[], c.code[0]);
        let ours = file(c.imports, c.ours_drops, c.code[1]);
        let theirs = file(c.imports, c.theirs_drops, c.code[2]);
        for (one, two) in [(&ours, &theirs), (&theirs, &ours)] {
            let got =
                merge_files(Path::new(c.path), &base, one, two, &MergeOptions::default()).unwrap();
            let clean = match &got {
                MergeOutcome::Clean(text) => Some(text.as_str()),
                MergeOutcome::Conflict { .. } => None,
            };
            if clean != c.merged {
                bad.push(format!("{}: {got:?}", c.name));
            }
        }
    }
    assert!(bad.is_empty(), "{}", bad.join("\n"));
}

/// One side also puts a new import where it removed one, so the set merge
/// declines for another reason and the header merge takes the block.
#[test]
fn a_header_merge_does_not_lose_it_either() {
    let code = TS;
    let [a, d, e] = [
        "import { a } from './a';\n",
        "import { d } from './d';\n",
        "import type { d } from './e';\n",
    ];
    let base = format!("{e}{d}{code}");
    let ours = format!("{e}{code}");
    let theirs = format!("{a}{d}{code}");
    for (one, two) in [(&ours, &theirs), (&theirs, &ours)] {
        let opts = MergeOptions::default();
        let got = merge_files(Path::new("a.ts"), &base, one, two, &opts).unwrap();
        assert!(got.conflicts() > 0, "{got:?}");
    }
}
