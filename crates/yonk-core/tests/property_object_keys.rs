//! Check object merges against an independent per-key model.
use proptest::{strategy::ValueTree, test_runner::TestRunner};
use std::path::Path;
use yonk_core::{line, merge_files, MergeOptions, MergeOutcome};

use proptest::{
    prelude::*,
    test_runner::{Config, RngSeed},
};

fn config() -> Config {
    let env = Config::default();
    Config {
        cases: env.cases.max(256),
        rng_seed: match env.rng_seed {
            RngSeed::Random => RngSeed::Fixed(0x594f_4e4b),
            fixed => fixed,
        },
        failure_persistence: None,
        ..env
    }
}
use std::collections::BTreeMap;
const PATHS: [&str; 3] = ["x.ts", "x.js", "x.py"];
#[derive(Clone, Debug, PartialEq)]
enum Value {
    Scalar(u32),
    Call(u32),
    Nested([u32; 4]),
    Extra,
}
#[derive(Clone, Debug)]
struct Entry {
    key: &'static str,
    quoted: bool,
    value: Value,
}
type Rows = Vec<Entry>;
#[derive(Debug, Clone)]
struct Case {
    path: &'static str,
    rows: [Rows; 3],
    multi: bool,
    comma: bool,
    flip: u8,
}
fn key(k: &str, q: bool, py: bool) -> String {
    if (q || py) && k != "1" {
        format!("'{k}'")
    } else {
        k.into()
    }
}
fn value(v: &Value, py: bool, sep: &str) -> String {
    match v {
        Value::Scalar(n) => n.to_string(),
        Value::Call(n) => format!("f({n})"),
        Value::Nested(ns) => {
            let fields = ["h", "p", "u", "v"]
                .iter()
                .zip(ns)
                .map(|(k, n)| format!("{}: {n}", key(k, false, py)))
                .collect::<Vec<_>>()
                .join(&format!(",{sep}"));
            format!("{{{sep}{fields}{sep}}}")
        }
        Value::Extra => String::new(),
    }
}
impl Case {
    fn files(&self) -> [String; 3] {
        let py = self.path == "x.py";
        std::array::from_fn(|i| {
            let multi = self.multi ^ (self.flip == i as u8 && i != 0);
            let sep = if multi { "\n  " } else { " " };
            let mut parts = vec![];
            for e in &self.rows[i] {
                let s = match e.key {
                    "spread" => if py { "**d" } else { "...d" }.into(),
                    "computed" => if py { "K: 0" } else { "[K]: 0" }.into(),
                    "method" => "go() {}".into(),
                    "comment" => {
                        parts.push(if py { "\n# note\n" } else { "\n// note\n" }.to_string());
                        continue;
                    }
                    k => format!("{}: {}", key(k, e.quoted, py), value(&e.value, py, sep)),
                };
                parts.push(s);
            }
            let mut body = parts.join(&format!(",{sep}")).replace("note\n,", "note\n");
            if self.comma
                && !body.ends_with("note\n")
                && self.rows[i].iter().any(|e| e.key != "comment")
            {
                body.push(',');
            }
            let obj = format!("{{{sep}{body}{sep}}}");
            if py {
                format!("x = {obj}\ndef after(): pass\n")
            } else {
                format!("const x = {obj};\nfunction after() {{}}\n")
            }
        })
    }
}
fn entry(k: &'static str, n: u32, r: u8) -> Entry {
    Entry {
        key: k,
        quoted: r & 4 != 0,
        value: match r % 3 {
            0 => Value::Scalar(n),
            1 => Value::Call(n),
            _ => Value::Nested([n; 4]),
        },
    }
}
fn cases(moves: bool, extras: bool) -> impl Strategy<Value = Case> {
    (
        prop::sample::select(PATHS.to_vec()),
        prop::collection::vec(any::<[u8; 3]>(), 0..=6),
        any::<[u8; 6]>(),
        any::<bool>(),
        any::<bool>(),
    )
        .prop_map(move |(path, seeds, r, multi, comma)| {
            let mut rows: [Rows; 3] = Default::default();
            for (i, s) in seeds.iter().enumerate() {
                let e = entry(["a", "b", "1", "c", "d", "e"][i], i as u32, s[0]);
                rows[0].push(e.clone());
                for j in 1..3 {
                    let mut v = e.clone();
                    match s[j] % 5 {
                        0 => continue,
                        1 | 2 => {
                            let n = (10 * j + i) as u32;
                            if let Value::Nested(ns) = &mut v.value {
                                ns[(s[j] / 5 % 4) as usize] = n
                            } else {
                                v = entry(e.key, n, s[j])
                            }
                        }
                        _ => (),
                    }
                    rows[j].push(v);
                }
            }
            if extras {
                let k = match r[3] % 6 {
                    0 => "spread",
                    1 => "computed",
                    2 if path != "x.py" => "method",
                    3 => "comment",
                    4 => "dup",
                    _ => "",
                };
                if !k.is_empty() {
                    for (i, row) in rows.iter_mut().enumerate() {
                        if r[4] % 3 != 0 && i != usize::from(r[4] % 3) {
                            continue;
                        }
                        let pos = r[5] as usize % (row.len() + 1);
                        if k == "dup" {
                            row.splice(pos..pos, [entry(k, 7, 0), entry(k, 8, 0)]);
                        } else {
                            row.insert(
                                pos,
                                Entry {
                                    key: k,
                                    quoted: false,
                                    value: Value::Extra,
                                },
                            )
                        }
                    }
                }
            }
            for j in 1..3 {
                let row = &mut rows[j];
                let n = r[j] as usize;
                if moves && !row.is_empty() && n % 2 == 0 {
                    let e = row.remove(n % row.len());
                    row.insert(n / 7 % (row.len() + 1), e);
                }
                if n % 3 != 0 {
                    row.insert(
                        n / 3 % (row.len() + 1),
                        entry(
                            if n % 3 == 1 {
                                "x"
                            } else if j == 1 {
                                "y"
                            } else {
                                "z"
                            },
                            30 + j as u32,
                            r[j],
                        ),
                    );
                }
            }
            Case {
                path,
                rows,
                multi,
                comma,
                flip: r[0] % 12,
            }
        })
}
fn merge(path: &str, [b, o, t]: [&str; 3]) -> MergeOutcome {
    merge_files(Path::new(path), b, o, t, &MergeOptions::default()).unwrap()
}
fn read(text: &str) -> Vec<(String, String)> {
    let compact: String = text
        .lines()
        .filter(|l| !l.trim_start().starts_with("#") && !l.trim_start().starts_with("//"))
        .collect::<String>()
        .replace([' ', '\'', '"'], "");
    let mut depth = 0;
    let mut start = 0;
    let mut out = vec![];
    for (i, c) in compact.char_indices() {
        if depth == 1 && matches!(c, ',' | '}') {
            let part = &compact[start..i];
            if !part.is_empty() {
                let (k, v) = part.split_once(':').unwrap_or((part, ""));
                out.push((
                    match k {
                        "**d" | "...d" => "spread",
                        "K" | "[K]" => "computed",
                        "go(){}" => "method",
                        _ => k,
                    }
                    .into(),
                    v.into(),
                ));
            }
            start = i + 1;
        }
        match c {
            '{' => {
                if depth == 0 {
                    start = i + 1
                }
                depth += 1
            }
            '}' => {
                depth -= 1;
                if depth == 0 {
                    return out;
                }
            }
            _ => (),
        }
    }
    panic!("missing object {text}")
}
fn model(c: &Case) -> Option<BTreeMap<String, String>> {
    let mut want = BTreeMap::new();
    for e in c.rows.iter().flatten() {
        let k = e.key;
        if matches!(k, "comment" | "dup") {
            continue;
        }
        let [b, o, t] = c
            .rows
            .each_ref()
            .map(|r| r.iter().find(|e| e.key == k).map(|e| &e.value));
        let merged;
        let result = if o == t || t == b {
            o
        } else if o == b {
            t
        } else if let (Some(Value::Nested(x)), Some(Value::Nested(y)), Some(Value::Nested(z))) =
            (b, o, t)
        {
            let mut ns = *x;
            for i in 0..4 {
                ns[i] = if y[i] == z[i] || z[i] == x[i] {
                    y[i]
                } else if y[i] == x[i] {
                    z[i]
                } else {
                    return None;
                };
            }
            merged = Value::Nested(ns);
            Some(&merged)
        } else {
            return None;
        };
        if let Some(v) = result {
            want.insert(
                k.into(),
                if k == "computed" {
                    "0".into()
                } else {
                    value(v, false, "").replace(' ', "")
                },
            );
        }
    }
    Some(want)
}
fn check(c: &Case) {
    let files = c.files();
    let [b, o, t] = files.each_ref().map(String::as_str);
    let m = merge(c.path, [b, o, t]);
    let rev = merge(c.path, [b, t, o]);
    assert_eq!(m.conflicts() == 0, rev.conflicts() == 0);
    for result in [m, rev] {
        if let MergeOutcome::Clean(text) = result {
            let mut got = read(&text);
            let count = got.iter().filter(|(k, _)| k == "dup").count();
            assert!(count <= 2);
            got.retain(|(k, _)| k != "dup");
            let want = model(c).expect("divergent key merged cleanly");
            assert_eq!(got.len(), want.len(), "{text}");
            assert_eq!(got.into_iter().collect::<BTreeMap<_, _>>(), want, "{text}");
        }
    }
}
proptest! {
    #![proptest_config(config())]
    #[test]
    fn plain_keys_match_the_model(c in cases(false,false)) {
        check(&c)
    }
    #[test]
    fn moves_never_duplicate_or_drop(c in cases(true,true)) {
        check(&c)
    }
    #[test]
    fn identities_and_swap(c in cases(true,true)) {
        let files = c.files();
        let [b, o, t] = files.each_ref().map(String::as_str);
        for x in [o, t] {
            for args in [[b, x, b], [b, b, x], [b, x, x]] {
                let m = merge(c.path, args);
                prop_assert_eq!(m.conflicts(), 0);
                prop_assert_eq!(m.text(), x);
            }
        }
        check(&c);
    }
    #[test]
    fn divergent_key_never_clean(mut c in cases(true,true),mode in 0..3u8,pos in any::<u8>()) {
        for (i, row) in c.rows.iter_mut().enumerate() {
            if (mode == 0 && i == 0) || (mode == 1 && i == 1) {
                continue;
            }
            let at = if i == 2 {
                row.len()
            } else {
                pos as usize % (row.len() + 1)
            };
            row.insert(
                at,
                entry("shared", 50 + i as u32, if i == 2 { 12 } else { 0 }),
            );
        }
        let files = c.files();
        let [b, o, t] = files.each_ref().map(String::as_str);
        for args in [[b, o, t], [b, t, o]] {
            let m = merge(c.path, args);
            prop_assert!(m.conflicts() > 0, "{}", m.text());
        }
    }
    #[test]
    fn order_kept_with_spread_or_computed(mut c in cases(false,false),spread in any::<bool>(),mv in any::<bool>(),pos in any::<u8>()) {
        for row in &mut c.rows {
            row.insert(
                if pos % 2 == 0 { 0 } else { row.len() },
                Entry {
                    key: if spread { "spread" } else { "computed" },
                    value: Value::Extra,
                    quoted: false,
                },
            );
        }
        if mv {
            c.rows[1].rotate_left(1);
        }
        let files = c.files();
        if let MergeOutcome::Clean(text) = merge(c.path, files.each_ref().map(String::as_str)) {
            let got = read(&text);
            let want = model(&c).unwrap();
            for row in &c.rows[1..=if mv { 1 } else { 2 }] {
                let expected: Vec<_> = row
                    .iter()
                    .map(|e| e.key)
                    .filter(|k| want.contains_key(*k))
                    .collect();
                let actual: Vec<_> = got
                    .iter()
                    .map(|(k, _)| k.as_str())
                    .filter(|k| expected.contains(k))
                    .collect();
                prop_assert_eq!(actual, expected, "{}", text);
            }
        }
    }
    #[test]
    fn damaged_inputs(c in cases(true,true),cuts in any::<[u16;3]>()) {
        let mut files = c.files();
        for (s, n) in files.iter_mut().zip(cuts) {
            let at = n as usize % (s.len() + 1);
            if n % 2 == 0 {
                s.truncate(at)
            } else {
                s.insert_str(at, "é\r\n/*'\"]}(")
            }
        }
        merge(c.path, files.each_ref().map(String::as_str));
    }
}
#[test]
fn generator_reaches_the_merger() {
    let mut runner = TestRunner::new(config());
    for path in PATHS {
        let mut hits = [0; 2];
        for i in 0..256 {
            let mut c = cases(false, false).new_tree(&mut runner).unwrap().current();
            c.path = path;
            c.multi = i % 2 == 0;
            c.flip = 0;
            let files = c.files();
            let [b, o, t] = files.each_ref().map(String::as_str);
            if !line::merge_lines(b, o, t, &Default::default()).is_clean()
                && merge(path, [b, o, t]).conflicts() == 0
            {
                hits[i % 2] += 1
            }
        }
        assert!(
            hits.iter().sum::<usize>() >= 10 && hits[0] > 0,
            "{path} {hits:?}"
        );
    }
}
