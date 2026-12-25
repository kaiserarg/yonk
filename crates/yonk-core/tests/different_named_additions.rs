//! Both sides add something with a name of its own at one place (bead
//! yonk-cw5k9.26): object entries are both kept, also when the end of the
//! definition above is in the literal's unit; statements stay a conflict.

use std::path::Path;
use yonk_core::line::{merge_lines, Labels};
use yonk_core::merge::{merge_files, MergeOptions, MergeOutcome};

fn merge(path: &str, [b, o, t]: [&str; 3]) -> MergeOutcome {
    merge_files(Path::new(path), b, o, t, &MergeOptions::default()).expect("merge")
}

fn assert_lines_conflict(why: &str, [b, o, t]: [&str; 3]) {
    assert!(
        !merge_lines(b, o, t, &Labels::default()).is_clean(),
        "{why}: the line merge is clean, so this case tests nothing"
    );
}

/// Merges clean both ways: `want[0]` with `x` as ours, `want[1]` with `y`.
fn clean(why: &str, path: &str, [b, x, y]: [&str; 3], want: [&str; 2]) {
    assert_lines_conflict(why, [b, x, y]);
    for ([o, t], want) in [[x, y], [y, x]].into_iter().zip(want) {
        assert_eq!(merge(path, [b, o, t]), MergeOutcome::Clean(want.to_owned()), "{why}");
    }
}

/// Stays a conflict both ways, and returns both texts.
fn conflicts(why: &str, path: &str, [b, x, y]: [&str; 3]) -> [String; 2] {
    [[x, y], [y, x]].map(|[o, t]| match merge(path, [b, o, t]) {
        MergeOutcome::Conflict { merged, .. } => merged,
        other => panic!("{why}: {other:?}"),
    })
}

const INTERFACE: &str = "\
import { t } from './i18n';

interface Field {
  id: string;
  label?: string;
}

";
const ALIAS: &str = "\
type Field = {
  id: string;
  label?: string;
};

";

/// `above`, then a registry of `entries`.
fn registry(above: &str, entries: &[&str]) -> String {
    let entries = entries.concat();
    format!("{above}export const FIELDS: Record<string, Field> = {{\n{entries}}};\n")
}

const NAME: &str = "  'user.name': {\n    id: 'name',\n    label: t('Name'),\n  },\n";
const MAIL: &str = "  'user.mail': {\n    id: 'mail',\n    label: t('Mail'),\n  },\n";
const CITY: &str = "  'team.city': {\n    id: 'city',\n    label: t('City'),\n  },\n";
const SIZE: &str = "  'team.size': {\n    id: 'size',\n  },\n";
const JSX: &str = "  'team.plan': {\n    id: 'plan',\n    label: (\n      <Row gap=\"sm\">\n        {t('Plan')} <Badge {...(old ? {kind: 'old'} : {})} />\n      </Row>\n    ),\n  },\n";

/// Registries of the entries of base and of the two sides.
fn sides(above: &str, entries: [&[&str]; 3]) -> [String; 3] {
    entries.map(|e| registry(above, e))
}

fn strs(texts: &[String; 3]) -> [&str; 3] {
    texts.each_ref().map(String::as_str)
}

#[test]
fn keeps_different_keys_below_a_type() {
    let above = [("interface", INTERFACE), ("type alias", ALIAS), ("nothing", "")];
    for (name, above) in above {
        for (case, x, y) in [("plain", CITY, SIZE), ("jsx", CITY, JSX)] {
            let why = format!("{name}, {case}");
            let at_end = sides(above, [&[NAME, MAIL], &[NAME, MAIL, x], &[NAME, MAIL, y]]);
            let want = [[NAME, MAIL, x, y], [NAME, MAIL, y, x]].map(|e| registry(above, &e));
            clean(&why, "fields.ts", strs(&at_end), [&want[0], &want[1]]);

            let middle = sides(above, [&[NAME, MAIL], &[NAME, x, MAIL], &[NAME, y, MAIL]]);
            let want = [[NAME, x, y, MAIL], [NAME, y, x, MAIL]].map(|e| registry(above, &e));
            clean(&format!("{why}, middle"), "fields.ts", strs(&middle), [&want[0], &want[1]]);
        }
    }
}

#[test]
fn keeps_different_keys_beside_a_change_to_the_type() {
    let [b, x, y] = sides(INTERFACE, [&[NAME], &[NAME, CITY], &[NAME, SIZE]]);
    let wider = |s: &str| s.replace("  id: string;\n", "  id: string;\n  hint?: string;\n");
    let want = [[NAME, CITY, SIZE], [NAME, SIZE, CITY]].map(|e| wider(&registry(INTERFACE, &e)));
    clean("type changed", "fields.ts", [&b, &wider(&x), &y], [&want[0], &want[1]]);
}

#[test]
fn the_same_key_with_different_content_conflicts_on_that_entry() {
    let other = CITY.replace("t('City')", "t('Town')");
    let texts = sides(INTERFACE, [&[NAME], &[NAME, CITY], &[NAME, &other]]);
    for merged in conflicts("same key", "fields.ts", strs(&texts)) {
        assert_eq!(merged.matches("<<<<<<<").count(), 1, "{merged}");
        let (before, rest) = merged.split_once("<<<<<<<").unwrap();
        let (block, after) = rest.split_once(">>>>>>>").unwrap();
        assert_eq!(before, registry(INTERFACE, &[NAME]).trim_end_matches("};\n"));
        assert!(block.contains("t('City')") && block.contains("t('Town')"), "{merged}");
        assert!(after.ends_with("\n};\n") && !after.contains("id:"), "{merged}");
    }
}

#[test]
fn doubtful_literals_stay_conflicts() {
    let changed = MAIL.replace("t('Mail')", "t('E-mail')");
    let town = CITY.replace("t('City')", "t('Town')");
    let (spread, note) = ("  ...shared,\n", "  // Teams\n");
    let (computed, twice) = ("  [key]: { id: 'key' },\n", &[NAME, NAME, CITY]);
    let cases: [(&str, [&[&str]; 3]); 6] = [
        ("deleted and changed", [&[NAME, MAIL], &[NAME, CITY], &[NAME, &changed]]),
        ("spread", [&[NAME, spread], &[NAME, spread, CITY], &[NAME, spread, SIZE]]),
        ("computed", [&[NAME, computed], &[NAME, computed, CITY], &[NAME, computed, SIZE]]),
        ("comment", [&[NAME, note, MAIL], &[NAME, note, MAIL, CITY], &[NAME, note, MAIL, SIZE]]),
        ("reordered", [&[NAME, MAIL], &[MAIL, CITY, NAME], &[NAME, MAIL, SIZE]]),
        ("repeated", [&[NAME, NAME], twice, &[NAME, NAME, SIZE]]),
    ];
    for (why, entries) in cases {
        let texts = sides(INTERFACE, entries);
        assert_lines_conflict(why, strs(&texts));
        conflicts(why, "fields.ts", strs(&texts));
    }
    // Clean by lines, but the key is then there twice.
    let apart: [&[&str]; 3] = [&[NAME, MAIL], &[CITY, NAME, MAIL], &[NAME, MAIL, &town]];
    conflicts("same key, two places", "fields.ts", strs(&sides(INTERFACE, apart)));
}

#[test]
fn statements_added_at_one_place_stay_conflicts() {
    let ts = |l: &str| format!("export function setUp(job: Job) {{\n  first(job);\n{l}  last(job);\n}}\n");
    let py = |l: &str| format!("def set_up(job):\n    first(job)\n{l}    last(job)\n");
    let jsx = |l: &str| {
        format!("export function Row() {{\n  return (\n    <Cell\n      id=\"a\"\n{l}    />\n  );\n}}\n")
    };
    type Wrap<'a> = &'a dyn Fn(&str) -> String;
    let cases: [(&str, &str, Wrap, &str, &str); 8] = [
        ("calls", "a.ts", &ts, "  registry.add('a', 1);\n", "  registry.add('b', 2);\n"),
        ("py calls", "a.py", &py, "    registry.add('a', 1)\n", "    registry.add('b', 2)\n"),
        // The first route that matches wins.
        ("routes", "a.ts", &ts, "  router.get('/:id', one);\n", "  router.get('/new', add);\n"),
        ("bare let", "a.ts", &ts, "  let n: number | undefined;\n", "  send('start', job);\n"),
        ("bare let, used", "a.ts", &ts, "  let n: number | undefined;\n", "  send('start', n);\n"),
        ("same name", "a.ts", &ts, "  let n: number | undefined;\n", "  const n = size(job);\n"),
        ("return", "a.ts", &ts, "  send('start', job);\n", "  if (!job) return;\n"),
        ("props", "a.tsx", &jsx, "      title=\"b\"\n", "      onClick={open}\n"),
    ];
    for (why, path, wrap, x, y) in cases {
        let texts = ["", x, y].map(wrap);
        assert_lines_conflict(why, strs(&texts));
        conflicts(why, path, strs(&texts));
    }
}

#[test]
fn odd_units_never_panic() {
    let wide = |key: &str| format!("  'größe.{key}→': {{ id: 'ß' }},\n");
    let (a, b, c) = (wide("ä"), wide("ö"), wide("ü"));
    let texts = sides(INTERFACE, [&[&a], &[&a, &b], &[&a, &c]]);
    let want = [[&a, &b, &c], [&a, &c, &b]].map(|e| registry(INTERFACE, &e.map(String::as_str)));
    clean("non-ASCII", "fields.ts", strs(&texts), [&want[0], &want[1]]);

    let empty = sides(INTERFACE, [&[], &[CITY], &[SIZE]]);
    let want = [[CITY, SIZE], [SIZE, CITY]].map(|e| registry(INTERFACE, &e));
    clean("empty object", "fields.ts", strs(&empty), [&want[0], &want[1]]);

    // Nothing but closers, before and after the literal: any outcome will do.
    let odd = ["}\n", "};\n})];,\n", "}\n\nexport const = {\n", "}\u{a0}→\n"];
    for (i, b) in odd.iter().enumerate() {
        for o in odd {
            let t = odd[(i + 1) % odd.len()];
            for above in ["", INTERFACE] {
                let texts = [b, o, t].map(|s| format!("{above}{s}"));
                merge("fields.ts", strs(&texts));
            }
        }
    }
}
