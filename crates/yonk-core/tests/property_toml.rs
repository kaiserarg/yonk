use proptest::{
    prelude::*,
    sample::Index,
    test_runner::{Config, RngSeed},
};
use std::{
    collections::{BTreeMap, BTreeSet},
    path::Path,
};
use yonk_core::{
    line::{merge_lines_with_options, Labels},
    merge::{merge_files, merge_files_report, MergeOutcome},
    structured::{self, Format, Structured},
};

fn effective(b: &str, o: &str, t: &str) -> [Option<String>; 2] {
    let opts = Default::default();
    let direct = match structured::merge(Format::Toml, b, o, t) {
        Structured::Clean(s) => Some(s),
        Structured::Conflict(_) => None,
        Structured::Unsupported => {
            let m = merge_lines_with_options(b, o, t, &Labels::default(), &opts);
            m.is_clean().then_some(m.text)
        }
    };
    let driver =
        match merge_files(Path::new("pyproject.toml"), b, o, t, &Default::default()).unwrap() {
            MergeOutcome::Clean(s) => Some(s),
            MergeOutcome::Conflict { .. } => None,
        };
    [direct, driver]
}

const ROOT: [&str; 6] = ["r0", "r1", "d.x0", "d.x1", r#""q.0""#, r#""q.1""#];
const TABLES: [&str; 5] = ["[t0]", "[t1]", "[t0.s]", "[t1.s]", r#"["t q"]"#];
#[derive(Clone)]
struct Entry {
    key: &'static str,
    value: String,
    prefix: String,
    members: Vec<Entry>,
}
impl Entry {
    fn new(key: &'static str, token: String, style: u8) -> Self {
        let mut prefix = String::new();
        if style & 1 != 0 {
            prefix.push('\n')
        }
        if style & 2 != 0 {
            prefix += &format!("# {token}\n")
        }
        Self {
            key,
            value: token,
            prefix,
            members: vec![],
        }
    }
    fn render(&self, s: &mut String) {
        *s += &self.prefix;
        if self.key.starts_with('[') {
            *s += self.key;
            s.push('\n');
            for m in &self.members {
                m.render(s)
            }
        } else {
            *s += &format!("{} = \"{}\"\n", self.key, self.value);
        }
    }
}

#[derive(Clone)]
struct Doc {
    root: Vec<Entry>,
    tables: Vec<Entry>,
    run_at: usize,
    bin: [String; 2],
    arr: Vec<String>,
}
type Edit = (u8, Index, Index, u8);
fn edits() -> impl Strategy<Value = Vec<Edit>> {
    prop::collection::vec((0..10u8, any::<Index>(), any::<Index>(), any::<u8>()), 0..9)
}
fn toggle(entries: &mut Vec<Entry>, key: &'static str, token: String, style: u8) {
    if let Some(i) = entries.iter().position(|e| e.key == key) {
        entries.remove(i);
    } else {
        entries.push(Entry::new(key, token, style))
    }
}
impl Doc {
    fn base(style: u32) -> Self {
        let entry = |key, i: usize| Entry::new(key, format!("b{i}"), (style >> (2 * i)) as u8);
        let mut tables = vec![
            entry(TABLES[0], 4),
            entry(TABLES[2], 5),
            entry(TABLES[4], 6),
        ];
        for (i, t) in tables.iter_mut().enumerate() {
            t.members = vec![entry("k0", 7 + 2 * i), entry("k1", 8 + 2 * i)];
        }
        Self {
            root: vec![entry(ROOT[0], 0), entry(ROOT[2], 1), entry(ROOT[4], 2)],
            tables,
            run_at: style as usize % 4,
            bin: ["bin0".into(), "bin1".into()],
            arr: vec!["a0".into(), "a1".into()],
        }
    }
    fn edited(mut self, side: char, edits: Vec<Edit>) -> String {
        for (i, (op, a, b, style)) in edits.into_iter().enumerate() {
            let tok = format!("{side}{i}");
            match op {
                0 => toggle(&mut self.root, ROOT[a.index(ROOT.len())], tok, style),
                1 => toggle(&mut self.tables, TABLES[a.index(TABLES.len())], tok, style),
                2 if !self.tables.is_empty() => {
                    let j = a.index(self.tables.len());
                    toggle(
                        &mut self.tables[j].members,
                        ["k0", "k1", "k2"][b.index(3)],
                        tok,
                        style,
                    )
                }
                3 | 4 => {
                    let entries = if op == 3 {
                        &mut self.root
                    } else {
                        &mut self.tables
                    };
                    if !entries.is_empty() {
                        let n = entries.len();
                        entries.swap(a.index(n), b.index(n))
                    }
                }
                5 => self.arr.push(tok),
                6 if !self.arr.is_empty() => {
                    self.arr.remove(a.index(self.arr.len()));
                }
                7 => self.bin[a.index(2)] = tok,
                _ => {
                    let mut entries: Vec<_> = if op == 8 && style % 2 == 0 {
                        self.tables.iter_mut().collect()
                    } else {
                        self.root
                            .iter_mut()
                            .chain(self.tables.iter_mut().flat_map(|t| &mut t.members))
                            .collect()
                    };
                    if !entries.is_empty() {
                        let j = a.index(entries.len());
                        let e = &mut entries[j];
                        if op == 8 {
                            e.prefix = if e.prefix.contains('#') {
                                String::new()
                            } else {
                                format!("# {tok}\n")
                            }
                        } else {
                            e.value = tok
                        }
                    }
                }
            }
        }
        self.render()
    }
    fn render(&self) -> String {
        let mut s = String::from("pin = \"pin\"\n");
        for e in &self.root {
            e.render(&mut s)
        }
        s += "arr = [\n";
        for v in &self.arr {
            s += &format!("  \"{v}\",\n")
        }
        s += "]\n";
        for i in 0..=self.tables.len() {
            if i == self.run_at.min(self.tables.len()) {
                for v in &self.bin {
                    s += &format!("[[bin]]\nname = \"{v}\"\n")
                }
            }
            if let Some(t) = self.tables.get(i) {
                t.render(&mut s)
            }
        }
        s
    }
}

// Flatten table headers, members, individual array tokens and bin positions.
// A duplicate path or a detached comment makes a clean output invalid.
type Map = BTreeMap<String, (String, Option<String>)>;
fn semantics(s: &str) -> Option<(Map, Vec<String>)> {
    let mut order = Vec::new();
    let mut out = Map::new();
    let mut table = "";
    let mut comment = None;
    let mut lines = s.lines();
    let mut bins = 0;
    while let Some(line) = lines.next() {
        if line.is_empty() {
            continue;
        }
        if line.starts_with('#') {
            if comment.replace(line.to_owned()).is_some() {
                return None;
            }
            continue;
        }
        let (key, value) = if line == "[[bin]]" {
            table = line;
            bins += 1;
            (format!("bin{bins}"), lines.next()?.strip_prefix("name = ")?)
        } else if TABLES.contains(&line) {
            table = line;
            (line.to_owned(), "")
        } else if line == "arr = [" && table.is_empty() {
            loop {
                let l = lines.next()?;
                if l == "]" {
                    break;
                }
                let v = l.strip_prefix("  \"")?.strip_suffix("\",")?;
                out.insert(format!("arr/{v}"), (String::new(), None))
                    .is_none()
                    .then_some(())?;
            }
            ("arr".into(), "")
        } else {
            let (k, v) = line.split_once(" = ")?;
            (format!("{table}/{k}"), v)
        };
        order.push(key.clone());
        if out
            .insert(key, (value.to_owned(), comment.take()))
            .is_some()
        {
            return None;
        }
    }
    (comment.is_none() && bins == 2 && s.ends_with('\n')).then_some((out, order))
}
fn choose<T: Eq>(b: T, o: T, t: T) -> Option<T> {
    if o == b {
        Some(t)
    } else if t == b || o == t {
        Some(o)
    } else {
        None
    }
}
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
// A move reverses relative order with at least one other surviving key.
fn moved(key: &str, base: &[String], side: &[String]) -> bool {
    let before = |keys: &[String]| {
        keys.iter()
            .take_while(|k| *k != key)
            .cloned()
            .collect::<BTreeSet<_>>()
    };
    let (a, b) = (before(base), before(side));
    a.symmetric_difference(&b)
        .any(|k| base.contains(k) && side.contains(k))
}

// Only move/delete still needs an exception to the driver oracle.
fn known_driver_case(base: &str, ours: &str, theirs: &str) -> bool {
    let [(b, bo), (o, oo), (t, to)] = [base, ours, theirs].map(|s| semantics(s).unwrap());
    [(&o, &oo, &t), (&t, &to, &o)]
        .iter()
        .any(|(side, order, other)| {
            b.keys()
                .filter(|k| side.contains_key(*k) && !other.contains_key(*k))
                .any(|k| moved(k, &bo, order))
        })
}

fn expected(base: &str, ours: &str, theirs: &str) -> Option<Map> {
    let [b, o, t] = [base, ours, theirs].map(|s| semantics(s).unwrap().0);
    let mut out = Map::new();
    for k in b
        .keys()
        .chain(o.keys())
        .chain(t.keys())
        .collect::<BTreeSet<_>>()
    {
        let [bv, ov, tv] = [&b, &o, &t].map(|m| m.get(k).map(|x| &x.0));
        let [bc, oc, tc] = [&b, &o, &t].map(|m| m.get(k).and_then(|x| x.1.as_ref()));
        let c = choose(bc, oc, tc)?;
        if let Some(v) = choose(bv, ov, tv)? {
            out.insert(k.clone(), (v.clone(), c.cloned()));
        } else if c.is_some() {
            return None;
        }
    }
    for key in out.keys() {
        if let Some((header, _)) = key.split_once('/') {
            if header.starts_with('[') && !out.contains_key(header) {
                return None;
            }
        }
    }
    Some(out)
}

proptest! {
    #![proptest_config(config())]
    #[test]
    fn trivial_merges(style in any::<u32>(), e in edits()) {
        let d = Doc::base(style);
        let b = d.render();
        let x = d.edited('x', e);
        for (o, t) in [(&x, &b), (&b, &x), (&x, &x)] {
            for result in effective(&b, o, t) {
                prop_assert_eq!(result.as_ref(), Some(&x));
            }
        }
    }

    #[test]
    fn preserves_entries_and_comments_under_swap(style in any::<u32>(), left in edits(), right in edits()) {
        let d = Doc::base(style);
        let b = d.render();

        let o = d.clone().edited('o', left);
        let t = d.edited('t', right);
        let want = expected(&b, &o, &t);
        let forward = effective(&b, &o, &t);
        let reverse = effective(&b, &t, &o);
        for (i, (f, r)) in forward.iter().zip(&reverse).enumerate() {
            prop_assert_eq!(f.is_some(), r.is_some(), "{}---\n{}---\n{}", b, o, t);
            for (result, ours, theirs) in [(f, &o, &t), (r, &t, &o)] {
                let Some(s) = result else { continue };
                let got = semantics(s).map(|(m, _)| m);
                prop_assert!(got.is_some());
                if i == 1 && forward[0].is_none() && got != want {
                    let report = merge_files_report(
                        Path::new("pyproject.toml"),
                        &b,
                        ours,
                        theirs,
                        &Default::default(),
                    )
                    .unwrap();
                    prop_assert!(report.config_clash.is_some());
                    prop_assert!(known_driver_case(&b,&o,&t), "{}---\n{}---\n{}=>\n{}", b,o,t,s);
                } else {
                    prop_assert_eq!(&got, &want, "{}---\n{}---\n{}=>\n{}", b, o, t, s);
                }
            }
        }
    }

    #[test]
    fn malformed(style in any::<u32>(), e in edits(), cut in any::<Index>(), junk in ".{0,24}") {
        let b = Doc::base(style).edited('x', e);
        let truncated = &b[..b
            .char_indices()
            .nth(cut.index(b.chars().count()))
            .unwrap()
            .0];
        for v in [
            truncated.to_string(),
            format!("{truncated}{junk}é"),
            format!("{b}bad = \"\"\""),
            format!("{b}bad = '''"),
            format!("{b}bad = ["),
            b.replace('\n', "\r\n"),
        ] {
            for (base, o, t) in [(&b, &v, &b), (&b, &b, &v), (&b, &v, &v), (&v, &b, &b)] {
                for s in effective(base, o, t).into_iter().flatten() {
                    prop_assert_eq!(&s, if base == &v { &b } else { &v });
                }
            }
            effective(&b, &v, &junk);
            effective(&v, &junk, &b);
            effective(&junk, &b, &v);
        }
    }

}

#[test]
fn divergent_entry() {
    for entry in [
        "r",
        "d.x",
        "\"q.0\"",
        "[t]\nk",
        "[t.s]\nk",
        "[[bin]]\nname",
        "arr",
        "comment",
    ] {
        let render = |v: &str| {
            format!(
                "pin = \"pin\"\n{}",
                match entry {
                    "arr" => format!("arr = [\n  \"{v}\",\n]\n"),
                    "comment" => format!("# {v}\n[t]\nk = 0\n"),
                    _ => format!("{entry} = \"{v}\"\n"),
                }
            )
        };
        for (o, t) in [("o", "t"), ("t", "o")] {
            assert_eq!(
                effective(&render("b"), &render(o), &render(t)),
                [None, None],
                "{entry}"
            );
        }
    }
}

// Git accepts the moved edit as an insertion, silently undoing the deletion.
#[test]
fn moved_member_changed_and_deleted() {
    let b = "[t]\nk0 = 0\nk1 = 1\n";
    let o = "[t]\nk1 = 1\nk0 = 2\n";
    let t = "[t]\nk1 = 1\n";
    for (left, right) in [(o, t), (t, o)] {
        assert!(matches!(
            structured::merge(Format::Toml, b, left, right),
            Structured::Conflict(_)
        ));
        let report =
            merge_files_report(Path::new("Cargo.toml"), b, left, right, &Default::default())
                .unwrap();
        assert!(report.outcome.conflicts() > 0);
        assert!(report.refused_clean);
        assert_eq!(report.config_clash, None);
        assert_eq!(report.config_break, None);
        assert_eq!(report.breaks, 0);
        assert!(report
            .outcome
            .text()
            .lines()
            .next()
            .unwrap()
            .contains("restores TOML key `t.k0`"));
    }
}

#[test]
fn table_deleted_and_member_added() {
    for (b, o, t) in [
        ("[t]\nk0 = 0\n[u]\n", "[u]\n", "[t]\nk0 = 0\nk1 = 1\n[u]\n"),
        (
            "[t]\nk0 = 0\n\n[u]\n",
            "\n[u]\n",
            "[t]\nk0 = 0\n\nk1 = 1\n[u]\n",
        ),
    ] {
        for (left, right) in [(o, t), (t, o)] {
            assert!(matches!(
                structured::merge(Format::Toml, b, left, right),
                Structured::Conflict(_)
            ));
            let report =
                merge_files_report(Path::new("Cargo.toml"), b, left, right, &Default::default())
                    .unwrap();
            assert!(report.outcome.conflicts() > 0 && report.config_clash.is_none());
        }
    }
}
