//! Check that merging claim sets gives every clone the same board, in any
//! order and grouping, exact ties included, and that the board is sound:
//! one live, unchanged claim per (path, symbol, agent), and no key lost.
use std::{collections::BTreeSet, fs};

use proptest::{
    prelude::*,
    sample::{select, Index},
    test_runner::{Config, RngSeed, TestCaseError},
};
use yonk_core::{
    claims::{Board, Claim, Intent, Target},
    claims_sync::{cached_remote, conflicts, merge_claims},
};

#[path = "../src/test_support.rs"]
mod test_support;
use test_support::TempDir;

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

const PATHS: [&str; 2] = ["a.rs", "b.rs"];
const AGENTS: [&str; 2] = ["agent-a", "agent-b"];

fn symbol() -> impl Strategy<Value = Option<String>> {
    select(vec![None, Some("f"), Some("g")]).prop_map(|s| s.map(str::to_string))
}

/// Few values per field, so that keys, expiries and exact ties collide.
fn claim() -> impl Strategy<Value = Claim> {
    let ttl = prop_oneof![
        8 => select(vec![0, 5, 10, 15]),
        // Both saturate `expires_at` for a claim created after second 0.
        1 => select(vec![u64::MAX - 1, u64::MAX]),
    ];
    (
        select(AGENTS.to_vec()),
        select(vec!["main", "topic"]),
        select(PATHS.to_vec()),
        symbol(),
        select(Intent::ALL.to_vec()),
        select(vec![0u64, 5, 10]),
        ttl,
    )
        .prop_map(
            |(agent, branch, path, symbol, intent, created_at, ttl_secs)| Claim {
                agent: agent.into(),
                branch: branch.into(),
                path: path.into(),
                symbol,
                intent,
                created_at,
                ttl_secs,
            },
        )
}

/// Any strings (empty, Unicode) and any times.
fn wild_claim() -> impl Strategy<Value = Claim> {
    (
        any::<[String; 3]>(),
        any::<Option<String>>(),
        select(Intent::ALL.to_vec()),
        any::<[u64; 2]>(),
    )
        .prop_map(
            |([agent, branch, path], symbol, intent, [created_at, ttl_secs])| Claim {
                agent,
                branch,
                path,
                symbol,
                intent,
                created_at,
                ttl_secs,
            },
        )
}

fn set() -> impl Strategy<Value = Vec<Claim>> {
    prop::collection::vec(claim(), 0..=6)
}

fn sets() -> impl Strategy<Value = Vec<Vec<Claim>>> {
    prop::collection::vec(set(), 1..=4)
}

fn now() -> impl Strategy<Value = u64> {
    // At u64::MAX every claim is expired.
    prop_oneof![20 => 0u64..=12, 1 => Just(u64::MAX)]
}

fn merge(sets: &[Vec<Claim>], now: u64) -> Vec<Claim> {
    merge_claims(sets.iter().map(Vec::as_slice), now)
}

/// Every order of `0..n`.
fn permutations(n: usize) -> Vec<Vec<usize>> {
    let mut all = vec![Vec::new()];
    for i in 0..n {
        all = all
            .iter()
            .flat_map(|p: &Vec<usize>| {
                (0..=p.len()).map(move |at| {
                    let mut p = p.clone();
                    p.insert(at, i);
                    p
                })
            })
            .collect();
    }
    all
}

fn reorder(sets: &[Vec<Claim>], order: &[usize]) -> Vec<Vec<Claim>> {
    order.iter().map(|&i| sets[i].clone()).collect()
}

type Key<'a> = (&'a str, Option<&'a str>, &'a str);

fn key(c: &Claim) -> Key<'_> {
    (&c.path, c.symbol.as_deref(), &c.agent)
}

/// Position in the documented order, least exclusive first.
fn exclusive(intent: Intent) -> Option<usize> {
    [
        Intent::Read,
        Intent::Extend,
        Intent::Remove,
        Intent::Replace,
    ]
    .iter()
    .position(|i| *i == intent)
}

fn check_sound(sets: &[Vec<Claim>], board: &[Claim], now: u64) -> Result<(), TestCaseError> {
    let live: Vec<&Claim> = sets
        .iter()
        .flatten()
        .filter(|c| !c.is_expired(now))
        .collect();
    prop_assert!(
        board.windows(2).all(|w| key(&w[0]) < key(&w[1])),
        "not sorted, or two claims for one key: {board:?}"
    );
    let want: BTreeSet<Key> = live.iter().map(|c| key(c)).collect();
    let got: BTreeSet<Key> = board.iter().map(key).collect();
    prop_assert_eq!(got, want, "keys of the board and of the live input");
    for won in board {
        prop_assert!(!won.is_expired(now), "expired: {won:?}");
        prop_assert!(live.contains(&won), "not an input claim: {won:?}");
        let strength = |c: &Claim| (c.expires_at(), c.created_at, exclusive(c.intent));
        for other in live.iter().filter(|c| key(c) == key(won)) {
            prop_assert!(
                strength(other) <= strength(won),
                "{won:?} won over {other:?}"
            );
        }
    }
    Ok(())
}

proptest! {
    #![proptest_config(config())]

    #[test]
    fn order_does_not_matter(sets in sets(), now in now()) {
        let want = merge(&sets, now);
        for order in permutations(sets.len()) {
            let mut sets = reorder(&sets, &order);
            prop_assert_eq!(&merge(&sets, now), &want, "set order {:?}", order);
            prop_assert_eq!(&merge(&[sets.concat()], now), &want, "one set, {:?}", order);
            sets.iter_mut().for_each(|s| s.reverse());
            prop_assert_eq!(&merge(&sets, now), &want, "reversed sets, {:?}", order);
        }
    }

    #[test]
    fn grouping_and_idempotence(a in set(), b in set(), c in set(), now in now()) {
        let all = merge(&[a.clone(), b.clone(), c.clone()], now);
        let ab = merge(&[a.clone(), b.clone()], now);
        let bc = merge(&[b, c.clone()], now);
        prop_assert_eq!(&merge(&[ab, c], now), &all);
        prop_assert_eq!(&merge(&[a.clone(), bc], now), &all);

        let once = merge_claims([a.as_slice()], now);
        prop_assert_eq!(&merge_claims([a.as_slice(), a.as_slice()], now), &once);
        prop_assert_eq!(&merge_claims([once.as_slice()], now), &once);
    }

    #[test]
    fn board_is_sound(sets in sets(), now in now()) {
        check_sound(&sets, &merge(&sets, now), now)?;
    }

    #[test]
    fn conflicts_ignore_order_and_self(
        sets in sets(),
        now in now(),
        targets in prop::collection::vec(
            (select(PATHS.to_vec()), symbol())
                .prop_map(|(path, symbol)| Target { path: path.into(), symbol }),
            1..=3,
        ),
    ) {
        let board = merge(&sets, now);
        for agent in AGENTS.into_iter().chain(["no-claims"]) {
            let want: Vec<Claim> = board
                .iter()
                .filter(|c| c.agent != agent && c.intent != Intent::Read)
                .filter(|c| targets.iter().any(|t| t.overlaps(&c.target())))
                .cloned()
                .collect();
            for order in permutations(sets.len()) {
                let board = merge(&reorder(&sets, &order), now);
                let got = conflicts(&board, agent, &targets);
                prop_assert!(got.iter().all(|c| c.agent != agent), "own claim: {got:?}");
                prop_assert_eq!(&got, &want, "asked by {}, set order {:?}", agent, order);
            }
        }
    }

    /// `merge_claims` takes typed claims, so damage can only reach it through
    /// a state file: here the cached remote board.
    #[test]
    fn damaged_input_never_panics(
        stored in set(),
        local in set(),
        wild in prop::collection::vec(wild_claim(), 0..4),
        now in prop_oneof![now(), any::<u64>()],
        cut in any::<Index>(),
        edits in prop::collection::vec((any::<Index>(), any::<u8>()), 1..4),
        garbage in any::<Vec<u8>>(),
    ) {
        let dir = TempDir::new("prop-claims-sync");
        let board = Board::at(dir.join("claims.json"));
        let read = |bytes: &[u8]| {
            fs::write(dir.join("claims.remote.json"), bytes).unwrap();
            cached_remote(&board, now)
        };

        let intact =
            serde_json::to_vec(&serde_json::json!({ "version": 1, "claims": stored })).unwrap();
        let mut edited = intact.clone();
        for (at, byte) in &edits {
            let at = at.index(edited.len());
            edited[at] = *byte;
        }

        let live: Vec<Claim> = stored.iter().filter(|c| !c.is_expired(now)).cloned().collect();
        let whole = read(&intact);
        prop_assert_eq!(&whole, &live);
        let truncated = read(&intact[..cut.index(intact.len())]);
        prop_assert_eq!(&truncated, &Vec::new());

        for cached in [whole, truncated, read(&edited), read(&garbage), wild] {
            let sets = [cached, local.clone()];
            let merged = merge(&sets, now);
            check_sound(&sets, &merged, now)?;
            prop_assert_eq!(merge(&reorder(&sets, &[1, 0]), now), merged);
        }
    }
}
