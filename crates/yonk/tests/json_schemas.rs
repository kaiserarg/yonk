//! The published JSON Schemas (`schemas/<command>.schema.json`) against what
//! the built binary prints (bead yonk-dff.17).
//!
//! - `every_json_command_has_schema` walks `yonk --help` (and each
//!   subcommand's help) for every command with a `--json` flag and fails when
//!   one has no schema file, or a schema file has no command and is not one
//!   of [`EXTRA_DOCUMENTS`].
//! - `json_outputs_match_schemas` runs each of those commands with `--json`
//!   in a temp git repo built here and validates every document against its
//!   schema; it fails if a command was not exercised.
//!
//! Validation uses the small JSON Schema (2020-12) subset below instead of a
//! validator crate: the schemas only use the keywords in [`KEYWORDS`], and
//! `schemas_use_only_supported_keywords` keeps it that way, so no keyword is
//! silently ignored. Offline: no network, only `git` and the binary.

#[path = "../src/test_support.rs"]
mod test_support;

use std::collections::{BTreeMap, BTreeSet};
use std::path::PathBuf;
use std::process::{Command, Output};

use serde_json::{json, Value};

// ---------------------------------------------------------------------------
// Schema files.

fn schema_dir() -> PathBuf {
    test_support::manifest_dir().join("../../schemas")
}

/// Every `schemas/*.schema.json`, by name (`bench-compare`, `merge`, ...).
fn schemas() -> BTreeMap<String, Value> {
    let mut out = BTreeMap::new();
    let dir = schema_dir();
    for entry in std::fs::read_dir(&dir).unwrap_or_else(|e| panic!("{}: {e}", dir.display())) {
        let path = entry.unwrap().path();
        let file = path.file_name().unwrap().to_string_lossy().into_owned();
        let Some(name) = file.strip_suffix(".schema.json") else {
            continue;
        };
        let text = std::fs::read_to_string(&path).unwrap();
        let v: Value =
            serde_json::from_str(&text).unwrap_or_else(|e| panic!("{file} is not JSON: {e}"));
        out.insert(name.to_string(), v);
    }
    out
}

/// The schema file name for a command path: `bench compare` -> `bench-compare`.
fn schema_name(cmd: &[String]) -> String {
    cmd.join("-")
}

// ---------------------------------------------------------------------------
// Commands with --json, from the CLI's own help.

fn yonk_help(args: &[String]) -> String {
    let o = Command::new(env!("CARGO_BIN_EXE_yonk"))
        .args(args)
        .arg("--help")
        .output()
        .expect("run yonk --help");
    assert!(o.status.success(), "yonk {args:?} --help failed");
    String::from_utf8_lossy(&o.stdout).into_owned()
}

/// Whether a help text lists a `--json` option (not just mentions it).
fn has_json_flag(help: &str) -> bool {
    help.lines().any(|l| {
        let t = l.trim_start();
        t.starts_with("--json ") || t == "--json" || t.contains(", --json")
    })
}

/// Subcommand names listed under `Commands:` (without `help`).
fn subcommands(help: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut in_section = false;
    for line in help.lines() {
        if line.starts_with("Commands:") {
            in_section = true;
            continue;
        }
        if in_section {
            if !line.starts_with("  ") {
                break;
            }
            // Wrapped description lines are indented further than names.
            if line.starts_with("   ") {
                continue;
            }
            if let Some(name) = line.split_whitespace().next() {
                if name != "help" {
                    out.push(name.to_string());
                }
            }
        }
    }
    out
}

/// Every command path whose help lists `--json`, e.g. `["bench", "compare"]`.
fn json_commands() -> BTreeSet<Vec<String>> {
    let mut out = BTreeSet::new();
    let mut stack: Vec<Vec<String>> = vec![Vec::new()];
    while let Some(cmd) = stack.pop() {
        let help = yonk_help(&cmd);
        if !cmd.is_empty() && has_json_flag(&help) {
            out.insert(cmd.clone());
        }
        for sub in subcommands(&help) {
            let mut next = cmd.clone();
            next.push(sub);
            stack.push(next);
        }
    }
    out
}

/// Documents a command prints besides its own `schemas/<command>.schema.json`:
/// each one's schema name and the arguments that print it, which
/// `json_outputs_match_schemas` runs.
const EXTRA_DOCUMENTS: &[(&str, &[&str])] = &[
    ("check-history", &["check", "--history", "2", "--json"]),
    (
        "policy-history",
        &[
            "policy",
            "check",
            "--base",
            "HEAD",
            "--history",
            "2",
            "--json",
        ],
    ),
];

/// The schema names that are neither a command's nor an extra document's.
fn orphan_schemas<'a>(have: &'a BTreeSet<String>, commands: &BTreeSet<String>) -> Vec<&'a String> {
    have.iter()
        .filter(|n| !commands.contains(*n))
        .filter(|n| !EXTRA_DOCUMENTS.iter().any(|(extra, _)| extra == n))
        .collect()
}

#[test]
fn a_schema_for_nothing_is_an_orphan() {
    let commands = BTreeSet::from(["check".to_string()]);
    let have = ["check", "check-history", "check-histroy", "nothing"]
        .map(str::to_string)
        .into();
    assert_eq!(
        orphan_schemas(&have, &commands),
        ["check-histroy", "nothing"]
    );
}

#[test]
fn every_json_command_has_schema() {
    let commands = json_commands();
    // Sanity: the walk sees the commands this bead was written against.
    for known in [
        "merge",
        "claim",
        "who",
        "stats",
        "bench-compare",
        "queue-status",
    ] {
        assert!(
            commands.iter().any(|c| schema_name(c) == known),
            "help walk missed `{known}`: {commands:?}"
        );
    }
    let schemas = schemas();
    let wanted: BTreeSet<String> = commands.iter().map(|c| schema_name(c)).collect();
    let have: BTreeSet<String> = schemas.keys().cloned().collect();
    let missing: Vec<_> = wanted.difference(&have).collect();
    assert!(
        missing.is_empty(),
        "commands with --json but no schemas/<name>.schema.json: {missing:?}"
    );
    let orphans = orphan_schemas(&have, &wanted);
    assert!(
        orphans.is_empty(),
        "schemas/ files for no command with --json and not in EXTRA_DOCUMENTS: {orphans:?}"
    );
    for (name, _) in EXTRA_DOCUMENTS {
        assert!(have.contains(*name), "no schemas/{name}.schema.json");
        assert!(!wanted.contains(*name), "{name} is a command's own schema");
    }
    for (name, s) in &schemas {
        let version = s["schema_version"]
            .as_u64()
            .unwrap_or_else(|| panic!("{name}: no integer schema_version"));
        assert!(version >= 1, "{name}: schema_version {version}");
        assert_eq!(
            s["$schema"], "https://json-schema.org/draft/2020-12/schema",
            "{name}"
        );
        assert!(
            s["title"].is_string() && s["description"].is_string(),
            "{name}"
        );
        // A document's own version field, when it has one, is pinned to it.
        for field in ["schema_version", "version"] {
            if let Some(c) = s["properties"][field].get("const") {
                assert_eq!(c.as_u64(), Some(version), "{name}: {field}");
            }
        }
        if let Some(c) = s["properties"]["schema"].get("const") {
            assert_eq!(c, &json!(format!("yonk/{name}")), "{name}");
        }
    }
}

/// Every schema, and each `oneOf` shape of one, requires the envelope:
/// `schema` pinned to `yonk/<name>` and `schema_version` to the schema's own
/// version (bead yonk-4x6b).
#[test]
fn every_schema_requires_the_envelope() {
    for (name, s) in &schemas() {
        let version = s["schema_version"].as_u64().unwrap();
        let shapes: Vec<&Value> = match s.get("oneOf").and_then(Value::as_array) {
            Some(alts) => alts
                .iter()
                .map(|a| match a["$ref"].as_str() {
                    Some(r) => {
                        let key = r.strip_prefix("#/$defs/").expect("local $ref");
                        &s["$defs"][key]
                    }
                    None => a,
                })
                .collect(),
            None => vec![s],
        };
        for shape in shapes {
            let required: Vec<&str> = shape["required"]
                .as_array()
                .unwrap_or_else(|| panic!("{name}: no `required`"))
                .iter()
                .filter_map(Value::as_str)
                .collect();
            assert!(
                required.contains(&"schema") && required.contains(&"schema_version"),
                "{name}: envelope not required: {required:?}"
            );
            let props = &shape["properties"];
            assert_eq!(
                props["schema"]["const"],
                json!(format!("yonk/{name}")),
                "{name}"
            );
            assert_eq!(
                props["schema_version"]["const"].as_u64(),
                Some(version),
                "{name}"
            );
        }
    }
}

// ---------------------------------------------------------------------------
// A small JSON Schema validator: the keywords below, nothing else.

const KEYWORDS: &[&str] = &[
    "$schema",
    "$defs",
    "$ref",
    "title",
    "description",
    "schema_version",
    "type",
    "properties",
    "required",
    "additionalProperties",
    "items",
    "maxItems",
    "enum",
    "const",
    "minimum",
    "oneOf",
];

/// Errors (as `<json path>: <reason>`) of `inst` against `schema`; `root`
/// resolves `#/$defs/...` references.
fn validate(root: &Value, schema: &Value, inst: &Value, at: &str, errs: &mut Vec<String>) {
    let Some(s) = schema.as_object() else {
        if schema == &Value::Bool(false) {
            errs.push(format!("{at}: not allowed"));
        }
        return;
    };
    if let Some(r) = s.get("$ref").and_then(Value::as_str) {
        let target = r
            .strip_prefix("#/$defs/")
            .and_then(|name| root["$defs"].get(name))
            .unwrap_or_else(|| panic!("unresolved $ref {r}"));
        validate(root, target, inst, at, errs);
    }
    if let Some(t) = s.get("type") {
        let types: Vec<&str> = match t {
            Value::String(t) => vec![t.as_str()],
            Value::Array(ts) => ts.iter().filter_map(Value::as_str).collect(),
            _ => panic!("bad type {t}"),
        };
        if !types.iter().any(|t| is_type(inst, t)) {
            errs.push(format!("{at}: {inst} is not of type {t}"));
        }
    }
    if let Some(c) = s.get("const") {
        if c != inst {
            errs.push(format!("{at}: {inst} is not {c}"));
        }
    }
    if let Some(Value::Array(options)) = s.get("enum") {
        if !options.contains(inst) {
            errs.push(format!("{at}: {inst} is not one of {options:?}"));
        }
    }
    if let (Some(min), Some(n)) = (s.get("minimum").and_then(Value::as_f64), inst.as_f64()) {
        if n < min {
            errs.push(format!("{at}: {n} < minimum {min}"));
        }
    }
    if let Some(Value::Array(options)) = s.get("oneOf") {
        let passing = options
            .iter()
            .filter(|o| {
                let mut e = Vec::new();
                validate(root, o, inst, at, &mut e);
                e.is_empty()
            })
            .count();
        if passing != 1 {
            errs.push(format!("{at}: matches {passing} of oneOf, want exactly 1"));
        }
    }
    if let Some(obj) = inst.as_object() {
        if let Some(Value::Array(req)) = s.get("required") {
            for k in req.iter().filter_map(Value::as_str) {
                if !obj.contains_key(k) {
                    errs.push(format!("{at}: missing required `{k}`"));
                }
            }
        }
        let props = s.get("properties").and_then(Value::as_object);
        for (k, v) in obj {
            let here = format!("{at}.{k}");
            match props.and_then(|p| p.get(k)) {
                Some(ps) => validate(root, ps, v, &here, errs),
                None => match s.get("additionalProperties") {
                    Some(Value::Bool(false)) => {
                        errs.push(format!("{at}: unexpected property `{k}`"))
                    }
                    Some(extra) => validate(root, extra, v, &here, errs),
                    None => {}
                },
            }
        }
    }
    if let Some(arr) = inst.as_array() {
        if let Some(max) = s.get("maxItems").and_then(Value::as_u64) {
            if arr.len() as u64 > max {
                errs.push(format!("{at}: {} items > maxItems {max}", arr.len()));
            }
        }
        if let Some(items) = s.get("items") {
            for (i, v) in arr.iter().enumerate() {
                validate(root, items, v, &format!("{at}[{i}]"), errs);
            }
        }
    }
}

fn is_type(v: &Value, t: &str) -> bool {
    match t {
        "null" => v.is_null(),
        "boolean" => v.is_boolean(),
        "string" => v.is_string(),
        "array" => v.is_array(),
        "object" => v.is_object(),
        "number" => v.is_number(),
        "integer" => v.is_u64() || v.is_i64() || v.as_f64().is_some_and(|f| f.fract() == 0.0),
        other => panic!("unknown type {other}"),
    }
}

fn errors(schema: &Value, doc: &Value) -> Vec<String> {
    let mut errs = Vec::new();
    validate(schema, schema, doc, "$", &mut errs);
    errs
}

/// Every keyword used in a schema node (recursing into sub-schemas).
fn keywords(node: &Value, out: &mut BTreeSet<String>) {
    let Some(obj) = node.as_object() else { return };
    for (k, v) in obj {
        out.insert(k.clone());
        match k.as_str() {
            "properties" | "$defs" => {
                for sub in v.as_object().into_iter().flat_map(|m| m.values()) {
                    keywords(sub, out);
                }
            }
            "oneOf" => {
                for sub in v.as_array().into_iter().flatten() {
                    keywords(sub, out);
                }
            }
            "items" | "additionalProperties" => keywords(v, out),
            _ => {}
        }
    }
}

#[test]
fn schemas_use_only_supported_keywords() {
    for (name, s) in schemas() {
        let mut used = BTreeSet::new();
        keywords(&s, &mut used);
        let unknown: Vec<_> = used
            .iter()
            .filter(|k| !KEYWORDS.contains(&k.as_str()))
            .collect();
        assert!(
            unknown.is_empty(),
            "{name}: keywords the test validator does not check: {unknown:?}"
        );
    }
}

#[test]
fn validator_rejects_what_it_should() {
    let schema = json!({
        "type": "object",
        "required": ["a", "k"],
        "additionalProperties": false,
        "properties": {
            "a": { "type": "integer", "minimum": 0 },
            "k": { "enum": ["x", null] },
            "c": { "const": 1 },
            "l": { "type": "array", "maxItems": 1, "items": { "$ref": "#/$defs/s" } },
            "o": { "oneOf": [{ "type": "null" }, { "type": "string" }] },
            "m": { "type": "object", "additionalProperties": { "type": "boolean" } }
        },
        "$defs": { "s": { "type": "string" } }
    });
    let good = json!({ "a": 1, "k": null, "c": 1, "l": ["s"], "o": "x", "m": { "q": true } });
    assert_eq!(errors(&schema, &good), Vec::<String>::new());
    let cases = [
        json!({ "k": "x" }),
        json!({ "a": -1, "k": "x" }),
        json!({ "a": 1.5, "k": "x" }),
        json!({ "a": "1", "k": "x" }),
        json!({ "a": 1, "k": "y" }),
        json!({ "a": 1, "k": "x", "extra": 0 }),
        json!({ "a": 1, "k": "x", "c": 2 }),
        json!({ "a": 1, "k": "x", "l": [1] }),
        json!({ "a": 1, "k": "x", "l": ["a", "b"] }),
        json!({ "a": 1, "k": "x", "o": 3 }),
        json!({ "a": 1, "k": "x", "m": { "q": 1 } }),
    ];
    for bad in cases {
        assert!(!errors(&schema, &bad).is_empty(), "accepted {bad}");
    }
}

// ---------------------------------------------------------------------------
// A fixture repo and the commands run in it.

struct Repo(PathBuf);

impl Repo {
    fn new() -> Self {
        Self::named("main")
    }

    /// A repo of its own, so tests running in parallel don't share one.
    fn named(tag: &str) -> Self {
        let dir =
            std::env::temp_dir().join(format!("yonk-json-schemas-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let repo = Repo(dir);
        repo.git(&["init", "-q"]);
        repo.git(&["symbolic-ref", "HEAD", "refs/heads/main"]);
        repo
    }

    fn cmd(&self, program: &str) -> Command {
        let mut c = Command::new(program);
        c.current_dir(&self.0)
            .env_remove("GIT_DIR")
            .env_remove("GIT_COMMON_DIR")
            .env_remove("GIT_WORK_TREE")
            .env_remove("GIT_INDEX_FILE")
            .env_remove("YONK_AGENT")
            .env_remove("YONK_AGENT_ID")
            .env_remove("YONK_STATS")
            .env("YONK_DOCKER", self.0.join("m/fake-docker"))
            // Never read the real per-user port registry.
            .env("YONK_ENV_REGISTRY", self.0.join("m/env-ports.json"))
            .env(
                "GIT_CEILING_DIRECTORIES",
                self.0.parent().unwrap_or(&self.0),
            )
            .env("GIT_AUTHOR_NAME", "Test")
            .env("GIT_AUTHOR_EMAIL", "test@example.com")
            .env("GIT_COMMITTER_NAME", "Test")
            .env("GIT_COMMITTER_EMAIL", "test@example.com");
        c
    }

    fn git(&self, args: &[&str]) {
        let o = self
            .cmd("git")
            .args(["-c", "commit.gpgsign=false"])
            .args(args)
            .output()
            .expect("git is installed");
        assert!(
            o.status.success(),
            "git {args:?}: {}",
            String::from_utf8_lossy(&o.stderr)
        );
    }

    fn write(&self, name: &str, text: &str) {
        let path = self.0.join(name);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, text).unwrap();
    }

    fn commit(&self, msg: &str) {
        self.git(&["add", "-A"]);
        self.git(&["commit", "-q", "-m", msg]);
    }

    fn yonk(&self, args: &[&str]) -> Output {
        self.cmd(env!("CARGO_BIN_EXE_yonk"))
            .env("YONK_QUEUE_OUTAGE_WAIT", "0")
            .args(args)
            .output()
            .expect("run yonk")
    }
}

impl Drop for Repo {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

const APP: &str = "\
def greet(name):
    return \"hi \" + name


def total(xs):
    return sum(xs)


class Cart:
    def add(self, x):
        return greet(x)
";

/// History: `main` and `feature` both edit `src/app.py` (different
/// functions) and are merged; `other` and `clash` branch off main after it,
/// `other` cleanly, `clash` conflicting with main on `total`.
fn fixture() -> Repo {
    let r = Repo::new();
    r.write("src/app.py", APP);
    r.write(
        "tests/test_app.py",
        "from src.app import total\n\n\ndef test_total():\n    assert total([1]) == 1\n",
    );
    r.write("notes.txt", "notes\n");
    r.commit("base");
    r.git(&["checkout", "-q", "-b", "feature"]);
    r.write("src/app.py", &APP.replace("\"hi \"", "\"hello \""));
    r.commit("feat: greet\n\nBead: yonk-test.1");
    r.git(&["checkout", "-q", "main"]);
    r.write("src/app.py", &APP.replace("sum(xs)", "sum(xs) + 0"));
    r.commit("fix: total");
    r.git(&["merge", "-q", "--no-edit", "feature"]);
    let merged = std::fs::read_to_string(r.0.join("src/app.py")).unwrap();
    r.git(&["checkout", "-q", "-b", "other"]);
    r.write(
        "src/app.py",
        &merged.replace("return greet(x)", "return greet(x) or x"),
    );
    r.commit("other: Cart.add");
    r.git(&["checkout", "-q", "main"]);
    r.git(&["checkout", "-q", "-b", "clash"]);
    r.write("src/app.py", &merged.replace("sum(xs) + 0", "sum(xs) + 1"));
    r.commit("clash: total");
    r.git(&["checkout", "-q", "main"]);
    r.write("src/app.py", &merged.replace("sum(xs) + 0", "sum(xs) + 2"));
    r.commit("main: total again");
    r
}

/// One `--json` run: the schema it must match, its arguments, the exit
/// codes it may end with.
struct Case {
    schema: &'static str,
    args: Vec<String>,
    exits: &'static [i32],
}

fn case(schema: &'static str, args: &[&str], exits: &'static [i32]) -> Case {
    Case {
        schema,
        args: args.iter().map(|s| s.to_string()).collect(),
        exits,
    }
}

#[test]
fn json_outputs_match_schemas() {
    let repo = fixture();
    let schemas = schemas();
    let compare = test_support::manifest_dir().join("tests/fixtures/bench-compare");
    let fx = |name: &str| compare.join(name).to_string_lossy().into_owned();

    // Inputs for `yonk merge` and the policy file.
    let base =
        "def a():\n    x = 1\n    y = 2\n    z = 3\n    return x\n\n\ndef b():\n    return 2\n";
    repo.write("m/base.py", base);
    repo.write("m/ours.py", &base.replace("x = 1", "x = 10"));
    repo.write(
        "m/theirs.py",
        &base
            .replace("z = 3", "z = 30")
            .replace("return 2", "return 20"),
    );
    repo.write("m/base", "a\nb\nc\n");
    repo.write("m/ours", "x\nb\nc\n");
    repo.write("m/theirs", "y\nb\nc\n");
    // A repository of its own for `yonk ci`: a config and one commit.
    repo.write(
        "m/ci/.yonk/ci.toml",
        "main = \"main\"\n[[step]]\nkind = \"check\"\n[[step]]\nkind = \"queue\"\n",
    );
    for args in [
        &["-C", "m/ci", "init", "-q", "-b", "main"][..],
        &["-C", "m/ci", "add", "-A"],
        &["-C", "m/ci", "commit", "-q", "-m", "ci"],
    ] {
        repo.git(args);
    }
    let policy = repo.0.join("m/policy.json");
    std::fs::write(
        &policy,
        r#"{ "rules": [
          { "name": "app-review", "effect": "review", "paths": ["src/"], "message": "review src" },
          { "name": "no-tests", "effect": "deny", "paths": ["tests/"] }
        ] }"#,
    )
    .unwrap();
    let policy = policy.to_string_lossy().into_owned();
    let ci_history = repo.0.join("m/ci-history.json");
    std::fs::write(
        &ci_history,
        r#"{ "days": 14, "files": {}, "runs": [{ "id": 1, "workflow": ".github/workflows/ci.yml", "event": "push",
             "commit": "a", "end": "passed", "started": 100, "ended": 200 }],
             "jobs": [{ "run": 1, "workflow": ".github/workflows/ci.yml", "seconds": 90, "rate": 0.006 }],
             "sampled": [[1, ".github/workflows/ci.yml"]] }"#,
    )
    .unwrap();
    let ci_history = ci_history.to_string_lossy().into_owned();
    // `yonk env up` asks `docker compose config` for the compose model; a
    // stand-in `docker` (via `$YONK_DOCKER`) prints one, so no Docker needed.
    repo.write("compose.yaml", "services: {}\n");
    repo.write(
        "m/fake-docker",
        "#!/bin/sh\nprintf '%s' '{\"services\":{\"web\":{\"image\":\"web\",\"ports\":[{\"target\":80,\"published\":\"8080\",\"protocol\":\"tcp\"}]},\"db\":{\"image\":\"db\",\"ports\":[{\"target\":5432,\"protocol\":\"tcp\"}]}}}'\n",
    );
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let script = repo.0.join("m/fake-docker");
        std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755)).unwrap();
    }

    // A remote for `yonk sync`/`yonk land` dry runs (never contacted).
    repo.git(&[
        "remote",
        "add",
        "origin",
        "../yonk-json-schemas-no-such-remote.git",
    ]);
    // `yonk edit` works on its own file, so the cases above see the fixture as built.
    std::fs::write(
        repo.0.join("m/edit.py"),
        "def a():\n    return 1\n\n\ndef b():\n    return 2\n",
    )
    .unwrap();

    // `yonk plan` (bead yonk-dff.12): two tasks on `total`, one vague.
    repo.write(
        "m/tasks.json",
        r#"[{"title": "Speed up total", "symbols": ["total"]},
            {"title": "Fix rounding", "paths": ["src/app.py"]},
            {"title": "Something vague"}]"#,
    );

    let cases = vec![
        case("plan", &["plan", "--json", "--tasks", "m/tasks.json"], &[0]),
        // doctor (bead yonk-w3d): this repo has no merge driver, so it fails.
        case("doctor", &["doctor", "--json"], &[0, 1]),
        // sync and land (bead yonk-5ns.7): a plan, and a refusal (land on main).
        case("sync", &["sync", "--json", "--dry-run"], &[0]),
        case("land", &["land", "--json", "--dry-run"], &[2]),
        // The remote doesn't exist: the fetch fails (crates/yonk/tests/sync_pr_cli.rs runs the rest).
        case("sync-pr", &["sync-pr", "feature", "--json"], &[2]),
        // restack (bead yonk-dff.13): a plan, then a real conflict (`clash`
        // and main both changed `total`), which leaves `clash` untouched.
        case(
            "restack",
            &["restack", "--json", "--dry-run", "other", "clash"],
            &[0],
        ),
        case("restack", &["restack", "--json", "clash"], &[1]),
        // merge: an entity merge with a finding, then a line-level conflict.
        case(
            "merge",
            &[
                "merge",
                "--json",
                "-o",
                "m/out.py",
                "m/base.py",
                "m/ours.py",
                "m/theirs.py",
                "src/m.py",
            ],
            &[0],
        ),
        case(
            "merge",
            &[
                "merge",
                "--json",
                "m/base",
                "m/ours",
                "m/theirs",
                "notes.txt",
            ],
            &[1],
        ),
        // Claims: claim, an overlapping claim, who, radar on a claim, release.
        case(
            "claim",
            &["claim", "--json", "--agent", "alice", "src/app.py::total"],
            &[0],
        ),
        case(
            "claim",
            &["claim", "--json", "--agent", "bob", "src/app.py"],
            &[4],
        ),
        case("who", &["who", "--json"], &[0]),
        case("who", &["who", "--json", "src/app.py::total"], &[0]),
        case(
            "radar",
            &["radar", "--json", "--agent", "bob", "src/app.py::total"],
            &[2],
        ),
        // A dry run reports the overlap and writes nothing.
        case(
            "claim",
            &[
                "--dry-run",
                "claim",
                "--json",
                "--agent",
                "bob",
                "src/app.py",
            ],
            &[4],
        ),
        case(
            "claim",
            &["claim", "--json", "--agent", "alice", "--release"],
            &[0],
        ),
        case("who", &["who", "--json"], &[0]),
        // Radar: a branch hit, and clear.
        case("radar", &["radar", "--json", "src/app.py::Cart.add"], &[2]),
        case("radar", &["radar", "--json", "notes.txt"], &[0]),
        // Heads-up (bead yonk-dff.28.4): scan, the notes, and an impact probe.
        case("headsup-scan", &["headsup", "scan", "--json"], &[0]),
        case("headsup", &["headsup", "--json", "--peek"], &[0]),
        case("headsup", &["headsup", "--json"], &[0]),
        case(
            "headsup",
            &["headsup", "--json", "--impact", "src/app.py::total"],
            &[0],
        ),
        // Drift radar: groups, and a lookup by name.
        case(
            "dupes",
            &["dupes", "--json", "--all", "--min-tokens", "5"],
            &[0],
        ),
        // --check marks each group (`fails_check`) and members here (`added_here`).
        case(
            "dupes",
            &["dupes", "--json", "--check", "--all", "--min-tokens", "5"],
            &[0, 2],
        ),
        case(
            "dupes",
            &[
                "dupes",
                "--json",
                "--min-tokens",
                "5",
                "--similar-to",
                "src/app.py::greet",
            ],
            &[0],
        ),
        case("stats", &["stats", "--json"], &[0]),
        case("capabilities", &["capabilities", "--json"], &[0]),
        case("blame", &["blame", "--json", "src/app.py::greet"], &[0]),
        case("log", &["log", "--json"], &[0]),
        case("log", &["log", "--json", "--entities"], &[0]),
        case("log", &["log", "--json", "--", "src/app.py::greet"], &[0]),
        // check: after the merge (HEAD~1 is the merge commit), and PR mode.
        case("check", &["check", "--json", "HEAD~1"], &[0, 2]),
        case(
            "check",
            &["check", "--json", "--base", "main", "--head", "other"],
            &[0, 2],
        ),
        case(
            "outline",
            &["outline", "--json", "src/app.py", "notes.txt"],
            &[0],
        ),
        case("preview", &["preview", "--json", "other"], &[0]),
        case("preview", &["preview", "--json", "clash"], &[1]),
        case(
            "show",
            &["show", "--json", "--with-callers", "src/app.py::greet"],
            &[0],
        ),
        case("show", &["show", "--json", "src/app.py::Cart.add"], &[0]),
        case("context", &["context", "--json", "src/app.py::greet"], &[0]),
        case("find", &["find", "--json", "greet"], &[0]),
        case("find", &["find", "--json", "--limit", "1", "*"], &[0]),
        case("verify", &["verify", "--json", "--base", "HEAD~2"], &[0]),
        case("verify", &["verify", "--json", "--base", "HEAD"], &[0]),
        case(
            "tests-for",
            &["tests-for", "--json", "src/app.py::total"],
            &[0],
        ),
        case("tests-for", &["tests-for", "--json", "src/app.py"], &[0]),
        case(
            "policy-check",
            &[
                "policy", "check", "--json", "--base", "main", "--head", "other",
            ],
            &[0],
        ),
        case(
            "policy-check",
            &[
                "policy", "check", "--json", "--base", "HEAD~3", "--head", "HEAD", "--config",
                &policy,
            ],
            &[0, 1],
        ),
        case(
            "policy-history",
            &[
                "policy",
                "check",
                "--json",
                "--base",
                "main",
                "--history",
                "9",
                "--config",
                &policy,
            ],
            &[0],
        ),
        case(
            "policy-history",
            &[
                "policy",
                "check",
                "--json",
                "--base",
                "main",
                "--history",
                "9",
                "--config",
                &policy,
                "--agent-authors",
                "*",
            ],
            &[0],
        ),
        case("queue-status", &["queue", "status", "--json"], &[0]),
        case("ci-plan", &["ci", "plan", "--json", "--repo", "m/ci"], &[0]),
        case(
            "ci-run",
            &["ci", "run", "--json", "--repo", "m/ci"],
            &[0, 1],
        ),
        case(
            "ci-savings",
            &["ci", "savings", "--json", "--from", &ci_history],
            &[0],
        ),
        case("diff", &["diff", "--json", "HEAD~3..HEAD"], &[0]),
        case(
            "diff",
            &[
                "diff",
                "--json",
                "HEAD~1..HEAD",
                "--entity",
                "src/app.py::total",
            ],
            &[0],
        ),
        // Dry run: writes nothing, so later cases see the same repo. Exit 1
        // (refused) until the Python scanner can rename `greet`.
        case(
            "refactor",
            &[
                "refactor",
                "--json",
                "--dry-run",
                "rename",
                "src/app.py::greet",
                "welcome",
            ],
            &[0, 1],
        ),
        case("bench", &["bench", "--json"], &[0]),
        case("bench", &["bench", "--json", "--why"], &[0]),
        case(
            "bench-compare",
            &[
                "bench",
                "compare",
                "--json",
                &fx("old.json"),
                &fx("old.json"),
            ],
            &[0],
        ),
        case(
            "bench-compare",
            &[
                "bench",
                "compare",
                "--json",
                &fx("old.json"),
                &fx("added-rose.json"),
            ],
            &[1],
        ),
        case(
            "bench-compare",
            &[
                "bench",
                "compare",
                "--json",
                &fx("old.json"),
                &fx("new-false-clean.json"),
            ],
            &[1],
        ),
        case(
            "env-up",
            &["env", "up", "--json", "--dry-run", "-f", "compose.yaml"],
            &[0],
        ),
        case("env-router", &["env", "router", "--list", "--json"], &[0]),
    ];

    let cases = cases
        .into_iter()
        .chain([
            case(
                "edit-replace",
                &[
                    "edit",
                    "replace",
                    "--json",
                    "--dry-run",
                    "--text",
                    "def greet(name):\n    return name\n",
                    "src/app.py::greet",
                ],
                &[0],
            ),
            case(
                "edit-replace",
                &[
                    "edit",
                    "replace",
                    "--json",
                    "--text",
                    "def a():\n    return 10\n",
                    "m/edit.py::a",
                ],
                &[0],
            ),
            case(
                "edit-insert-after",
                &[
                    "edit",
                    "insert-after",
                    "--json",
                    "--text",
                    "def c():\n    return 3\n",
                    "m/edit.py::a",
                ],
                &[0],
            ),
            case(
                "edit-insert-before",
                &[
                    "edit",
                    "insert-before",
                    "--json",
                    "--no-claim",
                    "--text",
                    "def z():\n    return 0\n",
                    "m/edit.py::a",
                ],
                &[0],
            ),
            case(
                "edit-rename",
                &["edit", "rename", "--json", "m/edit.py::b", "bee"],
                &[0],
            ),
            case(
                "edit-delete",
                &["edit", "delete", "--json", "m/edit.py::c"],
                &[0],
            ),
            case(
                "edit-patch",
                &[
                    "edit",
                    "patch",
                    "--json",
                    "--old",
                    "return 10",
                    "--new",
                    "return 11",
                    "m/edit.py::a",
                ],
                &[0],
            ),
            // save (bead yonk-5ns.6): a dry run writes nothing; exit 1 when
            // the fixture has no tracked change to save.
            case(
                "save",
                &["save", "--json", "--dry-run", "--bead", "b-1", "feat: x"],
                &[0, 1],
            ),
            // undo (bead yonk-p0g8): the log; the plan and the undo itself
            // run in `undo_json_matches_schema`, on a repo of their own.
            case("undo", &["undo", "--list", "--json"], &[0]),
            case("bench-edit", &["bench", "edit", "--json", "src", "m"], &[0]),
            case("bench-tokens", &["bench", "tokens", "--json"], &[0]),
            case("lock-fix", &["lock", "fix", "--json"], &[1]),
            case("why", &["why", "--json"], &[0]),
            case("run", &["run", "--json", "--", "sh", "-c", "echo hi"], &[0]),
            case(
                "run",
                &[
                    "run",
                    "--json",
                    "--",
                    "sh",
                    "-c",
                    "echo 'test result: FAILED. 1 passed; 1 failed;'; exit 3",
                ],
                &[3],
            ),
        ])
        .collect::<Vec<_>>();

    let mut validated: BTreeMap<&str, usize> = BTreeMap::new();
    let mut failures = Vec::new();
    let mut run = |c: &Case| {
        let args: Vec<&str> = c.args.iter().map(String::as_str).collect();
        let o = repo.yonk(&args);
        let code = o.status.code().unwrap_or(-1);
        let stdout = String::from_utf8_lossy(&o.stdout);
        if !c.exits.contains(&code) {
            failures.push(format!(
                "yonk {args:?}: exit {code}, want {:?}\nstdout: {stdout}\nstderr: {}",
                c.exits,
                String::from_utf8_lossy(&o.stderr)
            ));
            return;
        }
        let doc: Value = match serde_json::from_str(&stdout) {
            Ok(v) => v,
            Err(e) => {
                failures.push(format!(
                    "yonk {args:?}: stdout is not one JSON document ({e}): {stdout}"
                ));
                return;
            }
        };
        // Every document carries the envelope (bead yonk-4x6b).
        let name = format!("yonk/{}", c.schema);
        if doc["schema"] != json!(name) || doc["schema_version"] != json!(1) {
            failures.push(format!(
                "yonk {args:?}: no `schema: {name}` + `schema_version: 1` envelope: {doc}"
            ));
            return;
        }
        let schema = schemas
            .get(c.schema)
            .unwrap_or_else(|| panic!("no schemas/{}.schema.json", c.schema));
        let errs = errors(schema, &doc);
        if errs.is_empty() {
            *validated.entry(c.schema).or_default() += 1;
        } else {
            failures.push(format!(
                "yonk {args:?} does not match schemas/{}.schema.json:\n  {}\n{doc:#}",
                c.schema,
                errs.join("\n  ")
            ));
        }
    };
    for c in &cases {
        run(c);
    }
    // TypeScript interface and enum members (bead yonk-et1w): `yonk edit`
    // reports them as `field`, `method` or `member` (bead yonk-qfia), and
    // every edit schema's `kind` enum must accept each label.
    repo.write(
        "m/shape.ts",
        "export interface Shape {\n  w: number;\n  area(): number;\n}\n\nenum Color {\n  Red = 1,\n  Blue = 2,\n}\n",
    );
    let member_cases = [
        (
            "edit-replace",
            vec![
                "edit",
                "replace",
                "--json",
                "--dry-run",
                "--no-claim",
                "--text",
                "w: string;",
                "m/shape.ts::Shape.w",
            ],
            "field",
        ),
        (
            "edit-insert-after",
            vec![
                "edit",
                "insert-after",
                "--json",
                "--dry-run",
                "--no-claim",
                "--text",
                "h: number;",
                "m/shape.ts::Shape.w",
            ],
            "field",
        ),
        (
            "edit-insert-before",
            vec![
                "edit",
                "insert-before",
                "--json",
                "--dry-run",
                "--no-claim",
                "--text",
                "h: number;",
                "m/shape.ts::Shape.area",
            ],
            "method",
        ),
        (
            "edit-rename",
            vec![
                "edit",
                "rename",
                "--json",
                "--dry-run",
                "--no-claim",
                "m/shape.ts::Shape.w",
                "width",
            ],
            "field",
        ),
        (
            "edit-delete",
            vec![
                "edit",
                "delete",
                "--json",
                "--dry-run",
                "--no-claim",
                "m/shape.ts::Color.Red",
            ],
            "member",
        ),
        (
            "edit-patch",
            vec![
                "edit",
                "patch",
                "--json",
                "--dry-run",
                "--no-claim",
                "--old",
                "2",
                "--new",
                "3",
                "m/shape.ts::Color.Blue",
            ],
            "member",
        ),
    ];
    let mut kind_errs = Vec::new();
    for (schema, args, kind) in member_cases {
        run(&case(schema, &args, &[0]));
        // A non-JSON reply is already a failure recorded by `run`.
        let doc: Value = serde_json::from_slice(&repo.yonk(&args).stdout).unwrap_or_default();
        if doc.is_object() && doc["kind"] != json!(kind) {
            kind_errs.push(format!(
                "yonk {args:?}: kind {}, want {kind}: {doc}",
                doc["kind"]
            ));
        }
    }
    assert!(kind_errs.is_empty(), "{}", kind_errs.join("\n"));
    // `yonk explain` reads a merge commit's provenance note; write one as
    // the post-merge hook would (a line fallback file has no entities).
    let note = json!({
        "version": 1,
        "files": [
            {
                "path": "src/app.py",
                "strategy": "entity",
                "decision": "combined",
                "conflicts": 0,
                "entities": [
                    { "kind": "function", "name": "greet", "decision": "theirs",
                      "ours": "unchanged", "theirs": "modified" },
                    { "kind": "function", "name": "total", "decision": "ours",
                      "ours": "modified", "theirs": "unchanged" }
                ]
            },
            {
                "path": "notes.txt",
                "strategy": "line:unsupported-language",
                "decision": "line-preferred",
                "conflicts": 0
            }
        ]
    });
    repo.git(&[
        "notes",
        "--ref=refs/notes/yonk",
        "add",
        "-f",
        "-m",
        &note.to_string(),
        "HEAD~1",
    ]);
    run(&case("explain", &["explain", "--json", "HEAD~1"], &[0]));
    // A queue with an entry, and a dirty worktree for `status`.
    repo.git(&["update-ref", "refs/heads/pr-7", "other"]);
    let o = repo.yonk(&["queue", "enqueue", "--pr", "7", "--head", "pr-7"]);
    assert!(
        o.status.success(),
        "enqueue: {}",
        String::from_utf8_lossy(&o.stderr)
    );
    let status = case("queue-status", &["queue", "status", "--json"], &[0]);
    run(&status);
    // Main fails its own tests: `main_broken` is an object, not null.
    let o = repo.yonk(&["queue", "run", "--test-cmd", "false"]);
    assert_eq!(o.status.code(), Some(3), "{o:?}");
    run(&status);
    // The tests can't run: `outage` is an object too.
    let o = repo.yonk(&["queue", "run", "--once", "--test-cmd", "exit 78"]);
    assert_eq!(o.status.code(), Some(2), "{o:?}");
    let o = repo.yonk(&["queue", "run", "--once", "--test-cmd", "exit 75"]);
    assert_eq!(o.status.code(), Some(4), "{o:?}");
    run(&status);
    run(&case("queue-stats", &["queue", "stats", "--json"], &[0]));
    run(&case("queue-recheck", &["queue", "recheck", "--json"], &[0]));
    run(&case(
        "queue-wait",
        &["queue", "wait", "--pr", "7", "--timeout", "1", "--json"],
        &[3],
    ));
    // Paused: `pause` is an object in both.
    for drain in [&[][..], &["--drain"]] {
        let pause = ["queue", "pause", "--reason", "freeze"];
        let o = repo.yonk(&[&pause[..], drain].concat());
        assert!(o.status.success(), "{o:?}");
        run(&status);
        run(&case(
            "queue-wait",
            &["queue", "wait", "--pr", "7", "--timeout", "1", "--json"],
            &[3],
        ));
    }
    let o = repo.yonk(&["queue", "resume"]);
    assert!(o.status.success(), "{o:?}");
    // With a flaky landing: `flaky` names a test.
    let flaky =
        "test -e .git/ran || { touch .git/ran; echo '--- FAIL: TestFlaky (0.00s)'; exit 1; }";
    let flaky = flaky.replace(".git/ran", &repo.0.join(".git/ran").display().to_string());
    let o = repo.yonk(&["queue", "run", "--test-cmd", &flaky]);
    assert!(o.status.success(), "{o:?}");
    run(&status);
    // And one of an older version: `versions` lists both.
    {
        use yonk_core::queue::{engine::Event, git::Git, state};
        let git = Git {
            repo: repo.0.to_path_buf(),
        };
        repo.git(&["config", "user.name", "Test"]);
        repo.git(&["config", "user.email", "test@example.com"]);
        let mut stored = state::load(&git, None).unwrap();
        stored.state.log.push(Event::Landed {
            prs: vec![8],
            commit: "c8".into(),
            base: "b8".into(),
            yonk_version: None,
        });
        state::save(&git, None, stored.commit.as_deref(), &stored.state, "run").unwrap();
    }
    run(&case("queue-stats", &["queue", "stats", "--json"], &[0]));
    // Conflict packets (bead yonk-dff.3.2): the driver leaves `total` in
    // conflict for m/conf.py, whose work-tree copy keeps the markers.
    repo.write("m/c-base.py", APP);
    repo.write("m/c-ours.py", &APP.replace("sum(xs)", "sum(xs) + 1"));
    repo.write("m/c-theirs.py", &APP.replace("sum(xs)", "sum(xs) + 2"));
    let o = repo.yonk(&[
        "merge",
        "--conflict-style",
        "diff3",
        "m/c-base.py",
        "m/c-ours.py",
        "m/c-theirs.py",
        "m/conf.py",
    ]);
    assert_eq!(o.status.code(), Some(1), "the merge must conflict");
    std::fs::copy(repo.0.join("m/c-ours.py"), repo.0.join("m/conf.py")).unwrap();
    run(&case("conflicts", &["conflicts", "--json"], &[0]));
    let doc: Value = serde_json::from_slice(&repo.yonk(&["conflicts", "--json"]).stdout).unwrap();
    assert_eq!(doc["packets"][0]["path"], "m/conf.py", "{doc}");
    assert!(doc["packets"][0]["hunks"][0]["base"].is_string(), "{doc}");
    // Packet version 2 (bead yonk-vqca): yonk-core's entries, also trimmed.
    assert_eq!(doc["packets"][0]["version"], 2, "{doc}");
    assert_eq!(
        doc["packets"][0]["conflicts"][0]["entity"], "total",
        "{doc}"
    );
    run(&case(
        "conflicts",
        &["conflicts", "--json", "--max-bytes", "1"],
        &[0],
    ));
    // Lockfiles: a clean one and a conflicted one in a subdirectory.
    repo.write("Cargo.lock", "version = 3\n");
    repo.write(
        "web/package-lock.json",
        "{\n<<<<<<< ours\n  \"a\": 1\n=======\n  \"a\": 2\n>>>>>>> theirs\n}\n",
    );
    run(&case("lock-fix", &["lock", "fix", "--json"], &[0]));
    run(&case("status", &["status", "--json"], &[0]));
    run(&case("orient", &["orient", "--json"], &[0]));
    repo.write("src/app.py", &APP.replace("return sum(xs)", "return 0"));
    repo.write("src/new.py", "def fresh():\n    return 1\n");
    repo.git(&["mv", "notes.txt", "notes.md"]);
    run(&case("status", &["status", "--json"], &[0]));
    run(&case("orient", &["orient", "--json"], &[0]));

    // The audit log: empty, then a landing and a collision, then a tampered copy.
    run(&case("audit", &["audit", "--json"], &[0]));
    run(&case("audit-verify", &["audit", "verify", "--json"], &[0]));
    let log = yonk_core::audit::AuditLog::for_git_dir(&repo.0.join(".git"));
    let mut landing = yonk_core::audit::Entry::landing("alice", "agent/a1", "main", "c0ffee1", 1);
    landing.files = vec!["src/app.py".into()];
    landing.checks = vec![yonk_core::audit::CheckRun {
        name: "verify".into(),
        status: yonk_core::audit::CheckStatus::Pass,
        duration_ms: Some(900),
    }];
    landing.policies = vec!["require-green".into()];
    landing.pr = Some(7);
    landing.yonk_version = Some("0.0.1".into());
    landing.approved_by = vec!["carol".into()];
    log.append(landing.clone()).unwrap();
    // The same in a ref of a remote, here the repository itself.
    let here = yonk_core::queue::git::Git {
        repo: repo.0.to_path_buf(),
    };
    let on_remote = yonk_core::queue::audit_ref::RefLog::new(&here, ".");
    on_remote.append(&[landing]).unwrap();
    run(&case("audit", &["audit", "--json", "--remote", "."], &[0]));
    run(&case(
        "audit-verify",
        &["audit", "verify", "--json", "--remote", "."],
        &[0],
    ));
    let mut clash =
        yonk_core::audit::Entry::collision("bob", "alice", vec!["src/app.py".into()], 2);
    clash.outcome = "conflict".into();
    log.append(clash).unwrap();
    run(&case("audit", &["audit", "--json"], &[0]));
    run(&case(
        "audit",
        &["audit", "--json", "--agent", "bob", "--path", "src"],
        &[0],
    ));
    run(&case("audit-verify", &["audit", "verify", "--json"], &[0]));
    let tampered = repo.0.join("m/tampered.jsonl");
    let text = std::fs::read_to_string(log.path()).unwrap();
    std::fs::write(&tampered, text.replacen("c0ffee1", "c0ffee2", 1)).unwrap();
    let tampered = tampered.to_string_lossy().into_owned();
    run(&case(
        "audit-verify",
        &["audit", "verify", "--json", "--log", &tampered],
        &[1],
    ));

    for (name, args) in EXTRA_DOCUMENTS {
        run(&case(name, args, &[0, 2]));
    }

    assert!(failures.is_empty(), "{}", failures.join("\n\n"));

    // Every command with --json was exercised and its output validated.
    let commands: BTreeSet<String> = json_commands().iter().map(|c| schema_name(c)).collect();
    let covered: BTreeSet<String> = validated.keys().map(|s| s.to_string()).collect();
    let untested: Vec<_> = commands.difference(&covered).collect();
    assert!(
        untested.is_empty(),
        "commands with --json not run by this test: {untested:?}"
    );
}

// ---------------------------------------------------------------------------
// `check --fix --json`: needs a recorded refactor (a `Yonk-Refactor:`
// trailer), so it runs in a TypeScript repo of its own (bead yonk-ewtz).

const FIX_LIB: &str = "export function foo(n: number): number {\n  return n + 1;\n}\n";
const FIX_APP: &str =
    "import { foo } from './lib';\n\nexport function main() {\n  return foo(1);\n}\n";
/// A new caller of `foo`, only on the feature branch.
const FIX_EXTRA: &str =
    "import { foo } from './lib';\n\nexport function extra() {\n  return foo(2);\n}\n";
/// A new caller the rename can't be replayed onto: a parameter shadows `foo`.
const FIX_SHADOWED: &str = "import { foo } from './lib';\n\nexport function extra() {\n  return foo(2);\n}\n\nfunction g(foo: number) {\n  return foo;\n}\n";

/// `yonk conflicts --json` with a rival pair (bead yonk-s7emb) from a real
/// `git merge`: only git sets the variables the driver's record needs.
#[test]
fn conflicts_json_with_rival_tests_matches_schema() {
    let repo = Repo::named("rivals");
    let driver = format!(
        "'{}' merge --marker-size %L %O %A %B %P",
        env!("CARGO_BIN_EXE_yonk").replace('\\', "/")
    );
    repo.git(&["config", "merge.yonk.driver", &driver]);
    repo.write(".gitattributes", "*.js merge=yonk\n");
    let write = |ret: &str, case: &str| {
        repo.write(
            "lib/a.js",
            &format!("function parse(s) {{\n  return {ret}\n}}\n"),
        );
        repo.write(
            "test/a.js",
            &format!(
                "describe('parse', () => {{\n  it('runs', () => {{\n    noop()\n  }})\n{case}}})\n"
            ),
        );
    };
    let case = |title: &str, n: u8| format!("\n  it('{title}', () => {{\n    parse({n})\n  }})\n");
    write("0", "");
    repo.commit("base");
    repo.git(&["checkout", "-q", "-b", "theirs"]);
    write("2", &case("drops", 2));
    repo.commit("theirs");
    repo.git(&["checkout", "-q", "main"]);
    write("1", &case("keeps", 1));
    repo.commit("ours");
    let out = repo
        .cmd("git")
        .args(["merge", "--no-edit", "theirs"])
        .output()
        .expect("run git");
    assert_eq!(out.status.code(), Some(1), "the merge must conflict");

    let doc: Value = serde_json::from_slice(&repo.yonk(&["conflicts", "--json"]).stdout).unwrap();
    let schema = &schemas()["conflicts"];
    assert_eq!(errors(schema, &doc), Vec::<String>::new(), "{doc}");
    let packets = doc["packets"].as_array().unwrap();
    let packet = packets.iter().find(|p| p["path"] == "lib/a.js").unwrap();
    assert_eq!(
        packet["rival_tests"],
        json!([{
            "path": "test/a.js",
            "block": "parse",
            "ours": "keeps",
            "theirs": "drops",
            "entity": "parse",
        }]),
        "{doc}"
    );
}

/// `yonk conflicts --json` where every list of names has one with a `display`:
/// the member `'x.y'` conflicts and has a finding, and it calls `K`, which
/// conflicts too.
#[test]
fn conflicts_json_with_a_dotted_member_matches_schema() {
    let repo = Repo::named("dotted-member");
    let text = |to: &str| {
        format!("type K = {to};\n\ninterface D {{\n  'x.y': K | {to};\n  b: string;\n}}\n")
    };
    for (version, to) in [("base", "0"), ("ours", "1"), ("theirs", "2")] {
        repo.write(&format!("m/{version}.ts"), &text(to));
    }
    let out = repo.yonk(&["merge", "m/base.ts", "m/ours.ts", "m/theirs.ts", "m/a.ts"]);
    assert_eq!(out.status.code(), Some(1), "the merge must conflict");
    std::fs::copy(repo.0.join("m/ours.ts"), repo.0.join("m/a.ts")).unwrap();

    let doc: Value = serde_json::from_slice(&repo.yonk(&["conflicts", "--json"]).stdout).unwrap();
    let schema = &schemas()["conflicts"];
    assert_eq!(errors(schema, &doc), Vec::<String>::new(), "{doc}");
    let packet = &doc["packets"][0];
    for at in [
        "/entities/1",
        "/conflicts/0/callers/0",
        "/conflicts/1",
        "/conflicts/1/findings/0",
    ] {
        let entry = packet.pointer(at).unwrap_or(&Value::Null);
        assert_eq!(entry["display"], "D.x.y", "{at}: {doc}");
    }
    assert!(packet["conflicts"][0].get("display").is_none(), "{doc}");
}

/// `feature` adds `extra` as src/extra.ts; `main` renames `foo` to `bar`
/// with `yonk refactor --commit` (recording the trailer); `feature` is then
/// rebased onto it, which leaves the new caller stale.
fn fix_fixture(tag: &str, extra: &str) -> Repo {
    let r = Repo::named(tag);
    r.write("src/lib.ts", FIX_LIB);
    r.write("src/app.ts", FIX_APP);
    r.commit("base");
    r.git(&["checkout", "-q", "-b", "feature"]);
    r.write("src/extra.ts", extra);
    r.commit("a new caller of foo");
    r.git(&["checkout", "-q", "main"]);
    let o = r.yonk(&["refactor", "rename", "src/lib.ts::foo", "bar", "--commit"]);
    assert!(
        o.status.success(),
        "refactor: {}",
        String::from_utf8_lossy(&o.stderr)
    );
    r.git(&["checkout", "-q", "feature"]);
    r.git(&["rebase", "-q", "main"]);
    r
}

/// Runs `yonk check --fix --json ...`, checks the exit code, validates the
/// document against `schemas/check.schema.json` and returns its `fixes`
/// statuses.
fn fix_doc(repo: &Repo, args: &[&str], exit: i32) -> Vec<String> {
    let o = repo.yonk(args);
    let stdout = String::from_utf8_lossy(&o.stdout);
    assert_eq!(
        o.status.code(),
        Some(exit),
        "yonk {args:?}\nstdout: {stdout}\nstderr: {}",
        String::from_utf8_lossy(&o.stderr)
    );
    let doc: Value = serde_json::from_str(&stdout)
        .unwrap_or_else(|e| panic!("yonk {args:?}: not one JSON document ({e}): {stdout}"));
    let schema = &schemas()["check"];
    let errs = errors(schema, &doc);
    assert!(
        errs.is_empty(),
        "yonk {args:?} does not match schemas/check.schema.json:\n  {}\n{doc:#}",
        errs.join("\n  ")
    );
    doc["fixes"]
        .as_array()
        .unwrap_or_else(|| panic!("yonk {args:?}: no `fixes` array: {doc:#}"))
        .iter()
        .map(|f| f["status"].as_str().unwrap_or_default().to_string())
        .collect()
}

#[test]
fn check_fix_json_matches_schema() {
    let fix = ["check", "--fix", "--json", "--onto", "main"];
    let r = fix_fixture("fix", FIX_EXTRA);
    // --dry-run: would rewrite, writes nothing.
    let dry: Vec<&str> = std::iter::once("--dry-run").chain(fix).collect();
    assert_eq!(fix_doc(&r, &dry, 2), ["would-rewrite"]);
    // The rewrite itself, then nothing left to fix.
    assert_eq!(fix_doc(&r, &fix, 0), ["rewritten"]);
    assert_eq!(fix_doc(&r, &fix, 0), Vec::<String>::new());

    // A replay that is refused (a shadowing parameter) keeps its reason.
    let r = fix_fixture("fix-refused", FIX_SHADOWED);
    assert_eq!(fix_doc(&r, &fix, 2), ["refused"]);
}

/// The schema rejects a `fixes` entry that breaks its contract, so the
/// test above can't pass on a document the schema doesn't really describe.
#[test]
fn check_schema_rejects_bad_fixes() {
    let schema = &schemas()["check"];
    let fix = &schema["$defs"]["fix"];
    let good = json!({ "path": "a.ts", "status": "rewritten", "ops": ["rename a.ts::f -> g"], "reason": null });
    assert_eq!(errors_in(schema, fix, &good), Vec::<String>::new());
    for bad in [
        json!({ "path": "a.ts", "status": "done", "ops": [], "reason": null }),
        json!({ "path": "a.ts", "status": "refused", "ops": [], "reason": 1 }),
        json!({ "path": "a.ts", "status": "rewritten", "ops": [1], "reason": null }),
        json!({ "path": "a.ts", "status": "rewritten", "ops": [] }),
        json!({ "path": "a.ts", "status": "rewritten", "ops": [], "reason": null, "x": 0 }),
    ] {
        assert!(!errors_in(schema, fix, &bad).is_empty(), "accepted {bad}");
    }
}

fn errors_in(root: &Value, schema: &Value, doc: &Value) -> Vec<String> {
    let mut errs = Vec::new();
    validate(root, schema, doc, "$", &mut errs);
    errs
}

// ---------------------------------------------------------------------------
// `undo --json` (bead yonk-p0g8): the plan of a dry run, the undo itself and
// the log, after a `yonk save` that left an op to undo.

fn undo_doc(repo: &Repo, args: &[&str]) -> Value {
    let o = repo.yonk(args);
    let stdout = String::from_utf8_lossy(&o.stdout);
    assert_eq!(
        o.status.code(),
        Some(0),
        "yonk {args:?}\nstdout: {stdout}\nstderr: {}",
        String::from_utf8_lossy(&o.stderr)
    );
    let doc: Value = serde_json::from_str(&stdout)
        .unwrap_or_else(|e| panic!("yonk {args:?}: not one JSON document ({e}): {stdout}"));
    let errs = errors(&schemas()["undo"], &doc);
    assert!(
        errs.is_empty(),
        "yonk {args:?} does not match schemas/undo.schema.json:\n  {}\n{doc:#}",
        errs.join("\n  ")
    );
    doc
}

#[test]
fn undo_json_matches_schema() {
    let r = Repo::named("undo");
    r.write("a.py", "def f():\n    return 1\n");
    r.commit("base");
    r.write("a.py", "def f():\n    return 2\n");
    r.write("new.txt", "x\n");
    let o = r.yonk(&["save", "feat: two"]);
    assert!(o.status.success(), "{}", String::from_utf8_lossy(&o.stderr));

    let list = undo_doc(&r, &["undo", "--list", "--json"]);
    assert_eq!(list["list"], true);
    assert_eq!(list["ops"][0]["command"], "save");
    assert_eq!(list["ops"][0]["n"], 1);
    assert!(list["plan"].is_null() && list["target"].is_null());

    let dry = undo_doc(&r, &["--dry-run", "undo", "--json"]);
    assert_eq!(
        (&dry["dry_run"], &dry["undone"]),
        (&json!(true), &json!(false))
    );
    assert_eq!(dry["target"]["command"], "save");
    assert_eq!(dry["plan"]["noop"], false);
    assert_eq!(dry["plan"]["head_from"]["branch"], "refs/heads/main");
    assert_ne!(
        dry["plan"]["head_from"]["head"],
        dry["plan"]["head_to"]["head"]
    );
    // Nothing changed: the save is still the tip.
    let msg = r
        .cmd("git")
        .args(["log", "-1", "--format=%s"])
        .output()
        .unwrap();
    assert_eq!(String::from_utf8_lossy(&msg.stdout).trim(), "feat: two");

    let done = undo_doc(&r, &["undo", "--json"]);
    assert_eq!(
        (&done["dry_run"], &done["undone"]),
        (&json!(false), &json!(true))
    );
    assert_eq!(done["ops"].as_array().map(Vec::len), Some(1));
    assert_eq!(
        done["plan"], dry["plan"],
        "the plan carried out is the one previewed"
    );
    let msg = r
        .cmd("git")
        .args(["log", "-1", "--format=%s"])
        .output()
        .unwrap();
    assert_eq!(String::from_utf8_lossy(&msg.stdout).trim(), "base");
    assert_eq!(
        std::fs::read_to_string(r.0.join("a.py")).unwrap(),
        "def f():\n    return 2\n",
        "the uncommitted edit is back"
    );

    // The undo itself is now in the log.
    let list = undo_doc(&r, &["undo", "--list", "--json"]);
    assert_eq!(list["ops"][0]["command"], "undo");

    // A refused undo is a `yonk/error` document, exit 2.
    let o = r.yonk(&["undo", "5", "--json"]);
    assert_eq!(o.status.code(), Some(2));
    let err: Value = serde_json::from_slice(&o.stdout).unwrap();
    assert_eq!(err["schema"], "yonk/error");
}

// ---------------------------------------------------------------------------
// `queue status --pr <n> --json`, before and after `--fix-command` tried to
// repair the pull request.

/// `pr_status` of PR 1, after the whole document passed its schema.
fn pr_status_doc(repo: &Repo) -> Value {
    let args = ["queue", "--remote", ".", "status", "--pr", "1", "--json"];
    let o = repo.yonk(&args);
    assert_eq!(o.status.code(), Some(0), "yonk {args:?}: {o:?}");
    let doc: Value = serde_json::from_slice(&o.stdout).unwrap();
    let errs = errors(&schemas()["queue-status"], &doc);
    assert!(
        errs.is_empty(),
        "yonk {args:?} does not match schemas/queue-status.schema.json:\n  {}\n{doc:#}",
        errs.join("\n  ")
    );
    doc["pr_status"].clone()
}

#[test]
fn queue_status_of_a_repaired_pr_matches_schema() {
    let r = Repo::named("queue-repair");
    r.write("a.txt", "a\n");
    r.commit("base");
    r.git(&["checkout", "-q", "-b", "pr-1"]);
    r.write("broken", "x\n");
    r.commit("broken");
    r.git(&["checkout", "-q", "main"]);
    // The repository is its own remote.
    let queue = |args: &[&str]| {
        let o = r.yonk(&[&["queue", "--remote", "."], args].concat());
        assert!(o.status.success(), "{args:?}: {o:?}");
    };

    queue(&["enqueue", "--pr", "1", "--head", "pr-1"]);
    let queued = pr_status_doc(&r);
    assert!(queued.get("repair").is_none(), "{queued}");

    // The fix command changes nothing, so the note says that.
    let tests = "test ! -f broken";
    queue(&["run", "--test-cmd", tests, "--fix-command", "true"]);
    let repaired = pr_status_doc(&r);
    let note = repaired["repair"].as_str().unwrap_or_default();
    assert!(note.starts_with("Nothing was pushed: "), "{repaired}");
}

// ---------------------------------------------------------------------------
// `check --history --json` (bead yonk-z98at), with and without a finding.

/// Runs `yonk check --history <n> --json`, checks the exit code and validates
/// the document against `schemas/check-history.schema.json`.
fn history_doc(repo: &Repo, n: &str, exit: i32) -> Value {
    let args = ["check", "--history", n, "--json"];
    let o = repo.yonk(&args);
    let stdout = String::from_utf8_lossy(&o.stdout);
    assert_eq!(
        o.status.code(),
        Some(exit),
        "yonk {args:?}\nstdout: {stdout}\nstderr: {}",
        String::from_utf8_lossy(&o.stderr)
    );
    let doc: Value = serde_json::from_str(&stdout)
        .unwrap_or_else(|e| panic!("yonk {args:?}: not one JSON document ({e}): {stdout}"));
    let errs = errors(&schemas()["check-history"], &doc);
    assert!(
        errs.is_empty(),
        "yonk {args:?} does not match schemas/check-history.schema.json:\n  {}\n{doc:#}",
        errs.join("\n  ")
    );
    doc
}

#[test]
fn check_history_json_matches_schema() {
    let r = Repo::named("history");
    r.write("prices.py", "def net(gross):\n    return gross / 1.2\n");
    r.commit("base");
    let branch = |name: &str, files: &[(&str, &str)]| {
        r.git(&["checkout", "-q", "-b", name, "main"]);
        for (path, text) in files {
            r.write(path, text);
        }
        r.commit(name);
        r.git(&["checkout", "-q", "main"]);
    };
    branch(
        "rename",
        &[(
            "prices.py",
            "def net_price(gross):\n    return gross / 1.2\n",
        )],
    );
    branch(
        "caller",
        &[(
            "summary.py",
            "from prices import net\n\n\ndef total(xs):\n    return sum(net(x) for x in xs)\n",
        )],
    );
    branch("other", &[("other.py", "def other():\n    return 1\n")]);
    let merge = |name: &str| r.git(&["merge", "-q", "--no-ff", "--no-edit", name]);

    // Nothing to check: a root commit alone.
    let doc = history_doc(&r, "2", 0);
    assert_eq!(doc["clear"], Value::Null, "{doc}");
    assert_eq!(doc["changes"][0]["findings"], Value::Null, "{doc}");

    // Without a finding.
    merge("rename");
    merge("other");
    let doc = history_doc(&r, "2", 0);
    assert_eq!(doc["clear"], true, "{doc}");
    assert_eq!(doc["changes"][0]["findings"], json!([]), "{doc}");

    // With one.
    merge("caller");
    let doc = history_doc(&r, "2", 2);
    assert_eq!(doc["clear"], false, "{doc}");
    assert_eq!(
        doc["changes"][0]["findings"][0]["kind"], "broken-reference",
        "{doc}"
    );

    // A squashed change without its pull request's head: `pr` and `fetch`.
    r.write("notes.txt", "notes\n");
    r.commit("notes (#7)");
    let doc = history_doc(&r, "2", 2);
    assert_eq!(doc["changes"][0]["pr"], 7, "{doc}");
    assert_eq!(doc["changes"][0]["status"], "skipped", "{doc}");
    assert!(doc["fetch"].is_string(), "{doc}");
}
