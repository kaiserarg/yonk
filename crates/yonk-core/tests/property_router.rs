//! The router table never sends a host name to another branch's app: check
//! `RouteTable` against an independent model of who owns each label.
use proptest::{
    prelude::*,
    test_runner::{Config, RngSeed, TestCaseError, TestRunner},
};
use std::cell::Cell;
use std::collections::{BTreeMap, BTreeSet};
use std::net::{Ipv4Addr, SocketAddr};
use yonk_core::env::router::{host_label, unique_label, RouteTable, RouterError};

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

/// Two branches with the same plain label and the same 32-bit hash.
const TWINS: [&str; 2] = [
    "fix/LogiN.pAge-And.UsEr_meNu",
    "fix_LOgIn/pagE_ANd.useR-menU",
];
const MAX_NAMES: usize = 8;

#[derive(Debug, Clone, Copy)]
enum Kind {
    /// Different spellings of a few plain labels.
    Alike,
    /// Over 63 characters with a shared prefix.
    Long,
    /// No ASCII letters or digits, so no host name.
    Unnameable,
    /// The unique label of an earlier name, or another spelling of it.
    UniqueOf,
    Twins,
}

fn names() -> impl Strategy<Value = Vec<String>> {
    let kind = prop_oneof![
        5 => Just(Kind::Alike),
        3 => Just(Kind::Long),
        1 => Just(Kind::Unnameable),
        3 => Just(Kind::UniqueOf),
        1 => Just(Kind::Twins),
    ];
    prop::collection::vec((kind, any::<usize>()), 1..=MAX_NAMES).prop_map(|picks| {
        let mut names: Vec<String> = Vec::new();
        for (kind, n) in picks {
            match kind {
                Kind::Alike => {
                    let all = ["feat/a", "feat-a", "Feat_A", "feat//a-", "fix/b", "fix-b"];
                    names.push(all[n % all.len()].into());
                }
                Kind::Long => {
                    // The 63-character cut falls inside a word or right after a `/`.
                    let prefix = ["feat/".to_owned() + &"x".repeat(60), "y".repeat(62) + "/"];
                    let tail = ["one", "two", "/three", ""][n / 2 % 4];
                    names.push(format!("{}{tail}", prefix[n % 2]));
                }
                Kind::Unnameable => names.push(["///", "功能/✓", ""][n % 3].into()),
                Kind::UniqueOf => {
                    let of = names.get(n / 2 % names.len().max(1));
                    let label = unique_label(of.map_or("feat/a", String::as_str));
                    names.push(match label.rsplit_once('-') {
                        Some((base, hash)) if n % 2 == 1 => format!("{base}/{hash}"),
                        _ => label,
                    });
                }
                Kind::Twins => names.extend(TWINS.map(String::from)),
            }
        }
        names.truncate(MAX_NAMES);
        names
    })
}

type Model = BTreeMap<String, SocketAddr>;

fn backend(n: usize) -> SocketAddr {
    SocketAddr::from((Ipv4Addr::LOCALHOST, 1000 + n as u16))
}

/// Routed branches whose label, as computed by `label_of`, is `label`.
fn claimants<'a>(model: &'a Model, label_of: fn(&str) -> String, label: &str) -> Vec<&'a str> {
    let branches = model.keys().map(String::as_str);
    branches.filter(|b| label_of(b) == label).collect()
}

/// The one branch that may answer to `label`: unique labels go first, and a
/// label with several claimants belongs to nobody.
fn owner<'a>(model: &'a Model, label: &str) -> Option<&'a str> {
    let mut claims = claimants(model, unique_label, label);
    if claims.is_empty() {
        claims = claimants(model, host_label, label);
    }
    match claims[..] {
        [only] => Some(only),
        _ => None,
    }
}

fn resolved<'a>(table: &'a RouteTable, host: &str) -> Option<(&'a str, SocketAddr)> {
    table.resolve(host).map(|r| (r.branch.as_str(), r.backend))
}

fn build<'a>(routes: impl IntoIterator<Item = (&'a String, &'a SocketAddr)>) -> RouteTable {
    let mut table = RouteTable::new();
    for (branch, backend) in routes {
        table.insert(branch, *backend).unwrap();
    }
    table
}

#[derive(Default)]
struct Counts {
    shared: Cell<u32>,
    freed: Cell<u32>,
    blocked: Cell<u32>,
    rejected: Cell<u32>,
    truncated: Cell<u32>,
    removed: Cell<u32>,
    twins: Cell<u32>,
}

fn bump(count: &Cell<u32>) {
    count.set(count.get() + 1);
}

/// Every promise the table makes, for the state `model` describes.
fn check(
    table: &RouteTable,
    model: &Model,
    names: &[String],
    counts: &Counts,
) -> Result<(), TestCaseError> {
    // Every label in play, including those of removed and rejected branches.
    let labels: BTreeSet<String> = names
        .iter()
        .flat_map(|n| [host_label(n), unique_label(n)])
        .collect();
    let mut expected_warnings = 0;
    for label in &labels {
        let expected = owner(model, label).map(|b| (b, model[b]));
        prop_assert_eq!(
            resolved(table, &format!("{label}.localhost")),
            expected,
            "{}",
            label
        );

        let unique = claimants(model, unique_label, label);
        if unique.len() > 1 {
            prop_assert_eq!(&unique[..], &TWINS[..]);
            let text = format!("share the unique name {label}.localhost,");
            let warned = |w: &String| w.contains(&text) && unique.iter().all(|b| w.contains(b));
            prop_assert_eq!(table.warnings().iter().filter(|w| warned(w)).count(), 1);
            expected_warnings += 1;
            bump(&counts.twins);
        }

        let plain = claimants(model, host_label, label);
        let text = format!("all map to {label}.localhost;");
        let warnings: Vec<_> = table
            .warnings()
            .iter()
            .filter(|w| w.contains(&text))
            .collect();
        if plain.len() > 1 {
            prop_assert_eq!(warnings.len(), 1, "{}", label);
            prop_assert!(plain.iter().all(|b| warnings[0].contains(b)));
            expected_warnings += 1;
            if expected.is_none() {
                bump(&counts.shared);
            }
            if plain.iter().all(|b| b.len() > 63) {
                bump(&counts.truncated);
            }
        } else {
            prop_assert!(warnings.is_empty(), "{:?}", warnings);
        }
        if !plain.is_empty() && !unique.is_empty() {
            bump(&counts.blocked);
        }
    }
    prop_assert_eq!(table.warnings().len(), expected_warnings);

    let routes: Model = table
        .routes()
        .map(|r| (r.branch.clone(), r.backend))
        .collect();
    prop_assert_eq!(&routes, model);
    prop_assert_eq!(table.is_empty(), model.is_empty());

    for name in names {
        let hosts = table.hosts_for(name);
        let Some(backend) = model.get(name) else {
            prop_assert!(hosts.is_empty(), "{:?}", hosts);
            continue;
        };
        let own = Some((name.as_str(), *backend));
        if claimants(model, unique_label, &unique_label(name)).len() == 1 {
            let host = format!("{}.localhost", unique_label(name));
            prop_assert_eq!(resolved(table, &host), own);
        }
        let expected: Vec<String> = [unique_label(name), host_label(name)]
            .into_iter()
            .filter(|l| owner(model, l) == Some(name))
            .map(|l| format!("{l}.localhost"))
            .collect();
        prop_assert_eq!(&hosts, &expected);
        for host in &hosts {
            for form in [
                host.to_uppercase(),
                format!("{host}:7357"),
                format!("{host}."),
                format!("{host}.:7357"),
                format!("api.{host}"),
            ] {
                prop_assert_eq!(resolved(table, &form), own, "{}", form);
            }
            for front in &labels {
                let form = format!("{front}.{host}");
                prop_assert_eq!(resolved(table, &form), own, "{}", form);
            }
        }
    }
    Ok(())
}

#[test]
fn routes_only_to_the_right_branch() {
    let ops = prop::collection::vec(
        (prop::bool::weighted(0.7), any::<prop::sample::Index>()),
        1..=24,
    );
    let counts = Counts::default();
    TestRunner::new(config())
        .run(&(names(), ops), |(names, ops)| {
            let mut table = RouteTable::new();
            let mut model = Model::new();
            for (step, (insert, index)) in ops.iter().enumerate() {
                let name = index.get(&names);
                let plain = host_label(name);
                if *insert {
                    let before = table.clone();
                    let result = table.insert(name, backend(step));
                    if plain.is_empty() {
                        prop_assert!(
                            matches!(&result, Err(RouterError::EmptyLabel(b)) if b == name),
                            "{:?}",
                            result
                        );
                        prop_assert_eq!(&table, &before);
                        bump(&counts.rejected);
                    } else {
                        prop_assert!(result.is_ok(), "{:?}", result);
                        model.insert(name.clone(), backend(step));
                    }
                } else {
                    let was_shared = claimants(&model, host_label, &plain).len() > 1;
                    let had = model.remove(name).is_some();
                    prop_assert_eq!(table.remove(name), had);
                    if had {
                        bump(&counts.removed);
                        if let ([left], true) =
                            (&claimants(&model, host_label, &plain)[..], was_shared)
                        {
                            if owner(&model, &plain) == Some(left) {
                                let host = format!("{plain}.localhost");
                                prop_assert_eq!(
                                    resolved(&table, &host),
                                    Some((*left, model[*left]))
                                );
                                bump(&counts.freed);
                            }
                        }
                    }
                }
                check(&table, &model, &names, &counts)?;
            }
            // Only the final set of routes matters, not how it came about.
            let half = model.len() / 2;
            prop_assert_eq!(&build(&model), &table);
            prop_assert_eq!(&build(model.iter().rev()), &table);
            let rotated = model.iter().skip(half).chain(model.iter().take(half));
            prop_assert_eq!(&build(rotated), &table);
            Ok(())
        })
        .unwrap();
    // Minimums are about half of what 256 cases give.
    for (what, count, min) in [
        ("shared plain label routes to none", &counts.shared, 400),
        ("shared label back to one owner", &counts.freed, 45),
        ("plain label is another's unique one", &counts.blocked, 330),
        ("branch without a host name", &counts.rejected, 80),
        ("long names cut to one label", &counts.truncated, 55),
        ("routed branch removed", &counts.removed, 250),
        ("equal unique labels", &counts.twins, 120),
    ] {
        println!("{what}: {}", count.get());
        assert!(count.get() >= min, "{what}: {} < {min}", count.get());
    }
}

fn valid_label(label: &str) -> bool {
    (1..=63).contains(&label.len())
        && label
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
        && !label.starts_with('-')
        && !label.ends_with('-')
}

#[test]
fn labels_are_valid() {
    let (empty, full) = (Cell::new(0), Cell::new(0));
    TestRunner::new(config())
        .run(&(names(), ".{0,100}"), |(names, garbage)| {
            for name in names.iter().chain([&garbage]) {
                let (plain, unique) = (host_label(name), unique_label(name));
                let nameable = name.contains(|c: char| c.is_ascii_alphanumeric());
                prop_assert_eq!(plain.is_empty(), !nameable, "{:?}", name);
                prop_assert!(plain.is_empty() || valid_label(&plain), "{plain:?}");
                prop_assert!(valid_label(&unique), "{unique:?}");
                if plain.is_empty() {
                    bump(&empty);
                } else if plain.len() == 63 {
                    bump(&full);
                }
            }
            Ok(())
        })
        .unwrap();
    println!("empty {}, full length {}", empty.get(), full.get());
    assert!(empty.get() >= 45 && full.get() >= 90);
}

/// Whether `host` spells `label`.localhost: other labels in front, then at
/// most a trailing dot and a port.
fn spells(host: &str, label: &str) -> bool {
    let host = host.trim().to_ascii_lowercase();
    let name = format!("{label}.localhost");
    host.rfind(&name).is_some_and(|at| {
        let (front, rest) = (&host[..at], &host[at + name.len()..]);
        let rest = rest.strip_prefix('.').unwrap_or(rest);
        let port = rest.strip_prefix(':').unwrap_or("0");
        (front.is_empty() || front.ends_with('.'))
            && (rest.is_empty() || rest.starts_with(':'))
            && !port.is_empty()
            && port.bytes().all(|b| b.is_ascii_digit())
    })
}

#[test]
fn damaged_hosts() {
    let cases = (
        names(),
        any::<prop::sample::Index>(),
        any::<prop::sample::Index>(),
        prop_oneof![".{0,14}", "[a-z.:0-9 -]{0,4}"],
        0..4,
    );
    let (routed, refused) = (Cell::new(0), Cell::new(0));
    TestRunner::new(config())
        .run(&cases, |(names, pick, cut, noise, mode)| {
            let mut model = Model::new();
            for (n, name) in names.iter().enumerate() {
                if !host_label(name).is_empty() {
                    model.insert(name.clone(), backend(n));
                }
            }
            let table = build(&model);
            let name = pick.get(&names);
            for label in [host_label(name), unique_label(name)] {
                let mut host = format!("api.{label}.localhost:7357");
                let cuts: Vec<usize> = host.char_indices().map(|(at, _)| at).collect();
                let at = *cut.get(&cuts);
                match mode {
                    0 => host.truncate(at),
                    1 => host.insert_str(at, &noise),
                    2 => host = host.split_off(at),
                    _ => host = noise.clone(),
                }
                let Some(route) = table.resolve(&host) else {
                    bump(&refused);
                    continue;
                };
                bump(&routed);
                prop_assert_eq!(model.get(&route.branch), Some(&route.backend));
                prop_assert!(
                    [host_label(&route.branch), unique_label(&route.branch)]
                        .iter()
                        .any(|l| spells(&host, l) && owner(&model, l) == Some(&route.branch)),
                    "{host:?} went to {:?}",
                    route.branch
                );
            }
            Ok(())
        })
        .unwrap();
    println!("routed {}, refused {}", routed.get(), refused.get());
    assert!(routed.get() >= 28 && refused.get() >= 200);
}
