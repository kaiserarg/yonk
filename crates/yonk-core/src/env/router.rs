//! Local router: `<branch>.localhost` to each worktree's app.
//!
//! A tiny HTTP/1.1 reverse proxy so agents and humans reach every branch's
//! app by name instead of by port. `*.localhost` resolves to the loopback
//! address in browsers and most resolvers (RFC 6761), so no DNS setup is
//! needed: `http://feat-login.localhost:7357/` goes to the router on port
//! 7357, which forwards the connection to the host port that `yonk env up`
//! published for branch `feat/login`.
//!
//! * [`host_label`] turns a branch name into a DNS label.
//! * [`RouteTable`] maps labels to backend addresses; build one by hand or
//!   from the shared [`PortRegistry`] with [`RouteTable::from_registry`].
//! * [`Router`] binds a listener and serves; [`Router::spawn`] runs it on a
//!   background thread and returns a [`RouterHandle`] that can swap the table
//!   live and shut the router down.
//!
//! Only the request head is parsed. The router picks the backend from the
//! first request's `Host` header, forwards that head (with any client-sent
//! `X-Forwarded-*` and `Forwarded` headers replaced by the router's own), and
//! then tunnels bytes both ways until either side closes.
//! Browsers keep one connection per origin, and each branch is its own
//! origin, so a tunnelled connection never needs to change backend; the
//! tunnel also carries WebSocket upgrades (dev-server hot reload) unchanged.
//!
//! At most [`MAX_CONNECTIONS`] connections are served at once (each uses two
//! threads); past that the router answers 503 at once instead of spawning.
//! Accept errors (such as running out of file descriptors) back off
//! exponentially, up to [`MAX_ACCEPT_BACKOFF`], instead of spinning a core.
//!
//! The router only ever connects to backends in its table (loopback by
//! default) and only std networking is used; no runtime network access
//! beyond serving localhost.

use std::collections::BTreeMap;
use std::io::{self, Read, Write};
use std::net::{Ipv4Addr, Shutdown, SocketAddr, TcpListener, TcpStream};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, RwLock};
use std::thread::{self, JoinHandle};
use std::time::Duration;

use super::compose::{Assignment, PortRegistry};

/// Default port the router listens on. Not 7000 or 5000: macOS's AirPlay
/// Receiver (ControlCenter) listens on both. 7357 has no well-known user.
pub const DEFAULT_ROUTER_PORT: u16 = 7357;
/// Largest request head the router reads before answering 431.
pub const MAX_HEAD_BYTES: usize = 64 * 1024;
/// Most connections served at once; more are answered 503 and closed.
pub const MAX_CONNECTIONS: usize = 256;
/// First pause after a failed `accept`; it doubles on each failure in a row.
pub const MIN_ACCEPT_BACKOFF: Duration = Duration::from_millis(5);
/// Longest pause after failed `accept`s in a row.
pub const MAX_ACCEPT_BACKOFF: Duration = Duration::from_secs(1);
/// How long writing a 503 to a client over the cap may block the accept loop.
const BUSY_WRITE_TIMEOUT: Duration = Duration::from_millis(200);
/// How long a client may take to send its request head.
const HEAD_TIMEOUT: Duration = Duration::from_secs(10);
/// How long to wait for a backend to accept a connection.
const CONNECT_TIMEOUT: Duration = Duration::from_secs(5);
/// Longest DNS label.
const MAX_LABEL: usize = 63;
/// Service names that usually hold the app, in order of preference.
const APP_SERVICES: &[&str] = &["web", "app", "frontend", "ui", "client", "server", "api"];
/// Container ports that usually serve HTTP, in order of preference.
const HTTP_PORTS: &[u16] = &[80, 3000, 5173, 8080, 8000, 4200, 5000, 8888, 443];

/// Errors from building a route table or starting the router.
#[derive(Debug, thiserror::Error)]
pub enum RouterError {
    #[error("branch {0:?} has no usable host label")]
    EmptyLabel(String),
    #[error("cannot listen on {addr}: {source}")]
    Bind { addr: SocketAddr, source: io::Error },
    #[error("router I/O error: {0}")]
    Io(#[from] io::Error),
}

/// DNS label for `branch`: lowercase ASCII letters, digits and `-`, at most
/// 63 characters, no leading or trailing `-`. `feat/Login_v2` becomes
/// `feat-login-v2`. Empty when the branch has no ASCII letters or digits.
pub fn host_label(branch: &str) -> String {
    let mut out = String::new();
    for c in branch.chars() {
        let c = c.to_ascii_lowercase();
        if c.is_ascii_lowercase() || c.is_ascii_digit() {
            out.push(c);
        } else if !out.is_empty() && !out.ends_with('-') {
            out.push('-');
        }
    }
    out.truncate(MAX_LABEL);
    while out.ends_with('-') {
        out.pop();
    }
    out
}

/// Label that tells branches apart when they share a [`host_label`]:
/// `<label>-<8 hex digits of a hash of the branch>`. Two branches can still
/// get the same one if their hashes collide; [`RouteTable`] then routes it to
/// neither.
pub fn unique_label(branch: &str) -> String {
    let hash = format!("{:08x}", fnv1a(branch.as_bytes()) >> 32);
    let mut base = host_label(branch);
    base.truncate(MAX_LABEL - hash.len() - 1);
    while base.ends_with('-') {
        base.pop();
    }
    if base.is_empty() {
        format!("b-{hash}")
    } else {
        format!("{base}-{hash}")
    }
}

/// 64-bit FNV-1a: stable across Rust releases and platforms.
fn fnv1a(bytes: &[u8]) -> u64 {
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    for b in bytes {
        h ^= u64::from(*b);
        h = h.wrapping_mul(0x0100_0000_01b3);
    }
    h
}

/// One routed branch.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Route {
    pub branch: String,
    pub backend: SocketAddr,
}

/// Host labels to backends.
///
/// Every branch is reachable at its [`unique_label`]; it also gets its plain
/// [`host_label`] unless another branch in the table has the same one (then
/// neither does, and a warning says so; routing a branch to its look-alike's
/// app would be a silent wrong answer). In the rare case that two unique
/// labels are equal, that label routes to neither branch either, with a
/// warning.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct RouteTable {
    routes: BTreeMap<String, Route>,
    /// Branch per label, `None` when several branches claim it.
    labels: BTreeMap<String, Option<String>>,
    warnings: Vec<String>,
}

impl RouteTable {
    pub fn new() -> Self {
        Self::default()
    }

    /// Route `branch` to `backend`, replacing any earlier route for it.
    pub fn insert(&mut self, branch: &str, backend: SocketAddr) -> Result<(), RouterError> {
        if host_label(branch).is_empty() {
            return Err(RouterError::EmptyLabel(branch.to_string()));
        }
        self.routes.insert(
            branch.to_string(),
            Route {
                branch: branch.to_string(),
                backend,
            },
        );
        self.reindex();
        Ok(())
    }

    /// Stop routing `branch`. Returns whether it was routed.
    pub fn remove(&mut self, branch: &str) -> bool {
        let had = self.routes.remove(branch).is_some();
        if had {
            self.reindex();
        }
        had
    }

    fn reindex(&mut self) {
        self.labels.clear();
        self.warnings.clear();
        let mut unique: BTreeMap<String, Vec<&str>> = BTreeMap::new();
        for branch in self.routes.keys() {
            unique.entry(unique_label(branch)).or_default().push(branch);
        }
        for (label, branches) in unique {
            let owner = if let [only] = branches.as_slice() {
                Some(only.to_string())
            } else {
                self.warnings.push(format!(
                    "branches {} share the unique name {label}.localhost, so it routes to none of them; rename one",
                    branches.join(", ")
                ));
                None
            };
            self.labels.insert(label, owner);
        }
        let mut plain: BTreeMap<String, Vec<&str>> = BTreeMap::new();
        for branch in self.routes.keys() {
            plain.entry(host_label(branch)).or_default().push(branch);
        }
        for (label, branches) in plain {
            if let [only] = branches.as_slice() {
                // Another branch's unique label wins over a plain one.
                self.labels.entry(label).or_insert(Some(only.to_string()));
            } else {
                self.warnings.push(format!(
                    "branches {} all map to {label}.localhost; use their unique names ({})",
                    branches.join(", "),
                    branches
                        .iter()
                        .map(|b| format!("{}.localhost", unique_label(b)))
                        .collect::<Vec<_>>()
                        .join(", ")
                ));
                self.labels.entry(label).or_insert(None);
            }
        }
    }

    /// Build the table for one repository from the port registry that
    /// `yonk env up` keeps. Environment ids are `<repo>#<branch>`; only
    /// environments whose id starts with `<repo>#` are routed. Each branch
    /// goes to its app port (see [`app_assignment`]) on `127.0.0.1`.
    /// Environments without a TCP port are skipped with a warning.
    pub fn from_registry(registry: &PortRegistry, repo: &str, service: Option<&str>) -> Self {
        let prefix = format!("{repo}#");
        let mut table = Self::new();
        let mut skipped = Vec::new();
        for (env, ports) in &registry.envs {
            let Some(branch) = env.strip_prefix(&prefix) else {
                continue;
            };
            match app_assignment(ports, service) {
                Some(a) => {
                    let backend = SocketAddr::from((Ipv4Addr::LOCALHOST, a.published));
                    if table.insert(branch, backend).is_err() {
                        skipped.push(format!("branch {branch:?} has no usable host name"));
                    }
                }
                None => skipped.push(format!("branch {branch:?} publishes no app TCP port")),
            }
        }
        table.warnings.extend(skipped);
        table
    }

    /// Backend for a request's `Host` header value: `<label>.localhost`,
    /// optionally with more labels in front (`api.<label>.localhost`), a port
    /// and a trailing dot. Case-insensitive.
    pub fn resolve(&self, host: &str) -> Option<&Route> {
        let label = label_of_host(host)?;
        let branch = self.labels.get(&label)?.as_ref()?;
        self.routes.get(branch)
    }

    /// Routed branches, in branch order.
    pub fn routes(&self) -> impl Iterator<Item = &Route> {
        self.routes.values()
    }

    /// The names a branch answers to (`<label>.localhost`), unique one first.
    /// Leaves out any name that does not route to this branch.
    pub fn hosts_for(&self, branch: &str) -> Vec<String> {
        [unique_label(branch), host_label(branch)]
            .into_iter()
            .filter(|label| matches!(self.labels.get(label), Some(Some(b)) if b == branch))
            .map(|label| format!("{label}.localhost"))
            .collect()
    }

    /// Ambiguous labels and skipped environments.
    pub fn warnings(&self) -> &[String] {
        &self.warnings
    }

    pub fn is_empty(&self) -> bool {
        self.routes.is_empty()
    }
}

/// The label right before `localhost` in a `Host` value, lowercased.
fn label_of_host(host: &str) -> Option<String> {
    let host = host.trim();
    // Strip a port. IPv6 literals ("[::1]:7000") never route anyway.
    let host = match host.rsplit_once(':') {
        Some((h, port)) if !port.is_empty() && port.bytes().all(|b| b.is_ascii_digit()) => h,
        _ => host,
    };
    let host = host.strip_suffix('.').unwrap_or(host).to_ascii_lowercase();
    let rest = host.strip_suffix(".localhost")?;
    let label = rest.rsplit('.').next()?;
    if label.is_empty() {
        None
    } else {
        Some(label.to_string())
    }
}

/// The port that serves an environment's app: the TCP port of `service` if
/// given; otherwise of the first well-known app service (`web`, `app`,
/// `frontend`, ...), preferring common HTTP container ports; otherwise the
/// first TCP port on a common HTTP container port; otherwise the first TCP
/// port.
pub fn app_assignment<'a>(
    ports: &'a [Assignment],
    service: Option<&str>,
) -> Option<&'a Assignment> {
    let tcp = || ports.iter().filter(|a| a.protocol == "tcp");
    let best_of = |svc: &str| {
        let mut of_svc: Vec<&Assignment> = tcp().filter(|a| a.service == svc).collect();
        of_svc.sort_by_key(|a| http_rank(a.target));
        of_svc.first().copied()
    };
    if let Some(svc) = service {
        return best_of(svc);
    }
    if let Some(a) = APP_SERVICES.iter().find_map(|s| best_of(s)) {
        return Some(a);
    }
    tcp().min_by_key(|a| http_rank(a.target))
}

/// Lower is more likely HTTP; unknown ports rank last, keeping input order.
fn http_rank(target: u16) -> usize {
    HTTP_PORTS
        .iter()
        .position(|p| *p == target)
        .unwrap_or(HTTP_PORTS.len())
}

/// A bound, not yet serving, router.
pub struct Router {
    listener: TcpListener,
    table: Arc<RwLock<RouteTable>>,
    max_connections: usize,
}

impl Router {
    /// Listen on `addr` (use `127.0.0.1:0` in tests for a free port).
    pub fn bind(addr: SocketAddr, table: RouteTable) -> Result<Self, RouterError> {
        let listener =
            TcpListener::bind(addr).map_err(|source| RouterError::Bind { addr, source })?;
        Ok(Self {
            listener,
            table: Arc::new(RwLock::new(table)),
            max_connections: MAX_CONNECTIONS,
        })
    }

    /// Serve at most `max` connections at once (at least 1; default
    /// [`MAX_CONNECTIONS`]). Clients over the cap get a 503.
    pub fn with_max_connections(mut self, max: usize) -> Self {
        self.max_connections = max.max(1);
        self
    }

    pub fn local_addr(&self) -> Result<SocketAddr, RouterError> {
        Ok(self.listener.local_addr()?)
    }

    /// Serve forever on the calling thread, one thread per connection.
    pub fn serve(self) -> Result<(), RouterError> {
        let stop = Arc::new(AtomicBool::new(false));
        accept_loop(&self.listener, &self.table, &stop, self.max_connections);
        Ok(())
    }

    /// Serve on a background thread.
    pub fn spawn(self) -> Result<RouterHandle, RouterError> {
        let addr = self.local_addr()?;
        let stop = Arc::new(AtomicBool::new(false));
        let table = Arc::clone(&self.table);
        let thread = {
            let stop = Arc::clone(&stop);
            let listener = self.listener;
            let table = Arc::clone(&self.table);
            let max = self.max_connections;
            thread::Builder::new()
                .name("yonk-router".into())
                .spawn(move || accept_loop(&listener, &table, &stop, max))?
        };
        Ok(RouterHandle {
            addr,
            table,
            stop,
            thread: Some(thread),
        })
    }
}

/// A router serving on a background thread. Dropping it shuts it down.
pub struct RouterHandle {
    addr: SocketAddr,
    table: Arc<RwLock<RouteTable>>,
    stop: Arc<AtomicBool>,
    thread: Option<JoinHandle<()>>,
}

impl RouterHandle {
    pub fn local_addr(&self) -> SocketAddr {
        self.addr
    }

    /// Replace the route table; new connections use it at once.
    pub fn set_table(&self, table: RouteTable) {
        *self.table.write().unwrap_or_else(|e| e.into_inner()) = table;
    }

    /// Stop accepting connections and wait for the accept loop to end.
    /// Connections already tunnelling finish on their own.
    pub fn shutdown(mut self) {
        self.stop_now();
    }

    fn stop_now(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
        // Wake the blocking accept().
        let _ = TcpStream::connect_timeout(&wake_addr(self.addr), CONNECT_TIMEOUT);
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
    }
}

impl Drop for RouterHandle {
    fn drop(&mut self) {
        if self.thread.is_some() {
            self.stop_now();
        }
    }
}

/// Where to connect to reach a listener bound to `addr` (an unspecified
/// address is reachable on loopback).
fn wake_addr(addr: SocketAddr) -> SocketAddr {
    if addr.ip().is_unspecified() {
        let ip = match addr {
            SocketAddr::V4(_) => std::net::IpAddr::V4(Ipv4Addr::LOCALHOST),
            SocketAddr::V6(_) => std::net::IpAddr::V6(std::net::Ipv6Addr::LOCALHOST),
        };
        SocketAddr::new(ip, addr.port())
    } else {
        addr
    }
}

/// Pause after `failures` failed `accept`s in a row (`failures >= 1`):
/// [`MIN_ACCEPT_BACKOFF`] doubled per extra failure, capped at
/// [`MAX_ACCEPT_BACKOFF`].
fn accept_backoff(failures: u32) -> Duration {
    let shift = failures.saturating_sub(1).min(16);
    MIN_ACCEPT_BACKOFF
        .saturating_mul(1u32 << shift)
        .min(MAX_ACCEPT_BACKOFF)
}

/// Decrements the live-connection count when a connection ends, even if its
/// handler panics or its thread never starts.
struct ConnSlot(Arc<AtomicUsize>);

impl Drop for ConnSlot {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::SeqCst);
    }
}

fn accept_loop(
    listener: &TcpListener,
    table: &Arc<RwLock<RouteTable>>,
    stop: &AtomicBool,
    max_connections: usize,
) {
    let live = Arc::new(AtomicUsize::new(0));
    let mut failures: u32 = 0;
    for conn in listener.incoming() {
        if stop.load(Ordering::SeqCst) {
            break;
        }
        let mut client = match conn {
            Ok(c) => {
                failures = 0;
                c
            }
            Err(_) => {
                // EMFILE and friends fail again at once; don't spin a core.
                failures = failures.saturating_add(1);
                thread::sleep(accept_backoff(failures));
                continue;
            }
        };
        if live.load(Ordering::SeqCst) >= max_connections {
            let _ = client.set_write_timeout(Some(BUSY_WRITE_TIMEOUT));
            let _ = respond(
                &mut client,
                503,
                "Service Unavailable",
                "the yonk router is at its connection limit; retry shortly\n",
            );
            // Closing with unread request bytes makes the OS send a reset,
            // which can discard the 503 before the client reads it; drain
            // what has already arrived, without blocking the loop.
            if client.set_nonblocking(true).is_ok() {
                let mut sink = [0u8; 4096];
                for _ in 0..MAX_HEAD_BYTES / sink.len() {
                    if !matches!(client.read(&mut sink), Ok(n) if n > 0) {
                        break;
                    }
                }
            }
            continue;
        }
        // Only this thread increments, so the check above cannot race past the cap.
        live.fetch_add(1, Ordering::SeqCst);
        let slot = ConnSlot(Arc::clone(&live));
        let table = Arc::clone(table);
        // If the OS refuses a thread, drop this connection (and its slot)
        // and keep serving.
        let _ = thread::Builder::new()
            .name("yonk-router-conn".into())
            .spawn(move || {
                let _slot = slot;
                let _ = handle(client, &table);
            });
    }
}

/// A parsed request head.
struct Head {
    /// Bytes of the head as received, up to and including the blank line.
    raw: Vec<u8>,
    /// Bytes read past the head (start of the body), forwarded as is.
    extra: Vec<u8>,
    host: Option<String>,
    /// Byte offset of the end of the request line (its `\r\n` included).
    line_end: usize,
}

enum HeadError {
    TooLarge,
    Malformed,
    Io,
}

fn read_head(stream: &mut TcpStream) -> Result<Head, HeadError> {
    let mut buf = Vec::with_capacity(4096);
    let mut chunk = [0u8; 4096];
    loop {
        if let Some(end) = find(&buf, b"\r\n\r\n") {
            let end = end + 4;
            if end > MAX_HEAD_BYTES {
                return Err(HeadError::TooLarge);
            }
            let extra = buf.split_off(end);
            return parse_head(buf, extra);
        }
        if buf.len() > MAX_HEAD_BYTES {
            return Err(HeadError::TooLarge);
        }
        let n = stream.read(&mut chunk).map_err(|_| HeadError::Io)?;
        if n == 0 {
            return Err(if buf.is_empty() {
                HeadError::Io
            } else {
                HeadError::Malformed
            });
        }
        buf.extend_from_slice(&chunk[..n]);
    }
}

fn find(hay: &[u8], needle: &[u8]) -> Option<usize> {
    hay.windows(needle.len()).position(|w| w == needle)
}

fn parse_head(raw: Vec<u8>, extra: Vec<u8>) -> Result<Head, HeadError> {
    let text = std::str::from_utf8(&raw).map_err(|_| HeadError::Malformed)?;
    let mut lines = text.split("\r\n");
    let request = lines.next().ok_or(HeadError::Malformed)?;
    let mut parts = request.split(' ');
    let (Some(_method), Some(target), Some(version)) = (parts.next(), parts.next(), parts.next())
    else {
        return Err(HeadError::Malformed);
    };
    if !version.starts_with("HTTP/1.") {
        return Err(HeadError::Malformed);
    }
    let mut host = None;
    for line in lines {
        if let Some((name, value)) = line.split_once(':') {
            if name.trim().eq_ignore_ascii_case("host") {
                host = Some(value.trim().to_string());
            }
        }
    }
    // Absolute-form targets (`GET http://x.localhost/ HTTP/1.1`) name the host.
    if let Some(rest) = target.strip_prefix("http://") {
        let authority = rest.split('/').next().unwrap_or(rest);
        if !authority.is_empty() {
            host = Some(authority.to_string());
        }
    }
    Ok(Head {
        line_end: request.len() + 2,
        raw,
        extra,
        host,
    })
}

fn handle(mut client: TcpStream, table: &RwLock<RouteTable>) -> io::Result<()> {
    client.set_read_timeout(Some(HEAD_TIMEOUT))?;
    let head = match read_head(&mut client) {
        Ok(h) => h,
        Err(HeadError::TooLarge) => {
            return respond(
                &mut client,
                431,
                "Request Header Fields Too Large",
                "request head too large\n",
            )
        }
        Err(HeadError::Malformed) => {
            return respond(&mut client, 400, "Bad Request", "malformed HTTP request\n")
        }
        Err(HeadError::Io) => return Ok(()),
    };

    let route = {
        let table = table.read().unwrap_or_else(|e| e.into_inner());
        match head.host.as_deref().and_then(|h| table.resolve(h)) {
            Some(r) => Ok(r.clone()),
            None => Err(not_found_body(&table, head.host.as_deref())),
        }
    };
    let route = match route {
        Ok(r) => r,
        Err(body) => return respond(&mut client, 404, "Not Found", &body),
    };

    let mut backend = match TcpStream::connect_timeout(&route.backend, CONNECT_TIMEOUT) {
        Ok(s) => s,
        Err(e) => {
            let body = format!(
                "branch {:?}: its app at {} is not answering ({e}). Is `yonk env up` running?\n",
                route.branch, route.backend
            );
            return respond(&mut client, 502, "Bad Gateway", &body);
        }
    };
    client.set_read_timeout(None)?;

    let peer = client.peer_addr().ok().map(|p| p.ip());
    let mut out = forwarded_head(&head, peer);
    out.extend_from_slice(&head.extra);
    backend.write_all(&out)?;

    tunnel(client, backend)
}

/// Whether a client-sent header must not reach the backend: the router sets
/// the forwarding headers itself, and a backend that trusts them (for client
/// IP or scheme) must not see values a client made up.
fn is_forwarding_header(name: &str) -> bool {
    let name = name.trim();
    name.eq_ignore_ascii_case("forwarded")
        || name
            .get(..12)
            .is_some_and(|p| p.eq_ignore_ascii_case("x-forwarded-"))
}

/// The head to send to the backend: the request line, the router's
/// `X-Forwarded-*` headers, then the client's headers minus any forwarding
/// headers (and their obsolete folded continuation lines).
fn forwarded_head(head: &Head, peer: Option<std::net::IpAddr>) -> Vec<u8> {
    let mut out = Vec::with_capacity(head.raw.len() + 128 + head.extra.len());
    out.extend_from_slice(&head.raw[..head.line_end]);
    if let Some(host) = &head.host {
        out.extend_from_slice(format!("X-Forwarded-Host: {host}\r\n").as_bytes());
    }
    if let Some(ip) = peer {
        out.extend_from_slice(format!("X-Forwarded-For: {ip}\r\n").as_bytes());
    }
    out.extend_from_slice(b"X-Forwarded-Proto: http\r\n");
    // `raw` was valid UTF-8 when parsed and ends with "\r\n\r\n".
    let rest = &head.raw[head.line_end..];
    let mut dropping = false;
    for line in rest.split_inclusive(|b| *b == b'\n') {
        let folded = matches!(line.first(), Some(b' ' | b'\t'));
        if !folded {
            dropping = std::str::from_utf8(line)
                .ok()
                .and_then(|l| l.split_once(':'))
                .is_some_and(|(name, _)| is_forwarding_header(name));
        }
        if !dropping {
            out.extend_from_slice(line);
        }
    }
    out
}

/// Copy bytes both ways until either side is done, half-closing as we go.
fn tunnel(client: TcpStream, backend: TcpStream) -> io::Result<()> {
    let mut c_read = client.try_clone()?;
    let mut b_write = backend.try_clone()?;
    let upstream = thread::Builder::new()
        .name("yonk-router-up".into())
        .spawn(move || {
            let _ = io::copy(&mut c_read, &mut b_write);
            let _ = b_write.shutdown(Shutdown::Write);
        })?;
    let mut b_read = backend;
    let mut c_write = client;
    let _ = io::copy(&mut b_read, &mut c_write);
    let _ = c_write.shutdown(Shutdown::Both);
    let _ = b_read.shutdown(Shutdown::Both);
    let _ = upstream.join();
    Ok(())
}

fn not_found_body(table: &RouteTable, host: Option<&str>) -> String {
    let mut body = match host {
        Some(h) => format!("no branch is routed at {h:?}.\n"),
        None => "request has no Host header.\n".to_string(),
    };
    if table.is_empty() {
        body.push_str("no branches are routed; run `yonk env up` in a worktree.\n");
    } else {
        body.push_str("routed branches:\n");
        for r in table.routes() {
            body.push_str(&format!(
                "  {} -> {} ({})\n",
                r.branch,
                r.backend,
                table.hosts_for(&r.branch).join(", ")
            ));
        }
    }
    body
}

fn respond(client: &mut TcpStream, code: u16, reason: &str, body: &str) -> io::Result<()> {
    let msg = format!(
        "HTTP/1.1 {code} {reason}\r\nContent-Type: text/plain; charset=utf-8\r\n\
         Content-Length: {}\r\nConnection: close\r\n\r\n{body}",
        body.len()
    );
    client.write_all(msg.as_bytes())?;
    let _ = client.shutdown(Shutdown::Write);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A one-request-per-connection HTTP backend that answers with its name
    /// and echoes the request head it received.
    fn backend(name: &'static str) -> (SocketAddr, JoinHandle<()>) {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let t = thread::spawn(move || {
            for conn in listener.incoming() {
                let Ok(mut s) = conn else { continue };
                let mut buf = Vec::new();
                let mut chunk = [0u8; 1024];
                while find(&buf, b"\r\n\r\n").is_none() {
                    match s.read(&mut chunk) {
                        Ok(0) | Err(_) => break,
                        Ok(n) => buf.extend_from_slice(&chunk[..n]),
                    }
                }
                let head = String::from_utf8_lossy(&buf).into_owned();
                if head.starts_with("QUIT") {
                    break;
                }
                let body = format!("{name}\n{head}");
                let _ = write!(
                    s,
                    "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                    body.len()
                );
            }
        });
        (addr, t)
    }

    fn stop_backend(addr: SocketAddr, t: JoinHandle<()>) {
        let mut s = TcpStream::connect(addr).unwrap();
        s.write_all(b"QUIT\r\n\r\n").unwrap();
        t.join().unwrap();
    }

    /// Send `GET /` with `Host: host` (raw: the whole request) and return
    /// the status code and body.
    fn get_raw(router: SocketAddr, request: &str) -> (u16, String) {
        let mut s = TcpStream::connect(router).unwrap();
        // Only a guard against a hung test: generous, so load cannot trip it.
        s.set_read_timeout(Some(Duration::from_secs(60))).unwrap();
        s.write_all(request.as_bytes()).unwrap();
        let mut resp = String::new();
        s.read_to_string(&mut resp).unwrap();
        let code = resp
            .split(' ')
            .nth(1)
            .and_then(|c| c.parse().ok())
            .unwrap_or(0);
        let body = resp.split_once("\r\n\r\n").map(|(_, b)| b).unwrap_or("");
        (code, body.to_string())
    }

    fn get(router: SocketAddr, host: &str) -> (u16, String) {
        get_raw(
            router,
            &format!("GET /hello HTTP/1.1\r\nHost: {host}\r\nUser-Agent: t\r\n\r\n"),
        )
    }

    #[test]
    fn routes_two_branches_to_two_backends() {
        let (a, ta) = backend("app-a");
        let (b, tb) = backend("app-b");
        let mut table = RouteTable::new();
        table.insert("feat/login", a).unwrap();
        table.insert("fix/cart", b).unwrap();
        let router = Router::bind("127.0.0.1:0".parse().unwrap(), table)
            .unwrap()
            .spawn()
            .unwrap();
        let addr = router.local_addr();
        let port = addr.port();

        let (code, body) = get(addr, &format!("feat-login.localhost:{port}"));
        assert_eq!(code, 200);
        assert!(body.starts_with("app-a\n"), "{body}");
        assert!(body.contains("GET /hello HTTP/1.1\r\n"), "{body}");
        assert!(body.contains(&format!("X-Forwarded-Host: feat-login.localhost:{port}")));
        assert!(body.contains("X-Forwarded-For: 127.0.0.1"));

        let (code, body) = get(addr, "fix-cart.localhost");
        assert_eq!(code, 200);
        assert!(body.starts_with("app-b\n"), "{body}");

        // Case, trailing dot and extra subdomains all reach the same app.
        let (_, body) = get(addr, "API.Fix-Cart.LOCALHOST.:7000");
        assert!(body.starts_with("app-b\n"), "{body}");
        // The unique name works too.
        let unique = unique_label("feat/login");
        let (_, body) = get(addr, &format!("{unique}.localhost"));
        assert!(body.starts_with("app-a\n"), "{body}");

        router.shutdown();
        stop_backend(a, ta);
        stop_backend(b, tb);
    }

    #[test]
    fn forwards_request_body() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let back = listener.local_addr().unwrap();
        let t = thread::spawn(move || {
            let (mut s, _) = listener.accept().unwrap();
            let mut buf = Vec::new();
            let mut chunk = [0u8; 1024];
            while !buf.ends_with(b"ping") {
                let n = s.read(&mut chunk).unwrap();
                assert!(n > 0);
                buf.extend_from_slice(&chunk[..n]);
            }
            s.write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 4\r\n\r\npong")
                .unwrap();
        });
        let mut table = RouteTable::new();
        table.insert("main", back).unwrap();
        let router = Router::bind("127.0.0.1:0".parse().unwrap(), table)
            .unwrap()
            .spawn()
            .unwrap();
        let (code, body) = get_raw(
            router.local_addr(),
            "POST / HTTP/1.1\r\nHost: main.localhost\r\nContent-Length: 4\r\n\r\nping",
        );
        assert_eq!((code, body.as_str()), (200, "pong"));
        t.join().unwrap();
    }

    #[test]
    fn unknown_host_is_404_and_dead_backend_is_502() {
        // Port 0 can never have a listener: binding it means "any free port".
        // So no test running beside this one can be reached here, unlike a
        // port that was bound, read and closed, which the OS may hand out again.
        let dead = SocketAddr::from((Ipv4Addr::LOCALHOST, 0));
        let mut table = RouteTable::new();
        table.insert("gone", dead).unwrap();
        let router = Router::bind("127.0.0.1:0".parse().unwrap(), table)
            .unwrap()
            .spawn()
            .unwrap();
        let addr = router.local_addr();

        let (code, body) = get(addr, "nope.localhost");
        assert_eq!(code, 404);
        assert!(body.contains("gone ->"), "{body}");
        assert_eq!(get(addr, "example.com").0, 404);
        assert_eq!(get_raw(addr, "GET / HTTP/1.1\r\n\r\n").0, 404);

        let (code, body) = get(addr, "gone.localhost");
        assert_eq!(code, 502);
        assert!(body.contains("\"gone\""), "{body}");

        assert_eq!(get_raw(addr, "garbage\r\n\r\n").0, 400);
        let huge = format!(
            "GET / HTTP/1.1\r\nHost: gone.localhost\r\nX: {}\r\n\r\n",
            "a".repeat(MAX_HEAD_BYTES + 10)
        );
        assert_eq!(get_raw(addr, &huge).0, 431);
    }

    #[test]
    fn strips_client_sent_forwarding_headers() {
        let (a, ta) = backend("app");
        let mut table = RouteTable::new();
        table.insert("main", a).unwrap();
        let router = Router::bind("127.0.0.1:0".parse().unwrap(), table)
            .unwrap()
            .spawn()
            .unwrap();
        let (code, body) = get_raw(
            router.local_addr(),
            "GET / HTTP/1.1\r\nHost: main.localhost\r\n\
             X-Forwarded-For: 6.6.6.6\r\n\
             x-forwarded-proto: https\r\n\
             X-FORWARDED-HOST: evil.example\r\n\
             X-Forwarded-Prefix: /admin\r\n\
             Forwarded: for=6.6.6.6;proto=https\r\n\
             X-Forwarded-Custom: a,\r\n \
             folded-evil\r\n\
             X-Real: keep\r\n\
             X-Forwarded: odd-but-not-ours\r\n\
             User-Agent: t\r\n\r\n",
        );
        assert_eq!(code, 200, "{body}");
        let head = body.strip_prefix("app\n").unwrap();
        for bad in ["6.6.6.6", "https", "evil.example", "/admin", "folded-evil"] {
            assert!(!head.contains(bad), "{bad} leaked: {head}");
        }
        assert_eq!(head.matches("X-Forwarded-For: 127.0.0.1\r\n").count(), 1);
        assert_eq!(head.matches("X-Forwarded-Proto: http\r\n").count(), 1);
        assert_eq!(
            head.matches("X-Forwarded-Host: main.localhost\r\n").count(),
            1
        );
        let lower = head.to_ascii_lowercase();
        assert_eq!(lower.matches("x-forwarded-for:").count(), 1, "{head}");
        assert!(!lower.contains("\nforwarded:"), "{head}");
        // Other headers survive in order, and the head still ends cleanly.
        assert!(head.contains("X-Real: keep\r\n"), "{head}");
        assert!(head.contains("X-Forwarded: odd-but-not-ours\r\n"), "{head}");
        assert!(head.contains("Host: main.localhost\r\n"), "{head}");
        assert!(head.ends_with("User-Agent: t\r\n\r\n"), "{head}");
        router.shutdown();
        stop_backend(a, ta);
    }

    #[test]
    fn forwarding_header_names() {
        for (name, strip) in [
            ("X-Forwarded-For", true),
            ("x-forwarded-proto", true),
            (" X-Forwarded-Host ", true),
            ("X-Forwarded-", true),
            ("Forwarded", true),
            ("FORWARDED", true),
            ("X-Forwarded", false),
            ("X-Forwardedx", false),
            ("Forwarded-For", false),
            ("Host", false),
            ("", false),
            ("ü-forwarded-for", false),
        ] {
            assert_eq!(is_forwarding_header(name), strip, "{name:?}");
        }
    }

    #[test]
    fn accept_backoff_doubles_up_to_the_cap() {
        assert_eq!(accept_backoff(1), MIN_ACCEPT_BACKOFF);
        assert_eq!(accept_backoff(2), MIN_ACCEPT_BACKOFF * 2);
        assert_eq!(accept_backoff(3), MIN_ACCEPT_BACKOFF * 4);
        let mut prev = Duration::ZERO;
        for n in 1..100 {
            let d = accept_backoff(n);
            assert!(d >= prev && d <= MAX_ACCEPT_BACKOFF, "{n}: {d:?}");
            prev = d;
        }
        assert_eq!(accept_backoff(u32::MAX), MAX_ACCEPT_BACKOFF);
        assert_eq!(accept_backoff(0), MIN_ACCEPT_BACKOFF);
    }

    #[test]
    fn caps_concurrent_connections_with_503() {
        let (a, ta) = backend("app");
        let mut table = RouteTable::new();
        table.insert("main", a).unwrap();
        let router = Router::bind("127.0.0.1:0".parse().unwrap(), table)
            .unwrap()
            .with_max_connections(1)
            .spawn()
            .unwrap();
        let addr = router.local_addr();
        // Hold the only slot: an unfinished request head keeps its handler
        // waiting in read_head.
        let mut held = TcpStream::connect(addr).unwrap();
        held.write_all(b"GET / HTTP/1.1\r\n").unwrap();
        // The accept loop counts `held` before it accepts the next client.
        let (code, body) = get(addr, "main.localhost");
        assert_eq!(code, 503, "{body}");
        assert!(body.contains("connection limit"), "{body}");
        // Finishing the held request frees the slot once its tunnel closes.
        held.write_all(b"Host: main.localhost\r\n\r\n").unwrap();
        let mut resp = String::new();
        held.read_to_string(&mut resp).unwrap();
        assert!(resp.starts_with("HTTP/1.1 200"), "{resp}");
        drop(held);
        // Poll against a generous deadline, not a fixed 2 s of retries: under
        // load the tunnel threads can be slow to notice the close (bead
        // yonk-d1i3). A slot that is never released still fails below.
        let deadline = std::time::Instant::now() + Duration::from_secs(60);
        let mut code = get(addr, "main.localhost").0;
        while code != 200 && std::time::Instant::now() < deadline {
            thread::sleep(Duration::from_millis(10));
            code = get(addr, "main.localhost").0;
        }
        assert_eq!(code, 200, "slot was never released");
        router.shutdown();
        stop_backend(a, ta);
    }

    #[test]
    fn set_table_reroutes_live() {
        let (a, ta) = backend("one");
        let (b, tb) = backend("two");
        let mut table = RouteTable::new();
        table.insert("dev", a).unwrap();
        let router = Router::bind("127.0.0.1:0".parse().unwrap(), table)
            .unwrap()
            .spawn()
            .unwrap();
        assert!(get(router.local_addr(), "dev.localhost")
            .1
            .starts_with("one\n"));
        let mut table = RouteTable::new();
        table.insert("dev", b).unwrap();
        router.set_table(table);
        assert!(get(router.local_addr(), "dev.localhost")
            .1
            .starts_with("two\n"));
        drop(router);
        stop_backend(a, ta);
        stop_backend(b, tb);
    }

    #[test]
    fn host_labels() {
        for (branch, label) in [
            ("main", "main"),
            ("feat/Login_v2", "feat-login-v2"),
            ("--x--", "x"),
            ("a//b", "a-b"),
            ("ünï", "n"),
            ("///", ""),
        ] {
            assert_eq!(host_label(branch), label, "{branch}");
        }
        assert_eq!(host_label(&"x".repeat(100)).len(), 63);
        let u = unique_label(&"y".repeat(100));
        assert!(u.len() <= 63 && u.starts_with("yyy"), "{u}");
        assert!(unique_label("///").starts_with("b-"));
        assert_ne!(unique_label("feat/a"), unique_label("feat-a"));
        assert_eq!(unique_label("feat/a"), unique_label("feat/a"));
    }

    #[test]
    fn resolve_hosts() {
        let mut t = RouteTable::new();
        let a: SocketAddr = "127.0.0.1:1".parse().unwrap();
        t.insert("feat/x", a).unwrap();
        for (host, ok) in [
            ("feat-x.localhost", true),
            ("feat-x.localhost:7000", true),
            ("FEAT-X.localhost.", true),
            ("a.b.feat-x.localhost", true),
            (" feat-x.localhost ", true),
            ("localhost", false),
            (".localhost", false),
            ("feat-x.local", false),
            ("feat-x.localhost.evil.com", false),
            ("feat-xlocalhost", false),
            ("[::1]:7000", false),
            ("", false),
        ] {
            assert_eq!(t.resolve(host).is_some(), ok, "{host:?}");
        }
        assert!(matches!(
            t.insert("///", a),
            Err(RouterError::EmptyLabel(_))
        ));
        assert!(t.remove("feat/x"));
        assert!(!t.remove("feat/x"));
        assert!(t.resolve("feat-x.localhost").is_none());
    }

    #[test]
    fn colliding_labels_route_only_by_unique_name() {
        let a: SocketAddr = "127.0.0.1:1".parse().unwrap();
        let b: SocketAddr = "127.0.0.1:2".parse().unwrap();
        let mut t = RouteTable::new();
        t.insert("feat/a", a).unwrap();
        t.insert("feat-a", b).unwrap();
        assert!(
            t.resolve("feat-a.localhost").is_none(),
            "ambiguous label must not route"
        );
        assert_eq!(t.warnings().len(), 1);
        let ua = format!("{}.localhost", unique_label("feat/a"));
        let ub = format!("{}.localhost", unique_label("feat-a"));
        assert_eq!(t.resolve(&ua).map(|r| r.backend), Some(a));
        assert_eq!(t.resolve(&ub).map(|r| r.backend), Some(b));
        assert_eq!(t.hosts_for("feat/a"), vec![ua]);
        // Removing one makes the plain label unambiguous again.
        t.remove("feat-a");
        assert!(t.warnings().is_empty());
        assert_eq!(t.resolve("feat-a.localhost").map(|r| r.backend), Some(a));
        assert_eq!(t.hosts_for("feat/a").len(), 2);
    }

    /// Two branches whose 32-bit hashes collide on top of the same plain
    /// label: neither may open the other's app.
    #[test]
    fn colliding_unique_labels_route_to_neither() {
        let (x, y) = (
            "fix/LogiN.pAge-And.UsEr_meNu",
            "fix_LOgIn/pagE_ANd.useR-menU",
        );
        let a: SocketAddr = "127.0.0.1:1".parse().unwrap();
        let b: SocketAddr = "127.0.0.1:2".parse().unwrap();
        assert_eq!(unique_label(x), unique_label(y));
        let unique = format!("{}.localhost", unique_label(x));
        let plain = format!("{}.localhost", host_label(x));
        let mut t = RouteTable::new();
        t.insert(x, a).unwrap();
        t.insert(y, b).unwrap();
        assert_eq!(t.resolve(&unique), None);
        assert_eq!(t.resolve(&plain), None);
        assert!(t.hosts_for(x).is_empty() && t.hosts_for(y).is_empty());
        assert!(
            t.warnings()
                .iter()
                .any(|w| w.contains("share the unique name") && w.contains(x) && w.contains(y)),
            "{:?}",
            t.warnings()
        );
        // Removing one gives the other both names back.
        assert!(t.remove(x));
        assert!(t.warnings().is_empty());
        assert_eq!(t.resolve(&unique).map(|r| r.backend), Some(b));
        assert_eq!(t.resolve(&plain).map(|r| r.backend), Some(b));
        assert_eq!(t.hosts_for(y), vec![unique, plain]);
    }

    fn asg(service: &str, target: u16, protocol: &str, published: u16) -> Assignment {
        Assignment {
            service: service.into(),
            target,
            protocol: protocol.into(),
            published,
        }
    }

    #[test]
    fn picks_app_port() {
        let ports = vec![
            asg("db", 5432, "tcp", 20001),
            asg("web", 9229, "tcp", 20002),
            asg("web", 3000, "tcp", 20003),
            asg("dns", 53, "udp", 20004),
        ];
        assert_eq!(
            app_assignment(&ports, None).map(|a| a.published),
            Some(20003)
        );
        assert_eq!(
            app_assignment(&ports, Some("db")).map(|a| a.published),
            Some(20001)
        );
        assert_eq!(
            app_assignment(&ports, Some("dns")),
            None,
            "udp never routes"
        );
        assert_eq!(app_assignment(&ports, Some("missing")), None);
        let no_app = vec![asg("db", 5432, "tcp", 1), asg("svc", 8080, "tcp", 2)];
        assert_eq!(app_assignment(&no_app, None).map(|a| a.published), Some(2));
        let odd = vec![asg("x", 1, "tcp", 7), asg("y", 2, "tcp", 8)];
        assert_eq!(app_assignment(&odd, None).map(|a| a.published), Some(7));
        assert_eq!(app_assignment(&[], None), None);
    }

    #[test]
    fn table_from_registry() {
        let mut reg = PortRegistry::default();
        reg.envs.insert(
            "/r/.git#feat/one".into(),
            vec![asg("web", 80, "tcp", 21000), asg("db", 5432, "tcp", 21001)],
        );
        reg.envs
            .insert("/r/.git#two".into(), vec![asg("app", 3000, "tcp", 21002)]);
        reg.envs
            .insert("/r/.git#udp-only".into(), vec![asg("x", 53, "udp", 21003)]);
        reg.envs.insert(
            "/other/.git#feat/one".into(),
            vec![asg("web", 80, "tcp", 22000)],
        );
        let t = RouteTable::from_registry(&reg, "/r/.git", None);
        assert_eq!(
            t.resolve("feat-one.localhost").map(|r| r.backend),
            Some("127.0.0.1:21000".parse().unwrap())
        );
        assert_eq!(
            t.resolve("two.localhost").map(|r| r.backend),
            Some("127.0.0.1:21002".parse().unwrap())
        );
        assert!(t.resolve("udp-only.localhost").is_none());
        assert_eq!(t.routes().count(), 2, "other repos are not routed");
        assert!(t.warnings().iter().any(|w| w.contains("udp-only")));
    }
}
