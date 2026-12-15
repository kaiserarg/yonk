//! Project manifests that change how a file names another module, read from
//! the files [`super::plan`] gets:
//! - `tsconfig.json` / `jsconfig.json` `compilerOptions.paths` and `baseUrl`,
//!   so `import {foo} from '@/lib'` is followed, with `extends` and project
//!   `references` followed (see [`tsconfig`]);
//! - `Cargo.toml` `[lib] name` / `[package] name`, so a renamed library and
//!   a package at the repository root are reached by their real crate name;
//! - `go.mod` `module`, so Go imports match the package's exact import path
//!   (a root-level package included) instead of a path suffix.
//!
//! Every resolver is best effort and errs toward "not found": a manifest
//! that does not parse is ignored, which leaves the scanner's own
//! file-path rules (and its refusals) in charge.

use std::collections::HashSet;

use super::scan::{dir_of, join};
use super::SourceFile;

#[path = "tsconfig.rs"]
mod tsconfig;
pub(crate) use tsconfig::linked_configs;
use tsconfig::TsConfig;

/// The manifests of the repository, as far as the refactor scanners need
/// them. [`Project::default`] (no manifests) is what a merge replay uses.
#[derive(Debug, Default, Clone)]
pub(crate) struct Project {
    tsconfigs: Vec<TsConfig>,
    /// Module keys ([`module_key`]) of the JavaScript-family files plan
    /// sees, so a path alias resolves to the first substitution that exists.
    ecma_modules: HashSet<String>,
    /// Package directory (`""` at the root) and its library's crate name,
    /// `None` when its `Cargo.toml` names no package (a virtual workspace).
    crates: Vec<(String, Option<String>)>,
    /// Module root directory and its module path.
    go_modules: Vec<(String, String)>,
}

impl Project {
    pub(crate) fn from_files(files: &[SourceFile]) -> Project {
        let mut p = Project {
            tsconfigs: tsconfig::load(files),
            ..Project::default()
        };
        for f in files {
            let dir = dir_of(f.path);
            match f.path.rsplit('/').next().unwrap_or(f.path) {
                "Cargo.toml" => p.crates.push((dir.to_string(), cargo_crate_name(f.text))),
                "go.mod" => {
                    if let Some(m) = go_module(f.text) {
                        p.go_modules.push((dir.to_string(), m));
                    }
                }
                _ => {}
            }
        }
        if !p.tsconfigs.is_empty() {
            p.ecma_modules = files
                .iter()
                .filter(|f| super::ecma::is_ecma_path(f.path))
                .flat_map(|f| {
                    let key = module_key(f.path);
                    let dir = key
                        .strip_suffix("/index")
                        .or((key == "index").then_some(""))
                        .map(str::to_string);
                    std::iter::once(key.to_string()).chain(dir)
                })
                .collect();
        }
        p
    }

    /// The files a bare (non-relative) specifier written in `importer` may
    /// name through the nearest `tsconfig.json` / `jsconfig.json`, as
    /// repository paths (extension optional): the first `paths`
    /// substitution that exists, else `baseUrl/spec` if it exists.
    pub(crate) fn ts_resolve(&self, importer: &str, spec: &str) -> Option<String> {
        let tc = self.tsconfig_for(importer)?;
        let exists = |cand: &String| self.ecma_modules.contains(module_key(cand));
        // TypeScript picks the matching pattern with the longest prefix
        // (an exact pattern beats every wildcard).
        let mut best: Option<(usize, &str, &[tsconfig::Substitution])> = None;
        for (pat, subs) in &tc.paths {
            let (rank, star) = match pat.split_once('*') {
                None if pat == spec => (usize::MAX, ""),
                None => continue,
                Some((pre, suf)) => {
                    if spec.len() < pre.len() + suf.len()
                        || !spec.starts_with(pre)
                        || !spec.ends_with(suf)
                    {
                        continue;
                    }
                    (pre.len(), &spec[pre.len()..spec.len() - suf.len()])
                }
            };
            if best.map_or(true, |(r, _, _)| rank > r) {
                best = Some((rank, star, subs));
            }
        }
        if let Some((_, star, subs)) = best {
            let found = subs
                .iter()
                .filter_map(|(root, s)| join(root, &s.replacen('*', star, 1)))
                .find(exists);
            if found.is_some() {
                return found;
            }
        }
        let base = tc.base_url.as_deref()?;
        join(base, spec).filter(exists)
    }

    /// The config tsc would use for the importer: the nearest
    /// `tsconfig.json` / `jsconfig.json` at or above its directory if that
    /// project takes the file in (`files` / `include` / `exclude`), else
    /// the first project its `references` reach (breadth first) that does,
    /// as in a solution-style config. If none does, the nearest config.
    fn tsconfig_for(&self, importer: &str) -> Option<&TsConfig> {
        let nearest = self
            .tsconfigs
            .iter()
            .filter(|tc| tc.discoverable && is_within(dir_of(importer), &tc.dir))
            .max_by_key(|tc| (tc.dir.len(), tc.ts))?;
        if nearest.owns(importer) {
            return Some(nearest);
        }
        let mut queue = vec![nearest];
        let mut i = 0;
        while i < queue.len() && i < tsconfig::MAX_REFERENCED {
            let tc = queue[i];
            i += 1;
            if i > 1 && tc.owns(importer) {
                return Some(tc);
            }
            for r in &tc.references {
                if let Some(next) = self.tsconfigs.iter().find(|t| &t.path == r) {
                    if !queue.iter().any(|q| q.path == next.path) {
                        queue.push(next);
                    }
                }
            }
        }
        Some(nearest)
    }

    /// The library crate name of the package in `root` (its directory):
    /// `Some(None)` when its `Cargo.toml` was seen but names no package,
    /// `None` when no `Cargo.toml` there was seen at all.
    pub(crate) fn crate_name(&self, root: &str) -> Option<Option<&str>> {
        self.crates
            .iter()
            .find(|(dir, _)| dir == root)
            .map(|(_, name)| name.as_deref())
    }

    /// The exact Go import path of the package in `dir`, from the nearest
    /// `go.mod` at or above it.
    pub(crate) fn go_import_path(&self, dir: &str) -> Option<String> {
        let (root, module) = self
            .go_modules
            .iter()
            .filter(|(root, _)| is_within(dir, root))
            .max_by_key(|(root, _)| root.len())?;
        let rel = dir[root.len()..].trim_start_matches('/');
        Some(if rel.is_empty() {
            module.clone()
        } else {
            format!("{module}/{rel}")
        })
    }
}

/// `dir` is `root` or below it (both `/`-separated, `""` is the root).
fn is_within(dir: &str, root: &str) -> bool {
    root.is_empty()
        || dir == root
        || dir
            .strip_prefix(root)
            .is_some_and(|rest| rest.starts_with('/'))
}

/// A JavaScript-family path without its extension.
fn module_key(path: &str) -> &str {
    super::ecma::stem(path)
}

/// JSON with comments and trailing commas (what `tsc` accepts) to JSON.
pub(super) fn strip_jsonc(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut chars = text.chars().peekable();
    let mut in_str = false;
    let mut escaped = false;
    while let Some(c) = chars.next() {
        if in_str {
            out.push(c);
            if escaped {
                escaped = false;
            } else if c == '\\' {
                escaped = true;
            } else if c == '"' {
                in_str = false;
            }
            continue;
        }
        match c {
            '"' => {
                in_str = true;
                out.push(c);
            }
            '/' if chars.peek() == Some(&'/') => {
                for c in chars.by_ref() {
                    if c == '\n' {
                        out.push('\n');
                        break;
                    }
                }
            }
            '/' if chars.peek() == Some(&'*') => {
                chars.next();
                let mut prev = ' ';
                for c in chars.by_ref() {
                    if prev == '*' && c == '/' {
                        break;
                    }
                    prev = c;
                }
                out.push(' ');
            }
            '}' | ']' => {
                let kept = out.trim_end().len();
                if out[..kept].ends_with(',') {
                    out.truncate(kept - 1);
                }
                out.push(c);
            }
            _ => out.push(c),
        }
    }
    out
}

/// The library crate name a `Cargo.toml` gives: `[lib] name`, else
/// `[package] name` with `-` read as `_`. A small line reader: enough for
/// the `name = "..."` keys Cargo writes, without a TOML dependency.
fn cargo_crate_name(text: &str) -> Option<String> {
    let mut section = String::new();
    let mut package = None;
    let mut lib = None;
    for line in text.lines() {
        let line = line.trim();
        if let Some(rest) = line.strip_prefix('[') {
            section = rest.split(']').next().unwrap_or("").trim().to_string();
            continue;
        }
        let Some(value) = toml_string_value(line, "name") else {
            continue;
        };
        match section.as_str() {
            "package" => package = Some(value),
            "lib" => lib = Some(value),
            _ => {}
        }
    }
    let name = lib.or(package)?.replace('-', "_");
    super::is_ident(&name).then_some(name)
}

/// `key = "value"` (or `'value'`) on one line: the value.
fn toml_string_value(line: &str, key: &str) -> Option<String> {
    let rest = line.strip_prefix(key)?.trim_start();
    let rest = rest.strip_prefix('=')?.trim_start();
    let quote = rest.chars().next().filter(|c| *c == '"' || *c == '\'')?;
    let body = &rest[1..];
    let end = body.find(quote)?;
    let value = &body[..end];
    (!value.contains('\\')).then(|| value.to_string())
}

/// The module path of a `go.mod`.
fn go_module(text: &str) -> Option<String> {
    for line in text.lines() {
        let line = line.split("//").next().unwrap_or("").trim();
        let Some(rest) = line.strip_prefix("module") else {
            continue;
        };
        if !rest.starts_with(|c: char| c.is_whitespace() || c == '"' || c == '`') {
            continue;
        }
        let m = rest.trim().trim_matches(|c| c == '"' || c == '`');
        return (!m.is_empty() && !m.contains(char::is_whitespace)).then(|| m.to_string());
    }
    None
}

#[cfg(test)]
#[path = "project_tests.rs"]
mod tests;
