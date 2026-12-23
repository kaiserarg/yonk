//! The drift radar cache gives back exactly what was put in, or nothing:
//! across saves, reloads, a second writer, and a damaged file.
use std::{
    cell::RefCell,
    collections::{BTreeMap, HashMap},
    fmt, fs,
    path::PathBuf,
    sync::{
        atomic::{AtomicUsize, Ordering},
        Arc,
    },
};

use proptest::{
    prelude::*,
    sample::Index,
    test_runner::{Config, RngSeed, TestCaseError, TestRunner},
};
use yonk_core::{
    dupes::cache::{decode, encode, fingerprint_all, probe, Cache, CachedFn, Prints},
    EntityKind, Language,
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

/// Run `test` on every generated value.
fn check<S: Strategy>(strategy: S, test: impl Fn(S::Value) -> Result<(), TestCaseError>) {
    if let Err(e) = TestRunner::new(config()).run(&strategy, test) {
        panic!("{e}");
    }
}

/// How often each interesting case came up, so no test passes vacuously.
#[derive(Default)]
struct Counts(RefCell<BTreeMap<&'static str, usize>>);

impl Counts {
    fn hit_if(&self, cond: bool, name: &'static str) {
        *self.0.borrow_mut().entry(name).or_default() += usize::from(cond);
    }

    fn at_least(&self, floors: &[(&str, usize)]) {
        let counts = self.0.borrow();
        for (name, floor) in floors {
            let n = counts.get(name).copied().unwrap_or(0);
            assert!(n >= *floor, "{name}: {n} < {floor} in {counts:?}");
        }
    }
}

/// A directory of its own for one case, removed on drop.
struct Dir(PathBuf);

impl Dir {
    fn new() -> Self {
        static NEXT: AtomicUsize = AtomicUsize::new(0);
        let dir = std::env::temp_dir().join(format!(
            "yonk-prop-dupes-cache-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        Dir(dir)
    }

    fn cache(&self) -> PathBuf {
        Cache::path_for(&self.0)
    }

    /// Replace the cache file with `bytes`.
    fn write(&self, bytes: &[u8]) {
        let path = self.cache();
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, bytes).unwrap();
    }
}

impl Drop for Dir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

// ---- Fingerprint lists of small generated files. ----

/// A source file and its fingerprints; prints as the source, to keep a
/// shrunk case readable.
#[derive(Clone)]
struct List {
    lang: Language,
    src: String,
    fns: Prints,
}

impl fmt::Debug for List {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{:?} {:?}", self.lang, self.src)
    }
}

const NAMES: [&str; 6] = ["a", "parse", "größe", "é", "名前", "x1"];
const LANGS: [Language; 3] = [Language::TypeScript, Language::Python, Language::Go];

fn render(lang: Language, funcs: &[(usize, u8, bool)]) -> String {
    let mut s = String::from(if lang == Language::Go {
        "package p\n\ntype T struct{}\n\n"
    } else {
        ""
    });
    for (i, &(name, body, method)) in funcs.iter().enumerate() {
        let name = NAMES[name];
        let expr = ["a", "a + 1", "b * a - 2", "g(a, b)"][usize::from(body % 4)];
        let looped = body >= 4;
        s += &match (lang, method) {
            (Language::Python, _) => {
                let (class, pad) = if method {
                    (format!("class C{i}:\n"), "    ")
                } else {
                    (String::new(), "")
                };
                let body = if looped {
                    format!("{pad}    while a < b:\n{pad}        a = {expr}\n")
                } else {
                    String::new()
                };
                format!("{class}{pad}def {name}(a, b):\n{body}{pad}    return {expr}\n\n")
            }
            (Language::Go, _) => {
                let receiver = if method { "(t T) " } else { "" };
                let body = if looped {
                    format!("\tfor a < b {{\n\t\ta = {expr}\n\t}}\n")
                } else {
                    String::new()
                };
                format!("func {receiver}{name}(a, b int) int {{\n{body}\treturn {expr}\n}}\n\n")
            }
            _ => {
                let body = if looped {
                    format!("  while (a < b) {{ a = {expr}; }}\n")
                } else {
                    String::new()
                };
                let f = format!("{name}(a, b) {{\n{body}  return {expr};\n}}\n");
                if method {
                    format!("class C{i} {{\n{f}}}\n\n")
                } else {
                    format!("function {f}\n")
                }
            }
        };
    }
    s
}

/// Valid files of 0 to 4 functions, some cut short, and plain garbage.
fn list() -> impl Strategy<Value = List> {
    let funcs = prop::collection::vec((0..NAMES.len(), 0u8..8, any::<bool>()), 0..5);
    let cut = prop::option::weighted(0.2, any::<Index>());
    let file = (0..LANGS.len(), funcs, cut).prop_map(|(lang, funcs, cut)| {
        let mut src = render(LANGS[lang], &funcs);
        if let Some(cut) = cut {
            let mut n = cut.index(src.len() + 1);
            while !src.is_char_boundary(n) {
                n -= 1;
            }
            src.truncate(n);
        }
        (LANGS[lang], src)
    });
    let garbage = (0..LANGS.len(), "[ -~\n\0é名(){}]{0,60}").prop_map(|(l, s)| (LANGS[l], s));
    prop_oneof![8 => file, 1 => garbage].prop_map(|(lang, src)| List {
        fns: Arc::new(fingerprint_all(lang, &src)),
        lang,
        src,
    })
}

// ---- Blob ids. ----

const OIDS: usize = 6;

/// The first three ids differ in the last digit only. `OIDS` is never put.
fn oid(i: usize) -> String {
    match i {
        0..=2 => format!("{}{i}", "a".repeat(39)),
        _ => format!("{i}").repeat(40),
    }
}

type Map = HashMap<String, Prints>;

fn map() -> impl Strategy<Value = Map> {
    prop::collection::hash_map((0..OIDS).prop_map(oid), list().prop_map(|l| l.fns), 1..5)
}

fn encoded(map: &Map, probe: u64) -> Vec<u8> {
    encode(map.iter().map(|(k, v)| (k.as_str(), &v[..])), probe)
}

/// `cache` holds exactly `want`.
fn same(cache: &Cache, want: &Map) -> Result<(), TestCaseError> {
    prop_assert_eq!(cache.len(), want.len());
    prop_assert_eq!(cache.is_empty(), want.is_empty());
    for i in 0..=OIDS {
        let id = oid(i);
        prop_assert_eq!(cache.get(&id), want.get(&id).cloned(), "id {}", id);
    }
    Ok(())
}

// ---- The properties. ----

#[derive(Debug, Clone)]
enum Op {
    Put(usize, usize, List),
    Save(usize),
    Reload(usize),
}

fn op() -> impl Strategy<Value = Op> {
    prop_oneof![
        5 => (0..2usize, 0..OIDS, list()).prop_map(|(c, i, l)| Op::Put(c, i, l)),
        3 => (0..2usize).prop_map(Op::Save),
        2 => (0..2usize).prop_map(Op::Reload),
    ]
}

/// Two caches on one file behave like two maps and a file that holds the
/// last map saved. `get` is checked for every id after every step.
#[test]
fn matches_a_simple_model() {
    let counts = Counts::default();
    check(prop::collection::vec(op(), 1..26), |mut ops| {
        // Whatever happened, both caches must survive a save and a reload.
        ops.extend([Op::Save(0), Op::Reload(0), Op::Save(1), Op::Reload(1)]);
        let dir = Dir::new();
        let path = dir.cache();
        let mut caches = [Cache::load(path.clone()), Cache::load(path.clone())];
        let mut maps = [Map::new(), Map::new()];
        let mut dirty = [false; 2];
        let mut wrote = [false; 2];
        let mut file: Option<Map> = None;
        for op in ops {
            match op {
                Op::Put(c, i, list) => {
                    let fns = &list.fns;
                    counts.hit_if(!fns.is_empty(), "list");
                    counts.hit_if(fns.is_empty(), "empty list");
                    counts.hit_if(fns.iter().any(|f| !f.name.is_ascii()), "non-ASCII name");
                    let method = |f: &CachedFn| f.kind == EntityKind::Method;
                    counts.hit_if(fns.iter().any(method), "method");
                    caches[c].put(&oid(i), Arc::clone(fns));
                    let old = maps[c].insert(oid(i), Arc::clone(fns));
                    counts.hit_if(old.is_some_and(|old| old != *fns), "overwrite");
                    dirty[c] = true;
                }
                Op::Save(c) => {
                    caches[c].save();
                    // An unchanged cache must not overwrite the other's work.
                    if dirty[c] {
                        file = Some(maps[c].clone());
                        dirty[c] = false;
                        wrote[c] = true;
                    }
                }
                Op::Reload(c) => {
                    caches[c] = Cache::load(path.clone());
                    maps[c] = file.clone().unwrap_or_default();
                    dirty[c] = false;
                    counts.hit_if(!maps[c].is_empty(), "hit after reload");
                }
            }
            for (cache, map) in caches.iter().zip(&maps) {
                prop_assert!(cache.enabled());
                same(cache, map)?;
            }
            prop_assert_eq!(path.exists(), file.is_some());
        }
        counts.hit_if(wrote == [true; 2], "both caches wrote");
        Ok(())
    });
    counts.at_least(&[
        ("list", 500),
        ("empty list", 330),
        ("non-ASCII name", 390),
        ("method", 400),
        ("overwrite", 150),
        ("hit after reload", 400),
        ("both caches wrote", 85),
    ]);
}

/// Bytes before the entries: magic, format, probe, checksum.
const HEADER: usize = 28;
/// The part of the header that is the same in every file of this build.
const PREFIX: usize = 20;

#[derive(Debug, Clone)]
enum Damage {
    /// XOR one byte, anywhere or in the header, with a non-zero mask.
    Flip(Index, bool, u8),
    Cut(Index),
    Append(Vec<u8>),
    /// Random bytes, alone or behind a good magic, format and probe.
    Garbage(bool, Vec<u8>),
}

fn damage() -> impl Strategy<Value = Damage> {
    let bytes = || prop::collection::vec(any::<u8>(), 1..80);
    prop_oneof![
        12 => (any::<Index>(), prop::bool::weighted(0.2), 1u8..=255)
            .prop_map(|(i, header, mask)| Damage::Flip(i, header, mask)),
        3 => any::<Index>().prop_map(Damage::Cut),
        1 => bytes().prop_map(Damage::Append),
        2 => (any::<bool>(), bytes()).prop_map(|(h, b)| Damage::Garbage(h, b)),
    ]
}

#[test]
fn damaged_files_never_give_wrong_entries() {
    let counts = Counts::default();
    let input = (map(), prop::collection::vec(damage(), 1..32));
    check(input, |(map, damages)| {
        let dir = Dir::new();
        let cache = Cache::load(dir.cache());
        for (k, v) in &map {
            cache.put(k, Arc::clone(v));
        }
        cache.save();
        let good = fs::read(dir.cache()).unwrap();
        same(&Cache::load(dir.cache()), &map)?;

        for damage in damages {
            let mut bytes = good.clone();
            match &damage {
                Damage::Flip(i, header, mask) => {
                    let at = i.index(if *header { HEADER } else { bytes.len() });
                    bytes[at] ^= mask;
                    counts.hit_if(at < HEADER, "flip in header");
                    counts.hit_if(at >= HEADER, "flip in body");
                }
                Damage::Cut(i) => {
                    bytes.truncate(i.index(bytes.len()));
                    counts.hit_if(true, "cut");
                }
                Damage::Append(junk) => {
                    bytes.extend(junk);
                    counts.hit_if(true, "junk");
                }
                Damage::Garbage(header, junk) => {
                    bytes.truncate(if *header { PREFIX } else { 0 });
                    bytes.extend(junk);
                    counts.hit_if(*header, "garbage behind a good prefix");
                }
            }
            // Every pair, not only known ids: a damaged key is wrong too.
            for (k, v) in decode(&bytes, probe()).unwrap_or_default() {
                let want = map.get(&k).map(|p| &**p);
                prop_assert_eq!(Some(&v), want, "{:?}: key {:?}", damage, k);
            }
            dir.write(&bytes);
            let loaded = Cache::load(dir.cache());
            prop_assert!(loaded.len() <= map.len());
            for i in 0..=OIDS {
                let got = loaded.get(&oid(i));
                prop_assert!(got.is_none() || got.as_ref() == map.get(&oid(i)));
            }
        }
        Ok(())
    });
    counts.at_least(&[
        ("flip in header", 400),
        ("flip in body", 1000),
        ("cut", 360),
        ("junk", 115),
        ("garbage behind a good prefix", 120),
    ]);
}

/// A file written by another fingerprinting algorithm is ignored whole.
#[test]
fn another_probe_is_ignored() {
    let counts = Counts::default();
    check((map(), 1..=u64::MAX), |(map, x)| {
        let dir = Dir::new();
        dir.write(&encoded(&map, probe()));
        same(&Cache::load(dir.cache()), &map)?;
        prop_assert!(decode(&encoded(&map, probe()), probe() ^ x).is_none());

        dir.write(&encoded(&map, probe() ^ x));
        same(&Cache::load(dir.cache()), &Map::new())?;
        counts.hit_if(map.values().any(|v| !v.is_empty()), "functions ignored");
        Ok(())
    });
    counts.at_least(&[("functions ignored", 100)]);
}

#[test]
fn disabled_cache_stores_nothing() {
    let counts = Counts::default();
    check(map(), |map| {
        // A disabled cache has no path; a stray write would be relative.
        let listing = |dir: &str| fs::read_dir(dir).unwrap().count();
        let before = listing(".");
        let cache = Cache::disabled();
        for (k, v) in &map {
            cache.put(k, Arc::clone(v));
            counts.hit_if(!v.is_empty(), "list");
        }
        cache.save();
        prop_assert!(!cache.enabled());
        same(&cache, &Map::new())?;
        prop_assert_eq!(listing("."), before);
        Ok(())
    });
    counts.at_least(&[("list", 160)]);
}
