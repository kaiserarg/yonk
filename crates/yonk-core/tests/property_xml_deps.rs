//! Compare XML dependency merges with a model keyed by unique numeric IDs.
use proptest::{
    prelude::*,
    test_runner::{Config, RngSeed, TestCaseResult, TestRunner},
};
use yonk_core::structured::{
    merge, Format,
    Structured::{self, *},
};

fn runner() -> TestRunner {
    let env = Config::default();
    TestRunner::new(Config {
        cases: env.cases.max(256),
        rng_seed: match env.rng_seed {
            RngSeed::Random => RngSeed::Fixed(0x594f_4e4b),
            fixed => fixed,
        },
        failure_persistence: None,
        ..env
    })
}

#[derive(Clone, Copy, Debug)]
enum Kind {
    Pom,
    Csproj,
}
#[derive(Clone, Copy, Debug)]
enum Op {
    Keep,
    Remove(usize),
    Bump(usize, u8),
    Add {
        pos: usize,
        version: u8,
        shared: bool,
        lower: bool,
        steal: bool,
    },
}
fn op() -> impl Strategy<Value = Op> {
    let add = (
        0usize..7,
        1u8..=3,
        any::<bool>(),
        any::<bool>(),
        any::<bool>(),
    )
        .prop_map(|(pos, version, shared, lower, steal)| Op::Add {
            pos,
            version,
            shared,
            lower,
            steal,
        });
    prop_oneof![
        1 => Just(Op::Keep),
        1 => (0usize..6).prop_map(Op::Remove),
        1 => (0usize..6, 1u8..=3).prop_map(|(i, v)| Op::Bump(i, v)),
        3 => add,
    ]
}
// Per-entry flags for leading comment and child Version, then one edit per side.
type RegionSpec = (Vec<(bool, bool)>, Op, Op);

#[derive(Debug)]
struct Spec {
    kind: Kind,
    crlf: bool,
    regions: Vec<RegionSpec>,
}
fn specs() -> impl Strategy<Value = Spec> {
    (
        prop_oneof![Just(Kind::Pom), Just(Kind::Csproj)],
        any::<bool>(),
        prop::collection::vec(
            (
                prop::collection::vec(any::<(bool, bool)>(), 1..=6),
                op(),
                op(),
            ),
            1..=2,
        ),
    )
        .prop_map(|(kind, crlf, regions)| Spec {
            kind,
            crlf,
            regions,
        })
}

type Region = Vec<(usize, String)>;
impl Spec {
    fn region(&self, r: usize, flags: &[(bool, bool)], op: Op, fresh: usize) -> Region {
        let mut entries = Vec::new();
        let mut add = None;
        if let Op::Add {
            pos,
            version,
            shared,
            lower,
            steal,
        } = op
        {
            add = Some((
                pos % (flags.len() + 1),
                if shared { 900 + r } else { fresh + r },
                version,
                lower,
                steal,
            ));
        }
        for i in 0..=flags.len() {
            let id = 10 * r + i;
            let mut comment = if flags.get(i).is_some_and(|f| f.0) {
                format!("  <!-- c{id} -->\n")
            } else {
                String::new()
            };
            if let Some((_, n, v, lower, steal)) = add.filter(|a| a.0 == i) {
                let prefix = if steal {
                    std::mem::take(&mut comment)
                } else {
                    String::new()
                };
                entries.push((n, self.entry(n, v, lower, false, prefix)));
            }
            let Some(&(_, child)) = flags.get(i) else {
                break;
            };
            let v = match op {
                Op::Remove(j) if flags.len() > 1 && i == j % flags.len() => continue,
                Op::Bump(j, v) if i == j % flags.len() => v,
                _ => 0,
            };
            entries.push((id, self.entry(id, v, false, child, comment)));
        }
        entries
    }
    fn entry(&self, n: usize, v: u8, lower: bool, child: bool, prefix: String) -> String {
        let p = if lower { 'p' } else { 'P' };
        match self.kind {
            Kind::Pom => format!(
                "{prefix}  <dependency>\n    <groupId>g{n}</groupId>\n    <artifactId>a{n}</artifactId>\n    <version>{n}.{v}</version>\n  </dependency>\n"
            ),
            Kind::Csproj if child => format!(
                "{prefix}  <PackageReference Include=\"{p}{n}\">\n    <Version>{n}.{v}</Version>\n  </PackageReference>\n"
            ),
            Kind::Csproj => format!(
                "{prefix}  <PackageReference Include=\"{p}{n}\" Version=\"{n}.{v}\" />\n"
            ),
        }
    }

    fn file(&self, regions: &[Region]) -> String {
        let (start, tag, end) = match self.kind {
            Kind::Pom => (
                "<project>\n<modelVersion>4.0.0</modelVersion>\n",
                "dependencies",
                "</project>\n",
            ),
            Kind::Csproj => (
                "<Project Sdk=\"Microsoft.NET.Sdk\">\n",
                "ItemGroup",
                "<ItemGroup>\n  <Compile Include=\"a.cs\" />\n</ItemGroup>\n</Project>\n",
            ),
        };
        let mut s = start.to_owned();
        for (i, region) in regions.iter().enumerate() {
            let managed = matches!(self.kind, Kind::Pom) && i == 0 && regions.len() == 2;
            if managed {
                s.push_str("<dependencyManagement>\n");
            }
            s += &format!("<{tag}>\n");
            for (_, text) in region {
                s += text;
            }
            s += &format!("</{tag}>\n");
            if managed {
                s.push_str("</dependencyManagement>\n");
            }
        }
        s += end;
        if self.crlf {
            s.replace('\n', "\r\n")
        } else {
            s
        }
    }
    fn side(&self, side: usize) -> Vec<Region> {
        self.regions
            .iter()
            .enumerate()
            .map(|(r, (flags, o, t))| self.region(r, flags, [Op::Keep, *o, *t][side], 100 * side))
            .collect()
    }
}

fn lookup(region: &Region, key: usize) -> Option<&String> {
    region.iter().find(|e| e.0 == key).map(|e| &e.1)
}
fn expected(b: &Region, o: &Region, t: &Region) -> Option<Region> {
    let mut result = Vec::new();
    let keys = b
        .iter()
        .chain(o)
        .chain(t)
        .map(|e| e.0)
        .collect::<std::collections::BTreeSet<_>>();
    for k in keys {
        let (base, ours, theirs) = (lookup(b, k), lookup(o, k), lookup(t, k));
        let value = match (ours != base, theirs != base) {
            (true, true) if ours != theirs => return None,
            (true, _) => ours,
            _ => theirs,
        };
        if let Some(text) = value {
            result.push((k, text.clone()));
        }
    }
    Some(result)
}
fn xml(b: &str, o: &str, t: &str) -> Structured {
    merge(Format::XmlDeps, b, o, t)
}

#[test]
fn clean_cases() {
    runner()
        .run(&specs(), |spec| {
            let [b, o, t] = [0, 1, 2].map(|i| spec.side(i));
            let [base, ours, theirs] = [&b, &o, &t].map(|s| spec.file(s));
            for x in [&ours, &theirs] {
                for result in [xml(&base, x, &base), xml(&base, &base, x), xml(&base, x, x)] {
                    prop_assert_eq!(result, Clean(x.clone()));
                }
            }
            let model: Option<Vec<_>> = (0..b.len())
                .map(|i| expected(&b[i], &o[i], &t[i]))
                .collect();
            for (left, right, order) in [(&ours, &theirs, &o), (&theirs, &ours, &t)] {
                let result = xml(&base, left, right);
                let Some(mut wanted) = model.clone() else {
                    prop_assert!(!matches!(result, Clean(_)), "{result:?}");
                    continue;
                };
                prop_assert!(!matches!(result, Conflict(_)));
                if let Clean(m) = result {
                    prop_assert!(!m.contains('\x01') && !m.contains("<<<<<<<"));
                    let lf = m.replace("\r\n", "\n");
                    for (region, original) in wanted.iter_mut().zip(order) {
                        // Reconstruct the entire output, allowing either placement of concurrent additions.
                        region.sort_by_key(|(_, text)| lf.find(text));
                        let kept = original
                            .iter()
                            .filter(|e| lookup(region, e.0).is_some())
                            .map(|e| e.0);
                        prop_assert!(kept.eq(region
                            .iter()
                            .filter(|e| lookup(original, e.0).is_some())
                            .map(|e| e.0)));
                    }
                    prop_assert_eq!(&m, &spec.file(&wanted));
                    for (id, _) in b.iter().flatten() {
                        prop_assert!(
                            m.matches(&format!("<!-- c{id} -->")).count() <= 1,
                            "duplicate comment in {m}"
                        );
                    }
                    // Independent removals may jointly empty a list, leaving no recognized region.
                    if wanted.iter().any(|r| !r.is_empty()) {
                        prop_assert_eq!(xml(&m, &m, &m), Clean(m));
                    }
                }
            }
            Ok(())
        })
        .unwrap();
}

#[test]
fn garbage_never_panics() {
    runner()
        .run(
            &(
                specs(),
                any::<usize>(),
                any::<usize>(),
                prop::collection::vec(
                    prop::sample::select(
                        "<>/\"'=!?[]-\x01\u{feff}é\r\n".chars().collect::<Vec<_>>(),
                    ),
                    1..10,
                ),
            ),
            |(spec, a, b, chars)| -> TestCaseResult {
                let valid = spec.file(&spec.side(0));
                let other = spec.file(&spec.side(1));
                // Generated documents are ASCII before mutation.
                let i = a % (valid.len() + 1);
                let j = b % (valid.len() + 1);
                let line = valid
                    .split_inclusive('\n')
                    .nth(a % valid.lines().count())
                    .unwrap();
                for bad in [
                    valid[..i].to_owned(),
                    format!("{}{}", &valid[..i.min(j)], &valid[i.max(j)..]),
                    valid.replacen(line, &line.repeat(2), 1),
                    format!(
                        "{}{}{}",
                        &valid[..i],
                        chars.iter().collect::<String>(),
                        &valid[i..]
                    ),
                ] {
                    for result in [
                        xml(&bad, &valid, &other),
                        xml(&valid, &bad, &other),
                        xml(&valid, &other, &bad),
                    ] {
                        if let Clean(m) = result {
                            prop_assert!(!m.contains('\x01'));
                        }
                    }
                }
                Ok(())
            },
        )
        .unwrap();
}
