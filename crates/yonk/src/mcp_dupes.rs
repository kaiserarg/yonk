//! MCP tool `similar`: drift radar on demand. Before writing a new helper,
//! an agent passes its code (or names an existing function) and gets back
//! the structurally similar functions already in this worktree, the other
//! local worktrees and the local branches, so it can reuse one instead of
//! writing a copy. Same index and matching as `yonk dupes --from-hook`
//! ([`crate::dupes_hook`]). Schema: `docs/mcp.md`.

use std::path::{Path, PathBuf};

use serde_json::{json, Value};
use yonk_core::dupes::scan::{build_index, ScanOptions};
use yonk_core::dupes::{fingerprint_source, DupesOptions, FnPrint, DEFAULT_THRESHOLD};
use yonk_core::parse::names_key;

use crate::dupes_hook::{describe, language, percent, similar_in};
use crate::mcp::Tool;

type ToolResult = std::result::Result<String, String>;

/// Functions of `code` looked up per call.
const MAX_FUNCTIONS: usize = 5;
/// Matches listed per function.
const MAX_MATCHES: usize = 5;

/// The drift radar tool, appended to the MCP registry.
pub fn tools() -> Vec<Tool> {
    vec![Tool {
        name: "similar",
        description: SIMILAR_DESCRIPTION,
        input_schema: similar_schema,
        handler: similar_tool,
    }]
}

// One short sentence: tool definitions load into every session (budget in
// `mcp::tests`). Matching details live in `docs/mcp.md`.
const SIMILAR_DESCRIPTION: &str =
    "Call it before writing a new helper: find similar functions to reuse.";

fn similar_schema() -> Value {
    json!({
        "type": "object",
        "properties": {
            "code": { "type": "string" },
            "path": { "type": "string" },
            "target": { "type": "string" }
        }
    })
}

fn similar_tool(args: &Value) -> ToolResult {
    let threshold = match args.get("threshold") {
        None | Some(Value::Null) => DEFAULT_THRESHOLD,
        Some(v) => v
            .as_f64()
            .filter(|t| (0.0..=1.0).contains(t))
            .ok_or("`threshold` must be a number from 0 to 1")?,
    };
    let opts = DupesOptions {
        threshold,
        ..DupesOptions::default()
    };
    let code = str_arg(args, "code")?;
    let target = str_arg(args, "target")?;
    let (path, prints, wanted) = match (code, target) {
        (Some(_), Some(_)) => return Err("pass either `code` and `path`, or `target`".into()),
        (Some(code), None) => {
            let path = str_arg(args, "path")?
                .filter(|p| !p.is_empty())
                .ok_or("`path` is required with `code`: the file the code will go in")?;
            let prints = fingerprint(&path, &code, &opts)?;
            (path, prints, None)
        }
        (None, Some(target)) => {
            let (path, name) = target
                .rsplit_once("::")
                .filter(|(p, n)| !p.is_empty() && !n.is_empty())
                .ok_or("`target` must be `<path>::<name>`")?;
            let file = resolve(path)?;
            let src =
                std::fs::read_to_string(&file).map_err(|e| format!("cannot read {path}: {e}"))?;
            let prints = fingerprint(path, &src, &opts)?;
            (path.to_owned(), prints, Some(name.to_owned()))
        }
        (None, None) => return Err("pass `code` and `path`, or `target` (`<path>::<name>`)".into()),
    };
    let prints: Vec<FnPrint> = match &wanted {
        Some(name) => {
            let one: Vec<FnPrint> = prints
                .into_iter()
                .filter(|f| names_key(&path, &f.name, name))
                .collect();
            if one.is_empty() {
                return Err(format!(
                    "no function `{name}` of at least {} tokens in {path}: drift radar skips \
                     short functions",
                    opts.min_tokens
                ));
            }
            one
        }
        None if prints.is_empty() => {
            return Ok(format!(
                "no similar function found (no function of at least {} tokens in `code`: \
                 drift radar skips short functions)",
                opts.min_tokens
            ))
        }
        None => prints,
    };

    let file = resolve(&path)?;
    let (repo, rel) = crate::who_hook::locate(&file).map_err(|e| format!("{e:#}"))?;
    let scan = build_index(&ScanOptions {
        repo: repo.top.clone(),
        dupes: opts,
        branches: true,
        cache: true,
        exclude: Default::default(),
    })
    .map_err(|e| format!("drift radar scan failed: {e}"))?;

    let mut out = String::new();
    for f in prints.iter().take(MAX_FUNCTIONS) {
        let mut hits = similar_in(&scan, &f.print, threshold, &rel, &f.name, |_| true);
        if hits.is_empty() {
            continue;
        }
        hits.truncate(MAX_MATCHES);
        out.push_str(&format!("{} ({rel}) is similar to:\n", f.name));
        for h in hits {
            out.push_str(&format!(
                "  {:>4} {}\n",
                percent(h.similarity),
                describe(&h.loc)
            ));
        }
    }
    if out.is_empty() {
        return Ok("no similar function found".into());
    }
    out.push_str("Reuse or import an existing function instead of writing a copy, unless the duplication is intended.\n");
    Ok(out)
}

/// The fingerprinted functions of `src`, in the language of `path`.
fn fingerprint(path: &str, src: &str, opts: &DupesOptions) -> Result<Vec<FnPrint>, String> {
    let lang = language(Path::new(path)).ok_or_else(|| {
        format!("{path}: unsupported language (drift radar reads TypeScript, JavaScript, Python and Go)")
    })?;
    fingerprint_source(lang, src, opts).map_err(|e| format!("{path}: cannot parse: {e}"))
}

/// `path` against the server's working directory.
fn resolve(path: &str) -> Result<PathBuf, String> {
    let p = PathBuf::from(path);
    if p.is_absolute() {
        return Ok(p);
    }
    let cwd = std::env::current_dir().map_err(|e| format!("no working directory: {e}"))?;
    Ok(cwd.join(p))
}

fn str_arg(args: &Value, key: &str) -> Result<Option<String>, String> {
    match args.get(key) {
        None | Some(Value::Null) => Ok(None),
        Some(Value::String(s)) => Ok(Some(s.clone())),
        Some(_) => Err(format!("`{key}` must be a string")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Bad arguments are tool errors, never panics, and are caught before
    /// any repository scan.
    #[test]
    fn bad_arguments_are_errors() {
        let cases = [
            json!({}),
            json!({ "code": "function f() {}" }),
            json!({ "code": 3, "path": "a.ts" }),
            json!({ "code": "x", "path": "a.ts", "target": "a.ts::f" }),
            json!({ "target": "no-separator" }),
            json!({ "target": "a.ts::" }),
            json!({ "code": "x", "path": "a.ts", "threshold": 2 }),
            json!({ "code": "x", "path": "a.ts", "threshold": "high" }),
            json!({ "code": "x", "path": "notes.unknownext" }),
        ];
        for args in cases {
            assert!(similar_tool(&args).is_err(), "{args}");
        }
    }

    #[test]
    fn short_code_finds_nothing_without_scanning() {
        let out =
            similar_tool(&json!({ "code": "function f() { return 1; }", "path": "a.ts" })).unwrap();
        assert!(out.starts_with("no similar function found"), "{out}");
    }

    #[test]
    fn schema_and_description_tell_agents_when_to_call_it() {
        let t = &tools()[0];
        let schema = (t.input_schema)();
        for key in ["code", "path", "target"] {
            assert!(schema["properties"][key].is_object(), "{key}");
        }
        // Unlisted but still read and validated.
        assert!(schema["properties"]["threshold"].is_null());
        let code = "function f() { return 1; }";
        assert!(similar_tool(&json!({"code": code, "path": "a.ts", "threshold": 0.95})).is_ok());
        assert!(similar_tool(&json!({"code": code, "path": "a.ts", "threshold": 2})).is_err());
        assert!(t
            .description
            .contains("Call it before writing a new helper"));
    }

    /// `target` takes a method as the source spells it.
    #[test]
    fn a_quoted_method_is_a_target() {
        let dir = crate::test_support::TempDir::new("mcp-dupes-quoted");
        let git = std::process::Command::new("git")
            .args(["init", "-q"])
            .current_dir(dir.path())
            .status();
        assert!(git.unwrap().success());
        let body = "    const out = [];\n    for (let i = 0; i < xs.length; i += n) {\n      const part = xs.slice(i, i + n);\n      if (part.length > 0) {\n        out.push(part);\n      }\n    }\n    return out;\n";
        let src = format!("class C {{\n  'k'(xs, n) {{\n{body}  }}\n}}\n");
        let file = dir.path().join("a.ts");
        std::fs::write(&file, src).unwrap();
        for name in ["C.k", "C.'k'", "C[\"k\"]"] {
            let target = format!("{}::{name}", file.display());
            let out = similar_tool(&json!({ "target": target }));
            assert!(out.is_ok(), "{name}: {out:?}");
        }
        let target = format!("{}::C.'j'", file.display());
        assert!(similar_tool(&json!({ "target": target })).is_err());
    }
}
