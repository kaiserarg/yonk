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

/// Strings that span lines behind quotes that only the language's own lexer
/// reads right: their lines' indentation is content, so the edit that adds
/// one stays a conflict. The same edit with the string on one line is clean.
#[test]
fn a_string_that_spans_lines_is_never_reindented() {
    let rust = "impl Box {\n    fn load(&self) {\n        log(1);\n        log(2);\n    }\n}\n";
    let js = "class Box {\n    load(a) {\n        log(1);\n        log(2);\n    }\n}\n";
    let java = js.replace("load(a)", "void load(int a)");
    let cases = [
        ("x.rs", rust, "log(r##\"<a title=\"x$y\" href=\"#z\">\"##);"),
        ("x.rs", rust, "let l: &'static str = \"it's$\\\"x\\\"\";"),
        ("x.rs", rust, "log(\"a$b\");"),
        ("x.ts", js, "const r = /\\/*/; const q = `a${`b$c`}`; /* d */"),
        ("x.js", js, "const r = /\\/*/; const q = `a${`b$c`}`; /* d */"),
        ("x.tsx", js, "return <b title=\"x$y\" />;"),
        ("x.java", &java, "log(\"\"\"$a\"\"\");"),
    ];
    for (path, base, added) in cases {
        let layout = restep(base, 4, 2);
        // `$c` and not `${`: the template's own `$` stays.
        let split = |by: &str| {
            let added = added.replace("${", "\0").replace('$', by).replace('\0', "${");
            base.replacen("log(1);", &added, 1)
        };
        // The string added by the edit, and in all three versions.
        let edit = split("\n        ");
        assert_ne!(edit, base);
        assert_eq!(both_ways("added", path, base, &layout, &edit), None, "{added}");
        let kept = edit.replace("log(2)", "log(3)");
        let layout_of_edit = restep(&edit, 4, 2);
        assert_eq!(both_ways("kept", path, &edit, &layout_of_edit, &kept), None, "{added}");
        if path != "x.java" {
            let one = split(" ");
            let want = Some(restep(&one, 4, 2));
            assert_eq!(both_ways("one line", path, base, &layout, &one), want, "{added}");
        }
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

/// Whether the right merge, `want`, looks as if it lost a line nobody touched:
/// some whole line, indentation included, is in all three versions equally
/// often and in `want` less often. Mirrors `untouched_lines_kept` in
/// `validate.rs` (private to the crate), which refuses such a merge.
fn looks_lost(base: &str, layout: &str, edit: &str, want: &str) -> bool {
    let count = |text: &str, line: &str| text.lines().filter(|l| *l == line).count();
    base.lines().filter(|l| !l.trim().is_empty()).any(|l| {
        let n = count(base, l);
        n == count(layout, l) && n == count(edit, l) && count(want, l) < n
    })
}

/// A known missed merge (bead yonk-7es0b). `m0`'s `call3(a, 211);`, two steps
/// of 3 deep in the new layout, is the same line as `m1`'s in the old one,
/// three steps of 2 deep. All three versions hold that line once and the right
/// merge does not, so the untouched-line check refuses it. With another number
/// in `m1` no line coincides, and the same edit merges clean. If the check
/// learns about re-indented units, expect `Some(want)` for both.
#[test]
fn a_new_line_equal_to_an_old_one_at_another_depth_stays_a_conflict() {
    for (v, coincides) in [(211, true), (212, false)] {
        let m0 = vec![(0, 0), (0, 0), (0, 0), (0, 211)];
        let m1 = vec![(0, 0), (0, 0), (0, 0), (1, v)];
        let mut edited = vec![m0, m1];
        let (base, layout) = (class(&edited, 2), class(&edited, 3));
        edited[0][3] = (0, 0);
        let (edit, want) = (class(&edited, 2), class(&edited, 3));
        assert_eq!(looks_lost(&base, &layout, &edit, &want), coincides, "{v}");
        let got = both_ways("same line", "x.ts", &base, &layout, &edit);
        assert_eq!(got, (!coincides).then_some(want), "{v}");
    }
}

fn trimmed(s: &str) -> Vec<&str> {
    s.lines().map(str::trim).collect()
}

/// Bead yonk-6o806: the edited line's old text stands once in each version,
/// but in the new layout it is another method's line, at another depth. The
/// check for lines nobody touched must not take the two for one line.
#[test]
fn a_line_that_lands_where_another_was_merges_clean() {
    // (steps, depth of the other method's line, depth of the edited line)
    let cases = [(4, 8, 2, 0), (2, 4, 2, 0), (4, 2, 0, 2)];
    for (from, to, other, edited) in cases {
        for at in [0, 1] {
            let mut bodies = vec![vec![(other, 95)], vec![(other, 95)]];
            bodies[at] = vec![(edited, 95)];
            let mut new = bodies.clone();
            new[at] = vec![(edited, 0)];
            let name = format!("{from} to {to}, method {at} edited");
            let (base, layout) = (class(&bodies, from), class(&bodies, to));
            let got = both_ways(&name, "x.ts", &base, &layout, &class(&new, from));
            assert_eq!(got, Some(class(&new, to)), "{name}");
        }
    }
}

proptest! {
    // `prop_assume!` rejects a few percent of the cases, so a long run
    // (PROPTEST_CASES=100000) would hit the default limit of 1024 rejects.
    #![proptest_config(ProptestConfig {
        failure_persistence: None,
        max_global_rejects: u32::MAX,
        ..ProptestConfig::default()
    })]

    /// A clean merge is the edited version in the new layout, and an edit
    /// of one statement that keeps its depth merges clean. Other edits may
    /// conflict: re-indented lines can look like insertions both sides made
    /// at one place (`slid_insert`), and that check has the last word.
    /// The one exception for an edit that keeps its depth is `looks_lost`: a
    /// line in the new step equals an old line at another depth, the
    /// untouched-line check can't tell the two apart, and it refuses the merge.
    /// That is a missed merge, never a wrong one: what a clean merge must be
    /// has no exception.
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
        let (edit, want) = (class(&edited, from), class(&edited, to));
        for (o, t) in [(&layout, &edit), (&edit, &layout)] {
            let got = merge("x.ts", &base, o, t);
            let Some(got) = got else {
                prop_assert!(
                    kind != 0
                        || new.0 != bodies[m][i].0
                        || looks_lost(&base, &layout, &edit, &want),
                    "conflict:\n{base}\n{edit}"
                );
                continue;
            };
            prop_assert_eq!(trimmed(&got), trimmed(&edit));
            prop_assert_eq!(&got, &want);
        }
    }

    /// The same with few distinct lines, so that one method's line often
    /// reads like another's at another depth: an edit of one statement that
    /// keeps its depth always merges clean.
    #[test]
    fn an_edit_among_repeated_lines_merges_clean(
        bodies in prop::collection::vec(prop::collection::vec((0usize..3, 0u8..2), 1..7), 1..4),
        steps in prop::sample::subsequence(vec![2usize, 3, 4, 8], 2).prop_shuffle(),
        at in any::<(prop::sample::Index, prop::sample::Index)>(),
    ) {
        let (from, to) = (steps[0], steps[1]);
        let mut edited = bodies.clone();
        let m = at.0.index(edited.len());
        let i = at.1.index(edited[m].len());
        edited[m][i].1 ^= 1;
        let (base, layout) = (class(&bodies, from), class(&bodies, to));
        let edit = class(&edited, from);
        for (o, t) in [(&layout, &edit), (&edit, &layout)] {
            prop_assert_eq!(merge("x.ts", &base, o, t), Some(class(&edited, to)));
        }
    }
}
