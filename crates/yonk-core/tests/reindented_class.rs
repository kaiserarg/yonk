//! Bead yonk-d79uw: one side only re-indents a class (four spaces to two),
//! the other edits a method in it. The edit is taken in the new layout
//! (`relaid` in `merge/reindent.rs`). Every case runs with the sides both
//! ways round.
use proptest::prelude::*;
use std::path::Path;
use yonk_core::{merge_files, MergeOptions, MergeOutcome};

fn merge(path: &str, b: &str, o: &str, t: &str) -> Option<String> {
    match merge_files(Path::new(path), b, o, t, &MergeOptions::default()).unwrap() {
        MergeOutcome::Clean(s) => Some(s),
        MergeOutcome::Conflict { .. } => None,
    }
}

/// Merge both ways round, which must agree.
fn both_ways(name: &str, path: &str, b: &str, layout: &str, edit: &str) -> Option<String> {
    let one = merge(path, b, layout, edit);
    let two = merge(path, b, edit, layout);
    assert_eq!(one, two, "{name} ({path}): sides swapped");
    one
}

/// `text`, indented by whole steps of `from` spaces (and one more before a
/// `*`), in steps of `to`.
fn restep(text: &str, from: usize, to: usize) -> String {
    text.split_inclusive('\n')
        .map(|l| {
            let code = l.trim_start_matches(' ');
            let n = l.len() - code.len();
            format!("{}{code}", " ".repeat(n / from * to + n % from))
        })
        .collect()
}

/// The fixture `reindented-class` of bench run 20261224T133608Z.
const FIXTURE: &str = r#"import { z } from "zod";

export class RejectedAuditActionService {
    readonly VERSION = 1;
    private helper: AuditActionServiceHelper;

    constructor() {
        this.helper = new AuditActionServiceHelper({
            latestVersion: this.VERSION,
        });
    }

    getVersionedData(fields: unknown) {
        return this.helper.getVersionedData(fields);
    }

    getDisplayJson(storedData: StoredData): DisplayData {
        const { fields } = this.helper.parseStored({ version: storedData.version, fields: storedData.fields });
        return {
            rejectionReason: fields.rejectionReason,
        };
    }
}
"#;

const FIXTURE_EXPECTED: &str = r#"import { z } from "zod";

export class RejectedAuditActionService {
  readonly VERSION = 1;
  private helper: AuditActionServiceHelper;

  constructor() {
    this.helper = new AuditActionServiceHelper({
      latestVersion: this.VERSION,
    });
  }

  getVersionedData(fields: unknown) {
    return this.helper.getVersionedData(fields);
  }

  getDisplayJson({ storedData }: GetDisplayJsonParams): DisplayData {
    const { fields } = this.helper.parseStored({ version: storedData.version, fields: storedData.fields });
    return {
      rejectionReason: fields.rejectionReason,
    };
  }
}
"#;

const CLASS: &str = "export class Box {
    size = 1;

    /**
     * Load it.
     */
    load(a) {
        const x = read(a);
        if (x) {
            log(x);
        }
        return x;
    }

    save(a) {
        write(a);
    }
}
";

#[test]
fn the_fixture_merges_to_its_expected_result() {
    let ours = restep(FIXTURE, 4, 2);
    let theirs = FIXTURE.replace(
        "getDisplayJson(storedData: StoredData)",
        "getDisplayJson({ storedData }: GetDisplayJsonParams)",
    );
    assert_ne!(theirs, FIXTURE);
    let got = both_ways("fixture", "x.ts", FIXTURE, &ours, &theirs);
    assert_eq!(got.as_deref(), Some(FIXTURE_EXPECTED));
}

#[test]
fn an_edit_is_taken_in_the_new_layout() {
    let edits = [
        ("line edited", "read(a)", "read(a, 1)"),
        ("nested line edited", "log(x)", "warn(x)"),
        (
            "block added",
            "        return x;\n",
            "        for (const y of x) {\n            log(y);\n        }\n        return x;\n",
        ),
        ("line deleted", "            log(x);\n", ""),
        ("JSDoc edited", "     * Load it.\n", "     * Load it.\n     * Twice.\n"),
        ("method renamed", "    load(a) {", "    fetch(a) {"),
    ];
    for (name, from, to) in edits {
        let edit = CLASS.replacen(from, to, 1);
        assert_ne!(edit, CLASS, "{name}");
        for path in ["x.ts", "x.js"] {
            // Four spaces to two, and two to four.
            for (a, b) in [(4, 2), (2, 4)] {
                let base = restep(CLASS, 4, a);
                let layout = restep(CLASS, 4, b);
                let got = both_ways(name, path, &base, &layout, &restep(&edit, 4, a));
                assert_eq!(got, Some(restep(&edit, 4, b)), "{name} ({path}) {a} to {b}");
            }
        }
    }
}

#[test]
fn anything_in_doubt_stays_a_conflict() {
    let js = |body: &str| format!("class Box {{\n    load(a) {{\n{body}        return a;\n    }}\n}}\n");
    let edit = |s: &str| s.replacen("return a", "return a + 1", 1);
    let python = "class Box:\n    def load(self, a):\n        b = a\n        return a\n";
    let dict = "class Box:\n    LOAD = {\n        \"a\": 1,\n        \"b\": 2,\n    }\n";
    let template = js("        const s = `one\n        two`;\n");
    let nested = js("        const s = `${a.map((x) => `<${\n            x\n        }>`)}`;\n");
    let continued = js("        const s = \"one \\\n        two\";\n");
    let plain = js("        log(a);\n");
    let odd = js("        log(a,\n            1,\n              2);\n");
    let cases: Vec<(&str, &str, String, String, String)> = vec![
        ("Python method", "x.py", python.into(), restep(python, 4, 2), edit(python)),
        (
            "Python class-level dict",
            "x.py",
            dict.into(),
            restep(dict, 4, 2),
            dict.replace("\"b\": 2", "\"b\": 3"),
        ),
        ("multi-line template", "x.ts", template.clone(), restep(&template, 4, 2), edit(&template)),
        ("nested template", "x.ts", nested.clone(), restep(&nested, 4, 2), edit(&nested)),
        ("continued string", "x.ts", continued.clone(), restep(&continued, 4, 2), edit(&continued)),
        (
            "the edit adds a multi-line template",
            "x.ts",
            plain.clone(),
            restep(&plain, 4, 2),
            plain.replace("log(a);", "log(`a\n        b`);"),
        ),
        (
            "the layout side also edits a token",
            "x.ts",
            plain.clone(),
            restep(&plain, 4, 2).replace("log(a)", "warn(a)"),
            edit(&plain),
        ),
        (
            "both sides re-indent, differently",
            "x.ts",
            plain.clone(),
            restep(&plain, 4, 2),
            restep(&edit(&plain), 4, 3),
        ),
        ("not a whole step", "x.ts", odd.clone(), restep(&odd, 4, 2), edit(&odd)),
    ];
    for (name, path, base, layout, edit) in &cases {
        assert!(base != layout && base != edit, "{name}");
        assert_eq!(both_ways(name, path, base, layout, edit), None, "{name}");
    }
}

/// A method body: statements, each with its nesting depth.
fn body() -> impl Strategy<Value = Vec<(usize, u8)>> {
    prop::collection::vec((0usize..3, any::<u8>()), 1..7)
}

/// The class with methods of `bodies`, in steps of `step` spaces.
fn class(bodies: &[Vec<(usize, u8)>], step: usize) -> String {
    let pad = |n: usize| " ".repeat(n * step);
    let mut out = String::from("export class Box {\n");
    for (m, body) in bodies.iter().enumerate() {
        out += &format!("{}m{m}(a) {{\n", pad(1));
        for (i, (depth, v)) in body.iter().enumerate() {
            for d in 0..*depth {
                out += &format!("{}if (c{i}_{d}) {{\n", pad(2 + d));
            }
            out += &format!("{}call{i}(a, {v});\n", pad(2 + depth));
            for d in (0..*depth).rev() {
                out += &format!("{}}}\n", pad(2 + d));
            }
        }
        out += &format!("{}}}\n\n", pad(1));
    }
    out + "}\n"
}

fn trimmed(s: &str) -> Vec<&str> {
    s.lines().map(str::trim).collect()
}

proptest! {
    #![proptest_config(ProptestConfig { failure_persistence: None, ..ProptestConfig::default() })]

    /// A clean merge is the edited version in the new layout, and an edit
    /// of one statement that keeps its depth merges clean. Other edits may
    /// conflict: re-indented lines can look like insertions both sides made
    /// at one place (`slid_insert`), and that check has the last word.
    #[test]
    fn a_clean_merge_is_the_edited_version(
        bodies in prop::collection::vec(body(), 1..4),
        steps in prop::sample::subsequence(vec![2usize, 3, 4, 8], 2).prop_shuffle(),
        at in any::<(prop::sample::Index, prop::sample::Index)>(),
        kind in 0..3,
        new in (0usize..3, any::<u8>()),
    ) {
        let (from, to) = (steps[0], steps[1]);
        let mut edited = bodies.clone();
        let m = at.0.index(edited.len());
        let i = at.1.index(edited[m].len());
        match kind {
            0 => edited[m][i] = new,
            1 => edited[m].insert(i, new),
            _ => { edited[m].remove(i); }
        }
        prop_assume!(!edited[m].is_empty() && edited != bodies);
        let (base, layout) = (class(&bodies, from), class(&bodies, to));
        let edit = class(&edited, from);
        for (o, t) in [(&layout, &edit), (&edit, &layout)] {
            let got = merge("x.ts", &base, o, t);
            let Some(got) = got else {
                prop_assert!(kind != 0 || new.0 != bodies[m][i].0, "conflict:\n{base}\n{edit}");
                continue;
            };
            prop_assert_eq!(trimmed(&got), trimmed(&edit));
            prop_assert_eq!(got, class(&edited, to));
        }
    }
}
