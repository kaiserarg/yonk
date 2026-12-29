//! Per-worktree compose environments: stable, collision-free host ports.
//!
//! `yonk env up` starts a worktree's docker-compose services under their own
//! compose project, with every published port moved to a host port that is
//! unique to the worktree's branch. Everything here is pure (no Docker, no
//! file I/O) so it can be tested over compose fixtures:
//!
//! * [`project_name`] derives a compose project name from repo + branch,
//!   unique per clone.
//! * [`PortRegistry`] remembers which host ports each environment holds and
//!   allocates new ones. Allocation is deterministic (a hash of the
//!   environment and the port key picks the first probe), sticky (an
//!   environment keeps its ports across runs) and never hands out a port held
//!   by another environment.
//! * [`plan`] rewrites a normalized compose model (the JSON that
//!   `docker compose config --format json` prints; short port syntax is
//!   accepted too) so that its ports, container names and explicitly named
//!   volumes and networks no longer clash with other worktrees.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt;
use std::net::IpAddr;

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

/// First host port handed out by default. Below the Linux ephemeral range
/// (32768-60999), above most well-known development ports.
pub const DEFAULT_PORT_BASE: u16 = 20000;
/// Number of host ports in the default range (20000-29999).
pub const DEFAULT_PORT_SPAN: u16 = 10000;

/// Errors from compose rewriting and port allocation.
#[derive(Debug, thiserror::Error, PartialEq, Eq)]
pub enum ComposeError {
    #[error("compose model is not a mapping")]
    NotAMapping,
    #[error("compose `{0}` is not a mapping")]
    BadSection(&'static str),
    #[error("service {service:?}: invalid port {spec:?}: {reason}")]
    BadPort {
        service: String,
        spec: String,
        reason: &'static str,
    },
    #[error("invalid port range: base {base}, span {span}")]
    BadRange { base: u16, span: u16 },
    #[error("no free host port left in {base}-{last} (need {needed} more)")]
    Exhausted { base: u16, last: u16, needed: usize },
}

/// A contiguous range of host ports to allocate from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PortRange {
    base: u16,
    span: u16,
}

impl PortRange {
    /// `span` ports starting at `base`. Port 0 and ranges past 65535 are rejected.
    pub fn new(base: u16, span: u16) -> Result<Self, ComposeError> {
        let ok = base > 0 && span > 0 && u32::from(base) + u32::from(span) - 1 <= 65535;
        if ok {
            Ok(PortRange { base, span })
        } else {
            Err(ComposeError::BadRange { base, span })
        }
    }

    pub fn base(&self) -> u16 {
        self.base
    }

    /// The last port in the range.
    pub fn last(&self) -> u16 {
        self.base + (self.span - 1)
    }

    pub fn contains(&self, port: u16) -> bool {
        (self.base..=self.last()).contains(&port)
    }

    /// The `i`-th port of the range, wrapping around.
    fn nth(&self, i: u64) -> u16 {
        // `i % span` < span <= 65535 - base + 1, so the sum fits in a u16.
        let off = u16::try_from(i % u64::from(self.span)).unwrap_or(0);
        self.base + off
    }
}

impl Default for PortRange {
    fn default() -> Self {
        PortRange {
            base: DEFAULT_PORT_BASE,
            span: DEFAULT_PORT_SPAN,
        }
    }
}

/// Identifies one container port of one service: `web:80/tcp`.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct PortKey {
    pub service: String,
    pub target: u16,
    pub protocol: String,
}

impl fmt::Display for PortKey {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}:{}/{}", self.service, self.target, self.protocol)
    }
}

/// A host port assigned to one container port of an environment.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub struct Assignment {
    pub service: String,
    pub target: u16,
    pub protocol: String,
    pub published: u16,
}

impl Assignment {
    pub fn key(&self) -> PortKey {
        PortKey {
            service: self.service.clone(),
            target: self.target,
            protocol: self.protocol.clone(),
        }
    }

    /// Environment variable name for this port: `YONK_PORT_WEB_80`
    /// (`_UDP`/`_SCTP` suffix for non-TCP ports).
    pub fn env_var(&self) -> String {
        let mut name = String::from("YONK_PORT_");
        name.extend(self.service.chars().map(|c| {
            if c.is_ascii_alphanumeric() {
                c.to_ascii_uppercase()
            } else {
                '_'
            }
        }));
        name.push('_');
        name.push_str(&self.target.to_string());
        if self.protocol != "tcp" {
            name.push('_');
            name.push_str(&self.protocol.to_ascii_uppercase());
        }
        name
    }
}

/// Host ports held by every environment, keyed by environment id (repo +
/// branch). Persisted as JSON by the CLI.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct PortRegistry {
    #[serde(default)]
    pub version: u32,
    #[serde(default)]
    pub envs: BTreeMap<String, Vec<Assignment>>,
}

impl PortRegistry {
    /// The ports `env` holds (empty if none).
    pub fn assignments(&self, env: &str) -> &[Assignment] {
        self.envs.get(env).map_or(&[], Vec::as_slice)
    }

    /// Forget `env`'s ports. Returns whether it held any.
    pub fn release(&mut self, env: &str) -> bool {
        self.envs.remove(env).is_some()
    }

    /// Give `env` one host port per key and record them, replacing whatever
    /// `env` held before (keys it no longer uses are freed).
    ///
    /// * A key `env` already held keeps its port if that port is still in
    ///   `range` and not held by another environment (stable per branch).
    /// * A new key probes `range` starting at a hash of `env` and the key, and
    ///   takes the first port that no other environment holds, that `env`
    ///   hasn't just taken, and for which `is_free` (e.g. a bind test) is true.
    ///   `is_free` is never asked about ports `env` keeps, since its own
    ///   running containers may be holding them.
    ///
    /// Returns the assignments in key order. On error nothing is changed.
    pub fn allocate(
        &mut self,
        env: &str,
        keys: &[PortKey],
        range: PortRange,
        mut is_free: impl FnMut(u16) -> bool,
    ) -> Result<Vec<Assignment>, ComposeError> {
        let keys: BTreeSet<&PortKey> = keys.iter().collect();
        let others: BTreeSet<u16> = self
            .envs
            .iter()
            .filter(|(name, _)| name.as_str() != env)
            .flat_map(|(_, a)| a.iter().map(|a| a.published))
            .collect();
        let previous: BTreeMap<PortKey, u16> = self
            .assignments(env)
            .iter()
            .map(|a| (a.key(), a.published))
            .collect();

        let mut chosen: BTreeMap<&PortKey, u16> = BTreeMap::new();
        let mut used: BTreeSet<u16> = BTreeSet::new();
        for key in &keys {
            if let Some(&p) = previous.get(*key) {
                if range.contains(p) && !others.contains(&p) && used.insert(p) {
                    chosen.insert(key, p);
                }
            }
        }
        let mut missing = keys.iter().filter(|k| !chosen.contains_key(**k)).count();
        for key in &keys {
            if chosen.contains_key(*key) {
                continue;
            }
            let start = stable_hash(&[env, &key.to_string()]);
            let found = (0..u64::from(range.span))
                .map(|i| range.nth(start.wrapping_add(i)))
                .find(|p| !others.contains(p) && !used.contains(p) && is_free(*p));
            let Some(p) = found else {
                return Err(ComposeError::Exhausted {
                    base: range.base,
                    last: range.last(),
                    needed: missing,
                });
            };
            used.insert(p);
            chosen.insert(key, p);
            missing -= 1;
        }

        let out: Vec<Assignment> = chosen
            .into_iter()
            .map(|(k, p)| Assignment {
                service: k.service.clone(),
                target: k.target,
                protocol: k.protocol.clone(),
                published: p,
            })
            .collect();
        self.version = 1;
        if out.is_empty() {
            self.envs.remove(env);
        } else {
            self.envs.insert(env.to_string(), out.clone());
        }
        Ok(out)
    }
}

/// 64-bit FNV-1a over the parts, separated by NUL. Stable across Rust
/// releases and platforms, unlike `DefaultHasher`.
fn stable_hash(parts: &[&str]) -> u64 {
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    for (i, part) in parts.iter().enumerate() {
        if i > 0 {
            h ^= 0xff; // separator: ("ab", "c") and ("a", "bc") differ
            h = h.wrapping_mul(0x0100_0000_01b3);
        }
        for b in part.bytes() {
            h ^= u64::from(b);
            h = h.wrapping_mul(0x0100_0000_01b3);
        }
    }
    h
}

/// Lowercase `s`, map anything outside `[a-z0-9]` to `-`, collapse and trim
/// dashes, and cut to `max` characters.
fn slug(s: &str, max: usize) -> String {
    let mut out = String::new();
    for c in s.chars() {
        let c = c.to_ascii_lowercase();
        if c.is_ascii_lowercase() || c.is_ascii_digit() {
            out.push(c);
        } else if !out.is_empty() && !out.ends_with('-') {
            out.push('-');
        }
    }
    out.truncate(max);
    while out.ends_with('-') {
        out.pop();
    }
    out
}

/// Compose project name for `branch` of the repo named `repo`:
/// `yonk-<repo>-<branch>-<hash>`. Valid for compose (lowercase letters,
/// digits, `-`), readable, and unique per (clone, repo, branch) even when two
/// branches slug the same (`feat/a` and `feat-a`).
///
/// `clone` identifies the clone (the absolute git common dir). It goes into
/// the hash only, so two separate clones that share a directory name (say
/// `~/a/app` and `~/b/app`) never share containers, while every worktree of
/// one clone still gets the same name for the same branch.
pub fn project_name(repo: &str, branch: &str, clone: &str) -> String {
    let mut name = String::from("yonk");
    for part in [slug(repo, 20), slug(branch, 30)] {
        if !part.is_empty() {
            name.push('-');
            name.push_str(&part);
        }
    }
    let h = stable_hash(&[repo, branch, clone]);
    name.push_str(&format!("-{:08x}", h >> 32));
    name
}

/// The result of [`plan`]: what to hand to `docker compose`.
#[derive(Debug, Clone, PartialEq)]
pub struct EnvPlan {
    pub project: String,
    /// The rewritten compose model (JSON is valid compose YAML).
    pub compose: Value,
    /// Host ports, in key order.
    pub ports: Vec<Assignment>,
    /// Things the user should know (e.g. host-network services keep their ports).
    pub warnings: Vec<String>,
}

impl EnvPlan {
    /// `KEY=port` lines for a dotenv file, one per assigned port.
    pub fn dotenv(&self) -> String {
        let mut s = format!("COMPOSE_PROJECT_NAME={}\n", self.project);
        for a in &self.ports {
            s.push_str(&format!("{}={}\n", a.env_var(), a.published));
        }
        s
    }
}

/// One `ports:` entry, parsed. A container port range expands to one target each.
#[derive(Debug, Clone, PartialEq)]
struct PortEntry {
    host_ip: Option<String>,
    targets: Vec<u16>,
    protocol: String,
    /// Other long-syntax fields to keep (`mode`, `name`, `app_protocol`, ...).
    extra: Map<String, Value>,
}

/// A binding's place in the output, and its host address.
type Binding<'a> = (usize, Option<&'a str>);

/// Rewrite `compose` for environment `env` under compose project `project`,
/// allocating its host ports in `registry` (see [`PortRegistry::allocate`]).
///
/// * Every published (or to-be-published) container port gets a stable host
///   port from `range`; `host_ip` and protocol are kept. Ports become long
///   syntax. Entries that publish one container port on different `host_ip`s
///   share its host port. An entry whose address another entry for the same
///   container port already covers (the same one, `0.0.0.0` or `::` for its
///   family, or no `host_ip` at all) is dropped, with its extra fields.
/// * Services with `network_mode: host` keep their ports (they cannot be
///   remapped) and produce a warning.
/// * `container_name` gets a `-<project>` suffix; explicitly named volumes and
///   networks that are not `external` get a `<project>_` prefix (unless they
///   already have it), so worktrees never share them by accident.
/// * The top-level `name` is set to `project`.
///
/// On error the registry is unchanged.
pub fn plan(
    compose: &Value,
    project: &str,
    env: &str,
    registry: &mut PortRegistry,
    range: PortRange,
    is_free: impl FnMut(u16) -> bool,
) -> Result<EnvPlan, ComposeError> {
    let mut model = compose.clone();
    let root = model.as_object_mut().ok_or(ComposeError::NotAMapping)?;
    let mut warnings = Vec::new();

    // Parse every service's ports first, so a bad entry fails before allocation.
    let mut parsed: Vec<(String, Vec<PortEntry>)> = Vec::new();
    let mut keys: Vec<PortKey> = Vec::new();
    if let Some(services) = root.get("services") {
        let services = services
            .as_object()
            .ok_or(ComposeError::BadSection("services"))?;
        for (name, svc) in services {
            let Some(ports) = svc.get("ports") else {
                continue;
            };
            let host_net = svc.get("network_mode").and_then(Value::as_str) == Some("host");
            if host_net {
                warnings.push(format!(
                    "service {name:?} uses network_mode: host; its ports are not remapped"
                ));
                continue;
            }
            let entries = parse_ports(name, ports)?;
            for e in &entries {
                keys.extend(e.targets.iter().map(|&t| PortKey {
                    service: name.clone(),
                    target: t,
                    protocol: e.protocol.clone(),
                }));
            }
            parsed.push((name.clone(), entries));
        }
    }

    // Allocate on a copy, committed only once the whole plan succeeded.
    let mut next = registry.clone();
    let ports = next.allocate(env, &keys, range, is_free)?;
    let lookup: BTreeMap<PortKey, u16> = ports.iter().map(|a| (a.key(), a.published)).collect();

    if let Some(services) = root.get_mut("services").and_then(Value::as_object_mut) {
        for (name, entries) in parsed {
            let Some(svc) = services.get_mut(&name).and_then(Value::as_object_mut) else {
                continue;
            };
            // One container port is one key with one host port, however often
            // it is published (`8080:80` and `8081:80`). Emit it once per
            // address: Docker can't bind the same address and port twice, but
            // `127.0.0.1` and `::1` can share a port number.
            let flat: Vec<(u16, &PortEntry)> = entries
                .iter()
                .flat_map(|e| e.targets.iter().map(move |&t| (t, e)))
                .collect();
            let mut bindings: BTreeMap<(u16, &str), Vec<Binding>> = BTreeMap::new();
            for (i, (t, e)) in flat.iter().enumerate() {
                let same_port = bindings.entry((*t, &e.protocol)).or_default();
                same_port.push((i, e.host_ip.as_deref()));
            }
            let mut out = Vec::new();
            for (i, &(t, e)) in flat.iter().enumerate() {
                let key = PortKey {
                    service: name.clone(),
                    target: t,
                    protocol: e.protocol.clone(),
                };
                let Some(&published) = lookup.get(&key) else {
                    return Err(ComposeError::BadPort {
                        service: name.clone(),
                        spec: key.to_string(),
                        reason: "no host port was allocated for it",
                    });
                };
                let ip = e.host_ip.as_deref();
                let same_port = bindings.get(&(t, e.protocol.as_str()));
                // Of two bindings that cover each other, the earlier one stays.
                let covered = same_port.into_iter().flatten().any(|&(j, other)| {
                    j != i && covers(other, ip) && (j < i || !covers(ip, other))
                });
                if covered {
                    continue;
                }
                let mut m = e.extra.clone();
                m.insert("target".into(), Value::from(t));
                m.insert("published".into(), Value::from(published.to_string()));
                m.insert("protocol".into(), Value::from(e.protocol.clone()));
                if let Some(ip) = ip {
                    m.insert("host_ip".into(), Value::from(ip));
                }
                out.push(Value::Object(m));
            }
            svc.insert("ports".into(), Value::Array(out));
        }
        for svc in services.values_mut().filter_map(Value::as_object_mut) {
            if let Some(Value::String(cn)) = svc.get_mut("container_name") {
                *cn = format!("{cn}-{project}");
            }
        }
    }

    // `docker compose config` already prefixes default names with the project
    // it ran under; swap that prefix for ours instead of stacking both.
    let original = root.get("name").and_then(Value::as_str).map(str::to_string);
    for section in ["volumes", "networks"] {
        let Some(defs) = root.get_mut(section) else {
            continue;
        };
        if defs.is_null() {
            continue;
        }
        let defs = defs
            .as_object_mut()
            .ok_or(ComposeError::BadSection(section))?;
        for def in defs.values_mut().filter_map(Value::as_object_mut) {
            if is_external(def) {
                continue;
            }
            if let Some(Value::String(n)) = def.get_mut("name") {
                *n = scoped_name(n, project, original.as_deref());
            }
        }
    }

    root.insert("name".into(), Value::from(project));
    *registry = next;
    Ok(EnvPlan {
        project: project.to_string(),
        compose: model,
        ports,
        warnings,
    })
}

/// Whether publishing a port on host address `a` already publishes it on `b`.
/// No address means every address; an unspecified one (`0.0.0.0`, `::`) means
/// every address of its own family. Text that is no IP only covers itself.
fn covers(a: Option<&str>, b: Option<&str>) -> bool {
    let (a, b) = match (a, b) {
        (None, _) => return true,
        (Some(_), None) => return false,
        (Some(a), Some(b)) => (a, b),
    };
    match (a.parse::<IpAddr>(), b.parse::<IpAddr>()) {
        (Ok(a), Ok(b)) => a == b || (a.is_unspecified() && a.is_ipv4() == b.is_ipv4()),
        _ => a == b,
    }
}

/// `name` scoped to `project`: `<project>_<name>`, re-prefixing a name that
/// carries the compose model's `original` project prefix.
fn scoped_name(name: &str, project: &str, original: Option<&str>) -> String {
    let prefix = format!("{project}_");
    if name.starts_with(&prefix) {
        return name.to_string();
    }
    let rest = original
        .and_then(|o| name.strip_prefix(o))
        .and_then(|r| r.strip_prefix('_'))
        .unwrap_or(name);
    format!("{prefix}{rest}")
}

fn is_external(def: &Map<String, Value>) -> bool {
    match def.get("external") {
        Some(Value::Bool(b)) => *b,
        Some(Value::Object(_)) => true, // legacy `external: { name: x }`
        Some(Value::String(s)) => s == "true",
        _ => false,
    }
}

fn parse_ports(service: &str, ports: &Value) -> Result<Vec<PortEntry>, ComposeError> {
    let bad = |spec: &Value, reason| ComposeError::BadPort {
        service: service.to_string(),
        spec: match spec {
            Value::String(s) => s.clone(),
            other => other.to_string(),
        },
        reason,
    };
    let list = match ports {
        Value::Null => return Ok(Vec::new()),
        Value::Array(list) => list,
        other => return Err(bad(other, "`ports` must be a list")),
    };
    list.iter()
        .map(|item| match item {
            Value::Number(_) | Value::String(_) => {
                let s = match item {
                    Value::String(s) => s.clone(),
                    other => other.to_string(),
                };
                parse_short(&s).map_err(|reason| bad(item, reason))
            }
            Value::Object(m) => parse_long(m).map_err(|reason| bad(item, reason)),
            _ => Err(bad(item, "expected a string, number or mapping")),
        })
        .collect()
}

/// Short syntax: `[HOST_IP:][HOST_PORTS:]CONTAINER_PORTS[/PROTOCOL]`.
fn parse_short(s: &str) -> Result<PortEntry, &'static str> {
    let s = s.trim();
    let (body, protocol) = match s.rsplit_once('/') {
        Some((b, p)) => (b, parse_protocol(p)?),
        None => (s, "tcp".to_string()),
    };
    let (host_ip, rest) = if let Some(after) = body.strip_prefix('[') {
        let (ip, rest) = after.split_once("]:").ok_or("unterminated [IPv6] host")?;
        (Some(ip.to_string()), rest)
    } else {
        (None, body)
    };
    let mut parts = rest.rsplitn(3, ':');
    let container = parts.next().ok_or("empty port")?;
    let _published = parts.next();
    let host_ip = match (host_ip, parts.next()) {
        (Some(ip), None) => Some(ip),
        (Some(_), Some(_)) => return Err("too many `:` after [IPv6] host"),
        (None, Some(ip)) if !ip.is_empty() => Some(ip.to_string()),
        (None, _) => None,
    };
    Ok(PortEntry {
        host_ip,
        targets: parse_port_range(container)?,
        protocol,
        extra: Map::new(),
    })
}

/// Long syntax: `{ target, published, host_ip, protocol, mode, ... }`.
fn parse_long(m: &Map<String, Value>) -> Result<PortEntry, &'static str> {
    let targets = match m.get("target") {
        Some(Value::Number(n)) => {
            let n = n.as_u64().ok_or("target is not a port number")?;
            let p = u16::try_from(n).map_err(|_| "target is not a port number")?;
            if p == 0 {
                return Err("target is not a port number");
            }
            vec![p]
        }
        Some(Value::String(s)) => parse_port_range(s)?,
        _ => return Err("missing `target`"),
    };
    let protocol = match m.get("protocol") {
        None | Some(Value::Null) => "tcp".to_string(),
        Some(Value::String(p)) => parse_protocol(p)?,
        Some(_) => return Err("protocol must be a string"),
    };
    let host_ip = match m.get("host_ip") {
        None | Some(Value::Null) => None,
        Some(Value::String(ip)) if ip.is_empty() => None,
        Some(Value::String(ip)) => Some(ip.clone()),
        Some(_) => return Err("host_ip must be a string"),
    };
    let mut extra = m.clone();
    for k in ["target", "published", "protocol", "host_ip"] {
        extra.remove(k);
    }
    Ok(PortEntry {
        host_ip,
        targets,
        protocol,
        extra,
    })
}

fn parse_protocol(p: &str) -> Result<String, &'static str> {
    let p = p.trim().to_ascii_lowercase();
    match p.as_str() {
        "tcp" | "udp" | "sctp" => Ok(p),
        _ => Err("protocol must be tcp, udp or sctp"),
    }
}

/// Largest container port range one entry may publish; bigger ranges are
/// almost certainly a mistake and would drain the host range slowly.
const MAX_TARGET_RANGE: u16 = 1024;

/// `80` or `8000-8005`.
fn parse_port_range(s: &str) -> Result<Vec<u16>, &'static str> {
    let port = |s: &str| match s.trim().parse::<u16>() {
        Ok(p) if p > 0 => Ok(p),
        _ => Err("not a port number (1-65535)"),
    };
    match s.split_once('-') {
        None => Ok(vec![port(s)?]),
        Some((a, b)) => {
            let (a, b) = (port(a)?, port(b)?);
            if a > b {
                return Err("port range is reversed");
            }
            if b - a >= MAX_TARGET_RANGE {
                return Err("port range is too large (at most 1024 ports)");
            }
            Ok((a..=b).collect())
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    const WEB_DB: &str = include_str!("fixtures/web_db.json");
    const NETWORKS: &str = include_str!("fixtures/networks_and_ranges.json");
    const SHORT: &str = include_str!("fixtures/short_syntax.json");
    const FIXTURES: [(&str, &str); 3] = [
        ("web_db", WEB_DB),
        ("networks_and_ranges", NETWORKS),
        ("short_syntax", SHORT),
    ];

    fn fixture(s: &str) -> Value {
        serde_json::from_str(s).expect("fixture is JSON")
    }

    fn key(service: &str, target: u16, protocol: &str) -> PortKey {
        PortKey {
            service: service.into(),
            target,
            protocol: protocol.into(),
        }
    }

    fn up(
        reg: &mut PortRegistry,
        compose: &Value,
        branch: &str,
        range: PortRange,
    ) -> Result<EnvPlan, ComposeError> {
        let project = project_name("app", branch, "/src/app/.git");
        plan(compose, &project, branch, reg, range, |_| true)
    }

    fn published(plan: &EnvPlan) -> Vec<u16> {
        plan.ports.iter().map(|a| a.published).collect()
    }

    #[test]
    fn ports_are_stable_per_branch() {
        for (name, src) in FIXTURES {
            let compose = fixture(src);
            let range = PortRange::default();
            // Same branch, same registry: same ports on every run.
            let mut reg = PortRegistry::default();
            let first = up(&mut reg, &compose, "feat/a", range).unwrap();
            let again = up(&mut reg, &compose, "feat/a", range).unwrap();
            assert_eq!(first.ports, again.ports, "{name}");
            assert_eq!(first.compose, again.compose, "{name}");
            // Same branch, fresh registry (e.g. another machine): same ports,
            // because the first probe is a stable hash.
            let mut fresh = PortRegistry::default();
            let other = up(&mut fresh, &compose, "feat/a", range).unwrap();
            assert_eq!(first.ports, other.ports, "{name}");
            assert!(!first.ports.is_empty(), "{name}");
        }
    }

    #[test]
    fn ports_never_collide_across_branches() {
        for (name, src) in FIXTURES {
            let compose = fixture(src);
            let mut reg = PortRegistry::default();
            let mut seen = BTreeSet::new();
            for i in 0..50 {
                let plan = up(
                    &mut reg,
                    &compose,
                    &format!("agent/{i}"),
                    PortRange::default(),
                )
                .unwrap();
                for p in published(&plan) {
                    assert!(seen.insert(p), "{name}: port {p} handed out twice");
                }
            }
        }
    }

    #[test]
    fn small_range_fills_exactly_then_errors_without_collisions() {
        let compose = fixture(WEB_DB); // 6 ports
        let range = PortRange::new(30000, 12).unwrap();
        let mut reg = PortRegistry::default();
        let a = up(&mut reg, &compose, "a", range).unwrap();
        let b = up(&mut reg, &compose, "b", range).unwrap();
        let all: BTreeSet<u16> = published(&a).into_iter().chain(published(&b)).collect();
        assert_eq!(all.len(), 12);
        assert!(all.iter().all(|p| range.contains(*p)));
        let before = reg.clone();
        let err = up(&mut reg, &compose, "c", range).unwrap_err();
        assert!(matches!(err, ComposeError::Exhausted { needed: 6, .. }));
        assert_eq!(
            reg, before,
            "failed allocation must not change the registry"
        );
        // Existing branches still get their ports back.
        assert_eq!(up(&mut reg, &compose, "a", range).unwrap().ports, a.ports);
    }

    #[test]
    fn hash_collisions_probe_to_the_next_free_port() {
        // A two-port span: the second branch must probe past the first one's port.
        let range = PortRange::new(40000, 2).unwrap();
        let keys = [key("web", 80, "tcp")];
        let mut reg = PortRegistry::default();
        let a = reg.allocate("a", &keys, range, |_| true).unwrap();
        let b = reg.allocate("b", &keys, range, |_| true).unwrap();
        assert_ne!(a[0].published, b[0].published);
        assert!(reg.allocate("c", &keys, range, |_| true).is_err());
    }

    #[test]
    fn busy_host_ports_are_skipped_for_new_keys_only() {
        let range = PortRange::new(41000, 100).unwrap();
        let keys = [key("web", 80, "tcp")];
        let mut reg = PortRegistry::default();
        let first = reg.allocate("a", &keys, range, |_| true).unwrap()[0].published;
        // Our own container now holds the port: it must be kept, not re-probed.
        let again = reg.allocate("a", &keys, range, |p| p != first).unwrap()[0].published;
        assert_eq!(first, again);
        // A new branch whose hash lands on a busy port moves on.
        let mut fresh = PortRegistry::default();
        let moved = fresh.allocate("a", &keys, range, |p| p != first).unwrap()[0].published;
        assert_ne!(moved, first);
    }

    #[test]
    fn adding_a_port_keeps_existing_ones_and_dropping_frees_it() {
        let range = PortRange::default();
        let mut reg = PortRegistry::default();
        let one = reg
            .allocate("a", &[key("web", 80, "tcp")], range, |_| true)
            .unwrap();
        let two = reg
            .allocate(
                "a",
                &[key("web", 80, "tcp"), key("db", 5432, "tcp")],
                range,
                |_| true,
            )
            .unwrap();
        assert!(two.contains(&one[0]));
        assert_eq!(two.len(), 2);
        reg.allocate("a", &[key("db", 5432, "tcp")], range, |_| true)
            .unwrap();
        assert_eq!(reg.assignments("a").len(), 1);
        assert!(reg.release("a"));
        assert!(reg.assignments("a").is_empty());
        assert!(!reg.release("a"));
    }

    #[test]
    fn port_outside_a_changed_range_is_reallocated() {
        let mut reg = PortRegistry::default();
        let keys = [key("web", 80, "tcp")];
        reg.allocate("a", &keys, PortRange::new(20000, 10).unwrap(), |_| true)
            .unwrap();
        let r2 = PortRange::new(50000, 10).unwrap();
        let p = reg.allocate("a", &keys, r2, |_| true).unwrap()[0].published;
        assert!(r2.contains(p));
    }

    #[test]
    fn rewrites_normalized_compose_output() {
        let mut reg = PortRegistry::default();
        let plan = up(&mut reg, &fixture(WEB_DB), "main", PortRange::default()).unwrap();
        let project = project_name("app", "main", "/src/app/.git");
        let c = &plan.compose;
        assert_eq!(c["name"], json!(project));
        assert_eq!(
            c["services"]["web"]["container_name"],
            json!(format!("web1-{project}"))
        );
        let keys: Vec<String> = plan.ports.iter().map(|a| a.key().to_string()).collect();
        assert_eq!(
            keys,
            [
                "db:5432/tcp",
                "web:22/tcp",
                "web:80/tcp",
                "web:5000/tcp",
                "web:5001/tcp",
                "web:9000/udp"
            ]
        );
        let web = c["services"]["web"]["ports"].as_array().unwrap();
        assert_eq!(web.len(), 5);
        for p in web {
            let t = u16::try_from(p["target"].as_u64().unwrap()).unwrap();
            let pr = p["protocol"].as_str().unwrap();
            let want = plan
                .ports
                .iter()
                .find(|a| a.service == "web" && a.target == t && a.protocol == pr)
                .unwrap();
            assert_eq!(p["published"], json!(want.published.to_string()));
            assert_eq!(p["mode"], json!("ingress"), "extra fields kept");
        }
        assert_eq!(web[1]["host_ip"], json!("127.0.0.1"));
        // Services without ports are untouched.
        assert_eq!(
            c["services"]["worker"],
            fixture(WEB_DB)["services"]["worker"]
        );
        // `config` ran under project `yonk-test`; its prefix is swapped for ours.
        assert_eq!(
            c["volumes"]["data"]["name"],
            json!(format!("{project}_data"))
        );
        assert!(plan.warnings.is_empty());
    }

    #[test]
    fn scopes_named_volumes_and_networks_but_not_external_ones() {
        let mut reg = PortRegistry::default();
        let plan = up(&mut reg, &fixture(NETWORKS), "main", PortRange::default()).unwrap();
        let p = &plan.project;
        let c = &plan.compose;
        assert_eq!(c["volumes"]["shared"]["name"], json!(format!("{p}_cache")));
        assert_eq!(c["networks"]["back"]["name"], json!(format!("{p}_backnet")));
        assert_eq!(c["networks"]["ext"]["name"], json!("proxy"));
        assert_eq!(c["services"]["web"]["ports"][2]["host_ip"], json!("::1"));
        assert_eq!(
            plan.ports.len(),
            3,
            "an unpublished range still gets host ports"
        );
    }

    #[test]
    fn parses_short_syntax_and_skips_host_network() {
        let mut reg = PortRegistry::default();
        let plan = up(&mut reg, &fixture(SHORT), "main", PortRange::default()).unwrap();
        let got: Vec<(u16, &str)> = plan
            .ports
            .iter()
            .map(|a| (a.target, a.protocol.as_str()))
            .collect();
        assert_eq!(
            got,
            [
                (80, "tcp"),
                (3000, "tcp"),
                (5432, "tcp"),
                (6000, "tcp"),
                (6060, "udp"),
                (8000, "tcp"),
                (8080, "tcp"),
                (8081, "tcp"),
                (9229, "tcp")
            ]
        );
        let api = plan.compose["services"]["api"]["ports"].as_array().unwrap();
        assert_eq!(api.len(), 9);
        assert_eq!(api[3]["host_ip"], json!("127.0.0.1"));
        assert_eq!(api[4]["host_ip"], json!("::1"));
        assert_eq!(api[8]["name"], json!("web"));
        assert_eq!(api[8]["app_protocol"], json!("http"));
        // Host networking can't be remapped: left alone, with a warning.
        assert_eq!(plan.compose["services"]["proxy"]["ports"], json!(["80:80"]));
        assert_eq!(plan.warnings.len(), 1);
    }

    #[test]
    fn short_syntax_table() {
        let cases: &[(&str, Option<&str>, &[u16], &str)] = &[
            ("3000", None, &[3000], "tcp"),
            ("3000-3002", None, &[3000, 3001, 3002], "tcp"),
            ("8000:8000", None, &[8000], "tcp"),
            ("49100:22", None, &[22], "tcp"),
            ("127.0.0.1:8001:8001", Some("127.0.0.1"), &[8001], "tcp"),
            ("127.0.0.1::5000", Some("127.0.0.1"), &[5000], "tcp"),
            ("6060:6060/UDP", None, &[6060], "udp"),
            ("[::1]:6000:6000", Some("::1"), &[6000], "tcp"),
            ("::1:6000:6000", Some("::1"), &[6000], "tcp"),
            ("1:2/sctp", None, &[2], "sctp"),
        ];
        for (spec, ip, targets, proto) in cases {
            let e = parse_short(spec).unwrap_or_else(|e| panic!("{spec}: {e}"));
            assert_eq!(e.host_ip.as_deref(), *ip, "{spec}");
            assert_eq!(e.targets, *targets, "{spec}");
            assert_eq!(e.protocol, *proto, "{spec}");
        }
    }

    #[test]
    fn bad_input_is_an_error_not_a_panic() {
        for spec in [
            "",
            "0",
            "70000",
            "abc",
            "80/http",
            "5-3",
            "[::1:80",
            "8080:",
            "a-b",
            "1-65535",
            "1000-2024",
        ] {
            assert!(parse_short(spec).is_err(), "{spec:?} should fail");
        }
        let bad_models = [
            json!([1, 2]),
            json!({"services": []}),
            json!({"services": {"a": {"ports": "80"}}}),
            json!({"services": {"a": {"ports": [true]}}}),
            json!({"services": {"a": {"ports": [{"published": "80"}]}}}),
            json!({"services": {"a": {"ports": [{"target": -1}]}}}),
            json!({"services": {"a": {"ports": [{"target": 0}]}}}),
            json!({"services": {}, "volumes": [1]}),
        ];
        for m in bad_models {
            let mut reg = PortRegistry::default();
            let r = plan(&m, "p", "e", &mut reg, PortRange::default(), |_| true);
            assert!(r.is_err(), "{m} should fail");
            assert_eq!(reg, PortRegistry::default());
        }
        assert!(PortRange::new(0, 10).is_err());
        assert!(PortRange::new(65530, 7).is_err());
        assert!(PortRange::new(65530, 6).is_ok());
        assert!(PortRange::new(100, 0).is_err());
    }

    #[test]
    fn duplicate_container_port_is_published_once() {
        let compose = json!({"services": {"web": {"ports": ["8080:80", "8081:80", "9000"]}}});
        let mut reg = PortRegistry::default();
        let plan = up(&mut reg, &compose, "main", PortRange::default()).unwrap();
        let ports = plan.compose["services"]["web"]["ports"].as_array().unwrap();
        assert_eq!(ports.len(), 2);
        assert_eq!(plan.ports.len(), 2);
        assert!(parse_port_range("1000-2023").is_ok());
    }

    #[test]
    fn one_container_port_on_several_addresses() {
        // Input host IPs for `web:80`, and the ones still published.
        type Ips = &'static [Option<&'static str>];
        const V4: Option<&str> = Some("127.0.0.1");
        const V6: Option<&str> = Some("::1");
        const ANY4: Option<&str> = Some("0.0.0.0");
        const ANY6: Option<&str> = Some("::");
        const NAME: Option<&str> = Some("host");
        let cases: [(Ips, Ips); 9] = [
            (&[V4, V6], &[V4, V6]),
            (&[V4, None], &[None]),
            (&[None, V4], &[None]),
            (&[ANY4, V6], &[ANY4, V6]),
            (&[V4, ANY4, V6, ANY6], &[ANY4, ANY6]),
            (&[V4, V4], &[V4]),
            (&[V6, Some("0:0:0:0:0:0:0:1")], &[V6]),
            (&[NAME, V4, NAME], &[NAME, V4]),
            (&[None, None], &[None]),
        ];
        for (input, want) in cases {
            let ports: Vec<Value> = input
                .iter()
                .map(|ip| json!({"target": 80, "host_ip": ip}))
                .collect();
            let compose = json!({"services": {"web": {"ports": ports}}});
            let mut reg = PortRegistry::default();
            let plan = up(&mut reg, &compose, "main", PortRange::default()).unwrap();
            assert_eq!(plan.ports.len(), 1, "{input:?}");
            let published = json!(plan.ports[0].published.to_string());
            let out = plan.compose["services"]["web"]["ports"].as_array().unwrap();
            let ips: Vec<_> = out.iter().map(|p| p["host_ip"].as_str()).collect();
            assert_eq!(ips, want, "{input:?}");
            assert!(out.iter().all(|p| p["published"] == published), "{out:?}");
        }
    }

    #[test]
    fn a_covered_port_of_a_range_is_dropped_alone() {
        // Shrunk from tests/property_env_ports.rs: port 80 stayed on
        // 127.0.0.1 only, although the second entry publishes it everywhere.
        let compose = json!({"services": {"web": {"ports": ["127.0.0.1:8080-8082:80-82", 80]}}});
        let mut reg = PortRegistry::default();
        let plan = up(&mut reg, &compose, "main", PortRange::default()).unwrap();
        let out = plan.compose["services"]["web"]["ports"].as_array().unwrap();
        let got: Vec<_> = out
            .iter()
            .map(|p| (p["target"].as_u64(), p["host_ip"].as_str()))
            .collect();
        let local = Some("127.0.0.1");
        assert_eq!(
            got,
            [(Some(81), local), (Some(82), local), (Some(80), None)]
        );
    }

    #[test]
    fn scoped_names() {
        let cases = [
            ("cache", Some("orig"), "p_cache"),
            ("orig_data", Some("orig"), "p_data"),
            ("p_data", Some("orig"), "p_data"),
            ("original_x", Some("orig"), "p_original_x"),
            ("orig_data", None, "p_orig_data"),
        ];
        for (name, orig, want) in cases {
            assert_eq!(scoped_name(name, "p", orig), want, "{name}");
        }
    }

    #[test]
    fn empty_models_plan_cleanly() {
        let mut reg = PortRegistry::default();
        let p = plan(&json!({}), "p", "e", &mut reg, PortRange::default(), |_| {
            true
        })
        .unwrap();
        assert!(p.ports.is_empty());
        assert_eq!(p.compose, json!({"name": "p"}));
        assert!(reg.envs.is_empty());
    }

    #[test]
    fn project_names_are_valid_and_unique() {
        let c = "/src/yonk/.git";
        let names = [
            project_name("yonk", "main", c),
            project_name("yonk", "feat/a", c),
            project_name("yonk", "feat-a", c),
            project_name("Yonk", "main", c),
            project_name("", "///", c),
            project_name("yonk", &"x".repeat(300), c),
            project_name("yonk", "main", "/other/yonk/.git"),
            project_name("yonk", "main", ""),
        ];
        let unique: BTreeSet<&String> = names.iter().collect();
        assert_eq!(unique.len(), names.len(), "{names:?}");
        for n in &names {
            assert!(n.starts_with("yonk"), "{n}");
            assert!(n.len() <= 70, "{n}");
            assert!(
                n.chars()
                    .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-'),
                "{n}"
            );
        }
        assert_eq!(
            project_name("yonk", "main", c),
            project_name("yonk", "main", c)
        );
        assert!(project_name("yonk", "feat/a", c).starts_with("yonk-yonk-feat-a-"));
    }

    #[test]
    fn same_named_clones_get_distinct_projects() {
        // Two clones both called `app`: same readable prefix, different hash.
        let a = project_name("app", "main", "/home/u/a/app/.git");
        let b = project_name("app", "main", "/home/u/b/app/.git");
        assert_ne!(a, b);
        assert!(a.starts_with("yonk-app-main-"), "{a}");
        assert!(b.starts_with("yonk-app-main-"), "{b}");
        // The clone path never leaks into the readable part.
        assert_eq!(a.len(), b.len());
        assert!(!a.contains("home"), "{a}");
    }

    #[test]
    fn stable_hash_is_pinned() {
        // Changing the hash would move every branch's ports: keep it fixed.
        assert_eq!(stable_hash(&[""]), 0xcbf2_9ce4_8422_2325);
        assert_eq!(stable_hash(&["a"]), 0xaf63_dc4c_8601_ec8c);
        assert_ne!(stable_hash(&["ab", "c"]), stable_hash(&["a", "bc"]));
    }

    #[test]
    fn dotenv_lists_ports() {
        let mut reg = PortRegistry::default();
        let plan = up(&mut reg, &fixture(WEB_DB), "main", PortRange::default()).unwrap();
        let env = plan.dotenv();
        assert!(env.starts_with(&format!("COMPOSE_PROJECT_NAME={}\n", plan.project)));
        assert!(env.contains("YONK_PORT_WEB_80="));
        assert!(env.contains("YONK_PORT_WEB_9000_UDP="));
        assert_eq!(env.lines().count(), 7);
    }

    #[test]
    fn registry_round_trips_through_json() {
        let mut reg = PortRegistry::default();
        up(&mut reg, &fixture(WEB_DB), "main", PortRange::default()).unwrap();
        let s = serde_json::to_string(&reg).unwrap();
        let back: PortRegistry = serde_json::from_str(&s).unwrap();
        assert_eq!(back, reg);
        let empty: PortRegistry = serde_json::from_str("{}").unwrap();
        assert!(empty.envs.is_empty());
    }

    mod fuzz {
        use super::*;
        use proptest::prelude::*;

        proptest! {
            #![proptest_config(ProptestConfig::with_cases(512))]

            /// Arbitrary short port specs never panic.
            #[test]
            fn short_specs_never_panic(spec in "[0-9a-z:/\\[\\]\\.-]{0,24}") {
                let _ = parse_short(&spec);
            }

            /// Arbitrary `ports` lists (mixed strings, numbers, objects)
            /// return Ok or Err, never panic, and a failed plan leaves the
            /// registry untouched.
            #[test]
            fn arbitrary_port_lists_never_panic(
                entries in proptest::collection::vec(
                    prop_oneof![
                        "[0-9:/.-]{0,16}".prop_map(Value::from),
                        any::<i64>().prop_map(Value::from),
                        (any::<i64>(), any::<i64>()).prop_map(|(t, p)| json!({"target": t, "published": p})),
                        "[0-9-]{0,8}".prop_map(|p| json!({"target": 80, "published": p})),
                    ],
                    0..6,
                )
            ) {
                let model = json!({"services": {"svc": {"ports": entries}}});
                let mut reg = PortRegistry::default();
                if plan(&model, "p", "e", &mut reg, PortRange::default(), |_| true).is_err() {
                    prop_assert_eq!(reg, PortRegistry::default());
                }
            }
        }
    }
}
