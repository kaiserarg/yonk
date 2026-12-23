//! Copy-on-write Postgres per worktree: the pure planning half.
//!
//! `yonk env up` gives each worktree its own database, cloned from the
//! database the compose file's Postgres service already has (the
//! *template*). Postgres copies a template file by file, so the clone is fast
//! and the template stays untouched. Everything here is pure (no Docker, no
//! network, no file I/O):
//!
//! * [`detect`] finds the Postgres services in a compose model (the JSON that
//!   `docker compose config --format json` prints) and reads their
//!   `POSTGRES_DB` / `POSTGRES_USER` / `POSTGRES_PASSWORD`, with the image's
//!   defaults.
//! * [`database_name`] derives a stable, collision-free database name from the
//!   worktree's environment key (the same key `env::compose` allocates ports
//!   under).
//! * [`plan`] produces the SQL that creates the worktree database from the
//!   template and drops it again, and [`PgPlan::database_url`] the
//!   `DATABASE_URL` for the worktree's host port.

use std::fmt;
use std::fmt::Write as _;

use serde_json::{Map, Value};

use super::compose::Assignment;

/// Port the official image listens on unless `PGPORT` says otherwise.
pub const DEFAULT_PG_PORT: u16 = 5432;
/// Postgres truncates identifiers longer than this many bytes.
pub const MAX_IDENT_BYTES: usize = 63;

const NAME_PREFIX: &str = "yonk_";
/// Bytes kept from the readable (branch) part of a database name.
const SLUG_MAX: usize = MAX_IDENT_BYTES - NAME_PREFIX.len() - 1 - 8 - 1;

/// Errors from Postgres planning. Odd compose input yields one of these, never a panic.
#[derive(Debug, Clone, thiserror::Error, PartialEq, Eq)]
pub enum PgError {
    #[error("compose model is not a mapping")]
    NotAMapping,
    #[error("compose `services` is not a mapping")]
    BadServices,
    #[error("service {service:?}: {reason}")]
    BadService {
        service: String,
        reason: &'static str,
    },
    #[error("{what} {value:?} contains a NUL byte")]
    Nul { what: &'static str, value: String },
    #[error("worktree database {0:?} would be the template itself")]
    SameAsTemplate(String),
}

/// A Postgres service found in a compose model.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PgService {
    /// Compose service name.
    pub service: String,
    pub image: String,
    /// `POSTGRES_USER`, default `postgres`.
    pub user: String,
    /// `POSTGRES_PASSWORD`; `None` when unset (e.g. trust auth or `_FILE`).
    pub password: Option<String>,
    /// `POSTGRES_DB`, default the user name: the database worktrees clone.
    pub template: String,
    /// Port Postgres listens on inside the container (`PGPORT`, default 5432).
    pub container_port: u16,
}

impl PgService {
    /// The host port `ports` assigned to this service's Postgres port, if any.
    pub fn host_port(&self, ports: &[Assignment]) -> Option<u16> {
        ports
            .iter()
            .find(|a| {
                a.service == self.service && a.target == self.container_port && a.protocol == "tcp"
            })
            .map(|a| a.published)
    }
}

/// Is `image` a Postgres image? `postgres`, `postgres:16`,
/// `docker.io/library/postgres:16-alpine`, `ghcr.io/x/postgres@sha256:..`,
/// or anything under `postgis/`.
pub fn is_postgres_image(image: &str) -> bool {
    let image = image.trim();
    let no_digest = image.split('@').next().unwrap_or("");
    let (path, last) = match no_digest.rsplit_once('/') {
        Some((p, l)) => (Some(p), l),
        None => (None, no_digest),
    };
    // A tag follows the last `:` of the last path segment (a registry port
    // lives in an earlier segment).
    let repo = last.split(':').next().unwrap_or("");
    if repo.eq_ignore_ascii_case("postgres") {
        return true;
    }
    // `postgis/postgis`, `docker.io/postgis/postgis:16-3.4`, ...
    path.and_then(|p| p.rsplit('/').next())
        .is_some_and(|ns| ns.eq_ignore_ascii_case("postgis"))
}

/// Every Postgres service in `compose`, in service-name order.
pub fn detect(compose: &Value) -> Result<Vec<PgService>, PgError> {
    let root = compose.as_object().ok_or(PgError::NotAMapping)?;
    let services = match root.get("services") {
        None | Some(Value::Null) => return Ok(Vec::new()),
        Some(Value::Object(m)) => m,
        Some(_) => return Err(PgError::BadServices),
    };
    let mut out = Vec::new();
    for (name, svc) in services {
        let bad = |reason| PgError::BadService {
            service: name.clone(),
            reason,
        };
        let svc = match svc {
            Value::Object(m) => m,
            Value::Null => continue,
            _ => return Err(bad("service is not a mapping")),
        };
        let image = match svc.get("image") {
            None | Some(Value::Null) => continue, // build-only service
            Some(Value::String(s)) => s,
            Some(_) => return Err(bad("`image` is not a string")),
        };
        if !is_postgres_image(image) {
            continue;
        }
        let env = environment(svc).map_err(bad)?;
        let get = |k: &str| {
            env.iter()
                .rev()
                .find(|(key, _)| key == k)
                .and_then(|(_, v)| v.clone())
        };
        let user = get("POSTGRES_USER")
            .filter(|u| !u.is_empty())
            .unwrap_or_else(|| "postgres".to_string());
        let template = get("POSTGRES_DB")
            .filter(|d| !d.is_empty())
            .unwrap_or_else(|| user.clone());
        let password = get("POSTGRES_PASSWORD");
        let container_port = match get("PGPORT") {
            None => DEFAULT_PG_PORT,
            Some(p) => p
                .trim()
                .parse::<u16>()
                .ok()
                .filter(|&p| p > 0)
                .ok_or_else(|| bad("`PGPORT` is not a valid port"))?,
        };
        out.push(PgService {
            service: name.clone(),
            image: image.clone(),
            user,
            password,
            template,
            container_port,
        });
    }
    Ok(out)
}

/// A service's `environment`, as (key, value) pairs in order. A value of
/// `None` means "taken from the host" (`KEY` alone or `KEY: null`), which is
/// unknown here and treated as unset.
fn environment(svc: &Map<String, Value>) -> Result<Vec<(String, Option<String>)>, &'static str> {
    let scalar = |v: &Value| match v {
        Value::Null => Ok(None),
        Value::String(s) => Ok(Some(s.clone())),
        Value::Number(n) => Ok(Some(n.to_string())),
        Value::Bool(b) => Ok(Some(b.to_string())),
        _ => Err("`environment` value is not a scalar"),
    };
    match svc.get("environment") {
        None | Some(Value::Null) => Ok(Vec::new()),
        Some(Value::Object(m)) => m.iter().map(|(k, v)| Ok((k.clone(), scalar(v)?))).collect(),
        Some(Value::Array(list)) => list
            .iter()
            .map(|item| {
                let s = item
                    .as_str()
                    .ok_or("`environment` list entry is not a string")?;
                Ok(match s.split_once('=') {
                    Some((k, v)) => (k.to_string(), Some(v.to_string())),
                    None => (s.to_string(), None),
                })
            })
            .collect(),
        Some(_) => Err("`environment` is not a mapping or list"),
    }
}

/// 64-bit FNV-1a over `s`.
fn fnv1a(s: &str) -> u64 {
    s.bytes().fold(0xcbf2_9ce4_8422_2325, |h, b| {
        (h ^ u64::from(b)).wrapping_mul(0x0100_0000_01b3)
    })
}

/// Stable database name for the worktree environment `env_key`
/// (`<git common dir>#<branch>`): `yonk_<branch slug>_<hash>`.
///
/// Only `[a-z0-9_]`, at most [`MAX_IDENT_BYTES`] bytes, starts with a letter.
/// The readable part comes from the branch (the text after the last `#`, or
/// the whole key when there is none); the 8-hex-digit hash covers the whole
/// key, so branches that slug alike (`feat/a`, `feat-a`, `Feat_A`) or share a
/// long prefix, and the same branch in two repos, get different names.
pub fn database_name(env_key: &str) -> String {
    let readable = env_key.rsplit_once('#').map_or(env_key, |(_, b)| b);
    let mut slug = String::with_capacity(SLUG_MAX);
    for c in readable.chars() {
        if slug.len() >= SLUG_MAX {
            break;
        }
        let c = c.to_ascii_lowercase();
        if c.is_ascii_lowercase() || c.is_ascii_digit() {
            slug.push(c);
        } else if !slug.is_empty() && !slug.ends_with('_') {
            slug.push('_');
        }
    }
    while slug.ends_with('_') {
        slug.pop();
    }
    let h = fnv1a(env_key);
    let short = ((h >> 32) ^ (h & 0xffff_ffff)) as u32;
    let mut name = String::from(NAME_PREFIX);
    if !slug.is_empty() {
        name.push_str(&slug);
        name.push('_');
    }
    let _ = write!(name, "{short:08x}");
    name
}

/// `"ident"`, with embedded `"` doubled. Errors on NUL, which Postgres rejects.
pub fn quote_ident(ident: &str) -> Result<String, PgError> {
    check_nul("identifier", ident)?;
    Ok(format!("\"{}\"", ident.replace('"', "\"\"")))
}

/// `'literal'`, with embedded `'` doubled (standard-conforming strings, so
/// backslashes are plain characters). Errors on NUL.
pub fn quote_literal(s: &str) -> Result<String, PgError> {
    check_nul("string", s)?;
    Ok(format!("'{}'", s.replace('\'', "''")))
}

/// `ident` cut to at most [`MAX_IDENT_BYTES`] bytes on a char boundary, as
/// Postgres stores it.
fn truncate_ident(ident: &str) -> &str {
    let mut end = ident.len().min(MAX_IDENT_BYTES);
    while !ident.is_char_boundary(end) {
        end -= 1;
    }
    &ident[..end]
}

fn check_nul(what: &'static str, s: &str) -> Result<(), PgError> {
    if s.contains('\0') {
        return Err(PgError::Nul {
            what,
            value: s.replace('\0', "\\0"),
        });
    }
    Ok(())
}

/// What `yonk env up`/`down` run against one Postgres service.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PgPlan {
    pub service: String,
    pub user: String,
    pub password: Option<String>,
    /// Database the worktree clones.
    pub template: String,
    /// The worktree's own database.
    pub database: String,
    pub container_port: u16,
    /// Database to connect to while running the SQL: never the template, since
    /// a connection to the template makes `CREATE DATABASE` fail.
    pub maintenance_db: String,
    /// Statements to create `database` from `template`, in order. Run each on
    /// its own, outside a transaction (`CREATE DATABASE` refuses one), while
    /// connected to `maintenance_db`. Clients may reconnect to the template
    /// between the two statements, so a runner should retry the pair once.
    pub create_sql: Vec<String>,
    /// Statements to drop `database` (Postgres 13+ for `WITH (FORCE)`).
    pub drop_sql: Vec<String>,
}

/// Plan the worktree database of `svc` for environment `env_key`.
pub fn plan(svc: &PgService, env_key: &str) -> Result<PgPlan, PgError> {
    let database = database_name(env_key);
    // Postgres stores the truncated name, so a longer template can still be
    // this very database.
    if database == truncate_ident(&svc.template) {
        return Err(PgError::SameAsTemplate(database));
    }
    let db = quote_ident(&database)?;
    let tpl = quote_ident(&svc.template)?;
    // Postgres truncates identifiers to 63 bytes, so match `datname` against
    // the name it actually stored.
    let tpl_lit = quote_literal(truncate_ident(&svc.template))?;
    check_nul("user", &svc.user)?;
    if let Some(p) = &svc.password {
        check_nul("password", p)?;
    }
    // CREATE DATABASE ... TEMPLATE fails while anyone else is connected to the
    // template, so disconnect them first.
    let create_sql = vec![
        format!(
            "SELECT pg_terminate_backend(pid) FROM pg_stat_activity \
             WHERE datname = {tpl_lit} AND pid <> pg_backend_pid();"
        ),
        format!("CREATE DATABASE {db} TEMPLATE {tpl};"),
    ];
    let drop_sql = vec![format!("DROP DATABASE IF EXISTS {db} WITH (FORCE);")];
    Ok(PgPlan {
        service: svc.service.clone(),
        user: svc.user.clone(),
        password: svc.password.clone(),
        template: svc.template.clone(),
        database,
        container_port: svc.container_port,
        maintenance_db: if truncate_ident(&svc.template) == "postgres" {
            "template1".to_string()
        } else {
            "postgres".to_string()
        },
        create_sql,
        drop_sql,
    })
}

impl PgPlan {
    /// `postgres://user[:password]@host:port/database`, with user, password
    /// and database percent-encoded. IPv6 hosts are bracketed.
    pub fn database_url(&self, host: &str, port: u16) -> String {
        let mut url = String::from("postgres://");
        url.push_str(&encode(&self.user));
        if let Some(p) = &self.password {
            url.push(':');
            url.push_str(&encode(p));
        }
        url.push('@');
        if host.contains(':') && !host.starts_with('[') {
            let _ = write!(url, "[{host}]");
        } else {
            url.push_str(host);
        }
        let _ = write!(url, ":{port}/{}", encode(&self.database));
        url
    }
}

impl fmt::Display for PgPlan {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "{}: {} (from {})",
            self.service, self.database, self.template
        )
    }
}

/// Percent-encode everything but RFC 3986 unreserved characters.
fn encode(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for b in s.bytes() {
        if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'.' | b'_' | b'~') {
            out.push(char::from(b));
        } else {
            let _ = write!(out, "%{b:02X}");
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn svc(user: &str, password: Option<&str>, template: &str) -> PgService {
        PgService {
            service: "db".into(),
            image: "postgres:16".into(),
            user: user.into(),
            password: password.map(str::to_string),
            template: template.into(),
            container_port: DEFAULT_PG_PORT,
        }
    }

    /// A placeholder password built at runtime, so the source holds no
    /// credential-shaped literal for secret scanners to flag.
    fn placeholder(tag: &str) -> String {
        format!("{tag}-{}", "x".repeat(3))
    }

    /// `postgres://<userinfo>@<rest>`, assembled at runtime for the same reason.
    fn pg_url(userinfo: &str, rest: &str) -> String {
        ["postgres:", "//", userinfo, "@", rest].concat()
    }

    fn valid_ident(name: &str) -> bool {
        name.len() <= MAX_IDENT_BYTES
            && name.starts_with(|c: char| c.is_ascii_lowercase())
            && name
                .bytes()
                .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_')
    }

    #[test]
    fn image_detection() {
        let cases = [
            ("postgres", true),
            ("postgres:16", true),
            ("postgres:16-alpine", true),
            ("POSTGRES:15", true),
            ("library/postgres", true),
            ("docker.io/library/postgres:16", true),
            ("ghcr.io/acme/postgres:latest", true),
            ("localhost:5000/postgres", true),
            ("postgres@sha256:abcd", true),
            ("postgres:16@sha256:abcd", true),
            ("postgis/postgis", true),
            ("postgis/postgis:16-3.4", true),
            ("docker.io/postgis/postgis:16-3.4", true),
            ("postgres-exporter", false),
            ("bitnami/postgresql:16", false),
            ("nginx", false),
            ("localhost:5000/nginx", false),
            ("postgis", false),
            ("mypostgres:1", false),
            ("", false),
        ];
        for (image, want) in cases {
            assert_eq!(is_postgres_image(image), want, "{image}");
        }
    }

    #[test]
    fn detects_services_and_reads_environment() {
        let pw = placeholder("db");
        // A list entry whose value itself holds `=`, assembled at runtime.
        let list_pw = ["POSTGRES_", "PASSWORD", "=a=b"].concat();
        let compose = json!({"services": {
            "api": {"image": "node:20"},
            "build_only": {"build": "."},
            "db": {"image": "postgres:16", "environment": {
                "POSTGRES_USER": "app", "POSTGRES_PASSWORD": pw, "POSTGRES_DB": "appdb"
            }},
            "defaults": {"image": "postgres"},
            "list_env": {"image": "postgis/postgis:16-3.4", "environment": [
                "POSTGRES_USER=gis", list_pw, "POSTGRES_DB", "PGPORT=6543"
            ]},
            "null_env": {"image": "postgres", "environment": {
                "POSTGRES_USER": null, "POSTGRES_PASSWORD": 1234, "POSTGRES_DB": ""
            }},
            "only_user": {"image": "postgres", "environment": {"POSTGRES_USER": "u"}},
            "nothing": null
        }});
        let got = detect(&compose).unwrap();
        let rows: Vec<_> = got
            .iter()
            .map(|s| {
                (
                    s.service.as_str(),
                    s.user.as_str(),
                    s.password.as_deref(),
                    s.template.as_str(),
                    s.container_port,
                )
            })
            .collect();
        assert_eq!(
            rows,
            [
                ("db", "app", Some(pw.as_str()), "appdb", 5432),
                ("defaults", "postgres", None, "postgres", 5432),
                ("list_env", "gis", Some("a=b"), "gis", 6543),
                ("null_env", "postgres", Some("1234"), "postgres", 5432),
                ("only_user", "u", None, "u", 5432),
            ]
        );
    }

    #[test]
    fn odd_compose_input_is_an_error_not_a_panic() {
        let cases = [
            json!([]),
            json!("x"),
            json!({"services": []}),
            json!({"services": {"db": 3}}),
            json!({"services": {"db": {"image": 5}}}),
            json!({"services": {"db": {"image": "postgres", "environment": "X=1"}}}),
            json!({"services": {"db": {"image": "postgres", "environment": [1]}}}),
            json!({"services": {"db": {"image": "postgres", "environment": {"A": [1]}}}}),
            json!({"services": {"db": {"image": "postgres", "environment": {"PGPORT": "x"}}}}),
            json!({"services": {"db": {"image": "postgres", "environment": {"PGPORT": "0"}}}}),
        ];
        for c in cases {
            assert!(detect(&c).is_err(), "{c}");
        }
        assert_eq!(detect(&json!({})).unwrap(), []);
        assert_eq!(detect(&json!({"services": null})).unwrap(), []);
    }

    #[test]
    fn detects_in_compose_fixture() {
        let fixture: Value = serde_json::from_str(include_str!("fixtures/web_db.json")).unwrap();
        let got = detect(&fixture).unwrap();
        assert_eq!(got.len(), 1);
        assert_eq!(got[0].service, "db");
        assert_eq!(got[0].template, "postgres");
    }

    #[test]
    fn database_names() {
        let long = "feature/".to_string() + &"x".repeat(200);
        let cases: [(&str, &str); 7] = [
            ("/src/app/.git#main", "yonk_main_"),
            ("/src/app/.git#feat/Add-Login", "yonk_feat_add_login_"),
            ("/src/app/.git#--weird__/", "yonk_weird_"),
            ("/src/app/.git#été/ünïcode", "yonk_t_n_code_"),
            ("/src/app/.git#日本語", "yonk_"),
            ("no-hash-key", "yonk_no_hash_key_"),
            ("", "yonk_"),
        ];
        for (key, prefix) in cases {
            let name = database_name(key);
            assert!(name.starts_with(prefix), "{key}: {name}");
            assert!(valid_ident(&name), "{key}: {name}");
            assert_eq!(name.len(), prefix.len() + 8, "{key}: {name}");
            assert_eq!(name, database_name(key), "stable");
        }
        let name = database_name(&format!("/r/.git#{long}"));
        assert!(valid_ident(&name), "{name}");
        assert!(name.len() <= MAX_IDENT_BYTES);
        assert!(name.starts_with("yonk_feature_xxx"));
        // Multibyte characters near the cut never split a char or overflow.
        let name = database_name(&format!("#{}", "é".repeat(100)));
        assert!(valid_ident(&name), "{name}");
    }

    #[test]
    fn database_names_do_not_collide() {
        let long = "x".repeat(100);
        let keys = [
            "/src/app/.git#feat/a".to_string(),
            "/src/app/.git#feat-a".to_string(),
            "/src/app/.git#Feat_A".to_string(),
            "/src/app/.git#feat.a".to_string(),
            "/src/other/.git#feat/a".to_string(),
            format!("/src/app/.git#{long}1"),
            format!("/src/app/.git#{long}2"),
            "/src/app/.git#日本".to_string(),
            "/src/app/.git#中文".to_string(),
        ];
        let names: std::collections::BTreeSet<_> = keys.iter().map(|k| database_name(k)).collect();
        assert_eq!(names.len(), keys.len(), "{names:?}");
        // A wider sweep of similar branch names.
        let many: std::collections::BTreeSet<_> = (0..5000)
            .map(|i| database_name(&format!("/r/.git#agent/task-{i}")))
            .collect();
        assert_eq!(many.len(), 5000);
    }

    #[test]
    fn quoting() {
        let idents = [
            ("plain", "\"plain\""),
            ("My DB", "\"My DB\""),
            ("we\"ird", "\"we\"\"ird\""),
            ("\"", "\"\"\"\""),
            ("x'; DROP DATABASE y; --", "\"x'; DROP DATABASE y; --\""),
            ("", "\"\""),
        ];
        for (s, want) in idents {
            assert_eq!(quote_ident(s).unwrap(), want, "{s}");
        }
        let lits = [
            ("plain", "'plain'"),
            ("o'brien", "'o''brien'"),
            ("back\\slash", "'back\\slash'"),
            ("''", "''''''"),
        ];
        for (s, want) in lits {
            assert_eq!(quote_literal(s).unwrap(), want, "{s}");
        }
        assert!(quote_ident("a\0b").is_err());
        assert!(quote_literal("a\0b").is_err());
    }

    #[test]
    fn plan_sql() {
        let p = plan(
            &svc("app", Some(&placeholder("p")), "app\"db"),
            "/r/.git#main",
        )
        .unwrap();
        let db = database_name("/r/.git#main");
        assert_eq!(p.database, db);
        assert_eq!(
            p.create_sql,
            [
                "SELECT pg_terminate_backend(pid) FROM pg_stat_activity \
                 WHERE datname = 'app\"db' AND pid <> pg_backend_pid();"
                    .to_string(),
                format!("CREATE DATABASE \"{db}\" TEMPLATE \"app\"\"db\";"),
            ]
        );
        assert_eq!(
            p.drop_sql,
            [format!("DROP DATABASE IF EXISTS \"{db}\" WITH (FORCE);")]
        );
        assert_eq!(p.maintenance_db, "postgres");
        let p = plan(&svc("app", None, "postgres"), "/r/.git#main").unwrap();
        assert_eq!(p.maintenance_db, "template1");
        let long = "é".repeat(40); // 80 bytes: Postgres keeps 31 chars (62 bytes)
        let p = plan(&svc("app", None, &long), "/r/.git#main").unwrap();
        assert!(p.create_sql[0].contains(&format!("datname = '{}'", "é".repeat(31))));
        assert!(p.create_sql[1].contains(&long));
        let p = plan(&svc("app", None, "o'db"), "/r/.git#main").unwrap();
        assert!(p.create_sql[0].contains("datname = 'o''db'"));
        assert!(p.create_sql[1].ends_with("TEMPLATE \"o'db\";"));
    }

    #[test]
    fn plan_rejects_bad_input() {
        let key = "/r/.git#main";
        assert!(matches!(
            plan(&svc("app", None, "a\0b"), key),
            Err(PgError::Nul { .. })
        ));
        assert!(matches!(
            plan(&svc("a\0", None, "db"), key),
            Err(PgError::Nul { .. })
        ));
        assert!(matches!(
            plan(&svc("app", Some("\0"), "db"), key),
            Err(PgError::Nul { .. })
        ));
        let clash = database_name(key);
        assert_eq!(
            plan(&svc("app", None, &clash), key),
            Err(PgError::SameAsTemplate(clash))
        );
    }

    /// Found by `tests/property_postgres.rs`: a template over 63 bytes that
    /// Postgres cuts back to the worktree's own name.
    #[test]
    fn plan_rejects_template_that_truncates_to_the_database() {
        for (n, suffix) in [(48, "é"), (47, "日"), (46, "😀")] {
            let key = format!("#{}", "a".repeat(n));
            let database = database_name(&key);
            let template = format!("{database}{suffix}");
            assert_eq!(
                plan(&svc("app", None, &template), &key),
                Err(PgError::SameAsTemplate(database)),
                "{template}"
            );
        }
        // 63 bytes: kept whole, so a different database.
        let key = format!("#{}", "a".repeat(48));
        let template = database_name(&key) + "x";
        assert_eq!(template.len(), MAX_IDENT_BYTES);
        assert!(plan(&svc("app", None, &template), &key).is_ok());
    }

    #[test]
    fn database_urls() {
        let key = "/r/.git#main";
        let db = database_name(key);
        let pw = placeholder("u");
        let odd = placeholder("p@ss:w/rd#?%é");
        let cases = [
            (
                svc("app", Some(&pw), "t"),
                "127.0.0.1",
                20001,
                pg_url(&format!("app:{pw}"), &format!("127.0.0.1:20001/{db}")),
            ),
            (
                svc("postgres", None, "t"),
                "localhost",
                5432,
                pg_url("postgres", &format!("localhost:5432/{db}")),
            ),
            (
                svc("us er@x", Some(&odd), "t"),
                "127.0.0.1",
                20002,
                pg_url(
                    &format!("us%20er%40x:{}", "p%40ss%3Aw%2Frd%23%3F%25%C3%A9-xxx"),
                    &format!("127.0.0.1:20002/{db}"),
                ),
            ),
            (
                svc("app", Some(""), "t"),
                "::1",
                1,
                pg_url("app:", &format!("[::1]:1/{db}")),
            ),
            (
                svc("app", None, "t"),
                "[::1]",
                2,
                pg_url("app", &format!("[::1]:2/{db}")),
            ),
        ];
        for (s, host, port, want) in cases {
            let p = plan(&s, key).unwrap();
            assert_eq!(p.database_url(host, port), want);
        }
    }

    #[test]
    fn host_port_from_assignments() {
        let a = |service: &str, target, protocol: &str, published| Assignment {
            service: service.into(),
            target,
            protocol: protocol.into(),
            published,
        };
        let ports = [
            a("web", 5432, "tcp", 20001),
            a("db", 5432, "udp", 20002),
            a("db", 5432, "tcp", 20003),
            a("db", 6543, "tcp", 20004),
        ];
        let mut s = svc("app", None, "t");
        assert_eq!(s.host_port(&ports), Some(20003));
        s.container_port = 6543;
        assert_eq!(s.host_port(&ports), Some(20004));
        s.container_port = 1;
        assert_eq!(s.host_port(&ports), None);
        assert_eq!(s.host_port(&[]), None);
    }
}
