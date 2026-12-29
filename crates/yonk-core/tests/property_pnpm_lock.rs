//! Compare the YAML driver with an independent three-way merge of typed entry paths.
use proptest::{
    prelude::*,
    sample::Index,
    test_runner::{Config, RngSeed},
};
use std::collections::BTreeMap;
use yonk_core::structured::{self, Format, Structured};

const NAMES: [&str; 5] = ["a", "b", "c", "@s/d", "@s/e"];
const PROJECTS: [&str; 2] = [".", "packages/app"];
type Package = (&'static str, u8);
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
enum Path {
    Package(Package),
    Snapshot(Package),
    Import(&'static str, &'static str),
    Dependency(Package, &'static str),
}
use Path::*;
// Tokens distinguish package resolutions and importer specifiers. Snapshot
// dependencies have just a version, and snapshot presence has neither.
type Lock = BTreeMap<Path, (String, u8)>;

fn key(s: &str) -> String {
    if s.starts_with('@') {
        format!("'{s}'")
    } else {
        s.into()
    }
}

fn id((name, v): Package) -> String {
    key(&format!("{name}@{v}.0.0"))
}

fn render(lock: &Lock) -> String {
    let mut s=String::from("lockfileVersion: '9.0'\n\nsettings:\n  autoInstallPeers: true\n  excludeLinksFromLockfile: false\n\nimporters:\n");
    for project in PROJECTS {
        s += &format!("\n  {project}:");
        let mut deps = String::new();
        for (&path, (token, v)) in lock {
            if let Import(p, n) = path {
                if p != project {
                    continue;
                }
                deps += &format!(
                    "      {}:\n        specifier: ^{token}\n        version: {v}.0.0\n",
                    key(n)
                );
            }
        }
        append_deps(&mut s, &deps);
    }
    s += "\npackages:\n";
    for (&path, (token, _)) in lock {
        if let Package(k) = path {
            s += &format!(
                "\n  {}:\n    resolution: {{integrity: sha512-{token}}}\n",
                id(k)
            );
        }
    }
    s += "\nsnapshots:\n";
    for &path in lock.keys() {
        if let Snapshot(k) = path {
            s += &format!("\n  {}:", id(k));
            let mut deps = String::new();
            for (&path, (_, v)) in lock {
                if let Dependency(parent, n) = path {
                    if parent != k {
                        continue;
                    }
                    deps += &format!("      {}: {v}.0.0\n", key(n));
                }
            }
            append_deps(&mut s, &deps);
        }
    }
    s
}

fn append_deps(s: &mut String, deps: &str) {
    if deps.is_empty() {
        s.push_str(" {}\n")
    } else {
        s.push_str("\n    dependencies:\n");
        s.push_str(deps)
    }
}

#[derive(Debug, Clone, Copy)]
enum Edit {
    Add(bool),
    Remove,
    Retoken,
    Bump(bool),
    SetImport,
    DropImport,
    AddSnapshot,
    DropSnapshot,
    SetDep,
    DropDep,
}

fn edits() -> impl Strategy<Value = Vec<(Edit, Index, usize, u8)>> {
    use Edit::*;
    prop::collection::vec(
        (
            prop_oneof![
                any::<bool>().prop_map(Add),
                Just(Remove),
                Just(Retoken),
                any::<bool>().prop_map(Bump),
                Just(SetImport),
                Just(DropImport),
                Just(AddSnapshot),
                Just(DropSnapshot),
                Just(SetDep),
                Just(DropDep)
            ],
            any::<Index>(),
            0..NAMES.len(),
            1u8..=3,
        ),
        0..6,
    )
}

fn drop_snapshot(l: &mut Lock, k: Package) {
    l.remove(&Snapshot(k));
    l.retain(|p, _| !matches!(p,Dependency(parent,_) if *parent==k));
}

fn apply(mut l: Lock, side: char, changes: &[(Edit, Index, usize, u8)]) -> Lock {
    use Edit::*;
    for (i, &(edit, index, n, v)) in changes.iter().enumerate() {
        let token = format!("{side}{i}");
        let name = NAMES[n];
        let k = (name, v);
        let import = Import(PROJECTS[index.index(2)], name);
        let choices: Vec<_> = l
            .keys()
            .filter_map(|&p| match (edit, p) {
                (Remove | Retoken | Bump(_), Package(k)) if k.0 != "zz" => Some(k),
                (DropSnapshot | SetDep | DropDep, Snapshot(k)) if k.0 != "zz" => Some(k),
                _ => None,
            })
            .collect();
        match edit {
            Add(canon) => {
                l.insert(
                    Package(k),
                    (
                        if canon {
                            format!("canonical{n}v{v}")
                        } else {
                            token
                        },
                        0,
                    ),
                );
                l.entry(Snapshot(k)).or_default();
            }
            AddSnapshot => {
                l.entry(Snapshot(k)).or_default();
            }
            SetImport => {
                l.insert(import, (token, v));
            }
            DropImport => {
                l.remove(&import);
            }
            _ if choices.is_empty() => continue,
            _ => {
                let old = choices[index.index(choices.len())];
                match edit {
                    Retoken => {
                        l.insert(Package(old), (token, 0));
                    }
                    Remove | Bump(_) => {
                        l.remove(&Package(old));
                        drop_snapshot(&mut l, old);
                        if let Bump(update) = edit {
                            let next = if v == old.1 { v % 3 + 1 } else { v };
                            l.insert(Package((old.0, next)), (token, 0));
                            l.entry(Snapshot((old.0, next))).or_default();
                            if update {
                                for (&p, (_, version)) in &mut l {
                                    if matches!(p,Import(_,d)|Dependency(_,d) if (d,*version)==old)
                                    {
                                        *version = next;
                                    }
                                }
                            }
                        }
                    }
                    DropSnapshot => drop_snapshot(&mut l, old),
                    SetDep => {
                        l.insert(Dependency(old, name), (String::new(), v));
                    }
                    DropDep => {
                        l.remove(&Dependency(old, name));
                    }
                    _ => unreachable!(),
                }
            }
        }
    }
    l
}

fn base() -> impl Strategy<Value = Lock> {
    (1..=5usize, edits()).prop_map(|(count, changes)| {
        let mut l = Lock::new();
        for n in std::iter::once("zz").chain(NAMES[..count].iter().copied()) {
            l.insert(Package((n, 1)), (format!("base{n}"), 0));
            l.insert(Snapshot((n, 1)), Default::default());
            if n != "zz" {
                l.insert(Import(".", n), (format!("spec{n}"), 1));
            }
        }
        apply(l, 'b', &changes)
    })
}

fn flat_merge(b: &Lock, o: &Lock, t: &Lock) -> Option<Lock> {
    let mut m = Lock::new();
    for p in b.keys().chain(o.keys()).chain(t.keys()) {
        let (base, ours, theirs) = (b.get(p), o.get(p), t.get(p));
        let value = if ours == base {
            theirs
        } else if theirs == base || ours == theirs {
            ours
        } else {
            return None;
        };
        if let Some(value) = value {
            m.insert(*p, value.clone());
        }
    }
    // Trivial merges reproduce the edited input, including its broken references.
    if b == o || b == t || o == t {
        return Some(m);
    }
    for (&p, (_, v)) in &m {
        if matches!(p,Dependency(k,_) if !m.contains_key(&Snapshot(k))) {
            return None;
        }
        if let Import(_, n) | Dependency(_, n) = p {
            let resolves =
                |l: &Lock| l.contains_key(&Package((n, *v))) || l.contains_key(&Snapshot((n, *v)));
            if !resolves(&m) && (resolves(o) || resolves(t)) {
                return None;
            }
        }
    }
    Some(m)
}

fn merge(b: &str, o: &str, t: &str) -> Structured {
    structured::merge(Format::PnpmLock, b, o, t)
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
proptest! {
    #![proptest_config(config())]
    #[test]
    fn trivial_merges(base in base(), changes in edits()) {
        let x = render(&apply(base.clone(), 'o', &changes));
        let b = render(&base);
        for result in [merge(&b, &x, &b), merge(&b, &b, &x), merge(&b, &x, &x)] {
            prop_assert!(
                matches!(&result,Structured::Clean(s) if s==&x),
                "{result:?}"
            );
        }
    }

    #[test]
    fn preserves_entries(base in base(), left in edits(), right in edits()) {
        let ours = apply(base.clone(), 'o', &left);
        let theirs = apply(base.clone(), 't', &right);
        let (b, o, t) = (render(&base), render(&ours), render(&theirs));
        let forward = merge(&b, &o, &t);
        let reverse = merge(&b, &t, &o);
        prop_assert_eq!(
            matches!(forward, Structured::Conflict(_)),
            matches!(reverse, Structured::Conflict(_))
        );
        for result in [forward, reverse] {
            match result {
                Structured::Clean(s) => {
                    let expected = flat_merge(&base, &ours, &theirs);
                    prop_assert!(expected.is_some(), "false clean: {s}");
                    prop_assert_eq!(Some(s), expected.as_ref().map(render));
                }
                Structured::Conflict(_) => (),
                Structured::Unsupported => prop_assert!(false, "unsupported generated lock"),
            }
        }
    }

    #[test]
    fn divergent_resolution(mut b in base(), n in 0..5usize, v in 1u8..=3) {
        let p = Package((NAMES[n], v));
        b.insert(p, ("original".into(), 0));
        let base = render(&b);
        b.insert(p, ("ours".into(), 0));
        let ours = render(&b);
        b.insert(p, ("theirs".into(), 0));
        prop_assert!(matches!(
            merge(&base, &ours, &render(&b)),
            Structured::Conflict(_)
        ));
    }

    #[test]
    fn malformed(base in base(), changes in edits(), i in any::<Index>(), j in any::<Index>(), c in prop::sample::select(" :-'\n\r#{}@\t".chars().collect::<Vec<_>>())) {
        let x = render(&apply(base.clone(), 'o', &changes));
        let b = render(&base);
        let pos = i.index(x.len());
        let mut inserted = x.clone();
        inserted.insert(pos, c);
        let mut lines: Vec<_> = x.split_inclusive('\n').collect();
        let (a, d) = (i.index(lines.len()), j.index(lines.len()));
        lines.swap(a, d);
        let swapped = lines.concat();
        lines.swap(a, d);
        lines.insert(a, lines[a]);
        for v in [
            x[..pos].to_owned(),
            inserted,
            swapped,
            lines.concat(),
            format!("{x}\n\n"),
        ] {
            merge(&v, &b, &b);
            merge(&b, &b, &v);
            merge(&b, &v, &x);
            if let Structured::Clean(s) = merge(&b, &v, &b) {
                prop_assert_eq!(s, v);
            }
        }
    }
}
