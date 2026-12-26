//! A new `npm run`, `npm run-script`, `yarn x` or `pnpm x` of a `package.json`
//! script that the other side renamed or removed (beads yonk-1lp83.49,
//! yonk-1lp83.59, yonk-1lp83.238 and yonk-1lp83.376).
//!
//! One side renames the script `build` to `compile` in `package.json`, the
//! other adds a workflow step `npm run build`, or a script `"test": "npm run
//! build && vitest"`. The edits don't touch, so the merge is clean, but the
//! step fails with "Missing script". The finding is a
//! [`FindingKind::BrokenReference`] to the script, in the file with the new
//! use, blaming the side that removed the script.
//!
//! The rule, per `package.json` of the merge: a script is in base and on one
//! side (the adder), but neither on the other (the remover) nor in the merge.
//! A workflow in `.github/workflows/`, or that same `package.json`, runs it
//! more often on the adder's side than in base, and still does in the merge.
//! If the remover's own files still run the script, that side was broken
//! before the merge and nothing is reported.
//!
//! Nothing is reported either when it is not certain which `package.json` a
//! command reads, or that its failure matters. [`uses_in`] is a small shell
//! reader that gives up on a script with `cd`, control flow, a subshell or a
//! heredoc, and skips commands with a location flag, `--if-present` or an
//! `||`. [`workflow_uses`] is a line scanner that gives up on a workflow it
//! can't read with certainty; before a finding in a workflow is reported, all
//! its versions must also be YAML that the structural reader accepts.
//!
//! `yarn build` and `pnpm build` are read as shorthand unless the word is one
//! of the program's own commands ([`YARN_COMMANDS`], [`PNPM_COMMANDS`]). The
//! shorthand, `yarn run` and `bun run` also start binaries, so for those a
//! script whose own command has its name as a word (`"build": "vite build"`),
//! or that shares its name with a dependency or the package's own `bin`, is
//! not reported. Yarn finds a script with a colon in its name in any
//! workspace, so such a name is reported only for a root `package.json`
//! without `workspaces`. `bun run build` also runs a source file (`build.ts`,
//! `build/index.js`) or the `main` of a directory, so it is reported only when
//! the repository has none ([`Lost::bun_may_run_a_file`]).
//!
//! `concurrently "npm run build" "npm run lint"`, also started with `npx`, runs
//! each quoted text as a shell command of its own, and fails if one of them
//! does. So a quoted `npm run` or `npm run-script` is a use too, when each
//! option is known to change neither ([`concurrent_commands`]) and nothing
//! inside the quotes may hide the failure ([`quoted_uses`]).
//!
//! For the `package.json` at the root, a recipe in `Makefile` and a `RUN` in
//! `Dockerfile`, both at the root, are uses too. [`chained_uses`] reads them
//! more strictly than a workflow's `run`: only commands joined by `&&`, without
//! a variable, pipe or wildcard.
//!
//! - `Makefile` ([`makefile_uses`]): a recipe line without a leading `-`,
//!   outside conditionals. Not when a `GNUmakefile` or `makefile`, which make
//!   reads instead, is in the merge or the repository.
//! - `Dockerfile` ([`dockerfile_uses`]): a `RUN` in the directory that the root
//!   `package.json` was certainly copied to. The build context is assumed to be
//!   the root of the repository. A stage without any `WORKDIR`, `COPY` or `ADD`
//!   before the `RUN` is assumed to mean the root `package.json` as well.
//!
//! If the remover's version of that file still has a line with a runner and the
//! script's name, in whatever form, nothing is reported ([`mentions`]).
//!
//! Missed in both: a list with `;`, `&`, `|` or `||`, any variable, `sh -c`,
//! files with another name or in another directory. In a Makefile: a recipe on
//! the line of its rule (`y: ; npm run build`) or in a conditional, and any file
//! with CRLF line ends, an `include`, `define`, `eval`, `.ONESHELL`, another
//! `SHELL`, or a line the scanner doesn't know. In a Dockerfile: `CMD`,
//! `ENTRYPOINT`, `HEALTHCHECK`, the JSON form of `RUN`, a `RUN` with a bind
//! mount, a `RUN` after a `COPY` or `WORKDIR` that may lead to another
//! `package.json`, and any file with a heredoc, `ONBUILD`, `SHELL` or an
//! `escape` directive.
//!
//! Limits: other commands inside quotes are not seen. Still missed are the
//! short form and wildcards of `concurrently` (`npm:build`, `npm:build*`),
//! `yarn`, `pnpm` and `bun` inside its quotes, `yarn concurrently` and `pnpm
//! exec concurrently`, a call of it with any variable or another option
//! (`--success`, `--teardown`, `-P`), and all other programs that take a
//! quoted command (`sh -c`, `start-server-and-test`). Not known here: files
//! that an earlier step generates, commands that a yarn plugin adds, binaries
//! from the dependencies of a workspace root, and other programs on the
//! machine's `PATH`, which `bun run x` and `pnpm x` start as well.
//!
//! Cost: only a changed `package.json` is parsed up front. Other files are
//! read only once a script is gone, and only when they contain its name. The
//! repository is asked for more files only when `bun run` names a lost script,
//! one read per script, and for `GNUmakefile` and `makefile` when there is a
//! finding in `Makefile`.

use super::{
    is_yaml_block_header, yaml_quoted, yaml_split_key, yaml_uncommented, FileVersions, Finding,
    FindingKind, MergeSide, RepoFiles, BASE, MAX_FILE_BYTES, MERGED,
};
use crate::structured::{yaml, Structured};
use serde_json::{Map, Value};
use std::borrow::Cow;
use std::cell::OnceCell;
use std::collections::HashMap;

pub(super) fn run(files: &[FileVersions], repo: Option<&dyn RepoFiles>, out: &mut Vec<Finding>) {
    let mut reader = Reader::default();
    for (i, f) in files.iter().enumerate() {
        let Some(dir) = package_dir(f.path) else {
            continue;
        };
        let Some(packages) = changed_packages(f) else {
            continue;
        };
        for side in [MergeSide::Ours, MergeSide::Theirs] {
            for (name, command) in &packages[BASE].scripts {
                let has = |v: usize| packages[v].scripts.contains_key(name);
                // npm runs something else when these are missing.
                let fallback = matches!(name.as_str(), "start" | "restart" | "env");
                if fallback || has(side.version()) || !has(side.other().version()) || has(MERGED) {
                    continue;
                }
                let lost = Lost {
                    file: i,
                    dir,
                    name,
                    command,
                    remover: side,
                    packages: &packages,
                    files,
                    repo,
                    bun_file: OnceCell::new(),
                };
                reader.report(files, &lost, out);
            }
        }
    }
}

/// The versions of a `package.json`, base first, if a side changed it and
/// all of them can be read.
fn changed_packages(f: &FileVersions) -> Option<[Package; 4]> {
    let texts = [f.base, f.ours, f.theirs, f.merged];
    let usable = |t: &&str| !t.is_empty() && t.len() <= MAX_FILE_BYTES;
    if (f.ours == f.base && f.theirs == f.base) || !texts.iter().all(usable) {
        return None;
    }
    let base = Package::parse(f.base)?;
    let side = |text: &str| match text == f.base {
        true => Some(base.clone()),
        false => Package::parse(text),
    };
    let (ours, theirs) = (side(f.ours)?, side(f.theirs)?);
    let kept = |p: &Package| base.scripts.keys().all(|k| p.scripts.contains_key(k));
    if kept(&ours) && kept(&theirs) {
        return None;
    }
    let merged = side(f.merged)?;
    Some([base, ours, theirs, merged])
}

/// What one version of a `package.json` says.
#[derive(Clone)]
struct Package {
    scripts: Map<String, Value>,
    /// The dependencies, and the names of the package's own binaries.
    deps: Vec<String>,
    /// Whether it may be the root of workspaces.
    workspaces: bool,
}

impl Package {
    fn parse(text: &str) -> Option<Self> {
        let mut json: Value = serde_json::from_str(text).ok()?;
        let json = json.as_object_mut()?;
        let scripts = match json.remove("scripts") {
            None => Map::new(),
            Some(Value::Object(scripts)) => scripts,
            Some(_) => return None,
        };
        let sections = [
            "dependencies",
            "devDependencies",
            "peerDependencies",
            "optionalDependencies",
        ];
        let mut deps: Vec<String> = sections
            .iter()
            .filter_map(|s| json.get(*s)?.as_object())
            .flat_map(|deps| deps.keys().cloned())
            .collect();
        match json.get("bin") {
            Some(Value::Object(bin)) => deps.extend(bin.keys().cloned()),
            Some(Value::String(_)) => {
                let name = json.get("name").and_then(Value::as_str);
                deps.extend(name.map(str::to_string));
            }
            _ => {}
        }
        Some(Package {
            scripts,
            deps,
            workspaces: json.contains_key("workspaces"),
        })
    }

    /// Whether a dependency, or the package itself, may bring a binary
    /// called `name`.
    fn may_have_binary(&self, name: &str) -> bool {
        self.deps
            .iter()
            .any(|d| d == name || d.rsplit_once('/').is_some_and(|(_, last)| last == name))
    }

    /// The uses of scripts in this version's own scripts.
    fn uses(&self, dir: &str) -> Vec<Use> {
        let mut out = Vec::new();
        for (place, command) in &self.scripts {
            for (runner, form, name) in command.as_str().map(uses_in).unwrap_or_default() {
                out.push(Use {
                    dir: dir.to_string(),
                    runner,
                    form,
                    name,
                    place: place.clone(),
                });
            }
        }
        out
    }
}

/// The directory of a `package.json`, `""` for the root.
fn package_dir(path: &str) -> Option<&str> {
    match path.strip_suffix("package.json")? {
        "" => Some(""),
        dir => dir.strip_suffix('/'),
    }
}

fn is_workflow(path: &str) -> bool {
    path.strip_prefix(".github/workflows/").is_some_and(|name| {
        !name.contains('/') && (name.ends_with(".yml") || name.ends_with(".yaml"))
    })
}

const MAKEFILE: &str = "Makefile";
const DOCKERFILE: &str = "Dockerfile";

/// One place that runs a script.
#[derive(Debug, PartialEq, Eq)]
struct Use {
    /// The directory of the `package.json` it reads.
    dir: String,
    runner: &'static str,
    /// What stands between the runner and the name: `"run "`, `"run-script "`,
    /// or `""` for the shorthand `yarn build`.
    form: &'static str,
    name: String,
    /// The job, script or make rule that holds it, or the number of the
    /// build stage.
    place: String,
}

/// A script that `remover` renamed or removed.
struct Lost<'a> {
    /// The index of its `package.json`, and that file's directory.
    file: usize,
    dir: &'a str,
    name: &'a str,
    command: &'a Value,
    remover: MergeSide,
    packages: &'a [Package; 4],
    files: &'a [FileVersions<'a>],
    repo: Option<&'a dyn RepoFiles>,
    /// The answer of `bun_may_run_a_file`, once a use asked for it.
    bun_file: OnceCell<bool>,
}

/// The extensions that `bun run build` tries for `build` and `build/index`.
const BUN_EXTENSIONS: [&str; 8] = ["ts", "tsx", "js", "jsx", "mjs", "cjs", "mts", "cts"];

impl Lost<'_> {
    /// Whether `u` can only mean this script.
    fn is_used_by(&self, u: &Use) -> bool {
        if u.dir != self.dir || u.name != self.name {
            return false;
        }
        // Yarn finds a name with a colon in any workspace.
        if u.runner == "yarn"
            && self.name.contains(':')
            && (!self.dir.is_empty() || self.packages[MERGED].workspaces)
        {
            return false;
        }
        // `pnpm run x` starts no binary, but `pnpm x` falls back to one.
        if matches!(u.runner, "yarn" | "bun") || u.form.is_empty() {
            let own_word = self.command.as_str().is_some_and(|command| {
                command
                    .split(|c: char| c.is_whitespace() || "/;&|()'\"=".contains(c))
                    .any(|word| word == self.name)
            });
            if own_word || self.packages[MERGED].may_have_binary(self.name) {
                return false;
            }
        }
        u.runner != "bun" || !*self.bun_file.get_or_init(|| self.bun_may_run_a_file())
    }

    /// Whether `bun run` may find a file for the name now that the script is
    /// gone. Also true when that can't be known: without a repository, for a
    /// path that [`RepoFiles`] may not be able to read, and for a name with a
    /// dot (`build.js` also finds `build.ts`).
    fn bun_may_run_a_file(&self) -> bool {
        let Some(repo) = self.repo else {
            return true;
        };
        let path = match self.dir {
            "" => self.name.to_string(),
            dir => format!("{dir}/{}", self.name),
        };
        let unclear = self.name.contains(['.', '\\']) || self.name.starts_with('/');
        if unclear || path.contains(char::is_whitespace) {
            return true;
        }
        let mut wanted = vec![format!("{path}/package.json")];
        for ext in BUN_EXTENSIONS {
            wanted.push(format!("{path}.{ext}"));
            wanted.push(format!("{path}/index.{ext}"));
        }
        wanted.push(path);
        // The merge's own files are known; the repository may hold an older
        // version of them.
        for f in self.files {
            if let Some(at) = wanted.iter().position(|w| w == f.path) {
                let deleted = f.merged.is_empty() && !f.base.is_empty();
                if !deleted {
                    return true;
                }
                wanted.swap_remove(at);
            }
        }
        repo.read(&wanted).iter().any(Option::is_some)
    }

    /// Whether the merge or the repository has a file that make reads instead
    /// of `Makefile`.
    fn make_reads_another_file(&self) -> bool {
        let mut wanted = vec!["GNUmakefile".to_string(), "makefile".to_string()];
        for f in self.files {
            if let Some(at) = wanted.iter().position(|w| w == f.path) {
                if !f.merged.is_empty() {
                    return true;
                }
                wanted.swap_remove(at);
            }
        }
        let read = |repo: &dyn RepoFiles| repo.read(&wanted).iter().any(Option::is_some);
        !wanted.is_empty() && self.repo.is_some_and(read)
    }

    /// The new name: the one script that is new on the remover's side with the
    /// same command, unless another lost script had that command too.
    fn renamed_to(&self) -> Option<&str> {
        self.command.as_str()?;
        let before = &self.packages[BASE].scripts;
        let after = &self.packages[self.remover.version()].scripts;
        let gone = |from: &Map<String, Value>, to: &Map<String, Value>| {
            from.iter()
                .filter(|(name, command)| !to.contains_key(*name) && *command == self.command)
                .count()
        };
        if gone(before, after) != 1 || gone(after, before) != 1 {
            return None;
        }
        after
            .iter()
            .find(|(name, command)| !before.contains_key(*name) && *command == self.command)
            .map(|(name, _)| name.as_str())
    }
}

/// The uses in each file and version read so far; `None` for a version that
/// can't be read with certainty.
#[derive(Default)]
struct Reader {
    uses: HashMap<(usize, usize), Option<Vec<Use>>>,
}

impl Reader {
    /// The uses of `lost` in version `v` of file `i`.
    fn uses_of(
        &mut self,
        files: &[FileVersions],
        i: usize,
        v: usize,
        lost: &Lost,
    ) -> Option<Vec<&Use>> {
        let f = &files[i];
        let text = version(f, v);
        if text.len() > MAX_FILE_BYTES {
            return None;
        }
        if !text.contains(lost.name) {
            return Some(Vec::new());
        }
        let uses = self.uses.entry((i, v)).or_insert_with(|| {
            if i == lost.file {
                Some(lost.packages[v].uses(lost.dir))
            } else {
                match f.path {
                    MAKEFILE => makefile_uses(text),
                    DOCKERFILE => dockerfile_uses(text),
                    _ => workflow_uses(text),
                }
            }
        });
        let uses = uses.as_ref()?.iter();
        Some(uses.filter(|u| lost.is_used_by(u)).collect())
    }

    /// Push a finding for each file in which the other side added a use.
    fn report(&mut self, files: &[FileVersions], lost: &Lost, out: &mut Vec<Finding>) {
        let candidates: Vec<usize> = (0..files.len())
            .filter(|&i| {
                let path = files[i].path;
                let at_root = lost.dir.is_empty() && matches!(path, MAKEFILE | DOCKERFILE);
                i == lost.file || is_workflow(path) || at_root
            })
            .collect();
        let mut found = Vec::new();
        for &i in &candidates {
            found.extend(self.new_use(files, i, lost));
        }
        if found.is_empty() {
            return;
        }
        // Still used on the side that removed it: broken before the merge.
        let remover = lost.remover.version();
        let broken = candidates.iter().any(|&i| {
            let uses = self.uses_of(files, i, remover, lost);
            uses.is_some_and(|uses| !uses.is_empty())
        });
        if !broken {
            // Asks the repository, so only for a finding that is left.
            found
                .retain(|f| f.path.as_deref() != Some(MAKEFILE) || !lost.make_reads_another_file());
            out.append(&mut found);
        }
    }

    fn new_use(&mut self, files: &[FileVersions], i: usize, lost: &Lost) -> Option<Finding> {
        let f = &files[i];
        let (remover, adder) = (lost.remover, lost.remover.other());
        if version(f, adder.version()) == f.base || !f.merged.contains(lost.name) {
            return None;
        }
        let place_of = |u: &Use| (u.runner, u.place.clone());
        let old: Vec<_> = self
            .uses_of(files, i, BASE, lost)?
            .into_iter()
            .map(place_of)
            .collect();
        if self.uses_of(files, i, adder.version(), lost)?.len() <= old.len() {
            return None;
        }
        self.uses_of(files, i, remover.version(), lost)?;
        let merged = self.uses_of(files, i, MERGED, lost)?;
        let new = merged.iter().find(|u| !old.contains(&place_of(u)));
        let new = new.or(merged.first())?;
        let place = match f.path {
            _ if i == lost.file => format!("the script `{}`", new.place),
            MAKEFILE => format!("the rule `{}`", new.place),
            DOCKERFILE => format!("a `RUN` in {DOCKERFILE}"),
            _ => format!("the job `{}`", new.place),
        };
        // The strict reader costs a parse, so it runs only for a file with
        // something to report.
        if is_workflow(f.path)
            && ![f.base, f.ours, f.theirs, f.merged]
                .into_iter()
                .all(|t| t.is_empty() || is_readable(t))
        {
            return None;
        }
        if matches!(f.path, MAKEFILE | DOCKERFILE)
            && mentions(version(f, remover.version()), lost.name)
        {
            return None;
        }
        let (name, package) = (lost.name, files[lost.file].path);
        let change = match lost.renamed_to() {
            Some(to) => format!("renamed the script `{name}` to `{to}` in {package}"),
            None => format!("removed the script `{name}` from {package}"),
        };
        Some(Finding {
            path: Some(f.path.to_string()),
            kind: FindingKind::BrokenReference,
            symbol: name.to_string(),
            side: Some(remover),
            message: format!(
                "{} {change}, but {} added `{} {}{name}` to {place}",
                remover.name(),
                adder.name(),
                new.runner,
                new.form,
            ),
        })
    }
}

fn version<'a>(f: &FileVersions<'a>, v: usize) -> &'a str {
    [f.base, f.ours, f.theirs, f.merged][v]
}

/// Whether `text` is in the subset of YAML that the structural merge reads:
/// no anchors, duplicate keys, tabs or conflict markers.
fn is_readable(text: &str) -> bool {
    let text = match text.ends_with('\n') {
        true => Cow::Borrowed(text),
        false => Cow::Owned(format!("{text}\n")),
    };
    matches!(yaml::merge(&text, &text, &text), Structured::Clean(_))
}

// ---------------------------------------------------------------------------
// Shell

/// Commands joined by `&&`, `||` and `|`.
#[derive(Default)]
struct CommandList {
    /// Whether one of them is joined by `||`, so a failure may be meant.
    or: bool,
    commands: Vec<Vec<String>>,
}

/// The words after `yarn` that are its own commands, in version 1 or later
/// ones. `yarn test` is not one: it runs the script.
const YARN_COMMANDS: &[&str] = &[
    "access",
    "add",
    "audit",
    "autoclean",
    "bin",
    "cache",
    "check",
    "config",
    "constraints",
    "create",
    "dedupe",
    "dlx",
    "exec",
    "explain",
    "generate-lock-entry",
    "generateLockEntry",
    "global",
    "help",
    "import",
    "info",
    "init",
    "install",
    "licenses",
    "link",
    "list",
    "lockfile",
    "login",
    "logout",
    "node",
    "npm",
    "outdated",
    "owner",
    "pack",
    "patch",
    "patch-commit",
    "plugin",
    "policies",
    "prune",
    "publish",
    "rebuild",
    "remove",
    "run",
    "run-script",
    "search",
    "set",
    "stage",
    "tag",
    "team",
    "unlink",
    "unplug",
    "up",
    "upgrade",
    "upgrade-interactive",
    "upgradeInteractive",
    "version",
    "versions",
    "why",
    "workspace",
    "workspaces",
];

/// The words after `pnpm` that are its own commands, or that it passes to npm.
const PNPM_COMMANDS: &[&str] = &[
    "access",
    "add",
    "adduser",
    "approve-builds",
    "audit",
    "bin",
    "bugs",
    "c",
    "cache",
    "cat-file",
    "cat-index",
    "ci",
    "clean",
    "clean-install",
    "completion",
    "config",
    "create",
    "dedupe",
    "deploy",
    "deprecate",
    "dislink",
    "dist-tag",
    "dlx",
    "docs",
    "doctor",
    "edit",
    "env",
    "exec",
    "fetch",
    "find",
    "find-hash",
    "get",
    "help",
    "home",
    "i",
    "ic",
    "ignored-builds",
    "import",
    "info",
    "init",
    "install",
    "install-clean",
    "install-test",
    "issues",
    "it",
    "la",
    "licenses",
    "link",
    "list",
    "ll",
    "ln",
    "login",
    "logout",
    "ls",
    "m",
    "multi",
    "outdated",
    "owner",
    "pack",
    "patch",
    "patch-commit",
    "patch-remove",
    "ping",
    "pkg",
    "prefix",
    "profile",
    "prune",
    "publish",
    "purge",
    "rb",
    "rebuild",
    "recursive",
    "remove",
    "repo",
    "restart",
    "rm",
    "root",
    "run",
    "run-script",
    "s",
    "se",
    "search",
    "self-update",
    "server",
    "set",
    "set-script",
    "setup",
    "show",
    "star",
    "stars",
    "start",
    "stop",
    "store",
    "t",
    "team",
    "test",
    "token",
    "tst",
    "un",
    "uni",
    "uninstall",
    "unlink",
    "unpublish",
    "unstar",
    "up",
    "update",
    "upgrade",
    "v",
    "version",
    "view",
    "whoami",
    "why",
    "xmas",
];

/// The scripts that a shell script runs, as (runner, form, script name); see
/// [`Use`]. Empty when it can't be read with certainty.
fn uses_in(script: &str) -> Vec<(&'static str, &'static str, String)> {
    let mut out = Vec::new();
    let may_run = ["run", "yarn", "pnpm"].iter().any(|w| script.contains(w));
    if !may_run || names_runner_config(script) {
        return out;
    }
    let Some(lists) = command_lists(script) else {
        return out;
    };
    for list in &lists {
        for command in &list.commands {
            let words = without_assignments(command);
            if changes_context(words) {
                return Vec::new();
            }
            if !list.or {
                out.extend(script_run_by(words));
                for text in concurrent_commands(words).unwrap_or_default() {
                    out.extend(quoted_uses(text));
                }
            }
        }
    }
    out
}

/// Whether a command may change the directory, or decide if later ones run.
fn changes_context(words: &[String]) -> bool {
    let Some(first) = words.first() else {
        return false;
    };
    match first.as_str() {
        "cd" | "pushd" | "popd" | "chdir" | "Set-Location" | "Push-Location" | "if" | "for"
        | "while" | "until" | "case" | "select" | "function" | "test" | "[" | "[[" | "{"
        | "exit" | "return" => true,
        "set" => words.iter().any(|w| w.starts_with('+')),
        _ => false,
    }
}

fn is_assignment(word: &str) -> bool {
    word.split_once('=').is_some_and(|(name, _)| {
        name.starts_with(|c: char| c.is_ascii_alphabetic() || c == '_')
            && name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
    })
}

/// The command after its leading `NAME=value` words.
fn without_assignments(command: &[String]) -> &[String] {
    let start = command.iter().take_while(|w| is_assignment(w)).count();
    &command[start..]
}

/// Whether a variable may set an option of npm or `concurrently`:
/// `npm_config_prefix=app` is `--prefix app`, `CONCURRENTLY_SUCCESS=first` is
/// `--success first`, also when exported.
fn names_runner_config(text: &str) -> bool {
    ["npm_config_", "NPM_CONFIG_", "CONCURRENTLY_"]
        .iter()
        .any(|prefix| text.contains(prefix))
}

/// The quoted commands that `concurrently` runs, if `words` start it and it
/// fails when one of them does. `None` for an option not known to keep that
/// so, and for any variable: an unquoted one may hold options.
fn concurrent_commands(words: &[String]) -> Option<Vec<&str>> {
    let mut rest = words.iter().map(String::as_str);
    let mut program = rest.next()?;
    if program == "npx" {
        program = rest.find(|w| !matches!(*w, "-y" | "--yes"))?;
        if program.starts_with("concurrently@") {
            program = "concurrently";
        }
    }
    if program != "concurrently" || words.iter().any(|w| w.contains(['$', '`'])) {
        return None;
    }
    let mut out = Vec::new();
    while let Some(word) = rest.next() {
        if !word.starts_with('-') {
            // One word with a space in it was quoted. Others are commands
            // too, but `npm` alone runs no script.
            if word.contains(char::is_whitespace) {
                out.push(word);
            }
            continue;
        }
        let (flag, value) = match word.split_once('=') {
            Some((flag, value)) => (flag, Some(value)),
            None => (word, None),
        };
        match flag {
            "-k"
            | "--kill-others"
            | "--kill-others-on-fail"
            | "-r"
            | "--raw"
            | "-g"
            | "--group"
            | "-i"
            | "--handle-input"
            | "--timings"
            | "--no-color"
            | "--pad-prefix"
                if value.is_none() => {}
            "-n" | "--names" | "-c" | "--prefix-colors" | "-p" | "--prefix" | "-l"
            | "--prefix-length" | "-m" | "--max-processes" | "--name-separator"
            | "--restart-tries" | "--restart-after" => {
                if value.is_none() && rest.next()?.starts_with('-') {
                    return None;
                }
            }
            _ => return None,
        }
    }
    Some(out)
}

/// The scripts that npm runs in one quoted command of `concurrently`; see
/// [`uses_in`]. Empty when its failure may be hidden or a wildcard is in it.
fn quoted_uses(text: &str) -> Vec<(&'static str, &'static str, String)> {
    let commands = only_list(text).unwrap_or_default();
    commands
        .iter()
        .filter_map(|c| script_run_by(without_assignments(c)))
        .filter(|(runner, ..)| *runner == "npm")
        .collect()
}

/// The commands of a script that fails if one of them does: they are joined by
/// `&&` only. `None` for any other script, a wildcard or a change of context.
fn only_list(text: &str) -> Option<Vec<Vec<String>>> {
    if text.contains(['|', '*']) {
        return None;
    }
    // More than one list: `;`, `&` or a newline.
    let [list] = <[_; 1]>::try_from(command_lists(text)?).ok()?;
    let mut commands = list.commands.iter().map(|c| without_assignments(c));
    if commands.any(changes_context) {
        return None;
    }
    Some(list.commands)
}

/// The scripts that a recipe line or a `RUN` runs; see [`uses_in`], which also
/// accepts scripts whose failure is hidden there. Empty when in doubt.
fn chained_uses(text: &str) -> Vec<(&'static str, &'static str, String)> {
    if text.contains(['$', '`']) {
        return Vec::new();
    }
    let mut out = Vec::new();
    for command in only_list(text).unwrap_or_default() {
        let words = without_assignments(&command);
        out.extend(script_run_by(words));
        for text in concurrent_commands(words).unwrap_or_default() {
            out.extend(quoted_uses(text));
        }
    }
    out
}

/// Whether a line of a Makefile or Dockerfile has a runner and the script
/// `name` as words: a use that the strict readers may skip, such as `-npm run
/// build`, `$(NPM) run build` or `CMD ["npm", "run", "build"]`.
fn mentions(text: &str, name: &str) -> bool {
    let is_runner = |word: &str| {
        let word = word.trim_start_matches(['@', '-', '+']);
        ["npm", "pnpm", "yarn", "bun"]
            .iter()
            .any(|r| word.eq_ignore_ascii_case(r))
    };
    let text = text.replace("\\\r\n", " ").replace("\\\n", " ");
    text.lines().any(|line| {
        let words = || line.split(|c: char| c.is_whitespace() || "$;&|()[]{},\"'`".contains(c));
        words().any(|w| w == name) && words().any(is_runner)
    })
}

/// The script that one command runs in the current directory.
fn script_run_by(words: &[String]) -> Option<(&'static str, &'static str, String)> {
    let (first, rest) = words.split_first()?;
    let runner = ["npm", "pnpm", "yarn", "bun"]
        .into_iter()
        .find(|r| r == first)?;
    let mut rest = rest.iter().map(String::as_str);
    let mut next = || rest.find(|w| !matches!(*w, "-s" | "--silent"));
    let (form, name) = match (runner, next()?) {
        (_, "run") => ("run ", next()?),
        ("npm", "run-script") => ("run-script ", next()?),
        ("yarn", word) if !YARN_COMMANDS.contains(&word) => ("", word),
        ("pnpm", word) if !PNPM_COMMANDS.contains(&word) => ("", word),
        _ => return None,
    };
    if name.starts_with('-') {
        return None;
    }
    // After `--` the words are the script's own.
    let elsewhere = rest.take_while(|w| *w != "--").any(|w| {
        let flag = w.split_once('=').map_or(w, |(flag, _)| flag);
        w.contains(['$', '`'])
            || matches!(
                flag,
                "--if-present"
                    | "--prefix"
                    | "-C"
                    | "-w"
                    | "--workspace"
                    | "-ws"
                    | "--workspaces"
                    | "--filter"
                    | "-F"
                    | "--cwd"
                    | "--dir"
                    | "-r"
                    | "--recursive"
            )
    });
    (!elsewhere).then(|| (runner, form, name.to_string()))
}

/// Split a shell script into commands and words, without quotes and comments.
/// `None` for an unclosed quote, a subshell, a function or a heredoc.
fn command_lists(script: &str) -> Option<Vec<CommandList>> {
    let mut lists = vec![CommandList::default()];
    let mut words: Vec<String> = Vec::new();
    let mut word: Option<String> = None;
    // After `&&`, `||` or `|`, a newline does not end the list.
    let mut joined = false;
    let mut rest = script;
    while let Some(c) = rest.chars().next() {
        let after = &rest[c.len_utf8()..];
        // How much of `rest` this step reads, and what ends before it.
        let mut len = c.len_utf8();
        let (mut ends_command, mut ends_list) = (false, false);
        match c {
            '\\' => {
                let newline = ["\r\n", "\n"].into_iter().find(|n| after.starts_with(n));
                if let Some(newline) = newline {
                    len += newline.len();
                } else {
                    let escaped = after.chars().next().unwrap_or(c);
                    word.get_or_insert_with(String::new).push(escaped);
                    len += after.chars().next().map_or(0, char::len_utf8);
                }
            }
            '\'' => {
                let end = after.find('\'')?;
                word.get_or_insert_with(String::new).push_str(&after[..end]);
                len += end + 1;
            }
            '"' => {
                let end = double_quoted(after, word.get_or_insert_with(String::new))?;
                len += end;
            }
            '$' | '`' => {
                len = expansion(rest)?;
                word.get_or_insert_with(String::new).push_str(&rest[..len]);
            }
            '(' | ')' => return None,
            '<' if after.starts_with('<') => return None,
            '#' if word.is_none() => len = rest.find('\n').unwrap_or(rest.len()),
            // `2>&1` and `&> log`
            '&' if after.starts_with('>')
                || word.as_ref().is_some_and(|w| w.ends_with(['>', '<'])) =>
            {
                word.get_or_insert_with(String::new).push(c);
            }
            '&' | '|' if after.starts_with(c) => {
                len += 1;
                ends_command = true;
                if c == '|' {
                    lists.last_mut()?.or = true;
                }
            }
            '|' => ends_command = true,
            '&' | ';' => ends_list = true,
            '\n' => ends_list = !joined || word.is_some() || !words.is_empty(),
            c if c.is_whitespace() => words.extend(word.take()),
            c => word.get_or_insert_with(String::new).push(c),
        }
        if ends_command || ends_list {
            words.extend(word.take());
            if !words.is_empty() {
                lists.last_mut()?.commands.push(std::mem::take(&mut words));
            }
            if ends_list {
                lists.push(CommandList::default());
            }
            joined = ends_command;
        }
        rest = &rest[len..];
    }
    words.extend(word);
    if !words.is_empty() {
        lists.last_mut()?.commands.push(words);
    }
    Some(lists)
}

/// Read the rest of a double-quoted text into `word`; its length with the
/// closing quote.
fn double_quoted(text: &str, word: &mut String) -> Option<usize> {
    let mut at = 0;
    loop {
        let rest = &text[at..];
        let c = rest.chars().next()?;
        match c {
            '"' => return Some(at + 1),
            '\\' => {
                let escaped = rest[1..].chars().next()?;
                word.push(escaped);
                at += 1 + escaped.len_utf8();
            }
            '$' | '`' => {
                let len = expansion(rest)?;
                word.push_str(&rest[..len]);
                at += len;
            }
            c => {
                word.push(c);
                at += c.len_utf8();
            }
        }
    }
}

/// The length of the `$..` or backtick expansion that `text` starts with,
/// GitHub's `${{ .. }}` included. `None` if it isn't closed.
fn expansion(text: &str) -> Option<usize> {
    if let Some(body) = text.strip_prefix('`') {
        return Some(body.find('`')? + 2);
    }
    if text.starts_with("${{") {
        return Some(text.find("}}")? + 2);
    }
    if text.starts_with("${") {
        return Some(text.find('}')? + 1);
    }
    if !text.starts_with("$(") {
        return Some(1);
    }
    let mut depth = 0usize;
    let mut quote = None;
    let mut chars = text.char_indices();
    while let Some((i, c)) = chars.next() {
        match c {
            '\\' if quote != Some('\'') => {
                chars.next();
            }
            '\'' | '"' if quote.is_none() => quote = Some(c),
            c if quote == Some(c) => quote = None,
            '(' if quote.is_none() => depth += 1,
            ')' if quote.is_none() => {
                depth -= 1;
                if depth == 0 {
                    return Some(i + 1);
                }
            }
            _ => {}
        }
    }
    None
}

// ---------------------------------------------------------------------------
// Workflows

/// `working-directory` and `shell` of a step, or of `defaults: run:`.
#[derive(Default)]
struct Settings {
    dir: Option<String>,
    shell: Option<String>,
}

impl Settings {
    fn set(&mut self, key: &str, value: String) {
        match key {
            "working-directory" => self.dir = Some(value),
            "shell" => self.shell = Some(value),
            _ => {}
        }
    }
}

#[derive(Default)]
struct Step {
    settings: Settings,
    run: Option<String>,
    /// The `run` has escapes that are not read.
    escaped: bool,
    may_fail: bool,
    checkout: bool,
    /// Its `with:` sets `path`, `repository` or `ref`.
    placed: bool,
}

#[derive(Default)]
struct Job {
    id: String,
    settings: Settings,
    may_fail: bool,
    steps: Vec<Step>,
}

#[derive(Default)]
struct Workflow {
    settings: Settings,
    jobs: Vec<Job>,
}

/// The uses in the `run:` steps of a workflow, or `None` if it can't be read
/// with certainty.
fn workflow_uses(text: &str) -> Option<Vec<Use>> {
    if text.contains("{%") || text.contains("workflow_call") || names_runner_config(text) {
        return None;
    }
    let workflow = Workflow::parse(text)?;
    let mut out = Vec::new();
    for job in &workflow.jobs {
        if job.may_fail || job.steps.iter().any(Step::replaces_files) {
            continue;
        }
        for step in job.steps.iter().filter(|s| !s.may_fail && !s.escaped) {
            let settings = [&step.settings, &job.settings, &workflow.settings];
            let shell = settings.iter().find_map(|s| s.shell.as_deref());
            let dir = settings.iter().find_map(|s| s.dir.as_deref());
            if !matches!(shell, None | Some("bash" | "sh" | "pwsh")) {
                continue;
            }
            let (Some(run), Some(dir)) = (&step.run, plain_dir(dir.unwrap_or(""))) else {
                continue;
            };
            for (runner, form, name) in uses_in(run) {
                out.push(Use {
                    dir: dir.to_string(),
                    runner,
                    form,
                    name,
                    place: job.id.clone(),
                });
            }
        }
    }
    Some(out)
}

/// A `working-directory` as a repository path, `""` for the root.
fn plain_dir(dir: &str) -> Option<&str> {
    if dir.contains(['$', '\\']) || dir.contains("..") || dir.starts_with(['/', '~']) {
        return None;
    }
    let dir = dir.trim_start_matches("./").trim_end_matches('/');
    Some(if dir == "." { "" } else { dir })
}

impl Step {
    /// Whether later steps may see another `package.json` than this commit's.
    fn replaces_files(&self) -> bool {
        (self.checkout && self.placed) || self.run.as_deref().is_some_and(may_replace_package)
    }
}

/// Whether a shell script has a command that may change `package.json`.
fn may_replace_package(script: &str) -> bool {
    const COMMANDS: [&str; 7] = [
        "git checkout",
        "git switch",
        "git clone",
        "gh pr checkout",
        "npm pkg",
        "npm init",
        "package.json",
    ];
    COMMANDS.iter().any(|c| script.contains(c))
}

/// An open key or list item (`-`) around the current line.
struct Open<'a> {
    /// Twice the column, plus one for an item: the items of a list may be at
    /// the column of its key.
    rank: usize,
    key: &'a str,
    /// It has a value on its own line, so nothing may be nested in it.
    valued: bool,
}

fn open<'a>(stack: &mut Vec<Open<'a>>, rank: usize, key: &'a str) -> Option<()> {
    while stack.last().is_some_and(|o| o.rank >= rank) {
        stack.pop();
    }
    if stack.last().is_some_and(|o| o.valued) {
        return None;
    }
    stack.push(Open {
        rank,
        key,
        valued: false,
    });
    Some(())
}

fn indent(line: &str) -> usize {
    line.len() - line.trim_start_matches(' ').len()
}

impl Workflow {
    fn parse(text: &str) -> Option<Self> {
        let mut out = Workflow::default();
        let mut stack: Vec<Open> = Vec::new();
        let mut lines = text.trim_start_matches('\u{feff}').lines().peekable();
        while let Some(line) = lines.next() {
            let line = line.trim_end();
            let mut column = indent(line);
            let mut rest = &line[column..];
            if rest.is_empty() || rest.starts_with('#') || (line == "---" && stack.is_empty()) {
                continue;
            }
            // The column that a block scalar's lines are deeper than.
            let mut owner = column;
            let mut is_item = false;
            while let Some(item) = rest
                .strip_prefix('-')
                .filter(|item| item.is_empty() || item.starts_with(' '))
            {
                open(&mut stack, 2 * column + 1, "-")?;
                if let ["jobs", _, "steps", "-"] = path(&stack)[..] {
                    out.jobs.last_mut()?.steps.push(Step::default());
                }
                owner = column;
                is_item = true;
                let item = item.trim_start();
                column += rest.len() - item.len();
                rest = item;
            }
            if rest.is_empty() || rest.starts_with('#') {
                continue;
            }
            let is_flow = rest.starts_with(['{', '[']);
            let (key, value) = match is_flow {
                true => (None, rest),
                false => yaml_split_key(rest),
            };
            if let Some(key) = key {
                open(&mut stack, 2 * column, key.trim_end())?;
                owner = column;
            } else if !is_item || (is_flow && path(&stack)[..].ends_with(&["steps", "-"])) {
                return None;
            }
            let (value, escaped) = if is_yaml_block_header(value) {
                let mut body = Vec::new();
                while let Some(line) = lines.next_if(|l| l.trim().is_empty() || indent(l) > owner) {
                    body.push(line.trim_end());
                }
                let text = match value.starts_with('>') {
                    true => folded(&body),
                    false => body.join("\n"),
                };
                (text, false)
            } else {
                scalar(value)?
            };
            let valued = !value.is_empty();
            if key.is_some() {
                out.set(&path(&stack), value, escaped)?;
            }
            stack.last_mut()?.valued = valued;
        }
        Some(out)
    }

    /// Keep what the check needs of one key. `None` for an inline value where
    /// a block is expected.
    fn set(&mut self, path: &[&str], value: String, escaped: bool) -> Option<()> {
        match path {
            ["jobs" | "defaults"]
            | ["defaults", "run"]
            | ["jobs", _]
            | ["jobs", _, "steps" | "defaults"]
            | ["jobs", _, "defaults", "run"]
            | ["jobs", _, "steps", "-", "with"]
                if !value.is_empty() =>
            {
                return None
            }
            ["defaults", "run", key] => self.settings.set(key, value),
            ["jobs", id] => {
                let plain = |c: char| c.is_ascii_alphanumeric() || matches!(c, '_' | '-');
                if id.is_empty() || !id.chars().all(plain) {
                    return None; // templated
                }
                self.jobs.push(Job {
                    id: id.to_string(),
                    ..Job::default()
                });
            }
            ["jobs", _, rest @ ..] => self.jobs.last_mut()?.set(rest, value, escaped)?,
            _ => {}
        }
        Some(())
    }
}

impl Job {
    fn set(&mut self, path: &[&str], value: String, escaped: bool) -> Option<()> {
        match path {
            ["defaults", "run", key] => self.settings.set(key, value),
            ["continue-on-error"] => self.may_fail = value != "false",
            ["steps", "-", rest @ ..] => {
                let step = self.steps.last_mut()?;
                match rest {
                    // An inline value, or a second `run`.
                    ["run"] if value.starts_with(['{', '[']) || step.run.is_some() => return None,
                    ["run"] => {
                        step.run = Some(value);
                        step.escaped = escaped;
                    }
                    ["continue-on-error"] => step.may_fail = value != "false",
                    ["uses"] => step.checkout = value.contains("checkout"),
                    ["with", "path" | "repository" | "ref"] => step.placed = true,
                    [key] => step.settings.set(key, value),
                    _ => {}
                }
            }
            _ => {}
        }
        Some(())
    }
}

fn path<'a>(stack: &[Open<'a>]) -> Vec<&'a str> {
    stack.iter().map(|o| o.key).collect()
}

/// The value of a one-line scalar, and whether it has escapes that are not
/// read. `None` for an unclosed quote, or text after the closing one.
fn scalar(value: &str) -> Option<(String, bool)> {
    let Some((content, after)) = yaml_quoted(value) else {
        return Some((yaml_uncommented(value).to_string(), false));
    };
    // Without a closing quote the content is the rest of the line.
    if content.len() + 1 == value.len() || !yaml_uncommented(after).is_empty() {
        return None;
    }
    Some(match value.starts_with('\'') {
        true => (content.replace("''", "'"), false),
        false => (content.to_string(), content.contains('\\')),
    })
}

/// The text of a `>` block scalar: a line break is a space, except around a
/// blank line or one that is indented more.
fn folded(lines: &[&str]) -> String {
    let first = lines.iter().find(|l| !l.is_empty());
    let level = first.map_or(0, |l| indent(l));
    let mut out = String::new();
    let mut breaks = true;
    for line in lines {
        let own_line = line.is_empty() || indent(line) > level;
        if !out.is_empty() {
            out.push(if breaks || own_line { '\n' } else { ' ' });
        }
        out.push_str(line.trim_start());
        breaks = own_line;
    }
    out
}

// ---------------------------------------------------------------------------
// Makefile

/// How many backslashes `line` ends with.
fn trailing_backslashes(line: &str) -> usize {
    line.len() - line.trim_end_matches('\\').len()
}

/// The first `:` or `=` of a line outside `$(..)`, with the text before and
/// after it.
fn split_operator(line: &str) -> Option<(&str, char, &str)> {
    let mut depth = 0usize;
    for (i, c) in line.char_indices() {
        match c {
            '(' | '{' => depth += 1,
            ')' | '}' => depth = depth.saturating_sub(1),
            ':' | '=' if depth == 0 => return Some((line.get(..i)?, c, line.get(i + 1..)?)),
            _ => {}
        }
    }
    None
}

/// What a line of a Makefile outside a recipe is.
enum MakeLine<'a> {
    Assignment { name: &'a str, value: &'a str },
    Rule { targets: &'a str },
}

impl<'a> MakeLine<'a> {
    fn parse(line: &'a str) -> Option<Self> {
        let (before, operator, after) = split_operator(line)?;
        // `:=`, `::=` and `:::=`
        let assigned = match operator {
            '=' => Some(after),
            _ => after.trim_start_matches(':').strip_prefix('='),
        };
        if let Some(value) = assigned {
            let name = before.trim_end_matches(['?', '+', '!']).trim();
            // `export NAME`, `y: private NAME`
            let name = name.split_whitespace().next_back()?;
            let value = value.trim();
            return Some(MakeLine::Assignment { name, value });
        }
        let targets = before.trim_end_matches('&').trim();
        if targets.is_empty() {
            return None;
        }
        let after = after.trim_start_matches(':');
        // Only a variable of the target; a `;` starts a recipe.
        if !after.contains(';') && split_operator(after).is_some() {
            if let Some(assignment @ MakeLine::Assignment { .. }) = MakeLine::parse(after) {
                return Some(assignment);
            }
        }
        Some(MakeLine::Rule { targets })
    }
}

/// The uses in the recipes of a Makefile, or `None` if it can't be read with
/// certainty.
fn makefile_uses(text: &str) -> Option<Vec<Use>> {
    const UNKNOWN: [&str; 9] = [
        "\r",
        "$(eval",
        "${eval",
        ".ONESHELL",
        ".IGNORE",
        ".RECIPEPREFIX",
        ".SHELLFLAGS",
        "MAKEFLAGS",
        "GNUMAKEFLAGS",
    ];
    if UNKNOWN.iter().any(|w| text.contains(w)) || names_runner_config(text) {
        return None;
    }
    let mut out = Vec::new();
    // The targets of the rule that a recipe line belongs to.
    let mut rule: Option<String> = None;
    let mut conditionals = 0usize;
    let mut lines = text.trim_start_matches('\u{feff}').lines();
    while let Some(first) = lines.next() {
        let mut line = Cow::Borrowed(first);
        while trailing_backslashes(&line) % 2 == 1 {
            let Some(next) = lines.next() else {
                break;
            };
            let line = line.to_mut();
            line.push('\n');
            line.push_str(next.strip_prefix('\t').unwrap_or(next));
        }
        if let (Some(recipe), Some(targets)) = (line.strip_prefix('\t'), &rule) {
            if may_replace_package(recipe) {
                return None;
            }
            let command = recipe.trim_start_matches([' ', '\t', '@', '+', '-']);
            let prefix = recipe.strip_suffix(command)?;
            if prefix.contains('-') || conditionals > 0 {
                continue;
            }
            for (runner, form, name) in chained_uses(command) {
                out.push(Use {
                    dir: String::new(),
                    runner,
                    form,
                    name,
                    place: targets.clone(),
                });
            }
            continue;
        }
        let joined = line.replace("\\\n", " ");
        let code = match joined.split_once('#') {
            Some((before, _)) if before.ends_with('\\') => return None,
            Some((before, _)) => before.trim(),
            None => joined.trim(),
        };
        if code.is_empty() {
            continue;
        }
        if line.starts_with('\t') {
            return None;
        }
        match code.split_whitespace().next()? {
            "ifeq" | "ifneq" | "ifdef" | "ifndef" => {
                conditionals += 1;
                continue;
            }
            "else" if conditionals > 0 => continue,
            "endif" => {
                conditionals = conditionals.checked_sub(1)?;
                continue;
            }
            "include" | "-include" | "sinclude" | "load" | "-load" | "define" | "endef"
            | "else" => return None,
            // Without a value it only names variables.
            "export" | "unexport" if split_operator(code).is_none() => {
                rule = None;
                continue;
            }
            "override" | "export" | "private" if code.contains("define ") => return None,
            _ => {}
        }
        rule = match MakeLine::parse(code)? {
            MakeLine::Assignment { name, value } => {
                let shell = value.rsplit('/').next().unwrap_or(value);
                if name == "SHELL" && !matches!(shell, "sh" | "bash" | "dash") {
                    return None;
                }
                None
            }
            MakeLine::Rule { targets } => {
                let mut names = targets.split_whitespace();
                if names.any(|t| t.trim_start_matches("./") == "package.json") {
                    return None;
                }
                Some(targets.to_string())
            }
        };
    }
    (conditionals == 0).then_some(out)
}

// ---------------------------------------------------------------------------
// Dockerfile

/// A directory in an image: below `/` (base 0), or below one that is not known.
#[derive(Clone, PartialEq, Eq)]
struct ImageDir {
    base: usize,
    /// Its names joined by `/`, `""` for the base itself.
    path: String,
}

impl ImageDir {
    /// What `path` means in this directory; `None` for `..`.
    fn resolve(&self, path: &str) -> Option<Self> {
        let mut out = match path.starts_with('/') {
            true => ImageDir {
                base: 0,
                path: String::new(),
            },
            false => self.clone(),
        };
        for name in path.split('/').filter(|n| !matches!(*n, "" | ".")) {
            if name == ".." {
                return None;
            }
            if !out.path.is_empty() {
                out.path.push('/');
            }
            out.path.push_str(name);
        }
        Some(out)
    }

    /// The directory that holds it, and its name.
    fn split_name(&self) -> (Self, &str) {
        let (parent, name) = self.path.rsplit_once('/').unwrap_or(("", &self.path));
        let parent = ImageDir {
            base: self.base,
            path: parent.to_string(),
        };
        (parent, name)
    }

    fn is_below(&self, dir: &Self) -> bool {
        let rest = self.path.strip_prefix(dir.path.as_str());
        self.base == dir.base
            && rest.is_some_and(|r| !r.is_empty() && (dir.path.is_empty() || r.starts_with('/')))
    }
}

/// What is known of a build stage at one line.
#[derive(Clone)]
struct Stage {
    cwd: ImageDir,
    /// Where the `package.json` of the repository's root is.
    root: Option<ImageDir>,
    /// Whether an instruction may have changed the directory or its files.
    touched: bool,
}

/// What a source of a `COPY` is.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Source {
    /// The root `package.json`, maybe with other files or the whole root.
    Package,
    /// Another file at the root.
    File,
    Other,
}

impl Source {
    fn of(source: &str, add: bool) -> Self {
        const EXTENSIONS: [&str; 17] = [
            "json", "js", "cjs", "mjs", "ts", "cts", "mts", "lock", "lockb", "yaml", "yml", "toml",
            "md", "sh", "npmrc", "yarnrc", "nvmrc",
        ];
        let source = source.trim_start_matches("./").trim_start_matches('/');
        if matches!(source, "" | "." | "package.json" | "package*.json") {
            return Source::Package;
        }
        // `yarn.lock*`: a file that may be missing.
        let name = source.strip_suffix('*').unwrap_or(source);
        let is_file = name
            .rsplit_once('.')
            .is_some_and(|(_, extension)| EXTENSIONS.contains(&extension));
        // `ADD` unpacks archives, whatever they are called.
        if add || !is_file || name.contains(['/', '*', '?']) || name.starts_with("package.json") {
            return Source::Other;
        }
        Source::File
    }
}

impl Stage {
    /// Where the root `package.json` is after a `COPY` or `ADD`; `None` if
    /// that isn't certain.
    fn root_after_copy(&self, args: &str, add: bool) -> Option<ImageDir> {
        if args.contains(['$', '"', '\'', '\\', '[', '`']) || args.contains("://") {
            return None;
        }
        let mut from_elsewhere = false;
        let mut words = args.split_whitespace().peekable();
        while let Some(flag) = words.next_if(|w| w.starts_with("--")) {
            match flag.split_once('=').map_or(flag, |(flag, _)| flag) {
                "--chown" | "--chmod" | "--link" => {}
                "--from" => from_elsewhere = true,
                _ => return None,
            }
        }
        let words: Vec<&str> = words.collect();
        let (dest, sources) = words.split_last()?;
        let to = self.cwd.resolve(dest)?;
        let (parent, name) = to.split_name();
        if from_elsewhere {
            let is_modules = |p: &str| p.trim_end_matches('/').ends_with("node_modules");
            return match sources {
                [source] if is_modules(source) && is_modules(dest) => self.root.clone(),
                _ => None,
            };
        }
        if sources.is_empty()
            || sources.contains(&"..")
            || sources.iter().any(|s| s.contains("../"))
        {
            return None;
        }
        let kinds: Vec<Source> = sources.iter().map(|s| Source::of(s, add)).collect();
        if kinds.contains(&Source::Package) && !kinds.contains(&Source::Other) {
            let whole = |s: &&str| matches!(s.trim_start_matches(['.', '/']), "");
            return match sources {
                [source] if !whole(source) && name == "package.json" => Some(parent),
                // `COPY package.json /app` may write a file `app`.
                [source] if !whole(source) && !dest.ends_with(['/', '.']) && to != self.cwd => None,
                _ => Some(to),
            };
        }
        let root = self.root.as_ref()?;
        let only_files = kinds.iter().all(|k| *k == Source::File) && name != "package.json";
        let elsewhere = to.is_below(root) && (&parent != root || name != "package.json");
        (only_files || elsewhere).then(|| root.clone())
    }

    fn copy(&mut self, args: &str, add: bool) {
        self.root = self.root_after_copy(args, add);
        self.touched = true;
    }

    /// The scripts that a `RUN` runs with the root `package.json`.
    fn run(&mut self, args: &str) -> Vec<(&'static str, &'static str, String)> {
        // Programs that may bring a `package.json`. After a `COPY` of the root
        // one they are taken to be about something else.
        const WRITERS: [&str; 11] = [
            "cp", "create", "curl", "git", "ln", "mv", "npx", "rsync", "tar", "unzip", "wget",
        ];
        let mut mounts_files = false;
        let mut known = true;
        let mut command = args.trim_start();
        while command.starts_with("--") {
            let (flag, rest) = command
                .split_once(char::is_whitespace)
                .unwrap_or((command, ""));
            command = rest.trim_start();
            if let Some(mount) = flag.strip_prefix("--mount=") {
                let kind = mount.split(',').find_map(|o| o.strip_prefix("type="));
                mounts_files |= !matches!(kind, Some("cache" | "secret" | "ssh"));
            } else {
                known &= flag.starts_with("--network=") || flag.starts_with("--security=");
            }
        }
        let writes = |c: &str| {
            c.split(|c: char| !c.is_ascii_alphanumeric())
                .any(|w| WRITERS.contains(&w))
        };
        if mounts_files || may_replace_package(command) || (!self.touched && writes(command)) {
            self.touched = true;
            self.root = None;
        }
        let at_root = !self.touched || self.root.as_ref() == Some(&self.cwd);
        // The JSON form starts with `[`, as does a test.
        if !known || !at_root || command.starts_with('[') {
            return Vec::new();
        }
        chained_uses(command)
    }
}

/// The instructions of a Dockerfile, with continued lines joined. `None` for
/// a heredoc or an `escape` directive.
fn instructions(text: &str) -> Option<Vec<String>> {
    if text.contains("<<") {
        return None;
    }
    let mut out = Vec::new();
    let mut open: Option<String> = None;
    for line in text.trim_start_matches('\u{feff}').lines() {
        let line = line.trim_end();
        let start = line.trim_start();
        if let Some(comment) = start.strip_prefix('#') {
            let directive = comment.split_once('=').map(|(name, _)| name.trim());
            if directive.is_some_and(|name| name.eq_ignore_ascii_case("escape")) {
                return None;
            }
            continue;
        }
        if start.is_empty() {
            continue;
        }
        let mut joined = open.take().unwrap_or_default();
        match trailing_backslashes(line) {
            0 => {
                joined.push_str(line);
                out.push(joined);
            }
            1 => {
                joined.push_str(line.strip_suffix('\\')?);
                open = Some(joined);
            }
            // Versions of Docker read these differently.
            _ => return None,
        }
    }
    out.extend(open);
    Some(out)
}

/// The uses in the `RUN` instructions of a Dockerfile, or `None` if it can't be
/// read with certainty.
fn dockerfile_uses(text: &str) -> Option<Vec<Use>> {
    if names_runner_config(text) {
        return None;
    }
    let mut out = Vec::new();
    // Each stage so far with its name, the current one last.
    let mut stages: Vec<(Option<String>, Stage)> = Vec::new();
    // The last base of an `ImageDir`: each unknown directory is another one.
    let mut unknown = 0;
    for line in instructions(text)? {
        let line = line.trim();
        let (keyword, args) = line.split_once(char::is_whitespace).unwrap_or((line, ""));
        let keyword = keyword.to_ascii_uppercase();
        if keyword == "FROM" {
            unknown += 1;
            let (name, stage) = from(args, &stages, unknown)?;
            stages.push((name, stage));
            continue;
        }
        if keyword == "ARG" {
            continue;
        }
        let number = stages.len();
        let (_, stage) = stages.last_mut()?;
        match keyword.as_str() {
            "RUN" => {
                for (runner, form, name) in stage.run(args) {
                    out.push(Use {
                        dir: String::new(),
                        runner,
                        form,
                        name,
                        place: number.to_string(),
                    });
                }
            }
            "WORKDIR" => {
                let dir = args.trim();
                let plain = dir.starts_with('/') && !dir.contains(['$', '"', '\'', '\\']);
                let absolute = plain.then(|| stage.cwd.resolve(dir)).flatten();
                stage.cwd = absolute.unwrap_or_else(|| {
                    unknown += 1;
                    ImageDir {
                        base: unknown,
                        path: String::new(),
                    }
                });
                stage.touched = true;
            }
            "COPY" | "ADD" => stage.copy(args, keyword == "ADD"),
            "CMD" | "LABEL" | "MAINTAINER" | "EXPOSE" | "ENV" | "ENTRYPOINT" | "VOLUME"
            | "USER" | "STOPSIGNAL" | "HEALTHCHECK" => {}
            _ => return None,
        }
    }
    Some(out)
}

/// The name and the start of the stage that `FROM args` opens, in the unknown
/// directory `base` unless it continues one of `stages`.
fn from(
    args: &str,
    stages: &[(Option<String>, Stage)],
    base: usize,
) -> Option<(Option<String>, Stage)> {
    let words: Vec<&str> = args
        .split_whitespace()
        .skip_while(|w| w.starts_with("--"))
        .collect();
    let (image, name) = match words[..] {
        [image] => (image, None),
        [image, word, name] if word.eq_ignore_ascii_case("as") => {
            (image, Some(name.to_ascii_lowercase()))
        }
        _ => return None,
    };
    let is_image = |name: &Option<String>| {
        name.as_ref()
            .is_some_and(|name| name.eq_ignore_ascii_case(image))
    };
    let stage = match stages.iter().rev().find(|(name, _)| is_image(name)) {
        Some((_, stage)) => stage.clone(),
        None => Stage {
            cwd: ImageDir {
                base,
                path: String::new(),
            },
            root: None,
            // An `onbuild` image copies files.
            touched: image.contains('$') || image.contains("onbuild"),
        },
    };
    Some((name, stage))
}
