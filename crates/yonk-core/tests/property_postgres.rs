//! The SQL and URL for a worktree's Postgres database quote any name safely
//! and never drop the template: checked with small readers that follow
//! Postgres' own rules, independent of `env::postgres`.
use proptest::{
    prelude::*,
    sample::{select, Index},
    test_runner::{Config, RngSeed, TestRunner},
};
use serde_json::{json, Value};
use std::cell::Cell;
use std::collections::BTreeSet;
use yonk_core::env::postgres::{
    database_name, detect, plan, quote_ident, quote_literal, PgError, PgService, MAX_IDENT_BYTES,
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

const FRAGMENTS: [&str; 24] = [
    "\"", "'", "\\", "#", "%", "@", "/", ":", "?", "=", ";", "--", "$$", "é", "日", "😀", "a", "Z",
    "9", "_", " ", "\n", "%2F", "''",
];

/// Awkward text, sometimes longer than an identifier may be, rarely with a NUL
/// (one makes a whole plan an error).
fn text() -> impl Strategy<Value = String> {
    (
        prop::collection::vec(select(&FRAGMENTS[..]), 0..12),
        prop::bool::weighted(0.2),
        prop::option::weighted(0.08, any::<Index>()),
    )
        .prop_map(|(parts, long, nul)| {
            let mut s = parts.concat();
            if long && !s.is_empty() {
                s = s.repeat(63 / s.len() + 1);
            }
            if let Some(at) = nul {
                s.insert(cut_point(&s, at), '\0');
            }
            s
        })
}

/// A char boundary of `s`, its end included.
fn cut_point(s: &str, at: Index) -> usize {
    let mut cuts: Vec<usize> = s.char_indices().map(|(i, _)| i).collect();
    cuts.push(s.len());
    *at.get(&cuts)
}

fn key() -> impl Strategy<Value = String> {
    prop_oneof![
        2 => text(),
        2 => text().prop_map(|t| format!("/r/.git#{t}")),
        // Long branch names give database names close to the limit.
        4 => "[a-z0-9]{44,60}".prop_map(|t| format!("/r/.git#{t}")),
    ]
}

/// An environment key, and a template that often resembles its database.
fn key_and_template() -> impl Strategy<Value = (String, String)> {
    let suffix = select(&["é", "日", "😀", "x", "é\"x"][..]);
    let template = prop_oneof![
        4 => text().prop_map(|t| (false, t)),
        1 => Just((true, String::new())),
        4 => suffix.prop_map(|s| (true, s.to_string())),
        1 => select(&["postgres", "template1"][..]).prop_map(|t| (false, t.to_string())),
    ];
    (key(), template).prop_map(|(key, (alike, text))| {
        let template = if alike {
            database_name(&key) + &text
        } else {
            text
        };
        (key, template)
    })
}

fn password() -> impl Strategy<Value = Option<String>> {
    prop_oneof![
        1 => Just(None),
        1 => Just(Some(String::new())),
        4 => text().prop_map(Some),
    ]
}

fn service(user: String, password: Option<String>, template: String) -> PgService {
    PgService {
        service: "db".into(),
        image: "postgres:16".into(),
        user,
        password,
        template,
        container_port: 5432,
    }
}

/// Read one token quoted with `q` from the start of `sql`: its value and what
/// follows. A doubled `q` is one `q`; a backslash is a plain character.
fn read_quoted(sql: &str, q: char) -> Option<(String, &str)> {
    let mut value = String::new();
    let mut rest = sql.strip_prefix(q)?;
    loop {
        let c = rest.chars().next()?;
        rest = &rest[c.len_utf8()..];
        if c == q {
            match rest.strip_prefix(q) {
                Some(after) => rest = after,
                None => return Some((value, rest)),
            }
        }
        value.push(c);
    }
}

/// The name Postgres stores for `name`: whole characters up to 63 bytes.
fn stored(name: &str) -> String {
    let mut out = String::new();
    for c in name.chars() {
        if out.len() + c.len_utf8() > 63 {
            break;
        }
        out.push(c);
    }
    out
}

#[derive(Debug, PartialEq)]
struct Url {
    user: String,
    password: Option<String>,
    host: String,
    port: u16,
    database: String,
}

fn decode(s: &str) -> Option<String> {
    let mut out = Vec::new();
    let mut bytes = s.bytes();
    while let Some(b) = bytes.next() {
        out.push(match b {
            b'%' => {
                let hi = char::from(bytes.next()?).to_digit(16)?;
                let lo = char::from(bytes.next()?).to_digit(16)?;
                u8::try_from(hi * 16 + lo).ok()?
            }
            b if b.is_ascii_alphanumeric() || b"-._~".contains(&b) => b,
            _ => return None,
        });
    }
    String::from_utf8(out).ok()
}

fn parse_url(url: &str) -> Option<Url> {
    let (userinfo, rest) = url.strip_prefix("postgres://")?.split_once('@')?;
    if rest.contains('@') {
        return None;
    }
    let (user, password) = match userinfo.split_once(':') {
        Some((user, password)) => (user, Some(decode(password)?)),
        None => (userinfo, None),
    };
    let (address, database) = rest.rsplit_once('/')?;
    let (host, port) = address.rsplit_once(':')?;
    let host = match host.strip_prefix('[') {
        Some(inner) => inner.strip_suffix(']')?,
        // Without brackets a `:` would be read as the start of the port.
        None if host.contains(':') => return None,
        None => host,
    };
    Some(Url {
        user: decode(user)?,
        password,
        host: host.to_string(),
        port: port.parse().ok()?,
        database: decode(database)?,
    })
}

fn bump(count: &Cell<u32>) {
    count.set(count.get() + 1);
}

/// Minimums are about half of what 256 cases give.
fn reached(counts: &[(&str, &Cell<u32>, u32)]) {
    for (what, count, min) in counts {
        println!("{what}: {}", count.get());
        assert!(count.get() >= *min, "{what}: {} < {min}", count.get());
    }
}

#[test]
fn quoting_reads_back() {
    let (nul, doubled, long) = (Cell::new(0), Cell::new(0), Cell::new(0));
    TestRunner::new(config())
        .run(&text(), |s| {
            for (quoted, q) in [(quote_ident(&s), '"'), (quote_literal(&s), '\'')] {
                if s.contains('\0') {
                    prop_assert!(matches!(quoted, Err(PgError::Nul { .. })), "{:?}", quoted);
                    bump(&nul);
                    continue;
                }
                let sql = quoted.unwrap();
                prop_assert_eq!(read_quoted(&sql, q), Some((s.clone(), "")), "{}", sql);
                if s.contains(q) {
                    bump(&doubled);
                }
                if s.len() > MAX_IDENT_BYTES {
                    bump(&long);
                }
            }
            Ok(())
        })
        .unwrap();
    reached(&[
        ("NUL rejected", &nul, 23),
        ("quote doubled", &doubled, 58),
        ("name over 63 bytes", &long, 41),
    ]);
}

#[test]
fn names_are_valid_stable_and_distinct() {
    let (compared, full) = (Cell::new(0), Cell::new(0));
    TestRunner::new(config())
        .run(&prop::collection::vec(key(), 1..8), |keys| {
            let first = &keys[0];
            let alike = [
                first.replace('/', "-"),
                first.to_uppercase(),
                format!("{first}a"),
            ];
            // Compared within one case only: the hash in a name has 32 bits,
            // so names kept across all cases could collide by chance.
            let keys: BTreeSet<&String> = keys.iter().chain(&alike).collect();
            let mut names = BTreeSet::new();
            for key in &keys {
                let name = database_name(key);
                prop_assert!(
                    name.bytes()
                        .all(|b| matches!(b, b'a'..=b'z' | b'0'..=b'9' | b'_')),
                    "{}",
                    name
                );
                prop_assert!(name.starts_with(|c: char| c.is_ascii_lowercase()));
                prop_assert!(name.len() <= MAX_IDENT_BYTES, "{}", name);
                prop_assert_eq!(&name, &database_name(key));
                if name.len() >= MAX_IDENT_BYTES - 1 {
                    bump(&full);
                }
                names.insert(name);
            }
            prop_assert_eq!(names.len(), keys.len(), "{:?}", keys);
            compared.set(compared.get() + keys.len() as u32);
            Ok(())
        })
        .unwrap();
    reached(&[
        ("distinct keys", &compared, 870),
        ("names at full length", &full, 360),
    ]);
}

#[test]
fn plan_never_targets_the_template() {
    let (exact, truncated, planned, nul) = (Cell::new(0), Cell::new(0), Cell::new(0), Cell::new(0));
    TestRunner::new(config())
        .run(
            &(key_and_template(), text(), password()),
            |((key, template), user, password)| {
                let database = database_name(&key);
                let kept = stored(&template);
                let has_nul = template.contains('\0')
                    || user.contains('\0')
                    || password.as_ref().is_some_and(|p| p.contains('\0'));
                let clash = kept == database;
                if clash && template == database {
                    bump(&exact);
                } else if clash {
                    bump(&truncated);
                }
                let got = plan(&service(user, password, template.clone()), &key);
                if has_nul || clash {
                    prop_assert!(got.is_err(), "{:?}", got);
                    if has_nul {
                        bump(&nul);
                    } else {
                        prop_assert_eq!(got, Err(PgError::SameAsTemplate(database)));
                    }
                    return Ok(());
                }
                prop_assert!(got.is_ok(), "{:?}", got);
                let p = got.unwrap();
                bump(&planned);
                prop_assert_eq!(&p.database, &database);
                prop_assert_eq!(&p.template, &template);

                prop_assert_eq!(p.drop_sql.len(), 1);
                let dropped = p.drop_sql[0]
                    .strip_prefix("DROP DATABASE IF EXISTS ")
                    .and_then(|s| read_quoted(s, '"'));
                prop_assert_eq!(&dropped, &Some((database.clone(), " WITH (FORCE);")));
                prop_assert_ne!(&dropped.unwrap().0, &kept);

                prop_assert_eq!(p.create_sql.len(), 2);
                let disconnected = p.create_sql[0]
                    .strip_prefix(
                        "SELECT pg_terminate_backend(pid) FROM pg_stat_activity WHERE datname = ",
                    )
                    .and_then(|s| read_quoted(s, '\''));
                prop_assert_eq!(
                    disconnected,
                    Some((kept.clone(), " AND pid <> pg_backend_pid();"))
                );
                let created = p.create_sql[1]
                    .strip_prefix("CREATE DATABASE ")
                    .and_then(|s| read_quoted(s, '"'));
                prop_assert!(created.is_some(), "{}", p.create_sql[1]);
                let (created, rest) = created.unwrap();
                prop_assert_eq!(&created, &database);
                let source = rest
                    .strip_prefix(" TEMPLATE ")
                    .and_then(|s| read_quoted(s, '"'));
                prop_assert_eq!(source, Some((template, ";")));

                prop_assert_ne!(&p.maintenance_db, &kept);
                prop_assert_ne!(&p.maintenance_db, &database);
                Ok(())
            },
        )
        .unwrap();
    reached(&[
        ("template is the database", &exact, 14),
        ("template truncates to the database", &truncated, 15),
        ("planned", &planned, 83),
        ("NUL rejected", &nul, 20),
    ]);
}

#[test]
fn url_parses_back() {
    let (escaped, no_password, empty_password) = (Cell::new(0), Cell::new(0), Cell::new(0));
    let host = select(&["127.0.0.1", "localhost", "::1", "[::1]"][..]);
    TestRunner::new(config())
        .run(
            &(key(), text(), password(), host, any::<u16>()),
            |(key, user, password, host, port)| {
                let svc = service(user.clone(), password.clone(), "app".into());
                let Ok(p) = plan(&svc, &key) else {
                    let nul = user.contains('\0') || password.is_some_and(|p| p.contains('\0'));
                    prop_assert!(nul, "refused without a NUL");
                    return Ok(());
                };
                let url = p.database_url(host, port);
                if url.contains('%') {
                    bump(&escaped);
                }
                match password.as_deref() {
                    None => bump(&no_password),
                    Some("") => bump(&empty_password),
                    Some(_) => (),
                }
                let want = Url {
                    user,
                    password,
                    host: host.trim_matches(['[', ']']).to_string(),
                    port,
                    database: database_name(&key),
                };
                prop_assert_eq!(parse_url(&url), Some(want), "{}", url);
                Ok(())
            },
        )
        .unwrap();
    reached(&[
        ("escaped character", &escaped, 109),
        ("no password", &no_password, 17),
        ("empty password", &empty_password, 23),
    ]);
}

fn garbage() -> impl Strategy<Value = Value> {
    prop_oneof![
        Just(Value::Null),
        any::<bool>().prop_map(Value::from),
        any::<i64>().prop_map(Value::from),
        text().prop_map(Value::from),
        text().prop_map(|t| json!([t, 1])),
        text().prop_map(|t| json!({ t: [] })),
    ]
}

/// What to break in a compose model.
#[derive(Debug, Clone, Copy)]
enum Damage {
    /// Replace the value at this path.
    Replace(&'static str),
    /// Replace one environment entry.
    Entry,
    /// Cut the image, or one environment entry, short.
    Cut(bool),
}

fn damage() -> impl Strategy<Value = Damage> {
    const PATHS: [&str; 5] = [
        "",
        "/services",
        "/services/db",
        "/services/db/image",
        "/services/db/environment",
    ];
    prop_oneof![
        5 => select(&PATHS[..]).prop_map(Damage::Replace),
        3 => Just(Damage::Entry),
        3 => any::<bool>().prop_map(Damage::Cut),
    ]
}

/// A random entry of the service's environment, map or list.
fn entry(model: &mut Value, pick: Index) -> &mut Value {
    match model.pointer_mut("/services/db/environment").unwrap() {
        Value::Array(list) => {
            let at = pick.index(list.len());
            &mut list[at]
        }
        Value::Object(map) => {
            let at = pick.index(map.len());
            map.values_mut().nth(at).unwrap()
        }
        other => panic!("not an environment: {other}"),
    }
}

#[test]
fn detect_never_panics() {
    let (found, refused, planned) = (Cell::new(0), Cell::new(0), Cell::new(0));
    let env = (text(), password(), text(), 1..=u16::MAX, any::<bool>());
    let broken = (damage(), garbage(), any::<Index>(), any::<Index>());
    TestRunner::new(config())
        .run(
            &(key(), env, broken),
            |(key, (user, password, template, port, list), (damage, junk, pick, at))| {
                let mut vars = vec![
                    ("POSTGRES_USER", user.clone()),
                    ("POSTGRES_DB", template.clone()),
                    ("PGPORT", port.to_string()),
                ];
                if let Some(p) = &password {
                    vars.push(("POSTGRES_PASSWORD", p.clone()));
                }
                let env: Value = if list {
                    vars.iter().map(|(k, v)| format!("{k}={v}")).collect()
                } else {
                    let vars = vars.into_iter();
                    Value::Object(vars.map(|(k, v)| (k.to_string(), v.into())).collect())
                };
                let mut model = json!({"services": {
                    "db": {"image": "postgres:16", "environment": env},
                    "web": {"image": "node:20"},
                }});
                let or = |s: String, default: &str| {
                    if s.is_empty() {
                        default.to_string()
                    } else {
                        s
                    }
                };
                let user = or(user, "postgres");
                let template = or(template, &user);
                let mut want = service(user, password, template);
                want.container_port = port;
                prop_assert_eq!(detect(&model), Ok(vec![want]));

                match damage {
                    Damage::Replace(path) => *model.pointer_mut(path).unwrap() = junk,
                    Damage::Entry => *entry(&mut model, pick) = junk,
                    Damage::Cut(image) => {
                        let target = if image {
                            model.pointer_mut("/services/db/image").unwrap()
                        } else {
                            entry(&mut model, pick)
                        };
                        let s = target.as_str().unwrap();
                        *target = s[..cut_point(s, at)].into();
                    }
                }
                match detect(&model) {
                    Err(_) => bump(&refused),
                    Ok(services) => {
                        for svc in &services {
                            bump(&found);
                            if let Ok(p) = plan(svc, &key) {
                                bump(&planned);
                                let _ = (p.database_url("::1", port), p.to_string());
                            }
                        }
                    }
                }
                Ok(())
            },
        )
        .unwrap();
    reached(&[
        ("damaged model still has a service", &found, 40),
        ("damaged model refused", &refused, 66),
        ("damaged model planned", &planned, 33),
    ]);
}
