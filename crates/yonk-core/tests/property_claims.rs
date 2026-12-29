//! Check the claim board against an in-memory model: two agents never hold
//! clashing claims unless one was forced, whatever the order of calls, and a
//! damaged board file is an error or an empty board, never a panic.
use std::{cell::Cell, fmt, fs};

use proptest::{
    prelude::*,
    sample::Index,
    test_runner::{Config, RngSeed, TestCaseError, TestRunner},
};
use yonk_core::claims::{parse_duration, Board, Claim, ClaimError, Intent, Target};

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

/// Run `case` on generated input. It returns which interesting things
/// happened; each must happen in at least its floor of the (at least 256)
/// cases. Floors are about half of what the fixed seed gives.
fn run<S: Strategy, const N: usize>(
    strategy: &S,
    floors: [(&str, u32); N],
    case: impl Fn(S::Value) -> Result<[bool; N], TestCaseError>,
) {
    let counts: [Cell<u32>; N] = std::array::from_fn(|_| Cell::new(0));
    TestRunner::new(config())
        .run(strategy, |input| {
            for (count, seen) in counts.iter().zip(case(input)?) {
                count.set(count.get() + u32::from(seen));
            }
            Ok(())
        })
        .unwrap_or_else(|e| panic!("{e}"));
    for ((what, floor), count) in floors.iter().zip(&counts) {
        println!("{what}: {} cases", count.get());
        assert!(
            count.get() >= *floor,
            "{what}: only {} cases, want {floor}",
            count.get()
        );
    }
}

/// Agent ids that a careless comparison would mix up.
const AGENTS: [&str; 4] = ["agent-a", "Agent-A", "agent-a ", "é/b"];
/// The board has no directory claims: `src` is one more opaque path, which
/// does not overlap `src/a.rs`.
const FILES: [&str; 3] = ["src/a.rs", "src/b.ts", "src"];
const SYMBOLS: [Option<&str>; 4] = [None, Some("f"), Some("g"), Some("Foo.bar")];
const SPELLINGS: usize = 7;

/// A target as indices, so the model compares numbers, not normalized paths.
#[derive(Debug, Clone, Copy)]
struct Spot {
    file: usize,
    symbol: usize,
    spelling: usize,
}

impl Spot {
    fn same(self, other: Spot) -> bool {
        (self.file, self.symbol) == (other.file, other.symbol)
    }

    fn overlaps(self, other: Spot) -> bool {
        self.file == other.file
            && (self.symbol == other.symbol || self.symbol == 0 || other.symbol == 0)
    }

    /// The path as the agent typed it.
    fn typed_path(self) -> String {
        let p = FILES[self.file];
        match self.spelling {
            0 => p.to_string(),
            1 => format!("./{p}"),
            2 => format!("././{p}"),
            3 => p.replace('/', "\\"),
            4 => p.replace('/', "//"),
            5 => p.replace('/', "/./"),
            _ => format!(".//{p}"),
        }
    }

    fn typed(self) -> String {
        let mut s = self.typed_path();
        if let Some(symbol) = SYMBOLS[self.symbol] {
            s.push_str("::");
            s.push_str(symbol);
        }
        s
    }

    fn target(self) -> Target {
        Target::parse(&self.typed()).unwrap()
    }
}

fn spot() -> impl Strategy<Value = Spot> {
    // Half the targets are spelled plainly.
    let spelling = prop_oneof![Just(0), 1..SPELLINGS];
    (0..FILES.len(), 0..SYMBOLS.len(), spelling).prop_map(|(file, symbol, spelling)| Spot {
        file,
        symbol,
        spelling,
    })
}

fn intent() -> impl Strategy<Value = Intent> {
    prop::sample::select(Intent::ALL.to_vec())
}

/// One step. Agents are numbers, taken modulo the number of agents.
#[derive(Debug, Clone)]
enum Op {
    Claim {
        agent: usize,
        spots: Vec<Spot>,
        intent: Intent,
        ttl: u64,
        force: bool,
    },
    Release {
        agent: usize,
        spots: Vec<Spot>,
    },
    Forward(u64),
    Back(u64),
}

fn op() -> impl Strategy<Value = Op> {
    let agent = 0usize..12;
    let ttl = prop_oneof![10 => 1u64..30, 1 => Just(0), 1 => Just(u64::MAX)];
    let force = prop::bool::weighted(0.125);
    prop_oneof![
        8 => (agent.clone(), prop::collection::vec(spot(), 0..4), intent(), ttl, force)
            .prop_map(|(agent, spots, intent, ttl, force)| Op::Claim {
                agent, spots, intent, ttl, force,
            }),
        2 => (agent, prop::collection::vec(spot(), 0..3))
            .prop_map(|(agent, spots)| Op::Release { agent, spots }),
        3 => (0u64..20).prop_map(Op::Forward),
        1 => (1u64..6).prop_map(Op::Back),
    ]
}

/// A claim the model believes is in the file, in the order written.
#[derive(Debug, Clone)]
struct Held {
    spot: Spot,
    claim: Claim,
    /// Written over a live clashing claim, with `force`.
    forced: bool,
}

impl Held {
    fn live(&self, now: u64) -> bool {
        now < self.claim.created_at.saturating_add(self.claim.ttl_secs)
    }

    fn clashes(&self, spots: &[Spot], intent: Intent) -> bool {
        intents_clash(self.claim.intent, intent) && spots.iter().any(|s| self.spot.overlaps(*s))
    }
}

/// The intent rules, written apart from `Intent::clashes_with`.
fn intents_clash(a: Intent, b: Intent) -> bool {
    let rewrites = |i| i == Intent::Replace || i == Intent::Remove;
    let writes = |i| i != Intent::Read;
    (rewrites(a) && writes(b)) || (rewrites(b) && writes(a))
}

/// Claims in a fixed order; the board does not promise one.
fn sorted<'a>(claims: impl IntoIterator<Item = &'a Claim>) -> Vec<Claim> {
    let mut v: Vec<Claim> = claims.into_iter().cloned().collect();
    v.sort_by(|a, b| (&a.agent, &a.path, &a.symbol).cmp(&(&b.agent, &b.path, &b.symbol)));
    v
}

const FLOORS: [(&str, u32); 8] = [
    ("refused claim", 60),
    ("refused only through another spelling", 37),
    ("compatible intents of two agents on one spot", 55),
    ("claim over an expired clashing one", 12),
    ("refresh that changes the intent", 34),
    ("forced clash", 14),
    ("release that removes some and keeps some", 18),
    ("repeated target in one call", 44),
];
const REFUSED: usize = 0;
const REFUSED_BY_SPELLING: usize = 1;
const COEXIST: usize = 2;
const OVER_EXPIRED: usize = 3;
const NEW_INTENT: usize = 4;
const FORCED: usize = 5;
const PARTIAL_RELEASE: usize = 6;
const REPEATED: usize = 7;

type Seen = [bool; FLOORS.len()];

/// The board, read through a fresh handle, equals the model at `now`.
fn check(
    board: &Board,
    model: &[Held],
    now: u64,
    probe: (&str, Spot, Intent),
    seen: &mut Seen,
) -> Result<(), TestCaseError> {
    let board = Board::at(board.path().to_path_buf());
    let live: Vec<&Held> = model.iter().filter(|h| h.live(now)).collect();
    let who = board.who(None, now).unwrap();
    prop_assert_eq!(sorted(&who), sorted(live.iter().map(|h| &h.claim)), "who");

    let (agent, spot, intent) = probe;
    let target = spot.target();
    let overlapping = live.iter().filter(|h| h.spot.overlaps(spot));
    prop_assert_eq!(
        sorted(&board.who(Some(&target), now).unwrap()),
        sorted(overlapping.map(|h| &h.claim)),
        "who {}",
        &target
    );
    let clashing = live
        .iter()
        .filter(|h| h.claim.agent != agent && h.clashes(&[spot], intent));
    prop_assert_eq!(
        sorted(&board.clashes(agent, &target, intent, now).unwrap()),
        sorted(clashing.map(|h| &h.claim)),
        "clashes with {:?} {} {}",
        agent,
        intent,
        &target
    );

    // The invariant itself, in the library's own terms.
    for (i, later) in live.iter().enumerate() {
        for earlier in &live[..i] {
            let (a, b) = (&earlier.claim, &later.claim);
            if a.agent == b.agent || !a.target().overlaps(&b.target()) {
                continue;
            }
            if a.intent.clashes_with(b.intent) {
                prop_assert!(later.forced, "both hold clashing claims: {a:?} and {b:?}");
            } else {
                seen[COEXIST] = true;
            }
        }
    }
    Ok(())
}

fn run_case(agents: &[&str], steps: Vec<(Op, Spot, Intent)>) -> Result<Seen, TestCaseError> {
    let dir = TempDir::new("prop-claims");
    let board = Board::for_git_dir(&dir);
    let bytes = || fs::read(board.path()).ok();
    let mut model: Vec<Held> = Vec::new();
    let mut now = 1000u64;
    let mut seen: Seen = Default::default();

    for (step, (op, probe_spot, probe_intent)) in steps.into_iter().enumerate() {
        match op {
            Op::Claim {
                agent,
                spots,
                intent,
                ttl,
                force,
            } => {
                let agent = agents[agent % agents.len()];
                let branch = format!("branch-{step}");
                let targets: Vec<Target> = spots.iter().map(|s| s.target()).collect();
                let before = bytes();
                let report = board
                    .claim_with_intent(agent, &branch, &targets, intent, ttl, force, now)
                    .unwrap();

                let (clashing, expired): (Vec<&Held>, Vec<&Held>) = model
                    .iter()
                    .filter(|h| h.claim.agent != agent && h.clashes(&spots, intent))
                    .partition(|h| h.live(now));
                let clash = !clashing.is_empty();
                let expired_clash = !expired.is_empty();
                prop_assert_eq!(
                    sorted(&report.conflicts),
                    sorted(clashing.iter().map(|h| &h.claim)),
                    "conflicts at step {}",
                    step
                );
                prop_assert_eq!(report.written, !clash || force, "written at step {}", step);
                if clash && !force {
                    prop_assert_eq!(bytes(), before, "a refused claim wrote the board");
                    seen[REFUSED] = true;
                    seen[REFUSED_BY_SPELLING] |= clashing.iter().all(|h| {
                        spots
                            .iter()
                            .all(|s| !h.spot.overlaps(*s) || h.spot.typed_path() != s.typed_path())
                    });
                } else {
                    seen[FORCED] |= clash;
                    seen[OVER_EXPIRED] |= expired_clash;
                    model.retain(|h| h.live(now));
                    model.retain(|h| {
                        let again = h.claim.agent == agent && spots.iter().any(|s| s.same(h.spot));
                        seen[NEW_INTENT] |= again && h.claim.intent != intent;
                        !again
                    });
                    for (i, spot) in spots.iter().enumerate() {
                        if spots[..i].iter().any(|s| s.same(*spot)) {
                            seen[REPEATED] = true;
                            continue;
                        }
                        model.push(Held {
                            spot: *spot,
                            claim: Claim {
                                agent: agent.to_string(),
                                branch: branch.clone(),
                                path: FILES[spot.file].to_string(),
                                symbol: SYMBOLS[spot.symbol].map(str::to_string),
                                intent,
                                created_at: now,
                                ttl_secs: ttl,
                            },
                            forced: clash,
                        });
                    }
                }
            }
            Op::Release { agent, spots } => {
                let agent = agents[agent % agents.len()];
                let targets: Vec<Target> = spots.iter().map(|s| s.target()).collect();
                let goes = |h: &Held| {
                    h.live(now)
                        && h.claim.agent == agent
                        && (spots.is_empty() || spots.iter().any(|s| h.spot.overlaps(*s)))
                };
                let want = model.iter().filter(|h| goes(h)).count();
                let before = bytes();
                let got = board.release(agent, &targets, now).unwrap();
                prop_assert_eq!(got, want, "release count at step {}", step);
                if want == 0 {
                    prop_assert_eq!(bytes(), before, "an empty release wrote the board");
                } else {
                    model.retain(|h| h.live(now) && !goes(h));
                    seen[PARTIAL_RELEASE] |= model.iter().any(|h| h.claim.agent == agent);
                }
            }
            Op::Forward(secs) => now = now.saturating_add(secs),
            Op::Back(secs) => now = now.saturating_sub(secs),
        }
        let probe = (agents[step % agents.len()], probe_spot, probe_intent);
        check(&board, &model, now, probe, &mut seen)?;
    }
    Ok(seen)
}

#[test]
fn board_matches_the_model() {
    let agents = prop::sample::subsequence(AGENTS.to_vec(), 2..=4);
    let steps = prop::collection::vec((op(), spot(), intent()), 4..21);
    run(&(agents, steps), FLOORS, |(agents, steps)| {
        run_case(&agents, steps)
    });
}

/// Raw bytes that print as an escaped string in a shrunk case.
#[derive(Clone)]
struct Bytes(Vec<u8>);

impl fmt::Debug for Bytes {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "b\"{}\"", self.0.escape_ascii())
    }
}

/// What happened to a valid board file.
#[derive(Debug, Clone)]
enum Damage {
    /// Cut to nothing.
    CutAll,
    /// Only the final newline lost.
    CutNewline,
    /// Cut anywhere, the two cases above included.
    Cut(Index),
    Flip(Index, u8),
    Insert(Index, u8),
    Replace(Bytes),
    Blank(String),
    /// Valid claims after a byte order mark.
    Bom,
    /// One of [`bad_shapes`].
    Shape(Index),
}

/// Files that are not a board, most of them valid JSON.
fn bad_shapes() -> Vec<String> {
    let claim = |fields: &str| {
        format!(r#"{{"version":1,"claims":[{{"agent":"a","branch":"b","path":"p",{fields}}}]}}"#)
    };
    vec![
        "null".into(),
        "[]".into(),
        "{}".into(),
        r#"{"version":1,"claims":null}"#.into(),
        "[".repeat(10_000),
        claim(r#""intent":7,"created_at":0,"ttl_secs":9"#),
        claim(r#""created_at":0,"ttl_secs":18446744073709551616"#),
        claim(r#""created_at":-1,"ttl_secs":9"#),
    ]
}

fn damage() -> impl Strategy<Value = Damage> {
    prop_oneof![
        1 => Just(Damage::CutAll),
        1 => Just(Damage::CutNewline),
        4 => any::<Index>().prop_map(Damage::Cut),
        4 => (any::<Index>(), 1u8..).prop_map(|(at, x)| Damage::Flip(at, x)),
        4 => (any::<Index>(), any::<u8>()).prop_map(|(at, b)| Damage::Insert(at, b)),
        2 => prop::collection::vec(any::<u8>(), 0..40).prop_map(|b| Damage::Replace(Bytes(b))),
        1 => "[ \t\r\n]{0,6}".prop_map(Damage::Blank),
        1 => Just(Damage::Bom),
        3 => any::<Index>().prop_map(Damage::Shape),
    ]
}

/// What a damaged board must read as, where that is known.
#[derive(Debug, PartialEq)]
enum Expect {
    Same,
    Empty,
    Corrupt,
    Any,
}

fn apply(damage: Damage, mut bytes: Vec<u8>) -> (Vec<u8>, Expect) {
    let len = bytes.len();
    let cut = |mut bytes: Vec<u8>, k: usize| {
        bytes.truncate(k);
        let expect = match k {
            0 => Expect::Empty,
            k if k >= len - 1 => Expect::Same,
            _ => Expect::Corrupt,
        };
        (bytes, expect)
    };
    match damage {
        Damage::CutAll => cut(bytes, 0),
        Damage::CutNewline => cut(bytes, len - 1),
        Damage::Cut(at) => cut(bytes, at.index(len + 1)),
        Damage::Flip(at, x) => {
            bytes[at.index(len)] ^= x;
            (bytes, Expect::Any)
        }
        Damage::Insert(at, b) => {
            bytes.insert(at.index(len + 1), b);
            (bytes, Expect::Any)
        }
        Damage::Replace(Bytes(b)) => (b, Expect::Any),
        Damage::Blank(s) => (s.into_bytes(), Expect::Empty),
        Damage::Bom => {
            bytes.splice(0..0, *b"\xef\xbb\xbf");
            (bytes, Expect::Corrupt)
        }
        Damage::Shape(at) => (at.get(&bad_shapes()).clone().into_bytes(), Expect::Corrupt),
    }
}

#[test]
fn torn_or_garbage_board_never_panics() {
    const NOW: u64 = 1000;
    let claims = prop::collection::vec((spot(), intent()), 1..5);
    let floors = [("corrupt", 100), ("empty", 11), ("still has claims", 13)];
    run(&(claims, damage()), floors, |(claims, damage)| {
        let dir = TempDir::new("prop-claims-torn");
        let board = Board::for_git_dir(&dir);
        for (i, (spot, intent)) in claims.into_iter().enumerate() {
            board
                .claim_with_intent(AGENTS[i], "m", &[spot.target()], intent, 500, true, NOW)
                .unwrap();
        }
        let original = board.who(None, NOW).unwrap();
        let (bytes, expect) = apply(damage, fs::read(board.path()).unwrap());
        fs::write(board.path(), &bytes).unwrap();

        // No single damaged byte turns a generated path into this one.
        let unused = Target::parse("docs/unused.md::x").unwrap();
        let clashes = board.clashes("new", &unused, Intent::Replace, NOW);
        match board.who(None, NOW) {
            Err(e) => {
                prop_assert!(matches!(e, ClaimError::Corrupt { .. }), "{e:?}");
                prop_assert!(matches!(expect, Expect::Corrupt | Expect::Any), "{e}");
                prop_assert!(
                    matches!(clashes, Err(ClaimError::Corrupt { .. })),
                    "{clashes:?}"
                );
                for force in [false, true] {
                    let r = board.claim("new", "m", std::slice::from_ref(&unused), 9, force, NOW);
                    prop_assert!(matches!(r, Err(ClaimError::Corrupt { .. })), "{r:?}");
                }
                let r = board.release(AGENTS[0], &[], NOW);
                prop_assert!(matches!(r, Err(ClaimError::Corrupt { .. })), "{r:?}");
                prop_assert_eq!(fs::read(board.path()).unwrap(), bytes, "rewritten");
                Ok([true, false, false])
            }
            Ok(live) => {
                match expect {
                    Expect::Same => prop_assert_eq!(&live, &original),
                    Expect::Empty => prop_assert!(live.is_empty(), "{live:?}"),
                    Expect::Corrupt => prop_assert!(false, "read as {live:?}"),
                    Expect::Any => (),
                }
                prop_assert!(clashes.unwrap().is_empty());
                let r = board
                    .claim("new", "m", std::slice::from_ref(&unused), 9, false, NOW)
                    .unwrap();
                prop_assert!(r.written && r.conflicts.is_empty(), "{r:?}");
                // The board works again, and kept every claim it could read.
                let (new, kept): (Vec<Claim>, Vec<Claim>) = board
                    .who(None, NOW)
                    .unwrap()
                    .into_iter()
                    .partition(|c| c.agent == "new");
                prop_assert_eq!(new.len(), 1);
                prop_assert_eq!(new[0].target(), unused);
                prop_assert_eq!(&kept, &live);
                Ok([false, live.is_empty(), !live.is_empty()])
            }
        }
    });
}

/// Target-like text, including garbage and targets cut short.
fn text() -> impl Strategy<Value = String> {
    prop_oneof![
        3 => "[ab.:/\\\\]{0,10}",
        1 => any::<String>(),
        2 => (prop::sample::select(vec!["./src/é.rs::naïve", "src\\.\\a.rs::Foo::bar", "15m"]),
              any::<Index>())
            .prop_map(|(s, at)| {
                let mut cut = at.index(s.len() + 1);
                while !s.is_char_boundary(cut) {
                    cut -= 1;
                }
                s[..cut].to_string()
            }),
    ]
}

/// `parse` accepts its own output, and leaves no other spelling of a path.
fn check_target(s: &str) -> Result<Option<Target>, TestCaseError> {
    let _ = Intent::parse(s);
    let _ = parse_duration(s);
    let Ok(t) = Target::parse(s) else {
        return Ok(None);
    };
    let shown = t.to_string();
    let again = Target::parse(&shown).ok();
    prop_assert_eq!(again.as_ref(), Some(&t), "{:?} -> {:?}", s, shown);
    prop_assert!(t.overlaps(&t));
    let p = &t.path;
    prop_assert!(
        !p.is_empty()
            && !p.starts_with("./")
            && !["\\", "//", "/./"].iter().any(|bad| p.contains(bad)),
        "{s:?} -> {p:?}"
    );
    Ok(Some(t))
}

#[test]
fn targets_and_intents() {
    for a in Intent::ALL {
        assert_eq!(Intent::parse(a.as_str()).unwrap(), a);
        for b in Intent::ALL {
            assert_eq!(a.clashes_with(b), b.clashes_with(a), "{a} vs {b}");
            assert_eq!(a.clashes_with(b), intents_clash(a, b), "{a} vs {b}");
        }
    }
    let floors = [
        ("parsed target", 115),
        ("target with a symbol", 42),
        ("overlapping pair of different texts", 7),
    ];
    let pair = prop_oneof![
        2 => (text(), text()),
        // Unrelated texts rarely overlap; spellings of a few targets do.
        1 => (spot(), spot()).prop_map(|(a, b)| (a.typed(), b.typed())),
    ];
    run(&pair, floors, |(a, b)| {
        let (ta, tb) = (check_target(&a)?, check_target(&b)?);
        // A leading `./` changes nothing on a relative path.
        if !a.starts_with(['/', '\\']) {
            prop_assert_eq!(&check_target(&format!("./{a}"))?, &ta, "./{}", &a);
        }
        let symbol = ta.as_ref().is_some_and(|t| t.symbol.is_some());
        let mut overlap = false;
        if let (Some(ta), Some(tb)) = (&ta, &tb) {
            overlap = ta.overlaps(tb);
            prop_assert_eq!(overlap, tb.overlaps(ta), "{:?} vs {:?}", &a, &b);
        }
        Ok([ta.is_some(), symbol, overlap && a != b])
    });
}
