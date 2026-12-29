//! `yonk env up` / `yonk env down`: per-worktree compose services with
//! unique, stable host ports. Bead yonk-a80.1.
//!
//! Flow of `up`:
//! 1. `docker compose config --format json` normalizes the worktree's compose
//!    files (interpolation, `extends`, multiple `-f`, relative paths).
//! 2. [`yonk_core::env::compose::plan`] rewrites that model: unique project
//!    name, stable host ports from the shared port registry, scoped names.
//! 3. The result is written under the worktree's git dir
//!    (`<git-dir>/yonk/env/compose.json` plus `ports.env`) and started with
//!    `docker compose -p <project> -f compose.json up -d`.
//! 4. Unless `--no-db`, each Postgres service gets the worktree's own
//!    database (bead yonk-a80.3.2): `up` waits until Postgres accepts TCP
//!    connections (`pg_isready` through `docker compose exec`, bounded
//!    retries), then clones the service's database (the template) into
//!    [`yonk_core::env::postgres::database_name`] unless it already exists,
//!    and prints its `DATABASE_URL`. `down` drops it again before stopping
//!    the services.
//!
//! `yonk env router` serves every branch's app at `<branch>.localhost:<port>`
//! (bead yonk-63an): it routes from the same port registry and reloads it
//! while running, so `env up` / `env down` in any worktree take effect live.
//!
//! All Docker calls go through the [`Compose`] trait so the command is tested
//! without Docker. The port registry is one JSON file per user (every repo
//! and worktree on the machine), so ports never collide across repos either.

use std::ffi::OsString;
use std::fs;
use std::io::{ErrorKind, Write};
use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::path::{Path, PathBuf};
use std::process::{Command, ExitCode, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use anyhow::{bail, Context, Result};
use clap::{Args, Subcommand};
use serde_json::{json, Value};
use yonk_core::env::compose::{self, EnvPlan, PortRange, PortRegistry};
use yonk_core::env::postgres::{self, PgPlan, PgService};
use yonk_core::env::router::{self, RouteTable, Router};
use yonk_core::file_lock::{Lock, LockError};

/// Compose files looked up in the worktree root, in compose's own order.
const COMPOSE_FILES: [&str; 4] = [
    "compose.yaml",
    "compose.yml",
    "docker-compose.yaml",
    "docker-compose.yml",
];
/// How often a running router re-reads the port registry.
const ROUTER_RELOAD: Duration = Duration::from_secs(1);
/// How often a running router checks whether it should stop.
const ROUTER_TICK: Duration = Duration::from_millis(50);
/// How many times `env up` asks a Postgres service whether it is ready.
const PG_READY_ATTEMPTS: u32 = 60;
/// Wait between two readiness probes.
const PG_READY_DELAY: Duration = Duration::from_secs(1);
/// Where `pg_isready` probes inside the container. TCP on purpose: during its
/// first start the official image runs the init scripts (the seed data)
/// against a temporary server that listens on the Unix socket only, so a
/// socket probe could clone a half-seeded template.
const PG_PROBE_HOST: &str = "127.0.0.1";

#[derive(Args, Debug)]
pub struct EnvArgs {
    #[command(subcommand)]
    pub cmd: EnvCmd,
}

#[derive(Subcommand, Debug)]
pub enum EnvCmd {
    /// Reconcile linked worktrees after a Git event (best effort).
    Hook { args: Vec<String> },
    /// Manage automatic worktree environment hooks.
    Hooks {
        #[command(subcommand)]
        action: Hooks,
    },
    /// Start this worktree's compose services on ports unique to its branch.
    Up(UpArgs),
    /// Stop this worktree's compose services.
    Down(DownArgs),
    /// Serve each branch's app at http://<branch>.localhost:<port>/.
    Router(RouterArgs),
}

#[derive(Args, Debug)]
pub struct RouterArgs {
    /// Port to listen on (not 7000 or 5000: macOS AirPlay Receiver holds those).
    #[arg(long, default_value_t = router::DEFAULT_ROUTER_PORT)]
    pub port: u16,
    /// Address to listen on; the default serves this machine only.
    #[arg(long, default_value_t = IpAddr::V4(Ipv4Addr::LOCALHOST))]
    pub bind: IpAddr,
    /// Compose service that serves each branch's app (default: guessed: web, app, frontend, ...).
    #[arg(long)]
    pub service: Option<String>,
    /// Print the routes and exit instead of serving.
    #[arg(long)]
    pub list: bool,
    /// With --list, print the routes as JSON.
    #[arg(long, requires = "list")]
    pub json: bool,
}

impl Default for RouterArgs {
    fn default() -> Self {
        RouterArgs {
            port: router::DEFAULT_ROUTER_PORT,
            bind: IpAddr::V4(Ipv4Addr::LOCALHOST),
            service: None,
            list: false,
            json: false,
        }
    }
}

#[derive(Args, Debug)]
pub struct UpArgs {
    /// Compose file(s) (default: compose.yaml / docker-compose.yml in the worktree root).
    #[arg(short = 'f', long = "file")]
    pub files: Vec<PathBuf>,
    /// Environment branch (default: the worktree's current branch).
    #[arg(long)]
    pub branch: Option<String>,
    /// Print the plan without reserving ports or starting anything.
    #[arg(long)]
    pub dry_run: bool,
    /// Print the plan as JSON.
    #[arg(long)]
    pub json: bool,
    /// First host port to allocate from.
    #[arg(long, default_value_t = compose::DEFAULT_PORT_BASE)]
    pub port_base: u16,
    /// Number of host ports to allocate from.
    #[arg(long, default_value_t = compose::DEFAULT_PORT_SPAN)]
    pub port_span: u16,
    /// Don't create the worktree's own Postgres database.
    #[arg(long)]
    pub no_db: bool,
    /// Port `yonk env router` listens on, for the printed router URL.
    #[arg(long, default_value_t = router::DEFAULT_ROUTER_PORT)]
    pub router_port: u16,
}

impl Default for UpArgs {
    fn default() -> Self {
        UpArgs {
            files: Vec::new(),
            branch: None,
            dry_run: false,
            json: false,
            port_base: compose::DEFAULT_PORT_BASE,
            port_span: compose::DEFAULT_PORT_SPAN,
            no_db: false,
            router_port: router::DEFAULT_ROUTER_PORT,
        }
    }
}

#[derive(Args, Debug, Default)]
pub struct DownArgs {
    /// Environment branch (default: the worktree's current branch).
    #[arg(long)]
    pub branch: Option<String>,
    /// Also free the branch's reserved host ports (it gets new ones next time),
    /// even if docker is missing or stopping the containers fails.
    #[arg(long)]
    pub release: bool,
    /// Don't drop the worktree's own Postgres database.
    #[arg(long)]
    pub no_db: bool,
}

/// The Docker boundary: everything `yonk env` asks of `docker compose`.
pub trait Compose {
    fn list_projects(&self) -> Result<Vec<String>>;
    fn down_volumes(&self, project: &str, file: Option<&Path>) -> Result<()>;
    /// The normalized compose model as JSON (`docker compose config --format json`).
    fn config(&self, dir: &Path, project: &str, files: &[PathBuf]) -> Result<String>;
    /// Start the services of `file` under `project`, detached.
    fn up(&self, dir: &Path, project: &str, file: &Path) -> Result<()>;
    /// Stop and remove `project`'s containers and networks.
    fn down(&self, project: &str, file: Option<&Path>) -> Result<()>;
    /// Run `cmd` in the running container of `service` and return its
    /// stdout (`docker compose exec -T`). Each `env` variable is passed by
    /// name only (`-e KEY`) with its value in docker's own environment, so a
    /// password never shows up in an argument list.
    fn exec(&self, target: &ExecTarget<'_>, env: &[(&str, &str)], cmd: &[String])
        -> Result<String>;
    /// Wait `d` between two readiness probes.
    fn pause(&self, d: Duration) {
        std::thread::sleep(d);
    }
}

/// The compose project and service a command runs in.
#[derive(Debug, Clone, Copy)]
pub struct ExecTarget<'a> {
    pub dir: &'a Path,
    pub project: &'a str,
    pub file: &'a Path,
    pub service: &'a str,
}

fn base_args(project: &str) -> Vec<OsString> {
    vec!["compose".into(), "-p".into(), project.into()]
}

fn file_args(args: &mut Vec<OsString>, files: &[&Path]) {
    for f in files {
        args.push("-f".into());
        args.push(f.as_os_str().to_owned());
    }
}

/// `docker compose -p P --project-directory D -f F.. config --format json`
pub fn config_args(dir: &Path, project: &str, files: &[PathBuf]) -> Vec<OsString> {
    let mut a = base_args(project);
    a.push("--project-directory".into());
    a.push(dir.as_os_str().to_owned());
    file_args(
        &mut a,
        &files.iter().map(PathBuf::as_path).collect::<Vec<_>>(),
    );
    a.extend(["config", "--format", "json"].map(OsString::from));
    a
}

/// `docker compose -p P --project-directory D -f F up -d --remove-orphans`
pub fn up_args(dir: &Path, project: &str, file: &Path) -> Vec<OsString> {
    let mut a = base_args(project);
    a.push("--project-directory".into());
    a.push(dir.as_os_str().to_owned());
    file_args(&mut a, &[file]);
    a.extend(["up", "-d", "--remove-orphans"].map(OsString::from));
    a
}

/// `docker compose -p P [-f F] down --remove-orphans`
pub fn down_args(project: &str, file: Option<&Path>) -> Vec<OsString> {
    let mut a = base_args(project);
    file_args(&mut a, &file.into_iter().collect::<Vec<_>>());
    a.extend(["down", "--remove-orphans"].map(OsString::from));
    a
}

/// `docker compose -p P --project-directory D -f F exec -T [-e K].. SERVICE CMD..`
pub fn exec_args(t: &ExecTarget<'_>, env_names: &[&str], cmd: &[String]) -> Vec<OsString> {
    let mut a = base_args(t.project);
    a.push("--project-directory".into());
    a.push(t.dir.as_os_str().to_owned());
    file_args(&mut a, &[t.file]);
    a.extend(["exec", "-T"].map(OsString::from));
    for k in env_names {
        a.push("-e".into());
        a.push((*k).into());
    }
    a.push(t.service.into());
    a.extend(cmd.iter().map(OsString::from));
    a
}

/// The real `docker` CLI (`$YONK_DOCKER` overrides the binary).
pub struct DockerCli {
    bin: OsString,
    /// Discard what `docker compose` prints on stdout.
    pub(crate) quiet: bool,
}

impl DockerCli {
    pub fn from_env() -> Self {
        DockerCli {
            quiet: false,
            bin: std::env::var_os("YONK_DOCKER").unwrap_or_else(|| "docker".into()),
        }
    }

    fn command(&self, args: &[OsString]) -> Command {
        let mut c = Command::new(&self.bin);
        c.args(args);
        c
    }

    fn describe(&self, args: &[OsString]) -> String {
        let mut s = self.bin.to_string_lossy().into_owned();
        for a in args {
            s.push(' ');
            s.push_str(&a.to_string_lossy());
        }
        s
    }

    /// A failure to start `docker` at all; a missing binary gets a clear
    /// message instead of the bare OS error.
    fn spawn_error(&self, e: std::io::Error, args: &[OsString]) -> anyhow::Error {
        if e.kind() == ErrorKind::NotFound {
            anyhow::anyhow!(
                "docker not found: `{}` is not installed or not on PATH; install Docker \
                 (with the compose plugin) or point $YONK_DOCKER at the docker binary",
                self.bin.to_string_lossy()
            )
        } else {
            anyhow::Error::new(e).context(format!("running {}", self.describe(args)))
        }
    }

    fn run(&self, args: &[OsString]) -> Result<()> {
        let mut command = self.command(args);
        if self.quiet {
            command.stdout(Stdio::null()).stdin(Stdio::null());
        }
        let status = command.status().map_err(|e| self.spawn_error(e, args))?;
        if !status.success() {
            bail!("{} failed ({status})", self.describe(args));
        }
        Ok(())
    }
}

impl Compose for DockerCli {
    fn list_projects(&self) -> Result<Vec<String>> {
        let out = Command::new(&self.bin)
            .args(["compose", "ls", "--all", "--format", "json"])
            .output()?;
        if !out.status.success() {
            bail!(
                "docker compose ls: {}",
                String::from_utf8_lossy(&out.stderr)
            );
        }
        if out.stdout.iter().all(u8::is_ascii_whitespace) {
            return Ok(vec![]);
        }
        let rows: Option<Vec<Value>> = serde_json::from_slice(&out.stdout)?;
        Ok(rows
            .unwrap_or_default()
            .iter()
            .filter_map(|v| v["Name"].as_str().map(String::from))
            .collect())
    }
    fn down_volumes(&self, project: &str, file: Option<&Path>) -> Result<()> {
        let mut args = down_args(project, file);
        args.push("-v".into());
        self.run(&args)
    }
    fn config(&self, dir: &Path, project: &str, files: &[PathBuf]) -> Result<String> {
        let args = config_args(dir, project, files);
        let out = self
            .command(&args)
            .stdin(Stdio::null())
            .output()
            .map_err(|e| self.spawn_error(e, &args))?;
        if !out.status.success() {
            bail!(
                "{} failed: {}",
                self.describe(&args),
                String::from_utf8_lossy(&out.stderr).trim()
            );
        }
        String::from_utf8(out.stdout).context("docker compose config printed invalid UTF-8")
    }

    fn up(&self, dir: &Path, project: &str, file: &Path) -> Result<()> {
        self.run(&up_args(dir, project, file))
    }

    fn down(&self, project: &str, file: Option<&Path>) -> Result<()> {
        self.run(&down_args(project, file))
    }

    fn exec(
        &self,
        target: &ExecTarget<'_>,
        env: &[(&str, &str)],
        cmd: &[String],
    ) -> Result<String> {
        let names: Vec<&str> = env.iter().map(|(k, _)| *k).collect();
        let args = exec_args(target, &names, cmd);
        let out = self
            .command(&args)
            .envs(env.iter().copied())
            .stdin(Stdio::null())
            .output()
            .map_err(|e| self.spawn_error(e, &args))?;
        if !out.status.success() {
            bail!(
                "{} failed ({}): {}",
                self.describe(&args),
                out.status,
                String::from_utf8_lossy(&out.stderr).trim()
            );
        }
        Ok(String::from_utf8_lossy(&out.stdout).into_owned())
    }
}

/// Where this worktree's environment lives.
#[derive(Debug, Clone)]
pub struct Ctx {
    /// Worktree root (compose project directory).
    pub root: PathBuf,
    /// The worktree's own git dir; generated files go under `yonk/env/`.
    pub git_dir: PathBuf,
    /// Short repo name, for the project name.
    pub repo: String,
    /// The clone's absolute git common dir, shared by all its worktrees.
    /// Mixed into the project name so same-named clones don't collide.
    pub clone: String,
    /// Registry key: `<common git dir>#<branch>`.
    pub env_id: String,
    pub branch: String,
    /// The shared port registry file.
    pub registry: PathBuf,
}

impl Ctx {
    pub(crate) fn detect(branch: Option<String>) -> Result<Self> {
        let root = PathBuf::from(git(&["rev-parse", "--show-toplevel"])?);
        let git_dir = PathBuf::from(git(&["rev-parse", "--absolute-git-dir"])?);
        let common = common_git_dir()?;
        let branch = match branch {
            Some(b) => b,
            // `symbolic-ref` also works on a branch with no commits yet.
            None => match git(&["symbolic-ref", "--short", "-q", "HEAD"]) {
                Ok(b) if !b.is_empty() => b,
                // Detached HEAD: the worktree's directory name stands in.
                _ => dir_name(&root),
            },
        };
        if branch.trim().is_empty() {
            bail!("cannot tell the branch; pass --branch");
        }
        Ok(Ctx {
            repo: repo_name(&common),
            clone: common.display().to_string(),
            env_id: format!("{}#{branch}", common.display()),
            registry: registry_path(&common),
            root,
            git_dir,
            branch,
        })
    }

    fn project(&self) -> String {
        compose::project_name(&self.repo, &self.branch, &self.clone)
    }

    fn out_dir(&self) -> PathBuf {
        self.git_dir.join("yonk").join("env")
    }
}

/// The repository's common git dir, absolute and canonical: the part of
/// every environment id before `#`, shared by all its worktrees.
fn common_git_dir() -> Result<PathBuf> {
    let common = PathBuf::from(git(&["rev-parse", "--git-common-dir"])?);
    let common = if common.is_absolute() {
        common
    } else {
        std::env::current_dir()?.join(common)
    };
    Ok(fs::canonicalize(&common).unwrap_or(common))
}

fn dir_name(p: &Path) -> String {
    p.file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default()
}

/// `/src/app/.git` -> `app`; a bare `app.git` -> `app`.
fn repo_name(common: &Path) -> String {
    let name = dir_name(common);
    if name == ".git" {
        common.parent().map(dir_name).unwrap_or_default()
    } else {
        name.strip_suffix(".git").unwrap_or(&name).to_string()
    }
}

/// `$YONK_ENV_REGISTRY`, else `$XDG_STATE_HOME/yonk/env-ports.json`, else
/// `~/.local/state/yonk/env-ports.json`, else under the repo's git dir.
fn registry_path(common: &Path) -> PathBuf {
    let var = |k| {
        std::env::var_os(k)
            .filter(|v| !v.is_empty())
            .map(PathBuf::from)
    };
    registry_path_from(
        var("YONK_ENV_REGISTRY"),
        var("XDG_STATE_HOME"),
        var("HOME"),
        common,
    )
}

fn registry_path_from(
    explicit: Option<PathBuf>,
    xdg_state: Option<PathBuf>,
    home: Option<PathBuf>,
    common: &Path,
) -> PathBuf {
    if let Some(p) = explicit {
        return p;
    }
    let state = xdg_state.or_else(|| home.map(|h| h.join(".local").join("state")));
    match state {
        Some(s) => s.join("yonk").join("env-ports.json"),
        None => common.join("yonk").join("env-ports.json"),
    }
}

fn git(args: &[&str]) -> Result<String> {
    git_at(Path::new("."), args)
}
fn git_at(dir: &Path, args: &[&str]) -> Result<String> {
    Ok(String::from_utf8_lossy(&git_bytes_at(dir, args)?)
        .trim()
        .to_string())
}
fn git_bytes_at(dir: &Path, args: &[&str]) -> Result<Vec<u8>> {
    let out = Command::new("git")
        .current_dir(dir)
        .args(args)
        .output()
        .with_context(|| format!("running git {}", args.join(" ")))?;
    if !out.status.success() {
        bail!(
            "git {} failed (run yonk env inside a git worktree): {}",
            args.join(" "),
            String::from_utf8_lossy(&out.stderr).trim()
        );
    }
    Ok(out.stdout)
}

/// True if nothing on this machine is listening on `port`.
pub(crate) fn host_port_free(port: u16) -> bool {
    std::net::TcpListener::bind(("0.0.0.0", port)).is_ok()
}

pub fn run(args: EnvArgs) -> Result<ExitCode> {
    let docker = DockerCli::from_env();
    match args.cmd {
        EnvCmd::Hook { args } => Ok(hook_main(
            &args,
            Path::new("."),
            &DockerCli {
                quiet: true,
                ..docker
            },
        )),
        EnvCmd::Hooks { action } => {
            edit_hooks(
                Path::new(&git(&["rev-parse", "--git-path", "hooks"])?),
                matches!(action, Hooks::Install),
            )?;
            Ok(ExitCode::SUCCESS)
        }
        EnvCmd::Up(a) => {
            let ctx = Ctx::detect(a.branch.clone())?;
            up_with(
                &docker,
                &ctx,
                &a,
                &mut host_port_free,
                &mut std::io::stdout(),
            )
        }
        EnvCmd::Down(a) => {
            let ctx = Ctx::detect(a.branch.clone())?;
            down_with(&docker, &ctx, &a, &mut std::io::stdout())
        }
        EnvCmd::Router(a) => {
            let common = common_git_dir()?;
            let repo = common.display().to_string();
            let registry = registry_path(&common);
            if a.list {
                let table = router_table(&registry, &repo, a.service.as_deref())?;
                print_routes(&mut std::io::stdout(), &table, a.port, a.json)?;
                return Ok(ExitCode::SUCCESS);
            }
            // Runs until the process is interrupted.
            let stop = AtomicBool::new(false);
            serve_router(&registry, &repo, &a, &stop, &mut std::io::stdout())
        }
    }
}

/// The routes for repository `repo` (its common git dir) from the registry.
pub fn router_table(registry: &Path, repo: &str, service: Option<&str>) -> Result<RouteTable> {
    let reg = load_registry(registry)?;
    Ok(RouteTable::from_registry(&reg, repo, service))
}

/// `http://<host>:<port>/`, without `:80`.
fn route_url(host: &str, port: u16) -> String {
    if port == 80 {
        format!("http://{host}/")
    } else {
        format!("http://{host}:{port}/")
    }
}

/// One line per routed branch (or a JSON document), then the warnings on stderr.
pub fn print_routes(out: &mut dyn Write, table: &RouteTable, port: u16, json: bool) -> Result<()> {
    if json {
        let routes: Vec<Value> = table
            .routes()
            .map(|r| {
                let hosts = table.hosts_for(&r.branch);
                json!({
                    "branch": r.branch,
                    "backend": r.backend.to_string(),
                    "urls": hosts.iter().map(|h| route_url(h, port)).collect::<Vec<_>>(),
                })
            })
            .collect();
        let doc = crate::json_out::stamp(
            "env-router",
            json!({ "port": port, "routes": routes, "warnings": table.warnings() }),
        );
        writeln!(out, "{doc}")?;
        return Ok(());
    }
    if table.is_empty() {
        writeln!(
            out,
            "no branch environments yet; run `yonk env up` in a worktree"
        )?;
    }
    for r in table.routes() {
        let url = table
            .hosts_for(&r.branch)
            .last()
            .map(|h| route_url(h, port))
            .unwrap_or_default();
        writeln!(out, "  {:<40} -> {}  ({})", url, r.backend, r.branch)?;
    }
    for w in table.warnings() {
        eprintln!("yonk env router: warning: {w}");
    }
    Ok(())
}

/// Serve the router until `stop` is set, re-reading the registry every
/// [`ROUTER_RELOAD`] so environments started or stopped meanwhile are
/// routed at once. A registry that fails to load keeps the last good table.
pub fn serve_router(
    registry: &Path,
    repo: &str,
    args: &RouterArgs,
    stop: &AtomicBool,
    out: &mut dyn Write,
) -> Result<ExitCode> {
    let (handle, table) = start_router(registry, repo, args)?;
    run_router(
        handle,
        table,
        registry,
        repo,
        args.service.as_deref(),
        stop,
        out,
    )
}

fn start_router(
    registry: &Path,
    repo: &str,
    args: &RouterArgs,
) -> Result<(router::RouterHandle, RouteTable)> {
    let table = router_table(registry, repo, args.service.as_deref())?;
    let addr = SocketAddr::new(args.bind, args.port);
    let handle = match Router::bind(addr, table.clone()) {
        Ok(r) => r.spawn()?,
        Err(router::RouterError::Bind { source, .. }) if source.kind() == ErrorKind::AddrInUse => {
            bail!(
                "cannot listen on {addr}: port {} is in use (another router or app?); \
                 pass --port to pick another",
                args.port
            )
        }
        Err(e) => return Err(e.into()),
    };
    if !args.bind.is_loopback() {
        eprintln!(
            "yonk env router: warning: listening on {addr}, so other machines on the \
             network can reach every branch's app"
        );
    }
    Ok((handle, table))
}

fn run_router(
    handle: router::RouterHandle,
    mut table: RouteTable,
    registry: &Path,
    repo: &str,
    service: Option<&str>,
    stop: &AtomicBool,
    out: &mut dyn Write,
) -> Result<ExitCode> {
    let port = handle.local_addr().port();
    writeln!(out, "yonk env router on {}", handle.local_addr())?;
    print_routes(out, &table, port, false)?;
    out.flush()?;
    let mut last_load = Instant::now();
    let mut last_error: Option<String> = None;
    while !stop.load(Ordering::SeqCst) {
        std::thread::sleep(ROUTER_TICK);
        if last_load.elapsed() < ROUTER_RELOAD {
            continue;
        }
        last_load = Instant::now();
        match router_table(registry, repo, service) {
            Ok(next) if next != table => {
                last_error = None;
                handle.set_table(next.clone());
                table = next;
                writeln!(out, "routes changed:")?;
                print_routes(out, &table, port, false)?;
                out.flush()?;
            }
            Ok(_) => last_error = None,
            Err(e) => {
                // Warn once per distinct error, not once a second.
                let msg = format!("{e:#}");
                if last_error.as_deref() != Some(msg.as_str()) {
                    eprintln!("yonk env router: warning: keeping the old routes: {msg}");
                    last_error = Some(msg);
                }
            }
        }
    }
    handle.shutdown();
    Ok(ExitCode::SUCCESS)
}

fn find_compose_files(root: &Path, given: &[PathBuf]) -> Result<Vec<PathBuf>> {
    if !given.is_empty() {
        return Ok(given
            .iter()
            .map(|f| {
                if f.is_absolute() {
                    f.clone()
                } else {
                    root.join(f)
                }
            })
            .collect());
    }
    COMPOSE_FILES
        .iter()
        .map(|n| root.join(n))
        .find(|p| p.is_file())
        .map(|p| vec![p])
        .with_context(|| {
            format!(
                "no compose file in {} (looked for {}); pass -f",
                root.display(),
                COMPOSE_FILES.join(", ")
            )
        })
}

pub fn up_with(
    docker: &dyn Compose,
    ctx: &Ctx,
    args: &UpArgs,
    is_free: &mut dyn FnMut(u16) -> bool,
    out: &mut dyn Write,
) -> Result<ExitCode> {
    let range = PortRange::new(args.port_base, args.port_span)?;
    let files = find_compose_files(&ctx.root, &args.files)?;
    let project = ctx.project();
    let raw = docker.config(&ctx.root, &project, &files)?;
    let model: Value =
        serde_json::from_str(&raw).context("docker compose config printed invalid JSON")?;

    // The registry as it stands after planning (this branch included), so
    // the router URL accounts for look-alike branches the router would split.
    let (plan, reg) = if args.dry_run {
        let mut reg = load_registry(&ctx.registry)?;
        let plan = compose::plan(&model, &project, &ctx.env_id, &mut reg, range, is_free)?;
        (plan, reg)
    } else {
        with_registry(&ctx.registry, |reg| {
            let plan = compose::plan(&model, &project, &ctx.env_id, reg, range, &mut *is_free)?;
            let mut manual = load_manual(&ctx.registry)?;
            manual.insert(ctx.env_id.clone(), project.clone());
            save_manual(&ctx.registry, &manual)?;
            Ok((plan, reg.clone()))
        })?
    };
    let router_url = branch_router_url(&reg, ctx, args.router_port);

    let out_dir = ctx.out_dir();
    let compose_file = out_dir.join("compose.json");
    if !args.dry_run {
        fs::create_dir_all(&out_dir).with_context(|| format!("creating {}", out_dir.display()))?;
        let text = serde_json::to_string_pretty(&plan.compose)?;
        fs::write(&compose_file, text + "\n")
            .with_context(|| format!("writing {}", compose_file.display()))?;
        let env_file = out_dir.join("ports.env");
        fs::write(&env_file, plan.dotenv())
            .with_context(|| format!("writing {}", env_file.display()))?;
    }
    for w in &plan.warnings {
        eprintln!("yonk env: warning: {w}");
    }
    let pg = if args.no_db {
        Vec::new()
    } else {
        pg_targets(&model, &ctx.env_id)?
    };
    if !args.json {
        report(out, ctx, &plan, router_url.as_deref(), args.dry_run)?;
    }
    if !args.dry_run {
        docker.up(&ctx.root, &project, &compose_file)?;
    }
    let mut dbs = Vec::with_capacity(pg.len());
    for (svc, pg_plan) in pg {
        let host_port = svc.host_port(&plan.ports);
        let status = if args.dry_run {
            DbStatus::Planned
        } else {
            let target = ExecTarget {
                dir: &ctx.root,
                project: &project,
                file: &compose_file,
                service: &pg_plan.service,
            };
            wait_ready(docker, &target, &pg_plan)?;
            if ensure_db(docker, &target, &pg_plan)? {
                DbStatus::Created
            } else {
                DbStatus::Exists
            }
        };
        if host_port.is_none() {
            eprintln!(
                "yonk env: warning: service {} does not publish its Postgres port {} on the \
                 host, so it has no DATABASE_URL here",
                pg_plan.service, pg_plan.container_port
            );
        }
        dbs.push(Db {
            url: host_port.map(|p| pg_plan.database_url("localhost", p)),
            plan: pg_plan,
            status,
        });
    }
    if args.json {
        report_json(
            out,
            ctx,
            &plan,
            &compose_file,
            router_url.as_deref(),
            args,
            &dbs,
        )?;
    } else {
        report_dbs(out, &dbs)?;
    }
    Ok(ExitCode::SUCCESS)
}

/// What became of one worktree database during `env up`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum DbStatus {
    /// Dry run: it would be created unless it exists.
    Planned,
    Created,
    /// Left as it was by an earlier `env up`.
    Exists,
}

impl DbStatus {
    fn as_str(self) -> &'static str {
        match self {
            DbStatus::Planned => "planned",
            DbStatus::Created => "created",
            DbStatus::Exists => "exists",
        }
    }
}

/// One worktree database, as `env up` reports it.
#[derive(Debug)]
struct Db {
    plan: PgPlan,
    status: DbStatus,
    /// `DATABASE_URL` on this machine; `None` when the port is not published.
    url: Option<String>,
}

/// Each Postgres service of `model` with the plan of its worktree database.
fn pg_targets(model: &Value, env_id: &str) -> Result<Vec<(PgService, PgPlan)>> {
    let hint = "pass --no-db to skip the worktree database";
    postgres::detect(model)
        .with_context(|| format!("reading the Postgres services; {hint}"))?
        .into_iter()
        .map(|svc| {
            let plan = postgres::plan(&svc, env_id)
                .with_context(|| format!("planning the database of {}; {hint}", svc.service))?;
            Ok((svc, plan))
        })
        .collect()
}

/// `PGPASSWORD` for the commands run in the container, when compose sets one.
fn pg_env(plan: &PgPlan) -> Vec<(&str, &str)> {
    plan.password
        .as_deref()
        .map(|p| ("PGPASSWORD", p))
        .into_iter()
        .collect()
}

/// `pg_isready` over TCP inside the container (see [`PG_PROBE_HOST`]).
fn pg_isready_cmd(plan: &PgPlan) -> Vec<String> {
    [
        "pg_isready",
        "-q",
        "-h",
        PG_PROBE_HOST,
        "-p",
        &plan.container_port.to_string(),
        "-U",
        &plan.user,
        "-d",
        &plan.maintenance_db,
    ]
    .map(str::to_string)
    .to_vec()
}

/// `psql` over the container's Unix socket, connected to the maintenance
/// database, running each statement on its own (`-c`, so outside a
/// transaction, as `CREATE DATABASE` requires) and stopping at the first error.
fn psql_cmd(plan: &PgPlan, sql: &[String]) -> Vec<String> {
    let mut c: Vec<String> = [
        "psql",
        "-X",
        "-q",
        "-t",
        "-A",
        "-v",
        "ON_ERROR_STOP=1",
        "-p",
        &plan.container_port.to_string(),
        "-U",
        &plan.user,
        "-d",
        &plan.maintenance_db,
    ]
    .map(str::to_string)
    .to_vec();
    for stmt in sql {
        c.push("-c".into());
        c.push(stmt.clone());
    }
    c
}

/// Probe until Postgres accepts connections, at most [`PG_READY_ATTEMPTS`] times.
fn wait_ready(docker: &dyn Compose, target: &ExecTarget<'_>, plan: &PgPlan) -> Result<()> {
    let cmd = pg_isready_cmd(plan);
    let env = pg_env(plan);
    let mut last = None;
    for attempt in 0..PG_READY_ATTEMPTS {
        if attempt > 0 {
            docker.pause(PG_READY_DELAY);
        }
        match docker.exec(target, &env, &cmd) {
            Ok(_) => return Ok(()),
            Err(e) => last = Some(e),
        }
    }
    let msg = format!(
        "Postgres service {} was not ready after {PG_READY_ATTEMPTS} tries; \
         its containers are left running (pass --no-db to skip the worktree database)",
        plan.service
    );
    Err(match last {
        Some(e) => e.context(msg),
        None => anyhow::anyhow!(msg),
    })
}

/// Does the worktree database exist?
fn db_exists(docker: &dyn Compose, target: &ExecTarget<'_>, plan: &PgPlan) -> Result<bool> {
    let sql = format!(
        "SELECT 1 FROM pg_database WHERE datname = {};",
        postgres::quote_literal(&plan.database)?
    );
    let out = docker.exec(target, &pg_env(plan), &psql_cmd(plan, &[sql]))?;
    Ok(out.lines().any(|l| l.trim() == "1"))
}

/// Create the worktree database from the template unless it exists.
/// Returns whether it was created. A failed `CREATE` is retried once (a
/// client may have reconnected to the template in between), unless the
/// database turned up meanwhile (a concurrent `env up`).
fn ensure_db(docker: &dyn Compose, target: &ExecTarget<'_>, plan: &PgPlan) -> Result<bool> {
    if db_exists(docker, target, plan)? {
        return Ok(false);
    }
    let env = pg_env(plan);
    let create = psql_cmd(plan, &plan.create_sql);
    let Err(first) = docker.exec(target, &env, &create) else {
        return Ok(true);
    };
    if db_exists(docker, target, plan)? {
        return Ok(false);
    }
    docker.exec(target, &env, &create).with_context(|| {
        format!(
            "creating database {} from {} in service {} (first try: {first:#})",
            plan.database, plan.template, plan.service
        )
    })?;
    Ok(true)
}

/// The URL `yonk env router` serves this branch's app at, the same one its
/// route list shows (the plain `<branch>.localhost` name unless another
/// branch of the repo shares it). `None` when the branch publishes no app
/// TCP port or has no usable host name.
fn branch_router_url(reg: &PortRegistry, ctx: &Ctx, port: u16) -> Option<String> {
    let table = RouteTable::from_registry(reg, &ctx.clone, None);
    let host = table.hosts_for(&ctx.branch).pop()?;
    Some(route_url(&host, port))
}

/// The URL an agent opens for a published port: `http://localhost:<port>`
/// for TCP, none for UDP.
fn port_url(a: &compose::Assignment) -> Option<String> {
    (a.protocol == "tcp").then(|| format!("http://localhost:{}", a.published))
}

fn port_json(a: &compose::Assignment) -> Value {
    json!({
        "service": a.service,
        "target": a.target,
        "protocol": a.protocol,
        "published": a.published,
        "url": port_url(a),
    })
}

/// Services with published ports, in plan order, each with its URLs.
fn services(plan: &EnvPlan) -> Vec<Value> {
    let mut out: Vec<(&str, Vec<String>)> = Vec::new();
    for a in &plan.ports {
        let i = match out.iter().position(|(n, _)| *n == a.service) {
            Some(i) => i,
            None => {
                out.push((&a.service, Vec::new()));
                out.len() - 1
            }
        };
        if let Some(u) = port_url(a) {
            out[i].1.push(u);
        }
    }
    out.into_iter()
        .map(|(name, urls)| json!({ "name": name, "urls": urls }))
        .collect()
}

fn report_json(
    out: &mut dyn Write,
    ctx: &Ctx,
    plan: &EnvPlan,
    compose_file: &Path,
    router_url: Option<&str>,
    args: &UpArgs,
    dbs: &[Db],
) -> Result<()> {
    let databases: Vec<Value> = dbs
        .iter()
        .map(|d| {
            json!({
                "service": d.plan.service,
                "database": d.plan.database,
                "template": d.plan.template,
                "status": d.status.as_str(),
                "url": d.url,
            })
        })
        .collect();
    let doc = crate::json_out::stamp(
        "env-up",
        json!({
            "project": plan.project,
            "branch": ctx.branch,
            "dry_run": args.dry_run,
            "compose_file": compose_file,
            "services": services(plan),
            "ports": plan.ports.iter().map(port_json).collect::<Vec<_>>(),
            "router_url": router_url,
            "databases": databases,
            "database_url": dbs.iter().find_map(|d| d.url.as_deref()),
            "warnings": plan.warnings,
        }),
    );
    writeln!(out, "{doc}")?;
    Ok(())
}

/// One line per worktree database, then `DATABASE_URL=` for the first one
/// reachable from the host.
fn report_dbs(out: &mut dyn Write, dbs: &[Db]) -> Result<()> {
    for d in dbs {
        let what = match d.status {
            DbStatus::Planned => "would clone",
            DbStatus::Created => "cloned from",
            DbStatus::Exists => "exists, from",
        };
        writeln!(
            out,
            "  {:<20} database {} ({what} {})",
            d.plan.service, d.plan.database, d.plan.template
        )?;
    }
    if let Some(url) = dbs.iter().find_map(|d| d.url.as_deref()) {
        writeln!(out, "DATABASE_URL={url}")?;
    }
    Ok(())
}

fn report(
    out: &mut dyn Write,
    ctx: &Ctx,
    plan: &EnvPlan,
    router_url: Option<&str>,
    dry_run: bool,
) -> Result<()> {
    let verb = if dry_run { "would start" } else { "starting" };
    writeln!(out, "{verb} {} (branch {})", plan.project, ctx.branch)?;
    for a in &plan.ports {
        writeln!(
            out,
            "  {:<20} {:>5}/{:<4} -> localhost:{}",
            a.service, a.target, a.protocol, a.published
        )?;
    }
    if let Some(url) = router_url {
        writeln!(out, "  router: {url}  (served by `yonk env router`)")?;
    }
    Ok(())
}

pub fn down_with(
    docker: &dyn Compose,
    ctx: &Ctx,
    args: &DownArgs,
    out: &mut dyn Write,
) -> Result<ExitCode> {
    let project = ctx.project();
    let out_dir = ctx.out_dir();
    let compose_file = out_dir.join("compose.json");
    let file = compose_file.is_file().then_some(compose_file.as_path());
    if !args.no_db {
        if let Some(f) = file {
            drop_dbs(docker, &ctx.root, &ctx.env_id, &project, f, out);
        }
    }
    let stopped = docker.down(&project, file);
    if !args.release {
        stopped?;
        writeln!(out, "stopped {project}")?;
        return Ok(ExitCode::SUCCESS);
    }
    if stopped.is_ok() {
        writeln!(out, "stopped {project}")?;
    }
    // `--release` frees the ports even when docker is missing or `compose
    // down` fails: the reservation lives in yonk's registry, not in docker,
    // and a dead daemon must not pin ports forever. The failure is still
    // reported (non-zero exit) since containers may be holding the ports.
    let released = with_registry(&ctx.registry, |reg| {
        if stopped.is_ok() {
            let mut manual = load_manual(&ctx.registry)?;
            if manual.remove(&ctx.env_id).is_some() {
                save_manual(&ctx.registry, &manual)?;
            }
        }
        Ok(reg.release(&ctx.env_id))
    })?;
    for f in ["compose.json", "ports.env"] {
        let _ = fs::remove_file(out_dir.join(f));
    }
    if released {
        writeln!(out, "released the host ports of branch {}", ctx.branch)?;
    }
    stopped.with_context(|| {
        format!(
            "stopping {project} failed; its host ports were released anyway, \
             but its containers may still be running (check `docker ps`)"
        )
    })?;
    Ok(ExitCode::SUCCESS)
}

/// Drop the worktree database of each Postgres service in the generated
/// compose file `file`, while its containers still run. A failure is a
/// warning, not an error: the database lives in the worktree's own volume
/// and the next `env up` reuses it, while a hard error would make `down`
/// fail forever once the containers are already stopped (or docker is gone).
fn drop_dbs(
    docker: &dyn Compose,
    root: &Path,
    env_id: &str,
    project: &str,
    file: &Path,
    out: &mut dyn Write,
) {
    let targets = fs::read_to_string(file)
        .with_context(|| format!("reading {}", file.display()))
        .and_then(|text| {
            let model: Value = serde_json::from_str(&text)
                .with_context(|| format!("{} is not valid JSON", file.display()))?;
            pg_targets(&model, env_id)
        });
    let targets = match targets {
        Ok(t) => t,
        Err(e) => {
            eprintln!("yonk env: warning: not dropping the worktree database: {e:#}");
            return;
        }
    };
    for (_, plan) in targets {
        let target = ExecTarget {
            dir: root,
            project,
            file,
            service: &plan.service,
        };
        match docker.exec(&target, &pg_env(&plan), &psql_cmd(&plan, &plan.drop_sql)) {
            Ok(_) => {
                let _ = writeln!(out, "dropped database {} ({})", plan.database, plan.service);
            }
            Err(e) => eprintln!(
                "yonk env: warning: could not drop database {} in service {}; \
                 the next `yonk env up` reuses it: {e:#}",
                plan.database, plan.service
            ),
        }
    }
}

fn load_registry(path: &Path) -> Result<PortRegistry> {
    match fs::read(path) {
        Ok(b) if b.iter().all(u8::is_ascii_whitespace) => Ok(PortRegistry::default()),
        Ok(b) => serde_json::from_slice(&b)
            .with_context(|| format!("port registry {} is not valid JSON", path.display())),
        Err(e) if e.kind() == ErrorKind::NotFound => Ok(PortRegistry::default()),
        Err(e) => Err(e).with_context(|| format!("reading {}", path.display())),
    }
}

/// Read-modify-write the registry under a lock file; written only if `f` succeeds.
fn with_registry<R>(path: &Path, f: impl FnOnce(&mut PortRegistry) -> Result<R>) -> Result<R> {
    let dir = path.parent().unwrap_or(Path::new("."));
    fs::create_dir_all(dir).with_context(|| format!("creating {}", dir.display()))?;
    let _lock = lock_registry(path)?;
    let mut reg = load_registry(path)?;
    let before = reg.clone();
    let result = f(&mut reg)?;
    if reg != before {
        save_json(path, serde_json::to_string_pretty(&reg)?)?;
    }
    Ok(result)
}

/// Lock the port registry at `registry` (`env-ports.json`): the shared
/// state-file lock ([`yonk_core::file_lock`]), an OS lock that queues
/// waiters plus a token lock file older yonk binaries also honour.
fn lock_registry(registry: &Path) -> Result<Lock> {
    lock_registry_within(registry, yonk_core::file_lock::LOCK_TIMEOUT)
}

fn lock_registry_within(registry: &Path, timeout: Duration) -> Result<Lock> {
    Lock::acquire_within(registry, timeout).map_err(|e| match e {
        LockError::Timeout(path) => anyhow::anyhow!(
            "timed out waiting for the port registry lock {}",
            path.display()
        ),
        e => anyhow::Error::new(e),
    })
}

use yonk_core::env::lifecycle::{
    self, EnvRecord, EnvState, GitSnapshot, HookEvent, LifecycleError, Runtime, Worktree,
};

#[derive(Subcommand, Debug)]
pub enum Hooks {
    /// Install automatic environment reconciliation.
    Install,
    /// Remove Yonk environment hook blocks.
    Uninstall,
}

fn edit_hooks(dir: &Path, install: bool) -> Result<()> {
    if install {
        fs::create_dir_all(dir)?;
    }
    for (name, event) in [
        ("post-checkout", HookEvent::PostCheckout),
        ("post-merge", HookEvent::PostMerge),
        ("reference-transaction", HookEvent::ReferenceTransaction),
    ] {
        let path = dir.join(name);
        let old = match fs::read_to_string(&path) {
            Ok(s) => s,
            Err(e) if e.kind() == ErrorKind::NotFound => String::new(),
            Err(e) => return Err(e.into()),
        };
        let block = lifecycle::hook_block(event);
        let start = block.lines().next().context("missing start marker")?;
        let end = block.lines().last().context("missing end marker")?;
        let mut inside = false;
        let mut rest = String::new();
        for line in old.split_inclusive('\n') {
            if line.trim_end() == start {
                inside = true;
            } else if inside && line.trim_end() == end {
                inside = false;
            } else if !inside {
                rest.push_str(line);
            }
        }
        if inside {
            eprintln!("yonk env: unterminated block in {}", path.display());
            continue;
        }
        if install {
            fs::write(
                &path,
                lifecycle::install_hook((!old.is_empty()).then_some(&old), event),
            )?;
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                fs::set_permissions(&path, fs::Permissions::from_mode(0o755))?;
            }
        } else if rest != old {
            if rest.trim().is_empty()
                || (rest.trim().starts_with("#!") && rest.trim().lines().count() == 1)
            {
                fs::remove_file(path)?;
            } else {
                fs::write(path, rest)?;
            }
        }
    }
    Ok(())
}

fn parse_worktrees(raw: &[u8]) -> Vec<Worktree> {
    let fields: Vec<_> = raw.split(|&b| b == 0).collect();
    fields
        .split(|f| f.is_empty())
        .skip(1)
        .filter_map(|entry| {
            let (path, fields) = entry.split_first()?;
            let path = path.strip_prefix(b"worktree ")?;
            #[cfg(unix)]
            let path = <std::ffi::OsStr as std::os::unix::ffi::OsStrExt>::from_bytes(path);
            #[cfg(not(unix))]
            let path = String::from_utf8_lossy(path).into_owned();
            let mut w = Worktree {
                path: path.into(),
                tip: String::new(),
                branch: None,
            };
            for f in fields {
                let f = String::from_utf8_lossy(f);
                if f == "bare" || f == "prunable" || f.starts_with("prunable ") {
                    return None;
                }
                if let Some(v) = f.strip_prefix("HEAD ") {
                    w.tip = v.into();
                }
                if let Some(v) = f.strip_prefix("branch refs/heads/") {
                    w.branch = Some(v.into());
                }
            }
            Some(w)
        })
        .collect()
}

fn snapshot(dir: &Path, common: &Path) -> Result<GitSnapshot> {
    let read = |args: &[&str]| git_at(dir, args);
    let mut g = GitSnapshot {
        repo: repo_name(common),
        clone_id: common.display().to_string(),
        postgres: true,
        ..Default::default()
    };
    for line in read(&[
        "for-each-ref",
        "--format=%(refname:strip=2) %(objectname)",
        "refs/heads/",
    ])?
    .lines()
    {
        let (b, t) = line.split_once(' ').context("invalid branch tip")?;
        g.branch_tips.insert(b.into(), t.into());
    }
    let origin = read(&["symbolic-ref", "-q", "refs/remotes/origin/HEAD"]).ok();
    let target = origin
        .as_deref()
        .and_then(|s| s.strip_prefix("refs/remotes/origin/"))
        .into_iter()
        .chain(["main", "master"])
        .find(|b| g.branch_tips.contains_key(*b))
        .context("cannot determine target branch")?;
    g.merged_into_target = read(&[
        "for-each-ref",
        "--merged",
        &format!("refs/heads/{target}"),
        "--format=%(refname:strip=2)",
        "refs/heads/",
    ])?
    .lines()
    .map(String::from)
    .collect();
    g.worktrees = parse_worktrees(&git_bytes_at(
        dir,
        &["worktree", "list", "--porcelain", "-z"],
    )?);
    g.worktrees.retain(|w| w.branch.as_deref() != Some(target));
    Ok(g)
}

fn hook_main(args: &[String], dir: &Path, docker: &dyn Compose) -> ExitCode {
    hook_main_with(args, dir, docker, &registry_path)
}
fn hook_main_with(
    args: &[String],
    dir: &Path,
    docker: &dyn Compose,
    registry_path: &dyn Fn(&Path) -> PathBuf,
) -> ExitCode {
    let run = || -> Result<()> {
        let Some((event, tail)) = args.split_first() else {
            bail!("missing hook event")
        };
        match event.as_str() {
            "post-checkout" => {
                if lifecycle::parse_post_checkout(tail)? == lifecycle::CheckoutEvent::Ignore {
                    return Ok(());
                }
            }
            "post-merge" => {}
            "reference-transaction" => {
                if tail != ["committed"] {
                    return Ok(());
                }
            }
            _ => bail!("unknown hook {event}"),
        }
        let common = dir
            .join(git_at(dir, &["rev-parse", "--git-common-dir"])?)
            .canonicalize()?;
        hook_with(dir, &common, &registry_path(&common), docker)?;
        Ok(())
    };
    if let Err(e) = run() {
        eprintln!("yonk env hook: {e:#}");
    }
    ExitCode::SUCCESS
}

fn owned_orphans(
    names: Vec<String>,
    git: &GitSnapshot,
    state: &EnvState,
    ports: &PortRegistry,
    manual: &Manual,
) -> Vec<String> {
    let owned: std::collections::BTreeSet<_> = git
        .branch_tips
        .keys()
        .chain(state.envs.values().map(|r| &r.branch))
        .map(|b| compose::project_name(&git.repo, b, &git.clone_id))
        .collect();
    let prefix = format!("{}#", git.clone_id);
    let protected: std::collections::BTreeSet<_> = ports
        .envs
        .keys()
        .filter_map(|k| k.strip_prefix(&prefix))
        .map(|b| compose::project_name(&git.repo, b, &git.clone_id))
        .chain(manual.values().cloned())
        .collect();
    names
        .into_iter()
        .filter(|n| owned.contains(n) && !protected.contains(n))
        .collect()
}

// Portless projects have no reservation. Track manual ownership under
// the same lock so hooks can exclude them before any destructive action.
type Manual = std::collections::BTreeMap<String, String>;
fn manual_path(registry: &Path) -> PathBuf {
    registry.with_extension("manual.json")
}
fn load_manual(registry: &Path) -> Result<Manual> {
    match fs::read(manual_path(registry)) {
        Ok(b) if b.iter().all(u8::is_ascii_whitespace) => Ok(Manual::new()),
        Ok(b) => serde_json::from_slice(&b).context("invalid manual environment registry"),
        Err(e) if e.kind() == ErrorKind::NotFound => Ok(Manual::new()),
        Err(e) => Err(e.into()),
    }
}
fn save_manual(registry: &Path, manual: &Manual) -> Result<()> {
    save_json(
        &manual_path(registry),
        serde_json::to_string_pretty(manual)?,
    )
}

fn save_json(path: &Path, text: String) -> Result<()> {
    let tmp = path.with_extension(format!("json.tmp.{}", std::process::id()));
    let res = fs::write(&tmp, text + "\n").and_then(|()| fs::rename(&tmp, path));
    if res.is_err() {
        let _ = fs::remove_file(tmp);
    }
    res.with_context(|| format!("writing {}", path.display()))
}

fn hook_with(
    dir: &Path,
    common: &Path,
    registry: &Path,
    docker: &dyn Compose,
) -> Result<lifecycle::Report> {
    fs::create_dir_all(registry.parent().context("missing registry directory")?)?;
    let _lock = lock_registry(registry)?;
    let root = common.join("yonk");
    fs::create_dir_all(&root)?;
    let path = root.join("env-state.json");
    let _repo_lock = Lock::acquire(&path)?;
    let mut state: EnvState = match fs::read(&path) {
        Ok(b) if b.iter().all(u8::is_ascii_whitespace) => Default::default(),
        Ok(b) => serde_json::from_slice(&b).context("invalid env-state.json")?,
        Err(e) if e.kind() == ErrorKind::NotFound => Default::default(),
        Err(e) => return Err(e.into()),
    };
    let manual = load_manual(registry)?;
    for key in manual.keys() {
        state.envs.remove(key);
        state.pending_cleanup.remove(key);
        state.retired.remove(key);
    }
    let mut ports = load_registry(registry)?;
    let mut git = snapshot(dir, common)?;
    // Never adopt a manually provisioned worktree, even on create failure.
    git.worktrees.retain(|w| {
        w.branch.as_ref().is_some_and(|b| {
            let key = format!("{}#{b}", git.clone_id);
            !manual.contains_key(&key)
                && (state.envs.contains_key(&key) || !ports.envs.contains_key(&key))
        })
    });
    for (key, r) in &state.envs {
        if key != &r.env_key
            || r.project != compose::project_name(&git.repo, &r.branch, &git.clone_id)
            || r.env_key != format!("{}#{}", git.clone_id, r.branch)
        {
            bail!("invalid environment ownership");
        }
    }
    let projects = docker.list_projects();
    let orphans = projects
        .as_ref()
        .map(|names| owned_orphans(names.clone(), &git, &state, &ports, &manual))
        .unwrap_or_default();
    let mut rt = DockerRuntime {
        docker,
        root: root.join("env"),
        projects,
        orphans,
        protected: manual.into_values().collect(),
        prepared: Default::default(),
    };
    // Stage reservations separately because replacement releases the old key.
    let mut staged = ports.clone();
    for action in lifecycle::plan_actions(&state, &git) {
        if let lifecycle::Action::Create(r) = action {
            let plan = rt.prepare(&r, &mut staged);
            rt.prepared.insert(r.env_key, plan);
        }
    }
    let result = lifecycle::reconcile(&mut state, &mut ports, &git, &mut rt);
    for key in state.envs.keys() {
        if rt.prepared.contains_key(key) {
            continue;
        }
        if let Some(v) = staged.envs.remove(key) {
            ports.envs.insert(key.clone(), v);
        }
    }
    let saved = save_json(&path, serde_json::to_string_pretty(&state)?);
    save_json(registry, serde_json::to_string_pretty(&ports)?)?;
    saved?;
    let report = result?;
    for (key, e) in &report.errors {
        eprintln!("yonk env hook: {key}: {e}");
    }
    Ok(report)
}

struct DockerRuntime<'a> {
    docker: &'a dyn Compose,
    root: PathBuf,
    projects: Result<Vec<String>>,
    orphans: Vec<String>,
    protected: std::collections::BTreeSet<String>,
    prepared: std::collections::BTreeMap<String, Result<EnvPlan>>,
}
impl DockerRuntime<'_> {
    fn prepare(&self, r: &EnvRecord, ports: &mut PortRegistry) -> Result<EnvPlan> {
        let files = find_compose_files(&r.worktree, &[])?;
        let model = serde_json::from_str(&self.docker.config(&r.worktree, &r.project, &files)?)?;
        let args = UpArgs::default();
        Ok(compose::plan(
            &model,
            &r.project,
            &r.env_key,
            ports,
            PortRange::new(args.port_base, args.port_span)?,
            host_port_free,
        )?)
    }
    fn start(&mut self, r: &EnvRecord) -> Result<()> {
        let plan = self
            .prepared
            .remove(&r.env_key)
            .context("missing compose plan")??;
        let dir = self.root.join(&r.project);
        fs::create_dir_all(&dir)?;
        let file = dir.join("compose.json");
        fs::write(&file, serde_json::to_string_pretty(&plan.compose)?)?;
        fs::write(dir.join("ports.env"), plan.dotenv())?;
        let targets = pg_targets(&plan.compose, &r.env_key)?;
        self.docker.up(&r.worktree, &r.project, &file)?;
        for (_, pg) in targets {
            let t = ExecTarget {
                dir: &r.worktree,
                project: &r.project,
                file: &file,
                service: &pg.service,
            };
            wait_ready(self.docker, &t, &pg)?;
            ensure_db(self.docker, &t, &pg)?;
        }
        Ok(())
    }
    fn stop(&self, r: &EnvRecord) -> Result<()> {
        if self.protected.contains(&r.project) {
            bail!("refusing to tear down hand-made env");
        }
        let dir = self.root.join(&r.project);
        let file = dir.join("compose.json");
        let exists = file.try_exists()?;
        if exists && !r.env_key.is_empty() {
            drop_dbs(
                self.docker,
                &dir,
                &r.env_key,
                &r.project,
                &file,
                &mut std::io::sink(),
            );
        }
        if exists
            || self
                .projects
                .as_ref()
                .map_or(true, |p| p.contains(&r.project))
        {
            self.docker
                .down_volumes(&r.project, exists.then_some(file.as_path()))?;
        }
        if dir.try_exists()? {
            fs::remove_dir_all(dir)?;
        }
        Ok(())
    }
}
impl Runtime for DockerRuntime<'_> {
    fn create(&mut self, r: &EnvRecord) -> Result<(), LifecycleError> {
        self.start(r)
            .map_err(|e| LifecycleError::Runtime(format!("{e:#}")))
    }
    fn destroy(&mut self, r: &EnvRecord) -> Result<(), LifecycleError> {
        self.stop(r)
            .map_err(|e| LifecycleError::Runtime(format!("{e:#}")))?;
        self.orphans.retain(|n| n != &r.project);
        Ok(())
    }
    fn list_projects(&self) -> Result<Vec<String>, LifecycleError> {
        self.projects
            .as_ref()
            .map(|_| self.orphans.clone())
            .map_err(|e| LifecycleError::Runtime(format!("{e:#}")))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::{Cell, RefCell};
    use std::collections::BTreeSet;
    use std::time::SystemTime;
    fn hook_repo(name: &str) -> TmpDir {
        let d = tmp(name);
        git_at(&d, &["init", "-b", "main", "repo"]).unwrap();
        let repo = d.join("repo");
        for args in [
            ["config", "user.name", "Tester"],
            ["config", "user.email", "tester@example.org"],
        ] {
            git_at(&repo, &args).unwrap();
        }
        fs::write(repo.join("compose.yaml"), "services: {}").unwrap();
        git_at(&repo, &["add", "."]).unwrap();
        git_at(&repo, &["commit", "-m", "base"]).unwrap();
        d
    }

    #[test]
    fn hook_worktree_lifecycle() {
        let d = hook_repo("lifecycle");
        let repo = d.join("repo");
        let common = repo.join(".git").canonicalize().unwrap();
        let reg = d.join("ports");
        let docker = docker();
        let run = || {
            let report = hook_with(&repo, &common, &reg, &docker).unwrap();
            assert!(report.errors.is_empty(), "{report:?}");
            serde_json::from_slice::<EnvState>(
                &fs::read(common.join("yonk/env-state.json")).unwrap(),
            )
            .unwrap()
        };
        git_at(&repo, &["worktree", "add", "-b", "feat", "../wt"]).unwrap();
        let key = format!("{}#feat", common.display());
        assert_eq!(run().envs.len(), 1);
        assert!(run().envs.contains_key(&key));
        assert!(!load_registry(&reg).unwrap().assignments(&key).is_empty());
        assert_eq!(docker.dbs.borrow().len(), 1);
        git_at(&d.join("wt"), &["commit", "--allow-empty", "-m", "feature"]).unwrap();
        assert_eq!(run().envs.len(), 1);
        git_at(&repo, &["merge", "feat"]).unwrap();
        assert!(run().envs.is_empty());
        git_at(&repo, &["worktree", "remove", "../wt"]).unwrap();
        let state = run();
        assert!(state.envs.is_empty() && state.pending_cleanup.is_empty());
        assert!(docker.dbs.borrow().is_empty());
        assert!(load_registry(&reg).unwrap().envs.is_empty());
    }

    #[test]
    fn hook_never_adopts_manual_worktree_env() {
        let d = hook_repo("manual-wt");
        let repo = d.join("repo");
        let common = repo.join(".git").canonicalize().unwrap();
        let reg = d.join("ports");
        let docker = docker();
        git_at(&repo, &["worktree", "add", "-b", "feat", "../wt"]).unwrap();
        let g = snapshot(&repo, &common).unwrap();
        let key = format!("{}#feat", g.clone_id);
        write_registry(&reg, &[(&key, 3101)]);
        let before = load_registry(&reg).unwrap();
        docker
            .projects
            .borrow_mut()
            .push(compose::project_name(&g.repo, "feat", &g.clone_id));
        let check = |when: &str| {
            let report = hook_with(&repo, &common, &reg, &docker).unwrap();
            assert!(report.created.is_empty(), "{when}: {report:?}");
            assert!(report.destroyed.is_empty(), "{when}: {report:?}");
            assert!(docker.calls.borrow().is_empty(), "{when}");
            assert!(docker.seq.borrow().is_empty(), "{when}");
            let state: EnvState =
                serde_json::from_slice(&fs::read(common.join("yonk/env-state.json")).unwrap())
                    .unwrap();
            assert!(!state.envs.contains_key(&key), "{when}");
            assert!(state.pending_cleanup.is_empty(), "{when}");
            assert_eq!(load_registry(&reg).unwrap(), before, "{when}");
        };
        check("after worktree add");
        git_at(&d.join("wt"), &["commit", "--allow-empty", "-m", "feature"]).unwrap();
        git_at(&repo, &["merge", "feat"]).unwrap();
        check("after merge");
    }

    #[test]
    fn hook_spares_portless_manual_env_in_sweep() {
        check_manual_hooks(false, false);
    }
    #[test]
    fn hook_never_adopts_portless_manual_worktree_env() {
        check_manual_hooks(true, false);
    }
    #[test]
    fn manual_env_reupped_over_hook_env_is_disowned() {
        check_manual_hooks(true, true);
    }
    fn check_manual_hooks(linked: bool, takeover: bool) {
        for model in [
            r#"{"services":{"app":{"image":"x"}}}"#,
            r#"{"services":{"app":{"image":"x","network_mode":"host"}}}"#,
        ] {
            let d = hook_repo(&format!("manual-hooks-{linked}-{takeover}"));
            let repo = d.join("repo");
            let common = repo.join(".git").canonicalize().unwrap();
            let registry = d.join("ports");
            let (root, branch) = if linked {
                git_at(&repo, &["worktree", "add", "-b", "feat", "../wt"]).unwrap();
                (d.join("wt"), "feat")
            } else {
                git_at(&repo, &["branch", "side"]).unwrap();
                (repo.clone(), "side")
            };
            let c = Ctx {
                git_dir: git_at(&root, &["rev-parse", "--absolute-git-dir"])
                    .unwrap()
                    .into(),
                root,
                branch: branch.into(),
                clone: common.display().to_string(),
                env_id: format!("{}#{branch}", common.display()),
                repo: repo_name(&common),
                registry,
            };
            let docker = FakeDocker {
                model: model.into(),
                ..docker()
            };
            let run = || hook_with(&repo, &common, &c.registry, &docker).unwrap();
            if takeover {
                assert_eq!(run().created.len(), 1);
            }
            up(&docker, &c, &UpArgs::default()).unwrap();
            assert!(!load_registry(&c.registry)
                .unwrap()
                .envs
                .contains_key(&c.env_id));
            docker.projects.borrow_mut().push(c.project());
            docker.calls.borrow_mut().clear();
            docker.seq.borrow_mut().clear();
            let check = || {
                let report = run();
                assert!(
                    report.errors.is_empty()
                        && report.created.is_empty()
                        && report.destroyed.is_empty(),
                    "{report:?}"
                );
                assert!(docker.calls.borrow().is_empty());
                assert!(docker.seq.borrow().is_empty());
                let state: EnvState =
                    serde_json::from_slice(&fs::read(common.join("yonk/env-state.json")).unwrap())
                        .unwrap();
                assert!(!state.envs.contains_key(&c.env_id));
                assert_eq!(load_manual(&c.registry).unwrap()[&c.env_id], c.project());
            };
            if !takeover {
                check();
            }
            if linked {
                git_at(&c.root, &["commit", "--allow-empty", "-m", "feature"]).unwrap();
                git_at(&repo, &["merge", "feat"]).unwrap();
                check();
                git_at(&repo, &["worktree", "remove", "../wt"]).unwrap();
                check();
            }
        }
    }

    #[test]
    fn hook_protects_manual_projects() {
        let d = hook_repo("manual");
        let repo = d.join("repo");
        let common = repo.join(".git").canonicalize().unwrap();
        let reg = d.join("ports");
        let docker = docker();
        git_at(&repo, &["branch", "orphan"]).unwrap();
        let g = snapshot(&repo, &common).unwrap();
        let main = compose::project_name(&g.repo, "main", &g.clone_id);
        let orphan = compose::project_name(&g.repo, "orphan", &g.clone_id);
        write_registry(&reg, &[(&format!("{}#main", g.clone_id), 3001)]);
        let before = load_registry(&reg).unwrap();
        let names = vec![
            main.clone(),
            orphan.clone(),
            compose::project_name(&g.repo, "main", "other"),
            "unrelated".into(),
        ];
        assert_eq!(
            owned_orphans(names, &g, &Default::default(), &before, &Manual::new()),
            [orphan]
        );
        docker.projects.borrow_mut().push(main);
        assert!(hook_with(&repo, &common, &reg, &docker)
            .unwrap()
            .destroyed
            .is_empty());
        assert!(docker.calls.borrow().is_empty());
        assert_eq!(load_registry(&reg).unwrap(), before);
    }

    #[test]
    fn hook_errors_are_nonfatal() {
        let d = hook_repo("errors");
        let repo = d.join("repo");
        fs::create_dir_all(repo.join(".git/yonk")).unwrap();
        fs::write(repo.join(".git/yonk/env-state.json"), "{").unwrap();
        for args in [
            "bad",
            "post-checkout invalid",
            "reference-transaction prepared",
            "post-merge",
        ] {
            assert_eq!(
                hook_main_with(
                    &args
                        .split_whitespace()
                        .map(String::from)
                        .collect::<Vec<_>>(),
                    &repo,
                    &docker(),
                    &|_| d.join("ports")
                ),
                ExitCode::SUCCESS
            );
        }
        assert_eq!(
            hook_main_with(&["post-merge".into()], &d, &docker(), &|_| d.join("ports")),
            ExitCode::SUCCESS
        );
        fs::remove_file(repo.join(".git/yonk/env-state.json")).unwrap();
        assert_eq!(
            hook_main_with(&["post-merge".into()], &repo, &docker(), &|_| d
                .join("ports")),
            ExitCode::SUCCESS
        );
        assert!(d.join("ports").exists());
        fs::write(manual_path(&d.join("ports")), "{").unwrap();
        assert!(hook_with(&repo, &repo.join(".git"), &d.join("ports"), &docker()).is_err());
    }
    #[cfg(unix)]
    #[test]
    fn worktree_path_bytes() {
        use std::os::unix::ffi::OsStrExt;
        let w = parse_worktrees(b"worktree /main\0\0worktree /w\xff\0\0");
        assert_eq!(w[0].path.as_os_str().as_bytes(), b"/w\xff");
    }

    #[test]
    fn hook_parses_worktrees() {
        let w=parse_worktrees(b"worktree /main\0HEAD 1\0\0worktree /dir with spaces\0HEAD 2\0branch refs/heads/feat\0\0worktree /det\0HEAD 3\0detached\0\0worktree /gone\0HEAD 4\0prunable gone\0\0worktree /bare\0bare\0\0");
        assert_eq!(w.len(), 2);
        assert_eq!(w[0].path, Path::new("/dir with spaces"));
        assert_eq!(w[0].branch.as_deref(), Some("feat"));
        assert!(w[1].branch.is_none());
    }

    #[cfg(unix)]
    #[test]
    fn hook_round_trip_and_failed_binary() {
        use std::os::unix::fs::PermissionsExt;
        let d = hook_repo("install");
        let repo = d.join("repo");
        let hooks = repo.join(".git/hooks");
        let path = hooks.join("post-checkout");
        let user = "#!/bin/sh\necho user\n";
        fs::write(&path, user).unwrap();
        edit_hooks(&hooks, true).unwrap();
        let installed = fs::read(&path).unwrap();
        edit_hooks(&hooks, true).unwrap();
        assert_eq!(fs::read(&path).unwrap(), installed);
        assert_ne!(fs::metadata(&path).unwrap().permissions().mode() & 0o111, 0);
        let bin = d.join("yonk");
        fs::write(&bin, "#!/bin/sh\necho invoked >&2\nexit 1\n").unwrap();
        fs::set_permissions(&bin, fs::Permissions::from_mode(0o755)).unwrap();
        let out = Command::new("git")
            .current_dir(&repo)
            .env(
                "PATH",
                format!("{}:{}", d.display(), std::env::var("PATH").unwrap()),
            )
            .args(["worktree", "add", "-b", "feat", "../wt"])
            .output()
            .unwrap();
        assert!(out.status.success());
        assert!(String::from_utf8_lossy(&out.stderr).contains("invoked"));
        edit_hooks(&hooks, false).unwrap();
        assert_eq!(fs::read_to_string(path).unwrap(), user);
        assert!(!hooks.join("post-merge").exists());
    }

    const WEB_DB: &str = include_str!("../../yonk-core/src/env/fixtures/web_db.json");

    /// Records calls; `config` returns a canned model. `exec` plays a
    /// Postgres server: it answers `pg_isready` and runs the `psql`
    /// statements yonk sends against a set of database names.
    #[derive(Default)]
    struct FakeDocker {
        projects: RefCell<Vec<String>>,
        model: String,
        calls: RefCell<Vec<String>>,
        fail_up: bool,
        fail_down: bool,
        /// `exec` calls: service, `-e` names, then the command.
        execs: RefCell<Vec<Vec<String>>>,
        /// Values of the env vars passed to `exec`.
        exec_env: RefCell<Vec<(String, String)>>,
        /// Databases that exist on the fake server.
        dbs: RefCell<BTreeSet<String>>,
        /// `pg_isready` fails this many more times before it succeeds.
        not_ready: Cell<u32>,
        /// `CREATE DATABASE` fails this many more times.
        fail_create: Cell<u32>,
        /// `CREATE DATABASE` "fails" but a concurrent run created the database.
        create_races: Cell<bool>,
        fail_drop: bool,
        pauses: Cell<u32>,
        /// Every `up`, `down` and `exec` (by its program), in order.
        seq: RefCell<Vec<String>>,
    }

    /// The quoted identifier after `prefix` in `sql`.
    fn ident_after<'a>(sql: &'a str, prefix: &str) -> Option<&'a str> {
        let rest = sql.split_once(prefix)?.1.strip_prefix('"')?;
        Some(rest.split_once('"')?.0)
    }

    impl Compose for FakeDocker {
        fn list_projects(&self) -> Result<Vec<String>> {
            Ok(self.projects.borrow().clone())
        }
        fn down_volumes(&self, project: &str, file: Option<&Path>) -> Result<()> {
            self.down(project, file)
        }
        fn config(&self, dir: &Path, project: &str, files: &[PathBuf]) -> Result<String> {
            let names: Vec<String> = files.iter().map(|f| dir_name(f)).collect();
            self.calls.borrow_mut().push(format!(
                "config {project} {} {}",
                dir_name(dir),
                names.join(",")
            ));
            Ok(self.model.clone())
        }
        fn up(&self, _dir: &Path, project: &str, file: &Path) -> Result<()> {
            self.seq.borrow_mut().push("up".into());
            self.calls
                .borrow_mut()
                .push(format!("up {project} {}", dir_name(file)));
            if self.fail_up {
                bail!("docker daemon not running");
            }
            Ok(())
        }
        fn down(&self, project: &str, file: Option<&Path>) -> Result<()> {
            self.seq.borrow_mut().push("down".into());
            self.calls
                .borrow_mut()
                .push(format!("down {project} {}", file.is_some()));
            if self.fail_down {
                bail!("docker not found: `docker` is not installed or not on PATH");
            }
            Ok(())
        }
        fn exec(
            &self,
            target: &ExecTarget<'_>,
            env: &[(&str, &str)],
            cmd: &[String],
        ) -> Result<String> {
            assert_eq!(dir_name(target.file), "compose.json");
            let mut rec = vec![target.service.to_string()];
            rec.extend(env.iter().map(|(k, _)| format!("-e {k}")));
            rec.extend(cmd.iter().cloned());
            self.execs.borrow_mut().push(rec);
            self.seq
                .borrow_mut()
                .push(cmd.first().cloned().unwrap_or_default());
            self.exec_env
                .borrow_mut()
                .extend(env.iter().map(|(k, v)| (k.to_string(), v.to_string())));
            match cmd.first().map(String::as_str) {
                Some("pg_isready") => {
                    let left = self.not_ready.get();
                    if left > 0 {
                        self.not_ready.set(left - 1);
                        bail!("exit status: 2");
                    }
                    Ok(String::new())
                }
                Some("psql") => {
                    let mut out = String::new();
                    for sql in cmd.iter().skip_while(|a| *a != "-c").skip(1).step_by(2) {
                        if let Some(name) = sql.split_once("datname = '") {
                            let name = name.1.split_once('\'').unwrap().0;
                            if self.dbs.borrow().contains(name) {
                                out.push_str("1\n");
                            }
                        } else if let Some(db) = ident_after(sql, "CREATE DATABASE ") {
                            if self.create_races.replace(false) {
                                self.dbs.borrow_mut().insert(db.to_string());
                                bail!("database {db:?} already exists");
                            }
                            let left = self.fail_create.get();
                            if left > 0 {
                                self.fail_create.set(left - 1);
                                bail!("source database is being accessed by other users");
                            }
                            if !self.dbs.borrow_mut().insert(db.to_string()) {
                                bail!("database {db:?} already exists");
                            }
                        } else if let Some(db) = ident_after(sql, "DROP DATABASE IF EXISTS ") {
                            if self.fail_drop {
                                bail!("service \"db\" is not running");
                            }
                            self.dbs.borrow_mut().remove(db);
                        }
                    }
                    Ok(out)
                }
                _ => bail!("unexpected exec {cmd:?}"),
            }
        }
        fn pause(&self, _d: Duration) {
            self.pauses.set(self.pauses.get() + 1);
        }
    }

    /// A scratch directory, removed when the test ends (pass or fail).
    struct TmpDir(PathBuf);

    impl std::ops::Deref for TmpDir {
        type Target = Path;
        fn deref(&self) -> &Path {
            &self.0
        }
    }

    impl Drop for TmpDir {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    fn tmp(name: &str) -> TmpDir {
        let d = std::env::temp_dir().join(format!("yonk-env-{}-{name}", std::process::id()));
        let _ = fs::remove_dir_all(&d);
        fs::create_dir_all(&d).unwrap();
        TmpDir(d)
    }

    /// A worktree `root/<branch-dir>` sharing `registry`.
    fn ctx(base: &Path, branch: &str, registry: &Path) -> Ctx {
        let root = base.join(branch.replace('/', "-"));
        fs::create_dir_all(&root).unwrap();
        fs::write(root.join("compose.yaml"), "services: {}\n").unwrap();
        Ctx {
            git_dir: root.join(".git"),
            repo: "app".into(),
            clone: "/src/app/.git".into(),
            env_id: format!("/src/app/.git#{branch}"),
            registry: registry.to_path_buf(),
            root,
            branch: branch.into(),
        }
    }

    fn docker() -> FakeDocker {
        FakeDocker {
            model: WEB_DB.into(),
            ..Default::default()
        }
    }

    fn up(d: &FakeDocker, c: &Ctx, args: &UpArgs) -> Result<String> {
        let mut out = Vec::new();
        let _ = up_with(d, c, args, &mut |_| true, &mut out)?;
        Ok(String::from_utf8(out).unwrap())
    }

    fn ports(c: &Ctx) -> Vec<u16> {
        let text = fs::read_to_string(c.out_dir().join("ports.env")).unwrap();
        text.lines()
            .filter(|l| l.starts_with("YONK_PORT_"))
            .map(|l| l.split_once('=').unwrap().1.parse().unwrap())
            .collect()
    }

    #[test]
    fn up_writes_compose_and_starts_it() {
        let base = tmp("up");
        let reg = base.join("state/env-ports.json");
        let c = ctx(&base, "feat/a", &reg);
        let d = docker();
        let text = up(&d, &c, &UpArgs::default()).unwrap();
        let project = c.project();
        assert!(text.contains(&project), "{text}");
        assert!(text.contains("-> localhost:"), "{text}");
        let calls = d.calls.borrow().clone();
        assert_eq!(
            calls,
            [
                format!("config {project} feat-a compose.yaml"),
                format!("up {project} compose.json")
            ]
        );
        let written: Value =
            serde_json::from_str(&fs::read_to_string(c.out_dir().join("compose.json")).unwrap())
                .unwrap();
        assert_eq!(written["name"], json!(project));
        assert_eq!(ports(&c).len(), 6);
        assert!(reg.is_file());
        assert!(!reg.with_extension("json.lock").exists(), "lock released");
    }

    #[test]
    fn json_reports_services_and_urls() {
        let base = tmp("json");
        let reg = base.join("env-ports.json");
        let c = ctx(&base, "feat/json", &reg);
        let d = docker();
        let args = UpArgs {
            json: true,
            dry_run: true,
            ..Default::default()
        };
        let text = up(&d, &c, &args).unwrap();
        let doc: Value = serde_json::from_str(text.trim()).unwrap();
        assert_eq!(doc["schema"], json!("yonk/env-up"));
        assert_eq!(doc["project"], json!(c.project()));
        let ports = doc["ports"].as_array().unwrap();
        assert!(!ports.is_empty());
        for p in ports {
            let published = p["published"].as_u64().unwrap();
            if p["protocol"] == "tcp" {
                assert_eq!(p["url"], json!(format!("http://localhost:{published}")));
            } else {
                assert!(p["url"].is_null(), "{p}");
            }
        }
        let services = doc["services"].as_array().unwrap();
        let names: Vec<&str> = services
            .iter()
            .map(|s| s["name"].as_str().unwrap())
            .collect();
        let mut uniq = names.clone();
        uniq.dedup();
        assert_eq!(names, uniq, "each service listed once");
        for p in ports {
            let svc = services.iter().find(|s| s["name"] == p["service"]).unwrap();
            if let Some(u) = p["url"].as_str() {
                assert!(svc["urls"].as_array().unwrap().contains(&json!(u)));
            }
        }
    }

    #[test]
    fn missing_docker_binary_is_a_clear_error() {
        let base = tmp("nodocker");
        let cli = DockerCli {
            quiet: false,
            bin: base.join("no-such-docker").into_os_string(),
        };
        let files = [base.join("compose.yaml")];
        for err in [
            cli.config(&base, "p", &files).unwrap_err(),
            cli.up(&base, "p", &files[0]).unwrap_err(),
            cli.down("p", None).unwrap_err(),
        ] {
            let msg = format!("{err:#}");
            assert!(msg.contains("docker not found"), "{msg}");
            assert!(msg.contains("YONK_DOCKER"), "{msg}");
        }
    }

    #[test]
    fn worktrees_get_stable_distinct_ports() {
        let base = tmp("stable");
        let reg = base.join("env-ports.json");
        let d = docker();
        let a = ctx(&base, "a", &reg);
        let b = ctx(&base, "b", &reg);
        up(&d, &a, &UpArgs::default()).unwrap();
        up(&d, &b, &UpArgs::default()).unwrap();
        let (pa, pb) = (ports(&a), ports(&b));
        let all: BTreeSet<u16> = pa.iter().chain(&pb).copied().collect();
        assert_eq!(all.len(), pa.len() + pb.len(), "{pa:?} vs {pb:?}");
        up(&d, &a, &UpArgs::default()).unwrap();
        assert_eq!(ports(&a), pa, "re-running up keeps the branch's ports");
    }

    #[test]
    fn same_named_clones_get_their_own_project_and_ports() {
        // Two separate clones, both named `app`, on the same branch and
        // sharing the per-user port registry.
        let base = tmp("clones");
        let reg = base.join("env-ports.json");
        let d = docker();
        let mut a = ctx(&base.join("one"), "main", &reg);
        a.clone = "/home/u/one/app/.git".into();
        a.env_id = format!("{}#main", a.clone);
        let mut b = ctx(&base.join("two"), "main", &reg);
        b.clone = "/home/u/two/app/.git".into();
        b.env_id = format!("{}#main", b.clone);
        assert_ne!(a.project(), b.project());
        up(&d, &a, &UpArgs::default()).unwrap();
        up(&d, &b, &UpArgs::default()).unwrap();
        let ups: Vec<String> = d
            .calls
            .borrow()
            .iter()
            .filter(|c| c.starts_with("up "))
            .cloned()
            .collect();
        assert_eq!(ups.len(), 2, "{ups:?}");
        assert_ne!(ups[0], ups[1], "each clone starts its own project");
        let (pa, pb) = (ports(&a), ports(&b));
        let all: BTreeSet<u16> = pa.iter().chain(&pb).copied().collect();
        assert_eq!(all.len(), pa.len() + pb.len(), "{pa:?} vs {pb:?}");
        // Worktrees of one clone still agree on the name for a branch.
        let mut a2 = ctx(&base.join("one-wt"), "main", &reg);
        a2.clone = a.clone.clone();
        assert_eq!(a.project(), a2.project());
    }

    #[test]
    fn dry_run_reserves_nothing_and_starts_nothing() {
        let base = tmp("dry");
        let reg = base.join("env-ports.json");
        let c = ctx(&base, "main", &reg);
        let d = docker();
        let args = UpArgs {
            dry_run: true,
            json: true,
            ..Default::default()
        };
        let text = up(&d, &c, &args).unwrap();
        let doc: Value = serde_json::from_str(&text).unwrap();
        assert_eq!(doc["dry_run"], json!(true));
        assert_eq!(doc["ports"].as_array().unwrap().len(), 6);
        assert!(!reg.exists());
        assert!(!manual_path(&reg).exists());
        assert!(!c.out_dir().exists());
        assert_eq!(d.calls.borrow().len(), 1, "only config ran");
    }

    #[test]
    fn down_release_clears_manual_marker_and_frees_ports() {
        let base = tmp("down");
        let reg = base.join("env-ports.json");
        let c = ctx(&base, "main", &reg);
        let d = docker();
        up(&d, &c, &UpArgs::default()).unwrap();
        let mut out = Vec::new();
        let _ = down_with(&d, &c, &DownArgs::default(), &mut out).unwrap();
        assert!(
            !load_registry(&reg).unwrap().envs.is_empty(),
            "plain down keeps ports"
        );
        let args = DownArgs {
            release: true,
            ..Default::default()
        };
        let _ = down_with(&d, &c, &args, &mut out).unwrap();
        assert!(load_registry(&reg).unwrap().envs.is_empty());
        assert!(!c.out_dir().join("compose.json").exists());
        assert!(load_manual(&reg).unwrap().is_empty());
        // Once released, down still works by project name alone.
        let _ = down_with(&d, &c, &DownArgs::default(), &mut out).unwrap();
        let calls = d.calls.borrow();
        assert_eq!(calls[2], format!("down {} true", c.project()));
        assert_eq!(calls[3], format!("down {} true", c.project()));
        assert_eq!(calls[4], format!("down {} false", c.project()));
    }

    #[test]
    fn down_release_frees_ports_when_docker_down_fails() {
        let base = tmp("down-fail");
        let reg = base.join("env-ports.json");
        let c = ctx(&base, "main", &reg);
        up(&docker(), &c, &UpArgs::default()).unwrap();
        assert!(c.out_dir().join("compose.json").exists());
        let broken = FakeDocker {
            fail_down: true,
            ..docker()
        };
        // Plain down: the failure is an error and the ports stay reserved.
        let mut out = Vec::new();
        assert!(down_with(&broken, &c, &DownArgs::default(), &mut out).is_err());
        assert_eq!(load_registry(&reg).unwrap().assignments(&c.env_id).len(), 6);
        assert!(c.out_dir().join("compose.json").exists());
        // `--release`: ports and generated files are freed anyway, but the
        // command still fails so the caller knows containers may be running.
        let args = DownArgs {
            release: true,
            ..Default::default()
        };
        let err = down_with(&broken, &c, &args, &mut out).unwrap_err();
        assert_eq!(load_manual(&reg).unwrap()[&c.env_id], c.project());
        let msg = format!("{err:#}");
        assert!(msg.contains("released anyway"), "{msg}");
        assert!(msg.contains("docker not found"), "{msg}");
        assert!(load_registry(&reg).unwrap().envs.is_empty());
        assert!(!c.out_dir().join("compose.json").exists());
        assert!(!c.out_dir().join("ports.env").exists());
        let text = String::from_utf8(out).unwrap();
        assert!(
            text.contains("released the host ports of branch main"),
            "{text}"
        );
        assert!(!text.contains("stopped"), "{text}");
        assert_eq!(broken.calls.borrow().len(), 2, "down tried each time");
    }

    #[test]
    fn down_release_frees_ports_when_docker_is_missing() {
        let base = tmp("down-nodocker");
        let reg = base.join("env-ports.json");
        let c = ctx(&base, "main", &reg);
        up(&docker(), &c, &UpArgs::default()).unwrap();
        let missing = DockerCli {
            quiet: false,
            bin: base.join("no-such-docker").into_os_string(),
        };
        let args = DownArgs {
            release: true,
            ..Default::default()
        };
        let mut out = Vec::new();
        let err = down_with(&missing, &c, &args, &mut out).unwrap_err();
        assert!(format!("{err:#}").contains("docker not found"), "{err:#}");
        assert!(load_registry(&reg).unwrap().envs.is_empty());
        assert!(!c.out_dir().join("compose.json").exists());
    }

    #[test]
    fn docker_failure_is_an_error_but_ports_stay_reserved() {
        let base = tmp("fail");
        let reg = base.join("env-ports.json");
        let c = ctx(&base, "main", &reg);
        let d = FakeDocker {
            fail_up: true,
            ..docker()
        };
        assert!(up(&d, &c, &UpArgs::default()).is_err());
        assert_eq!(load_registry(&reg).unwrap().assignments(&c.env_id).len(), 6);
    }

    #[test]
    fn bad_inputs_are_errors() {
        let base = tmp("bad");
        let reg = base.join("env-ports.json");
        let c = ctx(&base, "main", &reg);
        let bad_json = FakeDocker {
            model: "not json".into(),
            ..Default::default()
        };
        assert!(up(&bad_json, &c, &UpArgs::default()).is_err());
        let bad_range = UpArgs {
            port_base: 65000,
            port_span: 1000,
            ..Default::default()
        };
        assert!(up(&docker(), &c, &bad_range).is_err());
        fs::write(&reg, "{corrupt").unwrap();
        assert!(up(&docker(), &c, &UpArgs::default()).is_err());
        assert_eq!(
            fs::read_to_string(&reg).unwrap(),
            "{corrupt",
            "left as found"
        );
        fs::remove_file(c.root.join("compose.yaml")).unwrap();
        let err = up(&docker(), &c, &UpArgs::default()).unwrap_err();
        assert!(err.to_string().contains("no compose file"), "{err}");
    }

    #[test]
    fn compose_file_discovery() {
        let base = tmp("find");
        assert!(find_compose_files(&base, &[]).is_err());
        fs::write(base.join("docker-compose.yml"), "").unwrap();
        assert_eq!(
            find_compose_files(&base, &[]).unwrap(),
            [base.join("docker-compose.yml")]
        );
        fs::write(base.join("compose.yaml"), "").unwrap();
        assert_eq!(
            find_compose_files(&base, &[]).unwrap(),
            [base.join("compose.yaml")]
        );
        let given = [PathBuf::from("a.yml"), PathBuf::from("/abs/b.yml")];
        assert_eq!(
            find_compose_files(&base, &given).unwrap(),
            [base.join("a.yml"), PathBuf::from("/abs/b.yml")]
        );
    }

    #[test]
    fn docker_command_lines() {
        let s = |v: Vec<OsString>| {
            v.iter()
                .map(|a| a.to_string_lossy().into_owned())
                .collect::<Vec<_>>()
                .join(" ")
        };
        let files = [
            PathBuf::from("/w/compose.yaml"),
            PathBuf::from("/w/dev.yaml"),
        ];
        assert_eq!(
            s(config_args(Path::new("/w"), "p", &files)),
            "compose -p p --project-directory /w -f /w/compose.yaml -f /w/dev.yaml config --format json"
        );
        assert_eq!(
            s(up_args(Path::new("/w"), "p", Path::new("/g/compose.json"))),
            "compose -p p --project-directory /w -f /g/compose.json up -d --remove-orphans"
        );
        assert_eq!(
            s(down_args("p", None)),
            "compose -p p down --remove-orphans"
        );
        assert_eq!(
            s(down_args("p", Some(Path::new("/g/c.json")))),
            "compose -p p -f /g/c.json down --remove-orphans"
        );
    }

    #[test]
    fn registry_location() {
        let common = Path::new("/src/app/.git");
        let p = |e: Option<&str>, x: Option<&str>, h: Option<&str>| {
            registry_path_from(
                e.map(PathBuf::from),
                x.map(PathBuf::from),
                h.map(PathBuf::from),
                common,
            )
        };
        assert_eq!(
            p(Some("/r.json"), Some("/x"), Some("/h")),
            PathBuf::from("/r.json")
        );
        assert_eq!(
            p(None, Some("/x"), Some("/h")),
            PathBuf::from("/x/yonk/env-ports.json")
        );
        assert_eq!(
            p(None, None, Some("/h")),
            PathBuf::from("/h/.local/state/yonk/env-ports.json")
        );
        assert_eq!(
            p(None, None, None),
            PathBuf::from("/src/app/.git/yonk/env-ports.json")
        );
        assert_eq!(repo_name(common), "app");
        assert_eq!(repo_name(Path::new("/srv/app.git")), "app");
    }

    // ---- worktree Postgres database (bead yonk-a80.3.2) ----

    /// The `-c` statements of every `psql` exec, flattened.
    fn statements(d: &FakeDocker) -> Vec<String> {
        d.execs
            .borrow()
            .iter()
            .flat_map(|e| {
                e.iter()
                    .skip_while(|a| *a != "-c")
                    .skip(1)
                    .step_by(2)
                    .cloned()
                    .collect::<Vec<_>>()
            })
            .collect()
    }

    fn up_json(d: &FakeDocker, c: &Ctx, args: UpArgs) -> Value {
        let args = UpArgs { json: true, ..args };
        let text = up(d, c, &args).unwrap();
        assert_eq!(text.lines().count(), 1, "one JSON document: {text}");
        serde_json::from_str(&text).unwrap()
    }

    /// The host port the plan gave the `db` service's 5432.
    fn db_port(doc: &Value) -> u64 {
        doc["ports"]
            .as_array()
            .unwrap()
            .iter()
            .find(|p| p["service"] == "db" && p["target"] == 5432)
            .unwrap()["published"]
            .as_u64()
            .unwrap()
    }

    #[test]
    fn up_waits_for_postgres_then_clones_the_template() {
        let base = tmp("pg-up");
        let reg = base.join("env-ports.json");
        let c = ctx(&base, "feat/db", &reg);
        let d = docker();
        d.not_ready.set(2);
        let text = up(&d, &c, &UpArgs::default()).unwrap();
        let db = postgres::database_name(&c.env_id);
        assert!(d.dbs.borrow().contains(&db));
        // Services first, then readiness probes, then the existence check
        // and the clone.
        assert_eq!(
            *d.seq.borrow(),
            [
                "up",
                "pg_isready",
                "pg_isready",
                "pg_isready",
                "psql",
                "psql"
            ]
        );
        assert_eq!(d.pauses.get(), 2, "waited between probes only");
        let probe = &d.execs.borrow()[0];
        assert_eq!(probe[0], "db");
        assert!(
            probe.windows(2).any(|w| w == ["-h", PG_PROBE_HOST]),
            "TCP probe: {probe:?}"
        );
        let sql = statements(&d);
        assert!(sql[0].contains("datname = "), "{sql:?}");
        assert!(sql[1].contains("pg_terminate_backend"), "{sql:?}");
        assert_eq!(
            sql[2],
            format!("CREATE DATABASE \"{db}\" TEMPLATE \"postgres\";")
        );
        // The template is `postgres`, so psql connects to template1.
        assert!(d.execs.borrow()[4]
            .windows(2)
            .any(|w| w == ["-d", "template1"]));
        assert!(
            text.contains(&format!("database {db} (cloned from postgres)")),
            "{text}"
        );
        let url_line = text.lines().last().unwrap();
        assert!(
            url_line.starts_with("DATABASE_URL=postgres://postgres@localhost:")
                && url_line.ends_with(&format!("/{db}")),
            "{text}"
        );
    }

    #[test]
    fn up_json_reports_the_database_url() {
        let base = tmp("pg-json");
        let reg = base.join("env-ports.json");
        let c = ctx(&base, "feat/json-db", &reg);
        let d = docker();
        let doc = up_json(&d, &c, UpArgs::default());
        let db = postgres::database_name(&c.env_id);
        let url = format!("postgres://postgres@localhost:{}/{db}", db_port(&doc));
        assert_eq!(doc["database_url"], json!(url));
        assert_eq!(
            doc["databases"],
            json!([{
                "service": "db",
                "database": db,
                "template": "postgres",
                "status": "created",
                "url": url,
            }])
        );
        // Again: the database is kept, not cloned twice.
        let again = up_json(&d, &c, UpArgs::default());
        assert_eq!(again["databases"][0]["status"], json!("exists"));
        assert_eq!(again["database_url"], doc["database_url"]);
        let creates = statements(&d)
            .iter()
            .filter(|s| s.starts_with("CREATE DATABASE"))
            .count();
        assert_eq!(creates, 1);
    }

    #[test]
    fn two_worktrees_get_two_databases() {
        let base = tmp("pg-two");
        let reg = base.join("env-ports.json");
        let (a, b) = (ctx(&base, "a", &reg), ctx(&base, "b", &reg));
        let (da, db) = (docker(), docker());
        let ja = up_json(&da, &a, UpArgs::default());
        let jb = up_json(&db, &b, UpArgs::default());
        let (na, nb) = (
            postgres::database_name(&a.env_id),
            postgres::database_name(&b.env_id),
        );
        assert_ne!(na, nb);
        assert_eq!(*da.dbs.borrow(), BTreeSet::from([na]));
        assert_eq!(*db.dbs.borrow(), BTreeSet::from([nb]));
        assert_ne!(ja["database_url"], jb["database_url"]);
        assert_ne!(db_port(&ja), db_port(&jb));
    }

    #[test]
    fn dry_run_plans_the_database_without_touching_it() {
        let base = tmp("pg-dry");
        let reg = base.join("env-ports.json");
        let c = ctx(&base, "main", &reg);
        let d = docker();
        let doc = up_json(
            &d,
            &c,
            UpArgs {
                dry_run: true,
                ..Default::default()
            },
        );
        assert_eq!(doc["databases"][0]["status"], json!("planned"));
        assert!(doc["database_url"]
            .as_str()
            .unwrap()
            .starts_with("postgres://"));
        assert!(d.execs.borrow().is_empty());
        let text = up(
            &d,
            &c,
            &UpArgs {
                dry_run: true,
                ..Default::default()
            },
        )
        .unwrap();
        assert!(text.contains("(would clone postgres)"), "{text}");
        assert!(d.execs.borrow().is_empty());
    }

    #[test]
    fn readiness_is_bounded() {
        let base = tmp("pg-wait");
        let reg = base.join("env-ports.json");
        let c = ctx(&base, "main", &reg);
        let d = docker();
        d.not_ready.set(PG_READY_ATTEMPTS);
        let err = up(&d, &c, &UpArgs::default()).unwrap_err();
        let msg = format!("{err:#}");
        assert!(msg.contains("not ready after 60 tries"), "{msg}");
        assert!(msg.contains("--no-db"), "{msg}");
        assert_eq!(d.execs.borrow().len(), PG_READY_ATTEMPTS as usize);
        assert_eq!(d.pauses.get(), PG_READY_ATTEMPTS - 1);
        assert!(d.dbs.borrow().is_empty(), "no clone of an unready server");
        // The services were started and the ports stay reserved.
        assert_eq!(d.seq.borrow()[0], "up");
        assert_eq!(load_registry(&reg).unwrap().assignments(&c.env_id).len(), 6);
    }

    #[test]
    fn a_failed_clone_is_retried_once() {
        let base = tmp("pg-retry");
        let reg = base.join("env-ports.json");
        let c = ctx(&base, "main", &reg);
        let db = postgres::database_name(&c.env_id);

        let once = docker();
        once.fail_create.set(1);
        let doc = up_json(&once, &c, UpArgs::default());
        assert_eq!(doc["databases"][0]["status"], json!("created"));
        assert!(once.dbs.borrow().contains(&db));

        let twice = docker();
        twice.fail_create.set(2);
        let err = up(&twice, &c, &UpArgs::default()).unwrap_err();
        let msg = format!("{err:#}");
        assert!(msg.contains(&format!("creating database {db}")), "{msg}");
        assert!(msg.contains("first try"), "{msg}");
        assert!(twice.dbs.borrow().is_empty());

        // A concurrent `env up` created it meanwhile: no second CREATE.
        let raced = docker();
        raced.create_races.set(true);
        let doc = up_json(&raced, &c, UpArgs::default());
        assert_eq!(doc["databases"][0]["status"], json!("exists"));
        let creates = statements(&raced)
            .iter()
            .filter(|s| s.starts_with("CREATE"))
            .count();
        assert_eq!(creates, 1);
    }

    #[test]
    fn down_drops_the_database_before_stopping() {
        let base = tmp("pg-down");
        let reg = base.join("env-ports.json");
        let c = ctx(&base, "main", &reg);
        let d = docker();
        up(&d, &c, &UpArgs::default()).unwrap();
        let db = postgres::database_name(&c.env_id);
        assert!(d.dbs.borrow().contains(&db));
        d.seq.borrow_mut().clear();
        let mut out = Vec::new();
        let _ = down_with(&d, &c, &DownArgs::default(), &mut out).unwrap();
        assert!(d.dbs.borrow().is_empty());
        assert_eq!(*d.seq.borrow(), ["psql", "down"]);
        assert_eq!(
            statements(&d).last().unwrap(),
            &format!("DROP DATABASE IF EXISTS \"{db}\" WITH (FORCE);")
        );
        let text = String::from_utf8(out).unwrap();
        assert!(text.contains(&format!("dropped database {db}")), "{text}");
    }

    #[test]
    fn a_failed_drop_does_not_block_down() {
        let base = tmp("pg-down-fail");
        let reg = base.join("env-ports.json");
        let c = ctx(&base, "main", &reg);
        up(&docker(), &c, &UpArgs::default()).unwrap();
        let d = FakeDocker {
            fail_drop: true,
            ..docker()
        };
        let mut out = Vec::new();
        let _ = down_with(&d, &c, &DownArgs::default(), &mut out).unwrap();
        assert_eq!(*d.seq.borrow(), ["psql", "down"]);
        // `--release` with docker gone: the drop fails, the ports are freed.
        let missing = DockerCli {
            quiet: false,
            bin: base.join("no-such-docker").into_os_string(),
        };
        up(&docker(), &c, &UpArgs::default()).unwrap();
        let args = DownArgs {
            release: true,
            ..Default::default()
        };
        let err = down_with(&missing, &c, &args, &mut out).unwrap_err();
        assert!(format!("{err:#}").contains("docker not found"), "{err:#}");
        assert!(load_registry(&reg).unwrap().envs.is_empty());
    }

    #[test]
    fn down_without_a_generated_file_has_no_database_to_drop() {
        let base = tmp("pg-down-none");
        let reg = base.join("env-ports.json");
        let c = ctx(&base, "main", &reg);
        let d = docker();
        let mut out = Vec::new();
        let _ = down_with(&d, &c, &DownArgs::default(), &mut out).unwrap();
        assert_eq!(*d.seq.borrow(), ["down"]);
    }

    #[test]
    fn no_db_skips_create_and_drop() {
        let base = tmp("pg-nodb");
        let reg = base.join("env-ports.json");
        let c = ctx(&base, "main", &reg);
        let d = docker();
        let doc = up_json(
            &d,
            &c,
            UpArgs {
                no_db: true,
                ..Default::default()
            },
        );
        assert_eq!(doc["databases"], json!([]));
        assert!(doc["database_url"].is_null());
        let args = DownArgs {
            no_db: true,
            ..Default::default()
        };
        let _ = down_with(&d, &c, &args, &mut Vec::new()).unwrap();
        assert!(d.execs.borrow().is_empty());
        assert_eq!(*d.seq.borrow(), ["up", "down"]);
    }

    #[test]
    fn services_without_postgres_need_no_database() {
        let base = tmp("pg-none");
        let reg = base.join("env-ports.json");
        let c = ctx(&base, "main", &reg);
        let d = FakeDocker {
            model:
                r#"{"services":{"web":{"image":"nginx","ports":[{"target":80,"protocol":"tcp"}]}}}"#
                    .into(),
            ..Default::default()
        };
        let text = up(&d, &c, &UpArgs::default()).unwrap();
        assert!(!text.contains("DATABASE_URL"), "{text}");
        let _ = down_with(&d, &c, &DownArgs::default(), &mut Vec::new()).unwrap();
        assert!(d.execs.borrow().is_empty());
    }

    #[test]
    fn password_reaches_postgres_by_env_not_argv() {
        let base = tmp("pg-pass");
        let reg = base.join("env-ports.json");
        let c = ctx(&base, "main", &reg);
        // Built at runtime so the source holds no credential-shaped literal.
        let pass = ["not-a-secret", "placeholder"].join(" ");
        // The Postgres port is not published: still cloned, but no URL.
        let model = json!({"services": {"pg": {
            "image": "postgres:16-alpine",
            "environment": {"POSTGRES_DB": "app", "POSTGRES_USER": "dev", "POSTGRES_PASSWORD": pass},
        }}});
        let d = FakeDocker {
            model: model.to_string(),
            ..Default::default()
        };
        let doc = up_json(&d, &c, UpArgs::default());
        assert_eq!(doc["databases"][0]["template"], json!("app"));
        assert_eq!(doc["databases"][0]["status"], json!("created"));
        assert!(doc["databases"][0]["url"].is_null());
        assert!(doc["database_url"].is_null());
        for e in d.execs.borrow().iter() {
            assert_eq!(e[0], "pg");
            assert_eq!(e[1], "-e PGPASSWORD");
            assert!(!e.iter().any(|a| a.contains(&pass)), "{e:?}");
            assert!(e.windows(2).any(|w| w == ["-U", "dev"]), "{e:?}");
            assert!(e.windows(2).any(|w| w == ["-d", "postgres"]), "{e:?}");
        }
        assert!(d
            .exec_env
            .borrow()
            .iter()
            .all(|(k, v)| k == "PGPASSWORD" && *v == pass));
        assert!(statements(&d)
            .iter()
            .any(|s| s.ends_with("TEMPLATE \"app\";")));
    }

    #[test]
    fn exec_command_line() {
        let s = |v: Vec<OsString>| {
            v.iter()
                .map(|a| a.to_string_lossy().into_owned())
                .collect::<Vec<_>>()
                .join(" ")
        };
        let t = ExecTarget {
            dir: Path::new("/w"),
            project: "p",
            file: Path::new("/g/compose.json"),
            service: "db",
        };
        let cmd = ["pg_isready".to_string(), "-q".to_string()];
        assert_eq!(
            s(exec_args(&t, &["PGPASSWORD"], &cmd)),
            "compose -p p --project-directory /w -f /g/compose.json exec -T -e PGPASSWORD db pg_isready -q"
        );
        assert_eq!(
            s(exec_args(&t, &[], &cmd)),
            "compose -p p --project-directory /w -f /g/compose.json exec -T db pg_isready -q"
        );
    }

    #[test]
    fn no_db_flag_parses() {
        use clap::Parser;
        #[derive(Parser)]
        struct Cli {
            #[command(subcommand)]
            cmd: EnvCmd,
        }
        let parse = |a: &[&str]| Cli::try_parse_from([&["env"], a].concat());
        let Ok(Cli { cmd: EnvCmd::Up(a) }) = parse(&["up"]) else {
            panic!("up did not parse");
        };
        assert!(!a.no_db);
        let Ok(Cli { cmd: EnvCmd::Up(a) }) = parse(&["up", "--no-db", "--json"]) else {
            panic!("up --no-db did not parse");
        };
        assert!(a.no_db && a.json);
        let Ok(Cli {
            cmd: EnvCmd::Down(a),
        }) = parse(&["down", "--no-db", "--release"])
        else {
            panic!("down --no-db did not parse");
        };
        assert!(a.no_db && a.release);
        assert!(parse(&["router", "--no-db"]).is_err());
        assert!(parse(&["up", "--no-db=maybe"]).is_err());
    }

    // ---- yonk env router (bead yonk-63an) ----

    const REPO: &str = "/src/app/.git";

    fn web(published: u16) -> Vec<compose::Assignment> {
        vec![compose::Assignment {
            service: "web".into(),
            target: 3000,
            protocol: "tcp".into(),
            published,
        }]
    }

    fn write_registry(path: &Path, envs: &[(&str, u16)]) {
        let mut reg = PortRegistry::default();
        for (id, port) in envs {
            reg.envs.insert((*id).to_string(), web(*port));
        }
        let tmp = path.with_extension("tmp");
        fs::write(&tmp, serde_json::to_string(&reg).unwrap()).unwrap();
        fs::rename(&tmp, path).unwrap();
    }

    /// An HTTP backend that answers every request with `name`.
    fn backend(name: &'static str) -> SocketAddr {
        let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = l.local_addr().unwrap();
        std::thread::spawn(move || {
            for mut s in l.incoming().flatten() {
                // Closing with unread request bytes can reset the connection.
                if s.set_read_timeout(Some(Duration::from_secs(5))).is_err() {
                    continue;
                }
                let mut buf = [0u8; 64 * 1024];
                let mut used: usize = 0;
                while used < buf.len() {
                    let start = used.saturating_sub(3);
                    match std::io::Read::read(&mut s, &mut buf[used..]) {
                        Ok(0) | Err(_) => break,
                        Ok(n) => used += n,
                    }
                    if buf[start..used].windows(4).any(|w| w == b"\r\n\r\n") {
                        break;
                    }
                }
                let _ = write!(
                    s,
                    "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{name}",
                    name.len()
                );
            }
        });
        addr
    }

    /// `GET /` through the router with `Host: host`: (status, body);
    /// status 0 if no HTTP status was received.
    fn get(router: SocketAddr, host: &str) -> (u16, String) {
        let Ok(mut s) = std::net::TcpStream::connect(router) else {
            return (0, String::new());
        };
        let mut resp = String::new();
        if s.set_read_timeout(Some(Duration::from_secs(5))).is_err()
            || write!(s, "GET / HTTP/1.1\r\nHost: {host}\r\n\r\n").is_err()
            || std::io::Read::read_to_string(&mut s, &mut resp).is_err()
        {
            return (0, String::new());
        }
        let code = resp
            .split(' ')
            .nth(1)
            .and_then(|c| c.parse().ok())
            .unwrap_or(0);
        let body = resp.split_once("\r\n\r\n").map_or("", |(_, b)| b);
        (code, body.to_string())
    }

    /// Retry until the expected route is visible or the deadline expires.
    fn wait_for(router: SocketAddr, host: &str, want: (u16, &str)) {
        let start = Instant::now();
        loop {
            let (code, body) = get(router, host);
            if code == want.0 && body == want.1 {
                return;
            }
            assert!(
                start.elapsed() < Duration::from_secs(30),
                "{host}: got {code} {body:?}, want {want:?}"
            );
            std::thread::sleep(Duration::from_millis(100));
        }
    }

    #[test]
    fn default_router_port_avoids_airplay() {
        // macOS AirPlay Receiver listens on 5000 and 7000.
        assert_ne!(router::DEFAULT_ROUTER_PORT, 7000);
        assert_ne!(router::DEFAULT_ROUTER_PORT, 5000);
        assert_eq!(RouterArgs::default().port, router::DEFAULT_ROUTER_PORT);
        assert!(RouterArgs::default().bind.is_loopback());
    }

    #[test]
    fn router_cli_parses() {
        use clap::Parser;
        #[derive(Parser)]
        struct Cli {
            #[command(subcommand)]
            cmd: EnvCmd,
        }
        let parse = |a: &[&str]| Cli::try_parse_from([&["env"], a].concat());
        let Ok(Cli {
            cmd: EnvCmd::Router(a),
        }) = parse(&["router"])
        else {
            panic!("router did not parse");
        };
        assert_eq!(a.port, router::DEFAULT_ROUTER_PORT);
        assert!(!a.list);
        let Ok(Cli {
            cmd: EnvCmd::Router(a),
        }) = parse(&[
            "router",
            "--port",
            "8100",
            "--bind",
            "0.0.0.0",
            "--service",
            "api",
            "--list",
            "--json",
        ])
        else {
            panic!("router flags did not parse");
        };
        assert_eq!(a.port, 8100);
        assert!(a.bind.is_unspecified());
        assert_eq!(a.service.as_deref(), Some("api"));
        assert!(a.list && a.json);
        // --json only makes sense with --list.
        assert!(parse(&["router", "--json"]).is_err());
    }

    #[test]
    fn router_lists_this_repos_routes() {
        let dir = tmp("router-list");
        let reg = dir.join("ports.json");
        write_registry(
            &reg,
            &[
                (&format!("{REPO}#feat/login"), 20001),
                (&format!("{REPO}#main"), 20002),
                ("/src/other/.git#feat/login", 20003),
            ],
        );
        let table = router_table(&reg, REPO, None).unwrap();
        let mut text = Vec::new();
        print_routes(&mut text, &table, 7357, false).unwrap();
        let text = String::from_utf8(text).unwrap();
        assert!(
            text.contains("http://feat-login.localhost:7357/") && text.contains("127.0.0.1:20001"),
            "{text}"
        );
        assert!(text.contains("http://main.localhost:7357/"), "{text}");
        assert!(!text.contains("20003"), "other repo routed: {text}");

        let mut js = Vec::new();
        print_routes(&mut js, &table, 80, true).unwrap();
        let v: Value = serde_json::from_slice(&js).unwrap();
        assert_eq!(v["schema"], "yonk/env-router");
        let routes = v["routes"].as_array().unwrap();
        assert_eq!(routes.len(), 2);
        assert_eq!(routes[0]["branch"], "feat/login");
        assert_eq!(routes[0]["backend"], "127.0.0.1:20001");
        let urls: Vec<&str> = routes[0]["urls"]
            .as_array()
            .unwrap()
            .iter()
            .filter_map(Value::as_str)
            .collect();
        assert!(urls.contains(&"http://feat-login.localhost/"), "{urls:?}");

        // No registry yet: no routes, and a hint instead of an error.
        let none = router_table(&dir.join("missing.json"), REPO, None).unwrap();
        let mut text = Vec::new();
        print_routes(&mut text, &none, 7357, false).unwrap();
        assert!(String::from_utf8(text).unwrap().contains("yonk env up"));

        // A corrupt registry is an error, not an empty table.
        fs::write(&reg, "{not json").unwrap();
        assert!(router_table(&reg, REPO, None).is_err());
    }

    #[test]
    fn router_serves_branches_and_follows_the_registry() {
        let dir = tmp("router-serve");
        let reg = dir.join("ports.json");
        let a = backend("app-a");
        let b = backend("app-b");
        write_registry(&reg, &[(&format!("{REPO}#feat/a"), a.port())]);
        let args = RouterArgs {
            port: 0,
            ..RouterArgs::default()
        };
        let stop = AtomicBool::new(false);
        /// Stops the router even if an assertion fails, so the scope ends.
        struct StopOnDrop<'a>(&'a AtomicBool);
        impl Drop for StopOnDrop<'_> {
            fn drop(&mut self) {
                self.0.store(true, Ordering::SeqCst);
            }
        }
        let (handle, table) = start_router(&reg, REPO, &args).unwrap();
        let router = handle.local_addr();
        std::thread::scope(|s| {
            let server = s.spawn(|| {
                let mut log = Vec::new();
                let res = run_router(
                    handle,
                    table,
                    &reg,
                    REPO,
                    args.service.as_deref(),
                    &stop,
                    &mut log,
                )
                .map_err(|e| format!("{e:#}"));
                (res, String::from_utf8_lossy(&log).into_owned())
            });
            let _guard = StopOnDrop(&stop);
            wait_for(router, "feat-a.localhost", (200, "app-a"));
            let (code, _) = get(router, "feat-b.localhost");
            assert_ne!(code, 200, "unrouted branch answered");

            // `yonk env up` in another worktree: routed without a restart.
            write_registry(
                &reg,
                &[
                    (&format!("{REPO}#feat/a"), a.port()),
                    (&format!("{REPO}#feat/b"), b.port()),
                ],
            );
            wait_for(router, "feat-b.localhost", (200, "app-b"));
            wait_for(router, "feat-a.localhost", (200, "app-a"));

            // A broken registry write keeps the last good routes.
            fs::write(&reg, "{oops").unwrap();
            std::thread::sleep(ROUTER_RELOAD + ROUTER_RELOAD / 2);
            wait_for(router, "feat-b.localhost", (200, "app-b"));

            // `yonk env down --release`: the route goes away.
            write_registry(&reg, &[(&format!("{REPO}#feat/b"), b.port())]);
            let start = Instant::now();
            loop {
                let (code, body) = get(router, "feat-a.localhost");
                if code == 404 {
                    break;
                }
                assert!(
                    start.elapsed() < Duration::from_secs(30),
                    "feat-a.localhost: got {code} {body:?}, want 404"
                );
                std::thread::sleep(Duration::from_millis(100));
            }

            stop.store(true, Ordering::SeqCst);
            let (res, out) = server.join().unwrap();
            assert_eq!(res.unwrap(), ExitCode::SUCCESS, "{out}");
            assert!(
                out.contains(&format!("yonk env router on {router}")),
                "{out}"
            );
            assert!(out.contains("routes changed:"), "{out}");
            assert!(out.contains("http://feat-b.localhost:"), "{out}");
        });
    }

    // ---- `yonk env up` prints the router URL (bead yonk-fv82) ----

    /// The host of an `http://<host>[:port]/` URL.
    fn url_host(url: &str) -> &str {
        let rest = url.strip_prefix("http://").unwrap().trim_end_matches('/');
        rest.split(':').next().unwrap()
    }

    #[test]
    fn up_prints_the_router_url_for_the_branch() {
        let base = tmp("up-router");
        let reg = base.join("env-ports.json");
        let c = ctx(&base, "feat/Login_v2", &reg);
        let text = up(&docker(), &c, &UpArgs::default()).unwrap();
        let line = text
            .lines()
            .find(|l| l.contains("router:"))
            .unwrap_or_else(|| panic!("no router line: {text}"));
        assert!(
            line.contains("http://feat-login-v2.localhost:7357/"),
            "{line}"
        );
        assert!(line.contains("yonk env router"), "{line}");

        // The printed host is one the router resolves, to this branch's app port.
        let table = router_table(&reg, &c.clone, None).unwrap();
        let route = table.resolve("feat-login-v2.localhost:7357").unwrap();
        assert_eq!(route.branch, "feat/Login_v2");
        let saved = load_registry(&reg).unwrap();
        let app = router::app_assignment(saved.assignments(&c.env_id), None).unwrap();
        assert_eq!(route.backend.port(), app.published);
    }

    #[test]
    fn up_router_url_honours_router_port_and_json() {
        let base = tmp("up-router-json");
        let reg = base.join("env-ports.json");
        let c = ctx(&base, "main", &reg);
        let d = docker();
        let mut args = UpArgs {
            json: true,
            dry_run: true,
            router_port: 8100,
            ..Default::default()
        };
        let doc: Value = serde_json::from_str(up(&d, &c, &args).unwrap().trim()).unwrap();
        assert_eq!(doc["router_url"], json!("http://main.localhost:8100/"));
        // Port 80 needs no port in the URL.
        args.router_port = 80;
        let doc: Value = serde_json::from_str(up(&d, &c, &args).unwrap().trim()).unwrap();
        assert_eq!(doc["router_url"], json!("http://main.localhost/"));
        // A dry run still reserves nothing.
        assert!(!reg.exists());
        // Plain text dry run prints it too.
        args.json = false;
        args.router_port = 7357;
        let text = up(&d, &c, &args).unwrap();
        assert!(
            text.contains("router: http://main.localhost:7357/"),
            "{text}"
        );
    }

    #[test]
    fn up_router_url_uses_the_unique_name_for_look_alike_branches() {
        let base = tmp("up-router-alike");
        let reg = base.join("env-ports.json");
        let d = docker();
        let a = ctx(&base, "feat/a", &reg);
        let b = ctx(&base.join("b"), "feat-a", &reg);
        let args = UpArgs {
            json: true,
            ..Default::default()
        };
        let first: Value = serde_json::from_str(up(&d, &a, &args).unwrap().trim()).unwrap();
        assert_eq!(first["router_url"], json!("http://feat-a.localhost:7357/"));
        // Once both are up, feat-a.localhost is ambiguous; the router serves
        // neither there, so the second branch is pointed at its unique name.
        let second: Value = serde_json::from_str(up(&d, &b, &args).unwrap().trim()).unwrap();
        let url = second["router_url"].as_str().unwrap();
        assert_eq!(
            url,
            format!("http://{}.localhost:7357/", router::unique_label("feat-a"))
        );
        let table = router_table(&reg, &b.clone, None).unwrap();
        assert_eq!(table.resolve(url_host(url)).unwrap().branch, "feat-a");
        assert!(table.resolve("feat-a.localhost").is_none());
    }

    #[test]
    fn up_without_an_app_port_prints_no_router_url() {
        let base = tmp("up-router-udp");
        let reg = base.join("env-ports.json");
        let c = ctx(&base, "main", &reg);
        let d = FakeDocker {
            model: r#"{"name":"x","services":{"dns":{"image":"dns","ports":[
                {"mode":"ingress","target":53,"protocol":"udp"}]}}}"#
                .into(),
            ..Default::default()
        };
        let text = up(&d, &c, &UpArgs::default()).unwrap();
        assert!(text.contains("/udp"), "{text}");
        assert!(!text.contains("router:"), "{text}");
        let args = UpArgs {
            json: true,
            ..Default::default()
        };
        let doc: Value = serde_json::from_str(up(&d, &c, &args).unwrap().trim()).unwrap();
        assert!(doc["router_url"].is_null(), "{doc}");
    }

    #[test]
    fn up_router_port_flag_parses() {
        use clap::Parser;
        #[derive(Parser)]
        struct Cli {
            #[command(subcommand)]
            cmd: EnvCmd,
        }
        let parse = |a: &[&str]| Cli::try_parse_from([&["env"], a].concat());
        let Ok(Cli { cmd: EnvCmd::Up(a) }) = parse(&["up"]) else {
            panic!("up did not parse");
        };
        assert_eq!(a.router_port, router::DEFAULT_ROUTER_PORT);
        let Ok(Cli { cmd: EnvCmd::Up(a) }) = parse(&["up", "--router-port", "8100"]) else {
            panic!("--router-port did not parse");
        };
        assert_eq!(a.router_port, 8100);
    }

    #[test]
    fn router_port_in_use_is_a_clear_error() {
        let dir = tmp("router-busy");
        let busy = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let args = RouterArgs {
            port: busy.local_addr().unwrap().port(),
            ..RouterArgs::default()
        };
        let stop = AtomicBool::new(false);
        let err =
            serve_router(&dir.join("ports.json"), REPO, &args, &stop, &mut Vec::new()).unwrap_err();
        assert!(format!("{err:#}").contains("in use"), "{err:#}");
        assert!(format!("{err:#}").contains("--port"), "{err:#}");
    }

    /// Backdate a lock file past the shared lock's stale age.
    fn make_stale(path: &Path) {
        let old = SystemTime::now() - yonk_core::file_lock::STALE_LOCK - Duration::from_secs(5);
        fs::File::options()
            .write(true)
            .open(path)
            .unwrap()
            .set_modified(old)
            .unwrap();
    }

    #[cfg(unix)]
    #[test]
    fn a_lock_file_orphaned_under_the_os_lock_is_broken_at_once() {
        // The registry takes the shared lock, OS lock included. (The lock
        // mechanism itself is tested in yonk_core::file_lock.)
        let dir = tmp("lock-orphan");
        let reg = dir.join("env-ports.json");
        let path = reg.with_extension("json.lock");
        // A yonk that held the OS lock died before removing its lock file.
        let orphan = format!("{}4242 1 0\n", yonk_core::file_lock::UNDER_OS_LOCK);
        fs::write(&path, orphan).unwrap();
        let lock = lock_registry(&reg).unwrap();
        assert!(lock.holds_os_lock(), "flock is available here");
        drop(lock);
        assert!(!path.exists(), "lock file released");
        assert!(reg.with_extension("json.flock").exists(), "flock file kept");
    }

    #[test]
    fn a_held_registry_lock_times_out_with_a_clear_error() {
        let dir = tmp("lock-timeout");
        let reg = dir.join("env-ports.json");
        let _held = lock_registry(&reg).unwrap();
        let err = lock_registry_within(&reg, Duration::from_millis(100))
            .err()
            .unwrap();
        let msg = format!("{err:#}");
        assert!(
            msg.contains("timed out waiting for the port registry lock"),
            "{msg}"
        );
        assert!(msg.contains("env-ports.json.lock"), "{msg}");
    }

    #[test]
    fn concurrent_writers_never_lose_an_update() {
        let dir = tmp("lock-race");
        let reg = dir.join("env-ports.json");
        let counter = dir.join("counter");
        fs::write(&counter, "0").unwrap();
        // Start from a stale lock file, so the waiters race to break it.
        fs::write(reg.with_extension("json.lock"), "4242 1 0\n").unwrap();
        make_stale(&reg.with_extension("json.lock"));
        let (threads, rounds) = (8, 25);
        std::thread::scope(|s| {
            for _ in 0..threads {
                s.spawn(|| {
                    for _ in 0..rounds {
                        let _lock = lock_registry(&reg).unwrap();
                        let n: u32 = fs::read_to_string(&counter).unwrap().parse().unwrap();
                        std::thread::yield_now();
                        fs::write(&counter, (n + 1).to_string()).unwrap();
                    }
                });
            }
        });
        let n: u32 = fs::read_to_string(&counter).unwrap().parse().unwrap();
        assert_eq!(n, threads * rounds);
        assert!(!reg.with_extension("json.lock").exists());
    }
}
