//! docs/EMBEDDING.md documents agent output mode, `--budget` and `--cursor`
//! (bead yonk-07di) and stays in step with the CLI: every flag it names
//! exists, every harness marker the code detects is listed, and the
//! truncation line it shows has the shape yonk really prints.

#[path = "../src/test_support.rs"]
mod test_support;

use std::path::PathBuf;
use std::process::Command;

fn repo_root() -> PathBuf {
    test_support::manifest_dir().join("../..")
}

fn embedding() -> String {
    std::fs::read_to_string(repo_root().join("docs/EMBEDDING.md")).expect("docs/EMBEDDING.md")
}

/// The agent-mode section of the guide.
fn agent_section(doc: &str) -> &str {
    let start = doc
        .find("## 4. Agent output mode")
        .expect("EMBEDDING.md has an agent output mode section");
    let end = doc[start..]
        .find("\n## 5.")
        .map_or(doc.len(), |i| start + i);
    &doc[start..end]
}

fn yonk(args: &[&str]) -> std::process::Output {
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_yonk"));
    cmd.args(args).current_dir(repo_root());
    for k in ["YONK_AGENT", "YONK_PAGE_CHILD", "CLICOLOR_FORCE"] {
        cmd.env_remove(k);
    }
    cmd.output().expect("yonk runs")
}

#[test]
fn documents_the_global_flags_and_they_exist() {
    let doc = embedding();
    let section = agent_section(&doc);
    let help = String::from_utf8(yonk(&["--help"]).stdout).unwrap();
    for flag in ["--output-mode", "--budget", "--cursor"] {
        assert!(section.contains(flag), "EMBEDDING.md documents {flag}");
        assert!(help.contains(flag), "yonk --help lists {flag}");
    }
    for value in ["auto", "human", "agent"] {
        assert!(
            section.contains(value),
            "EMBEDDING.md names --output-mode {value}"
        );
    }
}

#[test]
fn lists_every_detected_harness_marker() {
    let doc = embedding();
    let section = agent_section(&doc);
    let src = include_str!("../src/agent_out.rs");
    for marker in [
        "CLAUDECODE",
        "CURSOR_AGENT",
        "GEMINI_CLI",
        "CODEX_",
        "AIDER_",
    ] {
        assert!(
            src.contains(&format!("\"{marker}\"")),
            "code detects {marker}"
        );
        assert!(section.contains(marker), "EMBEDDING.md lists {marker}");
    }
    for v in ["YONK_AGENT=1", "YONK_AGENT=0", "NO_COLOR", "PAGER"] {
        assert!(section.contains(v), "EMBEDDING.md mentions {v}");
    }
}

#[test]
fn truncation_line_matches_real_output() {
    let doc = embedding();
    let section = agent_section(&doc);
    let documented = section
        .lines()
        .find(|l| l.starts_with("... truncated, "))
        .expect("EMBEDDING.md shows a truncation line");
    let out = yonk(&[
        "outline",
        "tests/fixtures/ts_class_methods/expected.ts",
        "--budget",
        "5",
    ]);
    assert_eq!(out.status.code(), Some(0));
    let stdout = String::from_utf8(out.stdout).unwrap();
    let real = stdout.lines().last().expect("a truncation line");
    let shape = |l: &str| {
        // `... truncated, N more; next: --cursor OFFSET.HASH8`
        let rest = l.strip_prefix("... truncated, ")?;
        let (n, rest) = rest.split_once(" more; next: --cursor ")?;
        let (off, key) = rest.split_once('.')?;
        Some(
            n.parse::<usize>().is_ok()
                && off.parse::<usize>().is_ok()
                && key.len() == 8
                && u32::from_str_radix(key, 16).is_ok(),
        )
    };
    assert_eq!(shape(real), Some(true), "real line: {real}");
    assert_eq!(
        shape(documented),
        Some(true),
        "documented line: {documented}"
    );
}

#[test]
fn claims_example_uses_yonk_agent_id() {
    // YONK_AGENT also toggles agent mode, and the --budget child overrides
    // it, so the guide names agents with YONK_AGENT_ID.
    let doc = embedding();
    assert!(doc.contains("export YONK_AGENT_ID="));
    assert!(!doc.contains("export YONK_AGENT=agent"));
}

/// The `yonk/log` section of the guide (bead yonk-2jah).
fn log_section(doc: &str) -> &str {
    let start = doc
        .find("### `yonk/log`")
        .expect("EMBEDDING.md documents yonk/log");
    let end = doc[start + 1..]
        .find("\n### ")
        .or_else(|| doc[start + 1..].find("\n## "))
        .map_or(doc.len(), |i| start + 1 + i);
    &doc[start..end]
}

/// Every ```json block of a section, parsed.
fn json_blocks(section: &str) -> Vec<serde_json::Value> {
    section
        .split("```json\n")
        .skip(1)
        .map(|b| {
            let body = b.split("```").next().unwrap_or("");
            serde_json::from_str(body).unwrap_or_else(|e| panic!("bad JSON block: {e}\n{body}"))
        })
        .collect()
}

fn keys(v: &serde_json::Value) -> Vec<String> {
    let mut k: Vec<String> = v.as_object().expect("an object").keys().cloned().collect();
    k.sort();
    k
}

fn schema_keys(def: &serde_json::Value) -> (Vec<String>, Vec<String>) {
    let mut required: Vec<String> = def["required"]
        .as_array()
        .expect("required")
        .iter()
        .map(|s| s.as_str().unwrap().to_string())
        .collect();
    required.sort();
    (required, keys(&def["properties"]))
}

/// A documented object carries every required key and nothing the schema
/// does not allow.
fn assert_fits(what: &str, v: &serde_json::Value, def: &serde_json::Value) {
    let (required, allowed) = schema_keys(def);
    let got = keys(v);
    for k in &required {
        assert!(got.contains(k), "documented {what} lacks `{k}`");
    }
    for k in &got {
        assert!(allowed.contains(k), "documented {what} has unknown `{k}`");
    }
}

#[test]
fn log_schema_example_matches_schema_file() {
    let doc = embedding();
    let section = log_section(&doc);
    let schema: serde_json::Value = serde_json::from_str(
        &std::fs::read_to_string(repo_root().join("schemas/log.schema.json")).unwrap(),
    )
    .unwrap();
    let defs = &schema["$defs"];
    let blocks = json_blocks(section);
    assert_eq!(blocks.len(), 2, "a document and an entity-history change");

    let top = &blocks[0];
    assert_fits("document", top, &schema);
    assert_eq!(top["schema"], "yonk/log");
    assert_eq!(top["schema_version"], schema["schema_version"]);
    let commit = &top["commits"][0];
    assert_fits("commit", commit, &defs["commit"]);
    let file = &commit["files"][0];
    assert_fits("file", file, &defs["file"]);
    for e in file["entities"].as_array().unwrap() {
        assert_fits("change", e, &defs["change"]);
    }
    assert_fits("entity-history change", &blocks[1], &defs["change"]);

    // Every enum value the schema allows is named in the section.
    for (def, field) in [
        ("commit", "author_kind"),
        ("file", "status"),
        ("change", "change"),
    ] {
        for v in defs[def]["properties"][field]["enum"].as_array().unwrap() {
            let v = v.as_str().unwrap();
            assert!(
                section.contains(&format!("`{v}`")),
                "EMBEDDING.md names {def}.{field} `{v}`"
            );
        }
    }
    // Every field of the document and of a commit is in the table.
    for k in keys(&schema["properties"])
        .into_iter()
        .chain(keys(&defs["commit"]["properties"]))
        .filter(|k| !k.starts_with("schema"))
    {
        assert!(
            section.contains(&format!("`{k}`")) || section.contains(&format!("[].{k}`")),
            "table lists `{k}`"
        );
    }
}

#[test]
fn log_schema_example_matches_real_output() {
    // Run `yonk log --entities --json` on a throwaway repo and compare the
    // shape (keys at every level) with the documented example.
    let dir = std::env::temp_dir().join(format!("yonk-embed-log-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(dir.join("src")).unwrap();
    let git = |args: &[&str]| {
        let out = Command::new("git")
            .args(["-c", "commit.gpgsign=false"])
            .args(args)
            .current_dir(&dir)
            .env_remove("GIT_DIR")
            .env_remove("GIT_WORK_TREE")
            .env_remove("GIT_INDEX_FILE")
            .env("GIT_AUTHOR_NAME", "Ann")
            .env("GIT_AUTHOR_EMAIL", "a@example.com")
            .env("GIT_COMMITTER_NAME", "Ann")
            .env("GIT_COMMITTER_EMAIL", "a@example.com")
            .output()
            .expect("git is installed");
        assert!(out.status.success(), "git {args:?}");
    };
    git(&["init", "-q", "-b", "main"]);
    std::fs::write(dir.join("src/app.py"), "def greet():\n    return \"hi\"\n").unwrap();
    git(&["add", "-A"]);
    git(&["commit", "-q", "-m", "feat: greet"]);
    std::fs::write(
        dir.join("src/app.py"),
        "def greet():\n    return \"hello\"\n\n\ndef wave():\n    return \"o/\"\n",
    )
    .unwrap();
    git(&["add", "-A"]);
    git(&["commit", "-q", "-m", "feat: wave\n\nBead: yonk-1"]);
    let run = |args: &[&str]| {
        let out = Command::new(env!("CARGO_BIN_EXE_yonk"))
            .args(args)
            .current_dir(&dir)
            .env_remove("GIT_DIR")
            .env_remove("GIT_WORK_TREE")
            .output()
            .expect("yonk runs");
        assert_eq!(out.status.code(), Some(0), "yonk {args:?}");
        serde_json::from_slice::<serde_json::Value>(&out.stdout).unwrap()
    };
    let real = run(&["log", "--entities", "--json"]);
    let history = run(&["log", "--json", "--", "src/app.py::greet"]);
    let _ = std::fs::remove_dir_all(&dir);

    let doc = embedding();
    let blocks = json_blocks(log_section(&doc));
    let documented = &blocks[0];
    assert_eq!(keys(&real), keys(documented));
    let (rc, dc) = (&real["commits"][0], &documented["commits"][0]);
    assert_eq!(keys(rc), keys(dc));
    assert_eq!(rc["subject"], dc["subject"]);
    assert_eq!(rc["bead"], dc["bead"]);
    assert_eq!(keys(&rc["files"][0]), keys(&dc["files"][0]));
    assert_eq!(rc["files"][0]["entities"], dc["files"][0]["entities"]);
    assert_eq!(keys(&history["commits"][0]["entity"]), keys(&blocks[1]));
    assert_eq!(history["commits"][0]["entity"], blocks[1]);
}

/// The JSON reference links the published schemas (bead yonk-lx01): the
/// `schemas/` directory and one schema file, both real paths, and
/// json_out.rs's module doc points at the same place.
#[test]
fn json_reference_links_the_published_schemas() {
    let doc = embedding();
    let start = doc
        .find("## 5. JSON output reference")
        .expect("EMBEDDING.md has a JSON output reference");
    let section = &doc[start..];
    for link in ["](../schemas/)", "](../schemas/merge.schema.json)"] {
        assert!(section.contains(link), "section 5 links {link}");
        let target = link.trim_start_matches("](").trim_end_matches(')');
        let path = repo_root().join("docs").join(target);
        assert!(path.exists(), "{link} resolves to {}", path.display());
    }
    let src = include_str!("../src/json_out.rs");
    let module_doc: String = src
        .lines()
        .take_while(|l| l.starts_with("//!"))
        .collect::<Vec<_>>()
        .join("\n");
    assert!(
        module_doc.contains("schemas/<command>.schema.json"),
        "json_out.rs's module doc points at schemas/"
    );
}
